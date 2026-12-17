//! Tables: the rectangles of a sheet Excel treats as tables, each declared in
//! a table part of its own.
//!
//! A worksheet names its tables in `<tableParts>`, after its sheet data, each
//! `<tablePart>` by the id of one of the worksheet part's relationships, and
//! the relationship names the table part. What a table is read for here is
//! where its header row is, which a _block_ may not write over: the `ref` the
//! table part's root carries, which covers the header row, the body and any
//! totals row, and its `headerRowCount`, the rows at the top of the `ref`
//! that are header, one where the attribute is absent and none where it is
//! 0. Only those and the table's name are kept of the part, which is let go
//! as soon as they are read.

use std::io::{Read, Seek};

use roxmltree::Document;

use crate::error::{Error, Result};
use crate::package::Package;
use crate::reference::{Area, Cell};
use crate::relationships::Relationships;
use crate::worksheet::{number, worksheet_root};
use crate::xml::children;

/// The namespace of the relationship id a `<tablePart>` carries.
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// One table, as much of it as says where its header row is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// The name Excel shows, its `displayName`, or its `name` where it
    /// carries none.
    pub name: String,
    /// The table's `ref`: header row, body and totals row.
    pub area: Area,
    /// How many of the top rows of the `ref` are its header.
    pub header_rows: u32,
}

impl Table {
    /// The cells of its header rows, across its columns, or `None` for a
    /// table with no header row.
    pub fn header(&self) -> Option<Area> {
        let (top, far) = (self.area.anchor(), self.area.far_corner());
        let last = top
            .row()
            .saturating_add(self.header_rows.checked_sub(1)?)
            .min(far.row());
        Some(Area::spanning(top, Cell::new(far.column(), last)?))
    }
}

/// The relationship ids of the tables the worksheet part parsed as
/// `document` declares, in the order it declares them. A part declaring none,
/// with no `<tableParts>` or an empty one, has none.
pub fn declared(document: &Document) -> Result<Vec<String>> {
    let Some(parts) = children(worksheet_root(document)?, "tableParts").next() else {
        return Ok(Vec::new());
    };
    children(parts, "tablePart")
        .map(|part| {
            part.attribute((RELATIONSHIPS, "id"))
                .map(str::to_owned)
                .ok_or_else(|| {
                    Error::unreadable(
                        "the worksheet declares a table part with no relationship id".to_owned(),
                    )
                })
        })
        .collect()
}

/// The tables the relationship ids `ids` of the worksheet part `sheet` name,
/// in the order given. A table the package does not hold where the
/// relationship says it is fails the read, as a part disagreeing with
/// itself: a header row that cannot be found cannot be kept clear of.
pub fn read<R: Read + Seek>(
    package: &mut Package<R>,
    sheet: &str,
    ids: &[String],
) -> Result<Vec<Table>> {
    let rels = Relationships::read(package, sheet)?;
    ids.iter()
        .map(|id| {
            let part = rels
                .part_for_id(id)
                .filter(|part| package.has_part(part))
                .ok_or_else(|| {
                    Error::unreadable(format!(
                        "{}: {sheet} declares a table by its relationship '{id}', which names \
                         no part the package holds",
                        package.name()
                    ))
                })?;
            let bytes = package.read_part(&part)?;
            of(&bytes).map_err(|err| err.within(format!("{}: {part}", package.name())))
        })
        .collect()
}

/// The table a table part's bytes declare, read off its root element alone.
fn of(bytes: &[u8]) -> Result<Table> {
    let xml = std::str::from_utf8(bytes)
        .map_err(|_| Error::unreadable("the table part is not UTF-8 text".to_owned()))?;
    let document = Document::parse(xml)
        .map_err(|err| Error::unreadable(format!("the table part is not valid XML: {err}")))?;
    let root = document.root_element();
    if root.tag_name().name() != "table" {
        return Err(Error::unreadable(format!(
            "the table part's root element is <{}>, not <table>",
            root.tag_name().name()
        )));
    }
    let reference = root.attribute("ref").unwrap_or_default();
    let area = Area::parse(reference).ok_or_else(|| {
        Error::unreadable(format!(
            "the table declares the ref '{reference}', which is not an A1 range"
        ))
    })?;
    let name = root
        .attribute("displayName")
        .or_else(|| root.attribute("name"))
        .unwrap_or_default()
        .to_owned();
    // Absent is a header row of one, as the schema's default says; a count
    // that is not a whole number is read as that default too, which keeps
    // the row a block would otherwise be let write over.
    let header_rows = match root.attribute("headerRowCount") {
        None => 1,
        Some(count) => number(Some(count)).unwrap_or(1),
    };
    Ok(Table {
        name,
        area,
        header_rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    fn table(attributes: &str) -> Table {
        of(format!(r#"<table xmlns="{NS}" id="1" {attributes}/>"#).as_bytes())
            .expect("the table reads")
    }

    fn header(attributes: &str) -> Option<String> {
        table(attributes).header().map(Area::a1)
    }

    #[test]
    fn a_table_with_no_header_row_count_has_a_header_row_of_one() {
        assert_eq!(header(r#"name="T" ref="B3:D9""#), Some("B3:D3".to_owned()));
        assert_eq!(
            header(r#"name="T" ref="B3:D9" headerRowCount="1""#),
            Some("B3:D3".to_owned())
        );
    }

    #[test]
    fn a_header_row_count_of_0_is_no_header_row() {
        assert_eq!(header(r#"name="T" ref="B3:D9" headerRowCount="0""#), None);
    }

    #[test]
    fn a_header_of_more_rows_than_the_table_holds_ends_where_it_does() {
        assert_eq!(
            header(r#"name="T" ref="B3:D4" headerRowCount="2""#),
            Some("B3:D4".to_owned())
        );
        assert_eq!(
            header(r#"name="T" ref="B3:D4" headerRowCount="5""#),
            Some("B3:D4".to_owned())
        );
    }

    #[test]
    fn a_table_is_named_by_its_display_name_and_else_by_its_name() {
        assert_eq!(
            table(r#"name="Table1" displayName="Samples" ref="A1:B2""#).name,
            "Samples"
        );
        assert_eq!(table(r#"name="Table1" ref="A1:B2""#).name, "Table1");
    }

    #[test]
    fn a_table_whose_ref_is_not_a_range_is_unreadable() {
        let err = of(format!(r#"<table xmlns="{NS}" name="T" ref="A:B"/>"#).as_bytes())
            .expect_err("the ref is not a range");
        assert!(err.message().contains("'A:B'"), "{err}");
    }

    #[test]
    fn the_tables_a_worksheet_declares_are_named_by_relationship_id_in_order() {
        let xml = format!(
            r#"<worksheet xmlns="{NS}" xmlns:r="{RELATIONSHIPS}"><sheetData/><tableParts count="2"><tablePart r:id="rId3"/><tablePart r:id="rId1"/></tableParts></worksheet>"#
        );
        let document = Document::parse(&xml).expect("the part parses");
        assert_eq!(declared(&document).expect("it reads"), ["rId3", "rId1"]);
        let none = format!(r#"<worksheet xmlns="{NS}"><sheetData/></worksheet>"#);
        let document = Document::parse(&none).expect("the part parses");
        assert!(declared(&document).expect("it reads").is_empty());
    }
}
