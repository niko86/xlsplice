//! The worksheet parts a batch's writes to one cell land in, each read and
//! parsed once for the whole batch rather than once for each operation
//! (#168).
//!
//! Every operation is handed the same text of a part, so that the byte
//! ranges of their splices all mean the same thing ([`Opened::read_sheet`]).
//! Parsing it again for each operation cost the batch time growing with the
//! square of its size, since on the two passes the text is the part's
//! skeleton, and the skeleton holds every row the batch names. So the first
//! operation to land in a part reads and parses it, and every later one is
//! handed the same [`Parsed`]: the text, the members the skeleton cannot
//! count, the tree, the array formulas over more than one cell and a
//! [`RowIndex`], each worked out once.
//!
//! roxmltree's tree borrows the text it was parsed from, so the text and the
//! tree live in two values, [`Texts`] owning each part's text and [`Sheets`]
//! borrowing it, made one after the other by the batch before its operations
//! are asked. That ties [`CellWrite::edits`] to the lifetime of the
//! texts, which ADR-0005 put off until a parse was measured to cost; #168
//! measured it. The text is copied out of the [`Opened`] that holds it,
//! because the operations after the first still read other parts through
//! that. Where a part is read whole rather than as its skeleton, the copy
//! holds it a second time.
//!
//! Each part is read when an operation first asks for it and not before, so
//! a batch fails where it failed when each operation read its own: on the
//! operation that first meets a part that cannot be read, with the part's
//! name in front of the failure as [`Opened::read_sheet`] puts it. A part
//! asked for that no operation landed in is a fault in the batch, and
//! `internal`.
//!
//! A range clear, a block, a group write and a formula over a range each read
//! their part through [`Opened::read_part`] and parse it themselves, once
//! each: a batch holds few of them, and each walks its whole range anyway.

use std::cell::OnceCell;
use std::io::{Read, Seek};

use roxmltree::Document;

use super::Opened;
use super::cell_write::CellWrite;
use crate::array_formulas::ArrayFormulas;
use crate::error::{Error, Result};
use crate::worksheet::{self, Members, RowIndex};

/// The text of each part the batch's operations land in, read once each.
pub(crate) struct Texts {
    parts: Vec<(String, OnceCell<Text>)>,
}

/// One part's text, and which shared groups more than one cell of the whole
/// part carries where the text is a skeleton and cannot say.
struct Text {
    xml: String,
    members: Option<Members>,
}

impl Texts {
    /// Room for each part that `writes` land in, none of them read yet.
    pub(crate) fn of(writes: &[Option<CellWrite>]) -> Self {
        let mut parts: Vec<(String, OnceCell<Text>)> = Vec::new();
        for CellWrite { at, .. } in writes.iter().flatten() {
            if !parts.iter().any(|(part, _)| *part == at.part) {
                parts.push((at.part.clone(), OnceCell::new()));
            }
        }
        Texts { parts }
    }
}

/// Each part of [`Texts`] parsed, once each.
pub(crate) struct Sheets<'t> {
    texts: &'t Texts,
    parsed: Vec<OnceCell<Parsed<'t>>>,
}

/// One part as every operation landing in it reads it.
pub(crate) struct Parsed<'t> {
    /// The text the splices are byte ranges of.
    pub xml: &'t str,
    /// See [`Text`].
    pub members: Option<&'t Members>,
    /// The text parsed.
    pub document: Document<'t>,
    /// The array formulas and data tables over more than one cell.
    pub arrays: ArrayFormulas,
    /// Where each row is.
    pub rows: RowIndex,
}

impl<'t> Sheets<'t> {
    /// None of `texts` parsed yet.
    pub(crate) fn of(texts: &'t Texts) -> Self {
        Sheets {
            texts,
            parsed: texts.parts.iter().map(|_| OnceCell::new()).collect(),
        }
    }

    /// The part `part`, read from `opened` and parsed the first time it is
    /// asked for. An error reading or parsing it is put behind the part's
    /// name, as [`Opened::read_sheet`] puts it.
    pub(crate) fn sheet<R: Read + Seek>(
        &self,
        part: &str,
        opened: &mut Opened<R>,
    ) -> Result<&Parsed<'t>> {
        let Some(index) = self.texts.parts.iter().position(|(named, _)| named == part) else {
            return Err(Error::internal(format!(
                "part '{part}' was named by no operation, so it was not set aside to be read"
            )));
        };
        let texts: &'t Texts = self.texts;
        let text = &texts.parts[index].1;
        let text = match text.get() {
            Some(text) => text,
            None => {
                let read = opened.read_sheet(part, |xml, members| {
                    Ok(Text {
                        xml: xml.to_owned(),
                        members: members.cloned(),
                    })
                })?;
                text.get_or_init(|| read)
            }
        };
        let parsed = &self.parsed[index];
        match parsed.get() {
            Some(sheet) => Ok(sheet),
            None => {
                let document = worksheet::parsed(&text.xml).map_err(|err| err.within(part))?;
                let arrays = ArrayFormulas::of(&document);
                let rows = RowIndex::of(&document).map_err(|err| err.within(part))?;
                Ok(parsed.get_or_init(|| Parsed {
                    xml: &text.xml,
                    members: text.members.as_ref(),
                    document,
                    arrays,
                    rows,
                }))
            }
        }
    }
}
