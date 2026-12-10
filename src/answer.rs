//! What a verb answers with, in both shapes at once.
//!
//! An [`Answer`] carries what one verb found twice over: the payload the JSON
//! envelope flattens, and the same facts as rows a person reads. Both are
//! built here, side by side, so that what one says can be read against the
//! other, and the constructor is where the shape of the rows is checked,
//! once, for every verb.
//!
//! The JSON shape is the stable one and may only grow: a field is never
//! removed or retyped, and a field that does not apply is `null` rather than
//! absent, so every member of a list has the same keys.
//!
//! A verb that answers about a list of things builds one [`Entry`] per thing
//! and takes the row from it, so the two shapes are worked out in one place
//! and cannot drift apart. Where the two spell a value differently — a large
//! non-integral number is one — the entry carries both spellings side by
//! side, worked out from the one value.

use serde::Serialize;

use crate::batch::{OperationReport, Report};
use crate::cells::{CellReport, ReadCell, SheetReport, Value};
use crate::diff::{Difference, PartStatus};
use crate::error::{EXIT_DIFFERENT, EXIT_SUCCESS, Error, Result};
use crate::formulas::FormulasReport;
use crate::help::Topic;
use crate::merged::MergedReport;
use crate::properties::{self, Property};
use crate::reference::Address;
use crate::relationships::Relationships;
use crate::validations::{Validation, ValidationsReport};
use crate::workbook::{DefinedName, Resolved, Scope, Sheet, SheetKind, Workbook};
use crate::worksheet::Formula;
use crate::xml::number_text;

/// What one verb found: the payload for the envelope, the same facts in the
/// shape human output takes, and the code a run that succeeded exits with.
///
/// That last is 0 for every verb but one. `diff --exit-code` says in its exit
/// code whether the two packages differ, which is diff(1)'s convention, and
/// the fact it is about — whether they are identical — is the answer's. It is
/// carried here rather than worked out again by whatever is writing the
/// streams, so that [`render`](crate::render::render) decides every exit code
/// there is. It is no part of the envelope: the JSON contract says nothing
/// about it, and nothing serialises it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    payload: serde_json::Value,
    shape: Shape,
    success: u8,
}

/// The human form of an answer. Most verbs answer with rows under headers;
/// a verb whose answer is a sentence answers with one line, which is the same
/// line in a terminal and in a pipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shape {
    /// One line, whatever the style: what a verb answering in a sentence
    /// says.
    Line(String),
    /// One row per thing answered, under the columns they are fields of.
    Rows {
        headers: &'static [&'static str],
        rows: Vec<Vec<String>>,
    },
}

impl Answer {
    /// An answer whose human form is a table: one row per thing answered,
    /// under `headers`.
    ///
    /// This is the one place the arity invariant lives. A row that is not as
    /// wide as the headers would put a field under the wrong column, and to a
    /// caller reading the tab-separated form a field is always the same field;
    /// so a verb that builds one is refused here, once, rather than by a
    /// hand-written test per verb.
    pub fn rows(
        payload: impl Serialize,
        headers: &'static [&'static str],
        rows: Vec<Vec<String>>,
    ) -> Result<Self> {
        for (index, row) in rows.iter().enumerate() {
            if row.len() != headers.len() {
                return Err(Error::internal(format!(
                    "row {index} has {} field(s) under {} column(s): {headers:?}",
                    row.len(),
                    headers.len()
                )));
            }
        }
        Ok(Answer {
            payload: object(payload)?,
            shape: Shape::Rows { headers, rows },
            success: EXIT_SUCCESS,
        })
    }

    /// An answer whose human form is one line.
    pub fn line(payload: impl Serialize, line: impl Into<String>) -> Result<Self> {
        Ok(Answer {
            payload: object(payload)?,
            shape: Shape::Line(line.into()),
            success: EXIT_SUCCESS,
        })
    }

    /// This answer, exiting `code` rather than 0 where the run succeeded.
    ///
    /// A failure still exits with its own code from the frozen table: what
    /// went wrong is what a caller has to hear first, whatever a flag asked
    /// a success to say.
    pub fn exiting(self, code: u8) -> Self {
        Answer {
            success: code,
            ..self
        }
    }

    /// The code a run that produced this answer exits with.
    pub fn success_code(&self) -> u8 {
        self.success
    }

    /// The payload, as the envelope flattens it.
    pub fn payload(&self) -> &serde_json::Value {
        &self.payload
    }

    /// The human form, for whatever is laying it out. Nothing outside the
    /// library needs it: a caller wanting text asks for text rendered.
    pub(crate) fn shape(&self) -> &Shape {
        &self.shape
    }
}

/// A payload as the JSON object the envelope flattens it into.
///
/// The envelope carries `ok` and `schema_version` beside the payload's own
/// members, so a payload that is not an object has nowhere to go. No verb
/// builds one; this is where that stops being something to remember.
fn object(payload: impl Serialize) -> Result<serde_json::Value> {
    let value = serde_json::to_value(payload)
        .map_err(|err| Error::internal(format!("a payload must serialise: {err}")))?;
    match value.is_object() {
        true => Ok(value),
        false => Err(Error::internal(format!(
            "a payload must be a JSON object, not {value}"
        ))),
    }
}

/// One thing a verb answers about, in both shapes at once.
///
/// The entry is where the facts are gathered, once, and the row is taken from
/// the entry rather than gathered again beside it. So an enum is matched once
/// per verb, and a field cannot say one thing in the envelope and another in
/// the table.
///
/// Every implementation destructures itself to build its row, which is what
/// makes a field added to an entry a compile error until the row has been
/// told about it, and `N` is what holds the row to the width of the columns
/// it goes under. A field the table has no column for is bound to `_`, said
/// out loud rather than left out.
trait Entry<const N: usize> {
    /// The columns this entry's fields sit under.
    const HEADERS: [&'static str; N];

    /// This entry as one row, in the order the columns are in.
    fn row(&self) -> [String; N];
}

/// The rows of a list of entries, in the shape [`Answer::rows`] takes.
fn rows_of<const N: usize, E: Entry<N>>(entries: &[E]) -> Vec<Vec<String>> {
    entries.iter().map(|entry| entry.row().to_vec()).collect()
}

/// The payload of `sheets --json`.
#[derive(Serialize)]
struct Sheets {
    sheets: Vec<SheetEntry>,
}

#[derive(Serialize)]
struct SheetEntry {
    /// The sheet's name, in the package's own spelling.
    name: String,
    /// `visible`, `hidden` or `veryHidden`.
    state: &'static str,
    /// `worksheet`, `chartsheet`, `dialogsheet` or `macrosheet`, as the
    /// sheet's relationship says.
    kind: &'static str,
}

impl SheetEntry {
    fn of(sheet: &Sheet, rels: &Relationships) -> Self {
        SheetEntry {
            name: sheet.name.clone(),
            state: sheet.state.as_str(),
            kind: SheetKind::of(sheet, rels).as_str(),
        }
    }
}

impl Entry<3> for SheetEntry {
    const HEADERS: [&'static str; 3] = ["NAME", "STATE", "KIND"];

    fn row(&self) -> [String; 3] {
        let SheetEntry { name, state, kind } = self;
        [name.clone(), (*state).to_owned(), (*kind).to_owned()]
    }
}

/// What `sheets` answers: the package's sheets, in workbook order, each with
/// the kind its relationship in `rels` gives it.
pub fn sheets(workbook: &Workbook, rels: &Relationships) -> Result<Answer> {
    let sheets: Vec<SheetEntry> = workbook
        .sheets()
        .iter()
        .map(|sheet| SheetEntry::of(sheet, rels))
        .collect();
    let rows = rows_of(&sheets);
    Answer::rows(Sheets { sheets }, &SheetEntry::HEADERS, rows)
}

/// The payload of `names --json`.
#[derive(Serialize)]
struct Names {
    names: Vec<NameEntry>,
}

#[derive(Serialize)]
struct NameEntry {
    /// The name as the package declares it.
    name: String,
    /// `workbook` or `sheet`.
    scope: &'static str,
    /// The sheet a sheet-scoped name belongs to; `null` for a
    /// workbook-scoped one. Kept apart from `scope` so that a sheet called
    /// "workbook" is not mistaken for a scope.
    scope_sheet: Option<String>,
    /// The reference text exactly as the package holds it.
    refers_to: String,
    /// The one cell the name stands for, or `null`.
    anchor: Option<AnchorEntry>,
    /// Why there is no anchor, or `null` when there is one.
    reason: Option<&'static str>,
}

#[derive(Serialize)]
struct AnchorEntry {
    /// The sheet, in the package's own spelling.
    sheet: String,
    /// The cell in A1 form.
    cell: String,
    /// Both together, quoted as a reference: what `get` would accept back.
    address: String,
}

impl NameEntry {
    /// The two enums a defined name carries are matched here and nowhere
    /// else: what it resolved to, and what it is scoped to.
    fn of(name: &DefinedName) -> Self {
        let (anchor, reason) = match &name.resolved {
            Resolved::Anchor(address) => (
                Some(AnchorEntry {
                    sheet: address.sheet.clone(),
                    cell: address.cell.a1(),
                    address: address.to_string(),
                }),
                None,
            ),
            Resolved::Unresolvable(why) => (None, Some(why.as_str())),
        };
        let (scope, scope_sheet) = match &name.scope {
            Scope::Workbook => ("workbook", None),
            Scope::Sheet(sheet) => ("sheet", Some(sheet.clone())),
        };
        NameEntry {
            name: name.name.clone(),
            scope,
            scope_sheet,
            refers_to: name.refers_to.clone(),
            anchor,
            reason,
        }
    }
}

impl Entry<5> for NameEntry {
    const HEADERS: [&'static str; 5] = ["NAME", "SCOPE", "REFERS TO", "ANCHOR", "REASON"];

    /// Every row has all five fields, one of the last two always empty, so a
    /// field is always the same field to `cut`. The scope column carries the
    /// sheet where there is one, because a table has room for one column and
    /// the sheet is the more telling of the two.
    fn row(&self) -> [String; 5] {
        let NameEntry {
            name,
            scope,
            scope_sheet,
            refers_to,
            anchor,
            reason,
        } = self;
        [
            name.clone(),
            scope_sheet.clone().unwrap_or_else(|| (*scope).to_owned()),
            refers_to.clone(),
            anchor
                .as_ref()
                .map(|anchor| anchor.address.clone())
                .unwrap_or_default(),
            reason.unwrap_or_default().to_owned(),
        ]
    }
}

/// What `names` answers: the defined names, in the order the package declares
/// them.
pub fn names(workbook: &Workbook) -> Result<Answer> {
    let names: Vec<NameEntry> = workbook.defined_names().iter().map(NameEntry::of).collect();
    let rows = rows_of(&names);
    Answer::rows(Names { names }, &NameEntry::HEADERS, rows)
}

/// The payload of `get --json`.
#[derive(Serialize)]
struct Cells {
    cells: Vec<CellEntry>,
}

#[derive(Serialize)]
struct CellEntry {
    /// The operand exactly as it was given.
    target: String,
    /// The defined name the operand went through, in the package's own
    /// spelling, or `null` when the operand was an address.
    name: Option<String>,
    /// The cell and what it holds, flattened beside the two: the same keys
    /// `cells` answers each cell with.
    #[serde(flatten)]
    cell: ReadCellEntry,
}

/// One cell and what it holds, in both shapes: the whole of a `cells` row,
/// and all of a `get` row but the target.
#[derive(Serialize)]
struct ReadCellEntry {
    /// The sheet, in the package's own spelling.
    sheet: String,
    /// The cell in A1 form.
    cell: String,
    /// Both together, quoted as a reference: what `get` would accept back.
    address: String,
    /// The type the value is stored as: `n`, `s`, `str`, `inlineStr`, `b`,
    /// `e`, `d`, or `empty` for a cell that stores no value.
    #[serde(rename = "type")]
    kind: &'static str,
    /// The value, typed: a number, a string, a boolean, or `null` for a cell
    /// that stores no value.
    value: serde_json::Value,
    /// The same value as the table spells it, which is not always how JSON
    /// spells it: `serde_json` writes 1e300 as `1e+300` where a double's own
    /// Display writes three hundred digits. A row derived from the payload's
    /// JSON would move those bytes, so the two spellings are worked out from
    /// the one value and kept side by side.
    #[serde(skip)]
    value_text: String,
    /// The exact stored text; for a shared-string cell, the string index.
    /// `null` for a cell that stores no value.
    raw: Option<String>,
    /// The cell's formula, or `null`.
    formula: Option<FormulaEntry>,
    /// The style index, or `null` for a cell the part does not hold.
    style: Option<u32>,
    /// Whether the cell's format locks it on a protected sheet. A cell the
    /// part does not hold answers for the format it would show under.
    locked: bool,
    /// Whether the cell's format hides its formula on a protected sheet.
    hidden: bool,
}

#[derive(Serialize)]
struct FormulaEntry {
    /// The formula text as stored, without a leading `=`. A shared child
    /// stores none of its own, and carries the empty string.
    text: String,
    /// The formula's R1C1 form, or `null` where it could not be worked out.
    /// Only under `--r1c1`: without it there is no such key, so the payload
    /// is what it was before the flag existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    r1c1: Option<Option<String>>,
    /// `plain`, `shared_master`, `shared_child`, `array` or `data_table`.
    role: &'static str,
    /// The range a shared master or an array formula carries, as stored, else
    /// `null`. A master's range is advisory: it may name cells that are in no
    /// group, so what is in a shared formula is every cell carrying its
    /// `group`, never what this range spans.
    range: Option<String>,
    /// The shared group a master or a child belongs to, else `null`.
    group: Option<u32>,
}

impl FormulaEntry {
    fn of(formula: &Formula, r1c1: bool) -> Self {
        FormulaEntry {
            text: formula.text.clone(),
            r1c1: r1c1.then(|| formula.r1c1.clone()),
            role: formula.role.as_str(),
            range: formula.range.clone(),
            group: formula.group,
        }
    }

    /// The four columns a formula fills. A cell with none leaves all four
    /// empty, which is what [`Default`] gives. The R1C1 form's column is
    /// there only under `--r1c1`, and [`with_r1c1`] puts it on the end.
    fn fields(&self) -> [String; 4] {
        let FormulaEntry {
            text,
            r1c1: _,
            role,
            range,
            group,
        } = self;
        [
            text.clone(),
            (*role).to_owned(),
            range.clone().unwrap_or_default(),
            group.map(|si| si.to_string()).unwrap_or_default(),
        ]
    }
}

impl ReadCellEntry {
    /// What the cell holds is turned into both of its spellings here, and its
    /// formula unwrapped here, so neither is done twice. `r1c1` is whether
    /// the formula's R1C1 form was asked for.
    fn of(read: &ReadCell, r1c1: bool) -> Self {
        let (value, value_text) = match &read.value {
            Value::Number(number) => (number_json(*number), number.to_string()),
            Value::Text(text) => (serde_json::Value::String(text.clone()), text.clone()),
            Value::Bool(yes) => (serde_json::Value::Bool(*yes), yes.to_string()),
            Value::Empty => (serde_json::Value::Null, String::new()),
        };
        ReadCellEntry {
            sheet: read.address.sheet.clone(),
            cell: read.address.cell.a1(),
            address: read.address.to_string(),
            kind: read.kind.as_str(),
            value,
            value_text,
            raw: read.raw.clone(),
            formula: read
                .formula
                .as_ref()
                .map(|formula| FormulaEntry::of(formula, r1c1)),
            style: read.style,
            locked: read.locked,
            hidden: read.hidden,
        }
    }
}

impl Entry<11> for ReadCellEntry {
    const HEADERS: [&'static str; 11] = [
        "ADDRESS", "TYPE", "VALUE", "RAW", "STYLE", "FORMULA", "ROLE", "RANGE", "GROUP", "LOCKED",
        "HIDDEN",
    ];

    /// Every row has all eleven fields, whatever the cell holds, so a field
    /// is always the same field to `cut`; the formula's four come after the
    /// style because most cells have none, and the protection's two come
    /// last because they came last, so no earlier field moved for them. The
    /// sheet and the cell have no column of their own because the address
    /// column carries both.
    fn row(&self) -> [String; 11] {
        let ReadCellEntry {
            sheet: _,
            cell: _,
            address,
            kind,
            value: _,
            value_text,
            raw,
            formula,
            style,
            locked,
            hidden,
        } = self;
        let [text, role, range, group] = formula
            .as_ref()
            .map(FormulaEntry::fields)
            .unwrap_or_default();
        [
            address.clone(),
            (*kind).to_owned(),
            value_text.clone(),
            raw.clone().unwrap_or_default(),
            style.map(|index| index.to_string()).unwrap_or_default(),
            text,
            role,
            range,
            group,
            locked.to_string(),
            hidden.to_string(),
        ]
    }
}

impl CellEntry {
    fn of(report: &CellReport, r1c1: bool) -> Self {
        CellEntry {
            target: report.target.clone(),
            name: report.name.clone(),
            cell: ReadCellEntry::of(&report.cell, r1c1),
        }
    }
}

/// `get`'s columns under `--r1c1`: its own, then the R1C1 form's, last so
/// that no column moves for it.
const GET_R1C1_HEADERS: [&str; 14] = [
    "TARGET", "NAME", "ADDRESS", "TYPE", "VALUE", "RAW", "STYLE", "FORMULA", "ROLE", "RANGE",
    "GROUP", "LOCKED", "HIDDEN", "R1C1",
];

/// `cells`'s columns under `--r1c1`, the same way.
const CELLS_R1C1_HEADERS: [&str; 12] = [
    "ADDRESS", "TYPE", "VALUE", "RAW", "STYLE", "FORMULA", "ROLE", "RANGE", "GROUP", "LOCKED",
    "HIDDEN", "R1C1",
];

/// `rows`, each with the R1C1 form of its cell's formula on the end: empty
/// where the cell has no formula, or the formula no form.
fn with_r1c1<'a>(
    rows: Vec<Vec<String>>,
    cells: impl Iterator<Item = &'a ReadCellEntry>,
) -> Vec<Vec<String>> {
    rows.into_iter()
        .zip(cells)
        .map(|(mut row, cell)| {
            let form = cell
                .formula
                .as_ref()
                .and_then(|formula| formula.r1c1.clone());
            row.push(form.flatten().unwrap_or_default());
            row
        })
        .collect()
}

impl Entry<13> for CellEntry {
    const HEADERS: [&'static str; 13] = [
        "TARGET", "NAME", "ADDRESS", "TYPE", "VALUE", "RAW", "STYLE", "FORMULA", "ROLE", "RANGE",
        "GROUP", "LOCKED", "HIDDEN",
    ];

    /// The target and the name, then the cell's eleven.
    fn row(&self) -> [String; 13] {
        let CellEntry { target, name, cell } = self;
        let [
            address,
            kind,
            value,
            raw,
            style,
            text,
            role,
            range,
            group,
            locked,
            hidden,
        ] = cell.row();
        [
            target.clone(),
            name.clone().unwrap_or_default(),
            address,
            kind,
            value,
            raw,
            style,
            text,
            role,
            range,
            group,
            locked,
            hidden,
        ]
    }
}

/// What `get` answers: one cell per target, in the order the targets were
/// given.
/// Under `r1c1`, each formula carries its R1C1 form, and each row ends with it.
pub fn cells(reports: &[CellReport], r1c1: bool) -> Result<Answer> {
    let cells: Vec<CellEntry> = reports
        .iter()
        .map(|report| CellEntry::of(report, r1c1))
        .collect();
    let rows = rows_of(&cells);
    match r1c1 {
        false => Answer::rows(Cells { cells }, &CellEntry::HEADERS, rows),
        true => {
            let rows = with_r1c1(rows, cells.iter().map(|entry| &entry.cell));
            Answer::rows(Cells { cells }, &GET_R1C1_HEADERS, rows)
        }
    }
}

/// The payload of `cells --json`.
#[derive(Serialize)]
struct SheetsOfCells {
    sheets: Vec<SheetCellsEntry>,
}

#[derive(Serialize)]
struct SheetCellsEntry {
    /// The sheet, in the package's own spelling.
    sheet: String,
    /// The smallest rectangle covering every cell below, as `A1:AF44`, or
    /// `B2` for one cell; `null` where the sheet holds no occupied cell.
    extent: Option<String>,
    /// Whether the sheet is protected, so that its locked cells cannot be
    /// edited. Like the extent, it has no column in the rows.
    protected: bool,
    /// Every occupied cell, in the order the part holds them.
    cells: Vec<ReadCellEntry>,
}

/// What `cells` answers: one block per sheet named, in the order they were
/// named. The rows are the cells alone, one after another: a sheet's extent
/// has no row, because every row is as wide as the columns, and the address
/// says which sheet a cell is on. Under `r1c1`, as for [`cells`].
pub fn sheet_cells(reports: &[SheetReport], r1c1: bool) -> Result<Answer> {
    let sheets: Vec<SheetCellsEntry> = reports
        .iter()
        .map(|report| SheetCellsEntry {
            sheet: report.sheet.clone(),
            extent: report.extent.clone(),
            protected: report.protected,
            cells: report
                .cells
                .iter()
                .map(|cell| ReadCellEntry::of(cell, r1c1))
                .collect(),
        })
        .collect();
    let rows = sheets
        .iter()
        .flat_map(|sheet| rows_of(&sheet.cells))
        .collect();
    match r1c1 {
        false => Answer::rows(SheetsOfCells { sheets }, &ReadCellEntry::HEADERS, rows),
        true => {
            let cells = sheets.iter().flat_map(|sheet| &sheet.cells);
            let rows = with_r1c1(rows, cells);
            Answer::rows(SheetsOfCells { sheets }, &CELLS_R1C1_HEADERS, rows)
        }
    }
}

/// The payload of `merged --json`.
#[derive(Serialize)]
struct SheetsOfAreas {
    sheets: Vec<SheetAreasEntry>,
}

#[derive(Serialize)]
struct SheetAreasEntry {
    /// The sheet, in the package's own spelling.
    sheet: String,
    /// Every merged area, in the order the part declares them; empty where
    /// it declares none.
    areas: Vec<AreaEntry>,
}

/// One merged area. An object rather than the bare range, so that a field
/// can be added to it without retyping the list (ADR-0009).
#[derive(Serialize)]
struct AreaEntry {
    /// The sheet, which the envelope carries once on the block and a row
    /// has to say for itself.
    #[serde(skip)]
    sheet: String,
    /// The area as the part spells it, such as `B2:C3`, in upper case and
    /// without `$`; one cell alone where the part gives one.
    area: String,
    /// The area's top-left cell, which holds what the area shows, quoted as
    /// a reference: what `get` would accept back.
    anchor: String,
}

impl Entry<3> for AreaEntry {
    const HEADERS: [&'static str; 3] = ["SHEET", "AREA", "ANCHOR"];

    fn row(&self) -> [String; 3] {
        let AreaEntry {
            sheet,
            area,
            anchor,
        } = self;
        [sheet.clone(), area.clone(), anchor.clone()]
    }
}

/// What `merged` answers: one block per sheet named, in the order they were
/// named, and one row per area, so a sheet without any has no row.
pub fn merged_areas(reports: &[MergedReport]) -> Result<Answer> {
    let sheets: Vec<SheetAreasEntry> = reports
        .iter()
        .map(|report| SheetAreasEntry {
            sheet: report.sheet.clone(),
            areas: report
                .areas
                .iter()
                .map(|area| AreaEntry {
                    sheet: report.sheet.clone(),
                    area: area.a1(),
                    anchor: Address {
                        sheet: report.sheet.clone(),
                        cell: area.anchor(),
                    }
                    .to_string(),
                })
                .collect(),
        })
        .collect();
    let rows = sheets
        .iter()
        .flat_map(|block| rows_of(&block.areas))
        .collect();
    Answer::rows(SheetsOfAreas { sheets }, &AreaEntry::HEADERS, rows)
}

/// The payload of `validations --json`.
#[derive(Serialize)]
struct SheetsOfValidations {
    sheets: Vec<SheetValidationsEntry>,
}

#[derive(Serialize)]
struct SheetValidationsEntry {
    /// The sheet, in the package's own spelling.
    sheet: String,
    /// Every data validation, the plain ones in the order the part declares
    /// them and then the x14 ones; empty where it declares none.
    validations: Vec<ValidationEntry>,
}

/// One data validation, every fact as the part spells it.
#[derive(Serialize)]
struct ValidationEntry {
    /// The sheet, which the envelope carries once on the block and a row
    /// has to say for itself.
    #[serde(skip)]
    sheet: String,
    /// `list`, `whole`, `decimal`, `date`, `time`, `textLength`, `custom`
    /// or `none`, the last where the part spells no type.
    #[serde(rename = "type")]
    kind: String,
    /// The operator as spelled, such as `between`, or `null` where the part
    /// spells none.
    operator: Option<String>,
    /// The first formula's text, or `null` where there is none.
    formula1: Option<String>,
    /// The second formula's text, or `null` where there is none.
    formula2: Option<String>,
    /// Each area the validation covers, as spelled and in the order spelled.
    ranges: Vec<String>,
    /// Whether a blank cell passes; false where the part says nothing.
    allow_blank: bool,
    /// `plain` or `x14`: which of the part's two places declared it.
    source: &'static str,
}

impl ValidationEntry {
    fn of(sheet: &str, validation: &Validation) -> Self {
        ValidationEntry {
            sheet: sheet.to_owned(),
            kind: validation.kind.clone(),
            operator: validation.operator.clone(),
            formula1: validation.formula1.clone(),
            formula2: validation.formula2.clone(),
            ranges: validation.ranges.clone(),
            allow_blank: validation.allow_blank,
            source: validation.source.as_str(),
        }
    }
}

impl Entry<8> for ValidationEntry {
    const HEADERS: [&'static str; 8] = [
        "SHEET",
        "TYPE",
        "OPERATOR",
        "FORMULA1",
        "FORMULA2",
        "RANGES",
        "ALLOW_BLANK",
        "SOURCE",
    ];

    /// A field the payload has as `null` is empty, and the ranges are one
    /// field, joined by a space as the part's own `sqref` joins them.
    fn row(&self) -> [String; 8] {
        let ValidationEntry {
            sheet,
            kind,
            operator,
            formula1,
            formula2,
            ranges,
            allow_blank,
            source,
        } = self;
        [
            sheet.clone(),
            kind.clone(),
            operator.clone().unwrap_or_default(),
            formula1.clone().unwrap_or_default(),
            formula2.clone().unwrap_or_default(),
            ranges.join(" "),
            allow_blank.to_string(),
            (*source).to_owned(),
        ]
    }
}

/// What `validations` answers: one block per sheet named, in the order they
/// were named, and one row per validation, so a sheet without any has no
/// row.
pub fn sheet_validations(reports: &[ValidationsReport]) -> Result<Answer> {
    let sheets: Vec<SheetValidationsEntry> = reports
        .iter()
        .map(|report| SheetValidationsEntry {
            sheet: report.sheet.clone(),
            validations: report
                .validations
                .iter()
                .map(|validation| ValidationEntry::of(&report.sheet, validation))
                .collect(),
        })
        .collect();
    let rows = sheets
        .iter()
        .flat_map(|block| rows_of(&block.validations))
        .collect();
    Answer::rows(
        SheetsOfValidations { sheets },
        &ValidationEntry::HEADERS,
        rows,
    )
}

/// The payload of `formulas --json`.
#[derive(Serialize)]
struct SheetsOfFormulas {
    sheets: Vec<SheetFormulasEntry>,
}

#[derive(Serialize)]
struct SheetFormulasEntry {
    /// The sheet, in the package's own spelling.
    sheet: String,
    /// Every distinct formula, in the order each was first met in part
    /// order; empty where the sheet holds no formula.
    formulas: Vec<DistinctFormulaEntry>,
}

/// One distinct formula of a sheet.
#[derive(Serialize)]
struct DistinctFormulaEntry {
    /// The sheet, which the envelope carries once on the block and a row
    /// has to say for itself.
    #[serde(skip)]
    sheet: String,
    /// The R1C1 form, or `null` for a formula with none, which is then
    /// told apart by its text.
    r1c1: Option<String>,
    /// The A1 text at `first`, without a leading `=`; a shared child's is
    /// its master's.
    text: String,
    /// The first cell holding the formula, in part order, quoted as a
    /// reference: what `get` would accept back.
    first: String,
    /// How many cells of the sheet hold it.
    count: u64,
}

impl Entry<5> for DistinctFormulaEntry {
    const HEADERS: [&'static str; 5] = ["SHEET", "R1C1", "TEXT", "FIRST", "COUNT"];

    /// A form there is none of is an empty field.
    fn row(&self) -> [String; 5] {
        let DistinctFormulaEntry {
            sheet,
            r1c1,
            text,
            first,
            count,
        } = self;
        [
            sheet.clone(),
            r1c1.clone().unwrap_or_default(),
            text.clone(),
            first.clone(),
            count.to_string(),
        ]
    }
}

/// What `formulas` answers: one block per sheet named, in the order they
/// were named, and one row per distinct formula, so a sheet without any has
/// no row.
pub fn distinct_formulas(reports: &[FormulasReport]) -> Result<Answer> {
    let sheets: Vec<SheetFormulasEntry> = reports
        .iter()
        .map(|report| SheetFormulasEntry {
            sheet: report.sheet.clone(),
            formulas: report
                .formulas
                .iter()
                .map(|formula| DistinctFormulaEntry {
                    sheet: report.sheet.clone(),
                    r1c1: formula.r1c1.clone(),
                    text: formula.text.clone(),
                    first: Address {
                        sheet: report.sheet.clone(),
                        cell: formula.first,
                    }
                    .to_string(),
                    count: formula.count,
                })
                .collect(),
        })
        .collect();
    let rows = sheets
        .iter()
        .flat_map(|block| rows_of(&block.formulas))
        .collect();
    Answer::rows(
        SheetsOfFormulas { sheets },
        &DistinctFormulaEntry::HEADERS,
        rows,
    )
}

/// The payload of a writing verb under `--json`.
#[derive(Serialize)]
struct WriteReport {
    /// One result per operation, in the order the operations were given.
    operations: Vec<OperationEntry>,
    /// Which parts of the package the batch changed, added and removed.
    parts: PartsEntry,
    /// Where the result was written, or would have been under a dry run.
    output: String,
    /// Whether nothing was written because this was a dry run.
    dry_run: bool,
}

#[derive(Serialize)]
struct OperationEntry {
    /// The operand exactly as it was given, or `null` for an operation that
    /// names none: the calculation flag is the workbook's, not a cell's.
    target: Option<String>,
    /// The defined name the operand went through, in the package's own
    /// spelling, or `null` when the operand was an address.
    name: Option<String>,
    /// The sheet, in the package's own spelling, or `null` for an operation
    /// that names no cell.
    sheet: Option<String>,
    /// The cell in A1 form, or `null` for an operation that names no cell.
    cell: Option<String>,
    /// Both together, quoted as a reference: what `get` would accept back.
    /// `null` for an operation that names no cell.
    address: Option<String>,
    /// Whether the operation changed a byte. A write of the value already
    /// there did not.
    changed: bool,
}

#[derive(Serialize)]
struct PartsEntry {
    /// The parts whose bytes differ from the ones read, in path order.
    changed: Vec<String>,
    /// The parts the batch created.
    added: Vec<String>,
    /// The parts the batch removed.
    removed: Vec<String>,
}

/// What a writing verb answers: one row per operation, in the order the
/// operations were given. What the envelope says about the parts and the
/// output path has no row of its own: the stable interface is `--json`.
impl OperationEntry {
    fn of(operation: &OperationReport) -> Self {
        let at = operation.address.as_ref();
        OperationEntry {
            target: operation.target.clone(),
            name: operation.name.clone(),
            sheet: at.map(|address| address.sheet.clone()),
            cell: at.map(|address| address.cell.a1()),
            address: at.map(ToString::to_string),
            changed: operation.changed,
        }
    }
}

impl Entry<4> for OperationEntry {
    const HEADERS: [&'static str; 4] = ["TARGET", "NAME", "ADDRESS", "CHANGED"];

    /// An operation naming no cell leaves the address column empty, as a cell
    /// with no formula leaves the formula columns empty: a field is always the
    /// same field to `cut`. The sheet and the cell have no column of their own
    /// because the address column carries both.
    fn row(&self) -> [String; 4] {
        let OperationEntry {
            target,
            name,
            sheet: _,
            cell: _,
            address,
            changed,
        } = self;
        [
            target.clone().unwrap_or_default(),
            name.clone().unwrap_or_default(),
            address.clone().unwrap_or_default(),
            changed.to_string(),
        ]
    }
}

pub fn written(report: &Report) -> Result<Answer> {
    let operations: Vec<OperationEntry> =
        report.operations.iter().map(OperationEntry::of).collect();
    let rows = rows_of(&operations);
    let payload = WriteReport {
        operations,
        parts: PartsEntry {
            changed: report.parts.changed.clone(),
            added: report.parts.added.clone(),
            removed: report.parts.removed.clone(),
        },
        output: report.output.display().to_string(),
        dry_run: report.dry_run,
    };
    Answer::rows(payload, &OperationEntry::HEADERS, rows)
}

/// The columns of `calc` reading the flag.
const CALC_HEADERS: [&str; 1] = ["FULL CALC ON LOAD"];

/// The payload of `calc --json` reading the flag.
#[derive(Serialize)]
struct Calculation {
    /// Whether the workbook is flagged to recalculate fully when it opens.
    full_calc_on_load: bool,
}

/// What `calc` answers when it is only asked: whether the workbook is flagged
/// to recalculate fully on load. Setting the flag is a writing verb and
/// answers as one.
pub fn calculation(full_calc_on_load: bool) -> Result<Answer> {
    Answer::rows(
        Calculation { full_calc_on_load },
        &CALC_HEADERS,
        vec![vec![full_calc_on_load.to_string()]],
    )
}

/// The payload of `props get --json`.
#[derive(Serialize)]
struct Properties {
    properties: Vec<PropertyEntry>,
}

#[derive(Serialize)]
struct PropertyEntry {
    /// The name, as the package spells it.
    name: String,
    /// The variant type, as the package spells it: `lpwstr`, `i4`, `bool`,
    /// `filetime`, or whatever else is there. Not one of xlsplice's write
    /// types, because what is reported is what was found.
    #[serde(rename = "type")]
    kind: String,
    /// The value, typed as far as the variant allows. A moment comes back as
    /// the text the package holds, because JSON has no moment.
    value: serde_json::Value,
    /// The same value as the table spells it, kept beside the JSON one for
    /// the reason [`CellEntry::value_text`] is.
    #[serde(skip)]
    value_text: String,
}

impl PropertyEntry {
    /// The variant a property's value is is matched here and nowhere else,
    /// into both of the spellings the two shapes want.
    fn of(property: &Property) -> Self {
        let (value, value_text) = match &property.value {
            properties::Value::Text(text) | properties::Value::Moment(text) => {
                (serde_json::Value::String(text.clone()), text.clone())
            }
            properties::Value::Integer(number) => {
                (serde_json::Value::from(*number), number.to_string())
            }
            properties::Value::Real(number) => (number_json(*number), number_text(*number)),
            properties::Value::Bool(yes) => (serde_json::Value::Bool(*yes), yes.to_string()),
        };
        PropertyEntry {
            name: property.name.clone(),
            kind: property.variant.clone(),
            value,
            value_text,
        }
    }
}

impl Entry<3> for PropertyEntry {
    const HEADERS: [&'static str; 3] = ["NAME", "TYPE", "VALUE"];

    fn row(&self) -> [String; 3] {
        let PropertyEntry {
            name,
            kind,
            value: _,
            value_text,
        } = self;
        [name.clone(), kind.clone(), value_text.clone()]
    }
}

/// What `props get` answers: every custom document property, in the order the
/// package holds them.
pub fn properties(found: &[Property]) -> Result<Answer> {
    let properties: Vec<PropertyEntry> = found.iter().map(PropertyEntry::of).collect();
    let rows = rows_of(&properties);
    Answer::rows(Properties { properties }, &PropertyEntry::HEADERS, rows)
}

/// The payload of `diff --json`.
#[derive(Serialize)]
struct Comparison {
    /// Whether the two packages hold the same parts with the same bytes.
    identical: bool,
    /// Every part either package holds, and what became of it.
    parts: Vec<DifferenceEntry>,
}

#[derive(Serialize)]
struct DifferenceEntry {
    /// The part's path, as the container holds it.
    part: String,
    /// `identical`, `differs`, `added` or `removed`.
    status: &'static str,
}

impl DifferenceEntry {
    fn of(part: &PartStatus) -> Self {
        DifferenceEntry {
            part: part.part.clone(),
            status: part.status.as_str(),
        }
    }
}

impl Entry<2> for DifferenceEntry {
    const HEADERS: [&'static str; 2] = ["PART", "STATUS"];

    fn row(&self) -> [String; 2] {
        let DifferenceEntry { part, status } = self;
        [part.clone(), (*status).to_owned()]
    }
}

/// What `diff` answers: one row per part, the first package's parts in the
/// order it holds them and the second's own after them.
///
/// Whether the two are the same is in the envelope rather than in a row of its
/// own: it is a fact about the comparison and not about any part, and a table
/// of parts with one row that is not a part would be a table a caller has to
/// filter.
/// `in_the_exit_code` is `--exit-code`: with it, a comparison that found a
/// difference exits 1, which is what diff(1) does and what a caller reaching
/// for the flag is reaching for. Without it the comparison is read from the
/// answer and the run exits 0 either way.
pub fn difference(found: &Difference, in_the_exit_code: bool) -> Result<Answer> {
    let parts: Vec<DifferenceEntry> = found.parts.iter().map(DifferenceEntry::of).collect();
    let rows = rows_of(&parts);
    let answer = Answer::rows(
        Comparison {
            identical: found.identical,
            parts,
        },
        &DifferenceEntry::HEADERS,
        rows,
    )?;
    Ok(match in_the_exit_code && !found.identical {
        true => answer.exiting(EXIT_DIFFERENT),
        false => answer,
    })
}

/// The payload of `help --json`.
#[derive(Serialize)]
struct HelpTopic {
    /// The topic asked for, as it is asked for.
    topic: &'static str,
    /// The whole of what it says, newlines and all.
    text: String,
}

/// What `help` answers: the topic's text, which is the same text in both
/// shapes because a topic is prose rather than a list of things.
pub fn topic(topic: Topic) -> Result<Answer> {
    let text = topic.text();
    Answer::line(
        HelpTopic {
            topic: topic.as_str(),
            text: text.clone(),
        },
        text.trim_end(),
    )
}

/// The payload of `version --json`.
#[derive(Serialize)]
struct Version {
    version: &'static str,
}

/// What `version` answers: the version of this build, which is the version of
/// the crate the library is part of.
pub fn version() -> Result<Answer> {
    let version = env!("CARGO_PKG_VERSION");
    Answer::line(Version { version }, format!("xlsplice {version}"))
}

/// A number as JSON.
///
/// An integral value is written without a decimal point, which is the form
/// the package holds it in and the form a write puts back, so a value read
/// out of one cell is the value written into another. Beyond the range where
/// a double counts in whole numbers there is nothing to be gained by it, so
/// the plain form takes over. A cell reports only finite numbers, so the last
/// arm is a guard the type cannot carry rather than a case that arises: an
/// answer says null sooner than it panics.
fn number_json(number: f64) -> serde_json::Value {
    const EXACT: f64 = 9_007_199_254_740_992.0;
    if number.fract() == 0.0 && number.abs() <= EXACT {
        return serde_json::Value::Number((number as i64).into());
    }
    serde_json::Number::from_f64(number).map_or(serde_json::Value::Null, serde_json::Value::Number)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;

    const HEADERS: [&str; 2] = ["NAME", "STATE"];

    #[derive(Serialize)]
    struct Payload {
        sheets: u32,
    }

    fn row(fields: &[&str]) -> Vec<String> {
        fields.iter().map(|field| (*field).to_owned()).collect()
    }

    /// The four ways the flag and the comparison meet. Only one of them is a
    /// non-zero exit, and the answer is otherwise the same answer: the flag
    /// changes what a success exits with and nothing a caller reads.
    #[test]
    fn only_a_difference_the_caller_asked_about_exits_non_zero() {
        for (identical, asked, expected) in [
            (true, false, EXIT_SUCCESS),
            (true, true, EXIT_SUCCESS),
            (false, false, EXIT_SUCCESS),
            (false, true, EXIT_DIFFERENT),
        ] {
            let found = Difference {
                parts: Vec::new(),
                identical,
            };

            let answer = difference(&found, asked).expect("a comparison answers");

            assert_eq!(
                answer.success_code(),
                expected,
                "identical: {identical}, --exit-code: {asked}"
            );
            assert_eq!(
                answer.payload()["identical"],
                serde_json::json!(identical),
                "the comparison itself is the same either way"
            );
        }
    }

    #[test]
    fn a_row_that_is_not_as_wide_as_the_headers_is_refused() {
        let narrow = Answer::rows(Payload { sheets: 1 }, &HEADERS, vec![row(&["Data"])]);
        let wide = Answer::rows(
            Payload { sheets: 1 },
            &HEADERS,
            vec![row(&["Data", "visible", "extra"])],
        );

        for refused in [narrow, wide] {
            let err = refused.expect_err("a row of the wrong width must be refused");
            assert_eq!(err.code(), ErrorCode::Internal);
        }
    }

    #[test]
    fn the_offending_row_is_named_by_its_place_in_the_answer() {
        let err = Answer::rows(
            Payload { sheets: 2 },
            &HEADERS,
            vec![row(&["Data", "visible"]), row(&["Notes"])],
        )
        .expect_err("the second row is a field short");

        assert!(err.message().contains("row 1"), "{}", err.message());
    }

    #[test]
    fn rows_of_the_right_width_and_no_rows_at_all_are_both_answers() {
        assert!(Answer::rows(Payload { sheets: 0 }, &HEADERS, Vec::new()).is_ok());
        assert!(
            Answer::rows(
                Payload { sheets: 1 },
                &HEADERS,
                vec![row(&["Data", "visible"])]
            )
            .is_ok()
        );
    }

    #[test]
    fn a_payload_that_is_not_an_object_has_nowhere_to_go_in_the_envelope() {
        let err = Answer::line("just a string", "text").expect_err("a string is not an object");

        assert_eq!(err.code(), ErrorCode::Internal);
    }

    #[test]
    fn an_integral_number_carries_no_decimal_point_and_a_fractional_one_does() {
        assert_eq!(number_json(1.0).to_string(), "1");
        assert_eq!(number_json(-3.0).to_string(), "-3");
        assert_eq!(number_json(2.5).to_string(), "2.5");
    }

    #[test]
    fn a_number_too_large_to_count_in_whole_numbers_stays_a_double() {
        let huge = number_json(1e300);

        assert!(huge.is_f64(), "{huge} must stay a double");
        assert_eq!(huge.as_f64(), Some(1e300));
    }

    /// A cell report holding `value` and nothing else of interest.
    fn holding(value: Value) -> CellReport {
        CellReport {
            target: "Sheet1!A1".to_owned(),
            name: None,
            cell: ReadCell {
                address: crate::reference::Address {
                    sheet: "Sheet1".to_owned(),
                    cell: crate::reference::Cell::parse("A1").expect("the test asks for a cell"),
                },
                kind: crate::worksheet::StoredType::Number,
                value,
                raw: None,
                formula: None,
                style: None,
                locked: true,
                hidden: false,
            },
        }
    }

    /// The value column of a cell's row.
    fn value_column(value: Value) -> String {
        CellEntry::of(&holding(value), false).row()[4].clone()
    }

    #[test]
    fn a_value_in_a_row_is_written_the_way_a_person_would_read_it() {
        assert_eq!(value_column(Value::Number(1.0)), "1");
        assert_eq!(value_column(Value::Number(2.5)), "2.5");
        assert_eq!(value_column(Value::Bool(true)), "true");
        assert_eq!(value_column(Value::Text("hello".to_owned())), "hello");
        assert_eq!(value_column(Value::Empty), "");
    }

    /// The two shapes spell a large non-integral number differently, and both
    /// spellings are the ones they have always had: JSON writes an exponent,
    /// and the row writes the number out. A row taken from the payload's JSON
    /// would move three hundred bytes of a caller's output, which is why the
    /// entry carries both rather than deriving one from the other.
    #[test]
    fn a_number_too_large_for_a_row_to_shorten_is_still_written_out_in_full() {
        let row = value_column(Value::Number(1e300));

        assert_eq!(row, 1e300_f64.to_string());
        assert_eq!(row.len(), 301, "one digit and three hundred noughts");
        assert!(!row.contains('e'), "the row writes no exponent: {row}");
        assert_eq!(
            number_json(1e300).to_string(),
            "1e+300",
            "and the envelope writes nothing else"
        );
    }
}
