//! The calc chain: the order Excel last calculated a workbook's formulas in,
//! and taking cells out of it, whole or as it streams.
//!
//! `xl/calcChain.xml` is a cache. It holds one entry per formula cell, in the
//! order they were calculated, so that Excel can start from where it left off
//! rather than working the dependency graph out again. Nothing depends on it
//! being right, but an entry naming a cell that no longer holds a formula is
//! one Excel asks to repair: on #155's oracle run (Excel for Mac 16.118,
//! 2026-12-20) the feature fixture with one shared child made a value and its
//! entry left in came to Repair before any write, and opened clean without
//! the entry (issuecomment-7887925031 on #155). So a formula replaced takes
//! its entry with it.
//!
//! An entry names its sheet by the number the workbook gives that sheet, and
//! an entry that names none takes the one before it — which is why removing an
//! entry is not simply cutting it out: the entry after it may have been
//! leaning on the one that went.

use std::io::{self, BufRead, BufReader, Read};

use quick_xml::events::Event;
use quick_xml::reader::Reader;
use roxmltree::Document;

use crate::error::{Error, Result};
use crate::package::Through;
use crate::reference::Cell;
use crate::splice::{self, Element, Splice};
use crate::sweep::Runs;
use crate::two_passes::{Fed, Out};
use crate::xml::children;

/// Where Excel puts the calc chain when the relationships do not say.
pub const CONVENTIONAL_PART: &str = "xl/calcChain.xml";

/// The relationship type a calc chain is reached by.
pub const CALC_CHAIN: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain";

/// What taking cells out of the chain comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    /// The splices that take the entries out. Empty where the chain holds no
    /// entry for those cells, which a stale chain may well not.
    pub splices: Vec<Splice>,
    /// How many entries the chain would hold afterwards. A chain down to none
    /// is not a chain, and the caller takes the part out of the package.
    pub remaining: usize,
}

/// Which entries of one sheet's go: those naming these cells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    /// One cell, whose formula one write replaced: the first entry naming
    /// it, as a clear of one cell has always taken.
    Cell(Cell),
    /// The cells whose formulas a range clear took out: every entry naming
    /// one of them.
    Cells(Runs),
}

/// The splices that take every entry `taking` names, by sheet number, out of
/// the chain whose text is `xml`, in one pass over it: the chain on the tree.
///
/// An entry that names no sheet is on the sheet the entry before it named, so
/// removing an entry that names one, where the next does not, would move the
/// next entry to another sheet: it is given the number it was leaning on.
/// What taking many out at once comes to is what taking them out one at a
/// time would: an entry left standing after a run of entries taken out, and
/// naming no sheet of its own, is given the number it was leaning on, once,
/// whichever of the run it had been leaning on. A chain is read once however
/// many cells go, rather than once a cell. [`streamed`] does the same to a
/// chain as it streams, by the same rule.
pub fn without_all(xml: &str, taking: &[(u32, Taken)]) -> Result<Removal> {
    let document = parsed(xml)?;
    let mut unchaining = Unchaining::new(taking);
    let splices = unchaining.entries(&document, xml)?;
    Ok(Removal {
        splices,
        remaining: unchaining.left.remaining,
    })
}

/// How many entries of a chain are left once the entries a batch takes out
/// have gone, and how many went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unchained {
    pub remaining: usize,
    pub removed: usize,
}

/// Taking entries out of a chain, an entry at a time in the order the chain
/// holds them: the one rule [`without_all`] applies to a whole chain and
/// [`streamed`] to a chain a piece at a time.
struct Unchaining<'t> {
    taking: &'t [(u32, Taken)],
    /// Of each one cell taken, whether its entry has gone.
    found: Vec<bool>,
    /// The sheet the entry before was on, which one naming none is on.
    running: u32,
    after_a_removal: bool,
    left: Unchained,
}

impl<'t> Unchaining<'t> {
    fn new(taking: &'t [(u32, Taken)]) -> Self {
        Unchaining {
            taking,
            found: vec![false; taking.len()],
            running: 0,
            after_a_removal: false,
            left: Unchained::default(),
        }
    }

    /// Whether the entry naming `cell` on sheet `sheet` goes.
    fn takes(&mut self, sheet: u32, cell: Cell) -> bool {
        for (at, (number, taken)) in self.taking.iter().enumerate() {
            if *number != sheet {
                continue;
            }
            let goes = match taken {
                Taken::Cell(one) => *one == cell && !self.found[at],
                Taken::Cells(runs) => runs.contains(cell),
            };
            if goes {
                self.found[at] = true;
                return true;
            }
        }
        false
    }

    /// The splices that take the entries of `document`, parsed from `xml`,
    /// out, with the chain before it already taken in.
    fn entries(&mut self, document: &Document, xml: &str) -> Result<Vec<Splice>> {
        let mut splices = Vec::new();
        for entry in children(document.root_element(), "c") {
            let sheet = match entry.attribute("i") {
                None => self.running,
                Some(number) => number.parse().map_err(|_| {
                    Error::unreadable(format!(
                        "a calc chain entry is on sheet '{number}', which is not a sheet number"
                    ))
                })?,
            };
            self.running = sheet;
            // Matched on the spelling, as an entry has always been matched,
            // so that what goes is what going one cell at a time would have
            // taken.
            let named = entry
                .attribute("r")
                .and_then(|r| Cell::parse(r).filter(|cell| cell.a1() == r));
            if named.is_some_and(|cell| self.takes(sheet, cell)) {
                splices.push(Splice::new(entry.range(), ""));
                self.left.removed += 1;
                self.after_a_removal = true;
                continue;
            }
            self.left.remaining += 1;
            // The entry after one taken out may have been taking its sheet
            // from it. It keeps the sheet it had, spelled out, rather than
            // inheriting whatever now precedes it.
            if self.after_a_removal && entry.attribute("i").is_none() {
                let element = Element::of(entry, xml)?;
                splices.extend(element.attribute_splice("i", Some(&sheet.to_string()), &["r"]));
            }
            self.after_a_removal = false;
        }
        Ok(splices)
    }
}

/// How much of a chain's entries [`streamed`] reads as one piece: enough
/// that the part's own start tag, parsed again with each piece, costs
/// nothing beside it.
///
/// Measured 2026-12-17 on an Apple M5, streaming a chain of 3,400,000
/// entries, 52.5 MB, taking nothing out, with a probe that was not kept: the
/// process peaked at 3.9 MB resident with pieces of 64 KiB, 5.5 MB with
/// 128 KiB and 8.6 MB with 256 KiB, in the same time, and at 127 MB with
/// 1 MiB, though nothing else held grows with the piece.
const PIECE: usize = 64 << 10;

/// The chain stored as `stored`, with the entries `taking` names taken out,
/// streamed: handed to `out`, where there is one, as it passes, and never
/// held whole or as a tree. Answers how many entries are left and how many
/// went.
///
/// What it does to each entry is what [`without_all`] does to the chain
/// whole, by the same rule, so the two come to the same bytes. The chain is
/// read a piece of whole entries at a time, each piece parsed as a document
/// of its own under the part's prologue and root start tag, so that every
/// entity, namespace and attribute reads as it does in the whole chain, and
/// whatever the chain gets wrong is said of it as the whole chain's tree
/// says it.
pub fn streamed(
    stored: impl Read,
    taking: &[(u32, Taken)],
    out: Option<&mut Out>,
) -> Result<Unchained> {
    streamed_in(stored, taking, out, PIECE)
}

/// The second pass over the calc chain `part`: the chain as stored, with the
/// entries `taking` names taken out as it passes, for the rebuild to write
/// as it reads. `expected` is what the first pass counted, which the second
/// is held to.
pub fn through(part: String, taking: Vec<(u32, Taken)>, expected: Unchained) -> Through {
    Box::new(move |stored, out| {
        let mut fed = Fed::new(out);
        let left = streamed(stored, &taking, Some(&mut |bytes| fed.push(bytes)))
            .map_err(|err| err.message().to_owned())
            .and_then(|left| match left == expected {
                true => Ok(()),
                false => Err(format!(
                    "the first pass counted {expected:?} and the second {left:?}"
                )),
            })
            .and_then(|()| fed.finish().map_err(|err| err.to_string()));
        left.map_err(|err| {
            Error::internal(format!(
                "{part}: the second pass over it met what the first did not: {err}. \
                 Nothing was written."
            ))
        })
    })
}

/// [`streamed`], with pieces of at least `piece` bytes.
fn streamed_in(
    stored: impl Read,
    taking: &[(u32, Taken)],
    mut out: Option<&mut Out>,
    piece: usize,
) -> Result<Unchained> {
    let mut reader = Reader::from_reader(Recorded {
        inner: BufReader::new(stored),
        kept: Vec::new(),
    });
    let mut unchaining = Unchaining::new(taking);
    let mut buffer = Vec::new();
    // The prologue and the root's start tag; the root's end tag once known.
    let mut head = Vec::new();
    let mut close = String::new();
    let mut held = Vec::new();
    let mut tail = Vec::new();
    let (mut depth, mut root, mut ended) = (0usize, false, false);
    loop {
        reader.get_mut().kept.clear();
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|err| not_xml(&err))?;
        let kept = std::mem::take(&mut reader.get_mut().kept);
        match event {
            Event::Eof => break,
            _ if ended => tail.extend_from_slice(&kept),
            Event::Start(element) if !root => {
                root = true;
                depth = 1;
                close = format!("</{}>", element.name().into_inner());
                head.extend_from_slice(&kept);
                if let Some(out) = out.as_mut() {
                    out(&head).map_err(written)?;
                }
            }
            Event::Empty(_) if !root => {
                root = true;
                ended = true;
                head.extend_from_slice(&kept);
                if let Some(out) = out.as_mut() {
                    out(&head).map_err(written)?;
                }
            }
            _ if !root => head.extend_from_slice(&kept),
            Event::End(_) if depth == 1 => {
                depth = 0;
                ended = true;
                entries(&mut unchaining, &head, &held, &close, out.as_mut())?;
                held.clear();
                tail.extend_from_slice(&kept);
            }
            event => {
                match event {
                    Event::Start(_) => depth += 1,
                    Event::End(_) => depth -= 1,
                    _ => {}
                }
                held.extend_from_slice(&kept);
                if depth == 1 && held.len() >= piece {
                    entries(&mut unchaining, &head, &held, &close, out.as_mut())?;
                    held.clear();
                }
            }
        }
        buffer.clear();
    }
    if !ended {
        return Err(not_xml(&"the root element is not closed"));
    }
    // What is around the entries, parsed as a chain holding none, so that
    // what is wrong with it is said as the whole chain's tree says it.
    let mut around = head.clone();
    around.extend_from_slice(&tail);
    let around = std::str::from_utf8(&around).map_err(|err| not_xml(&err))?;
    parsed(around)?;
    if let Some(out) = out.as_mut() {
        out(&tail).map_err(written)?;
    }
    Ok(unchaining.left)
}

/// Take the entries `held` out as `unchaining` says, handing `out` what is
/// left of them: `held` is a run of whole children of the root, parsed under
/// `head` and closed by `close`.
fn entries(
    unchaining: &mut Unchaining,
    head: &[u8],
    held: &[u8],
    close: &str,
    out: Option<&mut &mut Out>,
) -> Result<()> {
    if held.is_empty() {
        return Ok(());
    }
    let mut text = Vec::with_capacity(head.len() + held.len() + close.len());
    text.extend_from_slice(head);
    text.extend_from_slice(held);
    text.extend_from_slice(close.as_bytes());
    let text = String::from_utf8(text).map_err(|err| not_xml(&err))?;
    let document = parsed(&text)?;
    let splices = unchaining.entries(&document, &text)?;
    if let Some(out) = out {
        let left = splice::apply(&text, &splices)?;
        out(&left.as_bytes()[head.len()..left.len() - close.len()]).map_err(written)?;
    }
    Ok(())
}

/// The bytes a reader is handed, kept as they are consumed, so that each
/// event's own bytes are known as the part spells them.
struct Recorded<R> {
    inner: BufReader<R>,
    kept: Vec<u8>,
}

impl<R: Read> Read for Recorded<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(into)?;
        self.kept.extend_from_slice(&into[..read]);
        Ok(read)
    }
}

impl<R: Read> BufRead for Recorded<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.kept.extend_from_slice(&self.inner.buffer()[..amount]);
        self.inner.consume(amount);
    }
}

/// What is said of a chain that is not XML, and why.
fn not_xml(err: &dyn std::fmt::Display) -> Error {
    Error::unreadable(format!("the calc chain is not valid XML: {err}"))
}

/// What is said of a chain that cannot be handed on as it streams.
fn written(err: io::Error) -> Error {
    Error::internal(format!("the calc chain cannot be written: {err}"))
}

/// The chain whose text is `xml`, parsed, refused where it is not one.
fn parsed(xml: &str) -> Result<Document<'_>> {
    let document = Document::parse(xml).map_err(|err| not_xml(&err))?;
    let root = document.root_element();
    if root.tag_name().name() != "calcChain" {
        return Err(Error::unreadable(format!(
            "the calc chain part's root element is <{}>, not <calcChain>",
            root.tag_name().name()
        )));
    }
    Ok(document)
}

/// How many entries the chain whose text is `xml` holds.
///
/// Asked of the chain as a whole batch leaves it: two operations may each take
/// an entry out, and neither can see the other's, so whether the last one has
/// gone is a question about the part rather than about any one of them.
pub fn entries_in(xml: &str) -> Result<usize> {
    let document = Document::parse(xml).map_err(|err| not_xml(&err))?;
    Ok(children(document.root_element(), "c").count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::splice;

    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    fn chain(entries: &str) -> String {
        format!(r#"<calcChain xmlns="{NS}">{entries}</calcChain>"#)
    }

    fn at(a1: &str) -> Cell {
        Cell::parse(a1).expect("the test asks for a cell")
    }

    fn without(xml: &str, sheet: u32, cell: Cell) -> Result<Removal> {
        without_all(xml, &[(sheet, Taken::Cell(cell))])
    }

    fn without_cell(xml: &str, sheet: u32, a1: &str) -> (String, usize) {
        let removal = without(xml, sheet, at(a1)).expect("the chain must be readable");
        let spliced = splice::apply(xml, &removal.splices).expect("the splices must apply");
        (spliced, removal.remaining)
    }

    #[test]
    fn an_entry_is_taken_out_and_every_other_byte_stays() {
        let xml = chain(r#"<c r="E2" i="1" l="1"/><c r="E3" i="1"/><c r="D1" i="1"/>"#);

        let (spliced, remaining) = without_cell(&xml, 1, "E3");

        assert_eq!(
            spliced,
            chain(r#"<c r="E2" i="1" l="1"/><c r="D1" i="1"/>"#)
        );
        assert_eq!(remaining, 2);
    }

    /// A cell on another sheet may have the same address, so the sheet is
    /// half of what names an entry.
    #[test]
    fn an_entry_on_another_sheet_is_another_entry() {
        let xml = chain(r#"<c r="A1" i="1"/><c r="A1" i="2"/>"#);

        let (spliced, remaining) = without_cell(&xml, 2, "A1");

        assert_eq!(spliced, chain(r#"<c r="A1" i="1"/>"#));
        assert_eq!(remaining, 1);
    }

    /// An entry that names no sheet is on the sheet the entry before it
    /// named, so one can be matched without naming a sheet of its own.
    #[test]
    fn an_entry_that_names_no_sheet_is_on_the_one_before_it() {
        let xml = chain(r#"<c r="A1" i="1"/><c r="A2"/><c r="A3" i="2"/>"#);

        let (spliced, _) = without_cell(&xml, 1, "A2");

        assert_eq!(spliced, chain(r#"<c r="A1" i="1"/><c r="A3" i="2"/>"#));
    }

    /// Taking out an entry that others were leaning on must not move them to
    /// another sheet, so the one after it is given the sheet it was on.
    #[test]
    fn the_entry_after_one_removed_keeps_the_sheet_it_was_on() {
        let xml = chain(r#"<c r="A1" i="1"/><c r="B1" i="2"/><c r="C1"/>"#);

        let (spliced, _) = without_cell(&xml, 2, "B1");

        assert_eq!(
            spliced,
            chain(r#"<c r="A1" i="1"/><c r="C1" i="2"/>"#),
            "C1 was on sheet 2 and stays on sheet 2"
        );
    }

    /// A chain may name a cell that no longer holds a formula, or not name one
    /// that does. Nothing depends on it being right, so there is nothing to do
    /// and nothing to complain about.
    #[test]
    fn a_chain_with_no_entry_for_the_cell_has_nothing_to_take_out() {
        let xml = chain(r#"<c r="A1" i="1"/>"#);

        let removal = without(&xml, 1, at("Z9")).expect("the chain must be readable");

        assert_eq!(removal.splices, Vec::new());
        assert_eq!(removal.remaining, 1);
    }

    #[test]
    fn a_chain_down_to_its_last_entry_says_so() {
        let xml = chain(r#"<c r="A1" i="1"/>"#);

        let (spliced, remaining) = without_cell(&xml, 1, "A1");

        assert_eq!(remaining, 0);
        assert_eq!(entries_in(&spliced).expect("still valid XML"), 0);
    }

    /// Taking several cells out at once is taking them out one at a time,
    /// in whatever order: the chain is read once and comes out the same.
    #[test]
    fn many_cells_taken_out_at_once_come_to_each_taken_out_in_turn() {
        let xml = chain(concat!(
            r#"<c r="A1" i="1"/><c r="A2"/><c r="A3"/><c r="A4"/>"#,
            r#"<c r="B1" i="2"/><c r="A2"/><c r="B3" i="1"/><c r="B4"/>"#
        ));
        for going in [
            &["A1", "A2"][..],
            &["A2", "A3"],
            &["A1", "A2", "A3", "A4"],
            &["A4", "B3"],
            &["A2", "B4"],
            &["Z9"],
        ] {
            let mut cells = Runs::default();
            for a1 in going.iter().rev() {
                cells.add(at(a1));
            }
            let mut in_turn = xml.clone();
            for a1 in going {
                in_turn = without_cell(&in_turn, 1, a1).0;
            }

            let removal =
                without_all(&xml, &[(1, Taken::Cells(cells))]).expect("the chain must be readable");

            assert_eq!(
                splice::apply(&xml, &removal.splices).expect("the splices must apply"),
                in_turn,
                "{going:?}"
            );
            assert_eq!(
                removal.remaining,
                entries_in(&in_turn).expect("still valid XML"),
                "{going:?}"
            );
        }
    }

    /// The chain streamed, a few entries at a time, comes out as the whole
    /// chain spliced does: on three sheets, with entries naming no sheet of
    /// their own after a run taken out, and a piece ending inside the run.
    #[test]
    fn a_chain_streamed_in_pieces_comes_out_as_the_whole_chain_spliced() {
        let xml = format!(
            "\u{FEFF}<?xml version=\"1.0\"?>\n{}<!-- after -->",
            chain(concat!(
                r#"<c r="A1" i="1"/><c r="A2"/><c r="A3"/><c r="A4"/>"#,
                r#"<c r="B1" i="2" l="1"/><c r="A2"/><c r="A3"/>"#,
                r#"<!-- between --><c r="C1" i="3"/><c r="C2"/><c r="A5" i="1"/>"#
            ))
        );
        let runs = |cells: &[&str]| {
            let mut runs = Runs::default();
            for a1 in cells {
                runs.add(at(a1));
            }
            runs
        };
        let taking = [
            (1, Taken::Cells(runs(&["A2", "A3"]))),
            (2, Taken::Cells(runs(&["A2", "B1"]))),
            (3, Taken::Cell(at("C1"))),
        ];
        let whole = without_all(&xml, &taking).expect("the chain must be readable");
        let spliced = splice::apply(&xml, &whole.splices).expect("the splices must apply");

        for piece in [1, 20, 64, 1 << 20] {
            let mut out = Vec::new();
            let mut written = |bytes: &[u8]| {
                out.extend_from_slice(bytes);
                Ok(())
            };
            let streamed = streamed_in(xml.as_bytes(), &taking, Some(&mut written), piece)
                .expect("the chain must be readable");

            assert_eq!(String::from_utf8(out).expect("text"), spliced, "{piece}");
            assert_eq!(streamed.remaining, whole.remaining, "{piece}");
        }
        assert_eq!(
            spliced,
            format!(
                "\u{FEFF}<?xml version=\"1.0\"?>\n{}<!-- after -->",
                chain(concat!(
                    r#"<c r="A1" i="1"/><c r="A4" i="1"/>"#,
                    r#"<c r="A3" i="2"/>"#,
                    r#"<!-- between --><c r="C2" i="3"/><c r="A5" i="1"/>"#
                ))
            )
        );
        assert_eq!(whole.remaining, 5);
    }

    /// One cell taken out of the chain is its first entry, as one clear of
    /// it has always taken: a chain naming a cell twice keeps the second.
    #[test]
    fn a_cell_taken_out_alone_takes_its_first_entry_only() {
        let xml = chain(r#"<c r="A1" i="1"/><c r="A1"/><c r="A2"/>"#);

        let removal = without_all(&xml, &[(1, Taken::Cell(at("A1")))]).expect("readable");

        assert_eq!(
            splice::apply(&xml, &removal.splices).expect("the splices must apply"),
            chain(r#"<c r="A1" i="1"/><c r="A2"/>"#)
        );
        assert_eq!(removal.remaining, 2);
    }

    /// What is wrong with a chain is said of it streamed as of it whole.
    #[test]
    fn a_chain_that_is_not_one_is_unreadable_streamed_too() {
        for xml in [
            "<worksheet/>".to_owned(),
            chain(r#"<c r="A1" i="x"/>"#),
            chain(r#"<c r="A1" i="1">"#),
            format!("{}junk", chain("")),
        ] {
            let err = streamed_in(xml.as_bytes(), &[], None, 4).expect_err(&xml);

            assert_eq!(
                err.code(),
                crate::error::ErrorCode::Unreadable,
                "{xml}: {err}"
            );
        }
    }

    #[test]
    fn a_part_that_is_not_a_calc_chain_is_unreadable() {
        let err = without(r#"<worksheet/>"#, 1, at("A1")).expect_err("not a calc chain");

        assert_eq!(err.code(), crate::error::ErrorCode::Unreadable);
    }
}
