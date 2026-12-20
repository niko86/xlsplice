//! The sweep: a _part edit_ that names cells rather than bytes (ADR-0012).
//!
//! A range clear is the single-cell clear of every cell in it (ADR-0011), and
//! a shared formula filled down a million rows is millions of cells: held as a splice
//! a cell, it is more than a write may hold. So it is held once, as one rule
//! for the range, and the rule is applied to each cell as the part streams
//! past, the cell's new text worked out from the cell itself. The rule is
//! [`rule`]: the write of one value into one cell element, by the same
//! functions a single cell's write goes through ([`formula_of`] and
//! [`value_splices`]), so the two cannot come to differ. A range clear's
//! value is nothing, the clear of the cell; a _block_'s is the field of its
//! CSV file at the cell's place, read under the block's write type, an empty
//! field being the clear ([`Rule::Block`], [`Fields`]). The file is read a
//! row at a time as the part's rows pass, and never held whole ([`Rows`]).
//! A formula written over a range gives every cell of it a value, its part of
//! one shared formula ([`Rule::Formula`], [`Shared`]), and is otherwise read
//! as a block whose every field is given.
//! The first of ADR-0012's two passes applies the rule to validate and
//! count, and the second to write.
//!
//! A block also gives values to cells the sheet does not hold, and those are
//! _insertions_, put in as a single cell's write puts one in, by the same
//! functions: a cell into a row the sheet holds by
//! [`worksheet::cell_inserted`] ([`inserted_into_row`]), and a row by
//! [`worksheet::row_element`], each cell styled by
//! [`worksheet::style_of_an_absent_cell`]. The first pass counts them as the
//! rows pass ([`Counted::inserted`]), and what the second needs of the sheet
//! to write them, the prefix its sheet data is written with and the style
//! each column of the range takes, it finds once ([`Insertions`]).
//!
//! The calc chain is swept too: the entries of the formulas a write takes
//! out are named by sheet and cell, and filtered out as the chain passes
//! ([`crate::calc_chain::streamed`]). The cells whose formulas a range takes
//! out are held as [`Runs`], so a formula filled down a million rows is held as
//! a handful of runs rather than a cell at a time.
//!
//! The tree, the write path for a part the walker hands back, has no sweep:
//! there a range clear is still a splice a cell, worked out by the same rule,
//! and that is the reference the corpus suite holds the sweep to.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::PathBuf;

use roxmltree::Node;

use crate::batch::WriteType;
use crate::calc_chain::Taken;
use crate::csv::Records;
use crate::error::{Error, Result};
use crate::reference::{Area, Cell};
use crate::splice::{self, Splice};
use crate::workbook::DateSystem;
use crate::worksheet::{self, Formula, FormulaRole, NewCell, Written, formula_of, value_splices};

/// One sweep of one part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sweep {
    /// Put the rule's value into every cell of a range the worksheet part
    /// holds, as a write of each would: what a range clear or a block asks
    /// of its sheet.
    Cells(Cells),
    /// Take out of the calc chain the entries on the sheet the workbook
    /// numbers `sheet` that name `taken`: what a write taking formulas out
    /// asks of the chain.
    Entries { sheet: u32, taken: Taken },
}

impl Sweep {
    /// The calc chain entries `sweeps` take out, by sheet number, where the
    /// part they sweep is the calc chain: every one of them a sweep of its
    /// entries, and nothing spliced besides, since in the two passes every
    /// entry a write takes out is swept and none spliced.
    pub fn entries(sweeps: &[Sweep], splices: &[Splice]) -> Result<Vec<(u32, Taken)>> {
        let taking: Option<Vec<(u32, Taken)>> = sweeps
            .iter()
            .map(|sweep| match sweep {
                Sweep::Entries { sheet, taken } => Some((*sheet, taken.clone())),
                Sweep::Cells(_) => None,
            })
            .collect();
        match taking {
            Some(taking) if splices.is_empty() => Ok(taking),
            _ => Err(Error::internal(
                "the calc chain is asked to have cells swept or bytes spliced besides its \
                 entries taken out"
                    .to_owned(),
            )),
        }
    }

    /// The ranges `sweeps` write, each with its rule and what the first pass
    /// counted of it, where the part they sweep is a worksheet part: every
    /// one of them a sweep of cells.
    pub fn ranges(sweeps: &[Sweep]) -> Result<Vec<Cells>> {
        sweeps
            .iter()
            .map(|sweep| match sweep {
                Sweep::Cells(cells) => Ok(cells.clone()),
                Sweep::Entries { .. } => Err(Error::internal(
                    "a worksheet part is asked to have calc chain entries taken out".to_owned(),
                )),
            })
            .collect()
    }
}

/// One range a worksheet part is swept in: where, by which rule, and what
/// the first pass counted of it, which the second is held to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cells {
    pub area: Area,
    pub rule: Rule,
    pub counted: Counted,
    /// What a block puts cells and rows in with: nothing, for a range
    /// clear, which puts none in.
    pub insertions: Insertions,
}

/// What the second pass needs of a sheet to put in the cells and rows a
/// block gives values the sheet does not hold, found by the first so that
/// the second decides nothing: the namespace prefix the sheet data is
/// written with, colon and all, which a row put in and its cells take, and
/// the style the column definitions give each column of the range, from its
/// first. The prefix is the part's, so every block of one part holds the
/// same one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Insertions {
    pub prefix: String,
    pub columns: Vec<Option<u32>>,
}

impl Insertions {
    /// The style the column definitions give `column` of the range `area`.
    pub fn column(&self, area: Area, column: u32) -> Option<u32> {
        let first = area.top_left_first().anchor().column();
        column
            .checked_sub(first)
            .and_then(|at| self.columns.get(at as usize).copied().flatten())
    }
}

/// What a sweep of cells puts into each cell of its range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    /// Nothing: the clear of each cell, which is a range clear.
    Clear,
    /// The field of a CSV file at the cell's place in the range, which is a
    /// _block_; a field the file's row does not reach is empty.
    Block(Fields),
    /// The cell's part of one formula written over the range.
    Formula(Shared),
    /// A shared formula's new text, at each _member_ of its group the range
    /// holds, which is a _group write_; a cell that is no member is left as
    /// it is.
    Group(GroupText),
}

impl Rule {
    /// The rows this rule gives values in, for a sweep of `area`, opened at
    /// its first row; `None` for a rule that gives none, or that puts
    /// something only into cells the sheet holds.
    pub fn rows(&self, area: Area) -> Result<Option<Rows>> {
        match self {
            Rule::Clear | Rule::Group(_) => Ok(None),
            Rule::Block(fields) => Rows::open(fields.clone(), area).map(Some),
            Rule::Formula(shared) => Ok(Some(Rows::over(shared.clone(), area))),
        }
    }

    /// Whether every cell of the range is left referring to no shared
    /// string, so that what the batch asks of the strings can read the
    /// range as emptied ([`crate::two_passes::Emptying`]). A clear empties
    /// its cells, and a block and a formula over a range write a number,
    /// an inline string or a formula into each; a group write leaves every
    /// cell that is no member as it is. Answered for every rule here, so a
    /// rule added later is asked the question.
    pub fn leaves_no_shared_string(&self) -> bool {
        match self {
            Rule::Clear | Rule::Block(_) | Rule::Formula(_) => true,
            // Its range is read as the part stores it. A member loses only
            // its cached value, which a formula never stores as a shared
            // string (ECMA-376 Part 1, 18.18.11: a formula's cached text is
            // stored as `str`), so reading it as stored counts nothing extra.
            Rule::Group(_) => false,
        }
    }

    /// What the rule puts into `cell`, a cell the sheet holds, where `rows`
    /// is what [`Rule::rows`] opened, read on to the cell's row: nothing for
    /// a range clear, the field or the part of a formula a row gives the
    /// cell, and a group's new text, which is the same in every row.
    pub fn written(&self, rows: &Option<Rows>, cell: Cell) -> Result<Written> {
        match (self, rows) {
            (Rule::Group(text), _) => Ok(text.written(cell)),
            (_, None) => Ok(Written::Nothing),
            (_, Some(rows)) => rows.written(cell),
        }
    }
}

/// A shared formula's new text, given by a _group write_: the cell its
/// master is, the text, and the group, where it is known.
///
/// The group is known once the master has been read, and the first of
/// ADR-0012's two passes counts the range before that: it counts with no
/// group, which makes every member of every group in the range one, and
/// counts each group's apart ([`Census::member_held`]), so that the group
/// the write is given is counted as the second pass, which knows it, meets
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupText {
    pub master: Cell,
    pub text: String,
    pub group: Option<u32>,
}

impl GroupText {
    /// What the write puts into `cell` of the range, where it is a member:
    /// the text at the master, and at a child the formula it carries.
    pub fn written(&self, cell: Cell) -> Written {
        Written::Member {
            group: self.group,
            text: (cell == self.master).then(|| self.text.clone()),
        }
    }
}

/// One formula written over a range: its text, as the cell at the range's
/// top-left stores it, and the shared group it is stored under.
///
/// A range of more than one cell is one shared formula: its master at the
/// top-left cell carries the text and the range, and every other cell is a
/// child carrying the group alone, which Excel reads as the master's formula
/// moved to the child's place. So no reference is shifted here, and no
/// formula engine is wanted for it (ADR-0013). A range of one cell is a plain
/// formula, the cell a single formula's write leaves, and carries no group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shared {
    pub text: String,
    pub area: Area,
    pub group: u32,
}

impl Shared {
    /// What the formula puts into `cell` of its range.
    pub fn written(&self, cell: Cell) -> Written {
        let area = self.area.top_left_first();
        match (area.anchor() == area.far_corner(), cell == area.anchor()) {
            (true, _) => Written::Formula(self.text.clone()),
            (false, true) => Written::SharedMaster {
                text: self.text.clone(),
                range: area.a1(),
                group: self.group,
            },
            (false, false) => Written::SharedChild { group: self.group },
        }
    }
}

/// A block's CSV file, and how its fields are read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fields {
    /// The file, as the caller named it.
    pub csv: PathBuf,
    /// The write type every field is read under.
    pub write_type: WriteType,
    /// The workbook's date system, which a date is read against.
    pub dates: DateSystem,
}

impl Fields {
    /// What the field `text` puts in its cell: nothing where it is empty,
    /// which is the clear of the cell, and otherwise its value under the
    /// write type, as a single `set` of it would read it.
    pub fn written(&self, text: &str) -> Result<Written> {
        match text.is_empty() {
            true => Ok(Written::Nothing),
            false => self.write_type.read(text, self.dates),
        }
    }
}

/// The rows a rule gives values in, read a row at a time in step with the
/// rows of the sheet it is written into: a block's CSV file, the file's first
/// row being the range's, or a formula written over a range, every row of
/// which gives every cell of the range a value.
pub struct Rows {
    source: Source,
    area: Area,
    /// The sheet row the file's next row is bound for.
    next: u32,
    /// The sheet row the file's row last read is bound for, and its fields.
    current: Option<(u32, Vec<String>)>,
}

/// Where the values of [`Rows`] come from.
enum Source {
    /// A block's file, and how its fields are read.
    Csv {
        records: Records<File>,
        fields: Fields,
    },
    /// A formula written over the range.
    Formula(Shared),
}

impl Source {
    /// The next row of values: a block file's next record, a row past its
    /// end being empty, and for a formula nothing, since every row of it
    /// gives every cell a value.
    fn next_row(&mut self) -> Result<Vec<String>> {
        match self {
            Source::Csv { records, .. } => Ok(records.next_record()?.unwrap_or_default()),
            Source::Formula(_) => Ok(Vec::new()),
        }
    }

    /// One row of values read off this source, as [`Line`].
    fn line<'a>(&self, row: &'a [String]) -> Line<'a> {
        match self {
            Source::Csv { .. } => Line::Fields(row),
            Source::Formula(_) => Line::Whole,
        }
    }
}

/// Which cells of one row of a range a rule gives a value.
#[derive(Debug, Clone, Copy)]
pub enum Line<'a> {
    /// A block file's row: the cells whose field is not empty.
    Fields(&'a [String]),
    /// Every cell of the row: a formula written over the range.
    Whole,
}

impl Rows {
    /// The file `fields` names, read for the range `area`.
    pub fn open(fields: Fields, area: Area) -> Result<Self> {
        let records = Records::open(&fields.csv)?;
        Ok(Rows::of(Source::Csv { records, fields }, area))
    }

    /// The formula `shared`, written over the range `area`.
    pub fn over(shared: Shared, area: Area) -> Self {
        Rows::of(Source::Formula(shared), area)
    }

    fn of(source: Source, area: Area) -> Self {
        let area = area.top_left_first();
        Rows {
            source,
            next: area.anchor().row(),
            current: None,
            area,
        }
    }

    /// Read on to the file's row bound for sheet row `row`, handing
    /// `passed` every row of the file read on the way that is bound for a
    /// row before it, with the row it is bound for. A row the file does not
    /// reach is a row of empty fields.
    pub fn to(&mut self, row: u32, mut passed: impl FnMut(u32, Line)) -> Result<()> {
        if let Some((at, _)) = &self.current
            && *at > row
        {
            return Err(Error::internal(format!(
                "the rows of range {} are read for sheet row {row} after row {at}",
                self.area.a1()
            )));
        }
        while self.next <= row && self.next <= self.area.far_corner().row() {
            let record = self.source.next_row()?;
            let at = self.next;
            self.next += 1;
            match at == row {
                true => self.current = Some((at, record)),
                false => passed(at, self.source.line(&record)),
            }
        }
        if self.current.as_ref().is_some_and(|(at, _)| *at != row) {
            self.current = None;
        }
        Ok(())
    }

    /// Read every row of the file not yet read, handing each to `passed` as
    /// [`Rows::to`] does: what is left once the sheet has ended.
    pub fn finish(&mut self, mut passed: impl FnMut(u32, Line)) -> Result<()> {
        self.current = None;
        while self.next <= self.area.far_corner().row() {
            let record = self.source.next_row()?;
            passed(self.next, self.source.line(&record));
            self.next += 1;
        }
        Ok(())
    }

    /// What the rule puts into `cell`, of the sheet row last read to.
    pub fn written(&self, cell: Cell) -> Result<Written> {
        let fields = match &self.source {
            Source::Formula(shared) => return Ok(shared.written(cell)),
            Source::Csv { fields, .. } => fields,
        };
        let row = match &self.current {
            Some((row, values)) if *row == cell.row() => values.as_slice(),
            _ => &[],
        };
        let column = cell.column() - self.area.anchor().column();
        let field = row.get(column as usize).map_or("", String::as_str);
        fields.written(field)
    }

    /// The values of sheet row `row`, where the row bound for it is the one
    /// last read.
    pub fn current(&self, row: u32) -> Option<Line<'_>> {
        self.current
            .as_ref()
            .filter(|(at, _)| *at == row)
            .map(|(_, values)| self.source.line(values))
    }

    /// The sheet row the file's next row is bound for, where the range
    /// reaches it: the first row not yet read.
    pub fn unread(&self) -> Option<u32> {
        (self.next <= self.area.far_corner().row()).then_some(self.next)
    }

    /// Each cell of sheet row `row`, the row last read to, that the rule
    /// gives a value and that `held` says the sheet does not hold, in column
    /// order, with what it is given: the cells of the row a block puts in.
    pub fn missing(&self, row: u32, held: impl Fn(Cell) -> bool) -> Result<Vec<(Cell, Written)>> {
        let Some(line) = self.current(row) else {
            return Ok(Vec::new());
        };
        missing(self.area, row, line, held)
            .map(|cell| Ok((cell, self.written(cell)?)))
            .collect()
    }
}

/// Each cell of sheet row `row`, in a sweep over `area` whose row bound for
/// it is `line`, that is given a value and that `held` says the sheet does
/// not hold, in column order: the cells a block or a formula written over a
/// range puts in. An empty field puts nothing in, as the clear of a cell the
/// sheet does not hold puts nothing in.
fn missing<'a>(
    area: Area,
    row: u32,
    line: Line<'a>,
    held: impl Fn(Cell) -> bool + 'a,
) -> impl Iterator<Item = Cell> + 'a {
    let area = area.top_left_first();
    let first = area.anchor().column();
    (first..=area.far_corner().column())
        .filter(move |column| match line {
            Line::Whole => true,
            Line::Fields(fields) => fields
                .get((column - first) as usize)
                .is_some_and(|field| !field.is_empty()),
        })
        .filter_map(move |column| Cell::new(column, row))
        .filter(move |cell| !held(*cell))
}

/// What the first pass found of a range: how many cells the sheet holds in
/// it, how many of those the rule changes, and how many hold a formula.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counted {
    /// The cell elements the sheet holds inside the range.
    pub held: usize,
    /// How many of them the rule changes: a cell carrying only its style
    /// cleared, or one given the value it already holds, is not changed.
    pub cells: usize,
    /// How many of the cells changed were given a value rather than
    /// cleared: none, for a range clear.
    pub values: usize,
    /// How many of them hold a formula, each of which the rule takes out.
    pub formulas: usize,
    /// How many cells the sheet does not hold the rule gives a value, each
    /// of which is put in: none, for a range clear.
    pub inserted: usize,
}

impl Counted {
    /// Whether the sweep changes a byte of its part: a cell it changes, or
    /// one it puts in.
    pub fn changes(&self) -> bool {
        self.cells > 0 || self.inserted > 0
    }

    /// One more cell element of the range, as [`rule`] found it: what both
    /// passes count, so that the second is held to the first.
    pub fn add(&mut self, ruled: &Ruled) {
        self.held += 1;
        self.cells += usize::from(ruled.changes);
        self.values += usize::from(ruled.changes && ruled.value);
        self.formulas += usize::from(ruled.formula.is_some());
    }
}

/// What the rule makes of one cell element: the formula it held, which goes,
/// and the element's text as the write leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ruled {
    /// The formula the cell held, if it held one.
    pub formula: Option<Formula>,
    /// The splices that write it, byte ranges of the text it was read from.
    pub splices: Vec<Splice>,
    /// Whether they change a byte: a cell carrying only its style was
    /// already empty, and a cell may already hold the value written.
    pub changes: bool,
    /// Whether a value was written, rather than the cell cleared.
    pub value: bool,
}

/// The sweep's rule: `written` put into the cell element `node`, at `at`,
/// whose document was parsed from `source`.
///
/// What a single-cell write does to the cell it names, and nothing more: the
/// formula is read, so that the write can be held to its licence and the
/// formula's calc chain entry taken out with it, and the value, the type and
/// the formula are replaced by what is written, the element and its style
/// staying. Written as nothing, it is the single-cell clear (ADR-0011).
pub fn rule(node: Node, source: &str, at: Cell, written: &Written) -> Result<Ruled> {
    let formula = formula_of(node, at)?;
    // A group write reaches a member alone, so a cell that is none it leaves
    // as it is, with whatever formula it holds and that formula's calc chain
    // entry: membership is the group the cell carries and nothing else.
    if let Written::Member { group, text } = written
        && !is_a_member(formula.as_ref(), *group, text.is_some())
    {
        return Ok(Ruled {
            formula: None,
            splices: Vec::new(),
            changes: false,
            value: false,
        });
    }
    let splices = value_splices(node, source, written)?;
    Ok(Ruled {
        formula,
        changes: splices.iter().any(|splice| splice.changes(source)),
        splices,
        value: written != &Written::Nothing,
    })
}

/// Whether a cell holding `formula` is a member of shared group `group`, or
/// of any group where none is given, as the master where `master` says it
/// is the cell the master is and as a child otherwise.
fn is_a_member(formula: Option<&Formula>, group: Option<u32>, master: bool) -> bool {
    let role = match master {
        true => FormulaRole::SharedMaster,
        false => FormulaRole::SharedChild,
    };
    formula.is_some_and(|formula| {
        formula.role == role
            && formula.group.is_some()
            && group.is_none_or(|group| formula.group == Some(group))
    })
}

/// The cell elements `cells` of one row, each with the cell it is, its text
/// as the part spells it and what is written into it, put through [`rule`],
/// with each one's text as the write leaves it.
///
/// The elements are parsed as one small document under `root`, the start tag
/// of the worksheet part's root element as the part spells it, so that every
/// namespace prefix the part declares there means here what it means in the
/// part. One parse a row, not a cell: the root's start tag is long in a part
/// Excel wrote, and is parsed once for the row's cells. A row whose elements
/// do not parse so, such as one using a prefix declared on the row itself, is
/// not one the sweep can read, and fails.
pub fn ruled_row(root: &str, cells: &[(Cell, &str, Written)]) -> Result<Vec<(Ruled, String)>> {
    let mut row = String::with_capacity(cells.iter().map(|(_, cell, _)| cell.len()).sum());
    let mut starts = Vec::with_capacity(cells.len());
    for (_, cell, _) in cells {
        starts.push(root.len() + row.len());
        row.push_str(cell);
    }
    let text = under_root(root, &row)?;
    let document = worksheet::parsed(&text)?;
    let elements: Vec<Node> = document
        .root_element()
        .children()
        .filter(Node::is_element)
        .collect();
    if elements.len() != cells.len() {
        return Err(Error::internal(format!(
            "{} cell elements of a row read as {} elements",
            cells.len(),
            elements.len()
        )));
    }
    cells
        .iter()
        .zip(elements)
        .zip(starts)
        .map(|(((at, cell, written), node), start)| {
            let ruled = rule(node, &text, *at, written)?;
            let moved: Vec<Splice> = ruled
                .splices
                .iter()
                .map(|splice| {
                    Splice::new(
                        splice.range.start.saturating_sub(start)
                            ..splice.range.end.saturating_sub(start),
                        splice.text.clone(),
                    )
                    .ordered(splice.order())
                })
                .collect();
            let left = splice::apply(cell, &moved)?;
            Ok((ruled, left))
        })
        .collect()
}

/// The row element `row`, as the part spells it, with the cells of it a
/// sweep reaches put through [`rule`] and the cells it gives a value that the
/// row does not hold put in: what a _block_ writes into a row the sheet holds
/// that is missing a cell it gives a value. Answered with what the rule made
/// of each cell of `cells`, in the same order, and the row's text as the
/// write leaves it.
///
/// Each of `cells` is named by where its element starts in `row`, with the
/// cell it is and what is written into it; each of `missing` is a cell, the
/// style its column's definition gives it, and what goes in it. A missing
/// cell goes in as a single cell's write puts one into its row, by
/// [`worksheet::cells_inserted`], styled by
/// [`worksheet::style_of_an_absent_cell`], so the two cannot come to differ.
/// The row is parsed under `root`, as [`ruled_row`] parses a row's cells, so
/// that every prefix the part declares there means here what it means there.
pub fn inserted_into_row(
    root: &str,
    row: &str,
    cells: &[(Cell, usize, Written)],
    missing: &[(Cell, Option<u32>, Written)],
) -> Result<(Vec<Ruled>, String)> {
    let text = under_root(root, row)?;
    let document = worksheet::parsed(&text)?;
    let element = document
        .root_element()
        .children()
        .find(Node::is_element)
        .ok_or_else(|| Error::internal("a row read as no element".to_owned()))?;
    let mut splices = Vec::new();
    let mut ruled = Vec::with_capacity(cells.len());
    for (at, start, written) in cells {
        let node = element
            .children()
            .find(|node| node.is_element() && node.range().start == root.len() + start)
            .ok_or_else(|| {
                Error::internal(format!("no cell element of row starts where {at} does"))
            })?;
        let one = rule(node, &text, *at, written)?;
        splices.extend(one.splices.iter().cloned());
        ruled.push(one);
    }
    let putting: Vec<NewCell> = missing
        .iter()
        .map(|(at, column, written)| NewCell {
            at: *at,
            style: worksheet::style_of_an_absent_cell(Some(element), *column),
            written: written.clone(),
        })
        .collect();
    splices.extend(worksheet::cells_inserted(element, &text, &putting)?);
    let left = splice::apply(&text, &splices)?;
    let close = text.len() - root.len() - row.len();
    let left = left
        .get(root.len()..left.len() - close)
        .ok_or_else(|| Error::internal("a row written lost its root".to_owned()))?;
    Ok((ruled, left.to_owned()))
}

/// `fragment`, a piece of a worksheet part such as a row or its cells, as a
/// small document of its own under `root`, the start tag of the part's root
/// element as the part spells it, so that every namespace prefix the part
/// declares there means in the fragment what it means in the part. The
/// fragment starts in it at `root.len()`.
pub(crate) fn under_root(root: &str, fragment: &str) -> Result<String> {
    let name = root_name(root).ok_or_else(|| {
        Error::internal(format!("'{root}' is not the start tag of a root element"))
    })?;
    Ok(format!("{root}{fragment}</{name}>"))
}

/// The qualified name a start tag opens, such as `worksheet` or `x:worksheet`.
fn root_name(tag: &str) -> Option<&str> {
    let name = tag.strip_prefix('<')?;
    let end = name
        .find(|ch: char| ch.is_whitespace() || ch == '/' || ch == '>')
        .unwrap_or(name.len());
    (end > 0).then(|| &name[..end])
}

/// What a range comes to over the whole sheet: the facts the guards of a
/// range clear ask the whole sheet for, gathered as the first pass walks it,
/// so that nothing of the range's rows is kept (ADR-0012).
///
/// Held per range and per shared formula, never per cell: the cells whose
/// formulas go are held as [`Runs`], the masters inside the range one each,
/// and of each group's members outside the range, how many and the first few.
#[derive(Debug, Clone, Default)]
pub struct Census {
    /// What the range holds, counted.
    pub counted: Counted,
    /// The first cell of the range, in row order, that the sheet does not
    /// hold and the rule writes a value into, which is put in: none for a
    /// range clear, which puts no cell in. How many there are is counted
    /// with the rest ([`Counted::inserted`]).
    pub missing: Option<Cell>,
    /// The first cell in the range holding a formula, in part order.
    pub first_formula: Option<Cell>,
    /// Each shared formula's master inside the range, in part order, with
    /// its formula.
    pub masters: Vec<(Cell, Formula)>,
    /// Of each shared group, the members the sheet holds outside the range.
    pub outside: BTreeMap<u32, Outside>,
    /// The cells in the range holding a formula, whose calc chain entries go
    /// with them.
    pub formulas: Runs,
    /// The highest shared group any cell of the sheet carries, anywhere in
    /// it, or `None` where none carries one: what a formula written over a
    /// range takes its group above.
    pub highest_group: Option<u32>,
    /// For a _group write_, what each group's members in the range come to,
    /// by group, counted before the write knows which group is its own
    /// ([`GroupText`]): empty for any other sweep.
    pub groups: BTreeMap<u32, Census>,
}

impl Census {
    /// A cell element of the range, as [`rule`] found it.
    pub fn held(&mut self, at: Cell, ruled: &Ruled) {
        self.counted.add(ruled);
        let Some(formula) = &ruled.formula else {
            return;
        };
        self.first_formula.get_or_insert(at);
        self.formulas.add(at);
        if formula.role == FormulaRole::SharedMaster {
            self.masters.push((at, formula.clone()));
        }
    }

    /// Sheet row `row` of a block or a formula written over `area`, whose
    /// row bound for it is `line` and of whose cells `held` says which the
    /// sheet holds: each cell it gives a value and the sheet does not hold is
    /// counted, and the first kept where none was found before. Rows are met in order, so
    /// the first found is the first in row order.
    pub fn missing_in(&mut self, area: Area, row: u32, line: Line, held: impl Fn(Cell) -> bool) {
        for cell in missing(area, row, line, held) {
            self.inserted(cell);
        }
    }

    /// A cell the sheet does not hold that the rule gives a value, which is
    /// put in: counted, and kept where it is the first. Cells are met in row
    /// order, so the first kept is the first in row order.
    pub fn inserted(&mut self, cell: Cell) {
        self.missing.get_or_insert(cell);
        self.counted.inserted += 1;
    }

    /// A cell carrying shared group `group`, anywhere in the sheet: counted
    /// against its group where it lies outside the range `area`, and noted
    /// where its group is the highest yet met.
    pub fn member(&mut self, area: Area, group: u32, at: Cell) {
        self.highest_group = self.highest_group.max(Some(group));
        if !area.contains(at) {
            self.outside.entry(group).or_default().add(at);
        }
    }

    /// A cell element of a range a _group write_ sweeps, as [`rule`] found
    /// it with no group given: held, and, where it is a member of a group,
    /// counted against that group alone.
    pub fn member_held(&mut self, at: Cell, ruled: &Ruled) {
        self.counted.held += 1;
        if let Some(group) = ruled.formula.as_ref().and_then(|formula| formula.group) {
            self.groups.entry(group).or_default().held(at, ruled);
        }
    }

    /// What a _group write_ giving group `group` new text comes to over the
    /// range: the cells the range holds, and of those the members of
    /// `group`, as the second pass, given the group, counts them. Every
    /// group's members outside the range stay as they were counted.
    pub fn of_group(mut self, group: u32) -> Census {
        let mut census = self.groups.remove(&group).unwrap_or_default();
        census.counted.held = self.counted.held;
        census.outside = self.outside;
        census.highest_group = self.highest_group;
        census
    }

    /// Done: every cell of the sheet has been counted.
    pub fn done(&mut self) {
        self.formulas.done();
        for census in self.groups.values_mut() {
            census.done();
        }
    }
}

/// How many of the cells a formula holds a cut names before it only counts
/// the rest.
pub const LISTED: usize = 5;

/// The cells a formula holds outside a range: how many, and the first
/// [`LISTED`] of them in the order the part holds them.
#[derive(Debug, Clone, Default)]
pub struct Outside {
    pub count: u64,
    pub first: Vec<Cell>,
}

impl Outside {
    pub fn add(&mut self, cell: Cell) {
        self.count += 1;
        if self.first.len() < LISTED {
            self.first.push(cell);
        }
    }

    /// The cells as a cut names them: every one where there are few, the
    /// first and how many where there are more. `noun` is what made the
    /// cut, a range or a block.
    pub fn spelled(&self, noun: &str) -> String {
        let listed: Vec<String> = self.first.iter().map(Cell::to_string).collect();
        match listed.split_last() {
            Some((only, [])) if self.count == 1 => {
                format!("the one cell it leaves outside the {noun} is {only}")
            }
            Some((last, rest)) if self.count == listed.len() as u64 => format!(
                "the {} cells it leaves outside the {noun} are {} and {last}",
                self.count,
                rest.join(", ")
            ),
            _ => format!(
                "it leaves {} cells outside the {noun}, the first {}",
                self.count,
                listed.first().map_or("", String::as_str)
            ),
        }
    }
}

/// A set of cells held as runs: rows next to each other holding the same
/// columns are one stretch of rows, and a row's columns are runs of columns
/// next to each other. Columns filled down a million rows are one stretch.
///
/// Cells are added in the order the part holds them, a row at a time; a row
/// out of order, or met twice, starts a stretch of its own, and only costs a
/// slower look-up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Runs {
    stretches: Vec<Stretch>,
    /// The row being added to, and its columns so far.
    open: Option<(u32, Vec<u32>)>,
    /// Whether the stretches are out of row order or overlap, so that a cell
    /// is looked up in every one of them rather than by halves.
    unordered: bool,
}

/// Rows `first` to `last` holding the same `columns`, as runs from one
/// column to another, both included.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stretch {
    first: u32,
    last: u32,
    columns: Vec<(u32, u32)>,
}

impl Runs {
    /// Add `cell`.
    pub fn add(&mut self, cell: Cell) {
        match &mut self.open {
            Some((row, columns)) if *row == cell.row() => columns.push(cell.column()),
            _ => {
                self.close();
                self.open = Some((cell.row(), vec![cell.column()]));
            }
        }
    }

    /// Done adding: the row open is put with the rest.
    pub fn done(&mut self) {
        self.close();
    }

    fn close(&mut self) {
        let Some((row, mut columns)) = self.open.take() else {
            return;
        };
        columns.sort_unstable();
        columns.dedup();
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for column in columns {
            match runs.last_mut() {
                Some((_, last)) if *last + 1 == column => *last = column,
                _ => runs.push((column, column)),
            }
        }
        match self.stretches.last_mut() {
            Some(stretch) if stretch.last + 1 == row && stretch.columns == runs => {
                stretch.last = row
            }
            Some(stretch) => {
                self.unordered |= stretch.last >= row;
                self.stretches.push(Stretch {
                    first: row,
                    last: row,
                    columns: runs,
                });
            }
            None => self.stretches.push(Stretch {
                first: row,
                last: row,
                columns: runs,
            }),
        }
    }

    /// The first of the cells inside `area`, by row and then by column, or
    /// `None` where none is. Asked once adding is [`done`](Runs::done).
    pub fn first_in(&self, area: Area) -> Option<Cell> {
        let (near, far) = (area.anchor(), area.far_corner());
        self.stretches
            .iter()
            .filter_map(|stretch| {
                let row = stretch.first.max(near.row());
                let column = stretch
                    .columns
                    .iter()
                    .filter_map(|(first, last)| {
                        let column = (*first).max(near.column());
                        (column <= (*last).min(far.column())).then_some(column)
                    })
                    .min()?;
                (row <= stretch.last.min(far.row())).then_some((row, column))
            })
            .min()
            .and_then(|(row, column)| Cell::new(column, row))
    }

    /// Whether `cell` is one of the cells.
    pub fn contains(&self, cell: Cell) -> bool {
        if let Some((row, columns)) = &self.open
            && *row == cell.row()
            && columns.contains(&cell.column())
        {
            return true;
        }
        let holds = |stretch: &Stretch| {
            (stretch.first..=stretch.last).contains(&cell.row())
                && stretch
                    .columns
                    .iter()
                    .any(|(first, last)| (*first..=*last).contains(&cell.column()))
        };
        if self.unordered {
            return self.stretches.iter().any(holds);
        }
        let after = self
            .stretches
            .partition_point(|stretch| stretch.first <= cell.row());
        after > 0 && holds(&self.stretches[after - 1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(a1: &str) -> Cell {
        Cell::parse(a1).expect("the test names a cell")
    }

    /// Columns filled down hold exactly their cells, however many rows
    /// they span.
    #[test]
    fn columns_filled_down_hold_exactly_their_cells() {
        let mut runs = Runs::default();
        for row in 2..=100_000 {
            for column in [2, 3, 5] {
                runs.add(Cell::new(column, row).expect("on the grid"));
            }
        }
        runs.done();

        for (a1, held) in [
            ("B2", true),
            ("C50000", true),
            ("E100000", true),
            ("D7", false),
            ("B1", false),
            ("B100001", false),
            ("A2", false),
            ("F2", false),
        ] {
            assert_eq!(runs.contains(at(a1)), held, "{a1}");
        }
    }

    /// Rows met out of order are still found.
    #[test]
    fn rows_out_of_order_are_still_found() {
        let mut runs = Runs::default();
        for a1 in ["A5", "A6", "B2", "A3", "C9", "A5"] {
            runs.add(at(a1));
        }
        runs.done();

        for (a1, held) in [
            ("A5", true),
            ("A6", true),
            ("B2", true),
            ("A3", true),
            ("C9", true),
            ("A4", false),
            ("A2", false),
            ("B5", false),
        ] {
            assert_eq!(runs.contains(at(a1)), held, "{a1}");
        }
    }

    /// The rule's text for a cell is the cell cleared as the tree clears
    /// it: style kept, value, type and formula gone, a prefixed part's
    /// prefix understood.
    #[test]
    fn a_row_is_emptied_cell_by_cell_under_the_parts_root() {
        let root = r#"<x:worksheet xmlns:x="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:q="urn:q">"#;
        let cells = [
            (
                at("A1"),
                r#"<x:c r="A1" s="3" t="s"><x:v>4</x:v></x:c>"#,
                Written::Nothing,
            ),
            (at("B1"), r#"<x:c r="B1" s="2"/>"#, Written::Nothing),
            (
                at("C1"),
                r#"<x:c r="C1" q:a="1"><x:f t="shared" ref="C1:C9" si="0">A1&amp;B1</x:f><x:v>1</x:v></x:c>"#,
                Written::Nothing,
            ),
        ];

        let emptied = ruled_row(root, &cells).expect("the row reads");

        let left: Vec<&str> = emptied.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(
            left,
            [
                r#"<x:c r="A1" s="3"/>"#,
                r#"<x:c r="B1" s="2"/>"#,
                r#"<x:c r="C1" q:a="1"/>"#
            ]
        );
        let formula = emptied[2].0.formula.as_ref().expect("C1 held one");
        assert_eq!(
            (formula.role, formula.text.as_str()),
            (FormulaRole::SharedMaster, "A1&B1")
        );
        assert!(emptied[1].0.formula.is_none());
    }
}
