//! Reading cells: from the targets a caller named, or the sheets, to what the
//! package holds at each of them.
//!
//! This is where the pieces meet. [`crate::target`] says which cell and part
//! an operand names, [`crate::worksheet`] says what the cell element holds,
//! [`crate::strings`] turns a shared-string index into text, and
//! [`crate::styles`] says what a style index locks and hides. Nothing below
//! this module knows a target was ever named.
//!
//! Every target is resolved before any part is read, so one naming a sheet
//! the package does not have fails before a single worksheet is parsed. A
//! part is then read once however many targets land on it, and the shared
//! string table, which may be the largest part in the package, is read only
//! if some cell turns out to be a shared string. The styles part is read
//! once per read, whatever the number of cells, because every cell needs it.

use std::io::{Read, Seek};

use crate::error::{Error, Result};
use crate::package::Package;
use crate::reference::{Address, Cell};
use crate::relationships::Relationships;
use crate::strings::SharedStrings;
use crate::styles::Styles;
use crate::target::{Resolution, parts_of, resolve, resolve_sheet};
use crate::workbook::Workbook;
use crate::worksheet::{self, Formula, Found, Stored, StoredType, Worksheet};

/// A cell's value, typed by what the cell stores.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A number, as stored, and always finite: a number cell whose text is
    /// not a number is unreadable rather than reported as something else.
    Number(f64),
    /// Text: a shared or inline string with its rich-text runs concatenated,
    /// a formula's cached string, an error value, or a stored ISO date.
    Text(String),
    /// A boolean.
    Bool(bool),
    /// The cell stores no value.
    Empty,
}

/// One target, and what the package holds at the cell it named.
#[derive(Debug, Clone, PartialEq)]
pub struct CellReport {
    /// The target exactly as it was given.
    pub target: String,
    /// The defined name it went through, in the package's own spelling, or
    /// `None` when the target was an address.
    pub name: Option<String>,
    /// The cell it resolved to, and what that cell holds.
    pub cell: ReadCell,
}

/// One cell, and what the package holds there: what `get` answers for a
/// target, and what `cells` answers for each occupied cell of a sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct ReadCell {
    /// The cell, in the package's own spelling.
    pub address: Address,
    /// The type the value is stored as.
    pub kind: StoredType,
    /// The value, typed.
    pub value: Value,
    /// The exact stored text; for a shared-string cell, the string index.
    /// An inline string stores its text itself, so its raw text is that
    /// text: there is no other stored form of it to report.
    pub raw: Option<String>,
    /// The cell's formula, if it has one.
    pub formula: Option<Formula>,
    /// The style index, or `None` for a cell the part does not hold.
    pub style: Option<u32>,
    /// Whether the cell's format locks it against editing on a protected
    /// sheet. A cell the part does not hold is reported under the format it
    /// would show under, its row's or its column's, though it carries no
    /// style of its own.
    pub locked: bool,
    /// Whether the cell's format hides its formula on a protected sheet,
    /// read the same way.
    pub hidden: bool,
}

/// One sheet a `cells` operand named, and every occupied cell it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetReport {
    /// The sheet, in the package's own spelling.
    pub sheet: String,
    /// The extent of its occupied cells, as `A1:AF44`, or `B2` where there is
    /// one; `None` where there are none.
    pub extent: Option<String>,
    /// Whether the sheet is protected, which is what makes a locked cell one
    /// that cannot be edited.
    pub protected: bool,
    /// Its occupied cells, in the order the part holds them.
    pub cells: Vec<ReadCell>,
}

/// Read one cell per target, in the order the targets were given.
///
/// Any target that cannot be resolved fails the whole read, because a caller
/// asking for several cells is asking about one package and a partial answer
/// would have to be told apart from a whole one.
pub fn read<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    targets: &[String],
) -> Result<Vec<CellReport>> {
    let rels = Relationships::read(package, workbook.part())?;
    let resolved: Vec<Resolution> = targets
        .iter()
        .map(|target| resolve(package, &rels, workbook, target))
        .collect::<Result<_>>()?;

    let stored = read_cells(package, &resolved)?;
    // The shared string table may be the largest part in the package, so it
    // is read once, and only if some cell turned out to be a shared string.
    let wanted = stored.iter().any(|held| match held {
        Held::Cell(cell) => cell.kind == StoredType::Shared,
        Held::Absent(_) => false,
    });
    let strings = match wanted {
        true => SharedStrings::read(package, &rels)?,
        false => SharedStrings::default(),
    };
    let styles = Styles::read(package, &rels)?;
    resolved
        .into_iter()
        .zip(stored)
        .map(|(at, stored)| report(&strings, &styles, at, stored))
        .collect()
}

/// What a resolved target turned up in its part.
#[derive(Clone)]
enum Held {
    /// The cell element, and what it stores.
    Cell(Stored),
    /// No cell element, and the style the cell would show under: its row's
    /// or its column's, or none.
    Absent(Option<u32>),
}

/// The cell element behind each resolved target, or, where the part holds
/// none, the style Excel would show the cell under.
///
/// Each part is parsed once however many targets landed on it, so reading a
/// column of cells costs one parse rather than one per cell.
fn read_cells<R: Read + Seek>(
    package: &mut Package<R>,
    resolved: &[Resolution],
) -> Result<Vec<Held>> {
    let mut stored = vec![Held::Absent(None); resolved.len()];
    for part in parts_of(resolved.iter()) {
        let xml = package.read_part_text(&part)?;
        let document = worksheet::parsed(xml).map_err(|err| err.within(&part))?;
        let sheet = Worksheet::of(&document).map_err(|err| err.within(&part))?;
        for (index, at) in resolved.iter().enumerate() {
            if at.part != part {
                continue;
            }
            let cell = at.address.cell;
            stored[index] = match sheet.cell(cell).map_err(|err| err.within(&part))? {
                Found::Cell(stored) => Held::Cell(stored),
                Found::Absent => Held::Absent(
                    sheet
                        .style_of_an_absent_cell(cell)
                        .map_err(|err| err.within(&part))?,
                ),
            };
        }
    }
    Ok(stored)
}

fn report(
    strings: &SharedStrings,
    styles: &Styles,
    at: Resolution,
    stored: Held,
) -> Result<CellReport> {
    Ok(CellReport {
        target: at.target,
        name: at.name,
        cell: read_cell(strings, styles, at.address, stored)?,
    })
}

/// What the package holds at `address`, from the cell element there, or from
/// its absence where there is none.
fn read_cell(
    strings: &SharedStrings,
    styles: &Styles,
    address: Address,
    stored: Held,
) -> Result<ReadCell> {
    let stored = match stored {
        Held::Cell(stored) => stored,
        Held::Absent(shown_under) => {
            let protection = styles.protection(shown_under.unwrap_or(0), &address)?;
            return Ok(ReadCell {
                address,
                kind: StoredType::Empty,
                value: Value::Empty,
                raw: None,
                formula: None,
                style: None,
                locked: protection.locked,
                hidden: protection.hidden,
            });
        }
    };
    let value = value_of(&stored, &address, strings)?;
    let protection = styles.protection(stored.style, &address)?;
    Ok(ReadCell {
        address,
        kind: stored.kind,
        value,
        raw: stored.raw,
        formula: stored.formula,
        style: Some(stored.style),
        locked: protection.locked,
        hidden: protection.hidden,
    })
}

/// Read every occupied cell of each sheet `sheets` names, in the order the
/// sheets were named and, within each, in the order the part holds them.
///
/// Every sheet is resolved before any part is read, as targets are, and
/// any cell that cannot be read fails the whole read, for the reason
/// [`read`] gives. A sheet named twice is answered twice; its part is parsed
/// once.
pub fn read_sheets<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    sheets: &[String],
) -> Result<Vec<SheetReport>> {
    let rels = Relationships::read(package, workbook.part())?;
    let resolved: Vec<(String, String)> = sheets
        .iter()
        .map(|sheet| resolve_sheet(package, &rels, workbook, sheet))
        .collect::<Result<_>>()?;

    let mut held: Vec<ReadPart> = Vec::new();
    for (_, part) in &resolved {
        if held.iter().any(|read| read.part == *part) {
            continue;
        }
        let xml = package.read_part_text(part)?;
        let document = worksheet::parsed(xml).map_err(|err| err.within(part))?;
        let occupied = Worksheet::of(&document)
            .and_then(|sheet| sheet.occupied())
            .map_err(|err| err.within(part))?;
        let protected = worksheet::sheet_protected(&document).map_err(|err| err.within(part))?;
        held.push(ReadPart {
            part: part.clone(),
            occupied,
            protected,
        });
    }

    let wanted = held
        .iter()
        .flat_map(|read| &read.occupied)
        .any(|(_, cell)| cell.kind == StoredType::Shared);
    let strings = match wanted {
        true => SharedStrings::read(package, &rels)?,
        false => SharedStrings::default(),
    };
    let styles = Styles::read(package, &rels)?;
    resolved
        .into_iter()
        .map(|(sheet, part)| {
            let (occupied, protected) = held
                .iter()
                .find(|read| read.part == part)
                .map(|read| (read.occupied.as_slice(), read.protected))
                .unwrap_or_default();
            let cells = occupied
                .iter()
                .map(|(cell, stored)| {
                    let address = Address {
                        sheet: sheet.clone(),
                        cell: *cell,
                    };
                    read_cell(&strings, &styles, address, Held::Cell(stored.clone()))
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(SheetReport {
                extent: extent(occupied.iter().map(|(cell, _)| *cell)),
                sheet,
                cells,
                protected,
            })
        })
        .collect()
}

/// One worksheet part `cells` has read: its occupied cells, and whether it
/// protects its sheet.
struct ReadPart {
    part: String,
    occupied: Vec<(Cell, Stored)>,
    protected: bool,
}

/// The smallest rectangle covering `cells`, spelled as a reference, or
/// `None` for no cells at all.
fn extent(cells: impl Iterator<Item = Cell>) -> Option<String> {
    let (mut top, mut left, mut bottom, mut right) = (u32::MAX, u32::MAX, 0, 0);
    for cell in cells {
        top = top.min(cell.row());
        left = left.min(cell.column());
        bottom = bottom.max(cell.row());
        right = right.max(cell.column());
    }
    let from = Cell::new(left, top)?;
    let to = Cell::new(right, bottom)?;
    Some(match from == to {
        true => from.a1(),
        false => format!("{}:{}", from.a1(), to.a1()),
    })
}

/// The typed value a cell's stored text stands for.
///
/// A cell whose text does not say what its type promises is a part
/// disagreeing with itself, and is unreadable rather than reported as some
/// other type: a caller switching on `type` must be able to trust `value`.
fn value_of(stored: &Stored, at: &Address, strings: &SharedStrings) -> Result<Value> {
    let raw = stored.raw.as_deref().unwrap_or_default().trim();
    Ok(match stored.kind {
        StoredType::Empty => Value::Empty,
        StoredType::Number => Value::Number(
            raw.parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .ok_or_else(|| {
                    Error::unreadable(format!(
                        "cell {at} is a number holding '{raw}', which is not a number"
                    ))
                })?,
        ),
        // A boolean is spelled the way the schema spells one, which is `1` or
        // `0`; `true` and `false` are the same value in that spelling.
        StoredType::Bool => Value::Bool(match raw {
            "1" | "true" => true,
            "0" | "false" => false,
            other => {
                return Err(Error::unreadable(format!(
                    "cell {at} is a boolean holding '{other}', which is not a boolean"
                )));
            }
        }),
        StoredType::Shared => {
            let index: usize = raw.parse().map_err(|_| {
                Error::unreadable(format!(
                    "cell {at} holds shared string index '{raw}', which is not an index"
                ))
            })?;
            Value::Text(
                strings
                    .get(index)
                    .ok_or_else(|| {
                        Error::unreadable(format!(
                            "cell {at} holds shared string {index}, and the table has {}",
                            strings.len()
                        ))
                    })?
                    .to_owned(),
            )
        }
        // Everything else is the text the cell holds, whitespace and all, so
        // the stored text rather than the trimmed one.
        StoredType::FormulaString
        | StoredType::InlineString
        | StoredType::ErrorValue
        | StoredType::Date => Value::Text(stored.raw.clone().unwrap_or_default()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    fn at() -> Address {
        Address {
            sheet: "Inputs".to_owned(),
            cell: Cell::parse("A1").expect("the test asks for a cell"),
        }
    }

    fn stored(kind: StoredType, raw: &str) -> Stored {
        Stored {
            kind,
            raw: Some(raw.to_owned()),
            formula: None,
            style: 0,
        }
    }

    fn value(kind: StoredType, raw: &str) -> Result<Value> {
        value_of(&stored(kind, raw), &at(), &SharedStrings::default())
    }

    fn rejects(kind: StoredType, raw: &str) {
        let err = value(kind, raw).expect_err(raw);
        assert_eq!(err.code(), ErrorCode::Unreadable, "{raw}");
        assert!(err.message().contains("Inputs!A1"), "{}", err.message());
    }

    #[test]
    fn a_number_cell_holding_no_number_is_unreadable_rather_than_reported_as_text() {
        // `type` and `value` are read together, so a caller switching on the
        // one must be able to trust the other.
        for raw in ["", "hello", "1,5", "inf", "NaN"] {
            rejects(StoredType::Number, raw);
        }
    }

    #[test]
    fn a_text_cell_holding_the_empty_string_is_that_value_and_not_an_absent_one() {
        // What Excel writes for a formula that calculated to `""`. The
        // number case above refuses an empty raw, and must keep doing so;
        // the two text types answer with it instead (ADR-0007).
        for kind in [StoredType::FormulaString, StoredType::InlineString] {
            assert_eq!(value(kind, "").unwrap(), Value::Text(String::new()));
        }

        // The cell with no value element at all, which is the other thing.
        let absent = Stored {
            kind: StoredType::Empty,
            raw: None,
            formula: None,
            style: 0,
        };
        assert_eq!(
            value_of(&absent, &at(), &SharedStrings::default()).unwrap(),
            Value::Empty
        );
    }

    #[test]
    fn a_boolean_cell_takes_both_spellings_the_schema_allows_and_nothing_else() {
        assert_eq!(value(StoredType::Bool, "1").unwrap(), Value::Bool(true));
        assert_eq!(value(StoredType::Bool, "true").unwrap(), Value::Bool(true));
        assert_eq!(value(StoredType::Bool, "0").unwrap(), Value::Bool(false));
        assert_eq!(
            value(StoredType::Bool, "false").unwrap(),
            Value::Bool(false)
        );
        for raw in ["", "yes", "2"] {
            rejects(StoredType::Bool, raw);
        }
    }

    #[test]
    fn a_shared_string_index_the_table_does_not_hold_is_unreadable() {
        rejects(StoredType::Shared, "7");
        rejects(StoredType::Shared, "one");
    }

    #[test]
    fn a_number_is_read_from_the_text_around_its_whitespace() {
        assert_eq!(
            value(StoredType::Number, " 2.5 ").unwrap(),
            Value::Number(2.5)
        );
    }

    #[test]
    fn text_keeps_the_whitespace_the_cell_stored_with_it() {
        assert_eq!(
            value(StoredType::InlineString, "  padded  ").unwrap(),
            Value::Text("  padded  ".to_owned()),
            "trimming is for reading a number, not for the text itself"
        );
    }

    #[test]
    fn a_cell_holding_no_value_is_empty_whatever_its_type_says() {
        let none = Stored {
            kind: StoredType::Empty,
            raw: None,
            formula: None,
            style: 3,
        };

        assert_eq!(
            value_of(&none, &at(), &SharedStrings::default()).unwrap(),
            Value::Empty
        );
    }
}
