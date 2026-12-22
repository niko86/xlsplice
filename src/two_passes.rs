//! A worksheet part written in two passes over it as the container holds it,
//! neither of which holds the part or a tree of it (ADR-0012).
//!
//! The first pass walks the part once and keeps of it only the rows a write
//! lands in: every row a write names, the first row above each, which is the
//! row a row put in goes in front of, and the rows that carry an array
//! formula or a data table, whose spill cells hold no formula of their own,
//! so that a guard asking the whole sheet about them is answered. A range
//! clear or a _block_ keeps none of the rows it spans: it is a _sweep_
//! ([`crate::sweep`]), and what it needs of the sheet, each cell of the range
//! put through the sweep's rule, each shared formula's members outside it,
//! and for a block every cell it gives a value that the sheet does not hold,
//! each of them an _insertion_, is counted as the rows pass, into its
//! [`Census`], a block's file being read a row at a time beside them. A
//! formula written over a range is swept as a block is, its rows giving
//! every cell of the range a value, and its census also notes the highest
//! shared group the sheet holds, which it takes its own group above. No two
//! sweeps of a part hold one cell, since each pass hands a cell to the first
//! range holding it; the batch refuses operations whose ranges meet, and
//! [`Keep::range`] fails a plan that breaks the rule all the same. The
//! walk also counts, of every shared group, whether more than one cell of
//! the part carries it ([`worksheet::Members`]), which a write to a master
//! asks and no row kept can answer (#157). Where a write promotes (#156),
//! it also keeps the row of the member it promotes, which no operation names:
//! the first member of the master's group, in part order, that the batch
//! names nowhere, found as the walk meets it once it has met the master
//! ([`worksheet::Members`]). A member to promote that comes before its
//! master in part order has passed unkept by then, so that part is read by
//! the tree; Excel writes a master before its children. With
//! the sheet data's own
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
//! A row another operation puts in (a single `set` of a cell the sheet does
//! not hold) is a splice, and a block never splices a row: it puts one in
//! only where the second pass, reading the part with every splice applied,
//! meets no row of that number. So where both give values in one row the
//! sheet does not hold, the second pass meets the row the splice put in and
//! puts the block's cells into it, as into a row the sheet holds, and the row
//! goes in once, holding both, in column order, as a batch of single-cell
//! writes puts it in. Two blocks giving values in one such row put it in
//! together, a row at a time.
//!
//! The second pass copies the part through into the rebuilt package and
//! applies the moved splices as the bytes pass: [`Spliced`] is the one place
//! that is done. Where a range is swept, the walker reads what [`Spliced`]
//! gives, and each cell of the range is written as the sweep's rule leaves
//! it as it passes ([`swept`]). A block's insertions are written as the
//! walker passes the place each goes: a cell into the row it is missing
//! from as the row closes, a row the part does not hold in front of the
//! first row of a greater number, and the rows after the last in front of
//! the sheet data's end tag, opening the element where it is empty. The rows
//! a block puts in are never kept in the skeleton, so a block of a hundred
//! thousand new rows holds one at a time. The second pass decides nothing.
//! It checks that the bytes each splice replaces are the bytes the first
//! pass saw there, and that the sweep met the cells the first pass counted
//! and put in the cells it counted as put in, and fails as `internal` where
//! they are not or where the part ends before a splice was reached; the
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

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::ops::Range;
use std::sync::Arc;

use roxmltree::{Document, Node};

use crate::error::{Error, Result};
use crate::package::Through;
use crate::reference::{Area, Cell};
use crate::splice::{self, Splice};
use crate::sweep::{self, Cells, Census, Rows, Rule};
use crate::walk::{self, CellElement, Piece, Reading, RowElement, Visit, Walked};
use crate::worksheet::{self, Members, NamedCells, NewCell};

/// Which rows of one worksheet part the first pass keeps, from what the
/// batch's operations name in it.
#[derive(Debug, Clone, Default)]
pub struct Keep {
    /// Rows a write names a cell in.
    rows: BTreeSet<u32>,
    /// Rows the first row above is wanted of.
    above: BTreeSet<u32>,
    /// The ranges swept, each with its rule, each counted into a census of
    /// its own.
    ranges: Vec<(Area, Rule)>,
    /// The masters a write promotes from, each asked after as every cell
    /// carrying a shared group passes.
    promoting: BTreeSet<Cell>,
    /// Where a write promotes, every cell the batch names in the part.
    named: Option<Arc<NamedCells>>,
}

impl Keep {
    /// A write to one cell of row `row`: the row, wherever the part holds
    /// it, and the first row above it, which is where the row goes if the
    /// part holds none.
    pub fn cell(&mut self, row: u32) {
        self.rows.insert(row);
        self.above.insert(row);
    }

    /// A write to the master `master` promoting another member, where the
    /// batch names the cells `named` of the part: the master's row as for
    /// any write, and the row of the member promoted once the walk finds it.
    pub fn promote(&mut self, master: Cell, named: Arc<NamedCells>) {
        self.cell(master.row());
        self.promoting.insert(master);
        self.named = Some(named);
    }

    /// A sweep of `area` by `rule`, a range clear or a block: no row is
    /// kept for it, and its census is taken as the walk passes.
    /// Fails as `internal` where `area` meets a range already planned,
    /// since no two sweeps of a part hold one cell (see the module comment).
    pub fn range(&mut self, area: Area, rule: Rule) -> Result<()> {
        if let Some((planned, _)) = self
            .ranges
            .iter()
            .find(|(planned, _)| planned.overlap(area).is_some())
        {
            return Err(Error::internal(format!(
                "range {} is planned to be swept over range {}, which another sweep of the \
                 part holds cells of",
                area.a1(),
                planned.a1()
            )));
        }
        self.ranges.push((area, rule));
        Ok(())
    }
}

/// What the first pass kept of a worksheet part, as a worksheet part of its
/// own, and where in the part each piece of it came from.
#[derive(Debug)]
pub struct Skeleton {
    text: String,
    pieces: Vec<Kept>,
    /// Each range swept, and what the walk counted of it.
    censuses: Vec<(Area, Census)>,
    /// Which shared groups more than one cell of the whole part carries.
    members: Members,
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
///
/// So is one holding a cell of a range swept that the sweep's rule cannot
/// read, or reads as wrong, such as a formula of a type there is none of,
/// and one whose rows a block's file cannot be read beside: the tree reads
/// the part whole and refuses it in the words it always did.
pub fn skeleton(part: impl Read, keep: &Keep) -> Option<Skeleton> {
    let rows = keep
        .ranges
        .iter()
        .map(|(area, rule)| rule.rows(*area))
        .collect::<Result<Vec<_>>>()
        .ok()?;
    let mut keeping = Keeping {
        rows,
        keep,
        above: keep.above.clone(),
        number: 0,
        column: 0,
        keeping: false,
        pieces: Vec::new(),
        root: String::new(),
        censuses: vec![Census::default(); keep.ranges.len()],
        swept: Vec::new(),
        members: Members::new(keep.named.clone()),
        promoting: BTreeSet::new(),
        passed: BTreeSet::new(),
    };
    let Ok(Walked::Done {
        envelope,
        failure: None,
    }) = walk::walk(part, &mut keeping)
    else {
        return None;
    };
    if keeping
        .promoting
        .intersection(&keeping.passed)
        .next()
        .is_some()
    {
        return None;
    }
    for ((rows, (area, _)), census) in keeping
        .rows
        .iter_mut()
        .zip(&keep.ranges)
        .zip(&mut keeping.censuses)
    {
        if let Some(rows) = rows {
            rows.finish(|row, fields| census.missing_in(*area, row, fields, |_| false))
                .ok()?;
        }
    }
    let mut skeleton = Skeleton::of(&envelope, keeping.pieces, keeping.members)?;
    skeleton.censuses = keep
        .ranges
        .iter()
        .map(|(area, _)| *area)
        .zip(keeping.censuses)
        .collect();
    for (_, census) in &mut skeleton.censuses {
        census.done();
    }
    Some(skeleton)
}

impl Skeleton {
    /// The envelope the walker kept, with the sheet data's pieces put in
    /// where its root element closes. Where the root kept none, it never
    /// opened a `<sheetData>`, and the envelope is the whole of it.
    /// `members` is what the walk counted of the whole part's shared groups,
    /// which the rows kept cannot say.
    fn of(envelope: &str, kept: Vec<(u64, Vec<u8>)>, members: Members) -> Option<Self> {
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
        Some(Skeleton {
            text,
            pieces,
            censuses: Vec::new(),
            members,
        })
    }

    /// What the walk counted of the range `area`, taken out: each range is
    /// one operation's, which asks for it once.
    pub fn census(&mut self, area: Area) -> Option<Census> {
        let at = self.censuses.iter().position(|(range, _)| *range == area)?;
        Some(self.censuses.swap_remove(at).1)
    }

    /// The skeleton's text, which the write path reads as it would the
    /// whole part's.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Which shared groups more than one cell of the whole part carries,
    /// which the skeleton's text cannot say, since it leaves rows out.
    pub fn members(&self) -> &Members {
        &self.members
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
    ///
    /// The pieces lie end to end in the skeleton, in order, so the piece is
    /// the last one starting at or before the splice, found by halving them:
    /// a batch of many writes keeps a row for each, and going through every
    /// piece for every splice grew with the square of the batch (#178). End
    /// to end, a splice starting at a seam starts the later piece, and one
    /// ending inside the piece found starts inside it too, or is an
    /// insertion at the end of the last.
    fn moved(&self, splice: &Splice) -> Result<Planned> {
        let Range { start, end } = splice.range;
        let after = self.pieces.partition_point(|piece| piece.at <= start);
        let piece = after
            .checked_sub(1)
            .map(|within| &self.pieces[within])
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
/// applied as it passes and every range of `ranges` swept, for the rebuild
/// to write as it reads. Each range carries what the first pass counted of
/// it, which the sweep is held to. `part` names it in what a failure says.
pub fn through(part: String, planned: Vec<Planned>, ranges: Vec<Cells>) -> Through {
    Box::new(move |stored, out| {
        let mut fed = Fed::new(out);
        let spliced = Spliced::new(stored, &planned);
        let written = match ranges.is_empty() {
            true => copied(spliced, &mut fed).map_err(|err| err.to_string()),
            false => swept(spliced, &ranges, &mut |bytes| fed.push(bytes))
                .map_err(|err| err.message().to_owned()),
        };
        written
            .and_then(|()| fed.finish().map_err(|err| err.to_string()))
            .map_err(|err| {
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
/// [`Fed`] with this floor came out the same as one written whole, where
/// the same with a floor of 1 or 8 MiB did not. The corpus suite holds every
/// write to the tree's bytes, which is what says this still holds after the
/// container crate moves.
const LEAST: usize = 34 << 20;

/// What a pass hands the part it writes to, a piece at a time.
pub type Out<'o> = dyn FnMut(&[u8]) -> io::Result<()> + 'o;

/// Everything `from` holds, handed to `fed` as it is read.
fn copied(mut from: impl Read, fed: &mut Fed) -> io::Result<()> {
    let mut chunk = vec![0; 64 << 10];
    loop {
        match from.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(read) => fed.push(&chunk[..read])?,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

/// What a part is written into on its way to the compressor: held until
/// [`LEAST`] bytes are waiting, then offered all of them, so that every call
/// goes as one `write_all` of the whole part would have made it, however
/// the part arrived. What is held is at most [`LEAST`] and a quarter more,
/// with what arrived last.
pub struct Fed<'o> {
    out: &'o mut dyn Write,
    buffer: Vec<u8>,
    /// How much of the buffer the compressor has taken.
    start: usize,
}

impl<'o> Fed<'o> {
    pub fn new(out: &'o mut dyn Write) -> Self {
        Fed {
            out,
            buffer: Vec::with_capacity(64 << 10),
            start: 0,
        }
    }

    /// `bytes`, next in the part.
    pub fn push(&mut self, bytes: &[u8]) -> io::Result<()> {
        // Moving what is left to the front is done once for every quarter
        // of [`LEAST`] taken.
        if self.start > LEAST / 4 {
            self.buffer.drain(..self.start);
            self.start = 0;
        }
        self.buffer.extend_from_slice(bytes);
        while self.buffer.len() - self.start >= LEAST {
            self.offer()?;
        }
        Ok(())
    }

    /// The part has ended: everything left is offered, as the end of one
    /// `write_all` offers it.
    pub fn finish(mut self) -> io::Result<()> {
        while self.start < self.buffer.len() {
            self.offer()?;
        }
        Ok(())
    }

    fn offer(&mut self) -> io::Result<()> {
        match self.out.write(&self.buffer[self.start..]) {
            Ok(0) => Err(io::ErrorKind::WriteZero.into()),
            Ok(wrote) => {
                self.start += wrote;
                Ok(())
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(err) => Err(err),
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

/// The first pass's visitor: which rows to keep, decided as each passes, and
/// what each range swept comes to, counted as it passes.
struct Keeping<'k> {
    keep: &'k Keep,
    /// For each of the keep's ranges that is a block, its file, read in step
    /// with the rows.
    rows: Vec<Option<Rows>>,
    /// The rows the first row above is still wanted of.
    above: BTreeSet<u32>,
    number: u32,
    column: u32,
    /// Whether the row open is kept.
    keeping: bool,
    pieces: Vec<(u64, Vec<u8>)>,
    /// The start tag of the part's root element, which the cells of a range
    /// are read under.
    root: String,
    /// One census for each of the keep's ranges, in the same order.
    censuses: Vec<Census>,
    /// The cells of the row open inside a range: which range, which cell,
    /// and where its element sits in the part.
    swept: Vec<(usize, Cell, Range<u64>)>,
    /// Which shared groups more than one cell of the part carries, and
    /// where a write promotes, the members of each the batch leaves.
    members: Members,
    /// The groups of the masters met that a write promotes from.
    promoting: BTreeSet<u32>,
    /// The groups whose first member left was met, in a row not kept,
    /// before any master a write promotes from.
    passed: BTreeSet<u32>,
}

impl Visit for Keeping<'_> {
    fn wants_cells(&self) -> bool {
        true
    }

    fn keeps(&self) -> bool {
        true
    }

    fn root(&mut self, tag: &[u8]) -> Result<()> {
        self.root = root_tag(tag)?;
        Ok(())
    }

    fn row(&mut self, row: &RowElement) -> Result<()> {
        if row.r.is_none() {
            return Err(Error::internal(
                "a row declaring no number is read by the tree".to_owned(),
            ));
        }
        self.number = row.number(self.number)?;
        self.column = 0;
        self.swept.clear();
        // Every row still waiting for the first row above it that is below
        // this one has found it: this one.
        let waiting = self.above.split_off(&self.number);
        let first_above = !std::mem::replace(&mut self.above, waiting).is_empty();
        self.keeping = self.keep.rows.contains(&self.number) || first_above;
        // A block's file is read on to this row, and each row of it bound
        // for a row the sheet does not hold is a row of cells it does not,
        // each given a value counted as put in.
        let number = self.number;
        for ((rows, (area, _)), census) in self
            .rows
            .iter_mut()
            .zip(&self.keep.ranges)
            .zip(&mut self.censuses)
        {
            let Some(rows) = rows.as_mut().filter(|_| spans(*area, number)) else {
                continue;
            };
            rows.to(number, |row, fields| {
                census.missing_in(*area, row, fields, |_| false)
            })?;
        }
        Ok(())
    }

    fn cell(&mut self, cell: &mut CellElement) -> Result<()> {
        let at = cell.address(self.column, self.number)?;
        self.column = at.column();
        self.keeping |= matches!(cell.formula_type(), Some("array" | "dataTable"));
        if let Some(group) = cell.shared_group() {
            let first_left = self.members.carried(group, at);
            if self.keep.promoting.contains(&at) {
                self.promoting.insert(group);
            }
            if first_left && self.promoting.contains(&group) {
                self.keeping = true;
            } else if first_left && !self.keeping {
                self.passed.insert(group);
            }
            for ((area, _), census) in self.keep.ranges.iter().zip(&mut self.censuses) {
                census.member(*area, group, at);
            }
        }
        if let Some(range) = self
            .keep
            .ranges
            .iter()
            .position(|(area, _)| area.contains(at))
        {
            self.swept.push((range, at, cell.range.clone()));
        }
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
                self.missing_in_row();
                if !self.swept.is_empty() {
                    let cells = self
                        .swept
                        .iter()
                        .map(|(which, at, cell)| {
                            Ok((
                                *at,
                                within(bytes, range.start, cell)?,
                                self.keep.ranges[*which]
                                    .1
                                    .written(&self.rows[*which], *at)?,
                            ))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let ruled = sweep::ruled_row(&self.root, &cells)?;
                    for ((range, at, _), (ruled, _)) in self.swept.iter().zip(ruled) {
                        let census = &mut self.censuses[*range];
                        match self.keep.ranges[*range].1 {
                            Rule::Group(_) => census.member_held(*at, &ruled),
                            _ => census.held(*at, &ruled),
                        }
                    }
                }
                if self.keeping {
                    self.pieces.push((range.start, bytes.to_vec()));
                }
                Ok(())
            }
        }
    }
}

impl Keeping<'_> {
    /// The row open has closed: for each block spanning it, every cell its
    /// file gives a value that the row does not hold, counted as put in.
    fn missing_in_row(&mut self) {
        let number = self.number;
        for (which, (rows, (area, _))) in self.rows.iter().zip(&self.keep.ranges).enumerate() {
            let census = &mut self.censuses[which];
            let Some(fields) = rows.as_ref().and_then(|rows| rows.current(number)) else {
                continue;
            };
            let mut held: Vec<u32> = self
                .swept
                .iter()
                .filter(|(range, _, _)| *range == which)
                .map(|(_, at, _)| at.column())
                .collect();
            held.sort_unstable();
            census.missing_in(*area, number, fields, |cell| {
                held.binary_search(&cell.column()).is_ok()
            });
        }
    }
}

/// Whether the range `area` spans sheet row `row`.
fn spans(area: Area, row: u32) -> bool {
    let area = area.top_left_first();
    (area.anchor().row()..=area.far_corner().row()).contains(&row)
}

/// The start tag of the part's root element, as text.
fn root_tag(tag: &[u8]) -> Result<String> {
    String::from_utf8(tag.to_vec())
        .map_err(|_| Error::internal("a root element's start tag is not text".to_owned()))
}

/// The text of the element at `cell`, a range of the part, out of `bytes`,
/// which are the part's from `from` on.
fn within<'b>(bytes: &'b [u8], from: u64, cell: &Range<u64>) -> Result<&'b str> {
    let start = usize::try_from(cell.start - from).ok();
    let end = usize::try_from(cell.end - from).ok();
    start
        .zip(end)
        .and_then(|(start, end)| bytes.get(start..end))
        .and_then(|cell| std::str::from_utf8(cell).ok())
        .ok_or_else(|| {
            Error::internal(format!(
                "a cell over {}..{} is not text the walker holds",
                cell.start, cell.end
            ))
        })
}

/// Sweep every range of `ranges` in the worksheet part `part` reads as,
/// handing `out` the part as the sweeps leave it, a piece at a time: the
/// second pass over a part a range is cleared or a block written in.
///
/// The walker reads the part, and what it reads is held until it can go out:
/// everything in front of a row goes out when the row opens, and a row
/// holding cells of a range when it closes, each of them replaced, as it
/// goes out, by the text the sweep's rule leaves it with ([`sweep::ruled_row`],
/// the function the first pass counted by), a block's file being read on to
/// each row as it opens. A row a block gives a value at a cell it does not
/// hold is written whole with the cell put in ([`sweep::inserted_into_row`]),
/// and the rows a block puts in go out as the place each goes passes. So
/// what is held is a row and what the walker has read ahead. Once every cell
/// the first pass counted has passed, and every cell it counted as put in
/// has gone out, nothing more is held.
///
/// Each range carries what the first pass counted of it. A range meeting
/// other cells, putting in other cells, or the rule answering otherwise, is
/// a part that is not the one the first pass read, and fails.
pub fn swept(part: impl Read, ranges: &[Cells], out: &mut Out) -> Result<()> {
    let rows = ranges
        .iter()
        .map(|cells| cells.rule.rows(cells.area))
        .collect::<Result<Vec<_>>>()?;
    let pending = RefCell::new(Pending {
        held: Vec::new(),
        start: 0,
        at: 0,
        holding: true,
        out,
        failed: None,
    });
    let inserting: usize = ranges.iter().map(|cells| cells.counted.inserted).sum();
    let mut sweeper = Sweeper {
        ranges,
        rows,
        pending: &pending,
        root: String::new(),
        number: 0,
        column: 0,
        row: Vec::new(),
        met: vec![Default::default(); ranges.len()],
        waiting: ranges.iter().map(|cells| cells.counted.held).sum(),
        inserting,
        keeps: inserting > 0,
    };
    if sweeper.waiting == 0 && sweeper.inserting == 0 {
        pending.borrow_mut().holding = false;
    }
    let walked = walk::walk(
        Holding {
            inner: part,
            pending: &pending,
        },
        &mut sweeper,
    );
    let met = std::mem::take(&mut sweeper.met);
    let mut pending = pending.into_inner();
    if let Some(failed) = pending.failed.take() {
        return Err(failed);
    }
    match walked {
        Ok(Walked::Done { failure: None, .. }) => {}
        Ok(Walked::Done {
            failure: Some(failure),
            ..
        }) => return Err(failure),
        Ok(Walked::Tree) => {
            return Err(Error::internal(
                "the walker no longer reads the part as the first pass did".to_owned(),
            ));
        }
        Err(err) => return Err(Error::internal(err.to_string())),
    }
    pending
        .send_all()
        .map_err(|err| Error::internal(err.to_string()))?;
    for (cells, met) in ranges.iter().zip(met) {
        if cells.counted != met {
            return Err(Error::internal(format!(
                "range {} was counted as {:?} and is swept as {met:?}",
                cells.area.a1(),
                cells.counted
            )));
        }
    }
    Ok(())
}

/// The bytes the walker has read and the second pass has not yet sent out,
/// shared between the reader the walker reads through and the visitor it
/// reports to.
struct Pending<'o> {
    held: Vec<u8>,
    /// How much of `held` has gone out.
    start: usize,
    /// Where in the part the first byte not yet gone out sits.
    at: u64,
    /// Whether bytes are held as they arrive, or go straight out.
    holding: bool,
    out: &'o mut Out<'o>,
    /// What went wrong, once something has: the walk is then stopped.
    failed: Option<Error>,
}

impl Pending<'_> {
    /// Bytes the walker has just read.
    fn arrived(&mut self, bytes: &[u8]) -> io::Result<()> {
        // Moving what is held to the front is done once for every megabyte
        // gone out.
        if self.start > 1 << 20 {
            self.held.drain(..self.start);
            self.start = 0;
        }
        self.held.extend_from_slice(bytes);
        match self.holding {
            true => Ok(()),
            false => self.send_all(),
        }
    }

    /// Everything in front of `to`, a place in the part, goes out.
    fn send(&mut self, to: u64) -> io::Result<()> {
        let count = self.count(to)?;
        (self.out)(&self.held[self.start..self.start + count])?;
        self.start += count;
        self.at = to;
        Ok(())
    }

    /// Everything in front of `to` is passed over, and does not go out.
    fn skip(&mut self, to: u64) -> io::Result<()> {
        self.start += self.count(to)?;
        self.at = to;
        Ok(())
    }

    fn count(&self, to: u64) -> io::Result<usize> {
        to.checked_sub(self.at)
            .and_then(|count| usize::try_from(count).ok())
            .filter(|count| self.start + count <= self.held.len())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("byte {to} of the part is not held"),
                )
            })
    }

    /// The text of the part over `range`, which is held.
    fn text(&self, range: &Range<u64>) -> io::Result<&str> {
        let start = self.start + self.count(range.start)?;
        let end = self.start + self.count(range.end)?;
        std::str::from_utf8(&self.held[start..end])
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }

    fn send_all(&mut self) -> io::Result<()> {
        let end = self.at + (self.held.len() - self.start) as u64;
        self.send(end)
    }
}

/// What the walker reads the part through: every byte it reads is held
/// until the second pass sends it out.
struct Holding<'s, 'o, R> {
    inner: R,
    pending: &'s RefCell<Pending<'o>>,
}

impl<R: Read> Read for Holding<'_, '_, R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let mut pending = self.pending.borrow_mut();
        if let Some(failed) = &pending.failed {
            return Err(io::Error::other(failed.message().to_owned()));
        }
        let read = self.inner.read(into)?;
        pending.arrived(&into[..read])?;
        Ok(read)
    }
}

/// The second pass's visitor: which cells are in a range, and when what is
/// held can go out.
struct Sweeper<'r, 's, 'o> {
    ranges: &'r [Cells],
    /// For each range that is a block, its file, read on as rows close.
    rows: Vec<Option<Rows>>,
    pending: &'s RefCell<Pending<'o>>,
    root: String,
    number: u32,
    column: u32,
    /// The cells of the row open inside a range, as [`Keeping::swept`].
    row: Vec<(usize, Cell, Range<u64>)>,
    /// What has been met of each range.
    met: Vec<sweep::Counted>,
    /// How many of the cells the first pass counted have not yet passed.
    waiting: usize,
    /// How many of the cells the first pass counted as put in have not yet
    /// been written.
    inserting: usize,
    /// Whether the sheet data's own tags are wanted as they pass: so where a
    /// block puts cells in, since the rows it puts in after the sheet's last
    /// go in front of its end tag, or into it where it is empty.
    keeps: bool,
}

impl Sweeper<'_, '_, '_> {
    /// `result`, and if it failed, the walk stopped.
    fn stopping<T>(&self, result: Result<T>) -> Result<T> {
        if let Err(err) = &result {
            let mut pending = self.pending.borrow_mut();
            pending.failed.get_or_insert_with(|| err.clone());
        }
        result
    }

    /// The row that has just closed, over `range`, written out with its
    /// cells inside a range swept.
    fn row_swept(&mut self, range: Range<u64>) -> Result<()> {
        let mut pending = self.pending.borrow_mut();
        let cells = self
            .row
            .iter()
            .map(|(which, at, cell)| {
                Ok((
                    *at,
                    pending.text(cell).map_err(io)?.to_owned(),
                    self.ranges[*which].rule.written(&self.rows[*which], *at)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let reading: Vec<(Cell, &str, worksheet::Written)> = cells
            .iter()
            .map(|(at, text, written)| (*at, text.as_str(), written.clone()))
            .collect();
        let ruled = sweep::ruled_row(&self.root, &reading)?;
        for ((which, _, cell), (ruled, left)) in self.row.iter().zip(ruled) {
            self.met[*which].add(&ruled);
            pending.send(cell.start).map_err(io)?;
            (pending.out)(left.as_bytes()).map_err(io)?;
            pending.skip(cell.end).map_err(io)?;
        }
        pending.send(range.end).map_err(io)?;
        self.waiting = self.waiting.saturating_sub(self.row.len());
        self.row.clear();
        drop(pending);
        self.settled()
    }

    /// The row that has just closed, over `range`, written out with its
    /// cells inside a range swept and the cells `missing` put in, each with
    /// the range it is of and what goes in it: a row the sheet holds that a
    /// block gives a value at a cell it does not hold. The row is written by
    /// [`sweep::inserted_into_row`], which puts a cell in as a single cell's
    /// write does.
    fn row_inserted(
        &mut self,
        range: Range<u64>,
        missing: Vec<(usize, Cell, worksheet::Written)>,
    ) -> Result<()> {
        let mut pending = self.pending.borrow_mut();
        let row = pending.text(&range).map_err(io)?.to_owned();
        let cells = self
            .row
            .iter()
            .map(|(which, at, cell)| {
                let start = usize::try_from(cell.start - range.start)
                    .map_err(|err| Error::internal(err.to_string()))?;
                Ok((
                    *at,
                    start,
                    self.ranges[*which].rule.written(&self.rows[*which], *at)?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let putting: Vec<(Cell, Option<u32>, worksheet::Written)> = missing
            .iter()
            .map(|(which, at, written)| {
                let cells = &self.ranges[*which];
                (
                    *at,
                    cells.insertions.column(cells.area, at.column()),
                    written.clone(),
                )
            })
            .collect();
        let (ruled, left) = sweep::inserted_into_row(&self.root, &row, &cells, &putting)?;
        for ((which, _, _), ruled) in self.row.iter().zip(&ruled) {
            self.met[*which].add(ruled);
        }
        for (which, _, _) in &missing {
            self.met[*which].inserted += 1;
        }
        pending.send(range.start).map_err(io)?;
        (pending.out)(left.as_bytes()).map_err(io)?;
        pending.skip(range.end).map_err(io)?;
        self.waiting = self.waiting.saturating_sub(self.row.len());
        self.inserting = self.inserting.saturating_sub(missing.len());
        self.row.clear();
        drop(pending);
        self.settled()
    }

    /// Each cell of the row open, sheet row `number`, that a block gives a
    /// value and the row does not hold, in column order within each block,
    /// with the block it is of and what goes in it.
    fn missing(&self) -> Result<Vec<(usize, Cell, worksheet::Written)>> {
        let mut missing = Vec::new();
        for (which, rows) in self.rows.iter().enumerate() {
            let Some(rows) = rows else { continue };
            let mut held: Vec<u32> = self
                .row
                .iter()
                .filter(|(range, _, _)| *range == which)
                .map(|(_, at, _)| at.column())
                .collect();
            held.sort_unstable();
            let found = rows.missing(self.number, |cell| {
                held.binary_search(&cell.column()).is_ok()
            })?;
            missing.extend(found.into_iter().map(|(at, written)| (which, at, written)));
        }
        Ok(missing)
    }

    /// Every row of a block's file bound for a sheet row before `until`, or
    /// every one left where there is no `until`, written out as a row put
    /// in, where it gives a cell a value: the rows the part does not hold,
    /// put in front of the row the walk has come to, or in front of the
    /// sheet data's end. The rows of every block are put in together, in
    /// row order, so that two blocks giving values in one row the sheet does
    /// not hold put it in once, holding the cells of both, as a batch of
    /// single-cell writes does.
    fn rows_before(&mut self, until: Option<u32>) -> Result<()> {
        loop {
            let next = self.rows.iter().flatten().filter_map(Rows::unread).min();
            let Some(row) = next.filter(|row| until.is_none_or(|until| *row < until)) else {
                return Ok(());
            };
            let mut cells = Vec::new();
            let mut prefix = "";
            for (which, rows) in self.rows.iter_mut().enumerate() {
                let Some(rows) = rows.as_mut().filter(|rows| rows.unread() == Some(row)) else {
                    continue;
                };
                rows.to(row, |_, _| {})?;
                let range = &self.ranges[which];
                for (at, written) in rows.missing(row, |_| false)? {
                    let column = range.insertions.column(range.area, at.column());
                    cells.push(NewCell {
                        at,
                        style: worksheet::style_of_an_absent_cell(None, column),
                        written,
                    });
                    self.met[which].inserted += 1;
                    prefix = &range.insertions.prefix;
                }
            }
            if !cells.is_empty() {
                let element = worksheet::row_element(row, &cells, prefix);
                let mut pending = self.pending.borrow_mut();
                (pending.out)(element.as_bytes()).map_err(io)?;
                self.inserting = self.inserting.saturating_sub(cells.len());
            }
        }
    }

    /// Read each block's file on to sheet row `number`, the row that has
    /// just opened, every row before it having been put in.
    fn read_to(&mut self, number: u32) -> Result<()> {
        for (rows, cells) in self.rows.iter_mut().zip(self.ranges) {
            let Some(rows) = rows.as_mut().filter(|_| spans(cells.area, number)) else {
                continue;
            };
            let mut passed = false;
            rows.to(number, |_, _| passed = true)?;
            if passed {
                return Err(Error::internal(format!(
                    "rows of a block before row {number} were left to be put in"
                )));
            }
        }
        Ok(())
    }

    /// The sheet data's own tag, `bytes`, over `range`: the rows a block
    /// puts in after the sheet's last go in front of its end tag, and into
    /// an empty one, opened as a single cell's write opens it
    /// ([`splice::appending`]).
    fn sheet_data(&mut self, range: Range<u64>, bytes: &[u8]) -> Result<()> {
        if bytes.starts_with(b"</") {
            self.pending.borrow_mut().send(range.start).map_err(io)?;
            self.rows_before(None)?;
        } else if bytes.ends_with(b"/>") {
            let tag = std::str::from_utf8(bytes)
                .map_err(|_| Error::internal("a sheet data element is not text".to_owned()))?;
            let text = sweep::under_root(&self.root, tag)?;
            let document = worksheet::parsed(&text)?;
            let data = document
                .root_element()
                .children()
                .find(Node::is_element)
                .ok_or_else(|| Error::internal("a sheet data element read as none".to_owned()))?;
            let around = splice::appending(data, &text)?;
            let at = |offset: usize| range.start + (offset - self.root.len()) as u64;
            let (start, end) = (at(around.range.start), at(around.range.end));
            {
                let mut pending = self.pending.borrow_mut();
                pending.send(start).map_err(io)?;
                (pending.out)(around.before.as_bytes()).map_err(io)?;
            }
            self.rows_before(None)?;
            let mut pending = self.pending.borrow_mut();
            (pending.out)(around.after.as_bytes()).map_err(io)?;
            pending.skip(end).map_err(io)?;
        }
        self.settled()
    }

    /// Once every cell the first pass counted has passed and every cell it
    /// counted as put in has been written, nothing more is held.
    fn settled(&self) -> Result<()> {
        if self.waiting > 0 || self.inserting > 0 {
            return Ok(());
        }
        let mut pending = self.pending.borrow_mut();
        if pending.holding {
            pending.holding = false;
            pending.send_all().map_err(io)?;
        }
        Ok(())
    }
}

/// A failure to send what the second pass writes, as the internal failure
/// it is.
fn io(err: io::Error) -> Error {
    Error::internal(err.to_string())
}

impl Visit for Sweeper<'_, '_, '_> {
    fn wants_cells(&self) -> bool {
        self.waiting > 0 || self.inserting > 0
    }

    fn keeps(&self) -> bool {
        self.keeps
    }

    fn kept(&mut self, piece: Piece, range: Range<u64>, bytes: &[u8]) -> Result<()> {
        if piece != Piece::SheetData {
            return Ok(());
        }
        let put = self.sheet_data(range, bytes);
        self.stopping(put)
    }

    fn root(&mut self, tag: &[u8]) -> Result<()> {
        let tag = root_tag(tag);
        self.root = self.stopping(tag)?;
        Ok(())
    }

    fn row(&mut self, row: &RowElement) -> Result<()> {
        let number = row.number(self.number);
        self.number = self.stopping(number)?;
        self.column = 0;
        self.row.clear();
        let sent = self.pending.borrow_mut().send(row.start).map_err(io);
        self.stopping(sent)?;
        let number = self.number;
        let put = self
            .rows_before(Some(number))
            .and_then(|()| self.read_to(number))
            .and_then(|()| self.settled());
        self.stopping(put)
    }

    fn cell(&mut self, cell: &mut CellElement) -> Result<()> {
        let at = cell.address(self.column, self.number);
        let at = self.stopping(at)?;
        self.column = at.column();
        if let Some(range) = self.ranges.iter().position(|cells| cells.area.contains(at)) {
            self.row.push((range, at, cell.range.clone()));
        }
        Ok(())
    }

    fn row_end(&mut self, range: Range<u64>) -> Result<()> {
        let missing = self.missing();
        let missing = self.stopping(missing)?;
        let swept = match (self.row.is_empty(), missing.is_empty()) {
            (true, true) => return Ok(()),
            (_, true) => self.row_swept(range),
            (_, false) => self.row_inserted(range, missing),
        };
        self.stopping(swept)
    }
}

/// A reading of a worksheet part as the sweeps of `ranges` leave it, made
/// of the part with its sweeps not yet applied: each cell inside one of the
/// ranges is reported to `inner` as the sweep's rule leaves it, holding its
/// address and its style and nothing else ([`CellElement::empty`]). What
/// the batch reads again of a part it sweeps, such as the shared strings its
/// cells still refer to, without holding it.
pub struct Emptying<V> {
    inner: V,
    ranges: Vec<Area>,
    number: u32,
    column: u32,
}

impl<V> Emptying<V> {
    pub fn new(inner: V, ranges: Vec<Area>) -> Self {
        Emptying {
            inner,
            ranges,
            number: 0,
            column: 0,
        }
    }
}

impl<V: Visit> Visit for Emptying<V> {
    fn wants_cells(&self) -> bool {
        self.inner.wants_cells()
    }

    fn root(&mut self, tag: &[u8]) -> Result<()> {
        self.inner.root(tag)
    }

    fn row(&mut self, row: &RowElement) -> Result<()> {
        self.number = row.number(self.number)?;
        self.column = 0;
        self.inner.row(row)
    }

    fn cell(&mut self, cell: &mut CellElement) -> Result<()> {
        let at = cell.address(self.column, self.number)?;
        self.column = at.column();
        if self.ranges.iter().any(|area| area.contains(at)) {
            cell.empty();
        }
        self.inner.cell(cell)
    }

    fn row_end(&mut self, range: Range<u64>) -> Result<()> {
        self.inner.row_end(range)
    }

    fn keeps(&self) -> bool {
        self.inner.keeps()
    }

    fn kept(&mut self, piece: Piece, range: Range<u64>, bytes: &[u8]) -> Result<()> {
        self.inner.kept(piece, range, bytes)
    }
}

impl<V: Reading> Reading for Emptying<V> {
    type Out = V::Out;

    fn finish(self, envelope: &Document) -> Result<V::Out> {
        self.inner.finish(envelope)
    }

    fn tree(&self, document: &Document) -> Result<V::Out> {
        self.inner.tree(document)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::error::ErrorCode;
    use crate::sweep::Counted;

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

    /// A write promoting from the master B4 keeps, besides its own row and
    /// the first row above it, 5, the row of B7, the member it promotes,
    /// which no operation names, and not the row of B9, the member after it. A
    /// part whose member to promote, B1, comes before the master, in a row
    /// not kept, is handed to the tree.
    #[test]
    fn a_promotion_keeps_the_row_of_the_member_promoted_or_hands_the_part_back() {
        let part = |cells: &[(u32, &str)]| {
            let rows: String = cells
                .iter()
                .map(|(row, f)| format!(r#"<row r="{row}"><c r="B{row}">{f}</c></row>"#))
                .collect();
            format!(
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#
            )
        };
        let (master, child) = (
            r#"<f t="shared" ref="B1:B9" si="0">A1</f>"#,
            r#"<f t="shared" si="0"/>"#,
        );
        let at = |a1: &str| Cell::parse(a1).expect("a cell");
        let mut keep = Keep::default();
        keep.promote(at("B4"), Arc::new(NamedCells::of([Area::from(at("B4"))])));

        let after = part(&[(4, master), (5, "<v>5</v>"), (7, child), (9, child)]);
        let text = skeleton(after.as_bytes(), &keep)
            .expect("the walker reads the part")
            .text()
            .to_owned();
        assert!(
            text.contains(r#"<row r="7">"#),
            "the member promoted: {text}"
        );
        assert!(!text.contains(r#"<row r="9">"#), "and not the next: {text}");

        let before = part(&[(1, child), (4, master), (9, child)]);
        assert!(skeleton(before.as_bytes(), &keep).is_none());
    }

    /// A range clear keeps none of the rows it spans, and none of a shared
    /// formula's members: what it needs of them is counted as they pass.
    /// Each pass hands a cell to the first range holding it, so a second
    /// range over the same cells would be swept without them: planning one
    /// is a bug the batch's refusals should have stopped, and fails.
    #[test]
    fn a_range_meeting_one_already_planned_fails_as_internal() {
        let mut keep = Keep::default();
        keep.range(Area::parse("A4:B6").expect("an area"), Rule::Clear)
            .expect("the first range meets nothing");

        let err = keep
            .range(Area::parse("B6:C9").expect("an area"), Rule::Clear)
            .expect_err("B6 is held by both");

        assert_eq!(err.code(), ErrorCode::Internal);
        assert_eq!(
            err.message(),
            "range B6:C9 is planned to be swept over range A4:B6, which another sweep of the \
             part holds cells of"
        );
        keep.range(Area::parse("C1:C3").expect("an area"), Rule::Clear)
            .expect("a range beside them meets neither");
    }

    #[test]
    fn a_range_clear_keeps_none_of_its_rows() {
        let part = PART.replace(
            r#"<c r="A6"><v>6</v></c>"#,
            r#"<c r="A6"><f t="shared" ref="A6:A9" si="0">1</f><v>6</v></c>"#,
        );
        let mut keep = Keep::default();
        keep.range(Area::parse("A4:A6").expect("an area"), Rule::Clear)
            .expect("the test plans ranges that do not meet");

        let skeleton = skeleton(part.as_bytes(), &keep).expect("the walker reads the part");

        let text = skeleton.text();
        assert!(!text.contains(r#"<row r="4">"#), "{text}");
        assert!(!text.contains(r#"<row r="6">"#), "{text}");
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
        let changed = through("sheet.xml".to_owned(), planned.clone(), Vec::new())(
            &mut other.as_bytes(),
            &mut out,
        )
        .expect_err("the bytes planned over are not there");
        let short = &PART[..PART.find(r#"<row r="4">"#).expect("row 4")];
        let ended =
            through("sheet.xml".to_owned(), planned, Vec::new())(&mut short.as_bytes(), &mut out)
                .expect_err("the part ends before the edit");

        for err in [changed, ended] {
            assert_eq!(err.code(), ErrorCode::Internal, "{err}");
            assert!(err.message().starts_with("sheet.xml: "), "{err}");
        }
    }

    /// The second pass sweeps a range as the first pass counted it, and a
    /// part in which it meets other cells is not the part that was counted.
    #[test]
    fn a_range_is_swept_as_it_was_counted_or_not_at_all() {
        let area = Area::parse("A4:A6").expect("an area");
        let mut keep = Keep::default();
        keep.range(area, Rule::Clear)
            .expect("the test plans ranges that do not meet");
        let counted = kept(&keep)
            .census(area)
            .expect("the range was counted")
            .counted;
        let sweep = |part: &str| {
            let mut out = Vec::new();
            let cells = Cells {
                area,
                rule: Rule::Clear,
                counted,
                insertions: Default::default(),
            };
            swept(part.as_bytes(), &[cells], &mut |bytes| {
                out.extend_from_slice(bytes);
                Ok(())
            })
            .map(|()| String::from_utf8(out).expect("text"))
        };

        assert_eq!(
            counted,
            Counted {
                held: 2,
                cells: 2,
                values: 0,
                formulas: 0,
                inserted: 0
            }
        );
        assert_eq!(
            sweep(PART).expect("the part is the one counted"),
            PART.replace(r#"<c r="A4"><v>4</v></c>"#, r#"<c r="A4"/>"#)
                .replace(r#"<c r="A6"><v>6</v></c>"#, r#"<c r="A6"/>"#)
        );
        let other = PART.replace(r#"<c r="A6"><v>6</v></c>"#, r#"<c r="A6"/>"#);
        let err = sweep(&other).expect_err("A6 is already empty in this part");
        assert_eq!(err.code(), ErrorCode::Internal, "{err}");
    }

    /// The second pass puts in the cells and rows a block gives values the
    /// sheet does not hold as the first pass counted them, each where it
    /// goes: a cell into row 4, row 5 between rows 4 and 6, and row 10 after
    /// the last, the empty fields over A6 and A9 clearing them. A part in
    /// which it meets other cells, here B4 already held, is not the part
    /// that was counted, and fails.
    #[test]
    fn a_block_puts_in_what_was_counted_or_nothing_at_all() {
        let csv = std::env::temp_dir().join(format!(
            "xlsplice-two-passes-{}-insertions.csv",
            std::process::id()
        ));
        std::fs::write(&csv, "4,40\n5\n\n\n\n\n10\n").expect("the test writes its CSV");
        let area = Area::parse("A4:B10").expect("an area");
        let rule = Rule::Block(sweep::Fields {
            csv: csv.clone(),
            write_type: crate::batch::WriteType::Number,
            dates: Default::default(),
        });
        let mut keep = Keep::default();
        keep.range(area, rule.clone())
            .expect("the test plans ranges that do not meet");
        let counted = kept(&keep)
            .census(area)
            .expect("the range was counted")
            .counted;
        let sweep = |part: &str| {
            let mut out = Vec::new();
            let cells = Cells {
                area,
                rule: rule.clone(),
                counted,
                insertions: Default::default(),
            };
            swept(part.as_bytes(), &[cells], &mut |bytes| {
                out.extend_from_slice(bytes);
                Ok(())
            })
            .map(|()| String::from_utf8(out).expect("text"))
        };

        let written = sweep(PART);
        let other = sweep(&PART.replace(
            r#"<c r="A4"><v>4</v></c>"#,
            r#"<c r="A4"><v>4</v></c><c r="B4"/>"#,
        ));
        std::fs::remove_file(csv).expect("the CSV goes");

        assert_eq!(counted.inserted, 3, "{counted:?}");
        assert_eq!(
            written.expect("the part is the one counted"),
            PART.replace(
                r#"<c r="A4"><v>4</v></c></row>"#,
                r#"<c r="A4"><v>4</v></c><c r="B4"><v>40</v></c></row><row r="5"><c r="A5"><v>5</v></c></row>"#,
            )
            .replace(r#"<c r="A6"><v>6</v></c>"#, r#"<c r="A6"/>"#)
            .replace(r#"<c r="A9"><v>9</v></c>"#, r#"<c r="A9"/>"#)
            .replace(
                "</row></sheetData>",
                r#"</row><row r="10"><c r="A10"><v>10</v></c></row></sheetData>"#
            )
        );
        let err = other.expect_err("B4 is already held in this part");
        assert_eq!(err.code(), ErrorCode::Internal, "{err}");
    }

    /// Splices that do not land inside what was kept were not worked out
    /// from it, which is a fault in whatever worked them out.
    #[test]
    fn a_splice_outside_the_kept_rows_is_an_internal_failure() {
        let skeleton = kept(&Keep::default());

        for (from, to, what) in [
            (
                "<extLst>",
                "<extLst> ",
                "the envelope is no piece of the sheet data",
            ),
            (
                "</sheetData></worksheet>",
                "</sheetData> </worksheet>",
                "a splice from the sheet data into the envelope runs out of its piece",
            ),
        ] {
            let err = skeleton
                .planned(&[replacing(&skeleton, from, to)])
                .expect_err(what);

            assert_eq!(err.code(), ErrorCode::Internal, "{what}");
        }
    }
}
