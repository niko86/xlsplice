//! A _block_: a rectangle of values read from a CSV file, written by one
//! `set` into the range whose top-left cell its target names.
//!
//! What a block does is defined by what a write of one cell does, so nothing
//! here decides anything about a cell. Each field is the single-cell `set` of
//! its cell under the block's write type, and an empty field, quoted or not,
//! is the single-cell clear of it; a row shorter than the widest is read as
//! padded with empty fields. Each cell the sheet holds inside the range is
//! put through the sweep's rule ([`crate::sweep::rule`]) with its field's
//! value, and keeps its element and its style. Where the part is written in
//! two passes the block is a _sweep_ whose rule takes each cell's value from
//! the file at its place, the file read a row at a time beside the part's
//! rows in both passes and never held whole (ADR-0012); where the tree reads
//! the part it is a splice a cell, worked out by the same rule.
//!
//! A formula under a block is held to the range clear's rules, by the range
//! clear's own judgement ([`super::range::judged`]): refused without the
//! licence, and with it taken out whole or refused as a _cut_. A block is
//! also refused where it would break the shape of the sheet, which no flag
//! licenses: over only part of a _merged area_, which it writes whole or not
//! at all, and over any cell of a table's header row, which names the
//! table's columns, though it may write the table's body ([`crate::tables`]).
//! Each is read off what the first pass kept of the part, the worksheet
//! envelope holding both the merged areas and the table parts, so every
//! refusal is still made before anything is written (ADR-0012).
//!
//! A field giving a value to a cell the sheet does not hold puts the cell in,
//! and the row it sits in where the sheet does not hold that either: an
//! _insertion_, put where a single `set` of the cell would put it and styled
//! as it would style it, by the same functions. An empty field over one puts
//! nothing in, as a clear of an absent cell does not. In the two passes the
//! first counts every insertion as the rows pass and the second writes each
//! as it passes the place it goes, so the rows a block puts in are never held
//! ([`crate::two_passes`]); on the tree each is a splice, and the cells of a
//! row the part does not hold go to the batch, which puts the row in once
//! with any other operation's cells in it.
//!
//! The file is read three times: once before any part is, for the range it
//! covers and to read every field under the write type, so that the batch can
//! hold the range up against its other operations and a field the type cannot
//! read refuses the block before anything else does; then once in each pass.
//! A block sets nothing on the workbook: full calculation on load comes from
//! a `calc` in the same batch.

use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use roxmltree::Document;

use super::range::{Swept, judged, spelled};
use super::{Asked, Opened, PartEdit, WriteType, nowhere_to_put, uncalculated};
use crate::array_formulas::ArrayFormulas;
use crate::calc_chain::Taken;
use crate::csv::Records;
use crate::error::{Error, Result};
use crate::reference::{Address, Area, Cell, MAX_COLUMN, MAX_ROW};
use crate::splice::{Element, Splice};
use crate::sweep::{self, Cells, Census, Counted, Fields, Insertions, Rows, Rule, Sweep};
use crate::tables::{self, Table};
use crate::target::Resolution;
use crate::workbook::DateSystem;
use crate::worksheet::{self, Located, NewCell, Worksheet};

/// What a block came to, for its report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The sheet, in the package's own spelling.
    pub sheet: String,
    /// The range the block covers, top-left first.
    pub area: Area,
    /// How many cells it wrote a value into that did not already hold it.
    pub written: usize,
    /// How many cells an empty field emptied that held something.
    pub cleared: usize,
    /// How many cells it put in, each a cell the sheet did not hold that it
    /// gave a value.
    pub inserted: usize,
    /// How many formulas it took out, each with its calc chain entry.
    pub formulas: usize,
}

impl Block {
    /// The range quoted as a reference, `Sheet!A1:B2`, the way a single
    /// cell's address is.
    pub fn address(&self) -> String {
        spelled(&self.sheet, self.area)
    }

    /// How many cells it changed: written, cleared and inserted.
    pub fn cells(&self) -> usize {
        self.written + self.cleared + self.inserted
    }
}

/// Refuse a `set` that does not give exactly one of a value and a file, one
/// giving a value under `auto`, which is for a block alone, and one giving a
/// file under `formula`, which is written into one cell or over a range,
/// never from a file.
pub(super) fn asked_once(
    write_type: WriteType,
    value: &Option<String>,
    csv: &Option<PathBuf>,
) -> Result<()> {
    match (value, csv) {
        (Some(_), None) if write_type == WriteType::Auto => Err(auto_alone()),
        (None, Some(_)) if write_type == WriteType::Formula => Err(Error::usage(
            "a block's fields are values, and write type formula is not one: give the block \
             number, text, bool, date or auto. To write one formula over a range, name the \
             range in place of the target: as TARGET on the command line, or with \"range\" \
             in a batch."
                .to_owned(),
        )),
        (Some(_), None) | (None, Some(_)) => Ok(()),
        _ => Err(Error::usage(
            "a set names what it writes with a value, or with a CSV file of values, \
             --csv on the command line and \"csv\" in a batch: one of the two, and not both."
                .to_owned(),
        )),
    }
}

/// The refusal of `auto` for a single value.
fn auto_alone() -> Error {
    Error::usage(
        "write type auto is for a block alone, whose fields are not all of one type: give \
         --csv, or \"csv\" in a batch, or name the type the value is."
            .to_owned(),
    )
}

/// The block's file `csv`, its fields read under `write_type` against the
/// workbook's `dates`.
pub(super) fn fields(csv: &Path, write_type: WriteType, dates: DateSystem) -> Fields {
    Fields {
        csv: csv.to_owned(),
        write_type,
        dates,
    }
}

/// The range a block of the file `fields` names covers from the top-left
/// cell `at`, read off the file before any part is read: as wide as its
/// widest row and as tall as its rows.
///
/// Every field is read under the write type on the way, so a field the type
/// cannot read refuses the block here, naming its row and column in the file
/// and the cell it was bound for; so does a file holding no rows, one that is
/// not CSV, and one reaching past the last column or the last row of the
/// sheet. Each is the caller's mistake whatever the package holds, and a
/// usage error.
pub(super) fn shaped(fields: &Fields, at: &Resolution) -> Result<Area> {
    let anchor = at.address.cell;
    let named = |cell: Cell| Address {
        sheet: at.address.sheet.clone(),
        cell,
    };
    let mut records = Records::open(&fields.csv)?;
    let mut far = anchor;
    while let Some(record) = records.next_record()? {
        let row = records.row();
        let bound = u64::from(anchor.row()) + row - 1;
        let reach = u64::from(anchor.column()) + record.len() as u64 - 1;
        let past = match (bound > u64::from(MAX_ROW), reach > u64::from(MAX_COLUMN)) {
            (true, _) => Some(format!(
                "it is bound for row {bound} of the sheet, past the last, {MAX_ROW}"
            )),
            (_, true) => Some(format!(
                "its {} fields reach past the last column, XFD",
                record.len()
            )),
            _ => None,
        };
        if let Some(past) = past {
            return Err(Error::usage(format!(
                "row {row} of the CSV file {} does not fit a block whose top-left cell is \
                 {}: {past}. Start the block further up or further left, or give it fewer \
                 rows or fields.",
                records.name(),
                named(anchor)
            )));
        }
        // Both are within the sheet: the rows and the fields were held to it.
        let bound = bound as u32;
        for (column, field) in (anchor.column()..).zip(&record) {
            let cell = Cell::new(column, bound).ok_or_else(|| {
                Error::internal(format!("column {column} of row {bound} is not in a sheet"))
            })?;
            fields.written(field).map_err(|err| {
                Error::usage(format!(
                    "the field at row {row}, column {} of the CSV file {}, bound for {}, \
                     cannot be read: {}",
                    column - anchor.column() + 1,
                    records.name(),
                    named(cell),
                    err.message()
                ))
            })?;
        }
        far = Cell::new(far.column().max(reach as u32), bound).unwrap_or(far);
    }
    if records.row() == 0 {
        return Err(Error::usage(format!(
            "the CSV file {} holds no rows: a block is at least one field. Give a file \
             holding the block's values, a row of the file to a row of the sheet.",
            records.name()
        )));
    }
    Ok(Area::spanning(anchor, far))
}

/// The edits that write the block of the file `fields` names over the range
/// `area`, whose top-left cell is `at`, put in the cells and rows it gives
/// values that the sheet does not hold, and take the formulas it replaces out
/// of the calc chain.
///
/// Where the first pass walked the part, the block is a sweep, and what it
/// needs of the sheet is the census the walk took of it (ADR-0012), with what
/// the second pass needs to put cells in ([`Insertions`]); where the tree reads
/// the part, the same census is taken off the tree, and the block is a splice
/// a cell, the cells the part does not hold handed to the batch to put in
/// with every other operation's ([`Asked::insertions`]). Either way
/// the census is judged here, by the one function, so the two paths refuse
/// alike and count alike.
pub(super) fn written<R: Read + Seek>(
    fields: Fields,
    at: Option<Resolution>,
    area: Option<Area>,
    licensed: bool,
    opened: &mut Opened<R>,
) -> Result<Asked> {
    let (Some(at), Some(area)) = (at, area) else {
        return Err(Error::internal(
            "a block names a range of cells, and this one was handed none".to_owned(),
        ));
    };
    let landed = landed(&at, area, licensed, Swept::Block, opened, |_, _| {
        Ok(Rule::Block(fields))
    })?;
    let counted = landed.counted;
    Ok(Asked {
        promoted: None,
        block: Some(Block {
            sheet: at.address.sheet.clone(),
            area,
            written: counted.values,
            cleared: counted.cells - counted.values,
            inserted: counted.inserted,
            formulas: counted.formulas,
        }),
        at: Some(at),
        parts: landed.parts,
        insertions: landed.insertions,
        cleared: None,
    })
}

/// What a sweep giving values to the cells of a range comes to: what it
/// counted of the range, and its edits.
pub(super) struct Landed {
    /// What the range held, and what the rule did to it.
    pub counted: Counted,
    /// The edits, named by the part each lands in: the sheet, and the calc
    /// chain where formulas were replaced.
    pub parts: Vec<(String, PartEdit)>,
    /// The cells to put in, where the tree reads the part, which the batch
    /// puts in with every other operation's ([`Asked::insertions`]).
    pub insertions: Vec<NewCell>,
}

/// The edits a sweep giving values over the range `area`, whose top-left
/// cell is `at`, comes to: a block, or a formula written over a range,
/// which `swept` says, for the words its refusals are made in. Each cell the
/// sheet holds is put through the sweep's rule, each cell it gives a value
/// that the sheet does not hold is put in, and the formulas it replaces go
/// out of the calc chain.
///
/// `rule` is asked for the rule once the highest shared group the sheet holds
/// is known, which is what a formula written over a range takes its group
/// above, with the package. Where the first pass walked the part, the rule
/// is a sweep's, and what it needs of the sheet is the census the walk took
/// of it (ADR-0012), with what the second pass needs to put cells in
/// ([`Insertions`]); where the tree reads the part, the same census is taken
/// off the tree with the rule's values, and the edit is a splice a cell, the
/// cells the part does not hold handed to the batch to put in with every
/// other operation's ([`Asked::insertions`]). Either way the census is judged
/// here, by the one function, so the two paths refuse alike and count alike.
pub(super) fn landed<R: Read + Seek>(
    at: &Resolution,
    area: Area,
    licensed: bool,
    swept: Swept,
    opened: &mut Opened<R>,
    rule: impl FnOnce(Option<u32>, &mut Opened<R>) -> Result<Rule>,
) -> Result<Landed> {
    let sheet = at.address.sheet.as_str();
    let (census, shape, tree, rule) = match opened.census(&at.part, area) {
        Some(census) => {
            let shape = opened.read_part(&at.part, |xml| {
                Shape::of(&worksheet::parsed(xml)?, xml, area, sheet)
            })?;
            let rule = rule(census.highest_group, opened)?;
            (census, shape, None, Some(rule))
        }
        None => {
            // Only a formula written over a range takes a group, so a
            // block's part is not read for one.
            let highest = match swept {
                Swept::Formula => opened.read_part(&at.part, highest_group)?,
                Swept::Block | Swept::Range => None,
            };
            let rows = rule(highest, opened)?
                .rows(area)?
                .ok_or_else(|| Error::internal("a sweep giving values gives none".to_owned()))?;
            let (census, shape, tree) =
                opened.read_part(&at.part, |xml| counted_off_the_tree(xml, area, rows, sheet))?;
            (census, shape, Some(tree), None)
        }
    };
    let tables = match shape.table_parts.is_empty() {
        true => Vec::new(),
        false => tables::read(opened.package(), &at.part, &shape.table_parts)?,
    };
    refused(&census, &shape, &tables, at, area, licensed, swept)
        .map_err(|err| err.within(&at.part))?;

    let (edit, insertions) = match (tree, rule) {
        (Some(tree), _) => (PartEdit::Splice(tree.splices), tree.insertions),
        (None, Some(rule)) => (
            PartEdit::Sweep {
                sweeps: vec![Sweep::Cells(Cells {
                    area,
                    rule,
                    counted: census.counted,
                    insertions: shape.insertions,
                })],
                splices: Vec::new(),
            },
            Vec::new(),
        ),
        (None, None) => {
            return Err(Error::internal(
                "a sweep was counted by neither pass nor the tree".to_owned(),
            ));
        }
    };
    let mut parts = vec![(at.part.clone(), edit)];
    if census.counted.formulas > 0 {
        let taken = Taken::Cells(census.formulas);
        parts.extend(uncalculated(opened, &at.address.sheet, taken)?);
    }
    Ok(Landed {
        counted: census.counted,
        parts,
        insertions,
    })
}

/// The highest shared group any cell of the part whose text is `xml`
/// carries, or `None` where none carries one.
fn highest_group(xml: &str) -> Result<Option<u32>> {
    let document = worksheet::parsed(xml)?;
    let mut highest = None;
    Worksheet::of(&document)?.shared_members(|group, _| highest = highest.max(Some(group)))?;
    Ok(highest)
}

/// What a block asks of its sheet besides its census: the array formulas and
/// data tables the part holds, its merged areas and the relationship ids of
/// its tables, which its guards ask about, whether the part has sheet data
/// to put a cell into, and what a cell or row put in is written with.
struct Shape {
    arrays: ArrayFormulas,
    merged: Vec<Area>,
    table_parts: Vec<String>,
    sheet_data: bool,
    insertions: Insertions,
}

impl Shape {
    /// The shape of the part whose text is `xml`, parsed as `document`, for
    /// a block over `area` of the sheet called `sheet_name`.
    fn of(document: &Document, xml: &str, area: Area, sheet_name: &str) -> Result<Self> {
        let sheet = Worksheet::of(document)?;
        let prefix = match sheet.sheet_data() {
            Some(data) => Element::of(data, xml)?.prefix().to_owned(),
            None => String::new(),
        };
        let area = area.top_left_first();
        Ok(Shape {
            arrays: ArrayFormulas::of(document),
            merged: worksheet::merged_areas(document, sheet_name)?,
            table_parts: tables::declared(document)?,
            sheet_data: sheet.sheet_data().is_some(),
            insertions: Insertions {
                prefix,
                columns: (area.anchor().column()..=area.far_corner().column())
                    .map(|column| sheet.column_style(column))
                    .collect(),
            },
        })
    }
}

/// Every refusal of the block over `area` that the sheet decides, made on
/// what the first pass counted of it (or the tree did), before anything is
/// written. First what no flag licenses and the block's range alone decides:
/// a merged area it covers only part of, the first the part declares, and
/// then a header row of one of `tables`, the first the part declares; then
/// the range clear's, for the formulas it meets; and then a cell it gives a
/// value in a sheet with no sheet data to put it in, as a single cell's write
/// of it is refused. The one home of a block's own refusals of its range.
///
/// A table's totals row is not asked about: it is not the header, and a
/// block over it is written as one over the body is.
fn refused(
    census: &Census,
    shape: &Shape,
    tables: &[Table],
    at: &Resolution,
    area: Area,
    licensed: bool,
    swept: Swept,
) -> Result<()> {
    let sheet = &at.address.sheet;
    let (noun, what) = (swept.noun(), swept.what());
    let block = spelled(sheet, area.top_left_first());
    let cut = shape.merged.iter().find(|merged| {
        area.overlap(**merged).is_some()
            && !(area.contains(merged.anchor()) && area.contains(merged.far_corner()))
    });
    if let Some(merged) = cut {
        return Err(Error::refused(format!(
            "{noun} {block} covers only part of the merged area {}: {what} writes a merged \
             area whole or leaves it alone. Take all of it into the {noun}, or none of it.",
            spelled(sheet, merged.top_left_first())
        )));
    }
    let over = tables.iter().find_map(|table| {
        let header = table.header()?;
        area.overlap(header).map(|_| (table, header))
    });
    if let Some((table, header)) = over {
        return Err(Error::refused(format!(
            "{noun} {block} is over the header row of the table {}, {}: {what} may write a \
             table's body, but not the header naming its columns. Start the {noun} below row \
             {}, or keep it out of the table.",
            table.name,
            spelled(sheet, table.area.top_left_first()),
            header.far_corner().row()
        )));
    }
    judged(census, &shape.arrays, at, area, licensed, swept)?;
    match census.missing {
        Some(missing) if !shape.sheet_data => Err(nowhere_to_put(&Address {
            sheet: at.address.sheet.clone(),
            cell: missing,
        })),
        _ => Ok(()),
    }
}

/// What a block comes to on a part the tree reads: the splices that write
/// every cell of it the sheet holds, and the cells it gives values that the
/// sheet does not hold, which the batch puts in, into their rows or with
/// them, together with every other operation's.
struct OffTheTree {
    splices: Vec<Splice>,
    insertions: Vec<NewCell>,
}

/// The census of the block over `area` of the sheet called `sheet_name`,
/// taken off the tree of the part whose text is `xml`, the shape of the part,
/// and what the block comes to on it: a block on a part the tree reads.
///
/// The file is read a row at a time, as the first pass reads it, and each
/// row's cells are put through the sweep's rule with their fields. Each cell
/// it gives a value that the row does not hold is put in as a single cell's
/// write puts it in, by the same functions.
fn counted_off_the_tree(
    xml: &str,
    area: Area,
    mut rows: Rows,
    sheet_name: &str,
) -> Result<(Census, Shape, OffTheTree)> {
    let document = worksheet::parsed(xml)?;
    let sheet = Worksheet::of(&document)?;
    let mut held = sheet.held_in(area)?;
    held.sort_by_key(|(cell, _)| (cell.row(), cell.column()));
    let mut census = Census::default();
    let mut tree = OffTheTree {
        splices: Vec::new(),
        insertions: Vec::new(),
    };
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
        let cells: Vec<NewCell> = missing
            .into_iter()
            .map(|(cell, written)| NewCell {
                at: cell,
                style: worksheet::style_of_an_absent_cell(into, sheet.column_style(cell.column())),
                written,
            })
            .collect();
        tree.insertions.extend(cells);
    }
    if !census.masters.is_empty() {
        sheet.shared_members(|group, cell| census.member(area, group, cell))?;
    }
    census.done();
    let shape = Shape::of(&document, xml, area, sheet_name)?;
    Ok((census, shape, tree))
}
