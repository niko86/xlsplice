//! Which array formula's `ref` covers a cell.
//!
//! An array formula is changed only whole. Its anchor carries the formula and
//! its `ref`; every other cell of the `ref` is a spill cell, which holds a
//! cached value of the formula and no formula element at all. So nothing in a
//! spill cell's own element says it belongs to a formula, and the formula
//! guard, which reads the target's own element, cannot see one: what covers a
//! cell has to be found among the anchors of the sheet. A data table is held
//! the same way and is found the same way, by its `ref`.
//!
//! An array formula whose `ref` is its own cell has no spill cells and is an
//! ordinary formula, so it is no part of what is collected here.
//!
//! The collection is built once per sheet and asked as often as wanted: by
//! the single-cell guard, for the one cell a write lands in, and by a range,
//! for the formulas it meets and whether it takes them whole.

use roxmltree::{Document, Node};

use crate::error::Error;
use crate::reference::{Address, Area, Cell, quote_sheet_name};
use crate::worksheet::{FormulaRole, cell_address, row_number, worksheet_root};
use crate::xml::{children, text_of};

/// One array formula or data table whose `ref` is more than its own cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrayFormula {
    /// The cell carrying the formula.
    pub anchor: Cell,
    /// [`FormulaRole::Array`] or [`FormulaRole::DataTable`].
    pub role: FormulaRole,
    /// The formula text as stored. A data table stores none.
    pub text: String,
    /// The `ref`, as the part spells it.
    area: Area,
    /// The `ref`'s bottom-right cell, which with its top-left bounds it.
    corner: Cell,
}

impl ArrayFormula {
    /// The rectangle the formula's result fills, its `ref`.
    pub fn area(&self) -> Area {
        self.area
    }

    /// Whether `cell` is one of the formula's: its anchor or a spill cell.
    pub fn covers(&self, cell: Cell) -> bool {
        self.area.contains(cell)
    }

    /// Whether `range` holds the whole `ref`, so that clearing the range
    /// takes the formula whole.
    pub fn within(&self, range: Area) -> bool {
        range.contains(self.area.anchor()) && range.contains(self.corner)
    }

    /// Whether `range` holds any cell of the `ref`.
    ///
    /// Two rectangles meet where the cell of one nearest the other's top-left
    /// lies inside the other, so that cell is all that is asked about.
    pub fn meets(&self, range: Area) -> bool {
        let (from, at) = (self.area.anchor(), range.anchor());
        let nearest = Cell::new(
            at.column().clamp(from.column(), self.corner.column()),
            at.row().clamp(from.row(), self.corner.row()),
        );
        nearest.is_some_and(|cell| range.contains(cell))
    }

    /// What the formula is, as a message names it: an array formula or a
    /// data table.
    pub fn kind(&self) -> &'static str {
        match self.role {
            FormulaRole::DataTable => "data table",
            _ => "array formula",
        }
    }

    /// The formula's text quoted after a space, as a message names it, or
    /// nothing for a data table, which stores none.
    pub fn named(&self) -> String {
        match self.text.as_str() {
            "" => String::new(),
            text => format!(" '{text}'"),
        }
    }

    /// The refusal of a write to `at`, one of the formula's cells.
    ///
    /// Replacing the anchor would leave every spill cell holding a constant no
    /// formula produces, and writing a spill cell would put a constant inside
    /// the formula's result, so no licence to replace a formula reaches
    /// either: the formula goes only with its whole `ref`, which is a range
    /// clear's to do.
    pub fn refusal(&self, at: &Address) -> Error {
        let (kind, named) = (self.kind(), self.named());
        let range = self.area.a1();
        let whole = format!(
            "so no flag licenses a write to it. The {kind} goes only with its whole ref: \
             clear all of {}!{range} at once to remove it.",
            quote_sheet_name(&at.sheet)
        );
        Error::refused(match at.cell == self.anchor {
            true => format!(
                "cell {at} carries the {kind}{named} over {range}; replacing it would \
                 leave the rest of {range} holding values no formula produces, {whole}"
            ),
            false => format!(
                "cell {at} is a spill cell of the {kind}{named} anchored at {} over \
                 {range}: it shows part of that result and holds nothing of its own, {whole}",
                self.anchor
            ),
        })
    }
}

/// Every array formula and data table on one sheet whose `ref` is more than
/// its own cell, in the order the part holds their anchors.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArrayFormulas {
    formulas: Vec<ArrayFormula>,
}

impl ArrayFormulas {
    /// Collect them from a parsed worksheet part.
    ///
    /// Nothing here fails. A row or a cell that does not say plainly where it
    /// is ends the search with what it had found, because nothing after it
    /// can be placed, and reading it is the business of whatever reads the
    /// cell a write lands in, exactly as before; a `ref` that is not a
    /// rectangle reaches no cell but its anchor, which carries its formula
    /// and is guarded as an ordinary one.
    pub fn of(document: &Document) -> Self {
        let mut formulas = Vec::new();
        let data = worksheet_root(document)
            .ok()
            .and_then(|root| children(root, "sheetData").next());
        let mut number = 0;
        for row in data.into_iter().flat_map(|data| children(data, "row")) {
            let Ok(next) = row_number(row.attribute("r"), number) else {
                break;
            };
            number = next;
            let mut column = 0;
            for node in children(row, "c") {
                let Ok(at) = cell_address(node.attribute("r"), column, number) else {
                    return ArrayFormulas { formulas };
                };
                column = at.column();
                formulas.extend(children(node, "f").next().and_then(|f| over(f, at)));
            }
        }
        ArrayFormulas { formulas }
    }

    /// The formula whose `ref` covers `cell`, if one does.
    pub fn covering(&self, cell: Cell) -> Option<&ArrayFormula> {
        self.formulas.iter().find(|formula| formula.covers(cell))
    }

    /// The formulas holding any cell of `range`, in the order the part holds
    /// their anchors.
    pub fn meeting(&self, range: Area) -> impl Iterator<Item = &ArrayFormula> {
        self.formulas
            .iter()
            .filter(move |formula| formula.meets(range))
    }
}

/// The array formula a formula element at `at` spells, where it is one whose
/// `ref` is more than its own cell.
fn over(formula: Node, at: Cell) -> Option<ArrayFormula> {
    let role = match formula.attribute("t") {
        Some("array") => FormulaRole::Array,
        Some("dataTable") => FormulaRole::DataTable,
        _ => return None,
    };
    let spelled = formula.attribute("ref")?;
    let area = Area::parse(spelled)?;
    let (from, to) = spelled.split_once(':')?;
    let (from, to) = (Cell::parse(from)?, Cell::parse(to)?);
    let corner = Cell::new(from.column().max(to.column()), from.row().max(to.row()))?;
    (corner != area.anchor()).then(|| ArrayFormula {
        anchor: at,
        role,
        text: text_of(formula),
        area,
        corner,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(cells: &str) -> String {
        format!(
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{cells}</sheetData></worksheet>"#
        )
    }

    fn cell(a1: &str) -> Cell {
        Cell::parse(a1).expect("a test names a cell")
    }

    fn area(a1: &str) -> Area {
        Area::parse(a1).expect("a test names a range")
    }

    fn formulas(cells: &str) -> ArrayFormulas {
        let xml = sheet(cells);
        ArrayFormulas::of(&Document::parse(&xml).expect("a test sheet parses"))
    }

    #[test]
    fn a_ref_covers_its_anchor_and_its_spill_cells_and_nothing_else() {
        let found = formulas(
            r#"<row r="2"><c r="B2"><f t="array" ref="B2:C3">A1:B2</f><v>1</v></c></row>"#,
        );

        for inside in ["B2", "C2", "B3", "C3"] {
            assert_eq!(
                found.covering(cell(inside)).map(|formula| formula.anchor),
                Some(cell("B2")),
                "{inside}"
            );
        }
        for outside in ["A1", "B1", "D2", "B4", "D4"] {
            assert_eq!(found.covering(cell(outside)), None, "{outside}");
        }
    }

    #[test]
    fn a_ref_of_its_own_cell_alone_is_not_collected() {
        let found = formulas(
            r#"<row r="1"><c r="A1"><f t="array" ref="A1">1</f></c><c r="B1"><f t="dataTable" ref="B1:B1" r1="A1"/></c></row>"#,
        );

        assert_eq!(found, ArrayFormulas::default());
    }

    #[test]
    fn a_data_table_is_collected_by_its_ref_and_a_shared_master_is_not() {
        let found = formulas(
            r#"<row r="1"><c r="A1"><f t="shared" ref="A1:A3" si="0">1</f></c><c r="B1"><f t="dataTable" ref="B1:B3" r1="A1"/></c></row>"#,
        );

        assert_eq!(found.covering(cell("A2")), None);
        let table = found
            .covering(cell("B3"))
            .expect("the data table covers B3");
        assert_eq!(table.role, FormulaRole::DataTable);
        assert_eq!(table.area().a1(), "B1:B3");
    }

    #[test]
    fn cells_that_declare_no_address_are_placed_by_the_one_before() {
        let found = formulas(r#"<row><c/><c><f t="array" ref="B1:B2">1</f></c></row>"#);

        assert_eq!(
            found.covering(cell("B2")).map(|formula| formula.anchor),
            Some(cell("B1"))
        );
    }

    #[test]
    fn a_range_meets_a_ref_it_shares_a_cell_with_and_holds_one_it_contains_whole() {
        let found = formulas(r#"<row r="2"><c r="B2"><f t="array" ref="B2:C3">1</f></c></row>"#);
        let formula = found.covering(cell("B2")).expect("collected");

        for (range, meets, within) in [
            ("A1:D4", true, true),
            ("B2:C3", true, true),
            ("C3:Z9", true, false),
            ("A1:B2", true, false),
            ("C1:C9", true, false),
            ("A3:Z3", true, false),
            ("D1:D9", false, false),
            ("A4:Z9", false, false),
            ("A1", false, false),
        ] {
            assert_eq!(formula.meets(area(range)), meets, "{range} meets");
            assert_eq!(formula.within(area(range)), within, "{range} within");
            assert_eq!(
                found.meeting(area(range)).count(),
                usize::from(meets),
                "{range}"
            );
        }
    }
}
