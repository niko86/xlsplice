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
//! licence, and with it taken out whole or refused as a _cut_. A block reading
//! a value into a cell the sheet does not hold is refused for now, naming the
//! first; an empty field over one asks nothing of it, as a clear of an absent
//! cell does not.
//!
//! The file is read three times: once before any part is, for the range it
//! covers and to read every field under the write type, so that the batch can
//! hold the range up against its other operations and a field the type cannot
//! read refuses the block before anything else does; then once in each pass.
//! A block sets nothing on the workbook: full calculation on load comes from
//! a `calc` in the same batch.

use std::io::{Read, Seek};
use std::path::PathBuf;

use super::range::{Swept, judged};
use super::{Asked, Opened, PartEdit, WriteType, uncalculated};
use crate::array_formulas::ArrayFormulas;
use crate::calc_chain::Taken;
use crate::csv::Records;
use crate::error::{Error, Result};
use crate::reference::{Address, Area, Cell, MAX_COLUMN, MAX_ROW, quote_sheet_name};
use crate::splice::Splice;
use crate::sweep::{self, Cells, Census, Fields, Rule, Sweep};
use crate::target::Resolution;
use crate::workbook::DateSystem;
use crate::worksheet::{self, Worksheet};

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
    /// How many cells it put in. None yet: a block reaching a cell the
    /// sheet does not hold is refused.
    pub inserted: usize,
    /// How many formulas it took out, each with its calc chain entry.
    pub formulas: usize,
}

impl Block {
    /// The range quoted as a reference, `Sheet!A1:B2`, the way a single
    /// cell's address is.
    pub fn address(&self) -> String {
        format!("{}!{}", quote_sheet_name(&self.sheet), self.area.a1())
    }

    /// How many cells it changed: written, cleared and inserted.
    pub fn cells(&self) -> usize {
        self.written + self.cleared + self.inserted
    }
}

/// Refuse a `set` that does not give exactly one of a value and a file, and
/// one giving a value under `auto`, which is for a block alone.
pub(super) fn asked_once(
    write_type: WriteType,
    value: &Option<String>,
    csv: &Option<String>,
) -> Result<()> {
    match (value, csv) {
        (Some(_), None) if write_type == WriteType::Auto => Err(auto_alone()),
        (Some(_), None) | (None, Some(_)) => Ok(()),
        _ => Err(Error::usage(
            "a set names what it writes with a value, or with a CSV file of values, \
             --csv on the command line and \"csv\" in a batch: one of the two, and not both."
                .to_owned(),
        )),
    }
}

/// The refusal of `auto` anywhere but a block.
pub(super) fn auto_alone() -> Error {
    Error::usage(
        "write type auto is for a block alone, whose fields are not all of one type: give \
         --csv, or \"csv\" in a batch, or name the type the value is."
            .to_owned(),
    )
}

/// The block's file `csv`, its fields read under `write_type` against the
/// workbook's `dates`.
pub(super) fn fields(csv: &str, write_type: WriteType, dates: DateSystem) -> Fields {
    Fields {
        csv: PathBuf::from(csv),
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
        // Both are on the grid: the rows and the fields were held to it.
        let bound = bound as u32;
        for (column, field) in (anchor.column()..).zip(&record) {
            let cell = Cell::new(column, bound).ok_or_else(|| {
                Error::internal(format!("column {column} of row {bound} is not on the grid"))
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
/// `area`, whose top-left cell is `at`, and take the formulas it replaces out
/// of the calc chain.
///
/// Where the first pass walked the part, the block is a sweep, and what it
/// needs of the sheet is the census the walk took of it (ADR-0012); where the
/// tree reads the part, the same census is taken off the tree, and the block
/// is a splice a cell. Either way the census is judged here, by the one
/// function, so the two paths refuse alike and count alike.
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
                opened.read_part(&at.part, |xml| counted_off_the_tree(xml, area, &fields))?;
            (census, arrays, Some(splices))
        }
    };
    refused(&census, &arrays, &at, area, licensed).map_err(|err| err.within(&at.part))?;

    let edit = match splices {
        Some(splices) => PartEdit::Splice(splices),
        None => PartEdit::Sweep {
            sweeps: vec![Sweep::Cells(Cells {
                area,
                rule: Rule::Block(fields),
                counted: census.counted,
            })],
            splices: Vec::new(),
        },
    };
    let mut parts = vec![(at.part.clone(), edit)];
    if census.counted.formulas > 0 {
        let taken = Taken::Cells(census.formulas);
        parts.extend(uncalculated(opened, &at.address.sheet, taken)?);
    }
    let counted = census.counted;
    Ok(Asked {
        block: Some(Block {
            sheet: at.address.sheet.clone(),
            area,
            written: counted.values,
            cleared: counted.cells - counted.values,
            inserted: 0,
            formulas: counted.formulas,
        }),
        at: Some(at),
        parts,
        into_a_new_row: None,
        cleared: None,
    })
}

/// Every refusal of the block over `area` that the sheet decides, made on
/// what the first pass counted of it (or the tree did), before anything is
/// written: the range clear's, for the formulas it meets, and then a cell it
/// gives a value that the sheet does not hold.
fn refused(
    census: &Census,
    arrays: &ArrayFormulas,
    at: &Resolution,
    area: Area,
    licensed: bool,
) -> Result<()> {
    judged(census, arrays, at, area, licensed, Swept::Block)?;
    // Where a block would put a cell in: not yet done (#122).
    if let Some(missing) = census.missing {
        let missing = Address {
            sheet: at.address.sheet.clone(),
            cell: missing,
        };
        return Err(Error::not_found(format!(
            "no cell {missing} to write to: the block {}!{} gives it a value, and the sheet \
             holds no cell there. A block writes only into the cells a sheet already holds; \
             leave the field empty, or write the cell with a set of its own.",
            quote_sheet_name(&at.address.sheet),
            area.a1()
        )));
    }
    Ok(())
}

/// The census of the block over `area` taken off the tree of the part whose
/// text is `xml`, the array formulas and data tables the part holds, and the
/// splices that write every cell of the block the sheet holds: a block on a
/// part the tree reads.
///
/// The file is read a row at a time, as the first pass reads it, and each
/// row's cells are put through the sweep's rule with their fields.
fn counted_off_the_tree(
    xml: &str,
    area: Area,
    fields: &Fields,
) -> Result<(Census, ArrayFormulas, Vec<Splice>)> {
    let document = worksheet::parsed(xml)?;
    let sheet = Worksheet::of(&document)?;
    let mut held = sheet.held_in(area)?;
    held.sort_by_key(|(cell, _)| (cell.row(), cell.column()));
    let mut census = Census::default();
    let mut splices = Vec::new();
    let mut rows = sweep::Rows::open(fields.clone(), area)?;
    let mut held = held.into_iter().peekable();
    for row in area.anchor().row()..=area.far_corner().row() {
        rows.to(row, |_, _| {})?;
        let mut columns = Vec::new();
        while let Some((cell, node)) = held.next_if(|(cell, _)| cell.row() == row) {
            let ruled = sweep::rule(node, xml, cell, &rows.written(cell)?)?;
            census.held(cell, &ruled);
            splices.extend(ruled.splices);
            columns.push(cell);
        }
        if census.missing.is_none()
            && let Some(fields) = rows.current(row)
        {
            census.missing =
                sweep::first_missing(area, row, fields, |cell| columns.contains(&cell));
        }
    }
    if !census.masters.is_empty() {
        sheet.shared_members(|group, cell| census.member(area, group, cell))?;
    }
    census.done();
    Ok((census, ArrayFormulas::of(&document), splices))
}
