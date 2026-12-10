//! Contract tests for cell and sheet protection on `cells` and `get` (#55).
//!
//! A template marks the cells it wants filled in as unlocked, and protects
//! the sheet so that nothing else can be typed over. So `cells` and `get`
//! say, for every cell, whether its format locks it and hides its formula,
//! and `cells` says, for every sheet, whether the sheet is protected.
//!
//! The packages are built here: the feature package with a styles part, and
//! an Inputs sheet whose cells carry one format each.

mod support;

use serde_json::json;
use support::container::{CONTENT_TYPES, SHEET1, SHEET2, WORKBOOK_RELS};
use support::library::{envelope, in_text, targets, under_json};
use support::workspace::{
    Copied, FEATURE_CONTENT_TYPES_XML, PROTECTION_SPELLINGS, WORKBOOK_RELS_XML, Workspace, built,
};
use xlsplice::verb::{self, Trace};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// Five cell formats. 0 says nothing about protection; 1 unlocks; 2 locks
/// in so many words; 3 hides; 4 does both in the other spelling the schema
/// allows. The one cell-style format unlocks, which no cell format inherits:
/// `cellStyleXfs` is not consulted.
fn styles_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="{NS}">
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"><protection locked="0"/></xf></cellStyleXfs>
  <cellXfs count="5">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0" applyProtection="1"><protection locked="0"/></xf>
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0" applyProtection="1"><protection locked="1"/></xf>
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0" applyProtection="1"><protection hidden="1"/></xf>
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0" applyProtection="1"><protection locked="false" hidden="true"/></xf>
  </cellXfs>
</styleSheet>"#
    )
}

/// The Inputs sheet: a cell under each format and one under none, a row
/// giving its absent cells format 1, a column giving its absent cells format
/// 1, and the sheet protected.
fn inputs_xml(extra_cells: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{NS}">
  <cols><col min="8" max="8" width="9" style="1" customWidth="1"/></cols>
  <sheetData>
    <row r="1"><c r="A1" s="1"><v>1</v></c><c r="B1" s="2"><v>2</v></c><c r="C1"><v>3</v></c><c r="D1" s="3"><v>4</v></c><c r="E1" s="4"><v>5</v></c>{extra_cells}</row>
    <row r="2" s="1" customFormat="1"><c r="A2"><v>6</v></c></row>
  </sheetData>
  <sheetProtection sheet="1" objects="1" scenarios="1"/>
</worksheet>"#
    )
}

/// The Notes sheet carries a `<sheetProtection>` that does not protect the
/// sheet: without `sheet="1"`, locking is not enforced.
fn notes_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{NS}">
  <sheetData><row r="5"><c r="A5" t="inlineStr"><is><t>note</t></is></c></row></sheetData>
  <sheetProtection objects="1" scenarios="1"/>
</worksheet>"#
    )
}

/// The feature package with the styles part at `styles_at`, reached by a
/// relationship, and the Inputs sheet holding `extra_cells` besides.
fn protected_at(label: &str, styles_at: &str, extra_cells: &str) -> Copied {
    let rels = WORKBOOK_RELS_XML.replace(
        "</Relationships>",
        &format!(
            r#"<Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="{}"/></Relationships>"#,
            styles_at.trim_start_matches("xl/")
        ),
    );
    let content_types = FEATURE_CONTENT_TYPES_XML.replace(
        "</Types>",
        &format!(
            r#"<Override PartName="/{styles_at}" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#
        ),
    );
    let (inputs, notes, styles) = (inputs_xml(extra_cells), notes_xml(), styles_xml());
    built(label, |w: &Workspace| {
        let base = w.feature_package("base.xlsx");
        w.like("protected.xlsx", &base)
            .with_part(CONTENT_TYPES, &content_types)
            .with_part(WORKBOOK_RELS, &rels)
            .with_part(SHEET1, &inputs)
            .with_part(SHEET2, &notes)
            .with_part(styles_at, &styles)
            .written()
    })
}

fn protected(label: &str) -> Copied {
    protected_at(label, "xl/styles.xml", "")
}

/// The envelope `cells` answers with, which must be a success.
fn cells(package: &std::path::Path, sheets: &[&str]) -> serde_json::Value {
    let out = under_json(verb::cells(package, &targets(sheets), &Trace::Off));
    assert_eq!(out.exit, 0, "cells {sheets:?}: {}", out.stdout);
    envelope(&out)
}

/// The envelope `get` answers with, which must be a success.
fn get(package: &std::path::Path, wanted: &[&str]) -> serde_json::Value {
    let out = under_json(verb::get(package, &targets(wanted), &Trace::Off));
    assert_eq!(out.exit, 0, "get {wanted:?}: {}", out.stdout);
    envelope(&out)
}

/// `(locked, hidden)` of the cell at `address` in the first block of a
/// `cells` envelope.
fn protection_in(
    body: &serde_json::Value,
    address: &str,
) -> (serde_json::Value, serde_json::Value) {
    let cell = body["sheets"][0]["cells"]
        .as_array()
        .expect("cells is a list")
        .iter()
        .find(|cell| cell["address"] == json!(address))
        .unwrap_or_else(|| panic!("{address} is an occupied cell"));
    (cell["locked"].clone(), cell["hidden"].clone())
}

#[test]
fn an_unlocked_input_cell_is_told_apart_from_a_locked_one_and_one_saying_nothing() {
    let package = protected("unlocked");

    let body = cells(&package, &["Inputs"]);

    assert_eq!(
        protection_in(&body, "Inputs!A1").0,
        json!(false),
        "locked=0"
    );
    assert_eq!(protection_in(&body, "Inputs!B1").0, json!(true), "locked=1");
    assert_eq!(
        protection_in(&body, "Inputs!C1").0,
        json!(true),
        "no <protection> at all: a cell is locked unless its format says otherwise"
    );
}

#[test]
fn a_hidden_formula_is_reported_and_its_absence_is_not() {
    let package = protected("hidden");

    let body = cells(&package, &["Inputs"]);

    assert_eq!(
        protection_in(&body, "Inputs!D1"),
        (json!(true), json!(true))
    );
    assert_eq!(protection_in(&body, "Inputs!A1").1, json!(false));
    assert_eq!(protection_in(&body, "Inputs!C1").1, json!(false));
}

#[test]
fn true_and_false_are_read_as_well_as_one_and_nought() {
    let package = protected("spelling");

    let body = cells(&package, &["Inputs"]);

    assert_eq!(
        protection_in(&body, "Inputs!E1"),
        (json!(false), json!(true))
    );
}

#[test]
fn get_reports_the_same_protection_as_cells_for_the_same_cells() {
    let package = protected("same");
    let addresses = [
        "Inputs!A1",
        "Inputs!B1",
        "Inputs!C1",
        "Inputs!D1",
        "Inputs!E1",
        "Inputs!A2",
    ];

    let read = cells(&package, &["Inputs"]);
    let got = get(&package, &addresses);

    for (at, address) in addresses.iter().enumerate() {
        let cell = &got["cells"][at];
        assert!(cell["locked"].is_boolean(), "{address}: {cell}");
        assert!(cell["hidden"].is_boolean(), "{address}: {cell}");
        assert_eq!(
            (cell["locked"].clone(), cell["hidden"].clone()),
            protection_in(&read, address),
            "{address}"
        );
    }
}

/// An absent cell is reported under the format Excel would show it under,
/// which is the one a write into it would give it: its row's, where the row
/// declares one, else its column's, else the default.
#[test]
fn an_absent_cell_is_locked_or_not_as_its_row_or_column_formats_it() {
    let package = protected("absent");

    let body = get(&package, &["Inputs!B2", "Inputs!H9", "Inputs!G9"]);

    let locked: Vec<_> = (0..3)
        .map(|at| body["cells"][at]["locked"].clone())
        .collect();
    assert_eq!(locked, [json!(false), json!(false), json!(true)]);
    for at in 0..3 {
        assert_eq!(body["cells"][at]["hidden"], json!(false));
        assert_eq!(
            body["cells"][at]["style"],
            json!(null),
            "an absent cell still carries no style of its own"
        );
    }
}

#[test]
fn a_package_with_no_styles_part_reports_every_cell_locked_and_nothing_hidden() {
    let package = built("no-styles", |w| w.feature_package("feature.xlsx"));

    let body = cells(&package, &["Inputs"]);

    for cell in body["sheets"][0]["cells"].as_array().expect("a list") {
        assert_eq!(cell["locked"], json!(true), "{}", cell["address"]);
        assert_eq!(cell["hidden"], json!(false), "{}", cell["address"]);
    }
    let got = get(&package, &["Inputs!B1", "Inputs!Z99"]);
    assert_eq!(got["cells"][0]["locked"], json!(true));
    assert_eq!(got["cells"][1]["locked"], json!(true));
}

#[test]
fn the_styles_part_is_the_one_the_workbook_relationships_name() {
    let package = protected_at("elsewhere", "xl/theme/formats.xml", "");

    let body = cells(&package, &["Inputs"]);

    assert_eq!(protection_in(&body, "Inputs!A1").0, json!(false));
}

#[test]
fn a_style_index_past_the_formats_the_package_holds_is_unreadable() {
    let package = protected_at("past", "xl/styles.xml", r#"<c r="F1" s="5"><v>7</v></c>"#);

    let read = under_json(verb::cells(&package, &targets(&["Inputs"]), &Trace::Off));
    let got = under_json(verb::get(&package, &targets(&["Inputs!F1"]), &Trace::Off));

    for out in [read, got] {
        let body = envelope(&out);
        assert_eq!(body["error"]["code"], json!("unreadable"), "{}", out.stdout);
        let message = body["error"]["message"].as_str().expect("a message");
        assert!(message.contains("Inputs!F1"), "{message}");
    }
}

#[test]
fn a_sheet_is_protected_only_where_its_protection_says_sheet() {
    let package = protected("sheet");

    let body = cells(&package, &["Inputs", "Notes", "Parameters"]);

    let protected: Vec<_> = (0..3)
        .map(|at| body["sheets"][at]["protected"].clone())
        .collect();
    assert_eq!(protected, [json!(true), json!(false), json!(false)]);
}

/// A pipe gets no header, so the two columns are asserted by where they sit:
/// on the end, after every column a row already had, so that a field a
/// caller was cutting out is still the same field.
#[test]
fn the_rows_carry_locked_and_hidden_after_the_columns_there_were() {
    let package = protected("rows");

    let read = in_text(verb::cells(&package, &targets(&["Inputs"]), &Trace::Off));
    let got = in_text(verb::get(&package, &targets(&["Inputs!D1"]), &Trace::Off));

    let first = read.stdout.lines().next().expect("a cell");
    assert_eq!(first, "Inputs!A1\tn\t1\t1\t1\t\t\t\t\tfalse\tfalse");
    assert_eq!(
        got.stdout,
        "Inputs!D1\t\tInputs!D1\tn\t4\t4\t3\t\t\t\t\ttrue\ttrue\n"
    );
}

/// The package #61 puts in front of Excel spells a cell's protection every
/// way the schema allows, and each cell reads as #55's rule says: from the
/// cell format's own `<protection>` element, whatever its `applyProtection`
/// says, never from the cell style it names, and locked but not hidden where
/// nothing is said. Excel is the judge of whether that rule is right; this
/// pins what the rule is, so that the oracle case compares Excel against it
/// and a change to either is seen.
#[test]
fn every_spelling_of_protection_reads_as_the_cell_formats_own_element() {
    let package = built("spellings", |w| w.protection_spellings("spellings.xlsx"));

    let body = cells(&package, &["Protection"]);

    let read: Vec<(String, bool, bool)> = body["sheets"][0]["cells"]
        .as_array()
        .expect("cells")
        .iter()
        .map(|cell| {
            (
                cell["cell"].as_str().expect("a cell").to_owned(),
                cell["locked"].as_bool().expect("locked"),
                cell["hidden"].as_bool().expect("hidden"),
            )
        })
        .collect();
    let expected: Vec<(String, bool, bool)> = [
        ("A1", false, false),
        ("A2", false, false),
        ("A3", false, false),
        ("A4", true, false),
        ("A5", true, false),
        ("C1", true, false),
        ("B1", true, true),
        ("B2", true, true),
        ("B3", true, true),
        ("B4", true, false),
        ("B5", true, false),
    ]
    .iter()
    .map(|(cell, locked, hidden)| ((*cell).to_owned(), *locked, *hidden))
    .collect();
    let mut sorted = read.clone();
    sorted.sort();
    let mut wanted = expected.clone();
    wanted.sort();
    assert_eq!(sorted, wanted);
    let mut asked: Vec<&str> = PROTECTION_SPELLINGS.iter().map(|(cell, _)| *cell).collect();
    asked.sort_unstable();
    let pinned: Vec<&str> = wanted.iter().map(|(cell, _, _)| cell.as_str()).collect();
    assert_eq!(
        pinned, asked,
        "every cell the oracle asks about, and no other"
    );
}
