//! Reading cells: from the targets a caller named, or the sheets, to what the
//! package holds at each of them.
//!
//! This is where the pieces meet. [`crate::target`] says which cell and part
//! an operand names, [`crate::worksheet`] says what the cell element holds,
//! [`crate::strings`] turns a shared-string index into text, and
//! [`crate::styles`] says what a style index locks and hides. Nothing below
//! this module knows a target was ever named.
//!
//! Every target is resolved before any part is read, so one naming a sheet
//! the package does not have fails before a single worksheet is parsed. A
//! part is then read once however many targets land on it, and the shared
//! string table, which may be the largest part in the package, is read only
//! if some cell turns out to be a shared string. The styles part is read
//! once per read, whatever the number of cells, because every cell needs it.

use std::io::{Read, Seek};
use std::ops::Range;

use roxmltree::Document;

use crate::error::{Error, Result};
use crate::package::Package;
use crate::r1c1::Forms;
use crate::reference::{Address, Area, Cell};
use crate::relationships::Relationships;
use crate::strings::SharedStrings;
use crate::styles::Styles;
use crate::target::{Resolution, parts_of, resolve, resolve_sheet};
use crate::walk::{self, CellElement, Reading, RowElement, Visit};
use crate::workbook::Workbook;
use crate::worksheet::{self, Formula, FormulaRole, Found, Stored, StoredType, Worksheet};

/// A cell's value, typed by what the cell stores.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A number, as stored, and always finite: a number cell whose text is
    /// not a number is unreadable rather than reported as something else.
    Number(f64),
    /// Text: a shared or inline string with its rich-text runs concatenated,
    /// a formula's cached string, an error value, or a stored ISO date.
    Text(String),
    /// A boolean.
    Bool(bool),
    /// The cell stores no value.
    Empty,
}

/// One target, and what the package holds at the cell it named.
#[derive(Debug, Clone, PartialEq)]
pub struct CellReport {
    /// The target exactly as it was given.
    pub target: String,
    /// The defined name it went through, in the package's own spelling, or
    /// `None` when the target was an address.
    pub name: Option<String>,
    /// The cell it resolved to, and what that cell holds.
    pub cell: ReadCell,
}

/// One cell, and what the package holds there: what `get` answers for a
/// target, and what `cells` answers for each occupied cell of a sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadCell {
    /// The cell, in the package's own spelling.
    pub address: Address,
    /// The type the value is stored as.
    pub kind: StoredType,
    /// The value, typed.
    pub value: Value,
    /// The exact stored text; for a shared-string cell, the string index.
    /// An inline string stores its text itself, so its raw text is that
    /// text: there is no other stored form of it to report.
    pub raw: Option<String>,
    /// The cell's formula, if it has one.
    pub formula: Option<Formula>,
    /// The style index, or `None` for a cell the part does not hold.
    pub style: Option<u32>,
    /// Whether the cell's format locks it against editing on a protected
    /// sheet. A cell the part does not hold is reported under the format it
    /// would show under, its row's or its column's, though it carries no
    /// style of its own.
    pub locked: bool,
    /// Whether the cell's format hides its formula on a protected sheet,
    /// read the same way.
    pub hidden: bool,
}

/// One sheet a `cells` operand named, and every occupied cell it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetReport {
    /// The sheet, in the package's own spelling.
    pub sheet: String,
    /// The extent of its occupied cells, as `A1:AF44`, or `B2` where there is
    /// one; `None` where there are none.
    pub extent: Option<String>,
    /// Whether the sheet is protected, which is what makes a locked cell one
    /// that cannot be edited.
    pub protected: bool,
    /// Its occupied cells, in the order the part holds them.
    pub cells: Vec<ReadCell>,
}

/// Read one cell per target, in the order the targets were given.
///
/// Any target that cannot be resolved fails the whole read, because a caller
/// asking for several cells is asking about one package and a partial answer
/// would have to be told apart from a whole one. Under `r1c1` each formula is
/// given its R1C1 form, a shared child its master's, wherever in the sheet
/// the master is.
pub fn read<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    targets: &[String],
    r1c1: bool,
) -> Result<Vec<CellReport>> {
    let rels = Relationships::read(package, workbook.part())?;
    let resolved: Vec<Resolution> = targets
        .iter()
        .map(|target| resolve(package, &rels, workbook, target))
        .collect::<Result<_>>()?;

    let stored = read_cells(package, &resolved, r1c1)?;
    // The shared string table may be the largest part in the package, so it
    // is read once, and only if some cell turned out to be a shared string.
    let wanted = stored.iter().any(|held| match held {
        Held::Cell(cell) => cell.kind == StoredType::Shared,
        Held::Absent(_) => false,
    });
    let strings = match wanted {
        true => SharedStrings::read(package, &rels)?,
        false => SharedStrings::default(),
    };
    let styles = Styles::read(package, &rels)?;
    resolved
        .into_iter()
        .zip(stored)
        .map(|(at, stored)| report(&strings, &styles, at, stored))
        .collect()
}

/// What a resolved target turned up in its part.
#[derive(Debug, Clone, PartialEq)]
enum Held {
    /// The cell element, and what it stores.
    Cell(Stored),
    /// No cell element, and the style the cell would show under: its row's
    /// or its column's, or none.
    Absent(Option<u32>),
}

/// The cell element behind each resolved target, or, where the part holds
/// none, the style Excel would show the cell under.
///
/// Each part is walked once however many targets landed on it, so reading a
/// column of cells costs one walk rather than one per cell, and the walk of
/// a part stops looking at cells once every target in it has been found.
fn read_cells<R: Read + Seek>(
    package: &mut Package<R>,
    resolved: &[Resolution],
    r1c1: bool,
) -> Result<Vec<Held>> {
    let parts = parts_of(resolved.iter());
    let readings = parts
        .iter()
        .map(|part| {
            let targets = resolved
                .iter()
                .filter(|at| at.part == *part)
                .map(|at| (at.address.cell, Hunt::Rows))
                .collect();
            (part.clone(), Targets::new(targets, r1c1))
        })
        .collect();
    let mut found = walk::read(package, readings)?.into_iter();
    let mut stored = vec![Held::Absent(None); resolved.len()];
    for part in &parts {
        let mut held = found.next().unwrap_or_default().into_iter();
        for (index, at) in resolved.iter().enumerate() {
            if at.part == *part {
                stored[index] = held.next().unwrap_or(Held::Absent(None));
            }
        }
    }
    Ok(stored)
}

/// How far the hunt for one target has got in the walk of its part.
#[derive(Clone)]
enum Hunt {
    /// Its row has not turned up.
    Rows,
    /// Its row is the one being walked, which is the first row of its number.
    InRow,
    /// Its row came and went without it: the cell is absent, and the row's
    /// style and custom format, if it had one, are what it would show under.
    Absent(Option<(Option<String>, Option<String>)>),
    /// The cell element, and what reading it came to.
    Found(Result<Stored>),
}

/// What `get` looks for in one worksheet part: its targets' cells, each found
/// the way [`Worksheet::cell`] finds one, by the first row of its number and
/// the first cell in that row at its address, so that what is read and what
/// fails is what the tree would have read and failed on.
struct Targets {
    targets: Vec<(Cell, Hunt)>,
    /// The number of the row being walked, and the column of the last cell in
    /// it, counted as [`Worksheet::cell`] counts them.
    number: u32,
    column: u32,
    /// The style attributes of the row being walked.
    row: Option<(Option<String>, Option<String>)>,
    /// How many targets are still looking for their row, and how many are
    /// looking in the row being walked, so that a row or a cell no target is
    /// looking for costs nothing.
    searching: usize,
    in_row: usize,
    /// The R1C1 forms of the shared formulas passed, where the read asked
    /// for R1C1 forms. Every master is noted as the walk passes it, target
    /// or not, because a target further down may be one of its children.
    forms: Option<Forms>,
}

impl Targets {
    fn new(targets: Vec<(Cell, Hunt)>, r1c1: bool) -> Self {
        Targets {
            searching: targets.len(),
            targets,
            number: 0,
            column: 0,
            row: None,
            in_row: 0,
            forms: r1c1.then(Forms::default),
        }
    }

    /// Note `element`, at `at`, where it is a shared master and R1C1 forms
    /// are wanted.
    fn note(&mut self, element: &CellElement, at: Cell) {
        if let (Some(forms), Some((group, text))) = (&mut self.forms, element.shared_master()) {
            forms.note(group, text, at);
        }
    }

    /// Every target still looking in this row is answered with `outcome`.
    fn settle_row(&mut self, outcome: impl Fn() -> Hunt) {
        for (_, hunt) in &mut self.targets {
            if matches!(hunt, Hunt::InRow) {
                *hunt = outcome();
            }
        }
        self.in_row = 0;
    }
}

impl Visit for Targets {
    fn wants_cells(&self) -> bool {
        self.searching + self.in_row > 0
    }

    /// A row whose number does not read fails every target still looking
    /// for its row, as the tree's row search would have failed it, and
    /// leaves alone those that had found theirs.
    fn row(&mut self, row: &RowElement) -> Result<()> {
        if self.searching == 0 {
            return Ok(());
        }
        let number = match row.number(self.number) {
            Ok(number) => number,
            Err(err) => {
                for (_, hunt) in &mut self.targets {
                    if matches!(hunt, Hunt::Rows) {
                        *hunt = Hunt::Found(Err(err.clone()));
                    }
                }
                self.searching = 0;
                return Ok(());
            }
        };
        self.number = number;
        self.column = 0;
        self.row = Some((row.s.clone(), row.custom_format.clone()));
        for (cell, hunt) in &mut self.targets {
            if matches!(hunt, Hunt::Rows) && cell.row() == number {
                *hunt = Hunt::InRow;
                self.searching -= 1;
                self.in_row += 1;
            }
        }
        Ok(())
    }

    fn cell(&mut self, element: &mut CellElement) -> Result<()> {
        if self.in_row == 0 {
            // A row no target is in is passed for its shared masters alone,
            // and a cell that does not say plainly where it is is passed
            // over, as the tree's search would never have read it.
            if self.forms.is_some() {
                let at = match element.r() {
                    Some(r) => worksheet::addressed(r).ok(),
                    None => Cell::new(self.column + 1, self.number),
                };
                if let Some(at) = at {
                    self.column = at.column();
                    self.note(element, at);
                }
            }
            return Ok(());
        }
        let at = match element.r() {
            Some(r) => match worksheet::addressed(r) {
                Ok(at) => at,
                Err(err) => {
                    self.settle_row(|| Hunt::Found(Err(err.clone())));
                    return Ok(());
                }
            },
            // Past the last column of the grid there is no cell left to be
            // one wanted, and none after it either.
            None => match Cell::new(self.column + 1, self.number) {
                Some(at) => at,
                None => {
                    let row = self.row.clone();
                    self.settle_row(|| Hunt::Absent(row.clone()));
                    return Ok(());
                }
            },
        };
        self.column = at.column();
        if self
            .targets
            .iter()
            .any(|(cell, hunt)| *cell == at && matches!(hunt, Hunt::InRow))
        {
            let mut stored = element.stored(at);
            if let (
                Some(forms),
                Ok(Stored {
                    formula: Some(formula),
                    ..
                }),
            ) = (&mut self.forms, &mut stored)
            {
                formula.r1c1 = forms.of(formula, at);
            }
            for (cell, hunt) in &mut self.targets {
                if *cell == at && matches!(hunt, Hunt::InRow) {
                    *hunt = Hunt::Found(stored.clone());
                    self.in_row -= 1;
                }
            }
        } else {
            self.note(element, at);
        }
        Ok(())
    }

    fn row_end(&mut self, _range: Range<u64>) -> Result<()> {
        let row = self.row.take();
        self.settle_row(|| Hunt::Absent(row.clone()));
        Ok(())
    }
}

impl Reading for Targets {
    type Out = Vec<Held>;

    fn finish(self, envelope: &Document) -> Result<Vec<Held>> {
        let sheet = Worksheet::of(envelope)?;
        self.targets
            .into_iter()
            .map(|(cell, hunt)| {
                Ok(match hunt {
                    Hunt::Found(stored) => Held::Cell(stored?),
                    // A row declaring a custom format gives its style to
                    // every cell in it; failing that, the columns say, and
                    // the envelope holds those.
                    Hunt::Absent(Some((style, custom)))
                        if worksheet::truthy(custom.as_deref())
                            && worksheet::number(style.as_deref()).is_some() =>
                    {
                        Held::Absent(worksheet::number(style.as_deref()))
                    }
                    Hunt::Rows | Hunt::InRow | Hunt::Absent(_) => {
                        Held::Absent(sheet.style_of_an_absent_cell(cell)?)
                    }
                })
            })
            .collect()
    }

    fn tree(&self, document: &Document) -> Result<Vec<Held>> {
        let sheet = Worksheet::of(document)?;
        self.targets
            .iter()
            .map(|(cell, _)| {
                Ok(match sheet.cell(*cell)? {
                    Found::Cell(mut stored) => {
                        if let (Some(_), Some(formula)) = (&self.forms, &mut stored.formula) {
                            formula.r1c1 = form_off_the_tree(&sheet, formula, *cell);
                        }
                        Held::Cell(stored)
                    }
                    Found::Absent => Held::Absent(sheet.style_of_an_absent_cell(*cell)?),
                })
            })
            .collect()
    }
}

/// The R1C1 form of `formula`, held in `cell` of `sheet`: a shared child's
/// from the master before it in the part, as the walk would have met it.
fn form_off_the_tree(sheet: &Worksheet, formula: &Formula, cell: Cell) -> Option<String> {
    let mut forms = Forms::default();
    if let (FormulaRole::SharedChild, Some(group)) = (formula.role, formula.group)
        && let Some((at, text)) = sheet.master_before(group, cell)
    {
        forms.note(group, &text, at);
    }
    forms.of(formula, cell)
}

fn report(
    strings: &SharedStrings,
    styles: &Styles,
    at: Resolution,
    stored: Held,
) -> Result<CellReport> {
    Ok(CellReport {
        target: at.target,
        name: at.name,
        cell: read_cell(strings, styles, at.address, stored)?,
    })
}

/// What the package holds at `address`, from the cell element there, or from
/// its absence where there is none.
fn read_cell(
    strings: &SharedStrings,
    styles: &Styles,
    address: Address,
    stored: Held,
) -> Result<ReadCell> {
    let stored = match stored {
        Held::Cell(stored) => stored,
        Held::Absent(shown_under) => {
            let protection = styles.protection(shown_under.unwrap_or(0), &address)?;
            return Ok(ReadCell {
                address,
                kind: StoredType::Empty,
                value: Value::Empty,
                raw: None,
                formula: None,
                style: None,
                locked: protection.locked,
                hidden: protection.hidden,
            });
        }
    };
    let value = value_of(&stored, &address, strings)?;
    let protection = styles.protection(stored.style, &address)?;
    Ok(ReadCell {
        address,
        kind: stored.kind,
        value,
        raw: stored.raw,
        formula: stored.formula,
        style: Some(stored.style),
        locked: protection.locked,
        hidden: protection.hidden,
    })
}

/// Which of a sheet's occupied cells `cells` reports: by default all of them.
///
/// `formulas` and `strings` are kinds of cell to keep, and a cell matching
/// any kind given is kept; with neither given, every kind is. `areas` is a
/// restriction on top: given any, a cell is kept only inside one of them. A
/// filter only ever drops occupied cells. It never adds a row for a cell the
/// sheet does not hold, which is what keeps it a filter rather than the range
/// target ADR-0008 turned down.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// Keep the cells holding a formula, of any role.
    pub formulas: bool,
    /// Keep the cells whose stored type is a string: a shared string, an
    /// inline string, or a formula's string result.
    pub strings: bool,
    /// Keep only the cells inside at least one of these, on every sheet read.
    pub areas: Vec<Area>,
}

impl Filter {
    /// Whether the cell at `cell`, storing `stored`, is one to report.
    fn keeps(&self, cell: Cell, stored: &Stored) -> bool {
        let any_kind = !self.formulas && !self.strings;
        let of_a_kind = any_kind
            || (self.formulas && stored.formula.is_some())
            || (self.strings
                && matches!(
                    stored.kind,
                    StoredType::Shared | StoredType::InlineString | StoredType::FormulaString
                ));
        of_a_kind && (self.areas.is_empty() || self.areas.iter().any(|area| area.contains(cell)))
    }
}

/// Read the occupied cells `filter` keeps of each sheet `sheets` names, in
/// the order the sheets were named and, within each, in the order the part
/// holds them.
///
/// Every sheet is resolved before any part is read, as targets are, and
/// any cell that cannot be read fails the whole read, for the reason
/// [`read`] gives. A sheet named twice is answered twice; its part is parsed
/// once. The filter is applied as each part is walked, so a cell it drops is
/// never read into a [`ReadCell`]; the extent is still that of every
/// occupied cell, so a narrowed answer says how far the sheet goes. Under
/// `r1c1` each formula kept is given its R1C1 form, a shared child its
/// master's, whether or not the filter kept the master.
pub fn read_sheets<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    sheets: &[String],
    filter: &Filter,
    r1c1: bool,
) -> Result<Vec<SheetReport>> {
    let rels = Relationships::read(package, workbook.part())?;
    let resolved: Vec<(String, String)> = sheets
        .iter()
        .map(|sheet| resolve_sheet(package, &rels, workbook, sheet))
        .collect::<Result<_>>()?;

    // Each part is walked once, however many of the sheets named use it,
    // and each sheet named knows which of the parts walked is its own.
    let mut distinct: Vec<String> = Vec::new();
    let mut slots: Vec<usize> = Vec::with_capacity(resolved.len());
    for (_, part) in &resolved {
        let slot = match distinct.iter().position(|seen| seen == part) {
            Some(slot) => slot,
            None => {
                distinct.push(part.clone());
                distinct.len() - 1
            }
        };
        slots.push(slot);
    }
    let readings = distinct
        .into_iter()
        .map(|part| (part, Occupied::new(filter, r1c1)))
        .collect();
    let mut held: Vec<ReadPart> = walk::read(package, readings)?
        .into_iter()
        .map(|(kept, extent, protected)| ReadPart {
            kept,
            extent,
            protected,
        })
        .collect();

    let wanted = held
        .iter()
        .flat_map(|read| read.kept.iter())
        .any(|(_, cell)| cell.kind == StoredType::Shared);
    let strings = match wanted {
        true => SharedStrings::read(package, &rels)?,
        false => SharedStrings::default(),
    };
    let styles = Styles::read(package, &rels)?;
    let mut reports = Vec::with_capacity(resolved.len());
    for (index, ((sheet, _), &slot)) in resolved.into_iter().zip(&slots).enumerate() {
        let read = &mut held[slot];
        let mut cells = Vec::with_capacity(read.kept.len());
        let mut answer_cell = |cell: Cell, stored: Stored| -> Result<()> {
            let address = Address {
                sheet: sheet.clone(),
                cell,
            };
            cells.push(read_cell(&strings, &styles, address, Held::Cell(stored))?);
            Ok(())
        };
        // The last sheet to use a part takes its cells, each chunk given up
        // once its cells are made, so that at most one chunk's cells are
        // held twice at once; a sheet using the part before then copies.
        match slots[index + 1..].contains(&slot) {
            true => {
                for (cell, stored) in read.kept.iter() {
                    answer_cell(*cell, stored.clone())?;
                }
            }
            false => {
                for (cell, stored) in std::mem::take(&mut read.kept).into_cells() {
                    answer_cell(cell, stored)?;
                }
            }
        }
        reports.push(SheetReport {
            sheet,
            extent: read.extent.clone(),
            protected: read.protected,
            cells,
        });
    }
    Ok(reports)
}

/// One worksheet part `cells` has read: the occupied cells the filter kept,
/// the extent of all of them, and whether it protects its sheet.
struct ReadPart {
    kept: Kept,
    extent: Option<String>,
    protected: bool,
}

/// The cells a walk kept of one part, in part order, in chunks of [`CHUNK`]
/// rather than one list, so that the answer made of them can give them up a
/// chunk at a time instead of holding every one of them twice (#81).
#[derive(Debug, Clone, Default, PartialEq)]
struct Kept {
    chunks: Vec<Vec<(Cell, Stored)>>,
}

/// Cells to a chunk of [`Kept`]: few enough that a chunk is a small part of
/// a large answer, many enough that the list of chunks is a small part of a
/// chunk.
const CHUNK: usize = 4_096;

impl Kept {
    /// Keep one more cell, after every cell kept so far.
    fn push(&mut self, cell: Cell, stored: Stored) {
        match self.chunks.last_mut() {
            Some(chunk) if chunk.len() < CHUNK => chunk.push((cell, stored)),
            _ => {
                let mut chunk = Vec::with_capacity(CHUNK);
                chunk.push((cell, stored));
                self.chunks.push(chunk);
            }
        }
    }

    /// The number of cells kept.
    fn len(&self) -> usize {
        self.chunks.iter().map(Vec::len).sum()
    }

    /// The cells kept, in the order they were kept.
    fn iter(&self) -> impl Iterator<Item = &(Cell, Stored)> {
        self.chunks.iter().flatten()
    }

    /// The cells kept, in the order they were kept, each chunk dropped as
    /// soon as its last cell is taken.
    fn into_cells(self) -> impl Iterator<Item = (Cell, Stored)> {
        self.chunks.into_iter().flatten()
    }
}

/// What `cells` keeps of one worksheet part as it is walked: the occupied
/// cells the filter keeps, and the extent of all of them. The rows and
/// cells are counted as [`Worksheet::occupied`] counts them, and fail where
/// it fails.
struct Occupied<'f> {
    filter: &'f Filter,
    number: u32,
    column: u32,
    kept: Kept,
    extent: Extent,
    /// The R1C1 forms of the shared formulas passed, where the read asked
    /// for R1C1 forms.
    forms: Option<Forms>,
}

impl<'f> Occupied<'f> {
    fn new(filter: &'f Filter, r1c1: bool) -> Self {
        Occupied {
            filter,
            number: 0,
            column: 0,
            kept: Kept::default(),
            extent: Extent::default(),
            forms: r1c1.then(Forms::default),
        }
    }

    /// Take in one occupied cell: it grows the extent whether or not the
    /// filter keeps it. A shared master is given its R1C1 form whether or
    /// not the filter keeps it, because a child the filter keeps takes that
    /// form; any other formula only if it is kept.
    fn take(&mut self, cell: Cell, mut stored: Stored) {
        self.extent.cover(cell);
        let keeps = self.filter.keeps(cell, &stored);
        if let (Some(forms), Some(formula)) = (&mut self.forms, &mut stored.formula)
            && (keeps || formula.role == FormulaRole::SharedMaster)
        {
            formula.r1c1 = forms.of(formula, cell);
        }
        if keeps {
            self.kept.push(cell, stored);
        }
    }
}

impl Visit for Occupied<'_> {
    fn wants_cells(&self) -> bool {
        true
    }

    fn row(&mut self, row: &RowElement) -> Result<()> {
        self.number = row.number(self.number)?;
        self.column = 0;
        Ok(())
    }

    fn cell(&mut self, element: &mut CellElement) -> Result<()> {
        let at = element.address(self.column, self.number)?;
        self.column = at.column();
        let stored = element.stored(at)?;
        if stored.raw.is_some() || stored.formula.is_some() {
            self.take(at, stored);
        }
        Ok(())
    }
}

impl Reading for Occupied<'_> {
    /// The kept cells, the extent, and whether the sheet is protected.
    type Out = (Kept, Option<String>, bool);

    fn finish(self, envelope: &Document) -> Result<Self::Out> {
        let protected = worksheet::sheet_protected(envelope)?;
        Ok((self.kept, self.extent.spelled(), protected))
    }

    fn tree(&self, document: &Document) -> Result<Self::Out> {
        let mut read = Occupied::new(self.filter, self.forms.is_some());
        Worksheet::of(document)?.occupied(|cell, stored| read.take(cell, stored))?;
        let protected = worksheet::sheet_protected(document)?;
        Ok((read.kept, read.extent.spelled(), protected))
    }
}

/// The smallest rectangle covering every cell it has been shown, grown one
/// cell at a time as a part is walked.
struct Extent {
    top: u32,
    left: u32,
    bottom: u32,
    right: u32,
}

impl Default for Extent {
    /// The extent of no cells, which every cell grows.
    fn default() -> Self {
        Extent {
            top: u32::MAX,
            left: u32::MAX,
            bottom: 0,
            right: 0,
        }
    }
}

impl Extent {
    /// Grow to cover `cell`.
    fn cover(&mut self, cell: Cell) {
        self.top = self.top.min(cell.row());
        self.left = self.left.min(cell.column());
        self.bottom = self.bottom.max(cell.row());
        self.right = self.right.max(cell.column());
    }

    /// The rectangle spelled as a reference, or `None` for no cells at all.
    fn spelled(&self) -> Option<String> {
        let from = Cell::new(self.left, self.top)?;
        let to = Cell::new(self.right, self.bottom)?;
        Some(match from == to {
            true => from.a1(),
            false => format!("{}:{}", from.a1(), to.a1()),
        })
    }
}

/// The typed value a cell's stored text stands for.
///
/// A cell whose text does not say what its type promises is a part
/// disagreeing with itself, and is unreadable rather than reported as some
/// other type: a caller switching on `type` must be able to trust `value`.
fn value_of(stored: &Stored, at: &Address, strings: &SharedStrings) -> Result<Value> {
    let raw = stored.raw.as_deref().unwrap_or_default().trim();
    Ok(match stored.kind {
        StoredType::Empty => Value::Empty,
        StoredType::Number => Value::Number(
            raw.parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .ok_or_else(|| {
                    Error::unreadable(format!(
                        "cell {at} is a number holding '{raw}', which is not a number"
                    ))
                })?,
        ),
        // A boolean is spelled the way the schema spells one, which is `1` or
        // `0`; `true` and `false` are the same value in that spelling.
        StoredType::Bool => Value::Bool(match raw {
            "1" | "true" => true,
            "0" | "false" => false,
            other => {
                return Err(Error::unreadable(format!(
                    "cell {at} is a boolean holding '{other}', which is not a boolean"
                )));
            }
        }),
        StoredType::Shared => {
            let index: usize = raw.parse().map_err(|_| {
                Error::unreadable(format!(
                    "cell {at} holds shared string index '{raw}', which is not an index"
                ))
            })?;
            Value::Text(
                strings
                    .get(index)
                    .ok_or_else(|| {
                        Error::unreadable(format!(
                            "cell {at} holds shared string {index}, and the table has {}",
                            strings.len()
                        ))
                    })?
                    .to_owned(),
            )
        }
        // Everything else is the text the cell holds, whitespace and all, so
        // the stored text rather than the trimmed one.
        StoredType::FormulaString
        | StoredType::InlineString
        | StoredType::ErrorValue
        | StoredType::Date => Value::Text(stored.raw.clone().unwrap_or_default()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use crate::walk::tests::{sheet, treed, walked};

    /// What `get` finds for `targets` in the part `xml` through the walker,
    /// which must read the part itself, and what it found off the tree.
    fn hunted(xml: &str, targets: &[&str]) -> (Result<Vec<Held>>, Result<Vec<Held>>) {
        hunted_in(xml, targets, false)
    }

    /// The same, giving each formula its R1C1 form where `r1c1` says to.
    fn hunted_in(
        xml: &str,
        targets: &[&str],
        r1c1: bool,
    ) -> (Result<Vec<Held>>, Result<Vec<Held>>) {
        let targets = || {
            let cells = targets.iter().map(|a1| {
                let cell = Cell::parse(a1).expect("the test asks for cells");
                (cell, Hunt::Rows)
            });
            Targets::new(cells.collect(), r1c1)
        };
        let walked = walked(xml.as_bytes(), targets()).expect("the walker reads the part");
        (walked, treed(xml.as_bytes(), targets()))
    }

    /// Each target is found, or not, and failed, or not, as the tree's search
    /// found and failed it: by the first row of its number and the first
    /// cell of its address there, failing on what the search passed before
    /// it got there and on nothing after.
    #[test]
    fn get_finds_and_fails_on_what_the_trees_search_found_and_failed_on() {
        let cases: [(&str, &[&str]); 9] = [
            (
                r#"<row r="1"><c r="A1"><v>1</v></c><c r="C1" s="2"/></row><row r="3" s="4" customFormat="1"><c r="B3"><v>2</v></c></row>"#,
                &["A1", "B1", "C1", "A3", "B3", "A9", "A1"],
            ),
            (
                r#"<row><c><v>1</v></c><c><v>2</v></c></row><row><c><v>3</v></c></row>"#,
                &["B1", "A2", "B2"],
            ),
            (
                r#"<row r="1"><c r="A1"><v>1</v></c></row><row r="x"/>"#,
                &["A1"],
            ),
            (
                r#"<row r="1"><c r="A1"><v>1</v></c></row><row r="x"/>"#,
                &["A1", "A5"],
            ),
            (
                r#"<row r="1"><c r="A1"><v>1</v></c><c r="B"/></row>"#,
                &["A1", "C1"],
            ),
            (
                r#"<row r="1"><c r="XFD1"/><c><v>2</v></c></row>"#,
                &["A2", "B1"],
            ),
            (
                r#"<row r="2"><c r="A2"><v>1</v></c></row><row r="2"><c r="B2"><v>2</v></c></row>"#,
                &["B2", "A2"],
            ),
            (
                r#"<row r="1"><c r="B5"><v>1</v></c><c><v>2</v></c></row><row r="5"/>"#,
                &["B5", "C1"],
            ),
            (
                r#"<row r="1"><c r="A1" t="picture"><v>1</v></c><c r="B1"><v>2</v></c></row>"#,
                &["B1", "A1"],
            ),
        ];
        for (body, targets) in cases {
            let xml = sheet(body);
            let (walked, tree) = hunted(&xml, targets);
            assert_eq!(walked, tree, "{body} {targets:?}");
        }
        let styled = format!(
            r#"<worksheet xmlns="{}"><cols><col min="1" max="2" style="7"/></cols><sheetData><row r="1" s="4"><c r="C1"><v>1</v></c></row><row r="2" s="5" customFormat="true"/></sheetData></worksheet>"#,
            "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
        );
        let (walked, tree) = hunted(&styled, &["A1", "D1", "A2", "B9"]);
        assert_eq!(
            walked,
            Ok(vec![
                Held::Absent(Some(7)),
                Held::Absent(None),
                Held::Absent(Some(5)),
                Held::Absent(Some(7)),
            ])
        );
        assert_eq!(walked, tree);
    }

    /// A shared master at B1 filled down to B3, a plain formula at C2, and a
    /// child at C3 of a group whose master the part does not hold.
    const FILLED: &str = r#"<row r="1"><c r="A1"><v>1</v></c><c r="B1"><f t="shared" ref="B1:B3" si="0">$A1*A$1</f><v>1</v></c></row><row r="2"><c r="B2"><f t="shared" si="0"/><v>1</v></c><c r="C2"><f>B2+1</f><v>2</v></c></row><row r="3"><c r="B3"><f t="shared" si="0"/><v>1</v></c><c r="C3"><f t="shared" si="1"/><v>1</v></c></row>"#;

    fn form_of(stored: &Stored) -> Option<&str> {
        stored.formula.as_ref()?.r1c1.as_deref()
    }

    /// Where the walker leaves a part to the tree, the tree must give the
    /// same R1C1 forms, so the translation cannot live in the walker alone.
    /// The filter here drops the master, whose form its children still take.
    #[test]
    fn cells_gives_the_same_r1c1_forms_through_the_walker_and_off_the_tree() {
        let xml = sheet(FILLED);
        let filter = Filter {
            areas: vec![Area::parse("B2:C3").expect("an area")],
            ..Filter::default()
        };
        let read = || Occupied::new(&filter, true);
        let walked = walked(xml.as_bytes(), read()).expect("the walker reads the part");
        let (kept, _, _) = walked.clone().expect("the part reads");
        let forms: Vec<(String, Option<&str>)> = kept
            .iter()
            .map(|(cell, stored)| (cell.a1(), form_of(stored)))
            .collect();
        assert_eq!(
            forms,
            [
                ("B2".to_owned(), Some("RC1*R1C[-1]")),
                ("C2".to_owned(), Some("RC[-1]+1")),
                ("B3".to_owned(), Some("RC1*R1C[-1]")),
                ("C3".to_owned(), None),
            ]
        );
        assert_eq!(walked, treed(xml.as_bytes(), read()));
    }

    /// `get` notes every master the walk passes, target or not, so a child
    /// asked for alone has its master's form, and the tree agrees.
    #[test]
    fn get_gives_a_child_asked_for_alone_its_masters_form_off_the_tree_too() {
        let xml = sheet(FILLED);
        for (target, expected) in [
            ("B3", Some("RC1*R1C[-1]")),
            ("B1", Some("RC1*R1C[-1]")),
            ("C2", Some("RC[-1]+1")),
            ("C3", None),
        ] {
            let (walked, tree) = hunted_in(&xml, &[target], true);
            let held = walked.clone().expect("the part reads");
            let Held::Cell(stored) = &held[0] else {
                panic!("{target} is in the part");
            };
            assert_eq!(form_of(stored), expected, "{target}");
            assert_eq!(walked, tree, "{target}");
        }
        let (walked, _) = hunted_in(&xml, &["B3"], false);
        let held = walked.expect("the part reads");
        assert!(matches!(&held[0], Held::Cell(stored) if form_of(stored).is_none()));
    }

    fn at() -> Address {
        Address {
            sheet: "Inputs".to_owned(),
            cell: Cell::parse("A1").expect("the test asks for a cell"),
        }
    }

    fn stored(kind: StoredType, raw: &str) -> Stored {
        Stored {
            kind,
            raw: Some(raw.to_owned()),
            formula: None,
            style: 0,
        }
    }

    fn value(kind: StoredType, raw: &str) -> Result<Value> {
        value_of(&stored(kind, raw), &at(), &SharedStrings::default())
    }

    fn rejects(kind: StoredType, raw: &str) {
        let err = value(kind, raw).expect_err(raw);
        assert_eq!(err.code(), ErrorCode::Unreadable, "{raw}");
        assert!(err.message().contains("Inputs!A1"), "{}", err.message());
    }

    #[test]
    fn a_number_cell_holding_no_number_is_unreadable_rather_than_reported_as_text() {
        // `type` and `value` are read together, so a caller switching on the
        // one must be able to trust the other.
        for raw in ["", "hello", "1,5", "inf", "NaN"] {
            rejects(StoredType::Number, raw);
        }
    }

    #[test]
    fn a_text_cell_holding_the_empty_string_is_that_value_and_not_an_absent_one() {
        // What Excel writes for a formula that calculated to `""`. The
        // number case above refuses an empty raw, and must keep doing so;
        // the two text types answer with it instead (ADR-0007).
        for kind in [StoredType::FormulaString, StoredType::InlineString] {
            assert_eq!(value(kind, "").unwrap(), Value::Text(String::new()));
        }

        // The cell with no value element at all, which is the other thing.
        let absent = Stored {
            kind: StoredType::Empty,
            raw: None,
            formula: None,
            style: 0,
        };
        assert_eq!(
            value_of(&absent, &at(), &SharedStrings::default()).unwrap(),
            Value::Empty
        );
    }

    #[test]
    fn a_boolean_cell_takes_both_spellings_the_schema_allows_and_nothing_else() {
        assert_eq!(value(StoredType::Bool, "1").unwrap(), Value::Bool(true));
        assert_eq!(value(StoredType::Bool, "true").unwrap(), Value::Bool(true));
        assert_eq!(value(StoredType::Bool, "0").unwrap(), Value::Bool(false));
        assert_eq!(
            value(StoredType::Bool, "false").unwrap(),
            Value::Bool(false)
        );
        for raw in ["", "yes", "2"] {
            rejects(StoredType::Bool, raw);
        }
    }

    #[test]
    fn a_shared_string_index_the_table_does_not_hold_is_unreadable() {
        rejects(StoredType::Shared, "7");
        rejects(StoredType::Shared, "one");
    }

    #[test]
    fn a_number_is_read_from_the_text_around_its_whitespace() {
        assert_eq!(
            value(StoredType::Number, " 2.5 ").unwrap(),
            Value::Number(2.5)
        );
    }

    #[test]
    fn text_keeps_the_whitespace_the_cell_stored_with_it() {
        assert_eq!(
            value(StoredType::InlineString, "  padded  ").unwrap(),
            Value::Text("  padded  ".to_owned()),
            "trimming is for reading a number, not for the text itself"
        );
    }

    #[test]
    fn a_cell_holding_no_value_is_empty_whatever_its_type_says() {
        let none = Stored {
            kind: StoredType::Empty,
            raw: None,
            formula: None,
            style: 3,
        };

        assert_eq!(
            value_of(&none, &at(), &SharedStrings::default()).unwrap(),
            Value::Empty
        );
    }
}
