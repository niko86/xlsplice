//! A range clear: the single-cell clear of every cell in a rectangle.
//!
//! What a range clear does is defined by what a clear of one cell does, so
//! nothing here decides anything about a cell (ADR-0011). Each cell the sheet
//! holds inside the range is handed to the same guard and the same splice a
//! single-cell clear goes through, and keeps its element and its style; a
//! cell the sheet does not hold is not put in, and no row is put in or taken
//! out. What a range adds is what one cell cannot need: refusing a range
//! holding formulas whole rather than at its first formula, taking every
//! formula's calc chain entry out in one pass over the chain, refusing a batch
//! that names a cell the range takes in, and counting what it did.
//!
//! A range is named by an address alone. A defined name still resolves to its
//! anchor, even one that refers to a rectangle, so a `clear` a caller already
//! runs through a name never reaches further than it did.

use std::collections::BTreeSet;
use std::io::{Read, Seek};

use roxmltree::Node;

use super::{Asked, Opened, Operation, PartEdit, formula_to_replace};
use crate::array_formulas::ArrayFormulas;
use crate::calc_chain;
use crate::error::{Error, Result};
use crate::reference::{Address, Area, Cell, quote_sheet_name, unquote_sheet_name};
use crate::splice::Splice;
use crate::target::{Resolution, resolve_sheet};
use crate::worksheet::{self, Worksheet, Written, formula_of, value_splices};

/// What a range clear came to, for its report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleared {
    /// The sheet, in the package's own spelling.
    pub sheet: String,
    /// The range, with its top-left corner written first whichever way round
    /// the caller wrote it.
    pub area: Area,
    /// How many cells it emptied: cells the sheet held that held something.
    /// A cell carrying only its style was already empty and is not counted.
    pub cells: usize,
    /// How many formulas it took out, each with its calc chain entry.
    pub formulas: usize,
}

impl Cleared {
    /// The range quoted as a reference, `Sheet!A1:B2`, the way a single
    /// cell's address is.
    pub fn address(&self) -> String {
        spelled(&self.sheet, self.area)
    }
}

/// `Sheet!A1:B2` for the range `area` of `sheet`.
fn spelled(sheet: &str, area: Area) -> String {
    format!("{}!{}", quote_sheet_name(sheet), area.a1())
}

/// The sheet and the area `range` names, or why it names none.
///
/// Two corners, or one cell, after the sheet; `$` allowed and the corners
/// either way round. A whole column or row, a third corner, and a defined
/// name are not a range: a name resolves to its anchor wherever a write
/// takes one.
pub fn parsed(range: &str) -> Result<(String, Area)> {
    let area = range
        .rsplit_once('!')
        .and_then(|(sheet, area)| Some((unquote_sheet_name(sheet), Area::parse(area)?)));
    area.ok_or_else(|| {
        Error::usage(format!(
            "'{range}' is not a range: a range is a sheet and two corners, such as \
             Inputs!B2:D9, or a sheet and one cell, with `$` allowed. A whole column or \
             row is not one, and neither is a defined name."
        ))
    })
}

/// Where a `clear` lands, before any part is read: the cell its target
/// names, or the top-left cell of its range and the part the range is in.
///
/// A clear names one of the two, and a clear naming both or neither is the
/// caller's mistake whatever the package holds.
pub(super) fn resolved<R: Read + Seek>(
    opened: &Opened<R>,
    target: &Option<String>,
    range: &Option<String>,
) -> Result<Option<Resolution>> {
    match (target, range) {
        (Some(target), None) => opened.resolve(target).map(Some),
        (None, Some(range)) => {
            let (sheet, area) = parsed(range)?;
            let (sheet, part) =
                resolve_sheet(&opened.package, &opened.rels, &opened.workbook, &sheet)?;
            Ok(Some(Resolution {
                target: range.clone(),
                name: None,
                address: Address {
                    sheet,
                    cell: area.anchor(),
                },
                part,
            }))
        }
        _ => Err(Error::usage(
            "a clear names what it empties with \"target\", one cell, or with \"range\", a \
             rectangle of cells: one of the two, and not both."
                .to_owned(),
        )),
    }
}

/// The edits that empty every cell of `range` the sheet holds, and take the
/// formulas they held out of the calc chain.
///
/// `at` is what [`resolved`] answered: the range's top-left cell and the part
/// the range is in.
pub(super) fn cleared<R: Read + Seek>(
    range: &str,
    at: Option<Resolution>,
    licensed: bool,
    opened: &mut Opened<R>,
) -> Result<Asked> {
    let Some(at) = at else {
        return Err(Error::internal(
            "a range clear names cells, and this one was handed none".to_owned(),
        ));
    };
    let (_, area) = parsed(range)?;
    let emptied = opened.read_part(&at.part, |xml| emptied(xml, &at, area, licensed))?;
    let mut parts = vec![(at.part.clone(), PartEdit::Splice(emptied.splices))];
    if !emptied.replaced.is_empty() {
        parts.extend(uncalculated(opened, &at.address.sheet, &emptied.replaced)?);
    }
    Ok(Asked {
        cleared: Some(Cleared {
            sheet: at.address.sheet.clone(),
            area: area.top_left_first(),
            cells: emptied.cells,
            formulas: emptied.replaced.len(),
        }),
        at: Some(at),
        parts,
        into_a_new_row: None,
    })
}

/// What emptying the cells of a range came to.
struct Emptied {
    /// Every splice, of every cell.
    splices: Vec<Splice>,
    /// How many cells a splice changed.
    cells: usize,
    /// The cells whose formula went, whose calc chain entries go with them.
    replaced: BTreeSet<Cell>,
}

/// The splices that empty every cell of `area` the part whose text is `xml`
/// holds.
///
/// Without the licence, a range holding any formula is refused whole, naming
/// the first and how many there are, so that a caller learns the size of what
/// they aimed at rather than one cell of it. With it, each cell goes through
/// the guard a single-cell clear goes through, which is what refuses a shared
/// formula's master. Either way, a range meeting an array formula or data
/// table over more than one cell is refused, as a clear of any of its cells
/// is (#100), until a range taking one whole is let through (#106).
fn emptied(xml: &str, at: &Resolution, area: Area, licensed: bool) -> Result<Emptied> {
    let document = worksheet::parsed(xml)?;
    let sheet = Worksheet::of(&document)?;
    let held = sheet.held_in(area)?;
    let named = |cell: Cell| Address {
        sheet: at.address.sheet.clone(),
        cell,
    };

    // Asked first, as the single-cell clear asks it: no write lands in the
    // cells of an array formula over more than one cell, and a clear of the
    // first of its cells the range takes in would have been refused so.
    if let Some(formula) = ArrayFormulas::of(&document).meeting(area).next()
        && let Some(cell) = formula.area().overlap(area)
    {
        return Err(formula.refusal(&named(cell)));
    }

    if !licensed {
        refuse_any_formula(
            &held,
            &spelled(&at.address.sheet, area.top_left_first()),
            named,
        )?;
    }

    let mut splices = Vec::new();
    let mut cells = 0;
    let mut replaced = BTreeSet::new();
    for (cell, node) in held {
        let one = Resolution {
            target: at.target.clone(),
            name: None,
            address: named(cell),
            part: at.part.clone(),
        };
        if formula_to_replace(node, &one, licensed)? {
            replaced.insert(cell);
        }
        let emptying = value_splices(node, xml, &Written::Nothing)?;
        if emptying.iter().any(|splice| splice.changes(xml)) {
            cells += 1;
        }
        splices.extend(emptying);
    }
    Ok(Emptied {
        splices,
        cells,
        replaced,
    })
}

/// Refuse a range holding a formula, unlicensed, naming the first and how
/// many there are.
fn refuse_any_formula(
    held: &[(Cell, Node)],
    range: &str,
    named: impl Fn(Cell) -> Address,
) -> Result<()> {
    let mut formulas = Vec::new();
    for (cell, node) in held {
        if formula_of(*node, *cell)?.is_some() {
            formulas.push(*cell);
        }
    }
    let Some(first) = formulas.first() else {
        return Ok(());
    };
    let how_many = match formulas.len() {
        1 => format!("a formula, in {}", named(*first)),
        many => format!("{many} formulas, the first in {}", named(*first)),
    };
    Err(Error::refused(format!(
        "range {range} holds {how_many}; pass --replace-formula, or replace_formula: true \
         in a batch, to clear them and take their calc chain entries with them."
    )))
}

/// The edit that takes every one of `cells` on `sheet` out of the calc chain,
/// read once, where the package holds one that mentions them.
///
/// Left alone where the package holds no chain or the workbook gives the
/// sheet no number, for the reason a single-cell clear leaves it alone: a
/// wrong entry removed is worse than a stale one kept.
fn uncalculated<R: Read + Seek>(
    opened: &mut Opened<R>,
    sheet: &str,
    cells: &BTreeSet<Cell>,
) -> Result<Option<(String, PartEdit)>> {
    let (Some(part), Some(number)) = (opened.calc_chain(), opened.sheet_number(sheet)) else {
        return Ok(None);
    };
    let removal = opened.read_part(&part, |xml| calc_chain::without_all(xml, number, cells))?;
    Ok(match removal.splices.is_empty() {
        true => None,
        false => Some((part, PartEdit::Splice(removal.splices))),
    })
}

/// Refuse a batch in which another operation names a cell a range clear
/// takes in, a second range included.
///
/// ADR-0004's refusal of one cell named twice, extended to rectangles: a range
/// clear is the clear of every cell in it, so a write inside it is that cell
/// named twice. Made on what the operations resolved to, before any part is
/// read. Two operations naming one cell each are left to the check that has
/// always refused them, which says it in its own words.
pub(super) fn refuse_a_cell_inside_a_range(
    operations: &[Operation],
    land_at: &[Option<Resolution>],
) -> Result<()> {
    let spans: Vec<Option<(&Resolution, Option<Area>)>> = operations
        .iter()
        .zip(land_at)
        .map(|(operation, at)| {
            let range = match operation {
                Operation::Clear {
                    range: Some(range), ..
                } => parsed(range).ok().map(|(_, area)| area),
                _ => None,
            };
            at.as_ref().map(|at| (at, range))
        })
        .collect();
    for (later, one) in spans.iter().enumerate() {
        let Some((one, one_range)) = one else {
            continue;
        };
        for (earlier, other) in spans[..later].iter().enumerate() {
            let Some((other, other_range)) = other else {
                continue;
            };
            let Some(range) = other_range.or(*one_range) else {
                continue;
            };
            let area = |at: &Resolution, range: &Option<Area>| {
                range.unwrap_or_else(|| Area::from(at.address.cell))
            };
            let Some(shared) = (other.part == one.part)
                .then(|| area(other, other_range).overlap(area(one, one_range)))
                .flatten()
            else {
                continue;
            };
            return Err(Error::usage(format!(
                "the operations at index {earlier} and {later} both name cell {}, which the \
                 range {} clears; a batch is applied to the package as it was read, so one \
                 cell cannot be asked two things at once. Give each cell to one operation.",
                Address {
                    sheet: one.address.sheet.clone(),
                    cell: shared,
                },
                spelled(&one.address.sheet, range.top_left_first())
            )));
        }
    }
    Ok(())
}
