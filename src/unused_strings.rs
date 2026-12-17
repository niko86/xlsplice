//! Blanking the unused strings: the shared strings no cell refers to.
//!
//! A clear or a set over a shared-string cell takes the cell's reference to
//! the table away and leaves the string in the table, where anyone opening
//! the package can still read it. Excel leaves none, because it rebuilds the
//! table on every save; xlsplice splices, so it would have to renumber every
//! cell of every sheet to do the same. It empties each unused item where it
//! stands instead: the whole of what the item holds, rich-text runs and their
//! formatting, phonetic text and its properties, becomes one empty `<t/>`. No
//! index moves, so no worksheet part is written, and only the table is
//! spliced. Excel opens a table holding such an item clean (oracle on the
//! owner's Mac, 2026-12-16).
//!
//! What is unused is a question about the package as the whole batch leaves
//! it: a clear, or a set over a shared-string cell, in the same batch stops a
//! reference, and two operations cannot see each other over one snapshot. So
//! this is one of ADR-0004's settlements, the one a caller asks for by
//! naming `strings.blank`. A sheet the batch writes is read as the batch
//! leaves it: one the write path walked is read again, as the second of its
//! two passes will write it, a cell a range clear sweeps read as the sweep
//! leaves it (ADR-0012), and one it read whole has its splices
//! applied to the text it holds. Every other sheet is read with the walker
//! the read verbs use, so a sheet too large for a tree costs no more here
//! than under `cells` (ADR-0010).
//!
//! The table's `count`, the number of cells that refer to it, becomes the
//! true number when anything is blanked; `uniqueCount` stays, because every
//! item is still there. A table with nothing to blank is not touched at all,
//! a stale `count` included, so a package with nothing to blank is not
//! written (ADR-0003).

use std::collections::BTreeSet;
use std::io::{Read, Seek};

use roxmltree::Document;

use crate::batch::{Opened, Operation, PartEdit};
use crate::error::{Error, Result};
use crate::reference::Cell;
use crate::splice::{self, Element, Splice};
use crate::walk::{self, CellElement, Reading, RowElement, Visit, Walked};
use crate::wanted::Wanted;
use crate::workbook::SheetKind;
use crate::worksheet::{self, Stored, StoredType, Worksheet};
use crate::xml::children;

/// Blank every unused string, for each `strings.blank` in the batch.
///
/// Two of them in one batch ask one question and get one answer: each is
/// credited with what the blanking did, and each reports the same count.
pub fn blank_the_unused_strings<R: Read + Seek>(
    opened: &mut Opened<R>,
    wanted: &mut Wanted,
) -> Result<()> {
    let asking: Vec<usize> = wanted
        .operations()
        .iter()
        .enumerate()
        .filter(|(_, operation)| matches!(operation, Operation::StringsBlank))
        .map(|(index, _)| index)
        .collect();
    if asking.is_empty() {
        return Ok(());
    }
    let blanked = match opened.shared_strings() {
        // A package with no table has no string to leave unused.
        None => 0,
        Some(table) => {
            let items = opened.read_part(&table, |xml| Ok(items_of(&parsed(xml)?)?.len()))?;
            let referred = references(opened, wanted, items)?;
            let blanked = opened.read_part(&table, |xml| blanked(xml, &referred))?;
            if blanked.strings > 0 {
                wanted.merge(
                    table,
                    PartEdit::Splice(blanked.splices),
                    "the unused strings",
                )?;
            }
            blanked.strings
        }
    };
    for index in asking {
        wanted.count_strings(index, blanked);
        if blanked > 0 {
            wanted.credit(index);
        }
    }
    Ok(())
}

/// How many cells refer to each of the table's `items`, by index, as the
/// batch leaves every sheet.
///
/// A macro sheet holds cells xlsplice does not read, and one of them may
/// refer to a string that no worksheet does; blanking it would take text a
/// sheet still shows. So a package holding one is refused rather than
/// guessed at. A chart sheet and a dialog sheet hold no cells.
fn references<R: Read + Seek>(
    opened: &mut Opened<R>,
    wanted: &Wanted,
    items: usize,
) -> Result<Vec<usize>> {
    let mut counts = vec![0; items];
    let mut seen = BTreeSet::new();
    let mut streamed = Vec::new();
    for (sheet, kind) in opened.sheets() {
        match kind {
            SheetKind::Worksheet => {}
            SheetKind::Chartsheet | SheetKind::Dialogsheet => continue,
            SheetKind::Macrosheet => {
                return Err(Error::refused(format!(
                    "sheet '{sheet}' is a macrosheet, whose cells xlsplice does not read, so \
                     which shared strings they refer to cannot be known. No string was blanked."
                )));
            }
        }
        let part = opened.sheet_part(&sheet)?;
        if !seen.insert(part.clone()) {
            continue;
        }
        match wanted.of_part(&part) {
            // The first pass kept only the rows the batch writes into, so
            // the part is read again, whole, as the second pass will write
            // it (ADR-0012).
            Some(edit @ (PartEdit::Splice(_) | PartEdit::Sweep { .. }))
                if opened.skeleton(&part).is_some() =>
            {
                let found = opened.walk_as_left(
                    &part,
                    edit.splices(),
                    edit.sweeps(),
                    References::new(items),
                )?;
                add(&mut counts, &found);
            }
            // The write path already holds this part's text, and what is
            // counted is what the part will say once the batch is written.
            Some(PartEdit::Splice(splices)) => {
                let found = opened.read_part(&part, |xml| {
                    in_text(&splice::apply(xml, splices)?, References::new(items))
                })?;
                add(&mut counts, &found);
            }
            // A sheet is swept only where the first pass walked it.
            Some(PartEdit::Sweep { .. }) => {
                return Err(Error::internal(format!(
                    "part '{part}' is swept and was not walked by the first pass"
                )));
            }
            _ => streamed.push((part, References::new(items))),
        }
    }
    for found in opened.walk(streamed)? {
        add(&mut counts, &found);
    }
    Ok(counts)
}

fn add(counts: &mut [usize], found: &[usize]) {
    for (count, more) in counts.iter_mut().zip(found) {
        *count += more;
    }
}

/// Read a worksheet part held as text with the walker, or by its tree where
/// the walker hands it back, as [`walk::read`] does with a part it streams.
fn in_text(xml: &str, mut reading: References) -> Result<Vec<usize>> {
    match walk::walk(xml.as_bytes(), &mut reading) {
        Ok(Walked::Done {
            failure: Some(failure),
            ..
        }) => Err(failure),
        Ok(Walked::Done { failure: None, .. }) => Ok(reading.counts),
        Ok(Walked::Tree) | Err(_) => reading.tree(&worksheet::parsed(xml)?),
    }
}

/// How many cells of one worksheet part refer to each shared string.
struct References {
    number: u32,
    column: u32,
    counts: Vec<usize>,
}

impl References {
    fn new(items: usize) -> Self {
        References {
            number: 0,
            column: 0,
            counts: vec![0; items],
        }
    }

    /// Count the cell at `at`, where it is a shared-string cell.
    ///
    /// An index that is not one, or one past the end of the table, is a part
    /// that cannot be read, as `cells` would say of it: nothing is blanked in
    /// a package whose references are not all known.
    fn count(&mut self, at: Cell, stored: &Stored) -> Result<()> {
        if stored.kind != StoredType::Shared {
            return Ok(());
        }
        let raw = stored.raw.as_deref().unwrap_or_default().trim();
        let index: usize = raw.parse().map_err(|_| {
            Error::unreadable(format!(
                "cell {at} holds shared string index '{raw}', which is not an index"
            ))
        })?;
        let held = self.counts.len();
        let count = self.counts.get_mut(index).ok_or_else(|| {
            Error::unreadable(format!(
                "cell {at} holds shared string {index}, and the table has {held}"
            ))
        })?;
        *count += 1;
        Ok(())
    }
}

impl Visit for References {
    fn wants_cells(&self) -> bool {
        true
    }

    fn row(&mut self, row: &RowElement) -> Result<()> {
        self.number = row.number(self.number)?;
        self.column = 0;
        Ok(())
    }

    fn cell(&mut self, cell: &mut CellElement) -> Result<()> {
        let at = cell.address(self.column, self.number)?;
        self.column = at.column();
        let stored = cell.stored(at)?;
        self.count(at, &stored)
    }
}

impl Reading for References {
    type Out = Vec<usize>;

    fn finish(self, _envelope: &Document) -> Result<Vec<usize>> {
        Ok(self.counts)
    }

    fn tree(&self, document: &Document) -> Result<Vec<usize>> {
        let mut fresh = References::new(self.counts.len());
        let mut failure = None;
        Worksheet::of(document)?.occupied(|cell, stored| {
            if failure.is_none() {
                failure = fresh.count(cell, &stored).err();
            }
        })?;
        match failure {
            Some(failure) => Err(failure),
            None => Ok(fresh.counts),
        }
    }
}

/// What blanking a table came to: its splices, and how many items they
/// empty.
#[derive(Debug, Default, PartialEq)]
struct Blanked {
    splices: Vec<Splice>,
    strings: usize,
}

/// The splices that empty every item of the table `xml` that `referred`
/// counts no cell for, and bring `count` to the cells that remain.
///
/// An item already holding nothing, `<si><t/></si>`, `<si></si>` or `<si/>`,
/// has nothing left to blank and is not counted, so blanking twice is
/// blanking once. A table that carries no `count` is not given one.
fn blanked(xml: &str, referred: &[usize]) -> Result<Blanked> {
    let document = parsed(xml)?;
    let mut blanked = Blanked::default();
    for (index, item) in items_of(&document)?.into_iter().enumerate() {
        if referred.get(index).copied().unwrap_or_default() > 0 {
            continue;
        }
        let element = Element::of(item, xml)?;
        let empty = format!("<{}t/>", element.prefix());
        let content = element.content_text();
        if content.is_empty() || content == empty {
            continue;
        }
        blanked.splices.push(element.content_splice(&empty));
        blanked.strings += 1;
    }
    let root = document.root_element();
    let total = referred.iter().sum::<usize>().to_string();
    if blanked.strings > 0 && root.attribute("count").is_some_and(|count| count != total) {
        blanked
            .splices
            .extend(Element::of(root, xml)?.attribute_splice("count", Some(&total), &[]));
    }
    Ok(blanked)
}

fn parsed(xml: &str) -> Result<Document<'_>> {
    Document::parse(xml).map_err(|err| {
        Error::unreadable(format!("the shared strings part is not valid XML: {err}"))
    })
}

/// The table's items, in the order their indices count them.
fn items_of<'a, 'input>(
    document: &'a Document<'input>,
) -> Result<Vec<roxmltree::Node<'a, 'input>>> {
    let root = document.root_element();
    match root.tag_name().name() {
        "sst" => Ok(children(root, "si").collect()),
        other => Err(Error::unreadable(format!(
            "the shared strings part's root element is <{other}>, not <sst>"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walk::tests::sheet;

    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    fn table(attributes: &str, items: &str) -> String {
        format!(r#"<sst xmlns="{NS}"{attributes}>{items}</sst>"#)
    }

    fn applied(xml: &str, referred: &[usize]) -> (String, usize) {
        let blanked = blanked(xml, referred).expect("the table blanks");
        (
            splice::apply(xml, &blanked.splices).expect("the splices apply"),
            blanked.strings,
        )
    }

    #[test]
    fn an_unused_item_becomes_one_empty_text_and_count_the_cells_left() {
        let xml = table(
            r#" count="3" uniqueCount="2""#,
            "<si><t>kept</t></si><si><t>gone</t></si>",
        );

        assert_eq!(
            applied(&xml, &[2, 0]),
            (
                table(
                    r#" count="2" uniqueCount="2""#,
                    "<si><t>kept</t></si><si><t/></si>"
                ),
                1
            )
        );
    }

    #[test]
    fn an_item_already_empty_is_not_blanked_again() {
        let xml = table(
            r#" count="9""#,
            "<si><t/></si><si></si><si/><si><t>used</t></si>",
        );

        assert_eq!(applied(&xml, &[0, 0, 0, 1]), (xml.clone(), 0));
    }

    #[test]
    fn a_table_with_no_count_is_given_none() {
        let xml = table("", "<si><r><t>a</t></r><r><t>b</t></r></si>");

        assert_eq!(applied(&xml, &[0]), (table("", "<si><t/></si>"), 1));
    }

    #[test]
    fn a_part_that_is_not_a_table_is_unreadable() {
        assert!(blanked(&format!(r#"<worksheet xmlns="{NS}"/>"#), &[]).is_err());
    }

    #[test]
    fn every_shared_string_cell_is_counted_by_the_walker_and_the_tree_alike() {
        let xml = sheet(concat!(
            r#"<row r="1"><c r="A1" t="s"><v>1</v></c><c r="B1" t="s"><v> 1 </v></c>"#,
            r#"<c r="C1" t="inlineStr"><is><t>0</t></is></c><c r="D1"><v>0</v></c></row>"#,
            r#"<row r="2"><c r="A2" t="s"><v>0</v></c><c r="B2" t="s"/></row>"#
        ));

        assert_eq!(in_text(&xml, References::new(3)).unwrap(), [1, 2, 0]);
        assert_eq!(
            References::new(3)
                .tree(&worksheet::parsed(&xml).unwrap())
                .unwrap(),
            [1, 2, 0]
        );
    }

    #[test]
    fn a_reference_the_table_cannot_answer_is_unreadable() {
        for cell in [
            r#"<c r="A1" t="s"><v>3</v></c>"#,
            r#"<c r="A1" t="s"><v>x</v></c>"#,
        ] {
            let xml = sheet(&format!(r#"<row r="1">{cell}</row>"#));

            assert!(in_text(&xml, References::new(3)).is_err(), "{cell}");
        }
    }
}
