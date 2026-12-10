//! Contract tests for sheets whose part is not a worksheet (#51, #59).
//!
//! A chartsheet or a dialog sheet is a sheet the package has, and a valid
//! one, but it holds no cells. Naming one is the caller's mistake, not the
//! package's, so every verb that resolves a sheet to its cells refuses it,
//! the same way, and says what the sheet is. A macro sheet does hold cells,
//! but not ones xlsplice reads, so it is refused the same way; and `sheets`
//! says which kind each sheet is, so a caller can tell before naming one.
//!
//! The packages are built here rather than saved from Excel: the feature
//! package with one more sheet, reached by a relationship of another type.

mod support;

use std::path::PathBuf;

use serde_json::json;
use support::container::{WORKBOOK, WORKBOOK_RELS, assert_same_bytes};
use support::library::{envelope, in_text, targets, under_json};
use support::workspace::{
    Copied, FEATURE_CONTENT_TYPES_XML, WORKBOOK_RELS_XML, Workspace, built, feature_workbook,
};
use xlsplice::batch::{Destination, WriteType};
use xlsplice::render::Rendered;
use xlsplice::verb::{self, Trace};

const CHARTSHEET: &str = "xl/chartsheets/sheet1.xml";
const ODD_SHEET: &str = "xl/worksheets/sheet4.xml";

/// The feature package with a fourth sheet, `Extra`, whose relationship has
/// the type `kind` and whose part at `part` holds `xml`.
fn with_extra_sheet(label: &str, kind: &str, part: &str, xml: &str) -> Copied {
    with_extra_sheets(label, &[("Extra", kind, part, xml)])
}

/// The feature package with one more sheet for each of `extras`, named and
/// reached by a relationship of the type given, whose part holds the XML
/// given.
fn with_extra_sheets(label: &str, extras: &[(&str, &str, &str, &str)]) -> Copied {
    let (mut sheets, mut relationships, mut overrides) =
        (String::new(), String::new(), String::new());
    for (at, (name, kind, part, _)) in extras.iter().enumerate() {
        let (id, number) = (9 + at, 4 + at);
        sheets.push_str(&format!(
            r#"<sheet name="{name}" sheetId="{number}" r:id="rId{id}"/>"#
        ));
        relationships.push_str(&format!(
            r#"<Relationship Id="rId{id}" Type="{kind}" Target="{}"/>"#,
            part.trim_start_matches("xl/")
        ));
        overrides.push_str(&format!(
            r#"<Override PartName="/{part}" ContentType="application/xml"/>"#
        ));
    }
    let workbook = feature_workbook().replace("</sheets>", &format!("{sheets}</sheets>"));
    let rels = WORKBOOK_RELS_XML.replace(
        "</Relationships>",
        &format!("{relationships}</Relationships>"),
    );
    let content_types =
        FEATURE_CONTENT_TYPES_XML.replace("</Types>", &format!("{overrides}</Types>"));
    built(label, |w: &Workspace| {
        let base = w.feature_package("base.xlsx");
        let mut package = w
            .like("extra.xlsx", &base)
            .with_part(support::container::CONTENT_TYPES, &content_types)
            .with_part(WORKBOOK, &workbook)
            .with_part(WORKBOOK_RELS, &rels);
        for (_, _, part, xml) in extras {
            package = package.with_part(part, xml);
        }
        package.written()
    })
}

fn chartsheet(label: &str) -> Copied {
    with_extra_sheet(
        label,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet",
        CHARTSHEET,
        r#"<chartsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"/></sheetViews></chartsheet>"#,
    )
}

/// A copy of `package` beside it, to hold the original bytes against.
fn kept(package: &Copied) -> PathBuf {
    let copy = package.beside("before.xlsx");
    std::fs::copy(&**package, &copy).expect("the test must be able to copy its package");
    copy
}

fn assert_refused_as(out: &Rendered, kind: &str) {
    assert_eq!(
        envelope(out)["error"]["code"],
        json!("refused"),
        "{}",
        out.stdout
    );
    let message = envelope(out)["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned();
    assert!(message.contains("'Extra'"), "{message}");
    assert!(message.contains(kind), "{message}");
}

#[test]
fn get_on_a_chartsheet_is_refused_and_names_what_the_sheet_is() {
    let package = chartsheet("get-chartsheet");

    let out = under_json(verb::get(&package, &targets(&["Extra!A1"]), &Trace::Off));

    assert_refused_as(&out, "chartsheet");
}

#[test]
fn set_and_clear_on_a_chartsheet_are_refused_and_write_nothing() {
    let package = chartsheet("write-chartsheet");
    let before = kept(&package);

    let set = under_json(verb::set(
        &package,
        "Extra!A1",
        WriteType::Number,
        "1",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    let clear = under_json(verb::clear(
        &package,
        "Extra!A1",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));

    assert_refused_as(&set, "chartsheet");
    assert_refused_as(&clear, "chartsheet");
    assert_same_bytes(&before, &package);
}

#[test]
fn a_batch_touching_a_chartsheet_is_refused_whole() {
    let package = chartsheet("apply-chartsheet");
    let before = kept(&package);
    let batch = package.workspace().file(
        "batch.json",
        br#"[
          {"op": "set", "target": "Inputs!A1", "type": "number", "value": "2"},
          {"op": "set", "target": "Extra!A1", "type": "number", "value": "1"}
        ]"#,
    );

    let out = under_json(verb::apply(
        &package,
        &batch,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));

    assert_refused_as(&out, "chartsheet");
    assert_same_bytes(&before, &package);
}

#[test]
fn cells_on_a_chartsheet_is_refused_rather_than_answered_with_no_cells() {
    let package = chartsheet("cells-chartsheet");

    let out = under_json(verb::cells(&package, &targets(&["Extra"]), &Trace::Off));

    assert_refused_as(&out, "chartsheet");
}

#[test]
fn merged_on_a_chartsheet_is_refused_rather_than_answered_with_no_areas() {
    let package = chartsheet("merged-chartsheet");

    let out = under_json(verb::merged(&package, &targets(&["Extra"]), &Trace::Off));

    assert_refused_as(&out, "chartsheet");
}

#[test]
fn formulas_on_a_chartsheet_is_refused_rather_than_answered_with_no_formulas() {
    let package = chartsheet("formulas-chartsheet");

    let out = under_json(verb::formulas(&package, &targets(&["Extra"]), &Trace::Off));

    assert_eq!(out.exit, 4, "{}", out.stdout);
    assert_refused_as(&out, "chartsheet");
}

#[test]
fn a_dialog_sheet_is_refused_the_same_way() {
    let package = with_extra_sheet(
        "dialogsheet",
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/dialogsheet",
        "xl/dialogsheets/sheet1.xml",
        r#"<dialogsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
    );

    let out = under_json(verb::get(&package, &targets(&["Extra!A1"]), &Trace::Off));

    assert_refused_as(&out, "dialogsheet");
}

/// A part the relationship calls a worksheet and that is not one is the
/// package disagreeing with itself, which is what `unreadable` is for.
#[test]
fn a_worksheet_part_that_is_not_a_worksheet_is_still_unreadable() {
    let package = with_extra_sheet(
        "odd-worksheet",
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet",
        ODD_SHEET,
        r#"<thing xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
    );

    let out = under_json(verb::get(&package, &targets(&["Extra!A1"]), &Trace::Off));

    assert_eq!(
        envelope(&out)["error"]["code"],
        json!("unreadable"),
        "{}",
        out.stdout
    );
}

/// The other sheets of a package holding a chartsheet read as they always
/// did: the refusal is about the sheet named, not the package.
#[test]
fn the_worksheets_beside_a_chartsheet_still_read() {
    let package = chartsheet("beside-chartsheet");

    let out = under_json(verb::get(&package, &targets(&["Inputs!A1"]), &Trace::Off));

    assert_eq!(out.exit, 0, "{}", out.stdout);
}

const MACRO_SHEET: &str = "xl/macrosheets/sheet1.xml";

/// A macro sheet's part: a `<sheetData>` like a worksheet's, under a root of
/// its own. It holds a cell, so a refusal that said otherwise would be
/// untrue.
const MACRO_SHEET_XML: &str = r#"<xm:macrosheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><sheetData><row r="1"><c r="A1"><f>RETURN()</f></c></row></sheetData></xm:macrosheet>"#;

const XL_MACRO_SHEET: &str = "http://schemas.microsoft.com/office/2006/relationships/xlMacrosheet";
const XL_INTL_MACRO_SHEET: &str =
    "http://schemas.microsoft.com/office/2006/relationships/xlIntlMacrosheet";

fn macro_sheet(label: &str, kind: &str) -> Copied {
    with_extra_sheet(label, kind, MACRO_SHEET, MACRO_SHEET_XML)
}

/// A refusal of a macro sheet, which must not say it holds no cells: it
/// does, and xlsplice does not read them.
fn assert_refused_as_a_macro_sheet(out: &Rendered) {
    assert_eq!(out.exit, 4, "{}", out.stdout);
    assert_refused_as(out, "macrosheet");
    let message = envelope(out)["error"]["message"].to_string();
    assert!(
        message.contains("holds no cells xlsplice reads"),
        "{message}"
    );
}

#[test]
fn every_read_on_a_macro_sheet_is_refused_and_names_what_the_sheet_is() {
    for kind in [XL_MACRO_SHEET, XL_INTL_MACRO_SHEET] {
        let package = macro_sheet("read-macrosheet", kind);

        let get = under_json(verb::get(&package, &targets(&["Extra!A1"]), &Trace::Off));
        let cells = under_json(verb::cells(&package, &targets(&["Extra"]), &Trace::Off));
        let merged = under_json(verb::merged(&package, &targets(&["Extra"]), &Trace::Off));
        let formulas = under_json(verb::formulas(&package, &targets(&["Extra"]), &Trace::Off));

        assert_refused_as_a_macro_sheet(&get);
        assert_refused_as_a_macro_sheet(&cells);
        assert_refused_as_a_macro_sheet(&merged);
        assert_refused_as_a_macro_sheet(&formulas);
    }
}

#[test]
fn every_write_to_a_macro_sheet_is_refused_and_writes_nothing() {
    for kind in [XL_MACRO_SHEET, XL_INTL_MACRO_SHEET] {
        let package = macro_sheet("write-macrosheet", kind);
        let before = kept(&package);
        let batch = package.workspace().file(
            "batch.json",
            br#"[
              {"op": "set", "target": "Inputs!A1", "type": "number", "value": "2"},
              {"op": "clear", "target": "Extra!A1"}
            ]"#,
        );

        let set = under_json(verb::set(
            &package,
            "Extra!A1",
            WriteType::Number,
            "1",
            false,
            &Destination::InPlace,
            false,
            &Trace::Off,
        ));
        let clear = under_json(verb::clear(
            &package,
            "Extra!A1",
            false,
            &Destination::InPlace,
            false,
            &Trace::Off,
        ));
        let apply = under_json(verb::apply(
            &package,
            &batch,
            false,
            &Destination::InPlace,
            false,
            &Trace::Off,
        ));

        assert_refused_as_a_macro_sheet(&set);
        assert_refused_as_a_macro_sheet(&clear);
        assert_refused_as_a_macro_sheet(&apply);
        assert_same_bytes(&before, &package);
    }
}

#[test]
fn the_worksheets_beside_a_macro_sheet_still_read() {
    let package = macro_sheet("beside-macrosheet", XL_MACRO_SHEET);

    let get = under_json(verb::get(&package, &targets(&["Inputs!A1"]), &Trace::Off));
    let cells = under_json(verb::cells(&package, &targets(&["Inputs"]), &Trace::Off));

    assert_eq!(get.exit, 0, "{}", get.stdout);
    assert_eq!(cells.exit, 0, "{}", cells.stdout);
}

/// The feature package's three worksheets, then one sheet of every other
/// kind.
fn every_kind(label: &str) -> Copied {
    with_extra_sheets(
        label,
        &[
            (
                "Chart",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet",
                CHARTSHEET,
                r#"<chartsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
            ),
            (
                "Dialog",
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/dialogsheet",
                "xl/dialogsheets/sheet1.xml",
                r#"<dialogsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
            ),
            ("Macro1", XL_MACRO_SHEET, MACRO_SHEET, MACRO_SHEET_XML),
            (
                "Macro2",
                XL_INTL_MACRO_SHEET,
                "xl/macrosheets/intlsheet1.xml",
                MACRO_SHEET_XML,
            ),
        ],
    )
}

#[test]
fn sheets_says_what_kind_each_sheet_is() {
    let package = every_kind("sheets-kinds");

    let out = under_json(verb::sheets(&package, &Trace::Off));

    assert_eq!(out.exit, 0, "{}", out.stdout);
    assert_eq!(
        envelope(&out)["sheets"],
        json!([
            {"name": "Inputs", "state": "visible", "kind": "worksheet"},
            {"name": "Notes", "state": "hidden", "kind": "worksheet"},
            {"name": "Parameters", "state": "veryHidden", "kind": "worksheet"},
            {"name": "Chart", "state": "visible", "kind": "chartsheet"},
            {"name": "Dialog", "state": "visible", "kind": "dialogsheet"},
            {"name": "Macro1", "state": "visible", "kind": "macrosheet"},
            {"name": "Macro2", "state": "visible", "kind": "macrosheet"},
        ])
    );
}

#[test]
fn sheets_says_each_kind_in_plain_text_too() {
    let package = every_kind("sheets-kinds-text");

    let out = in_text(verb::sheets(&package, &Trace::Off));

    assert_eq!(out.exit, 0, "{}", out.stderr);
    assert_eq!(
        out.stdout,
        "Inputs\tvisible\tworksheet\n\
         Notes\thidden\tworksheet\n\
         Parameters\tveryHidden\tworksheet\n\
         Chart\tvisible\tchartsheet\n\
         Dialog\tvisible\tdialogsheet\n\
         Macro1\tvisible\tmacrosheet\n\
         Macro2\tvisible\tmacrosheet\n"
    );
}

/// A relationship of a type that names no kind of sheet leaves the sheet a
/// worksheet, as resolution treats it, and its part to say for itself
/// whether it is one.
#[test]
fn sheets_calls_a_sheet_of_an_unknown_relationship_a_worksheet() {
    let package = with_extra_sheet(
        "sheets-unknown-kind",
        "http://example.com/relationships/somethingElse",
        ODD_SHEET,
        r#"<thing xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
    );

    let out = under_json(verb::sheets(&package, &Trace::Off));
    let get = under_json(verb::get(&package, &targets(&["Extra!A1"]), &Trace::Off));

    assert_eq!(envelope(&out)["sheets"][3]["kind"], json!("worksheet"));
    assert_eq!(envelope(&get)["error"]["code"], json!("unreadable"));
}
