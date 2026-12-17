//! The walker: one forward pass over a worksheet part, pulled through its
//! decompressor, that never holds the part or a tree of it (ADR-0010).
//!
//! It reports each row and each cell element of the sheet data as it passes,
//! the cell with the byte range its `<c>` element sits at in the part, and
//! keeps of the worksheet envelope only the sections the read verbs answer
//! from: the column definitions, the sheet protection, the merged areas and
//! the data validations; and the table parts, which a write's first pass
//! asks about (ADR-0012). Those are small, so when the walk is over they are
//! handed back as a document of their own, under the part's own root
//! element, and read by the same tree code the whole part used to be read
//! by. What a cell holds is made sense of by the same functions as a cell
//! out of a tree ([`Stored::spelled`] and its neighbours), so the two cannot
//! come to differ about it.
//!
//! The walker and the tree must also fail alike, and the tree's parser is
//! the stricter. So anything the walker meets that the tree would refuse, or
//! that the walker does not read the way the tree does (a document type
//! declaration, an entity it does not know, a namespace prefix nothing
//! binds), sends the part back to be read whole, by the tree, exactly as
//! every part was read before: [`Walked::Tree`]. A part as Excel writes one
//! holds none of these.
//!
//! The write path walks a worksheet part with the same walker, and keeps
//! the sheet data's rows it writes into as they pass, byte for byte, with
//! where each sits in the part ([`Visit::kept`]); see [`crate::two_passes`].
//!
//! A failure in what the part says, such as a cell addressed `A`, does not
//! end the walk. The tree would only have reported it once the whole part
//! had parsed, so the walk goes on to the end, and a part that turns out not
//! to be well-formed further down is read by the tree after all, which
//! reports that instead, as it always did.

use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Seek};
use std::num::NonZero;
use std::ops::Range;
use std::sync::Mutex;

use quick_xml::XmlVersion;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::reader::Reader;
use roxmltree::Document;
use zip::ZipArchive;

use crate::error::{Error, Result};
use crate::package::{Opener, Package, Source};
use crate::reference::Cell;
use crate::worksheet::{self, Formula, Stored};

/// The byte-order mark a UTF-8 part may begin with.
const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// The envelope sections a read verb answers from, by local name, and the
/// table parts a _block_'s guard asks about.
const ENVELOPE: [&str; 6] = [
    "cols",
    "sheetProtection",
    "mergeCells",
    "dataValidations",
    "tableParts",
    "extLst",
];

/// A row element of the sheet data, as the walker found it.
#[derive(Debug, Default)]
pub struct RowElement {
    /// The `r` attribute: the row's number, where it declares one.
    pub r: Option<String>,
    /// The `s` attribute: the style a custom-formatted row gives its cells.
    pub s: Option<String>,
    /// The `customFormat` attribute.
    pub custom_format: Option<String>,
    /// Where the row element begins in the part.
    pub start: u64,
}

impl RowElement {
    /// The row's number, where the row before it was `previous`.
    pub fn number(&self, previous: u32) -> Result<u32> {
        worksheet::row_number(self.r.as_deref(), previous)
    }
}

/// An attribute or a text the walker may or may not have met, in a buffer
/// kept from one cell to the next so that reading a cell allocates nothing
/// it does not hand over.
#[derive(Debug, Default)]
struct Slot {
    text: String,
    set: bool,
}

impl Slot {
    fn get(&self) -> Option<&str> {
        self.set.then_some(self.text.as_str())
    }

    /// Met, holding nothing yet.
    fn open(&mut self) {
        self.text.clear();
        self.set = true;
    }

    fn put(&mut self, text: &str) {
        self.open();
        self.text.push_str(text);
    }

    fn take(&mut self) -> Option<String> {
        std::mem::take(&mut self.set).then(|| std::mem::take(&mut self.text))
    }
}

/// A formula element of a cell, as the walker found it: its `t`, `ref` and
/// `si` attributes, and its text.
#[derive(Debug, Default)]
struct FormulaElement {
    attributes: [Slot; 3],
    text: Slot,
}

/// A cell element of the sheet data, as the walker found it: its `r`, `t`
/// and `s` attributes, the text of its first value element, inline string
/// and formula, and where it sits in the part.
#[derive(Debug, Default)]
pub struct CellElement {
    attributes: [Slot; 3],
    value: Slot,
    inline: Slot,
    formula: FormulaElement,
    /// The byte range of the whole `<c>` element in the decompressed part,
    /// from its `<` to the end of its closing tag, counted from the part's
    /// first byte, a byte-order mark included.
    pub range: Range<u64>,
}

impl CellElement {
    /// The `r` attribute: the cell's address, where it declares one.
    pub fn r(&self) -> Option<&str> {
        self.attributes[0].get()
    }

    /// Where the cell sits when every cell of row `row` is read and the cell
    /// before it was in `column`.
    pub fn address(&self, column: u32, row: u32) -> Result<Cell> {
        worksheet::cell_address(self.r(), column, row)
    }

    /// What the cell stores, read as the cell at `at`. Its text is taken out
    /// of the element rather than copied, so this is asked once per cell.
    pub fn stored(&mut self, at: Cell) -> Result<Stored> {
        let CellElement {
            attributes: [_, declared, style],
            value,
            inline,
            formula,
            ..
        } = self;
        let raw = match worksheet::holds_inline(declared.get()) {
            true => inline.take(),
            false => value.take(),
        };
        let formula = || {
            let Some(text) = formula.text.take() else {
                return Ok(None);
            };
            let [kind, range, group] = &formula.attributes;
            Formula::spelled(kind.get(), range.get(), group.get(), text, at).map(Some)
        };
        Stored::spelled(declared.get(), raw, formula, style.get(), at)
    }

    /// The group and the text of the shared formula this cell is the master
    /// of, where it is one, read without taking anything out of the element
    /// or deciding anything about the rest of it.
    pub fn shared_master(&self) -> Option<(u32, &str)> {
        let [kind, range, group] = &self.formula.attributes;
        let text = self.formula.text.get()?;
        if kind.get() != Some("shared") || range.get().is_none() {
            return None;
        }
        Some((group.get()?.parse().ok()?, text))
    }

    /// The `t` attribute of the cell's formula element, where it has one
    /// declaring one: `shared`, `array` or `dataTable`.
    pub fn formula_type(&self) -> Option<&str> {
        self.formula.attributes[0].get()
    }

    /// The shared group the cell's formula carries, master or child, where
    /// it carries one: what puts a cell in a shared formula, read as
    /// [`crate::worksheet::Worksheet::shared_members`] reads it off a tree.
    pub fn shared_group(&self) -> Option<u32> {
        let [kind, _, group] = &self.formula.attributes;
        match kind.get() {
            Some("shared") => group.get()?.parse().ok(),
            _ => None,
        }
    }

    /// The cell as a clear leaves it: its address and its style, and no
    /// type, value, inline string or formula. What a sweep makes of every
    /// cell it empties ([`crate::sweep::rule`]), for a reading of the part as
    /// a batch leaves it.
    pub fn empty(&mut self) {
        self.attributes[1].set = false;
        self.value.set = false;
        self.inline.set = false;
        self.formula.text.set = false;
        for slot in &mut self.formula.attributes {
            slot.set = false;
        }
    }

    /// Ready for the next cell element, keeping the buffers.
    fn clear(&mut self, range: Range<u64>) {
        for slot in &mut self.attributes {
            slot.set = false;
        }
        for slot in &mut self.formula.attributes {
            slot.set = false;
        }
        self.value.set = false;
        self.inline.set = false;
        self.formula.text.set = false;
        self.range = range;
    }
}

/// What a walk reports to, in the order the part holds it.
///
/// Rows and cells are reported only while a cell is still wanted, and none
/// is reported once one of these has failed: the first failure is the
/// part's, as it would have been read off the tree.
pub trait Visit {
    /// Whether any cell is still wanted. While none is, the sheet data is
    /// walked for its well-formedness alone.
    fn wants_cells(&self) -> bool {
        false
    }

    /// The root element has opened, and `tag` is its start tag as the part
    /// spells it, which declares the namespaces the rest of the part uses.
    fn root(&mut self, _tag: &[u8]) -> Result<()> {
        Ok(())
    }

    /// A row element of the sheet data has opened.
    fn row(&mut self, _row: &RowElement) -> Result<()> {
        Ok(())
    }

    /// A whole cell element of the row last opened.
    fn cell(&mut self, _cell: &mut CellElement) -> Result<()> {
        Ok(())
    }

    /// The row last opened has closed, and `range` is the whole of it.
    fn row_end(&mut self, _range: Range<u64>) -> Result<()> {
        Ok(())
    }

    /// Whether the walk hands this visitor the sheet data's bytes as it
    /// passes them: see [`Visit::kept`]. Asked once, before the walk.
    fn keeps(&self) -> bool {
        false
    }

    /// A piece of the sheet data, whole, as the part spells it, and where it
    /// sits in the part: the start tag of the `<sheetData>` element, or the
    /// whole of it where it is empty; each row element, after its cells and
    /// [`Visit::row_end`]; and the end tag. Handed over only to a visitor
    /// that [`keeps`](Visit::keeps) them, and only while cells are wanted.
    ///
    /// The write path keeps the rows it will splice and lets the rest pass,
    /// so that what it holds of a sheet is what it writes into (ADR-0012).
    fn kept(&mut self, _piece: Piece, _range: Range<u64>, _bytes: &[u8]) -> Result<()> {
        Ok(())
    }
}

/// Which piece of the sheet data [`Visit::kept`] is handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece {
    /// The `<sheetData>` element's start tag, or its end tag, or the whole
    /// of it where it is empty.
    SheetData,
    /// One row element, from its start tag to its end tag.
    Row,
    /// Anything else between the rows: whitespace, a comment, a processing
    /// instruction. A part as Excel writes one holds none.
    Between,
}

/// How a walk ended.
#[derive(Debug)]
pub enum Walked {
    /// The part was walked to its end. `envelope` is its root element
    /// holding the envelope sections [`ENVELOPE`] names, and
    /// `failure` the first thing the visitor refused, if it refused one.
    Done {
        envelope: String,
        failure: Option<Error>,
    },
    /// The part holds something the walker does not read the way the tree
    /// does, and is to be read whole, by the tree.
    Tree,
}

/// The decompressed part, buffered for the parser, keeping the bytes it is
/// told to as they pass and noting any byte no XML document may hold.
struct Bytes<R> {
    inner: R,
    buffer: Box<[u8]>,
    at: usize,
    filled: usize,
    recording: bool,
    kept: Vec<u8>,
    unlawful: bool,
}

impl<R: Read> Bytes<R> {
    fn new(inner: R) -> Self {
        Bytes {
            inner,
            buffer: vec![0; 64 * 1024].into_boxed_slice(),
            at: 0,
            filled: 0,
            recording: false,
            kept: Vec::new(),
            unlawful: false,
        }
    }

    /// Step over a byte-order mark the part begins with, and say how long it
    /// was.
    ///
    /// `quick-xml` steps over one itself, but [`Reader::buffer_position`]
    /// does not count it: its offsets begin after the mark, so every one of
    /// them would be three bytes short of the part as stored. Stepping over
    /// the mark here, and adding its length back, keeps the offsets ones into
    /// the decompressed part, mark included.
    fn byte_order_mark(&mut self) -> io::Result<u64> {
        while self.filled < BYTE_ORDER_MARK.len() {
            match self.inner.read(&mut self.buffer[self.filled..])? {
                0 => break,
                read => self.filled += read,
            }
        }
        if self.buffer[..self.filled].starts_with(BYTE_ORDER_MARK) {
            self.at = BYTE_ORDER_MARK.len();
        }
        self.look();
        Ok(self.at as u64)
    }

    /// Look over the bytes just read for a control character other than the
    /// three whitespace ones, which no XML document may hold anywhere: the
    /// tree's parser refuses one, and `quick-xml` does not look. The first
    /// look is over every byte without stopping, which the compiler can do
    /// many bytes at a time.
    fn look(&mut self) {
        let read = &self.buffer[self.at..self.filled];
        if read.iter().fold(false, |low, &byte| low | (byte < 0x20))
            && read
                .iter()
                .any(|&byte| byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r'))
        {
            self.unlawful = true;
        }
    }
}

impl<R: Read> Read for Bytes<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let read = available.len().min(into.len());
        into[..read].copy_from_slice(&available[..read]);
        self.consume(read);
        Ok(read)
    }
}

impl<R: Read> BufRead for Bytes<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.at == self.filled {
            self.filled = self.inner.read(&mut self.buffer)?;
            self.at = 0;
            self.look();
        }
        Ok(&self.buffer[self.at..self.filled])
    }

    fn consume(&mut self, amount: usize) {
        let passed = &self.buffer[self.at..self.at + amount];
        if self.recording {
            self.kept.extend_from_slice(passed);
        }
        self.at += amount;
    }
}

/// Which text of the cell being read the text passing belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gather {
    Nothing,
    Value,
    Inline,
    Formula,
}

/// The sheet data the tree reads: the first `<sheetData>` child of the root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Data {
    Before,
    Open,
    Closed,
}

/// One walk under way: where it is in the part, and what it has kept.
struct Walk<'v, V> {
    visit: &'v mut V,
    /// How many elements are open.
    depth: usize,
    /// The root element has been seen, and is a worksheet.
    root: bool,
    worksheet: bool,
    data: Data,
    /// A root child kept for the envelope is open.
    keeping: bool,
    /// The row being reported, and the cell being read, if one is.
    row: Option<RowElement>,
    cell: CellElement,
    in_cell: bool,
    prefixes: Prefixes,
    /// Within the cell, an `<is>` is open, and within it an `<r>`.
    inline: bool,
    run: bool,
    gather: Gather,
    gather_depth: usize,
    envelope: Vec<u8>,
    failure: Option<Error>,
    /// The visitor keeps the sheet data's pieces: see [`Visit::kept`].
    keeps: bool,
}

impl<V: Visit> Walk<'_, V> {
    /// Whether the visitor is to hear of the next row or cell.
    fn wanted(&self) -> bool {
        self.failure.is_none() && self.worksheet && self.visit.wants_cells()
    }

    fn report(&mut self, result: Result<()>) {
        if let Err(err) = result
            && self.failure.is_none()
        {
            self.failure = Some(err);
        }
    }

    fn deliver(&mut self) {
        self.in_cell = false;
        if self.failure.is_none() {
            let result = self.visit.cell(&mut self.cell);
            self.report(result);
        }
    }

    fn row_end(&mut self, kept: &[u8], range: Range<u64>) {
        if self.failure.is_none() {
            let result = self.visit.row_end(range.clone());
            self.report(result);
        }
        self.keep(Piece::Row, kept, range);
    }

    /// Hand a piece of the sheet data to a visitor that keeps them.
    fn keep(&mut self, piece: Piece, kept: &[u8], range: Range<u64>) {
        if self.keeps && self.wanted() {
            let result = self.visit.kept(piece, range, kept);
            self.report(result);
        }
    }

    /// Take in an element opening, or, being `empty`, opening and closing at
    /// once, over `range`. False where it is one the tree would refuse.
    fn open(&mut self, kept: &[u8], element: &BytesStart, empty: bool, range: Range<u64>) -> bool {
        let depth = self.depth + 1;
        let Some((prefix, name)) = qualified(element.name().0) else {
            return false;
        };
        let mut row = <[Slot; 3]>::default();
        let (wanted, values): (&[&str], &mut [Slot; 3]) = match (depth, name.as_bytes()) {
            (3, b"row") if self.data == Data::Open && self.wanted() => {
                (&["r", "s", "customFormat"], &mut row)
            }
            (4, b"c") if self.row.is_some() && self.wanted() => {
                self.cell.clear(range.clone());
                self.in_cell = true;
                (&["r", "t", "s"], &mut self.cell.attributes)
            }
            (5, b"f") if self.in_cell && !self.cell.formula.text.set => {
                (&["t", "ref", "si"], &mut self.cell.formula.attributes)
            }
            _ => (&[], &mut row),
        };
        if !lawful(&mut self.prefixes, depth, prefix, element, wanted, values) {
            return false;
        }
        let [first, second, third] = row.map(|mut slot| slot.take());
        match depth {
            1 if self.root => return false,
            1 => {
                self.root = true;
                self.worksheet = name == "worksheet";
                self.envelope.extend_from_slice(kept);
                let result = self.visit.root(kept);
                self.report(result);
            }
            2 if name == "sheetData" && self.data == Data::Before => {
                self.data = if empty { Data::Closed } else { Data::Open };
                self.keep(Piece::SheetData, kept, range.clone());
            }
            2 if ENVELOPE.contains(&name) => match empty {
                true => self.envelope.extend_from_slice(kept),
                false => self.keeping = true,
            },
            3 if !wanted.is_empty() => {
                let row = RowElement {
                    r: first,
                    s: second,
                    custom_format: third,
                    start: range.start,
                };
                let result = self.visit.row(&row);
                self.report(result);
                match empty {
                    true => self.row_end(kept, range),
                    false => self.row = Some(row),
                }
            }
            4 if self.in_cell && empty => self.deliver(),
            5 if self.in_cell => {
                let cell = &mut self.cell;
                let gather = match name.as_bytes() {
                    b"v" if !cell.value.set => {
                        cell.value.open();
                        Gather::Value
                    }
                    b"is" if !cell.inline.set => {
                        cell.inline.open();
                        self.inline = !empty;
                        Gather::Nothing
                    }
                    b"f" if !cell.formula.text.set => {
                        cell.formula.text.open();
                        Gather::Formula
                    }
                    _ => Gather::Nothing,
                };
                self.gather_into(gather, depth, empty);
            }
            // The text of a string item is that of its own `<t>` and of the
            // `<t>` of each of its runs; nothing else it holds is the string.
            6 if self.inline && self.gather == Gather::Nothing => match name.as_bytes() {
                b"t" => self.gather_into(Gather::Inline, depth, empty),
                b"r" => self.run = !empty,
                _ => {}
            },
            7 if self.run && self.gather == Gather::Nothing && name.as_bytes() == b"t" => {
                self.gather_into(Gather::Inline, depth, empty);
            }
            _ => {}
        }
        match empty {
            true => self.prefixes.close(self.depth),
            false => self.depth = depth,
        }
        true
    }

    /// Gather the text of the element opening at `depth` into `gather`,
    /// until it closes. An empty one has no text to gather.
    fn gather_into(&mut self, gather: Gather, depth: usize, empty: bool) {
        if gather != Gather::Nothing && !empty {
            self.gather = gather;
            self.gather_depth = depth;
        }
    }

    /// Take in the innermost open element closing, its closing tag over
    /// `range`.
    fn close(&mut self, kept: &[u8], range: Range<u64>) {
        let end = range.end;
        let depth = self.depth;
        self.depth -= 1;
        self.prefixes.close(self.depth);
        if self.gather != Gather::Nothing && self.gather_depth == depth {
            self.gather = Gather::Nothing;
        }
        match depth {
            1 => self.envelope.extend_from_slice(kept),
            2 => {
                if self.keeping {
                    self.envelope.extend_from_slice(kept);
                    self.keeping = false;
                }
                if self.data == Data::Open {
                    self.data = Data::Closed;
                    self.keep(Piece::SheetData, kept, range);
                }
            }
            3 => {
                if let Some(row) = self.row.take() {
                    self.row_end(kept, row.start..end);
                }
            }
            4 if self.in_cell => {
                self.cell.range.end = end;
                self.deliver();
            }
            // Whatever closes here, no `<is>` is open any more, and below it
            // no `<r>`: while one is, it is the only thing that can close.
            5 => self.inline = false,
            6 => self.run = false,
            _ => {}
        }
    }

    /// Take in text, already unescaped, for whatever is gathering it.
    fn text(&mut self, text: &str) {
        let into = match self.gather {
            Gather::Nothing => return,
            Gather::Value => &mut self.cell.value,
            Gather::Inline => &mut self.cell.inline,
            Gather::Formula => &mut self.cell.formula.text,
        };
        into.text.push_str(text);
    }
}

/// Walk the worksheet part `part`, reporting to `visit`.
///
/// An error is a failure to read the part's bytes at all; anything the part
/// holds that the walker will not read is [`Walked::Tree`] instead, so that
/// the tree, reading the part again, says what is wrong with it.
pub fn walk(part: impl Read, visit: &mut impl Visit) -> io::Result<Walked> {
    let mut bytes = Bytes::new(part);
    let mark = bytes.byte_order_mark()?;
    let mut reader = Reader::from_reader(bytes);
    let keeps = visit.keeps();
    let mut walk = Walk {
        visit,
        depth: 0,
        root: false,
        worksheet: false,
        data: Data::Before,
        keeping: false,
        row: None,
        cell: CellElement::default(),
        in_cell: false,
        prefixes: Prefixes::default(),
        inline: false,
        run: false,
        gather: Gather::Nothing,
        gather_depth: 0,
        envelope: Vec::new(),
        failure: None,
        keeps,
    };
    let mut buffer = Vec::new();
    let mut first = true;
    loop {
        // Between the root's children everything is kept, until it is known
        // whether the next child is one the envelope keeps; and for a visitor
        // keeping the sheet data, between its rows, until it is known whether
        // the next is a row, which is then kept until it closes.
        if walk.depth <= 1 || (keeps && walk.depth == 2 && walk.data == Data::Open) {
            let bytes = reader.get_mut();
            bytes.kept.clear();
            bytes.recording = true;
        }
        let start = mark + reader.buffer_position();
        let Ok(event) = reader.read_event_into(&mut buffer) else {
            return Ok(Walked::Tree);
        };
        let end = mark + reader.buffer_position();
        let kept = &reader.get_ref().kept;
        let lawful = match &event {
            Event::Decl(decl) => first && decl.version().is_ok_and(|version| version == "1.0"),
            Event::DocType(_) => false,
            Event::PI(pi) => !pi.target().eq_ignore_ascii_case("xml"),
            Event::Comment(text) => !text.contains("--") && !text.ends_with('-'),
            Event::Start(element) => walk.open(kept, element, false, start..end),
            Event::Empty(element) => walk.open(kept, element, true, start..end),
            Event::End(_) => {
                walk.close(kept, start..end);
                true
            }
            Event::Text(text) => {
                let stray = walk.depth == 0 && !text.chars().all(|ch| ch.is_ascii_whitespace());
                if !stray && walk.gather != Gather::Nothing {
                    walk.text(&text.xml10_content());
                }
                let closes_cdata = text.as_bytes().contains(&b']') && text.contains("]]>");
                !stray && !closes_cdata
            }
            Event::CData(text) => {
                walk.text(&text.xml10_content());
                walk.depth > 0
            }
            Event::GeneralRef(reference) => match referenced(reference) {
                Some(ch) if walk.depth > 0 => {
                    walk.text(ch.encode_utf8(&mut [0; 4]));
                    true
                }
                _ => false,
            },
            Event::Eof => break,
        };
        if !lawful {
            return Ok(Walked::Tree);
        }
        if keeps
            && walk.depth == 2
            && walk.data == Data::Open
            && !matches!(event, Event::Start(_) | Event::Empty(_) | Event::End(_))
        {
            walk.keep(Piece::Between, kept, start..end);
        }
        if walk.depth == 2 && !walk.keeping {
            reader.get_mut().recording = false;
        }
        first = false;
        buffer.clear();
    }
    if walk.depth != 0 || !walk.root || reader.get_ref().unlawful {
        return Ok(Walked::Tree);
    }
    Ok(match String::from_utf8(walk.envelope) {
        Ok(envelope) => Walked::Done {
            envelope,
            failure: walk.failure,
        },
        Err(_) => Walked::Tree,
    })
}

/// The namespace prefixes the open elements declare, each beside the depth
/// of the element declaring it: all the walker needs of namespaces, which is
/// to know a prefix nothing binds when it sees one.
#[derive(Debug, Default)]
struct Prefixes(Vec<(usize, String)>);

impl Prefixes {
    fn bound(&self, prefix: &str) -> bool {
        prefix == "xml" || self.0.iter().any(|(_, bound)| bound == prefix)
    }

    /// Forget what the elements deeper than `depth` declared.
    fn close(&mut self, depth: usize) {
        while self.0.last().is_some_and(|(at, _)| *at > depth) {
            self.0.pop();
        }
    }
}

/// Whether `element`, opening at `depth`, is one the tree's parser would
/// take, and the values of the attributes `wanted` names, put into `values`
/// in the same order. The prefixes it declares are kept in `prefixes`.
///
/// An attribute is found as the tree's `attribute("r")` finds one: the first
/// whose local name it is, whatever its prefix. Its value is normalised as
/// the tree normalises one: references resolved, and whitespace characters
/// turned into spaces.
fn lawful(
    prefixes: &mut Prefixes,
    depth: usize,
    prefix: Option<&str>,
    element: &BytesStart,
    wanted: &[&str],
    values: &mut [Slot; 3],
) -> bool {
    // A prefix can be declared after an attribute that uses it, on the same
    // element, so one not yet bound is looked at again at the end.
    let mut unbound = false;
    for attribute in element.attributes() {
        let Ok(attribute) = attribute else {
            return false;
        };
        let Some((space, local)) = qualified(attribute.key.0) else {
            return false;
        };
        // Only a value holding a reference or a whitespace character other
        // than the space is changed by normalising it, and only one holding a
        // reference or a `<` can be one the tree refuses.
        let unusual = attribute
            .value
            .bytes()
            .any(|byte| matches!(byte, b'<' | b'&' | b'\t' | b'\n' | b'\r'));
        if unusual && attribute.value.contains('<') {
            return false;
        }
        match (space, local) {
            (Some("xmlns"), _) if attribute.value.is_empty() => return false,
            (Some("xmlns"), declared) => {
                prefixes.0.push((depth, declared.to_owned()));
                continue;
            }
            (None, "xmlns") => continue,
            _ => {}
        }
        unbound |= space.is_some_and(|space| !prefixes.bound(space));
        let at = wanted
            .iter()
            .position(|wanted| wanted.as_bytes() == local.as_bytes())
            .filter(|&at| !values[at].set);
        match (at, unusual) {
            (None, false) => {}
            (Some(at), false) => values[at].put(&attribute.value),
            (at, true) => {
                let Ok(value) = attribute.normalized_value(XmlVersion::Implicit1_0) else {
                    return false;
                };
                if let Some(at) = at {
                    values[at].put(&value);
                }
            }
        }
    }
    let bound = |space: Option<&str>| space.is_none_or(|space| prefixes.bound(space));
    bound(prefix)
        && (!unbound
            || element
                .attributes()
                .flatten()
                .all(|attribute| match qualified(attribute.key.0) {
                    Some((Some("xmlns"), _)) => true,
                    Some((space, _)) => bound(space),
                    None => false,
                }))
}

/// A qualified name the tree's parser takes, split into its prefix and its
/// local name: an XML name with at most one colon, between two parts that
/// are names themselves. Characters outside ASCII are let through rather
/// than looked up.
fn qualified(name: &str) -> Option<(Option<&str>, &str)> {
    let mut colon = None;
    let mut starting = true;
    for (at, byte) in name.bytes().enumerate() {
        let lawful = match byte {
            b':' if colon.is_none() && !starting => {
                colon = Some(at);
                starting = true;
                continue;
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. => true,
            b'0'..=b'9' | b'-' | b'.' => !starting,
            _ => false,
        };
        if !lawful {
            return None;
        }
        starting = false;
    }
    if starting {
        return None;
    }
    Some(match colon {
        Some(at) => (Some(&name[..at]), &name[at + 1..]),
        None => (None, name),
    })
}

/// The character an entity or character reference stands for, where it is
/// one the tree resolves to a character an XML document may hold.
fn referenced(reference: &BytesRef) -> Option<char> {
    if reference.is_char_ref() {
        return reference.resolve_char_ref().ok().flatten().filter(|&ch| {
            matches!(ch, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
        });
    }
    match &**reference {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "apos" => Some('\''),
        "quot" => Some('"'),
        _ => None,
    }
}

/// One worksheet part's reading, as a read verb does it: what the walker
/// reports to, what it answers once the walk is done, and the same reading
/// done over the part's whole tree, which is what a part the walker sends
/// back is read by.
pub trait Reading: Visit + Send {
    /// What the reading answers with.
    type Out: Send;

    /// The answer, from the walk and from the envelope it kept.
    fn finish(self, envelope: &Document) -> Result<Self::Out>;

    /// The answer from the whole part's tree, read as it was before the
    /// walker. Nothing the walk did is in it.
    fn tree(&self, document: &Document) -> Result<Self::Out>;
}

/// A reading of the envelope alone, which is the same reading whether it is
/// handed the envelope the walker kept or the whole part's tree.
pub struct OfEnvelope<F>(pub F);

impl<F> Visit for OfEnvelope<F> {}

impl<T: Send, F: Fn(&Document) -> Result<T> + Send> Reading for OfEnvelope<F> {
    type Out = T;

    fn finish(self, envelope: &Document) -> Result<T> {
        (self.0)(envelope)
    }

    fn tree(&self, document: &Document) -> Result<T> {
        (self.0)(document)
    }
}

/// What walking one part came to.
enum Outcome<V: Reading> {
    Read(Result<V::Out>),
    Tree(V),
}

/// Read each of `parts`, a worksheet part's path and the reading to do of
/// it, and answer in the order given.
///
/// The parts are walked at once, a thread each up to the cores there are,
/// each thread through a container of its own; none is memoised. A part the
/// walker sends back is then read whole here, through the package and its
/// memo, by the tree. The first part given that fails is the failure, with
/// the part's path in front of it as it always had.
pub fn read<R: Read + Seek, V: Reading>(
    package: &mut Package<R>,
    parts: Vec<(String, V)>,
) -> Result<Vec<V::Out>> {
    let mut answers = Vec::with_capacity(parts.len());
    for (part, outcome) in walked(&package.opener(), parts) {
        answers.push(match outcome {
            Outcome::Read(answer) => answer.map_err(|err| err.within(&part))?,
            Outcome::Tree(reading) => {
                let xml = package.read_part_text(&part)?;
                let document = worksheet::parsed(xml).map_err(|err| err.within(&part))?;
                reading.tree(&document).map_err(|err| err.within(&part))?
            }
        });
    }
    Ok(answers)
}

/// Walk every part, in parallel where there is more than one, and give back
/// what each came to in the order given.
fn walked<V: Reading>(opener: &Opener, parts: Vec<(String, V)>) -> Vec<(String, Outcome<V>)> {
    let cores = std::thread::available_parallelism().map_or(1, NonZero::get);
    let threads = cores.min(parts.len());
    if threads <= 1 {
        let mut container = opener.open().ok();
        return parts
            .into_iter()
            .map(|(part, reading)| {
                let outcome = walked_one(container.as_mut(), &part, reading);
                (part, outcome)
            })
            .collect();
    }
    let queue = Mutex::new(parts.into_iter().enumerate().collect::<VecDeque<_>>());
    let mut done: Vec<(usize, String, Outcome<V>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut container = opener.open().ok();
                    let mut done = Vec::new();
                    loop {
                        let next = queue
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .pop_front();
                        let Some((index, (part, reading))) = next else {
                            return done;
                        };
                        let outcome = walked_one(container.as_mut(), &part, reading);
                        done.push((index, part, outcome));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| match worker.join() {
                Ok(done) => done,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    });
    done.sort_by_key(|(index, _, _)| *index);
    done.into_iter()
        .map(|(_, part, outcome)| (part, outcome))
        .collect()
}

/// Walk one part through `container`. A container that would not open, or
/// a part it will not give up, goes to the tree, which reads it through the
/// package and says why it cannot be read, as it always did.
fn walked_one<V: Reading>(
    container: Option<&mut ZipArchive<Box<dyn Source>>>,
    part: &str,
    reading: V,
) -> Outcome<V> {
    match container.and_then(|container| container.by_name(part).ok()) {
        Some(file) => walked_from(file, reading),
        None => Outcome::Tree(reading),
    }
}

/// Walk one part's bytes, and answer from the walk and its envelope.
fn walked_from<V: Reading>(part: impl Read, mut reading: V) -> Outcome<V> {
    let (envelope, failure) = match walk(part, &mut reading) {
        Ok(Walked::Done { envelope, failure }) => (envelope, failure),
        Ok(Walked::Tree) | Err(_) => return Outcome::Tree(reading),
    };
    let Ok(envelope) = worksheet::parsed(&envelope) else {
        return Outcome::Tree(reading);
    };
    let answer = worksheet::worksheet_root(&envelope).and_then(|_| match failure {
        Some(failure) => Err(failure),
        None => reading.finish(&envelope),
    });
    Outcome::Read(answer)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use crate::reference::Area;
    use crate::worksheet::Worksheet;

    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    /// A worksheet holding `body` as its sheet data.
    pub(crate) fn sheet(body: &str) -> String {
        format!(r#"<worksheet xmlns="{NS}"><sheetData>{body}</sheetData></worksheet>"#)
    }

    /// What reading `xml` with `reading` comes to through the walker, or
    /// `None` where the walker leaves the part to the tree.
    pub(crate) fn walked<V: Reading>(xml: &[u8], reading: V) -> Option<Result<V::Out>> {
        match walked_from(xml, reading) {
            Outcome::Read(answer) => Some(answer),
            Outcome::Tree(_) => None,
        }
    }

    /// What reading `xml` with `reading` came to before the walker: the
    /// whole part parsed into a tree and read off it.
    pub(crate) fn treed<V: Reading>(xml: &[u8], reading: V) -> Result<V::Out> {
        let text = std::str::from_utf8(xml).expect("the test part is UTF-8");
        reading.tree(&worksheet::parsed(text)?)
    }

    /// Every occupied cell, read as [`Worksheet::occupied`] reads one, with
    /// the byte range the walker reports it at.
    #[derive(Default)]
    struct Every {
        number: u32,
        column: u32,
        cells: Vec<(Cell, Stored)>,
        ranges: Vec<Range<u64>>,
    }

    impl Visit for Every {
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
            if stored.raw.is_some() || stored.formula.is_some() {
                self.cells.push((at, stored));
                self.ranges.push(cell.range.clone());
            }
            Ok(())
        }
    }

    impl Reading for Every {
        type Out = Vec<(Cell, Stored)>;

        fn finish(self, _envelope: &Document) -> Result<Self::Out> {
            Ok(self.cells)
        }

        fn tree(&self, document: &Document) -> Result<Self::Out> {
            let mut cells = Vec::new();
            Worksheet::of(document)?.occupied(|cell, stored| cells.push((cell, stored)))?;
            Ok(cells)
        }
    }

    /// `xml` must read through the walker, and the same as off its tree.
    fn reads_as_the_tree(xml: &str) {
        let walked = walked(xml.as_bytes(), Every::default())
            .unwrap_or_else(|| panic!("the walker must read this part itself: {xml}"));
        assert_eq!(walked, treed(xml.as_bytes(), Every::default()), "{xml}");
    }

    #[test]
    fn a_walked_sheet_holds_what_its_tree_holds() {
        for body in [
            r#"<row r="1"><c r="A1"><v>2.5</v></c><c r="B1" t="s" s="3"><v>7</v></c></row>"#,
            r#"<row r="1"><c r="C1" t="str"><f>A1</f><v>text</v></c><c r="D1" t="inlineStr"><is><t>in</t><r><rPr/><t>line</t></r><rPh><t>no</t></rPh></is></c></row>"#,
            r#"<row r="1"><c r="E1" t="b"><v>1</v></c><c r="F1" t="e"><v>#DIV/0!</v></c><c r="G1" t="d"><v>2026-09-11</v></c></row>"#,
            r#"<row r="1"><c r="A1" s="3"/><c r="B1"><f>SUM(B2:B9)</f></c><c r="C1"><f>X</f><v></v></c><c r="D1" t="str"><f>""</f><v/></c></row>"#,
            r#"<row r="1"><c r="E1"><f t="shared" ref="E1:E5" si="0">A1*2</f><v>2</v></c></row><row r="2"><c r="E2"><f t="shared" si="0"/><v>4</v></c></row>"#,
            r#"<row r="1"><c r="A1"><f t="array" ref="A1:A3">SUM(B1:B3*C1:C3)</f><v>6</v></c><c r="B1"><f t="dataTable" ref="B1:B3" dt2D="0"/><v>1</v></c></row>"#,
            r#"<row><c><v>1</v></c><c><v>2</v></c></row><row><c><v>3</v></c></row><row r="7"/><row><c r="C8"><v>4</v></c></row>"#,
            "<row r=\"1\"><c r=\"A1\" t=\"str\"><v>a&amp;b&#10;c&#x41;\r\nd\re<![CDATA[<x>\r\ny]]></v></c></row>",
            "<row r=\"1\"><c r=\" A1\"><v>1</v></c><c r=\"B&#49;\" s=\"\t2\"><f t=\"shared\" ref=\"B1:B2\r\n\" si=\"0\">B&amp;1</f></c></row>",
            r#"<row r="1"><c r="A1" t="inlineStr"><is><t xml:space="preserve">  padded  </t></is></c><c r="B1" t="str"><v>  </v></c></row>"#,
            r#"<row r="1"><c r="A1"><v>1<!-- a note --><?pi x?>2<x>3</x></v><v>9</v><f>A2</f><f>A3</f></c></row>"#,
            r#"<row r="1" xmlns:o="urn:other"><c r="A1" o:r="Z9" o:t="s"><v>5</v></c></row>"#,
            r#"<row r="1"><c r="A1" t="inlineStr"><is/></c><c r="B1" t="inlineStr"><is><t/></is></c><c r="C1" t="str"><v/></c></row>"#,
        ] {
            reads_as_the_tree(&sheet(body));
        }
        for xml in [
            format!(
                r#"<x:worksheet xmlns:x="{NS}"><x:sheetData><x:row r="1"><x:c r="A1" t="s"><x:v>4</x:v></x:c></x:row></x:sheetData></x:worksheet>"#
            ),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<worksheet xmlns=\"{NS}\"><dimension ref=\"A1\"/><sheetData><row r=\"1\"><c r=\"A1\"><v>1</v></c></row></sheetData><sheetData><row r=\"1\"><c r=\"B1\"><v>2</v></c></row></sheetData></worksheet>"
            ),
            format!(r#"<worksheet xmlns="{NS}"/>"#),
            format!(r#"<worksheet xmlns="{NS}"><sheetData/></worksheet>"#),
        ] {
            reads_as_the_tree(&xml);
        }
    }

    /// The tree's own failures, for a part that is well-formed but says
    /// something a cell cannot be, come back from the walker word for word.
    #[test]
    fn what_the_part_says_wrongly_fails_the_walk_as_it_failed_the_tree() {
        for body in [
            r#"<row r="one"><c r="A1"><v>1</v></c></row>"#,
            r#"<row r="1"><c r="A"><v>1</v></c></row>"#,
            r#"<row r="1"><c r="A1"><f t="shared" si="first"/><v>1</v></c></row>"#,
            r#"<row r="1"><c r="A1" t="picture"><v>1</v></c></row>"#,
            r#"<row r="1"><c r="A1" s="none"/></row>"#,
            r#"<row r="1"><c r="A1"><f t="magic">A2</f><v>1</v></c></row>"#,
            r#"<row r="1"><c r="XFD1"><v>1</v></c><c><v>2</v></c></row>"#,
            r#"<row r="1"><c r="A1" s="x"><v>1</v></c><c r="B"><v>2</v></c></row>"#,
        ] {
            let xml = sheet(body);
            let walked = walked(xml.as_bytes(), Every::default()).expect("walked");
            let err = walked.clone().expect_err(body);
            assert_eq!(err.code(), ErrorCode::Unreadable, "{body}");
            assert_eq!(walked, treed(xml.as_bytes(), Every::default()), "{body}");
        }
        let not_a_worksheet = r#"<chartsheet><sheetData><row r="x"/></sheetData></chartsheet>"#;
        assert_eq!(
            walked(not_a_worksheet.as_bytes(), Every::default()).expect("walked"),
            treed(not_a_worksheet.as_bytes(), Every::default()),
        );
    }

    /// Whatever the tree's parser refuses goes back to the tree, so that the
    /// failure is the parser's, said as it always was. So does a part whose
    /// cells fail early and whose markup fails later: the tree said the
    /// latter, having parsed before it read a cell.
    #[test]
    fn a_part_the_trees_parser_refuses_is_left_to_the_tree() {
        for body in [
            r#"<row r="1"><c r="A1"><v>1</v></c>"#,
            r#"<row r="1"><c r="A1"><v>1</c></row>"#,
            r#"<row r="1" r="2"/>"#,
            r#"<p:row r="1"/>"#,
            r#"<row p:r="1"/>"#,
            r#"<row r="1"><c r="A1"><v>&nbsp;</v></c></row>"#,
            r#"<row r="1"><c r="A1"><v>&#1;</v></c></row>"#,
            "<row r=\"1\"><c r=\"A1\"><v>\u{1}</v></c></row>",
            r#"<row r="1"><1c/></row>"#,
            r#"<row r="1"><!-- a -- b --></row>"#,
            r#"<row r="1"><c r="<"/></row>"#,
            r#"<row r="1"><c r="A1"><v>]]></v></c></row>"#,
            r#"<row r="x"><c r="A1"><v>1</v></c></row><row>"#,
        ] {
            let xml = sheet(body);
            assert!(
                walked(xml.as_bytes(), Every::default()).is_none(),
                "{body} must be left to the tree"
            );
            let err = treed(xml.as_bytes(), Every::default()).expect_err(body);
            assert_eq!(err.code(), ErrorCode::Unreadable, "{body}");
        }
        for xml in [
            format!("{}<worksheet/>", sheet("")),
            format!("{} trailing", sheet("")),
            format!("<!DOCTYPE worksheet>{}", sheet("")),
            format!("  <?xml version=\"1.0\"?>{}", sheet("")),
        ] {
            assert!(walked(xml.as_bytes(), Every::default()).is_none(), "{xml}");
        }
        let mut bytes = sheet(r#"<row r="1"><c r="A1" t="str"><v>x</v></c></row>"#).into_bytes();
        let at = bytes.iter().position(|&byte| byte == b'x').expect("an x");
        bytes[at] = 0xFF;
        assert!(walked(&bytes, Every::default()).is_none(), "not UTF-8");
    }

    /// The byte-order-mark test ADR-0010 asks for: a part beginning with one
    /// reads the same cells, and the range reported for each cell indexes
    /// the decompressed part as stored, mark and all.
    #[test]
    fn a_byte_order_mark_changes_no_cell_and_the_ranges_count_it() {
        let xml = sheet(
            r#"<row r="1"><c r="A1"><v>1</v></c><c r="B1" t="inlineStr"><is><t>é</t></is></c></row><row r="2"><c r="A2" t="str"/><c r="B2"><f>A1</f></c></row>"#,
        );
        let marked = [BYTE_ORDER_MARK, xml.as_bytes()].concat();

        let mut plain = Every::default();
        let mut with_mark = Every::default();
        let done = |walked| matches!(walked, Ok(Walked::Done { failure: None, .. }));
        assert!(done(walk(xml.as_bytes(), &mut plain)));
        assert!(done(walk(&marked[..], &mut with_mark)));

        assert_eq!(plain.cells, with_mark.cells);
        let elements: Vec<&[u8]> = with_mark
            .ranges
            .iter()
            .map(|range| &marked[range.start as usize..range.end as usize])
            .collect();
        assert_eq!(
            elements,
            [
                &br#"<c r="A1"><v>1</v></c>"#[..],
                "<c r=\"B1\" t=\"inlineStr\"><is><t>é</t></is></c>".as_bytes(),
                &br#"<c r="B2"><f>A1</f></c>"#[..],
            ]
        );
        for (plain, marked) in plain.ranges.iter().zip(&with_mark.ranges) {
            assert_eq!((marked.start, marked.end), (plain.start + 3, plain.end + 3));
        }
        assert_eq!(
            treed(&marked[3..], Every::default()),
            Ok(with_mark.cells),
            "and the cells are the ones the tree reads"
        );
    }

    /// The envelope sections come back as the tree reads them, wherever in
    /// the part they are and whatever prefix they are written under.
    #[test]
    fn the_envelope_reads_as_the_whole_tree_does() {
        let x14 = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
        let xm = "http://schemas.microsoft.com/office/excel/2006/main";
        let cases = [
            format!(
                r#"<worksheet xmlns="{NS}"><cols><col min="1" max="2" style="7"/></cols><sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><sheetProtection sheet="1"/><mergeCells count="2"><mergeCell ref="A1:B2"/><mergeCell ref="$c$3:D4"/></mergeCells><dataValidations><dataValidation type="list" sqref="A1 B2"><formula1>"a,b"</formula1></dataValidation></dataValidations></worksheet>"#
            ),
            format!(
                r#"<w:worksheet xmlns:w="{NS}" xmlns:x14="{x14}" xmlns:xm="{xm}"><w:sheetData/><w:mergeCells><w:mergeCell ref="B:C"/></w:mergeCells><w:extLst><w:ext uri="x"><x14:dataValidations><x14:dataValidation type="list"><x14:formula1><xm:f>Lists!$A$1:$A$3</xm:f></x14:formula1><xm:sqref>C1:C9</xm:sqref></x14:dataValidation></x14:dataValidations></w:ext></w:extLst></w:worksheet>"#
            ),
            format!(
                r#"<worksheet xmlns="{NS}"><mergeCells><mergeCell ref="A1:A2"/></mergeCells><sheetProtection sheet="0"/><sheetData/><mergeCells><mergeCell ref="Z1:Z2"/></mergeCells><dataValidations><dataValidation/></dataValidations><cols><col min="3" max="3" style="2"/></cols></worksheet>"#
            ),
        ];
        let merged = || OfEnvelope(|document: &Document| worksheet::merged_areas(document, "S"));
        let spelled = |found: Result<Vec<Area>>| {
            found.map(|areas| areas.into_iter().map(Area::a1).collect::<Vec<_>>())
        };
        let protected = || OfEnvelope(worksheet::sheet_protected);
        let validations =
            || OfEnvelope(|document: &Document| crate::validations::declared(document, "S"));
        let styles = || {
            OfEnvelope(|document: &Document| {
                let sheet = Worksheet::of(document)?;
                (1..4)
                    .map(|column| {
                        sheet.style_of_an_absent_cell(Cell::new(column, 9).expect("a cell"))
                    })
                    .collect::<Result<Vec<_>>>()
            })
        };
        for xml in &cases {
            let xml = xml.as_bytes();
            assert_eq!(
                spelled(walked(xml, merged()).expect("walked")),
                spelled(treed(xml, merged()))
            );
            assert_eq!(
                walked(xml, protected()).expect("walked"),
                treed(xml, protected())
            );
            assert_eq!(
                walked(xml, validations()).expect("walked"),
                treed(xml, validations())
            );
            assert_eq!(walked(xml, styles()).expect("walked"), treed(xml, styles()));
        }
    }

    /// A reading of the envelope alone reads no cell, so a cell the tree
    /// could not read stops nothing, as it stopped nothing before.
    #[test]
    fn a_reading_of_the_envelope_reads_no_cell() {
        let xml = sheet(r#"<row r="1"><c r="A" t="picture"><v>1</v></c></row>"#);

        assert_eq!(
            walked(xml.as_bytes(), OfEnvelope(worksheet::sheet_protected)).expect("walked"),
            Ok(false)
        );
    }
}
