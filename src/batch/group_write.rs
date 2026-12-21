//! A _group write_: one `set` of type `formula` at a shared formula's master,
//! naming with `group` the range the master carries, which gives every
//! _member_ of the group the new text and keeps the group (#155).
//!
//! The master's formula element keeps its tags, its `t`, its `ref` and its
//! `si`, and takes the text given between them, the formula at the master's
//! cell. Every child keeps its formula element as it is, so Excel reads it as
//! the new text moved to its place, as it reads any group, and nothing here
//! shifts a reference (ADR-0013). Every member, master included, loses its
//! cached value and any cell type that only described that value
//! (ADR-0007), and its calc chain entry, as any formula xlsplice writes does.
//! Between its tags a member keeps its formula element alone, as every
//! formula write leaves a cell, and it loses `cm`, as every formula write
//! does (#113). A cell of the range that carries no `si`, or another, is no
//! member, and is left byte for byte: membership is the `si` and nothing else
//! ([`crate::sweep::GroupText`]).
//!
//! The write reaches cells its target does not name, so the caller names
//! them, and `group` must be the master's range exactly as the master spells
//! it (ADR-0001). It is a
//! sweep of that range: where the part is written in two passes, what it
//! needs of the sheet is counted by the first, each group's members apart,
//! since the group is known only once the master is read (ADR-0012); where
//! the tree reads the part, the same census is taken off the tree. A member
//! outside the master's range would keep its cached value, so a group with
//! one is refused; every member of every group in the corpus lies inside its
//! master's range (ADR-0014).
//!
//! Another operation of the batch writing or clearing a member gives that
//! cell a second answer over one snapshot, and the batch is refused whole, as
//! ADR-0004 refuses one cell named twice. Which cells the other operations
//! name is known before any part is read ([`super::Named`]), and which are
//! members only once the range is counted, so this is asked here. A cell of
//! the range that is no member is free to a single cell's write or clear. A
//! range, a block or another group write reaching into the range is refused
//! before any part is read, member or not, because the range is swept, and
//! no two sweeps of a part may hold one cell ([`refuse_a_range_reaching_in`]).

use std::io::{Read, Seek};

use super::range::{Swept, spelled};
use super::{
    Asked, Cleared, Opened, Operation, Others, PartEdit, WriteType, read_formula, uncalculated,
};
use crate::calc_chain::Taken;
use crate::error::{Error, Result};
use crate::reference::{Address, Area, Cell};
use crate::splice::Splice;
use crate::sweep::{self, Cells, Census, GroupText, Insertions, Rule, Sweep};
use crate::target::Resolution;
use crate::worksheet::{self, Formula, FormulaRole, Located, Worksheet, Written, formula_of};

/// Refuse a `set` naming a group that no group write can be, whatever the
/// package holds: one naming a range besides, or of a type other than
/// `formula`.
pub(super) fn asked(write_type: WriteType, range: &Option<String>) -> Result<()> {
    if range.is_some() {
        return Err(Error::usage(
            "a set naming a group with \"group\" names the group's master with \"target\", \
             and takes no \"range\": the group is the range the master carries."
                .to_owned(),
        ));
    }
    if write_type != WriteType::Formula {
        return Err(Error::usage(
            "only a formula gives a group new text: a set naming a group with \"group\" is \
             of type formula."
                .to_owned(),
        ));
    }
    Ok(())
}

/// The range `group` names, top-left first, or `None` where it names none,
/// which no master's range can then equal.
pub(super) fn area(group: &str) -> Option<Area> {
    Area::parse(group).map(Area::top_left_first)
}

/// The rule the first pass counts a group write of `text` at `master` by,
/// before the group is known, or `None` where the text cannot be written,
/// which the write is refused for before the range is counted.
pub(super) fn counted_as(master: &Address, text: &str) -> Option<Rule> {
    let Ok(Written::Formula(text)) = read_formula(text, master) else {
        return None;
    };
    Some(Rule::Group(GroupText {
        master: master.cell,
        text,
        group: None,
    }))
}

/// The edits that give the group mastered at `at` the formula `text`, where
/// `group` is the range the caller says the master carries and `area` what
/// it reads as, and take every member's calc chain entry out.
pub(super) fn written<R: Read + Seek>(
    text: &str,
    group: &str,
    at: Option<Resolution>,
    area: Option<Area>,
    licensed: bool,
    others: Others,
    opened: &mut Opened<R>,
) -> Result<Asked> {
    let Some(at) = at else {
        return Err(Error::internal(
            "a group write names its master, and this one was handed none".to_owned(),
        ));
    };
    let Written::Formula(text) = read_formula(text, &at.address)? else {
        return Err(Error::internal(
            "a formula's text was read as something else".to_owned(),
        ));
    };
    let master = opened.read_part(&at.part, |xml| master_of(xml, &at, group, licensed))?;
    let (Some(area), Some(si)) = (area, master.group) else {
        return Err(Error::internal(
            "a master judged to carry the group named has no group or no range".to_owned(),
        ));
    };
    let rule = GroupText {
        master: at.address.cell,
        text,
        group: Some(si),
    };
    let (census, splices) = match opened.census(&at.part, area) {
        Some(census) => (census.of_group(si), None),
        None => {
            let (census, splices) =
                opened.read_part(&at.part, |xml| counted_off_the_tree(xml, area, &rule))?;
            (census, Some(splices))
        }
    };
    if let Some(outside) = census.outside.get(&si).and_then(|left| left.first.first()) {
        return Err(Error::refused(format!(
            "shared group {si}, mastered at {} over {}, has a member outside that range, {}, \
             which a group write would leave holding its cached value, so xlsplice gives this \
             group no new text. Write that member with a set of its own, licensed to replace \
             its formula, in a run before this one, and the group has none outside its range.",
            at.address,
            area.a1(),
            named(&at, *outside)
        ))
        .within(&at.part));
    }
    refuse_a_member_named_twice(&census, &at, area, &others)?;

    let edit = match splices {
        Some(splices) => PartEdit::Splice(splices),
        None => PartEdit::Sweep {
            sweeps: vec![Sweep::Cells(Cells {
                area,
                rule: Rule::Group(rule),
                counted: census.counted,
                insertions: Insertions::default(),
            })],
            splices: Vec::new(),
        },
    };
    // The master is a member, so there is always an entry to take out.
    let mut parts = vec![(at.part.clone(), edit)];
    let taken = Taken::Cells(census.formulas);
    parts.extend(uncalculated(opened, &at.address.sheet, taken)?);
    Ok(Asked {
        cleared: Some(Cleared {
            sheet: at.address.sheet.clone(),
            area,
            cells: census.counted.formulas,
            formulas: census.counted.formulas,
        }),
        at: Some(at),
        parts,
        insertions: Vec::new(),
        block: None,
        promoted: None,
    })
}

/// The formula of the master `at` names, in the part whose text is `xml`,
/// judged: refused where the cell is no shared master, where `group` is not
/// the range it carries as it spells it, where it carries no group or that
/// range does not hold it, and where the operation is not licensed to
/// replace a formula.
fn master_of(xml: &str, at: &Resolution, group: &str, licensed: bool) -> Result<Formula> {
    let document = worksheet::parsed(xml)?;
    let sheet = Worksheet::of(&document)?;
    let formula = match sheet.locate(at.address.cell)? {
        Located::Cell(node) => formula_of(node, at.address.cell)?,
        _ => None,
    };
    let master = &at.address;
    let formula = match formula {
        Some(formula) if formula.role == FormulaRole::SharedMaster => formula,
        other => {
            let holds = holding(other.as_ref());
            return Err(Error::refused(format!(
                "cell {master} {holds}, so it is no shared formula's master and has no group \
                 to give new text. Name the group at its master, the cell carrying its formula \
                 text and its range."
            )));
        }
    };
    let carried = formula.range.as_deref().unwrap_or_default();
    if group != carried {
        return Err(Error::refused(format!(
            "cell {master} carries the formula shared across {carried}, and the group named \
             is {group}. Name the group exactly as the master carries it, \"group\": \
             \"{carried}\", having read it with cells or formulas."
        )));
    }
    let unsure = match (formula.group, Area::parse(carried)) {
        (None, _) => Some("no group"),
        (_, None) => Some("a range that is no range of cells"),
        (_, Some(range)) if !range.contains(master.cell) => Some("a range that does not hold it"),
        _ => None,
    };
    if let Some(unsure) = unsure {
        return Err(Error::refused(format!(
            "cell {master} carries the formula shared across {carried} with {unsure}, so \
             xlsplice cannot tell which cells take their formula from it and gives the group \
             no new text. Write the group over its range instead, as a formula written over a \
             range, once a range clear licensed to replace formulas has taken it out."
        )));
    }
    if !licensed {
        return Err(Error::refused(format!(
            "cell {master} carries the formula shared across {carried}; pass replace_formula: \
             true in the batch to give its group new text and take each member's calc chain \
             entry with it."
        )));
    }
    Ok(formula)
}

/// What a cell that is no shared formula's master holds, `formula` or none,
/// as a write to a master refuses it in: a group write and a promotion.
pub(super) fn holding(formula: Option<&Formula>) -> String {
    match formula {
        None => "holds no formula".to_owned(),
        Some(formula) if formula.role == FormulaRole::SharedChild => format!(
            "takes its formula from shared group {}",
            formula
                .group
                .map_or_else(|| "it belongs to".to_owned(), |si| si.to_string())
        ),
        Some(formula) => format!("holds the formula '{}'", formula.text),
    }
}

/// The census of `area` taken off the tree of the part whose text is `xml`,
/// and the splices that give each member `rule`'s text: a group write to a
/// part the tree reads. Each cell the range holds goes through the sweep's
/// rule, as the first pass puts each through as it walks a part, and the
/// members of every group outside the range are found by one walk of the
/// whole sheet.
fn counted_off_the_tree(xml: &str, area: Area, rule: &GroupText) -> Result<(Census, Vec<Splice>)> {
    let document = worksheet::parsed(xml)?;
    let sheet = Worksheet::of(&document)?;
    let mut census = Census::default();
    let mut splices = Vec::new();
    for (cell, node) in sheet.held_in(area)? {
        let given = sweep::rule(node, xml, cell, &rule.written(cell))?;
        census.held(cell, &given);
        splices.extend(given.splices);
    }
    sheet.shared_members(|group, cell| census.member(area, group, cell))?;
    census.done();
    Ok((census, splices))
}

/// Refuse a batch another of whose operations names a member of the group
/// `census` counted over `area`: the write gives the member new text, and the
/// other operation asks it something else over the same snapshot (ADR-0004).
/// The first such operation in the batch is named, with the first member it
/// names.
fn refuse_a_member_named_twice(
    census: &Census,
    at: &Resolution,
    area: Area,
    others: &Others,
) -> Result<()> {
    for (index, other) in others.naming(&at.part) {
        let Some(cell) = other.overlap(area).and(census.formulas.first_in(other)) else {
            continue;
        };
        let (earlier, later) = (index.min(others.index), index.max(others.index));
        return Err(Error::usage(format!(
            "the operations at index {earlier} and {later} both name cell {}, a member of the \
             shared group the set at index {} gives new text over {}; a batch is applied to the \
             package as it was read, so one cell cannot be asked two things at once. Give each \
             cell to one operation.",
            named(at, cell),
            others.index,
            spelled(&at.address.sheet, area)
        )));
    }
    Ok(())
}

/// The cell `cell` of the sheet `at` is on, as an address.
fn named(at: &Resolution, cell: Cell) -> Address {
    Address {
        sheet: at.address.sheet.clone(),
        cell,
    }
}

/// Refuse a batch in which a range clear, a block, a formula written over a
/// range or another group write reaches into the range a group write names.
///
/// The group write sweeps its range, and so does each of those, and no two
/// sweeps of a part may hold one cell: each cell is swept once, by one rule
/// (ADR-0012). So the refusal is made on the ranges, before any part is read,
/// whether the cell they share is a member or not. A single cell's write or
/// clear is no sweep, and is refused only where it names a member, once the
/// range is counted ([`refuse_a_member_named_twice`]). `areas` is the range
/// each operation covers, a group write's being its group.
pub(super) fn refuse_a_range_reaching_in(
    operations: &[Operation],
    land_at: &[Option<Resolution>],
    areas: &[Option<Area>],
) -> Result<()> {
    let swept = |index: usize| -> Option<(&Resolution, Area, Option<Swept>)> {
        let at = land_at.get(index)?.as_ref()?;
        let area = (*areas.get(index)?)?;
        Some((at, area, Swept::by(operations.get(index)?)))
    };
    for later in 0..operations.len() {
        let Some((one, one_area, one_swept)) = swept(later) else {
            continue;
        };
        for earlier in 0..later {
            let Some((other, other_area, other_swept)) = swept(earlier) else {
                continue;
            };
            let ((group, group_at, group_area), (reaching, reaching_area)) =
                match (other_swept, one_swept) {
                    (None, swept) => ((earlier, other, other_area), (swept, one_area)),
                    (swept, None) => ((later, one, one_area), (swept, other_area)),
                    _ => continue,
                };
            let Some(cell) = (other.part == one.part)
                .then(|| one_area.overlap(other_area))
                .flatten()
            else {
                continue;
            };
            let what = match reaching {
                Some(swept) => format!(
                    "{} {}",
                    swept.what(),
                    spelled(&group_at.address.sheet, reaching_area.top_left_first())
                ),
                None => format!(
                    "the group write over {}",
                    spelled(&group_at.address.sheet, reaching_area)
                ),
            };
            return Err(Error::usage(format!(
                "the operations at index {earlier} and {later} both name cell {}: {what} \
                 reaches into {}, the range of the shared group the set at index {group} gives \
                 new text. A group write sweeps its whole range, so no range clear, block, \
                 formula written over a range or other group write may reach into it; write a \
                 cell of it that is no member with a set or clear of its own.",
                named(group_at, cell),
                spelled(&group_at.address.sheet, group_area)
            )));
        }
    }
    Ok(())
}
