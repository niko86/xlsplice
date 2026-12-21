//! A _promotion_: a `set` at a _shared formula_'s master with `promote`,
//! which writes the master as any cell is written and hands its group to the
//! first _member_ in part order that no operation of the batch names (#156,
//! ADR-0014).
//!
//! That member's formula element gets the old master's text moved from the
//! old master's cell to its own ([`r1c1::shifted`]), keeps `t="shared"` and
//! the group's `si`, and takes as its `ref` the box of the members no
//! operation names. A group left with one member makes it a plain formula,
//! as ADR-0013 writes a range of one cell. Every other attribute it carries,
//! its cached value and its calc chain entry stay, because Excel reads its
//! formula as unchanged; the target loses both, as any formula write does.
//! Where every other member is named, nothing is promoted, and the write is
//! a formula replace (#157).
//!
//! Which member that is, and the box, are counted over the whole part by
//! [`worksheet::Members`], by the first pass where the part is written in two
//! passes, which also keeps the member's row ([`crate::two_passes`]), and off
//! the tree where the tree reads the part. The cells the batch names are
//! [`super::Named`]'s, the one set ADR-0004's refusals and a group write ask.

use std::path::PathBuf;

use roxmltree::Node;

use crate::error::{Error, Result};
use crate::r1c1;
use crate::reference::{Area, Cell};
use crate::splice::{Element, Splice};
use crate::target::Resolution;
use crate::worksheet::{Left, Located, Worksheet};
use crate::xml::{children, escape};

/// Refuse a `set` asking to promote that no promotion can be, whatever the
/// package holds: one naming a range or a CSV file, which writes more than
/// one cell, or a group, which gives the whole group new text instead.
pub(super) fn asked(
    range: &Option<String>,
    group: &Option<String>,
    csv: &Option<PathBuf>,
) -> Result<()> {
    if group.is_some() {
        return Err(Error::usage(
            "a set with \"promote\" writes its master and hands the group to another member, \
             and one with \"group\" gives the whole group new text: give one of the two."
                .to_owned(),
        ));
    }
    if range.is_some() || csv.is_some() {
        return Err(Error::usage(
            "a set with \"promote\" writes the one cell its \"target\" names, a shared \
             formula's master, and takes no \"range\" or \"csv\"."
                .to_owned(),
        ));
    }
    Ok(())
}

/// A write to the master of shared `group`, whose text is `text` and whose
/// range is `range` as it spells it, and the members of the group that no
/// operation names, where there are any.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Promoting {
    pub group: u32,
    pub text: String,
    pub range: Option<String>,
    pub left: Option<Left>,
}

/// What a promotion came to, for the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Promoted {
    /// The member became the master over the range.
    Shared { cell: Cell, range: Area },
    /// The one member left became a plain formula.
    Plain { cell: Cell },
    /// No member was left to promote, so none was.
    Nothing,
}

/// The splices that promote the member `promoting` leaves, in the part
/// whose text is `xml` and whose cells are `sheet`, from the master `at`
/// names, and what that came to. Refused, writing nothing, where the
/// master's text cannot be moved to the member, saying what it holds.
pub(super) fn promoted(
    sheet: &Worksheet,
    xml: &str,
    at: &Resolution,
    promoting: Promoting,
) -> Result<(Vec<Splice>, Promoted)> {
    let Some(left) = promoting.left else {
        return Ok((Vec::new(), Promoted::Nothing));
    };
    let (master, member) = (at.address.cell, left.first);
    let text = r1c1::shifted(&promoting.text, master, member).map_err(|why| {
        Error::refused(format!(
            "cell {} carries the formula shared across {}, and its text holds {why}, so it is \
             not moved to {member} to promote that member, and nothing is written. To write the \
             cell, take its group out whole with a range clear over the group's range, licensed \
             to replace formulas.",
            at.address,
            promoting.range.as_deref().unwrap_or("its group"),
        ))
    })?;
    let Located::Cell(node) = sheet.locate(member)? else {
        return Err(Error::internal(format!(
            "the member {member} of shared group {} to promote is not in the part read",
            promoting.group
        )));
    };
    let alone = left.across.anchor() == left.across.far_corner();
    let splices = formula_splices(node, xml, &text, (!alone).then_some(left.across))?;
    Ok((
        splices,
        match alone {
            true => Promoted::Plain { cell: member },
            false => Promoted::Shared {
                cell: member,
                range: left.across,
            },
        },
    ))
}

/// The splices that make the formula element of the cell element `node`
/// carry `text`: as the master over `range`, keeping `t` and `si`, or where
/// there is none, as a plain formula with neither. Every other attribute
/// stays as the part spells it.
fn formula_splices(node: Node, xml: &str, text: &str, range: Option<Area>) -> Result<Vec<Splice>> {
    let formula = children(node, "f")
        .next()
        .ok_or_else(|| Error::internal("a member of a shared formula holds none".to_owned()))?;
    let element = Element::of(formula, xml)?;
    let mut splices = Vec::new();
    match range {
        Some(range) => splices.extend(element.attribute_splice("ref", Some(&range.a1()), &["t"])),
        None => {
            for name in ["t", "ref", "si"] {
                splices.extend(element.attribute_splice(name, None, &[]));
            }
        }
    }
    splices.push(element.content_splice(&escape(text)));
    Ok(splices)
}
