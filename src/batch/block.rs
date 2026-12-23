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

use super::counted::{Landed, counted};
use super::range::{Swept, judged, spelled};
use super::{Asked, Detail, Opened, WriteType, nowhere_to_put};
use crate::array_formulas::ArrayFormulas;
use crate::csv::Records;
use crate::error::{Error, Result};
use crate::reference::{Address, Area, Cell, MAX_COLUMN, MAX_ROW};
use crate::splice::Element;
use crate::sweep::{Census, Fields, Insertions, Rule};
use crate::tables::{self, Table};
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

/// What a `set` gives to write: exactly one of the two.
pub(super) enum Given<'a> {
    /// A value, as the caller spelled it.
    Value(&'a str),
    /// A CSV file of values.
    File(&'a Path),
}

/// What a `set` gives to write, refusing one that does not give exactly one
/// of a value and a file, one giving a value under `auto`, which is for a
/// block alone, and one giving a file under `formula`, which is written into
/// one cell or over a range, never from a file.
pub(super) fn given<'a>(
    write_type: WriteType,
    value: &'a Option<String>,
    csv: &'a Option<PathBuf>,
) -> Result<Given<'a>> {
    match (value, csv) {
        (Some(_), None) if write_type == WriteType::Auto => Err(auto_alone()),
        (None, Some(_)) if write_type == WriteType::Formula => Err(Error::usage(
            "a block's fields are values, and write type formula is not one: give the block \
             number, text, bool, date or auto. To write one formula over a range, name the \
             range in place of the target: as TARGET on the command line, or with \"range\" \
             in a batch."
                .to_owned(),
        )),
        (Some(value), None) => Ok(Given::Value(value)),
        (None, Some(csv)) => Ok(Given::File(csv)),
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
pub(super) fn written<R: Read + Seek>(
    fields: Fields,
    at: Resolution,
    area: Area,
    licensed: bool,
    opened: &mut Opened<R>,
) -> Result<Asked> {
    let rule = Rule::Block(fields);
    let Landed {
        counted,
        parts,
        insertions,
    } = landed(&at, area, licensed, Swept::Block, rule, opened)?;
    Ok(Asked {
        detail: Detail::Block(Block {
            sheet: at.address.sheet.clone(),
            area,
            written: counted.values,
            cleared: counted.cells - counted.values,
            inserted: counted.inserted,
            formulas: counted.formulas,
        }),
        at: Some(at),
        parts,
        insertions,
    })
}

/// The edits a sweep giving values over the range `area`, whose top-left
/// cell is `at`, comes to: a block, or a formula written over a range, which
/// `swept` says, for the words its refusals are made in. The range is counted
/// by `rule`, judged, and then edited ([`super::counted`]).
pub(super) fn landed<R: Read + Seek>(
    at: &Resolution,
    area: Area,
    licensed: bool,
    swept: Swept,
    rule: Rule,
    opened: &mut Opened<R>,
) -> Result<Landed> {
    let sheet = at.address.sheet.as_str();
    let (count, shape) = counted(opened, at, area, rule, |document, xml| {
        Shape::of(document, xml, area, sheet)
    })?;
    let tables = match shape.table_parts.is_empty() {
        true => Vec::new(),
        false => tables::read(opened.package(), &at.part, &shape.table_parts)?,
    };
    refused(&count.census, &shape, &tables, at, area, licensed, swept)
        .map_err(|err| err.within(&at.part))?;
    count.landed(at, shape.insertions, opened)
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
