//! The sweep: a _part edit_ that names cells rather than bytes (ADR-0012).
//!
//! A range clear is the single-cell clear of every cell in it (ADR-0011), and
//! a shared formula filled down a million rows is millions of cells: held as a splice
//! a cell, it is more than a write may hold. So it is held once, as one rule
//! for the range, and the rule is applied to each cell as the part streams
//! past, the cell's new text worked out from the cell itself. The rule is
//! [`rule`]: the clear of one cell element, by the same functions a single
//! cell's clear goes through ([`formula_of`] and [`value_splices`]), so the
//! two cannot come to differ. The first of ADR-0012's two passes applies it
//! to validate and count, and the second to write.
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

use roxmltree::Node;

use crate::calc_chain::Taken;
use crate::error::{Error, Result};
use crate::reference::{Area, Cell};
use crate::splice::{self, Splice};
use crate::worksheet::{self, Formula, FormulaRole, Written, formula_of, value_splices};

/// One sweep of one part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sweep {
    /// Empty every cell of `area` the worksheet part holds, as a clear of
    /// each would: what a range clear asks of its sheet. `counted` is what
    /// the first pass found, which the second is held to.
    Cells { area: Area, counted: Counted },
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
                Sweep::Cells { .. } => None,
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

    /// The ranges `sweeps` empty, each with what the first pass counted of
    /// it, where the part they sweep is a worksheet part: every one of them
    /// a sweep of cells.
    pub fn ranges(sweeps: &[Sweep]) -> Result<Vec<(Area, Counted)>> {
        sweeps
            .iter()
            .map(|sweep| match sweep {
                Sweep::Cells { area, counted } => Ok((*area, *counted)),
                Sweep::Entries { .. } => Err(Error::internal(
                    "a worksheet part is asked to have calc chain entries taken out".to_owned(),
                )),
            })
            .collect()
    }
}

/// What the first pass found of a range: how many cells the sheet holds in
/// it, how many of those the rule changes, and how many hold a formula.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counted {
    /// The cell elements the sheet holds inside the range.
    pub held: usize,
    /// How many of them the rule changes: a cell carrying only its style
    /// was already empty.
    pub cells: usize,
    /// How many of them hold a formula, each of which the clear takes out.
    pub formulas: usize,
}

impl Counted {
    /// One more cell element of the range, as [`rule`] found it: what both
    /// passes count, so that the second is held to the first.
    pub fn add(&mut self, emptied: &Emptied) {
        self.held += 1;
        self.cells += usize::from(emptied.changes);
        self.formulas += usize::from(emptied.formula.is_some());
    }
}

/// What the rule makes of one cell element: the formula it held, which goes,
/// and the element's text as the clear leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emptied {
    /// The formula the cell held, if it held one.
    pub formula: Option<Formula>,
    /// The splices that empty it, byte ranges of the text it was read from.
    pub splices: Vec<Splice>,
    /// Whether they change a byte: a cell carrying only its style was
    /// already empty.
    pub changes: bool,
}

/// The sweep's rule: the clear of the cell element `node`, at `at`, whose
/// document was parsed from `source`.
///
/// What a single-cell clear does to the cell it names, and nothing more: the
/// formula is read, so that the write can be held to its licence and the
/// formula's calc chain entry taken out with it, and the value, the type and
/// the formula go, the element and its style staying (ADR-0011).
pub fn rule(node: Node, source: &str, at: Cell) -> Result<Emptied> {
    let formula = formula_of(node, at)?;
    let splices = value_splices(node, source, &Written::Nothing)?;
    Ok(Emptied {
        formula,
        changes: splices.iter().any(|splice| splice.changes(source)),
        splices,
    })
}

/// The cell elements `cells` of one row, each with the cell it is and its
/// text as the part spells it, put through [`rule`], with each one's text as
/// the clear leaves it.
///
/// The elements are parsed as one small document under `root`, the start tag
/// of the worksheet part's root element as the part spells it, so that every
/// namespace prefix the part declares there means here what it means in the
/// part. One parse a row, not a cell: the root's start tag is long in a part
/// Excel wrote, and is parsed once for the row's cells. A row whose elements
/// do not parse so, such as one using a prefix declared on the row itself, is
/// not one the sweep can read, and fails.
pub fn emptied_row(root: &str, cells: &[(Cell, &str)]) -> Result<Vec<(Emptied, String)>> {
    let name = root_name(root).ok_or_else(|| {
        Error::internal(format!("'{root}' is not the start tag of a root element"))
    })?;
    let mut text = String::with_capacity(
        root.len() + cells.iter().map(|(_, cell)| cell.len()).sum::<usize>() + name.len() + 3,
    );
    text.push_str(root);
    let mut starts = Vec::with_capacity(cells.len());
    for (_, cell) in cells {
        starts.push(text.len());
        text.push_str(cell);
    }
    text.push_str("</");
    text.push_str(name);
    text.push('>');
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
        .map(|(((at, cell), node), start)| {
            let emptied = rule(node, &text, *at)?;
            let moved: Vec<Splice> = emptied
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
            Ok((emptied, left))
        })
        .collect()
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
}

impl Census {
    /// A cell element of the range, as [`rule`] found it.
    pub fn held(&mut self, at: Cell, emptied: &Emptied) {
        self.counted.add(emptied);
        let Some(formula) = &emptied.formula else {
            return;
        };
        self.first_formula.get_or_insert(at);
        self.formulas.add(at);
        if formula.role == FormulaRole::SharedMaster {
            self.masters.push((at, formula.clone()));
        }
    }

    /// A cell carrying shared group `group`, anywhere in the sheet: counted
    /// against its group where it lies outside the range `area`.
    pub fn member(&mut self, area: Area, group: u32, at: Cell) {
        if !area.contains(at) {
            self.outside.entry(group).or_default().add(at);
        }
    }

    /// Done: every cell of the sheet has been counted.
    pub fn done(&mut self) {
        self.formulas.done();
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
    /// first and how many where there are more.
    pub fn spelled(&self) -> String {
        let listed: Vec<String> = self.first.iter().map(Cell::to_string).collect();
        match listed.split_last() {
            Some((only, [])) if self.count == 1 => {
                format!("the one cell it leaves outside the range is {only}")
            }
            Some((last, rest)) if self.count == listed.len() as u64 => format!(
                "the {} cells it leaves outside the range are {} and {last}",
                self.count,
                rest.join(", ")
            ),
            _ => format!(
                "it leaves {} cells outside the range, the first {}",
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
            (at("A1"), r#"<x:c r="A1" s="3" t="s"><x:v>4</x:v></x:c>"#),
            (at("B1"), r#"<x:c r="B1" s="2"/>"#),
            (
                at("C1"),
                r#"<x:c r="C1" q:a="1"><x:f t="shared" ref="C1:C9" si="0">A1&amp;B1</x:f><x:v>1</x:v></x:c>"#,
            ),
        ];

        let emptied = emptied_row(root, &cells).expect("the row reads");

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
