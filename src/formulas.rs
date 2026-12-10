//! Reading distinct formulas: from the sheets a caller named to the R1C1
//! forms each sheet's formulas come down to, each with the first cell
//! holding it and how many cells do.
//!
//! A sheet filled down a million rows holds a handful of formulas, and a
//! caller wanting those should not have to read a million cells to collapse
//! them itself. So each sheet is walked once, every formula cell is put in
//! R1C1 form by [`crate::r1c1`] as `cells --r1c1` puts it, and what is held
//! is one entry per distinct formula, never one per cell. A shared group is
//! remembered by the entry its master went to, so its children are counted
//! without being translated or looked up by text.

use std::collections::HashMap;
use std::io::{Read, Seek};

use roxmltree::Document;

use crate::error::Result;
use crate::package::Package;
use crate::r1c1::Forms;
use crate::reference::Cell;
use crate::relationships::Relationships;
use crate::target::resolve_sheet;
use crate::walk::{self, CellElement, Reading, RowElement, Visit};
use crate::workbook::Workbook;
use crate::worksheet::{FormulaRole, Stored, Worksheet};

/// One distinct formula of a sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DistinctFormula {
    /// Its R1C1 form, or nothing where the formula has none, in which case
    /// it is told apart from the others by its text.
    pub r1c1: Option<String>,
    /// The A1 text at the first cell, without a leading `=`: for a shared
    /// group's child, its master's text.
    pub text: String,
    /// The first cell holding it, in part order.
    pub first: Cell,
    /// How many cells of the sheet hold it.
    pub count: u64,
}

/// One sheet a `formulas` operand named, and its distinct formulas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormulasReport {
    /// The sheet, in the package's own spelling.
    pub sheet: String,
    /// Its distinct formulas, in the order each was first met in part order.
    pub formulas: Vec<DistinctFormula>,
}

/// Read the distinct formulas of each sheet `sheets` names, in the order
/// the sheets were named.
///
/// Every sheet is resolved before any part is read, as `cells`, `merged`
/// and `validations` resolve them, so a sheet the package lacks, or one
/// that is not a worksheet, fails the read before a part is opened. A sheet
/// named twice is answered twice; its part is walked once. A cell whose
/// place or formula cannot be read fails the whole read, as it fails
/// `cells`, so a count is never short of a cell `cells --formulas` reports.
/// A value `cells` could not read does not, being no part of a formula.
pub fn read<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    sheets: &[String],
) -> Result<Vec<FormulasReport>> {
    let rels = Relationships::read(package, workbook.part())?;
    let resolved: Vec<(String, String)> = sheets
        .iter()
        .map(|sheet| resolve_sheet(package, &rels, workbook, sheet))
        .collect::<Result<_>>()?;

    let mut parts: Vec<(String, Distinct)> = Vec::new();
    for (_, part) in &resolved {
        if !parts.iter().any(|(read, _)| read == part) {
            parts.push((part.clone(), Distinct::default()));
        }
    }
    let names: Vec<String> = parts.iter().map(|(part, _)| part.clone()).collect();
    let held: Vec<(String, Vec<DistinctFormula>)> =
        names.into_iter().zip(walk::read(package, parts)?).collect();

    Ok(resolved
        .into_iter()
        .map(|(sheet, part)| FormulasReport {
            formulas: held
                .iter()
                .find(|(read, _)| *read == part)
                .map(|(_, formulas)| formulas.clone())
                .unwrap_or_default(),
            sheet,
        })
        .collect())
}

/// What tells one distinct formula from another: its R1C1 form, or, for a
/// formula with none, its A1 text.
#[derive(Debug, PartialEq, Eq, Hash)]
enum Key {
    Form(String),
    Text(String),
}

/// What `formulas` keeps of one worksheet part as it is walked: the
/// distinct formulas so far, and where to find each again. The rows and
/// cells are counted as [`Worksheet::occupied`] counts them, and fail where
/// it fails.
#[derive(Default)]
struct Distinct {
    number: u32,
    column: u32,
    forms: Forms,
    /// The entry each shared group's master went to, by group, which is
    /// where its children go.
    groups: HashMap<u32, usize>,
    keys: HashMap<Key, usize>,
    formulas: Vec<DistinctFormula>,
}

impl Distinct {
    /// Take in one occupied cell, counting it if it holds a formula.
    fn take(&mut self, cell: Cell, stored: Stored) {
        let Some(formula) = stored.formula else {
            return;
        };
        let joined = match (formula.role, formula.group) {
            (FormulaRole::SharedChild, Some(group)) => self.groups.get(&group).copied(),
            _ => None,
        };
        let entry = match joined {
            Some(entry) => entry,
            None => {
                let key = match self.forms.of(&formula, cell) {
                    Some(form) => Key::Form(form),
                    None => Key::Text(formula.text.clone()),
                };
                let entry = self.entry(key, formula.text, cell);
                if let (FormulaRole::SharedMaster, Some(group)) = (formula.role, formula.group) {
                    self.groups.insert(group, entry);
                }
                entry
            }
        };
        self.formulas[entry].count += 1;
    }

    /// The entry for `key`, opened at `cell` with `text` if it is the first
    /// cell holding it.
    fn entry(&mut self, key: Key, text: String, cell: Cell) -> usize {
        if let Some(&entry) = self.keys.get(&key) {
            return entry;
        }
        let entry = self.formulas.len();
        self.formulas.push(DistinctFormula {
            r1c1: match &key {
                Key::Form(form) => Some(form.clone()),
                Key::Text(_) => None,
            },
            text,
            first: cell,
            count: 0,
        });
        self.keys.insert(key, entry);
        entry
    }
}

impl Visit for Distinct {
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
        self.take(at, stored);
        Ok(())
    }
}

impl Reading for Distinct {
    type Out = Vec<DistinctFormula>;

    fn finish(self, _envelope: &Document) -> Result<Self::Out> {
        Ok(self.formulas)
    }

    fn tree(&self, document: &Document) -> Result<Self::Out> {
        let mut read = Distinct::default();
        Worksheet::of(document)?.occupied(|cell, stored| read.take(cell, stored))?;
        Ok(read.formulas)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walk::tests::{sheet, treed, walked};

    /// The distinct formulas of a sheet whose data is `body`, which must
    /// read the same through the walker and off the tree.
    fn distinct(body: &str) -> Vec<(Option<String>, String, String, u64)> {
        let xml = sheet(body);
        let walked = walked(xml.as_bytes(), Distinct::default())
            .expect("the walker reads this part itself")
            .expect("the part reads");
        let treed = treed(xml.as_bytes(), Distinct::default()).expect("the part reads");
        assert_eq!(walked, treed);
        walked
            .into_iter()
            .map(|formula| {
                (
                    formula.r1c1,
                    formula.text,
                    formula.first.to_string(),
                    formula.count,
                )
            })
            .collect()
    }

    #[test]
    fn the_walker_and_the_tree_find_the_same_distinct_formulas() {
        let found = distinct(
            r#"<row r="1"><c r="B1"><f t="shared" ref="B1:B3" si="0">A1*2</f><v>2</v></c><c r="C1"><f>"open</f></c></row>
<row r="2"><c r="B2"><f t="shared" si="0"/><v>2</v></c><c r="C2"><f>A2*2</f><v>0</v></c></row>
<row r="3"><c r="B3"><f t="shared" si="0"/><v>2</v></c><c r="C3"><v>1</v></c></row>"#,
        );

        assert_eq!(
            found,
            [
                (
                    Some("RC[-1]*2".to_owned()),
                    "A1*2".to_owned(),
                    "B1".to_owned(),
                    3
                ),
                (None, "\"open".to_owned(), "C1".to_owned(), 1),
                (
                    Some("RC[-2]*2".to_owned()),
                    "A2*2".to_owned(),
                    "C2".to_owned(),
                    1
                ),
            ]
        );
    }

    /// A child whose group has no master yet is no master's, and is counted
    /// by what it has: no form and an empty text. It does not open the group
    /// for the children after it, which go where their master goes.
    #[test]
    fn a_child_met_before_its_master_is_counted_apart_from_the_group() {
        let found = distinct(
            r#"<row r="1"><c r="B1"><f t="shared" si="0"/><v>2</v></c></row>
<row r="2"><c r="B2"><f t="shared" ref="B2:B3" si="0">A2</f><v>2</v></c></row>
<row r="3"><c r="B3"><f t="shared" si="0"/><v>2</v></c></row>"#,
        );

        assert_eq!(
            found,
            [
                (None, String::new(), "B1".to_owned(), 1),
                (
                    Some("RC[-1]".to_owned()),
                    "A2".to_owned(),
                    "B2".to_owned(),
                    2
                ),
            ]
        );
    }
}
