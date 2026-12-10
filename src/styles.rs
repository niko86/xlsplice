//! The styles part, as far as protection goes: whether the format at each
//! style index locks a cell and hides its formula.
//!
//! A cell carries a style index, and the index points into `cellXfs`, the
//! list of cell formats in the styles part. Nothing else in a format is read
//! here: fonts, fills and number formats are facts no verb reports.
//!
//! What the cell's format says is not the whole story. Locking is enforced
//! only on a protected sheet, which is the worksheet envelope's to say, in
//! [`crate::worksheet::sheet_protected`].

use std::io::{Read, Seek};

use roxmltree::{Document, Node};

use crate::error::{Error, Result};
use crate::package::Package;
use crate::reference::Address;
use crate::relationships::{Relationships, STYLES, part_or_conventional};
use crate::xml::children;

/// Where the styles part sits in every package Excel writes, used when the
/// workbook's relationships do not name one.
const CONVENTIONAL_PART: &str = "xl/styles.xml";

/// Whether a cell is locked against editing on a protected sheet, and
/// whether its formula is hidden from the formula bar there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Protection {
    /// The cell cannot be edited once its sheet is protected.
    pub locked: bool,
    /// The cell's formula is not shown once its sheet is protected.
    pub hidden: bool,
}

impl Default for Protection {
    /// What a cell gets from a format that says nothing about protection:
    /// locked, and not hidden. Excel's own defaults, and the schema's.
    fn default() -> Self {
        Protection {
            locked: true,
            hidden: false,
        }
    }
}

/// The protection of every cell format a package holds, by style index.
#[derive(Debug, Default)]
pub struct Styles {
    /// One per `<xf>` in `cellXfs`, in order; `None` where the package has
    /// no styles part or the part has no `cellXfs`, so there is no list for
    /// an index to fall outside. A format whose protection cannot be read
    /// holds why, so that it fails only a read of a cell carrying it.
    formats: Option<Vec<std::result::Result<Protection, String>>>,
}

impl Styles {
    /// Read the styles part the workbook's relationships name, falling back
    /// to where Excel always puts it, as the shared string table is found.
    ///
    /// A package with no styles part has no formats, which is not an error:
    /// every cell then takes the default.
    pub fn read<R: Read + Seek>(
        package: &mut Package<R>,
        workbook_rels: &Relationships,
    ) -> Result<Self> {
        let named = workbook_rels.part_of_kind(STYLES);
        let Some(part) = part_or_conventional(package, named, CONVENTIONAL_PART) else {
            return Ok(Styles::default());
        };
        let xml = package.read_part_text(&part)?;
        Styles::parse(xml).map_err(|err| err.within(&part))
    }

    /// Build the list from the text of a styles part.
    pub fn parse(xml: &str) -> Result<Self> {
        let document = Document::parse(xml)
            .map_err(|err| Error::unreadable(format!("the styles part is not valid XML: {err}")))?;
        let Some(cell_xfs) = children(document.root_element(), "cellXfs").next() else {
            return Ok(Styles::default());
        };
        let formats = children(cell_xfs, "xf").map(protection_of).collect();
        Ok(Styles {
            formats: Some(formats),
        })
    }

    /// The protection of the cell at `at`, whose format is `style`.
    ///
    /// An index past the end of the list is the package disagreeing with
    /// itself, so the read fails rather than guessing: a caller telling input
    /// cells from the rest must be able to trust the answer.
    pub fn protection(&self, style: u32, at: &Address) -> Result<Protection> {
        let Some(formats) = &self.formats else {
            return Ok(Protection::default());
        };
        match formats.get(style as usize) {
            Some(Ok(protection)) => Ok(*protection),
            Some(Err(why)) => Err(Error::unreadable(format!(
                "cell {at} carries style {style}, whose format in the styles part {why}"
            ))),
            None => Err(Error::unreadable(format!(
                "cell {at} carries style {style}, and the styles part holds {} cell format(s)",
                formats.len()
            ))),
        }
    }
}

/// The protection one cell format gives a cell.
///
/// This is the whole rule: the format's own `<protection>` element is taken
/// as it stands, missing attributes take their defaults, `applyProtection` is
/// ignored, and the cell-style format the `xf` names through `xfId` (in
/// `cellStyleXfs`) is not consulted. Checked against Excel 16.115.3 for Mac on
/// 2026-12-10 (#61): asked about a package spelling a cell's protection with
/// `applyProtection` set, unset and `"0"`, and only in the cell style, Excel
/// read all eleven of its cells this way, with
/// `applyProtection="0"` not switching the element off and nothing inherited
/// from the cell style. The oracle case
/// `excel_reads_every_spelling_of_protection_as_cells_does` asks again; this
/// is the one place the rule would change.
fn protection_of(xf: Node) -> std::result::Result<Protection, String> {
    let Some(element) = children(xf, "protection").next() else {
        return Ok(Protection::default());
    };
    let flag = |name: &str, default: bool| match element.attribute(name) {
        None => Ok(default),
        Some("1" | "true") => Ok(true),
        Some("0" | "false") => Ok(false),
        Some(other) => Err(format!("says {name}=\"{other}\", which is not a boolean")),
    };
    Ok(Protection {
        locked: flag("locked", true)?,
        hidden: flag("hidden", false)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use crate::reference::Cell;

    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    fn styles(xfs: &str) -> Result<Styles> {
        Styles::parse(&format!(
            r#"<styleSheet xmlns="{NS}"><cellXfs>{xfs}</cellXfs></styleSheet>"#
        ))
    }

    fn at() -> Address {
        Address {
            sheet: "Inputs".to_owned(),
            cell: Cell::parse("A1").expect("the test asks for a cell"),
        }
    }

    fn of(styles: &Styles, style: u32) -> Protection {
        styles.protection(style, &at()).expect("the index is held")
    }

    #[test]
    fn apply_protection_does_not_change_what_the_element_says() {
        let styles =
            styles(r#"<xf applyProtection="0"><protection locked="0"/></xf>"#).expect("parses");

        assert!(!of(&styles, 0).locked, "unconfirmed against Excel: see #61");
    }

    #[test]
    fn a_protection_attribute_that_is_not_a_boolean_fails_only_the_cells_carrying_it() {
        let styles = styles(r#"<xf/><xf><protection locked="yes"/></xf>"#).expect("parses");

        assert_eq!(of(&styles, 0), Protection::default());
        let err = styles
            .protection(1, &at())
            .expect_err("yes is not a boolean");
        assert_eq!(err.code(), ErrorCode::Unreadable);
        assert!(err.message().contains("Inputs!A1"), "{}", err.message());
        assert!(
            err.message().contains("locked=\"yes\""),
            "{}",
            err.message()
        );
    }

    #[test]
    fn with_no_list_of_cell_formats_every_index_takes_the_default() {
        let none = Styles::default();
        let empty = Styles::parse(&format!(r#"<styleSheet xmlns="{NS}"/>"#)).expect("parses");

        for styles in [none, empty] {
            assert_eq!(of(&styles, 7), Protection::default());
        }
    }

    #[test]
    fn a_prefixed_styles_part_reads_the_same_as_an_unprefixed_one() {
        let styles = Styles::parse(&format!(
            r#"<x:styleSheet xmlns:x="{NS}"><x:cellXfs><x:xf><x:protection hidden="1"/></x:xf></x:cellXfs></x:styleSheet>"#
        ))
        .expect("parses");

        assert!(of(&styles, 0).hidden);
    }
}
