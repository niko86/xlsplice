//! A formula written over a range: one `set` of type `formula` whose
//! `range` names the cells it goes in.
//!
//! The text is the formula at the range's top-left cell, held to the checks a
//! single formula's write is held to ([`super::read_formula`]). A range of
//! more than one cell is stored as one shared formula: the master at the
//! top-left cell carries the text and the range, and every other cell is a
//! child carrying the group alone ([`Shared`]). Excel reads a child's formula
//! as the master's moved to the child's place, so nothing here shifts a
//! reference, and the alternative, a text of its own in every cell, would
//! want a formula engine (ADR-0013). A range of one cell is a plain formula,
//! the cell a single formula's write leaves.
//!
//! The group is one above the highest any cell of the part carries, and
//! above every group the batch has already given such a formula in the part
//! ([`Opened::group_above`]), so it is a group no formula in the part uses.
//!
//! Where it lands is a block's business, and it lands where a block does
//! ([`block::landed`]): a cell holding a value is written over, a formula
//! needs the licence, a shared or array formula goes only whole, and a cut,
//! a spill cell, part of a merged area and a table's header row are refused.
//! Each cell the sheet does not hold is put in, and its row with it, as a
//! block puts one in. The cells written hold no value and declare no type,
//! and get no calc chain entry; a formula they replace takes its entry with
//! it. Nothing is set on the workbook. Its report is a range clear's: the
//! range, how many cells it wrote and how many formulas it replaced.

use std::io::{Read, Seek};

use super::block;
use super::counted::Landed;
use super::range::{self, Swept};
use super::{Asked, Cleared, Detail, Opened, WriteType};
use crate::error::{Error, Result};
use crate::reference::Area;
use crate::sweep::{Rule, Shared};
use crate::target::Resolution;

/// Where a `set` lands, before any part is read: the cell its target names,
/// or the top-left cell of the range a formula is written over and the part
/// the range is in.
///
/// A set names one of the two, and a range only for a formula: values over a
/// range are a block's to write.
pub(super) fn resolved<R: Read + Seek>(
    opened: &Opened<R>,
    write_type: WriteType,
    target: &Option<String>,
    range: &Option<String>,
) -> Result<Resolution> {
    match (target, range) {
        (Some(target), None) => opened.resolve(target),
        (None, Some(range)) if write_type == WriteType::Formula => range::landing(opened, range),
        (None, Some(range)) => Err(Error::usage(format!(
            "'{range}' is a range, and only a formula is written over a range. To write \
             values over one, write a block: --csv, or \"csv\" in a batch, holding the values, \
             with the range's top-left cell as the target."
        ))),
        _ => Err(Error::usage(
            "a set names the cell it writes with \"target\", or the range a formula is \
             written over with \"range\": one of the two, and not both."
                .to_owned(),
        )),
    }
}

/// The rule the first pass counts a formula written over `area` by, whose
/// text is `text`, before the group it will be stored under is known.
///
/// The first pass counts which cells the write changes, and the second is
/// held to that count, so the group counted with must change exactly the
/// cells the group written changes. The group written is one above every
/// group the part holds, so no cell carries it, and the group counted with
/// is the highest there can be: a part holding it has no group above it,
/// and the write is refused before the second pass. So no cell carries
/// either, and both change every cell of the range.
pub(super) fn before_its_group(text: String, area: Area) -> Rule {
    Rule::Formula(Shared {
        text,
        area,
        group: u32::MAX,
    })
}

/// `rule` with its group, where it is a formula written over a range on the
/// sheet `at` is on, and as it is where it is any other: one above the
/// highest group the sheet holds, which `highest` answers and is asked only
/// where one is wanted. A range of one cell is a plain formula, in no group.
pub(super) fn given_its_group<R: Read + Seek>(
    rule: Rule,
    at: &Resolution,
    opened: &mut Opened<R>,
    highest: impl FnOnce(&mut Opened<R>) -> Result<Option<u32>>,
) -> Result<Rule> {
    let Rule::Formula(mut shared) = rule else {
        return Ok(rule);
    };
    shared.group = match shared.area.is_one_cell() {
        true => 0,
        false => {
            let highest = highest(opened)?;
            opened
                .group_above(&at.part, highest)
                .map_err(|(top, by_the_batch)| {
                    no_group_above(&at.address.sheet, top, by_the_batch).within(&at.part)
                })?
        }
    };
    Ok(Rule::Formula(shared))
}

/// The edits that write the formula `text` over `area`, whose top-left cell
/// is `at`, put in the cells and rows of it the sheet does not hold, and take
/// the formulas it replaces out of the calc chain.
pub(super) fn written<R: Read + Seek>(
    text: String,
    at: Resolution,
    area: Area,
    licensed: bool,
    opened: &mut Opened<R>,
) -> Result<Asked> {
    let rule = before_its_group(text, area);
    let Landed {
        counted,
        parts,
        insertions,
    } = block::landed(&at, area, licensed, Swept::Formula, rule, opened)?;
    Ok(Asked {
        detail: Detail::Range(Cleared {
            sheet: at.address.sheet.clone(),
            area: area.top_left_first(),
            cells: counted.cells + counted.inserted,
            formulas: counted.formulas,
        }),
        at: Some(at),
        parts,
        insertions,
    })
}

/// The refusal of a formula written over a range in the sheet `sheet`,
/// where `top`, the highest shared group there can be, is taken: by a cell
/// of the sheet, or, where `by_the_batch` says so, by a formula this batch
/// writes over another range of it. There is no group above it to store the
/// formula under.
fn no_group_above(sheet: &str, top: u32, by_the_batch: bool) -> Error {
    let taken = match by_the_batch {
        true => format!(
            "a formula written over another range of sheet '{sheet}' in this batch takes \
             shared group {top}"
        ),
        false => format!("sheet '{sheet}' holds shared group {top}"),
    };
    Error::refused(format!(
        "{taken}, the highest there can be, so a formula written over a range has no group \
         above it to be stored under. Write the formula into each cell with a set of its own \
         instead, each with its references as they are in that cell."
    ))
}
