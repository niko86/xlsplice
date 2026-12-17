//! A worksheet part written in two passes over it as the container holds it,
//! neither of which holds the part or a tree of it (ADR-0012).
//!
//! The first pass walks the part once and keeps of it only the rows a write
//! lands in: every row a write names, the first row above each, which is the
//! row a row put in goes in front of, every row a range clear spans, and the
//! rows that carry what a guard asks the whole sheet about (an array formula
//! or data table, whose spill cells hold no formula of their own; and, where
//! a range is cleared, every member of a shared formula, since whether the
//! range takes a group whole turns on all of them). With the sheet data's own
//! tags, and the worksheet envelope the walker already keeps, those rows make
//! the _skeleton_: a worksheet part in its own right, small, which the write
//! path reads exactly as it reads a whole part, by the tree. So every
//! operation, guard and settlement decides what it always decided, by the
//! same code, and the splices it answers with are byte ranges of the
//! skeleton.
//!
//! Each piece of the skeleton is a run of the part's own bytes, so each
//! splice is moved back onto the part by the piece it lands in. An insertion
//! at the seam between two pieces goes in front of the later one: a row put
//! in before the first row above it, or a row appended at the end of the
//! sheet data, after every row the skeleton left out.
//!
//! The second pass copies the part through into the rebuilt package and
//! applies the moved splices as the bytes pass: [`Spliced`] is the one place
//! that is done. It decides nothing. It checks that the bytes each splice
//! replaces are the bytes the first pass saw there, and fails as `internal`
//! where they are not or where the part ends before a splice was reached; the
//! package, for its own part, holds the part to the CRC-32 and size the first
//! pass read it with ([`crate::package::Package::rebuild`]).
//!
//! A part the walker hands back to the tree, or whose rows or cells it cannot
//! place, is no skeleton's: [`skeleton`] answers `None`, and the part is read
//! whole and written as every part was before the two passes, which is also
//! where what is wrong with it is reported, in the words it always was. Two
//! more are read whole for what a skeleton cannot reproduce: a row that
//! declares no number, whose number is the row before it plus one, so that a
//! skeleton leaving that row out would count it wrongly; and sheet data
//! holding anything between its rows, such as the whitespace of a part
//! written indented, which a row put in copies from the row it goes beside
//! and which a skeleton joining its rows end to end does not hold. Excel
//! numbers every row and writes nothing between them.

use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::ops::Range;

use crate::error::{Error, Result};
use crate::package::Through;
use crate::reference::Area;
use crate::splice::Splice;
use crate::walk::{self, CellElement, Piece, RowElement, Visit, Walked};
use crate::worksheet;

/// Which rows of one worksheet part the first pass keeps, from what the
/// batch's operations name in it.
#[derive(Debug, Clone, Default)]
pub struct Keep {
    /// Rows a write names a cell in.
    rows: BTreeSet<u32>,
    /// The first rows of each range clear and the last, both included.
    spans: Vec<(u32, u32)>,
    /// Rows the first row above is wanted of.
    above: BTreeSet<u32>,
    /// Whether a range is cleared, so that every shared formula's members are
    /// wanted.
    shared: bool,
}

impl Keep {
    /// A write to one cell of row `row`: the row, wherever the part holds
    /// it, and the first row above it, which is where the row goes if the
    /// part holds none.
    pub fn cell(&mut self, row: u32) {
        self.rows.insert(row);
        self.above.insert(row);
    }

    /// A clear of `area`: every row it spans, and every row holding a member
    /// of a shared formula.
    pub fn range(&mut self, area: Area) {
        self.spans
            .push((area.anchor().row(), area.far_corner().row()));
        self.shared = true;
    }

    fn names(&self, row: u32) -> bool {
        self.rows.contains(&row)
            || self
                .spans
                .iter()
                .any(|(first, last)| (*first..=*last).contains(&row))
    }
}

/// What the first pass kept of a worksheet part, as a worksheet part of its
/// own, and where in the part each piece of it came from.
#[derive(Debug)]
pub struct Skeleton {
    text: String,
    pieces: Vec<Kept>,
}

/// One piece of a skeleton: where it starts in the skeleton and in the part,
/// and how long it is in both.
#[derive(Debug, Clone, Copy)]
struct Kept {
    at: usize,
    from: u64,
    len: usize,
}

/// One splice moved back onto the part: the bytes of the part it replaces,
/// which the second pass checks are still there, and what goes in their
/// place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// Where in the part, decompressed, the replacement lands.
    pub range: Range<u64>,
    /// The part's bytes over that range, as the first pass read them.
    pub was: Vec<u8>,
    /// What goes there.
    pub text: String,
    /// Where it goes among the splices inserting at the same byte.
    order: u32,
}

/// Walk the worksheet part `part` and keep what `keep` asks for, or `None`
/// where the part is to be read whole, by the tree.
///
/// `None` is also the answer to a part the walker reads but whose rows or
/// cells it cannot place, and to one that declares a row without its number:
/// the tree reads it whole and says what it always said of it.
pub fn skeleton(part: impl Read, keep: &Keep) -> Option<Skeleton> {
    let mut keeping = Keeping {
        keep,
        above: keep.above.clone(),
        number: 0,
        column: 0,
        keeping: false,
        pieces: Vec::new(),
    };
    let Ok(Walked::Done {
        envelope,
        failure: None,
    }) = walk::walk(part, &mut keeping)
    else {
        return None;
    };
    Skeleton::of(&envelope, keeping.pieces)
}

impl Skeleton {
    /// The envelope the walker kept, with the sheet data's pieces put in
    /// where its root element closes. Where the root kept none, it never
    /// opened a `<sheetData>`, and the envelope is the whole of it.
    fn of(envelope: &str, kept: Vec<(u64, Vec<u8>)>) -> Option<Self> {
        let close = match kept.is_empty() {
            true => envelope.len(),
            false => envelope.rfind("</")?,
        };
        let mut text = String::with_capacity(
            envelope.len() + kept.iter().map(|(_, bytes)| bytes.len()).sum::<usize>(),
        );
        text.push_str(&envelope[..close]);
        let mut pieces = Vec::with_capacity(kept.len());
        for (from, bytes) in kept {
            pieces.push(Kept {
                at: text.len(),
                from,
                len: bytes.len(),
            });
            text.push_str(std::str::from_utf8(&bytes).ok()?);
        }
        text.push_str(&envelope[close..]);
        // The walker reads only what the tree's parser would take, so this
        // parses; were it not to, the tree is what says why.
        worksheet::parsed(&text).ok()?;
        Some(Skeleton { text, pieces })
    }

    /// The skeleton's text, which the write path reads as it would the
    /// whole part's.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// `splices`, byte ranges of the skeleton, moved back onto the part, in
    /// the order the part holds them.
    pub fn planned(&self, splices: &[Splice]) -> Result<Vec<Planned>> {
        let mut planned = splices
            .iter()
            .map(|splice| self.moved(splice))
            .collect::<Result<Vec<_>>>()?;
        planned.sort_by_key(|planned| (planned.range.start, planned.range.end, planned.order));
        Ok(planned)
    }

    /// One splice moved back onto the part, by the piece it lands in.
    ///
    /// A splice lands inside one piece, or, being an insertion, at the front
    /// of one or at the end of the last: an insertion at a seam goes in
    /// front of the later piece. Anything else was not worked out from what
    /// the first pass kept.
    fn moved(&self, splice: &Splice) -> Result<Planned> {
        let Range { start, end } = splice.range;
        let piece = self
            .pieces
            .iter()
            .find(|piece| piece.at <= start && start < piece.at + piece.len)
            .or_else(|| {
                self.pieces
                    .last()
                    .filter(|last| start == end && start == last.at + last.len)
            })
            .filter(|piece| end <= piece.at + piece.len)
            .ok_or_else(|| {
                Error::internal(format!(
                    "a splice over {start}..{end} of the rows kept of a worksheet part lands \
                     outside them"
                ))
            })?;
        let moved = |at: usize| piece.from + (at - piece.at) as u64;
        Ok(Planned {
            range: moved(start)..moved(end),
            was: self.text.as_bytes()[start..end].to_vec(),
            text: splice.text.clone(),
            order: splice.order(),
        })
    }
}

/// The second pass over a worksheet part: the part as stored, `planned`
/// applied as it passes, for the rebuild to write as it reads. `part` names
/// it in what a failure says.
pub fn through(part: String, planned: Vec<Planned>) -> Through {
    Box::new(move |stored, out| {
        fed(&mut Spliced::new(stored, &planned), out).map_err(|err| {
            Error::internal(format!(
                "{part}: the second pass over it met what the first did not: {err}. \
                 Nothing was written."
            ))
        })
    })
}

/// The fewest bytes the compressor is offered at a time while the part has
/// that many left: more than one call to it can take in.
///
/// A part handed over whole is compressed by one `write_all`, which offers
/// the compressor everything left on every call; offered less, it compresses
/// the same text to other bytes, and a streamed part must come out as the
/// tree's does, byte for byte. One call stops once its output buffer is
/// full, 32 KiB (`flate2`'s `zio::Writer`), and deflate packs at most 1,032
/// bytes into one byte, a match being at most 258 bytes long and taking at
/// least a bit for its length and a bit for its distance (RFC 1951, 3.2.5);
/// so one call takes in at most 33,816,576 bytes. Offered at least this
/// much, the compressor is never offered less than it would take, and every
/// call goes as it would have.
///
/// Measured on the container crate's deflate on 2026-12-17, with a probe
/// that was not kept: a part fed in pieces of 7 bytes, 8 KiB, 32 KiB or
/// 64 KiB came out of the compressor other than the same part written
/// whole, once it was more than about 100 KB long; one call took in
/// 33,816,576 bytes of a part of one repeated byte; and a part fed through
/// [`fed`] with this floor came out the same as one written whole, where
/// the same with a floor of 1 or 8 MiB did not. The corpus suite holds every
/// write to the tree's bytes, which is what says this still holds after the
/// container crate moves.
const LEAST: usize = 34 << 20;

/// What the buffer grows to: [`LEAST`], and a quarter more, so that moving
/// what is left of it to its front is done once for every quarter read.
const ROOM: usize = LEAST + LEAST / 4;

/// Copy `from` into `out`, offering `out` everything left of it on every
/// call or at least [`LEAST`] bytes, as one `write_all` of the whole would.
/// The buffer grows only as far as the part needs it to, up to [`ROOM`].
fn fed(from: &mut impl Read, out: &mut dyn Write) -> io::Result<()> {
    let mut buffer = vec![0; 64 << 10];
    let (mut start, mut filled, mut ended) = (0, 0, false);
    loop {
        while !ended && filled - start < LEAST {
            if filled == buffer.len() {
                match buffer.len() < ROOM {
                    true => buffer.resize((buffer.len() * 2).min(ROOM), 0),
                    false => {
                        buffer.copy_within(start..filled, 0);
                        filled -= start;
                        start = 0;
                    }
                }
            }
            match from.read(&mut buffer[filled..]) {
                Ok(0) => ended = true,
                Ok(read) => filled += read,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err),
            }
        }
        if start == filled {
            return Ok(());
        }
        match out.write(&buffer[start..filled]) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(wrote) => start += wrote,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

/// A worksheet part read as it is stored with `planned` applied: the bytes
/// outside every planned range as they pass, and each planned range's text in
/// place of what it covers.
///
/// What a planned range covers is held to the bytes the first pass saw there,
/// and the part must reach every planned range; either failing is a read
/// error, since the part is not the part the plan was made of.
pub struct Spliced<'p, R> {
    stored: R,
    planned: &'p [Planned],
    /// The planned range being applied, or the next to be.
    next: usize,
    /// How many bytes of the part have been read.
    at: u64,
    state: State,
}

/// Where a [`Spliced`] is: copying the part, writing a planned range's text,
/// or reading past what the range covers.
#[derive(Debug, Clone, Copy)]
enum State {
    Copying,
    Writing(usize),
    Passing(usize),
}

impl<'p, R: Read> Spliced<'p, R> {
    /// `stored` with `planned`, in the order the part holds them, applied.
    pub fn new(stored: R, planned: &'p [Planned]) -> Self {
        Spliced {
            stored,
            planned,
            next: 0,
            at: 0,
            state: State::Copying,
        }
    }
}

/// A read failure saying the part is not the one the plan was made of.
fn unplanned(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

impl<R: Read> Read for Spliced<'_, R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        if into.is_empty() {
            return Ok(0);
        }
        loop {
            match self.state {
                State::Copying => {
                    let next = self
                        .planned
                        .get(self.next)
                        .map(|planned| planned.range.start);
                    match next {
                        Some(start) if start < self.at => {
                            return Err(unplanned(format!("two edits overlap at byte {start}")));
                        }
                        Some(start) if start == self.at => {
                            self.state = State::Writing(0);
                            continue;
                        }
                        _ => {}
                    }
                    let room = next.map_or(into.len(), |start| {
                        into.len()
                            .min(usize::try_from(start - self.at).unwrap_or(usize::MAX))
                    });
                    let read = self.stored.read(&mut into[..room])?;
                    if read == 0 && next.is_some() {
                        return Err(unplanned(format!(
                            "the part ends at byte {}, before an edit at byte {}",
                            self.at,
                            next.unwrap_or_default()
                        )));
                    }
                    self.at += read as u64;
                    return Ok(read);
                }
                State::Writing(written) => {
                    let text = self.planned[self.next].text.as_bytes();
                    if written == text.len() {
                        self.state = State::Passing(0);
                        continue;
                    }
                    let count = into.len().min(text.len() - written);
                    into[..count].copy_from_slice(&text[written..written + count]);
                    self.state = State::Writing(written + count);
                    return Ok(count);
                }
                State::Passing(passed) => {
                    let was = &self.planned[self.next].was;
                    if passed == was.len() {
                        self.next += 1;
                        self.state = State::Copying;
                        continue;
                    }
                    let mut scratch = [0; 4096];
                    let want = scratch.len().min(was.len() - passed);
                    let read = self.stored.read(&mut scratch[..want])?;
                    if read == 0 || scratch[..read] != was[passed..passed + read] {
                        return Err(unplanned(format!(
                            "the bytes at {} are not the ones an edit was planned over",
                            self.at
                        )));
                    }
                    self.at += read as u64;
                    self.state = State::Passing(passed + read);
                }
            }
        }
    }
}

/// The first pass's visitor: which rows to keep, decided as each passes.
struct Keeping<'k> {
    keep: &'k Keep,
    /// The rows the first row above is still wanted of.
    above: BTreeSet<u32>,
    number: u32,
    column: u32,
    /// Whether the row open is kept.
    keeping: bool,
    pieces: Vec<(u64, Vec<u8>)>,
}

impl Visit for Keeping<'_> {
    fn wants_cells(&self) -> bool {
        true
    }

    fn keeps(&self) -> bool {
        true
    }

    fn row(&mut self, row: &RowElement) -> Result<()> {
        if row.r.is_none() {
            return Err(Error::internal(
                "a row declaring no number is read by the tree".to_owned(),
            ));
        }
        self.number = row.number(self.number)?;
        self.column = 0;
        // Every row still waiting for the first row above it that is below
        // this one has found it: this one.
        let waiting = self.above.split_off(&self.number);
        let first_above = !std::mem::replace(&mut self.above, waiting).is_empty();
        self.keeping = self.keep.names(self.number) || first_above;
        Ok(())
    }

    fn cell(&mut self, cell: &mut CellElement) -> Result<()> {
        let at = cell.address(self.column, self.number)?;
        self.column = at.column();
        self.keeping |= match cell.formula_type() {
            Some("array" | "dataTable") => true,
            Some("shared") => self.keep.shared,
            _ => false,
        };
        Ok(())
    }

    fn kept(&mut self, piece: Piece, range: Range<u64>, bytes: &[u8]) -> Result<()> {
        if range.end - range.start != bytes.len() as u64 {
            return Err(Error::internal(format!(
                "the walker kept {} bytes of a piece over {}..{}",
                bytes.len(),
                range.start,
                range.end
            )));
        }
        match piece {
            // A row put in takes its indent from the whitespace in front of
            // the row it goes beside, which a skeleton joining its rows end
            // to end does not hold.
            Piece::Between => Err(Error::internal(
                "a part holding more than rows in its sheet data is read by the tree".to_owned(),
            )),
            Piece::SheetData => {
                self.pieces.push((range.start, bytes.to_vec()));
                Ok(())
            }
            Piece::Row => {
                if self.keeping {
                    self.pieces.push((range.start, bytes.to_vec()));
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::error::ErrorCode;

    /// A worksheet part with an envelope section on either side of its
    /// sheet data, the one after it longer than everything before it, as an
    /// `extLst` is in a template Excel wrote: the skeleton puts the sections
    /// it keeps in front of the sheet data, so its rows sit further in than
    /// the part's do.
    const PART: &str = concat!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<dimension ref="A1:A9"/><sheetData>"#,
        r#"<row r="1"><c r="A1"><v>1</v></c></row>"#,
        r#"<row r="4"><c r="A4"><v>4</v></c></row>"#,
        r#"<row r="6"><c r="A6"><v>6</v></c></row>"#,
        r#"<row r="9"><c r="A9"><v>9</v></c></row>"#,
        r#"</sheetData><extLst><ext uri="{a long uri, longer than all of the part before the sheet data}"/></extLst></worksheet>"#
    );

    /// The skeleton of [`PART`] keeping what `keep` asks for.
    fn kept(keep: &Keep) -> Skeleton {
        skeleton(PART.as_bytes(), keep).expect("the walker reads the part")
    }

    /// The part as the second pass writes it, with `splices` of `skeleton`.
    fn written(skeleton: &Skeleton, splices: &[Splice]) -> io::Result<String> {
        let planned = skeleton
            .planned(splices)
            .expect("the splices land in what was kept");
        let mut out = String::new();
        Spliced::new(PART.as_bytes(), &planned).read_to_string(&mut out)?;
        Ok(out)
    }

    /// The splice replacing the only `from` in the skeleton with `to`.
    fn replacing(skeleton: &Skeleton, from: &str, to: &str) -> Splice {
        let at = skeleton.text().find(from).expect("the skeleton holds it");
        Splice::new(at..at + from.len(), to)
    }

    #[test]
    fn the_skeleton_keeps_the_rows_named_and_the_first_row_above_each() {
        let mut keep = Keep::default();
        keep.cell(4);
        keep.cell(7);

        let text = kept(&keep).text().to_owned();

        assert!(text.contains(r#"<row r="4">"#), "the row named: {text}");
        assert!(text.contains(r#"<row r="6">"#), "the first above 4: {text}");
        assert!(text.contains(r#"<row r="9">"#), "the first above 7: {text}");
        assert!(!text.contains(r#"<row r="1">"#), "and no other: {text}");
        assert!(
            text.contains("<extLst>"),
            "with the envelope the walker keeps"
        );
    }

    #[test]
    fn a_splice_of_a_kept_row_lands_where_the_row_is_in_the_part() {
        let mut keep = Keep::default();
        keep.cell(4);
        let skeleton = kept(&keep);

        let out = written(&skeleton, &[replacing(&skeleton, "<v>4</v>", "<v>40</v>")])
            .expect("the part is as planned");

        assert_eq!(
            out,
            PART.replace(r#"<c r="A4"><v>4</v></c>"#, r#"<c r="A4"><v>40</v></c>"#)
        );
    }

    /// A row put in goes in front of the first row above it, after every
    /// row the skeleton left out between.
    #[test]
    fn an_insertion_at_a_seam_goes_in_front_of_the_later_piece() {
        let mut keep = Keep::default();
        keep.cell(4);
        keep.cell(7);
        let skeleton = kept(&keep);
        let at = skeleton
            .text()
            .find(r#"<row r="9">"#)
            .expect("the first row above 7 was kept");

        let out = written(&skeleton, &[Splice::new(at..at, r#"<row r="7"/>"#)])
            .expect("the part is as planned");

        assert!(
            out.contains(r#"<v>6</v></c></row><row r="7"/><row r="9">"#),
            "{out}"
        );
    }

    #[test]
    fn a_part_that_is_not_the_one_planned_over_fails_the_second_pass() {
        let mut keep = Keep::default();
        keep.cell(4);
        let skeleton = kept(&keep);
        let planned = skeleton
            .planned(&[replacing(&skeleton, "<v>4</v>", "<v>40</v>")])
            .expect("the splice lands in what was kept");
        let mut out = Vec::new();

        let other = PART.replace("<v>4</v>", "<v>5</v>");
        let changed =
            through("sheet.xml".to_owned(), planned.clone())(&mut other.as_bytes(), &mut out)
                .expect_err("the bytes planned over are not there");
        let short = &PART[..PART.find(r#"<row r="4">"#).expect("row 4")];
        let ended = through("sheet.xml".to_owned(), planned)(&mut short.as_bytes(), &mut out)
            .expect_err("the part ends before the edit");

        for err in [changed, ended] {
            assert_eq!(err.code(), ErrorCode::Internal, "{err}");
            assert!(err.message().starts_with("sheet.xml: "), "{err}");
        }
    }

    /// Splices that do not land inside what was kept were not worked out
    /// from it, which is a fault in whatever worked them out.
    #[test]
    fn a_splice_outside_the_kept_rows_is_an_internal_failure() {
        let skeleton = kept(&Keep::default());

        let err = skeleton
            .planned(&[replacing(&skeleton, "<extLst>", "<extLst> ")])
            .expect_err("the envelope is no piece of the sheet data");

        assert_eq!(err.code(), ErrorCode::Internal);
    }
}
