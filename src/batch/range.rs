//! A range clear: the single-cell clear of every cell in a rectangle.
//!
//! What a range clear does is defined by what a clear of one cell does, so
//! nothing here decides anything about a cell (ADR-0011). Each cell the sheet
//! holds inside the range is put through the sweep's rule
//! ([`crate::sweep::rule`]), the functions a single-cell clear goes through,
//! and keeps its element and its style; a cell the sheet does not hold is
//! not put in, and no row is put in or taken out. Where the part is written
//! in two passes the range is a _sweep_, applied to each cell as the part
//! streams past, and what the guards need of the sheet is counted by the
//! first pass (ADR-0012); where the tree reads the part it is a splice a
//! cell, worked out by the same rule and judged by the same function. What a range adds is what one cell cannot need: refusing a range
//! holding formulas whole rather than at its first formula, taking every
//! formula's calc chain entry out in one pass over the chain, refusing a batch
//! that names a cell the range takes in, and counting what it did.
//!
//! And the one thing a range licenses that a cell cannot: a formula that
//! holds more than its own cell, taken out with every cell it holds. A shared
//! formula's master goes with its group when every cell carrying the group is
//! inside the range, wherever the master's advisory range says the group is;
//! an array formula or data table goes when its whole `ref` is. A range
//! taking such a formula's master or anchor and not every cell it holds is a
//! _cut_, and is refused, because what it left would take its formula from
//! nothing.
//!
//! A range is named by an address alone. A defined name still resolves to its
//! anchor, even one that refers to a rectangle, so a `clear` a caller already
//! runs through a name never reaches further than it did.

use std::io::{Read, Seek};

use super::{Asked, Opened, Operation, PartEdit, uncalculated};
use crate::array_formulas::{ArrayFormula, ArrayFormulas};
use crate::calc_chain::Taken;
use crate::error::{Error, Result};
use crate::reference::{Address, Area, Cell, quote_sheet_name, unquote_sheet_name};
use crate::splice::Splice;
use crate::sweep::{self, Cells, Census, Insertions, LISTED, Outside, Rule, Sweep};
use crate::target::{Resolution, resolve_sheet};
use crate::worksheet::{self, Worksheet, Written};

/// What a range clear came to, for its report, and what a formula written
/// over a range came to, which reports as a range clear does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleared {
    /// The sheet, in the package's own spelling.
    pub sheet: String,
    /// The range, with its top-left corner written first whichever way round
    /// the caller wrote it.
    pub area: Area,
    /// How many cells it emptied: cells the sheet held that held something.
    /// A cell carrying only its style was already empty and is not counted.
    /// For a formula written over a range, how many cells it wrote, those
    /// it put in among them.
    pub cells: usize,
    /// How many formulas it took out, each with its calc chain entry, or,
    /// for a formula written over a range, replaced.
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
pub(super) fn spelled(sheet: &str, area: Area) -> String {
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
        (None, Some(range)) => landing(opened, range).map(Some),
        _ => Err(Error::usage(
            "a clear names what it empties with \"target\", one cell, or with \"range\", a \
             rectangle of cells: one of the two, and not both."
                .to_owned(),
        )),
    }
}

/// Where the range `range` lands, before any part is read: its top-left cell
/// and the part its sheet is in. What a range clear and a formula written
/// over a range both resolve their range by.
pub(super) fn landing<R: Read + Seek>(opened: &Opened<R>, range: &str) -> Result<Resolution> {
    let (sheet, area) = parsed(range)?;
    let (sheet, part) = resolve_sheet(&opened.package, &opened.rels, &opened.workbook, &sheet)?;
    Ok(Resolution {
        target: range.to_owned(),
        name: None,
        address: Address {
            sheet,
            cell: area.anchor(),
        },
        part,
    })
}

/// The edits that empty every cell of `range` the sheet holds, and take the
/// formulas they held out of the calc chain.
///
/// `at` is what [`resolved`] answered: the range's top-left cell and the part
/// the range is in.
///
/// Where the first pass walked the part, the range is a sweep, and what it
/// needs of the sheet is the census the walk took of it (ADR-0012); where the
/// tree reads the part, the same census is taken off the tree, and the range
/// is a splice a cell. Either way the census is judged here, by the one
/// function, so the two paths refuse alike and count alike.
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
    let (census, arrays, splices) = match opened.census(&at.part, area) {
        Some(census) => {
            let arrays = opened.read_part(&at.part, |xml| {
                let document = worksheet::parsed(xml)?;
                Worksheet::of(&document)?;
                Ok(ArrayFormulas::of(&document))
            })?;
            (census, arrays, None)
        }
        None => {
            let (census, arrays, splices) =
                opened.read_part(&at.part, |xml| counted_off_the_tree(xml, area))?;
            (census, arrays, Some(splices))
        }
    };
    judged(&census, &arrays, &at, area, licensed, Swept::Range)
        .map_err(|err| err.within(&at.part))?;

    let edit = match splices {
        Some(splices) => PartEdit::Splice(splices),
        None => PartEdit::Sweep {
            sweeps: vec![Sweep::Cells(Cells {
                area,
                rule: Rule::Clear,
                counted: census.counted,
                insertions: Insertions::default(),
            })],
            splices: Vec::new(),
        },
    };
    let mut parts = vec![(at.part.clone(), edit)];
    if census.counted.formulas > 0 {
        let taken = Taken::Cells(census.formulas);
        parts.extend(uncalculated(opened, &at.address.sheet, taken)?);
    }
    Ok(Asked {
        cleared: Some(Cleared {
            sheet: at.address.sheet.clone(),
            area: area.top_left_first(),
            cells: census.counted.cells,
            formulas: census.counted.formulas,
        }),
        at: Some(at),
        parts,
        insertions: Vec::new(),
        block: None,
        promoted: None,
    })
}

/// The census of `area` taken off the tree of the part whose text is `xml`,
/// the array formulas and data tables the part holds, and the splices that
/// empty every cell of the range: a range clear of a part the tree reads.
///
/// Each cell the range holds goes through the sweep's rule, the function the
/// first pass puts each through as it walks a part. A group's members are
/// every cell carrying its `si`, found by one walk of the whole sheet, made
/// only when the range holds a master; the range a master carries is never
/// read.
fn counted_off_the_tree(xml: &str, area: Area) -> Result<(Census, ArrayFormulas, Vec<Splice>)> {
    let document = worksheet::parsed(xml)?;
    let sheet = Worksheet::of(&document)?;
    let mut census = Census::default();
    let mut splices = Vec::new();
    for (cell, node) in sheet.held_in(area)? {
        let emptied = sweep::rule(node, xml, cell, &Written::Nothing)?;
        census.held(cell, &emptied);
        splices.extend(emptied.splices);
    }
    if !census.masters.is_empty() {
        sheet.shared_members(|group, cell| census.member(area, group, cell))?;
    }
    census.done();
    Ok((census, ArrayFormulas::of(&document), splices))
}

/// What a sweep of cells is, for the words its refusals are made in: a
/// range clear, a block, or a formula written over a range, held to the same
/// rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Swept {
    Range,
    Block,
    Formula,
}

impl Swept {
    /// What sweeping `operation` is, where it sweeps the range it covers:
    /// `None` for a group write, whose range is swept by the rules of
    /// [`super::group_write`], and for an operation naming no range, whose
    /// range [`Operation::area`] gives as none.
    pub(super) fn by(operation: &Operation) -> Option<Self> {
        match operation {
            _ if operation.is_a_group_write() => None,
            Operation::Set { range: Some(_), .. } => Some(Swept::Formula),
            Operation::Set { .. } => Some(Swept::Block),
            _ => Some(Swept::Range),
        }
    }

    /// What a refusal calls the cells it covers.
    pub(super) fn noun(self) -> &'static str {
        match self {
            Swept::Range | Swept::Formula => "range",
            Swept::Block => "block",
        }
    }

    /// What a refusal calls the operation, as the subject of a rule.
    pub(super) fn what(self) -> &'static str {
        match self {
            Swept::Range => "a range clear",
            Swept::Block => "a block",
            Swept::Formula => "a formula written over a range",
        }
    }

    /// What it does to a cell, as a refusal names it.
    fn verb(self) -> &'static str {
        match self {
            Swept::Range => "clears",
            Swept::Block | Swept::Formula => "writes",
        }
    }

    /// What it does to the formulas it holds, licensed.
    fn replacing(self) -> &'static str {
        match self {
            Swept::Range => "clear them",
            Swept::Block | Swept::Formula => "write over them",
        }
    }
}

/// Refuse a range no licence lets through, or one holding a formula when the
/// operation is not licensed to replace one.
///
/// A block is held to the same rules as a range clear (ADR-0011), and is
/// refused in the same words with `swept` saying which it is.
///
/// A cut, of a shared group or of an array formula or data table, and a range
/// taking spill cells whose anchor lies outside it, which is refused as a
/// single-cell write to one is (#100): a spill cell holds only a cached
/// value, where a child outside its master's reach is a formula of its own
/// and is cleared. Where a range does more than one of these, the refusal
/// names the formula whose master or anchor comes first. A master goes with
/// its group when no member of the group lies outside the range, which is
/// what the census counted. Then, without the licence, a range holding any
/// formula is refused whole, naming the first and how many there are, so
/// that a caller learns the size of what they aimed at rather than one cell
/// of it.
pub(super) fn judged(
    census: &Census,
    arrays: &ArrayFormulas,
    at: &Resolution,
    area: Area,
    licensed: bool,
    swept: Swept,
) -> Result<()> {
    let named = |cell: Cell| Address {
        sheet: at.address.sheet.clone(),
        cell,
    };
    let noun = swept.noun();
    let range = format!(
        "{noun} {}",
        spelled(&at.address.sheet, area.top_left_first())
    );
    let mut first: Option<(Cell, Error)> = None;
    let mut refuse = |at: Cell, refusal: Error| {
        if first.as_ref().is_none_or(|(held, _)| at < *held) {
            first = Some((at, refusal));
        }
    };

    for formula in arrays.meeting(area) {
        if formula.within(area) {
            continue;
        }
        match area.contains(formula.anchor) {
            true => refuse(
                formula.anchor,
                array_cut(formula, area, &range, noun, named),
            ),
            false => {
                if let Some(cell) = formula.area().overlap(area) {
                    refuse(formula.anchor, formula.refusal(&named(cell)));
                }
            }
        }
    }

    for (cell, formula) in &census.masters {
        let Some(left) = formula
            .group
            .and_then(|group| census.outside.get(&group))
            .filter(|left| left.count > 0)
        else {
            continue;
        };
        let master = named(*cell);
        refuse(
            *cell,
            Error::refused(format!(
                "{range} cuts shared group {}, whose master is {master} with the \
                 formula '{}': a master goes only with every cell carrying its group, \
                 wherever in the sheet they sit, and {}. Take every one of them into the \
                 {noun}, or leave {master} out of it; no flag licenses a cut.",
                formula.group.unwrap_or_default(),
                formula.text,
                left.spelled(noun)
            )),
        );
    }
    if let Some((_, refusal)) = first {
        return Err(refusal);
    }

    match census.first_formula {
        Some(first) if !licensed => {
            let how_many = match census.counted.formulas {
                1 => format!("a formula, in {}", named(first)),
                many => format!("{many} formulas, the first in {}", named(first)),
            };
            Err(Error::refused(format!(
                "{range} holds {how_many}; pass --replace-formula, or replace_formula: \
                 true in a batch, to {} and take their calc chain entries with them.",
                swept.replacing()
            )))
        }
        _ => Ok(()),
    }
}

/// The refusal of `range`, over `area`, taking the anchor of `formula` and
/// not its whole `ref`.
fn array_cut(
    formula: &ArrayFormula,
    area: Area,
    range: &str,
    noun: &str,
    named: impl Fn(Cell) -> Address,
) -> Error {
    let (near, far) = (formula.area().anchor(), formula.area().far_corner());
    let size = |near: Cell, far: Cell| {
        u64::from(far.column() - near.column() + 1) * u64::from(far.row() - near.row() + 1)
    };
    let inside = formula.area().overlap(area).map_or(0, |corner| {
        let end = Cell::new(
            far.column().min(area.far_corner().column()),
            far.row().min(area.far_corner().row()),
        );
        end.map_or(0, |end| size(corner, end))
    });
    let left = Outside {
        count: size(near, far) - inside,
        first: (near.row()..=far.row())
            .flat_map(|row| {
                (near.column()..=far.column()).filter_map(move |column| Cell::new(column, row))
            })
            .filter(|cell| !area.contains(*cell))
            .take(LISTED)
            .collect(),
    };
    let anchor = named(formula.anchor);
    Error::refused(format!(
        "{range} cuts the {}{} anchored at {anchor} over {}: it goes only with its \
         whole ref, and {}. Take all of {}!{} into the {noun}, or leave {anchor} out of it; \
         no flag licenses a cut.",
        formula.kind(),
        formula.named(),
        formula.area().a1(),
        left.spelled(noun),
        quote_sheet_name(&anchor.sheet),
        formula.area().a1()
    ))
}

/// Refuse a batch in which another operation names a cell a range clear or
/// a block takes in, a second range or block included.
///
/// ADR-0004's refusal of one cell named twice, extended to rectangles: a range
/// clear is the clear of every cell in it, and a block the write of every
/// cell in it, so a write inside either is that cell named twice. Made on
/// what the operations resolved to, and the range each covers (`areas`),
/// before any part is read. Two operations naming one cell each are left to
/// the check that has always refused them, which says it in its own words.
pub(super) fn refuse_a_cell_inside_a_range(
    operations: &[Operation],
    land_at: &[Option<Resolution>],
    areas: &[Option<Area>],
) -> Result<()> {
    // Where each operation lands, and the range it covers, if it covers one.
    type Span<'a> = Option<(&'a Resolution, Option<(Area, Swept)>)>;
    let spans: Vec<Span> = operations
        .iter()
        .zip(land_at)
        .zip(areas)
        .map(|((operation, at), area)| {
            // A group write reaches the members of its group alone, which
            // are known only once its range is read, and refuses another
            // operation naming one there (see [`super::group_write`]); a cell
            // of the range that is no member is free to a single cell's write.
            // So it is held here to its master alone.
            at.as_ref().map(|at| (at, area.zip(Swept::by(operation))))
        })
        .collect();
    // A pair is refused only where one of the two covers a range, so an
    // operation that covers none is held up against the ranges before it
    // alone, in the same order: a batch of many single cells and few ranges
    // is checked in time growing with its size, not its square (#168).
    let ranged: Vec<usize> = (0..spans.len())
        .filter(|index| matches!(spans[*index], Some((_, Some(_)))))
        .collect();
    for (later, one) in spans.iter().enumerate() {
        let Some((one, one_range)) = one else {
            continue;
        };
        let earlier_ones: Box<dyn Iterator<Item = usize>> = match one_range {
            Some(_) => Box::new(0..later),
            None => Box::new(
                ranged
                    .iter()
                    .copied()
                    .take_while(move |index| *index < later),
            ),
        };
        for earlier in earlier_ones {
            let Some((other, other_range)) = &spans[earlier] else {
                continue;
            };
            let Some((range, swept)) = other_range.or(*one_range) else {
                continue;
            };
            let area = |at: &Resolution, range: &Option<(Area, Swept)>| {
                range.map_or_else(|| Area::from(at.address.cell), |(area, _)| area)
            };
            let Some(shared) = (other.part == one.part)
                .then(|| area(other, other_range).overlap(area(one, one_range)))
                .flatten()
            else {
                continue;
            };
            return Err(Error::usage(format!(
                "the operations at index {earlier} and {later} both name cell {}, which the \
                 {} {} {}; a batch is applied to the package as it was read, so one \
                 cell cannot be asked two things at once. Give each cell to one operation.",
                Address {
                    sheet: one.address.sheet.clone(),
                    cell: shared,
                },
                swept.noun(),
                spelled(&one.address.sheet, range.top_left_first()),
                swept.verb()
            )));
        }
    }
    Ok(())
}
