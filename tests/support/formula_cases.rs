//! The formula cases of `tests/formula-cases.json` (#136): the file read
//! into cases, and each case built as a package. The formula cases suite
//! holds `formulas` and `cells --r1c1` to them, and the oracle suite asks
//! Excel for each cell's R1C1 form (#142), so both build one package from
//! one case here.
#![allow(dead_code)]

use std::collections::HashMap;

use serde::Deserialize;

use super::container::{CONTENT_TYPES, SHEET1, WORKBOOK, WORKBOOK_RELS};
use super::workspace::{
    Copied, FEATURE_CONTENT_TYPES_XML, WORKBOOK_RELS_XML, built, feature_workbook,
};
use xlsplice::reference::Cell;

/// The published file.
pub const PUBLISHED: &str = include_str!("../formula-cases.json");

/// The one version of the format the suites read.
pub const VERSION: u32 = 1;

/// The sheet every case is built as.
pub const SHEET: &str = "Inputs";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Published {
    version: u32,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub name: String,
    /// Where the expected answer comes from. Read by people, and required
    /// of every case by being a field with no default.
    #[serde(rename = "why")]
    _why: String,
    #[serde(default)]
    needs_roles: bool,
    pub cells: Vec<CaseCell>,
    pub distinct: Vec<Vec<String>>,
}

/// One cell of a case: where it is, its A1 text, and its role where it has
/// one. A shared formula's child carries no text, as in the package.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseCell {
    pub at: String,
    formula: Option<String>,
    #[serde(default)]
    role: Role,
    group: Option<u32>,
    range: Option<String>,
    #[serde(rename = "ref")]
    array_ref: Option<String>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[default]
    Plain,
    SharedMaster,
    SharedChild,
    Array,
}

impl CaseCell {
    /// The field `name` of this cell, which its role cannot do without.
    fn needed<T: Copy>(&self, field: Option<T>, name: &str) -> Result<T, String> {
        field.ok_or_else(|| format!("{} has no `{name}`", self.at))
    }

    /// The formula element the package holds for this cell.
    fn formula_element(&self) -> Result<String, String> {
        let text = || {
            let text = self.needed(self.formula.as_deref(), "formula")?;
            Ok::<_, String>(
                text.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;"),
            )
        };
        Ok(match self.role {
            Role::Plain => format!("<f>{}</f>", text()?),
            Role::SharedMaster => format!(
                r#"<f t="shared" ref="{}" si="{}">{}</f>"#,
                self.needed(self.range.as_deref(), "range")?,
                self.needed(self.group, "group")?,
                text()?
            ),
            Role::SharedChild => format!(
                r#"<f t="shared" si="{}"/>"#,
                self.needed(self.group, "group")?
            ),
            Role::Array => format!(
                r#"<f t="array" ref="{}">{}</f>"#,
                self.needed(self.array_ref.as_deref(), "ref")?,
                text()?
            ),
        })
    }
}

/// The worksheet part of `case`, or what is wrong with the case as written:
/// its cells out of part order, a role missing a field, or a `needs_roles`
/// that does not say what its cells hold.
pub fn sheet_of(case: &Case) -> Result<String, String> {
    let mut rows = String::new();
    let mut last = None;
    for cell in &case.cells {
        let at = Cell::parse(&cell.at).ok_or_else(|| format!("`{}` is not a cell", cell.at))?;
        let here = (at.row(), at.column());
        if last.is_some_and(|last| last >= here) {
            return Err(
                "its cells are not in part order: list them row by row and left to right, \
                 each once"
                    .to_owned(),
            );
        }
        if last.map(|(row, _)| row) != Some(at.row()) {
            if last.is_some() {
                rows.push_str("</row>");
            }
            rows.push_str(&format!(r#"<row r="{}">"#, at.row()));
        }
        rows.push_str(&format!(
            r#"<c r="{}">{}<v>0</v></c>"#,
            cell.at,
            cell.formula_element()?
        ));
        last = Some(here);
    }
    if last.is_some() {
        rows.push_str("</row>");
    }

    let roles = case.cells.iter().any(|cell| cell.role != Role::Plain);
    if roles != case.needs_roles {
        return Err(format!(
            "`needs_roles` is {} where its cells say {roles}",
            case.needs_roles
        ));
    }
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#
    ))
}

/// The cases of `file`, or a sentence saying why the file cannot be read: it
/// is not in the format, or it is a version the suites do not read.
pub fn read(file: &str) -> Result<Vec<Case>, String> {
    let published: Published = serde_json::from_str(file)
        .map_err(|err| format!("The file is not in the format: {err}."))?;
    if published.version != VERSION {
        return Err(format!(
            "The file is version {} and this suite reads version {VERSION}.",
            published.version
        ));
    }
    Ok(published.cases)
}

/// `case` built as a package: its cells, and nothing else, on the sheet
/// [`SHEET`] of the feature package, which also holds everything a case's
/// formula names ([`NAMED`]). What is wrong with the case as written comes
/// back as [`sheet_of`] says it.
pub fn package_of(case: &Case) -> Result<Copied, String> {
    let sheet = sheet_of(case)?;
    Ok(built("formula-case", move |w| {
        let base = w.feature_package("base.xlsx");
        let mut like = w.like("case.xlsx", &base).with_part(SHEET1, &sheet);
        for (part, text) in named_parts() {
            like = like.with_part(&part, &text);
        }
        like.written()
    }))
}

/// What the cases' formulas name, which the package each case is built in
/// holds, so that Excel reads each name as the case means it (#142): the
/// sheets `Sheet2`, `Sheet3`, `My Sheet`, `Year's` and `A1`; the defined
/// names `A1_rate` and `A3_rate`; the table `Sales`, whose columns are `Q1`,
/// `Q2` and `Q3`, on `Sheet2`; and two other workbooks, `[1]` and `[2]`, each
/// with a `Sheet1`. Without them Excel opened a sheet it did not hold as a
/// link to another workbook, made `Sales[Q1]` into `#REF!`, and came to Repair
/// over `[1]`, on Excel for Mac 16.118 on 2026-12-19.
///
/// A case added to the file that names something else adds it here.
pub const NAMED: [&str; 5] = ["Sheet2", "Sheet3", "My Sheet", "Year's", "A1"];

/// A worksheet with nothing in it, for each of [`NAMED`] but `Sheet2`.
const EMPTY_SHEET: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#;

/// `Sheet2`, holding the table `Sales` over `A1:C3`, its header naming the
/// columns.
const SALES_SHEET: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Q1</t></is></c><c r="B1" t="inlineStr"><is><t>Q2</t></is></c><c r="C1" t="inlineStr"><is><t>Q3</t></is></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c><c r="C2"><v>3</v></c></row><row r="3"><c r="A3"><v>4</v></c><c r="B3"><v>5</v></c><c r="C3"><v>6</v></c></row></sheetData><tableParts count="1"><tablePart r:id="rId1"/></tableParts></worksheet>"#;

const SALES_TABLE: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" id="1" name="Sales" displayName="Sales" ref="A1:C3" totalsRowShown="0"><autoFilter ref="A1:C3"/><tableColumns count="3"><tableColumn id="1" name="Q1"/><tableColumn id="2" name="Q2"/><tableColumn id="3" name="Q3"/></tableColumns><tableStyleInfo name="TableStyleMedium2" showFirstColumn="0" showLastColumn="0" showRowStripes="1" showColumnStripes="0"/></table>"#;

const SALES_SHEET_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/table" Target="../tables/table1.xml"/></Relationships>"#;

/// The parts that add [`NAMED`] to the feature package: its workbook, its
/// relationships and its content types with them, and the parts they name.
/// The feature package's own sheets keep their ids, and the shared strings
/// keep `rId4`, so the new relationships start at `rId5`.
fn named_parts() -> Vec<(String, String)> {
    let worksheet = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet";
    let sheet_type = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
    let mut sheets = String::new();
    let mut rels = String::new();
    let mut types = String::new();
    let mut parts = Vec::new();
    for (at, name) in NAMED.iter().enumerate() {
        let (number, id) = (at + 4, at + 5);
        let name = name.replace('\'', "&apos;");
        sheets.push_str(&format!(
            r#"<sheet name="{name}" sheetId="{number}" r:id="rId{id}"/>"#
        ));
        rels.push_str(&format!(
            r#"<Relationship Id="rId{id}" Type="{worksheet}" Target="worksheets/sheet{number}.xml"/>"#
        ));
        types.push_str(&format!(
            r#"<Override PartName="/xl/worksheets/sheet{number}.xml" ContentType="{sheet_type}"/>"#
        ));
        let text = match at {
            0 => SALES_SHEET,
            _ => EMPTY_SHEET,
        };
        parts.push((format!("xl/worksheets/sheet{number}.xml"), text.to_owned()));
    }
    parts.push((
        "xl/worksheets/_rels/sheet4.xml.rels".to_owned(),
        SALES_SHEET_RELS.to_owned(),
    ));
    parts.push(("xl/tables/table1.xml".to_owned(), SALES_TABLE.to_owned()));
    types.push_str(
        r#"<Override PartName="/xl/tables/table1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/>"#,
    );

    let mut references = String::new();
    for (link, target) in [(1, "first.xlsx"), (2, "second.xlsx")] {
        let id = NAMED.len() + 4 + link;
        references.push_str(&format!(r#"<externalReference r:id="rId{id}"/>"#));
        rels.push_str(&format!(
            r#"<Relationship Id="rId{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLink" Target="externalLinks/externalLink{link}.xml"/>"#
        ));
        types.push_str(&format!(
            r#"<Override PartName="/xl/externalLinks/externalLink{link}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml"/>"#
        ));
        parts.push((
            format!("xl/externalLinks/externalLink{link}.xml"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<externalLink xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><externalBook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="rId1"><sheetNames><sheetName val="Sheet1"/></sheetNames><sheetDataSet><sheetData sheetId="0"><row r="1"><cell r="A1"><v>{link}</v></cell></row></sheetData></sheetDataSet></externalBook></externalLink>"#
            ),
        ));
        parts.push((
            format!("xl/externalLinks/_rels/externalLink{link}.xml.rels"),
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLinkPath" Target="{target}" TargetMode="External"/></Relationships>"#
            ),
        ));
    }

    let workbook = once(
        &feature_workbook(),
        "</sheets>\n  <definedNames>",
        &format!(
            "{sheets}</sheets><externalReferences>{references}</externalReferences>\n  \
             <definedNames><definedName name=\"A1_rate\">0.1</definedName>\
             <definedName name=\"A3_rate\">0.3</definedName>"
        ),
    );
    parts.push((WORKBOOK.to_owned(), workbook));
    parts.push((
        WORKBOOK_RELS.to_owned(),
        once(
            WORKBOOK_RELS_XML,
            "</Relationships>",
            &format!("{rels}</Relationships>"),
        ),
    ));
    parts.push((
        CONTENT_TYPES.to_owned(),
        once(
            FEATURE_CONTENT_TYPES_XML,
            "</Types>",
            &format!("{types}</Types>"),
        ),
    ));
    parts
}

/// `text` with `from`, which it holds exactly once, become `to`.
fn once(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from} is in the text once");
    text.replacen(from, to, 1)
}

/// Whether `forms`, an R1C1 form for each cell, groups the cells as `case`
/// expects: every cell of one distinct formula has one form, and no two
/// distinct formulas have the same. Where it does not, the sentence names the
/// cells and `by`, what gave the forms.
pub fn grouped(case: &Case, forms: &HashMap<String, String>, by: &str) -> Result<(), String> {
    let mut seen: HashMap<&str, &str> = HashMap::new();
    for cells in &case.distinct {
        let first = cells[0].as_str();
        let Some(form) = forms.get(first) else {
            return Err(format!("{by} gave {first} no R1C1 form"));
        };
        if let Some(other) = cells.iter().find(|at| forms.get(*at) != Some(form)) {
            return Err(format!(
                "{by} gave {other} another form than {first}, which the case expects it to \
                 be one distinct formula with"
            ));
        }
        if let Some(earlier) = seen.insert(form, first) {
            return Err(format!(
                "{by} gave {first} and {earlier} the one form `{form}`, where the case expects \
                 two distinct formulas"
            ));
        }
    }
    Ok(())
}
