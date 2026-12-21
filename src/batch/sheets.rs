//! The worksheet parts a batch's writes to one cell land in, each read and
//! parsed once for the whole batch rather than once for each operation
//! (#168).
//!
//! Every operation is handed the same text of a part, so that the byte
//! ranges of their splices all mean the same thing ([`super::Opened::read_sheet`]).
//! Parsing it again for each operation cost the batch time growing with the
//! square of its size, since on the two passes the text is the part's
//! skeleton, and the skeleton holds every row the batch names.
//!
//! Each part is read when an operation first asks for it and not before, so a
//! batch fails where it failed when each operation read its own: on the
//! operation that first meets a part that cannot be read. The text is copied
//! out of the [`super::Opened`] that holds it, because the operations after
//! it still read other parts through that.

use std::cell::OnceCell;
use std::io::{Read, Seek};

use roxmltree::Document;

use super::Opened;
use crate::array_formulas::ArrayFormulas;
use crate::error::{Error, Result};
use crate::target::Resolution;
use crate::worksheet::{self, Members, Rows};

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
    /// Room for each part that `land_at` names, none of them read yet.
    pub(crate) fn of(land_at: &[Option<Resolution>]) -> Self {
        let mut parts: Vec<(String, OnceCell<Text>)> = Vec::new();
        for at in land_at.iter().flatten() {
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
    pub rows: Rows,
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
                let rows = Rows::of(&document).map_err(|err| err.within(part))?;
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
