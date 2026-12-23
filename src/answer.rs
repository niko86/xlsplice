//! What a verb answers with, in whichever shape it is asked for.
//!
//! An [`Answer`] carries what one verb found, and can say it two ways: as
//! the payload the JSON envelope flattens, and as rows a person reads. Only
//! the shape asked for is ever made, and it is made from the answer's own
//! types when it is written (#77): the payload is serialised straight from
//! them, with no JSON tree in between, and the rows are taken from the same
//! types. So a large answer costs what its facts cost, not that two or three
//! times over.
//!
//! The JSON shape is the stable one and may only grow: a field is never
//! removed or retyped, and a field that does not apply is `null` rather than
//! absent, so every member of a list has the same keys. Every object's keys
//! come out in alphabetical order, which is the order they have always come
//! out in: until #77 the payload went through `serde_json::Value`, whose
//! objects are sorted maps. So every payload type below declares its fields
//! in that order, by the name each is serialised under, and the few written
//! by hand write them in that order.
//!
//! A verb that answers about a list of things builds one [`Entry`] per thing
//! and takes the row from it, so the two shapes are worked out in one place
//! and cannot drift apart. Where the two spell a value differently — a large
//! non-integral number is one — the entry works both spellings out from the
//! one value.

use std::io::{self, Write};
use std::sync::Arc;

use serde::Serialize;
use serde::ser::{SerializeStruct, Serializer};

use crate::batch::{Block, Detail, OperationReport, Promoted, Report};
use crate::cells::{CellReport, ReadCell, SheetReport, Value};
use crate::diff::{Difference, PartStatus};
use crate::envelope::{Envelope, JsonStyle};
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

/// What one verb found, ready to be said in either shape, and the code a run
/// that succeeded exits with.
///
/// That last is 0 for every verb but one. `diff --exit-code` says in its exit
/// code whether the two packages differ, which is diff(1)'s convention, and
/// the fact it is about — whether they are identical — is the answer's. It is
/// carried here rather than worked out again by whatever is writing the
/// streams, so that [`render`](crate::render::render) decides every exit code
/// there is. It is no part of the envelope: the JSON contract says nothing
/// about it, and nothing serialises it.
///
/// What it found is shared rather than copied when the answer is cloned: an
/// answer is said once, and a clone says the same thing.
#[derive(Clone)]
pub struct Answer {
    body: Arc<dyn Body>,
    success: u8,
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answer")
            .field("success", &self.success)
            .finish_non_exhaustive()
    }
}

/// What an answer holds until it is written, and the two ways of saying it.
trait Body {
    /// The success envelope, the payload flattened into it, written to `out`
    /// without its terminating newline.
    fn envelope(&self, style: JsonStyle, out: &mut dyn Write) -> io::Result<()>;

    /// The payload as a JSON value, for a caller that wants to look inside
    /// one rather than write it.
    fn payload(&self) -> serde_json::Value;

    /// The human form.
    fn shape(&self) -> Shape<'_>;
}

/// The human form of an answer. Most verbs answer with rows under headers;
/// a verb whose answer is a sentence answers with one line, which is the same
/// line in a terminal and in a pipe.
pub(crate) enum Shape<'a> {
    /// One line, whatever the style: what a verb answering in a sentence
    /// says.
    Line(&'a str),
    /// One row per thing answered, under the columns they are fields of.
    Rows {
        headers: &'static [&'static str],
        rows: &'a dyn Tabulated,
    },
}

/// Rows, each made when it is reached and as wide as the headers it goes
/// under.
pub(crate) type Rows<'a> = Box<dyn Iterator<Item = Vec<String>> + 'a>;

/// What a table's rows come from. They can be walked more than once: an
/// aligned table walks them once for the widths of its columns and again to
/// write them.
pub(crate) trait Tabulated {
    /// The rows from the first, made afresh each time this is called.
    fn rows(&self) -> Rows<'_>;
}

/// A payload and the rows taken from it.
struct Table<P> {
    payload: P,
    headers: &'static [&'static str],
    rows: for<'a> fn(&'a P) -> Rows<'a>,
}

impl<P: Serialize> Body for Table<P> {
    fn envelope(&self, style: JsonStyle, out: &mut dyn Write) -> io::Result<()> {
        Envelope::success(&self.payload).write(style, out)
    }

    fn payload(&self) -> serde_json::Value {
        serde_json::to_value(&self.payload).expect("a payload serialises")
    }

    fn shape(&self) -> Shape<'_> {
        Shape::Rows {
            headers: self.headers,
            rows: self,
        }
    }
}

impl<P> Tabulated for Table<P> {
    fn rows(&self) -> Rows<'_> {
        (self.rows)(&self.payload)
    }
}

/// A payload and the one line that says it.
struct Sentence<P> {
    payload: P,
    line: String,
}

impl<P: Serialize> Body for Sentence<P> {
    fn envelope(&self, style: JsonStyle, out: &mut dyn Write) -> io::Result<()> {
        Envelope::success(&self.payload).write(style, out)
    }

    fn payload(&self) -> serde_json::Value {
        serde_json::to_value(&self.payload).expect("a payload serialises")
    }

    fn shape(&self) -> Shape<'_> {
        Shape::Line(&self.line)
    }
}

/// A payload given whole, as a JSON value, with its rows given whole beside
/// it: what [`Answer::rows`] takes from a caller outside this module.
struct Given {
    payload: serde_json::Value,
    rows: Vec<Vec<String>>,
}

impl Serialize for Given {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.payload.serialize(serializer)
    }
}

impl Answer {
    /// An answer whose human form is a table: one row per thing answered,
    /// under `headers`, given whole.
    ///
    /// The verbs in this module answer through [`Answer::table`], whose rows
    /// are as wide as their headers by type. This takes rows from anywhere,
    /// so this is where the arity invariant is checked for them. A row that
    /// is not as wide as the headers would put a field under the wrong
    /// column, and to a caller reading the tab-separated form a field is
    /// always the same field.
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
        Ok(Answer::table(
            Given {
                payload: object(payload)?,
                rows,
            },
            headers,
            |given| Box::new(given.rows.iter().cloned()),
        ))
    }

    /// An answer whose human form is one line.
    pub fn line(payload: impl Serialize, line: impl Into<String>) -> Result<Self> {
        Ok(Answer::sentence(object(payload)?, line.into()))
    }

    /// An answer that is a table of `payload`'s rows, each made by `rows`
    /// when it is written.
    fn table<P: Serialize + 'static>(
        payload: P,
        headers: &'static [&'static str],
        rows: for<'a> fn(&'a P) -> Rows<'a>,
    ) -> Self {
        Answer {
            body: Arc::new(Table {
                payload,
                headers,
                rows,
            }),
            success: EXIT_SUCCESS,
        }
    }

    /// An answer that is `payload`, said in one line.
    fn sentence<P: Serialize + 'static>(payload: P, line: String) -> Self {
        Answer {
            body: Arc::new(Sentence { payload, line }),
            success: EXIT_SUCCESS,
        }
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

    /// The payload, as the envelope flattens it, made for a caller to look
    /// inside. What is written is never made this way.
    pub fn payload(&self) -> serde_json::Value {
        self.body.payload()
    }

    /// Write the success envelope, without its terminating newline.
    pub(crate) fn envelope(&self, style: JsonStyle, out: &mut dyn Write) -> io::Result<()> {
        self.body.envelope(style, out)
    }

    /// The human form, for whatever is laying it out. Nothing outside the
    /// library needs it: a caller wanting text asks for text rendered.
    pub(crate) fn shape(&self) -> Shape<'_> {
        self.body.shape()
    }
}

/// A payload as the JSON object the envelope flattens it into.
///
/// The envelope carries `ok` and `schema_version` beside the payload's own
/// members, so a payload that is not an object has nowhere to go. Every verb
/// here answers with a struct, which is an object by construction; this is
/// for a payload from outside.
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

/// A list JSON writes as it is walked: each member is made by the iterator
/// as it is reached and dropped once written, so a list of a million cells
/// is never a million entries at once.
struct Lazily<F>(F);

impl<F, I> Serialize for Lazily<F>
where
    F: Fn() -> I,
    I: IntoIterator,
    I::Item: Serialize,
{
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_seq((self.0)())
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

/// The rows of a list of entries.
fn rows_of<'a, const N: usize, E: Entry<N> + 'a>(entries: &'a [E]) -> Rows<'a> {
    Box::new(entries.iter().map(|entry| entry.row().to_vec()))
}

/// The payload of `sheets --json`.
#[derive(Serialize)]
struct Sheets {
    sheets: Vec<SheetEntry>,
}

#[derive(Serialize)]
struct SheetEntry {
    /// `worksheet`, `chartsheet`, `dialogsheet` or `macrosheet`, as the
    /// sheet's relationship says.
    kind: &'static str,
    /// The sheet's name, in the package's own spelling.
    name: String,
    /// `visible`, `hidden` or `veryHidden`.
    state: &'static str,
}

impl SheetEntry {
    fn of(sheet: &Sheet, rels: &Relationships) -> Self {
        SheetEntry {
            kind: SheetKind::of(sheet, rels).as_str(),
            name: sheet.name.clone(),
            state: sheet.state.as_str(),
        }
    }
}

impl Entry<3> for SheetEntry {
    const HEADERS: [&'static str; 3] = ["NAME", "STATE", "KIND"];

    fn row(&self) -> [String; 3] {
        let SheetEntry { kind, name, state } = self;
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
    Ok(Answer::table(
        Sheets { sheets },
        &SheetEntry::HEADERS,
        |payload| rows_of(&payload.sheets),
    ))
}

/// The payload of `names --json`.
#[derive(Serialize)]
struct Names {
    names: Vec<NameEntry>,
}

#[derive(Serialize)]
struct NameEntry {
    /// The one cell the name stands for, or `null`.
    anchor: Option<AnchorEntry>,
    /// The name as the package declares it.
    name: String,
    /// Why there is no anchor, or `null` when there is one.
    reason: Option<&'static str>,
    /// The reference text exactly as the package holds it.
    refers_to: String,
    /// `workbook` or `sheet`.
    scope: &'static str,
    /// The sheet a sheet-scoped name belongs to; `null` for a
    /// workbook-scoped one. Kept apart from `scope` so that a sheet called
    /// "workbook" is not mistaken for a scope.
    scope_sheet: Option<String>,
}

#[derive(Serialize)]
struct AnchorEntry {
    /// Both together, quoted as a reference: what `get` would accept back.
    address: String,
    /// The cell in A1 form.
    cell: String,
    /// The sheet, in the package's own spelling.
    sheet: String,
}

impl NameEntry {
    /// The two enums a defined name carries are matched here and nowhere
    /// else: what it resolved to, and what it is scoped to.
    fn of(name: &DefinedName) -> Self {
        let (anchor, reason) = match &name.resolved {
            Resolved::Anchor(address) => (
                Some(AnchorEntry {
                    address: address.to_string(),
                    cell: address.cell.a1(),
                    sheet: address.sheet.clone(),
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
            anchor,
            name: name.name.clone(),
            reason,
            refers_to: name.refers_to.clone(),
            scope,
            scope_sheet,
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
            anchor,
            name,
            reason,
            refers_to,
            scope,
            scope_sheet,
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
    Ok(Answer::table(
        Names { names },
        &NameEntry::HEADERS,
        |payload| rows_of(&payload.names),
    ))
}

/// A cell's value as JSON writes it: a number, a string, a boolean, or
/// `null` for a cell that stores no value.
struct CellValue<'a>(&'a Value);

impl Serialize for CellValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self.0 {
            Value::Number(number) => number_json(*number).serialize(serializer),
            Value::Text(text) => serializer.serialize_str(text),
            Value::Bool(yes) => serializer.serialize_bool(*yes),
            Value::Empty => serializer.serialize_none(),
        }
    }
}

impl CellValue<'_> {
    /// The same value as the table spells it, which is not always how JSON
    /// spells it: `serde_json` writes 1e300 as `1e+300` where a double's own
    /// Display writes three hundred digits. A row derived from the payload's
    /// JSON would move those bytes, so the two spellings are worked out from
    /// the one value.
    fn text(&self) -> String {
        match self.0 {
            Value::Number(number) => number.to_string(),
            Value::Text(text) => text.clone(),
            Value::Bool(yes) => yes.to_string(),
            Value::Empty => String::new(),
        }
    }
}

/// One cell and what it holds, in both shapes: the whole of a `cells` row,
/// and all of a `get` row but the target. Made from the cell as it is
/// written, and dropped once it has been.
#[derive(Serialize)]
struct ReadCellEntry<'a> {
    /// Both together, quoted as a reference: what `get` would accept back.
    address: String,
    /// The cell in A1 form.
    cell: String,
    /// The cell's formula, or `null`.
    formula: Option<FormulaEntry<'a>>,
    /// Whether the cell's format hides its formula on a protected sheet.
    hidden: bool,
    /// Whether the cell's format locks it on a protected sheet. A cell the
    /// part does not hold answers for the format it would show under.
    locked: bool,
    /// The exact stored text; for a shared-string cell, the string index.
    /// `null` for a cell that stores no value.
    raw: Option<&'a str>,
    /// The sheet, in the package's own spelling.
    sheet: &'a str,
    /// The style index, or `null` for a cell the part does not hold.
    style: Option<u32>,
    /// The type the value is stored as: `n`, `s`, `str`, `inlineStr`, `b`,
    /// `e`, `d`, or `empty` for a cell that stores no value.
    #[serde(rename = "type")]
    kind: &'static str,
    /// The value, typed.
    value: CellValue<'a>,
}

#[derive(Serialize)]
struct FormulaEntry<'a> {
    /// The shared group a master or a child belongs to, else `null`.
    group: Option<u32>,
    /// The formula's R1C1 form, or `null` where it could not be worked out.
    /// Only under `--r1c1`: without it there is no such key, so the payload
    /// is what it was before the flag existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    r1c1: Option<Option<&'a str>>,
    /// The range a shared master or an array formula carries, as stored, else
    /// `null`. A master's range is advisory: it may name cells that are in no
    /// group, so what is in a shared formula is every cell carrying its
    /// `group`, never what this range spans.
    range: Option<&'a str>,
    /// `plain`, `shared_master`, `shared_child`, `array` or `data_table`.
    role: &'static str,
    /// The formula text as stored, without a leading `=`. A shared child
    /// stores none of its own, and carries the empty string.
    text: &'a str,
}

impl<'a> FormulaEntry<'a> {
    fn of(formula: &'a Formula, r1c1: bool) -> Self {
        FormulaEntry {
            group: formula.group,
            r1c1: r1c1.then_some(formula.r1c1.as_deref()),
            range: formula.range.as_deref(),
            role: formula.role.as_str(),
            text: &formula.text,
        }
    }

    /// The four columns a formula fills. A cell with none leaves all four
    /// empty, which is what [`Default`] gives. The R1C1 form's column is
    /// there only under `--r1c1`, and [`ReadCellEntry::r1c1`] gives it.
    fn fields(&self) -> [String; 4] {
        let FormulaEntry {
            group,
            r1c1: _,
            range,
            role,
            text,
        } = self;
        [
            (*text).to_owned(),
            (*role).to_owned(),
            range.unwrap_or_default().to_owned(),
            group.map(|si| si.to_string()).unwrap_or_default(),
        ]
    }
}

impl<'a> ReadCellEntry<'a> {
    /// What the cell holds is turned into both of its spellings here, and its
    /// formula unwrapped here, so neither is done twice. `r1c1` is whether
    /// the formula's R1C1 form was asked for.
    fn of(read: &'a ReadCell, r1c1: bool) -> Self {
        ReadCellEntry {
            address: read.address.to_string(),
            cell: read.address.cell.a1(),
            formula: read
                .formula
                .as_ref()
                .map(|formula| FormulaEntry::of(formula, r1c1)),
            hidden: read.hidden,
            locked: read.locked,
            raw: read.raw.as_deref(),
            sheet: &read.address.sheet,
            style: read.style,
            kind: read.kind.as_str(),
            value: CellValue(&read.value),
        }
    }

    /// The R1C1 column: the form of the cell's formula, empty where the cell
    /// has no formula or the formula no form.
    fn r1c1(&self) -> String {
        self.formula
            .as_ref()
            .and_then(|formula| formula.r1c1.flatten())
            .unwrap_or_default()
            .to_owned()
    }
}

impl Entry<11> for ReadCellEntry<'_> {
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
            address,
            cell: _,
            formula,
            hidden,
            locked,
            raw,
            sheet: _,
            style,
            kind,
            value,
        } = self;
        let [text, role, range, group] = formula
            .as_ref()
            .map(FormulaEntry::fields)
            .unwrap_or_default();
        [
            address.clone(),
            (*kind).to_owned(),
            value.text(),
            raw.unwrap_or_default().to_owned(),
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

/// One `get` target and the cell it read.
struct CellEntry<'a> {
    /// The operand exactly as it was given.
    target: &'a str,
    /// The defined name the operand went through, in the package's own
    /// spelling, or `null` when the operand was an address.
    name: Option<&'a str>,
    /// The cell and what it holds: the same keys `cells` answers each cell
    /// with, beside the two.
    cell: ReadCellEntry<'a>,
}

impl<'a> CellEntry<'a> {
    fn of(report: &'a CellReport, r1c1: bool) -> Self {
        CellEntry {
            target: &report.target,
            name: report.name.as_deref(),
            cell: ReadCellEntry::of(&report.cell, r1c1),
        }
    }
}

/// The cell's keys and the two of the target's, all in the one order.
impl Serialize for CellEntry<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let CellEntry { target, name, cell } = self;
        let ReadCellEntry {
            address,
            cell,
            formula,
            hidden,
            locked,
            raw,
            sheet,
            style,
            kind,
            value,
        } = cell;
        let mut out = serializer.serialize_struct("CellEntry", 12)?;
        out.serialize_field("address", address)?;
        out.serialize_field("cell", cell)?;
        out.serialize_field("formula", formula)?;
        out.serialize_field("hidden", hidden)?;
        out.serialize_field("locked", locked)?;
        out.serialize_field("name", name)?;
        out.serialize_field("raw", raw)?;
        out.serialize_field("sheet", sheet)?;
        out.serialize_field("style", style)?;
        out.serialize_field("target", target)?;
        out.serialize_field("type", kind)?;
        out.serialize_field("value", value)?;
        out.end()
    }
}

impl Entry<13> for CellEntry<'_> {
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
            (*target).to_owned(),
            name.unwrap_or_default().to_owned(),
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

/// An entry's row, with the R1C1 column on the end where `r1c1` asked for
/// it, and the columns that row goes under: the one place the column and its
/// header are added together.
fn with_r1c1<const N: usize, E: Entry<N>>(
    entry: &E,
    r1c1: Option<&ReadCellEntry<'_>>,
) -> Vec<String> {
    let mut row = entry.row().to_vec();
    if let Some(cell) = r1c1 {
        row.push(cell.r1c1());
    }
    row
}

/// The headers of `E`'s rows, with the R1C1 column's last where `r1c1`
/// asked for it.
fn headers_with_r1c1<const N: usize, E: Entry<N>>(
    r1c1: bool,
    with: &'static [&'static str],
) -> &'static [&'static str] {
    debug_assert_eq!(with.len(), N + 1, "one column more than the entry's");
    match r1c1 {
        false => &E::HEADERS,
        true => with,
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

/// The payload of `get --json`: the cells read, held as they were read, and
/// whether each formula's R1C1 form was asked for.
struct Cells {
    reports: Vec<CellReport>,
    r1c1: bool,
}

impl Serialize for Cells {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("Cells", 1)?;
        out.serialize_field(
            "cells",
            &Lazily(|| {
                self.reports
                    .iter()
                    .map(|report| CellEntry::of(report, self.r1c1))
            }),
        )?;
        out.end()
    }
}

/// What `get` answers: one cell per target, in the order the targets were
/// given.
/// Under `r1c1`, each formula carries its R1C1 form, and each row ends with it.
pub fn cells(reports: Vec<CellReport>, r1c1: bool) -> Result<Answer> {
    let headers = headers_with_r1c1::<13, CellEntry>(r1c1, &GET_R1C1_HEADERS);
    Ok(Answer::table(Cells { reports, r1c1 }, headers, |payload| {
        Box::new(payload.reports.iter().map(|report| {
            let entry = CellEntry::of(report, payload.r1c1);
            with_r1c1(&entry, payload.r1c1.then_some(&entry.cell))
        }))
    }))
}

/// The payload of `cells --json`: the sheets read, held as they were read,
/// and whether each formula's R1C1 form was asked for.
struct SheetsOfCells {
    reports: Vec<SheetReport>,
    r1c1: bool,
}

impl Serialize for SheetsOfCells {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("SheetsOfCells", 1)?;
        out.serialize_field(
            "sheets",
            &Lazily(|| {
                self.reports.iter().map(|report| SheetCellsEntry {
                    report,
                    r1c1: self.r1c1,
                })
            }),
        )?;
        out.end()
    }
}

/// One sheet's block of `cells --json`.
struct SheetCellsEntry<'a> {
    report: &'a SheetReport,
    r1c1: bool,
}

/// `cells` is every occupied cell, in the order the part holds them;
/// `extent` the smallest rectangle covering them, as `A1:AF44`, or `B2` for
/// one cell, `null` where the sheet holds no occupied cell; `protected`
/// whether the sheet is protected, so that its locked cells cannot be edited;
/// and `sheet` the sheet, in the package's own spelling. Neither the extent
/// nor the protection has a column in the rows.
impl Serialize for SheetCellsEntry<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let SheetReport {
            sheet,
            extent,
            protected,
            cells,
        } = self.report;
        let mut out = serializer.serialize_struct("SheetCellsEntry", 4)?;
        out.serialize_field(
            "cells",
            &Lazily(|| cells.iter().map(|cell| ReadCellEntry::of(cell, self.r1c1))),
        )?;
        out.serialize_field("extent", extent)?;
        out.serialize_field("protected", protected)?;
        out.serialize_field("sheet", sheet)?;
        out.end()
    }
}

/// What `cells` answers: one block per sheet named, in the order they were
/// named. The rows are the cells alone, one after another: a sheet's extent
/// has no row, because every row is as wide as the columns, and the address
/// says which sheet a cell is on. Under `r1c1`, as for [`cells`].
pub fn sheet_cells(reports: Vec<SheetReport>, r1c1: bool) -> Result<Answer> {
    let headers = headers_with_r1c1::<11, ReadCellEntry>(r1c1, &CELLS_R1C1_HEADERS);
    Ok(Answer::table(
        SheetsOfCells { reports, r1c1 },
        headers,
        |payload| {
            Box::new(
                payload
                    .reports
                    .iter()
                    .flat_map(|report| &report.cells)
                    .map(|cell| {
                        let entry = ReadCellEntry::of(cell, payload.r1c1);
                        with_r1c1(&entry, payload.r1c1.then_some(&entry))
                    }),
            )
        },
    ))
}

/// The payload of `merged --json`.
#[derive(Serialize)]
struct SheetsOfAreas {
    sheets: Vec<SheetAreasEntry>,
}

#[derive(Serialize)]
struct SheetAreasEntry {
    /// Every merged area, in the order the part declares them; empty where
    /// it declares none.
    areas: Vec<AreaEntry>,
    /// The sheet, in the package's own spelling.
    sheet: String,
}

/// One merged area. An object rather than the bare range, so that a field
/// can be added to it without retyping the list (ADR-0009).
#[derive(Serialize)]
struct AreaEntry {
    /// The area's top-left cell, which holds what the area shows, quoted as
    /// a reference: what `get` would accept back.
    anchor: String,
    /// The area as the part spells it, such as `B2:C3`, in upper case and
    /// without `$`; one cell alone where the part gives one.
    area: String,
    /// The sheet, which the envelope carries once on the block and a row
    /// has to say for itself.
    #[serde(skip)]
    sheet: String,
}

impl Entry<3> for AreaEntry {
    const HEADERS: [&'static str; 3] = ["SHEET", "AREA", "ANCHOR"];

    fn row(&self) -> [String; 3] {
        let AreaEntry {
            anchor,
            area,
            sheet,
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
            areas: report
                .areas
                .iter()
                .map(|area| AreaEntry {
                    anchor: Address {
                        sheet: report.sheet.clone(),
                        cell: area.anchor(),
                    }
                    .to_string(),
                    area: area.a1(),
                    sheet: report.sheet.clone(),
                })
                .collect(),
            sheet: report.sheet.clone(),
        })
        .collect();
    Ok(Answer::table(
        SheetsOfAreas { sheets },
        &AreaEntry::HEADERS,
        |payload| {
            Box::new(
                payload
                    .sheets
                    .iter()
                    .flat_map(|block| rows_of(&block.areas)),
            )
        },
    ))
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
    /// Whether a blank cell passes; false where the part says nothing.
    allow_blank: bool,
    /// The first formula's text, or `null` where there is none.
    formula1: Option<String>,
    /// The second formula's text, or `null` where there is none.
    formula2: Option<String>,
    /// The operator as spelled, such as `between`, or `null` where the part
    /// spells none.
    operator: Option<String>,
    /// Each area the validation covers, as spelled and in the order spelled.
    ranges: Vec<String>,
    /// The sheet, which the envelope carries once on the block and a row
    /// has to say for itself.
    #[serde(skip)]
    sheet: String,
    /// `plain` or `x14`: which of the part's two places declared it.
    source: &'static str,
    /// `list`, `whole`, `decimal`, `date`, `time`, `textLength`, `custom`
    /// or `none`, the last where the part spells no type.
    #[serde(rename = "type")]
    kind: String,
}

impl ValidationEntry {
    fn of(sheet: &str, validation: &Validation) -> Self {
        ValidationEntry {
            allow_blank: validation.allow_blank,
            formula1: validation.formula1.clone(),
            formula2: validation.formula2.clone(),
            operator: validation.operator.clone(),
            ranges: validation.ranges.clone(),
            sheet: sheet.to_owned(),
            source: validation.source.as_str(),
            kind: validation.kind.clone(),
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
            allow_blank,
            formula1,
            formula2,
            operator,
            ranges,
            sheet,
            source,
            kind,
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
    Ok(Answer::table(
        SheetsOfValidations { sheets },
        &ValidationEntry::HEADERS,
        |payload| {
            Box::new(
                payload
                    .sheets
                    .iter()
                    .flat_map(|block| rows_of(&block.validations)),
            )
        },
    ))
}

/// The payload of `formulas --json`.
#[derive(Serialize)]
struct SheetsOfFormulas {
    sheets: Vec<SheetFormulasEntry>,
}

#[derive(Serialize)]
struct SheetFormulasEntry {
    /// Every distinct formula, in the order each was first met in part
    /// order; empty where the sheet holds no formula.
    formulas: Vec<DistinctFormulaEntry>,
    /// The sheet, in the package's own spelling.
    sheet: String,
}

/// One distinct formula of a sheet.
#[derive(Serialize)]
struct DistinctFormulaEntry {
    /// How many cells of the sheet hold it.
    count: u64,
    /// The first cell holding the formula, in part order, quoted as a
    /// reference: what `get` would accept back.
    first: String,
    /// The R1C1 form, or `null` for a formula with none, which is then
    /// told apart by its text.
    r1c1: Option<String>,
    /// The sheet, which the envelope carries once on the block and a row
    /// has to say for itself.
    #[serde(skip)]
    sheet: String,
    /// The A1 text at `first`, without a leading `=`; a shared child's is
    /// its master's.
    text: String,
}

impl Entry<5> for DistinctFormulaEntry {
    const HEADERS: [&'static str; 5] = ["SHEET", "R1C1", "TEXT", "FIRST", "COUNT"];

    /// A form there is none of is an empty field.
    fn row(&self) -> [String; 5] {
        let DistinctFormulaEntry {
            count,
            first,
            r1c1,
            sheet,
            text,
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
            formulas: report
                .formulas
                .iter()
                .map(|formula| DistinctFormulaEntry {
                    count: formula.count,
                    first: Address {
                        sheet: report.sheet.clone(),
                        cell: formula.first,
                    }
                    .to_string(),
                    r1c1: formula.r1c1.clone(),
                    sheet: report.sheet.clone(),
                    text: formula.text.clone(),
                })
                .collect(),
            sheet: report.sheet.clone(),
        })
        .collect();
    Ok(Answer::table(
        SheetsOfFormulas { sheets },
        &DistinctFormulaEntry::HEADERS,
        |payload| {
            Box::new(
                payload
                    .sheets
                    .iter()
                    .flat_map(|block| rows_of(&block.formulas)),
            )
        },
    ))
}

/// The payload of a writing verb under `--json`.
#[derive(Serialize)]
struct WriteReport {
    /// Whether nothing was written because this was a dry run.
    dry_run: bool,
    /// One result per operation, in the order the operations were given.
    operations: Vec<OperationEntry>,
    /// Where the result was written, or would have been under a dry run.
    output: String,
    /// Which parts of the package the batch changed, added and removed.
    parts: PartsEntry,
}

#[derive(Serialize)]
struct OperationEntry {
    /// Both together, quoted as a reference: what `get` would accept back.
    /// `null` for an operation that names no cell.
    address: Option<String>,
    /// The cell in A1 form, or `null` for an operation that names no cell.
    cell: Option<String>,
    /// How many cells a range clear emptied, or a block or a formula written
    /// over a range changed. Carried by every entry of a report holding a
    /// range clear, a block or a formula written over a range, `null` on
    /// the others, so that every member of the list carries the keys the
    /// others do; absent from a report holding neither, which is every
    /// report written before there were range clears, written as it always
    /// was.
    #[serde(skip_serializing_if = "Option::is_none")]
    cells: Option<Option<usize>>,
    /// Whether the operation changed a byte. A write of the value already
    /// there did not.
    changed: bool,
    /// How many cells a block cleared by an empty field, carried by every
    /// entry of a report holding a block, `null` on the others.
    #[serde(skip_serializing_if = "Option::is_none")]
    cleared: Option<Option<usize>>,
    /// How many formulas a range clear took out, or a block or a formula
    /// written over a range replaced, carried as `cells` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    formulas: Option<Option<usize>>,
    /// How many cells a block put in, carried as `cleared` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    inserted: Option<Option<usize>>,
    /// The defined name the operand went through, in the package's own
    /// spelling, or `null` when the operand was an address.
    name: Option<String>,
    /// What a write asking to promote came to, and `null` on every other
    /// entry of a report that holds one; absent from a report holding none,
    /// as `strings` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    promoted: Option<Option<PromotedEntry>>,
    /// The sheet, in the package's own spelling, or `null` for an operation
    /// that names no cell.
    sheet: Option<String>,
    /// The operand exactly as it was given, or `null` for an operation that
    /// names none: the calculation flag is the workbook's, not a cell's.
    target: Option<String>,
    /// How many unused strings a `strings.blank` emptied, and `null` on
    /// every other entry of a report that holds one. A report holding none
    /// carries no such key at all, so that no batch without one answers
    /// differently for its being here.
    #[serde(skip_serializing_if = "Option::is_none")]
    strings: Option<Option<usize>>,
    /// How many cells a block wrote a value into, carried as `cleared` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    written: Option<Option<usize>>,
}

/// What a promotion came to: the cell promoted and the range it is now
/// the master over; `range` `null` where it became a plain formula, being
/// the one member left; both `null` where no member was left to promote.
#[derive(Serialize)]
struct PromotedEntry {
    cell: Option<String>,
    range: Option<String>,
}

impl From<Promoted> for PromotedEntry {
    fn from(promoted: Promoted) -> Self {
        let (cell, range) = match promoted {
            Promoted::Shared { cell, range } => (Some(cell.a1()), Some(range.a1())),
            Promoted::Plain { cell } => (Some(cell.a1()), None),
            Promoted::Nothing => (None, None),
        };
        PromotedEntry { cell, range }
    }
}

#[derive(Serialize)]
struct PartsEntry {
    /// The parts the batch created.
    added: Vec<String>,
    /// The parts whose bytes differ from the ones read, in path order.
    changed: Vec<String>,
    /// The parts the batch removed.
    removed: Vec<String>,
}

/// What a writing verb answers: one row per operation, in the order the
/// operations were given. What the envelope says about the parts and the
/// output path has no row of its own: the stable interface is `--json`.
impl OperationEntry {
    /// `ranged` is whether the report holds a range clear or a block, and
    /// so whether every entry carries `cells` and `formulas`; `blocked` is
    /// whether it holds a block, and so whether every entry carries a
    /// block's counts; `blanking` is whether it holds a `strings.blank`, and
    /// so whether every entry carries `strings`.
    ///
    /// A range clear or a block is reported by its range, top-left first,
    /// where a cell would be, in the address column and the cell column
    /// alike, so that its row is as wide as any other.
    /// `promoting` is whether it holds a write asking to promote, and so
    /// whether every entry carries `promoted`.
    fn of(
        operation: &OperationReport,
        ranged: bool,
        blocked: bool,
        blanking: bool,
        promoting: bool,
    ) -> Self {
        let at = operation.address.as_ref();
        // What each kind of operation counts: its range, the cells it changed
        // and the formulas it took out, for one that covers a range.
        let covered = match &operation.detail {
            Detail::Range(range) => {
                Some((range.address(), range.area, range.cells, range.formulas))
            }
            Detail::Block(block) => {
                Some((block.address(), block.area, block.cells(), block.formulas))
            }
            Detail::Nothing | Detail::Promoted(_) | Detail::Strings(_) => None,
        };
        let block = match &operation.detail {
            Detail::Block(block) => Some(block),
            _ => None,
        };
        let promoted = match operation.detail {
            Detail::Promoted(promoted) => Some(PromotedEntry::from(promoted)),
            _ => None,
        };
        let strings = match operation.detail {
            Detail::Strings(strings) => Some(strings),
            _ => None,
        };
        let of_block = |count: fn(&Block) -> usize| blocked.then(|| block.map(count));
        OperationEntry {
            address: match &covered {
                Some((address, ..)) => Some(address.clone()),
                None => at.map(ToString::to_string),
            },
            cell: match &covered {
                Some((_, area, ..)) => Some(area.a1()),
                None => at.map(|address| address.cell.a1()),
            },
            cells: ranged.then(|| covered.as_ref().map(|(_, _, cells, _)| *cells)),
            changed: operation.changed,
            cleared: of_block(|block| block.cleared),
            formulas: ranged.then(|| covered.as_ref().map(|(.., formulas)| *formulas)),
            inserted: of_block(|block| block.inserted),
            name: operation.name.clone(),
            promoted: promoting.then_some(promoted),
            sheet: at.map(|address| address.sheet.clone()),
            target: operation.target.clone(),
            strings: blanking.then_some(strings),
            written: of_block(|block| block.written),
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
            address,
            cell: _,
            cells: _,
            changed,
            cleared: _,
            formulas: _,
            inserted: _,
            name,
            promoted: _,
            sheet: _,
            target,
            strings: _,
            written: _,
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
    // A report holding a range clear or a block carries its counts on every
    // entry, in the envelope alone. A report holding a `strings.blank`
    // carries `strings` on every entry and in a column of its own. One
    // holding none is laid out exactly as it was before there were counts.
    let holds = |is: fn(&Detail) -> bool| {
        let mut operations = report.operations.iter();
        operations.any(|operation| is(&operation.detail))
    };
    let blocked = holds(|detail| matches!(detail, Detail::Block(_)));
    let ranged = blocked || holds(|detail| matches!(detail, Detail::Range(_)));
    let blanking = holds(|detail| matches!(detail, Detail::Strings(_)));
    let promoting = holds(|detail| matches!(detail, Detail::Promoted(_)));
    let payload = WriteReport {
        dry_run: report.dry_run,
        operations: report
            .operations
            .iter()
            .map(|operation| OperationEntry::of(operation, ranged, blocked, blanking, promoting))
            .collect(),
        output: report.output.display().to_string(),
        parts: PartsEntry {
            added: report.parts.added.clone(),
            changed: report.parts.changed.clone(),
            removed: report.parts.removed.clone(),
        },
    };
    match blanking {
        false => Ok(Answer::table(
            payload,
            &OperationEntry::HEADERS,
            |payload| rows_of(&payload.operations),
        )),
        true => Ok(Answer::table(payload, &COUNTED_HEADERS, |payload| {
            Box::new(payload.operations.iter().map(|entry| {
                let mut row = entry.row().to_vec();
                row.push(
                    entry
                        .strings
                        .flatten()
                        .map_or_else(String::new, |n| n.to_string()),
                );
                row
            }))
        })),
    }
}

/// The columns of a writing verb whose batch blanks unused strings.
const COUNTED_HEADERS: [&str; 5] = ["TARGET", "NAME", "ADDRESS", "CHANGED", "STRINGS"];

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
    Ok(Answer::table(
        Calculation { full_calc_on_load },
        &CALC_HEADERS,
        |payload| Box::new(std::iter::once(vec![payload.full_calc_on_load.to_string()])),
    ))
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
    value: PropertyValue,
}

/// A property's value as JSON writes it.
struct PropertyValue(properties::Value);

impl Serialize for PropertyValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match &self.0 {
            properties::Value::Text(text) | properties::Value::Moment(text) => {
                serializer.serialize_str(text)
            }
            properties::Value::Integer(number) => serializer.serialize_i64(*number),
            properties::Value::Real(number) => number_json(*number).serialize(serializer),
            properties::Value::Bool(yes) => serializer.serialize_bool(*yes),
        }
    }
}

impl PropertyValue {
    /// The same value as the table spells it, worked out from the one value
    /// for the reason [`CellValue::text`] is.
    fn text(&self) -> String {
        match &self.0 {
            properties::Value::Text(text) | properties::Value::Moment(text) => text.clone(),
            properties::Value::Integer(number) => number.to_string(),
            properties::Value::Real(number) => number_text(*number),
            properties::Value::Bool(yes) => yes.to_string(),
        }
    }
}

impl PropertyEntry {
    fn of(property: &Property) -> Self {
        PropertyEntry {
            name: property.name.clone(),
            kind: property.variant.clone(),
            value: PropertyValue(property.value.clone()),
        }
    }
}

impl Entry<3> for PropertyEntry {
    const HEADERS: [&'static str; 3] = ["NAME", "TYPE", "VALUE"];

    fn row(&self) -> [String; 3] {
        let PropertyEntry { name, kind, value } = self;
        [name.clone(), kind.clone(), value.text()]
    }
}

/// What `props get` answers: every custom document property, in the order the
/// package holds them.
pub fn properties(found: &[Property]) -> Result<Answer> {
    let properties: Vec<PropertyEntry> = found.iter().map(PropertyEntry::of).collect();
    Ok(Answer::table(
        Properties { properties },
        &PropertyEntry::HEADERS,
        |payload| rows_of(&payload.properties),
    ))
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
    let answer = Answer::table(
        Comparison {
            identical: found.identical,
            parts: found.parts.iter().map(DifferenceEntry::of).collect(),
        },
        &DifferenceEntry::HEADERS,
        |payload| rows_of(&payload.parts),
    );
    Ok(match in_the_exit_code && !found.identical {
        true => answer.exiting(EXIT_DIFFERENT),
        false => answer,
    })
}

/// The payload of `help --json`.
#[derive(Serialize)]
struct HelpTopic {
    /// The whole of what it says, newlines and all.
    text: String,
    /// The topic asked for, as it is asked for.
    topic: &'static str,
}

/// What `help` answers: the topic's text, which is the same text in both
/// shapes because a topic is prose rather than a list of things.
pub fn topic(topic: Topic) -> Result<Answer> {
    let text = topic.text();
    let line = text.trim_end().to_owned();
    Ok(Answer::sentence(
        HelpTopic {
            text,
            topic: topic.as_str(),
        },
        line,
    ))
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
    Ok(Answer::sentence(
        Version { version },
        format!("xlsplice {version}"),
    ))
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

    /// The keys of a `get` cell, the two of the target's among the cell's
    /// own, in the order the envelope has always written them: alphabetical,
    /// which is what `serde_json::Value`'s sorted maps gave before #77 and
    /// what this module now writes by hand. The R1C1 form sits inside the
    /// formula, between its group and its range.
    #[test]
    fn a_cells_keys_come_out_in_the_order_they_always_have() {
        let mut report = holding(Value::Number(2.5));
        report.name = Some("Rate".to_owned());
        report.cell.raw = Some("2.5".to_owned());
        report.cell.formula = Some(Formula {
            text: "A1*2".to_owned(),
            role: crate::worksheet::FormulaRole::Plain,
            range: None,
            group: None,
            r1c1: Some("RC[-1]*2".to_owned()),
        });
        let mut written = Vec::new();

        cells(vec![report], true)
            .expect("a cell answers")
            .envelope(JsonStyle::Compact, &mut written)
            .expect("memory takes every byte");

        assert_eq!(
            String::from_utf8(written).expect("UTF-8"),
            r#"{"ok":true,"schema_version":1,"cells":[{"address":"Sheet1!A1","cell":"A1","#
                .to_owned()
                + r#""formula":{"group":null,"r1c1":"RC[-1]*2","range":null,"role":"plain","text":"A1*2"},"#
                + r#""hidden":false,"locked":true,"name":"Rate","raw":"2.5","sheet":"Sheet1","#
                + r#""style":null,"target":"Sheet1!A1","type":"n","value":2.5}]}"#
        );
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
