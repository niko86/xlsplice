//! What a sweep of a range comes to: the census of the range, and the edits
//! that carry the sweep out.
//!
//! A range clear, a block, a formula written over a range and a group write
//! differ in the [`Rule`] each cell is put through and in what each refuses.
//! They do not differ in how the range is counted or in how it is edited, so
//! that is here, once. Where the first of ADR-0012's two passes walked the
//! part, the census is the one the walk took and the edit is a _sweep_; where
//! the tree reads the part, the same census is taken off the tree and the edit
//! is a splice a cell, worked out by the same rule. A caller judges
//! [`Count::census`] in between, so the two paths refuse alike and count
//! alike, and does not see which of them it is on.

use std::io::{Read, Seek};

use roxmltree::Document;

use super::{Opened, PartEdit, formula_over, uncalculated};
use crate::calc_chain::Taken;
use crate::error::{Error, Result};
use crate::reference::Area;
use crate::splice::Splice;
use crate::sweep::{self, Cells, Census, Counted, Insertions, Rows, Rule, Sweep};
use crate::target::Resolution;
use crate::worksheet::{self, Located, NewCell, Worksheet};

/// A range counted, and nothing refused or edited yet.
pub(super) struct Count {
    /// What the range holds and what the rule does to it, to be judged.
    pub census: Census,
    area: Area,
    how: How,
}

/// How the part is written.
enum How {
    /// By this rule as the part streams past.
    Swept(Rule),
    /// By the tree, with these splices and these cells to put in.
    Spliced(OffTheTree),
}

/// What a rule comes to on a part the tree reads: the splices that write
/// every cell of the range the sheet holds, and the cells it gives values
/// that the sheet does not hold, which the batch puts in together with every
/// other operation's.
#[derive(Default)]
struct OffTheTree {
    splices: Vec<Splice>,
    insertions: Vec<NewCell>,
}

/// What a sweep comes to once it is judged: what it counted of the range,
/// and its edits.
pub(super) struct Landed {
    /// What the range held, and what the rule did to it.
    pub counted: Counted,
    /// The edits, named by the part each lands in: the sheet, and the calc
    /// chain where formulas were taken out.
    pub parts: Vec<(String, PartEdit)>,
    /// The cells to put in, where the tree reads the part, which the batch
    /// puts in with every other operation's ([`super::Asked::insertions`]).
    pub insertions: Vec<NewCell>,
}

/// Count `rule` over the range `area` of the sheet `at` is on, and answer
/// what `read` makes of the part besides, which is whatever else the caller's
/// refusals ask about.
///
/// `read` is handed the part parsed, and its text: the skeleton where the
/// first pass walked the part, and the whole part, in the parse the count is
/// taken off, where the tree reads it.
///
/// A formula written over a range is given its group here, since it is one
/// above the highest the sheet holds ([`formula_over::given_its_group`]).
pub(super) fn counted<R: Read + Seek, T>(
    opened: &mut Opened<R>,
    at: &Resolution,
    area: Area,
    rule: Rule,
    read: impl FnOnce(&Document, &str) -> Result<T>,
) -> Result<(Count, T)> {
    if let Some(census) = opened.census(&at.part, area) {
        let facts = opened.read_part(&at.part, |xml| {
            let document = worksheet::parsed(xml)?;
            Worksheet::of(&document)?;
            read(&document, xml)
        })?;
        let rule = formula_over::given_its_group(rule, at, opened, |_| Ok(census.highest_group))?;
        let census = match &rule {
            Rule::Group(text) => match text.group {
                Some(group) => census.of_group(group),
                None => return Err(no_group()),
            },
            Rule::Clear | Rule::Block(_) | Rule::Formula(_) => census,
        };
        let how = How::Swept(rule);
        return Ok((Count { census, area, how }, facts));
    }
    let rule = formula_over::given_its_group(rule, at, opened, |opened| {
        opened.read_part(&at.part, highest_group)
    })?;
    let rows = rule.rows(area)?;
    let (census, tree, facts) = opened.read_part(&at.part, |xml| {
        let document = worksheet::parsed(xml)?;
        let (census, tree) = off_the_tree(&document, xml, area, &rule, rows)?;
        Ok((census, tree, read(&document, xml)?))
    })?;
    let how = How::Spliced(tree);
    Ok((Count { census, area, how }, facts))
}

/// A group write is counted once its master has said which group it is.
fn no_group() -> Error {
    Error::internal("a group write was counted before its group was known".to_owned())
}

/// The highest shared group any cell of the part whose text is `xml`
/// carries, or `None` where none carries one.
fn highest_group(xml: &str) -> Result<Option<u32>> {
    let document = worksheet::parsed(xml)?;
    let mut highest = None;
    Worksheet::of(&document)?.shared_members(|group, _| highest = highest.max(Some(group)))?;
    Ok(highest)
}

impl Count {
    /// The edits that carry the sweep out, the range having been judged, and
    /// take every formula it takes out from the calc chain. `insertions` is
    /// what the second pass puts cells and rows in with: nothing, for a rule
    /// that puts none in.
    pub(super) fn landed<R: Read + Seek>(
        self,
        at: &Resolution,
        insertions: Insertions,
        opened: &mut Opened<R>,
    ) -> Result<Landed> {
        let Count { census, area, how } = self;
        let counted = census.counted;
        let (edit, put_in) = match how {
            How::Spliced(tree) => (PartEdit::Splice(tree.splices), tree.insertions),
            How::Swept(rule) => {
                let sweeps = vec![Sweep::Cells(Cells {
                    area,
                    rule,
                    counted,
                    insertions,
                })];
                let splices = Vec::new();
                (PartEdit::Sweep { sweeps, splices }, Vec::new())
            }
        };
        let mut parts = vec![(at.part.clone(), edit)];
        if counted.formulas > 0 {
            let taken = Taken::Cells(census.formulas);
            parts.extend(uncalculated(opened, &at.address.sheet, taken)?);
        }
        Ok(Landed {
            counted,
            parts,
            insertions: put_in,
        })
    }
}

/// The census of `rule` over `area`, taken off the tree `document` of the
/// part whose text is `xml`, and what the rule comes to on it.
///
/// Each cell the range holds goes through the sweep's rule, the function the
/// first pass puts each through as it walks a part. Where the rule gives
/// values by the row, `rows` is opened on them and read a row at a time, as
/// the first pass reads them, and each cell given a value that its row does
/// not hold is put in as a single cell's write puts it in, by the same
/// functions. A group's members are every cell carrying its `si`, found by
/// one walk of the whole sheet, made only when the range holds a master; the
/// range a master carries is never read.
fn off_the_tree(
    document: &Document,
    xml: &str,
    area: Area,
    rule: &Rule,
    mut rows: Option<Rows>,
) -> Result<(Census, OffTheTree)> {
    let sheet = Worksheet::of(document)?;
    let mut census = Census::default();
    let mut tree = OffTheTree::default();
    let mut held = sheet.held_in(area)?;
    match &mut rows {
        None => {
            for (cell, node) in held {
                let ruled = sweep::rule(node, xml, cell, &rule.written(&None, cell)?)?;
                census.held(cell, &ruled);
                tree.splices.extend(ruled.splices);
            }
        }
        Some(rows) => {
            held.sort_by_key(|(cell, _)| (cell.row(), cell.column()));
            let mut held = held.into_iter().peekable();
            for row in area.anchor().row()..=area.far_corner().row() {
                rows.to(row, |_, _| {})?;
                let mut columns = Vec::new();
                while let Some((cell, node)) = held.next_if(|(cell, _)| cell.row() == row) {
                    let ruled = sweep::rule(node, xml, cell, &rows.written(cell)?)?;
                    census.held(cell, &ruled);
                    tree.splices.extend(ruled.splices);
                    columns.push(cell);
                }
                let missing = rows.missing(row, |cell| columns.contains(&cell))?;
                let Some((first, _)) = missing.first() else {
                    continue;
                };
                for (cell, _) in &missing {
                    census.inserted(*cell);
                }
                let into = match sheet.locate(*first)? {
                    Located::InRow(node) => Some(node),
                    Located::InSheetData(_) => None,
                    // Refused, as a single cell's write into it is.
                    Located::Nowhere => continue,
                    Located::Cell(_) => {
                        return Err(Error::internal(format!(
                            "{first} was found missing from its row, and the row holds it"
                        )));
                    }
                };
                for (cell, written) in missing {
                    let column = sheet.column_style(cell.column());
                    tree.insertions.push(NewCell {
                        at: cell,
                        style: worksheet::style_of_an_absent_cell(into, column),
                        written,
                    });
                }
            }
        }
    }
    if !census.masters.is_empty() {
        sheet.shared_members(|group, cell| census.member(area, group, cell))?;
    }
    census.done();
    Ok((census, tree))
}
