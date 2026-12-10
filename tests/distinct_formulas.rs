//! Contract tests for `formulas` (#75).
//!
//! `formulas` answers each sheet's distinct formulas: one row per R1C1 form,
//! with the first cell holding it in part order and how many cells do. A
//! formula with no R1C1 form is a row of its own, keyed by its A1 text. What
//! is asserted here is the grouping and the counting; how each form is
//! spelled is asserted in `src/r1c1.rs`.
//!
//! (`formulas.rs` is the formula guard's suite, which is older than the verb.)

mod support;

use serde_json::{Value, json};
use support::binary::{exit_code, run};
use support::container::{SHEET1, SHEET2};
use support::library::{envelope, in_text, targets, under_json};
use support::workspace::{Copied, built};
use xlsplice::cells::Filter;
use xlsplice::verb::{self, Trace};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// A worksheet part whose sheet data is `rows`.
fn sheet(rows: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{NS}"><sheetData>{rows}</sheetData></worksheet>"#
    )
}

/// The feature package with `rows` as the sheet data of Inputs, and Notes
/// holding no formula.
fn package_with(label: &str, rows: &str) -> Copied {
    let rows = rows.to_owned();
    built(label, move |w| {
        let base = w.feature_package("base.xlsx");
        w.like("formulas.xlsx", &base)
            .with_part(SHEET1, &sheet(&rows))
            .with_part(SHEET2, &sheet(r#"<row r="1"><c r="A1"><v>1</v></c></row>"#))
            .written()
    })
}

/// The envelope `formulas` answers with for `sheets` of `package`, which
/// must succeed.
fn formulas(package: &std::path::Path, sheets: &[&str]) -> Value {
    let out = under_json(verb::formulas(package, &targets(sheets), &Trace::Off));
    assert_eq!(out.exit, 0, "formulas {sheets:?}: {}", out.stdout);
    envelope(&out)
}

/// The rows of the first block `formulas` answers for Inputs of `package`.
fn of_inputs(package: &std::path::Path) -> Value {
    formulas(package, &["Inputs"])["sheets"][0]["formulas"].clone()
}

/// A shared formula at B1 filled down to B`rows`, beside a value in A.
fn fill_down(rows: u32) -> String {
    (1..=rows)
        .map(|r| match r {
            1 => format!(
                r#"<row r="1"><c r="A1"><v>1</v></c><c r="B1"><f t="shared" ref="B1:B{rows}" si="0">A1*2</f><v>2</v></c></row>"#
            ),
            r => format!(
                r#"<row r="{r}"><c r="A{r}"><v>1</v></c><c r="B{r}"><f t="shared" si="0"/><v>2</v></c></row>"#
            ),
        })
        .collect()
}

#[test]
fn a_fill_down_over_a_thousand_rows_is_one_row_counting_them_all() {
    let package = package_with("fill-down", &fill_down(1000));

    assert_eq!(
        of_inputs(&package),
        json!([{"r1c1": "RC[-1]*2", "text": "A1*2", "first": "Inputs!B1", "count": 1000}])
    );
}

/// Two plain formulas, each with its own A1 text, are one distinct formula
/// when their R1C1 forms agree: that is what the form is for.
#[test]
fn two_texts_with_one_r1c1_form_are_one_row_counting_both() {
    let package = package_with(
        "same-form",
        r#"<row r="1"><c r="B1"><f>A1</f><v>0</v></c></row><row r="2"><c r="B2"><f>A2</f><v>0</v></c></row>"#,
    );

    assert_eq!(
        of_inputs(&package),
        json!([{"r1c1": "RC[-1]", "text": "A1", "first": "Inputs!B1", "count": 2}])
    );
}

/// A text the translation cannot read through has no form, and is keyed by
/// its text instead: the same text twice is one row, another is another.
#[test]
fn a_formula_with_no_r1c1_form_is_a_row_of_its_own_keyed_by_its_text() {
    let package = package_with(
        "no-form",
        r#"<row r="1"><c r="B1"><f>"open</f><v>0</v></c><c r="C1"><f>"open</f><v>0</v></c><c r="D1"><f>"ajar</f><v>0</v></c><c r="E1"><f>A1</f><v>0</v></c></row>"#,
    );

    assert_eq!(
        of_inputs(&package),
        json!([
            {"r1c1": null, "text": "\"open", "first": "Inputs!B1", "count": 2},
            {"r1c1": null, "text": "\"ajar", "first": "Inputs!D1", "count": 1},
            {"r1c1": "RC[-4]", "text": "A1", "first": "Inputs!E1", "count": 1},
        ])
    );
}

/// Rows come in the order each form is first met, row by row and across
/// each row, and a later cell with an earlier form adds to its count.
#[test]
fn rows_come_in_the_order_each_form_is_first_met_in_part_order() {
    let package = package_with(
        "order",
        r#"<row r="1"><c r="C1"><f>SUM(A1:B1)</f><v>0</v></c><c r="D1"><f>$A$1</f><v>0</v></c></row>
<row r="2"><c r="C2"><f>SUM(A2:B2)</f><v>0</v></c><c r="D2"><f>B2+1</f><v>0</v></c><c r="E2"><f>$A$1</f><v>0</v></c></row>"#,
    );

    assert_eq!(
        of_inputs(&package),
        json!([
            {"r1c1": "SUM(RC[-2]:RC[-1])", "text": "SUM(A1:B1)", "first": "Inputs!C1", "count": 2},
            {"r1c1": "R1C1", "text": "$A$1", "first": "Inputs!D1", "count": 2},
            {"r1c1": "RC[-2]+1", "text": "B2+1", "first": "Inputs!D2", "count": 1},
        ])
    );
}

/// An array formula is one cell holding a formula, as `cells --formulas`
/// counts it. A data table's formula is held in attributes the translation
/// does not read, so it has no form and is keyed by its text, which is
/// empty.
#[test]
fn array_and_data_table_formulas_count_like_any_other() {
    let package = package_with(
        "array-table",
        r#"<row r="1"><c r="C1"><f t="array" ref="C1:C2">SUM(A1:A2*B1:B2)</f><v>0</v></c><c r="D1"><f>SUM(A1:A2*B1:B2)</f><v>0</v></c></row>
<row r="2"><c r="C2"><v>0</v></c><c r="E2"><f t="dataTable" ref="E2:F3" dt2D="0" dtr="0" r1="A1"/><v>0</v></c></row>
<row r="3"><c r="E3"><f t="dataTable" ref="E3:F3" dt2D="0" dtr="0" r1="A2"/><v>0</v></c></row>"#,
    );

    assert_eq!(
        of_inputs(&package),
        json!([
            {"r1c1": "SUM(RC[-2]:R[1]C[-2]*RC[-1]:R[1]C[-1])", "text": "SUM(A1:A2*B1:B2)", "first": "Inputs!C1", "count": 1},
            {"r1c1": "SUM(RC[-3]:R[1]C[-3]*RC[-2]:R[1]C[-2])", "text": "SUM(A1:A2*B1:B2)", "first": "Inputs!D1", "count": 1},
            {"r1c1": null, "text": "", "first": "Inputs!E2", "count": 2},
        ])
    );
}

/// A shared group whose master has no form keeps together: its children
/// join the master's row, under the master's text. A child met before any
/// master of its group has neither a form nor a text, and is keyed by the
/// empty text its element carries.
#[test]
fn a_group_with_no_form_keeps_its_children_on_its_masters_row() {
    let package = package_with(
        "group-no-form",
        r#"<row r="1"><c r="D1"><f t="shared" si="5"/><v>0</v></c></row>
<row r="2"><c r="B2"><f t="shared" ref="B2:B4" si="0">"open</f><v>0</v></c></row>
<row r="3"><c r="B3"><f t="shared" si="0"/><v>0</v></c></row>
<row r="4"><c r="B4"><f t="shared" si="0"/><v>0</v></c></row>"#,
    );

    assert_eq!(
        of_inputs(&package),
        json!([
            {"r1c1": null, "text": "", "first": "Inputs!D1", "count": 1},
            {"r1c1": null, "text": "\"open", "first": "Inputs!B2", "count": 3},
        ])
    );
}

/// The first cell of a form is reported where it is, even when that is a
/// shared group's child, and its text is then its master's.
#[test]
fn a_form_first_met_at_a_masters_group_is_the_masters_text() {
    let package = package_with(
        "master-text",
        r#"<row r="1"><c r="B1"><f t="shared" ref="B1:B2" si="0">A1+1</f><v>0</v></c><c r="C1"><f>B1+1</f><v>0</v></c></row>
<row r="2"><c r="B2"><f t="shared" si="0"/><v>0</v></c></row>"#,
    );

    assert_eq!(
        of_inputs(&package),
        json!([{"r1c1": "RC[-1]+1", "text": "A1+1", "first": "Inputs!B1", "count": 3}])
    );
}

/// One block per sheet named, in the order named and in the package's own
/// spelling; a sheet holding no formula answers with none, and one named
/// twice is answered twice.
#[test]
fn one_block_per_sheet_in_the_order_named() {
    let package = package_with("blocks", &fill_down(3));

    let body = formulas(&package, &["notes", "INPUTS", "Notes"]);

    assert_eq!(
        body["sheets"],
        json!([
            {"sheet": "Notes", "formulas": []},
            {"sheet": "Inputs", "formulas": [{"r1c1": "RC[-1]*2", "text": "A1*2", "first": "Inputs!B1", "count": 3}]},
            {"sheet": "Notes", "formulas": []},
        ])
    );
}

/// Without `--json` a row is the sheet, the form, the text, the first cell
/// and the count, and a form there is none of is an empty field.
#[test]
fn the_rows_are_one_per_distinct_formula_with_the_sheet_beside_it() {
    let package = package_with(
        "rows",
        r#"<row r="1"><c r="B1"><f>A1</f><v>0</v></c><c r="C1"><f>"open</f><v>0</v></c></row><row r="2"><c r="B2"><f>A2</f><v>0</v></c></row>"#,
    );

    let out = in_text(verb::formulas(
        &package,
        &targets(&["Inputs", "Notes"]),
        &Trace::Off,
    ));

    assert_eq!(out.exit, 0);
    assert_eq!(out.stderr, "");
    assert_eq!(
        out.stdout,
        "Inputs\tRC[-1]\tA1\tInputs!B1\t2\n\
         Inputs\t\t\"open\tInputs!C1\t1\n"
    );
}

/// The counts add up to the formula cells `cells --formulas` reports, sheet
/// by sheet, over the feature fixture Excel saved.
#[test]
fn the_counts_add_up_to_the_formula_cells_cells_reports() {
    let package = support::workspace::copy_of("counts", "feature.xlsx");
    let sheets = ["Inputs", "Notes", "Parameters"];
    let filter = Filter {
        formulas: true,
        ..Filter::default()
    };

    let cells = envelope(&under_json(verb::cells_filtered(
        &package,
        &targets(&sheets),
        &filter,
        &Trace::Off,
    )));
    let body = formulas(&package, &sheets);

    let mut seen = 0;
    for (block, cells) in body["sheets"]
        .as_array()
        .expect("sheets is a list")
        .iter()
        .zip(cells["sheets"].as_array().expect("sheets is a list"))
    {
        let counted: u64 = block["formulas"]
            .as_array()
            .expect("formulas is a list")
            .iter()
            .map(|row| row["count"].as_u64().expect("a count"))
            .sum();
        let held = cells["cells"].as_array().expect("cells is a list").len();
        assert_eq!(counted, held as u64, "{}", block["sheet"]);
        seen += held;
    }
    assert!(seen > 0, "the fixture holds formulas");
}

#[test]
fn an_unknown_sheet_is_not_found() {
    let package = package_with("unknown", &fill_down(2));

    let out = under_json(verb::formulas(
        &package,
        &targets(&["Inputs", "Nowhere"]),
        &Trace::Off,
    ));

    assert_eq!(out.exit, 3, "{}", out.stdout);
    let body = envelope(&out);
    assert_eq!(body["error"]["code"], json!("not_found"));
    assert_eq!(body.get("sheets"), None);
}

/// A cell whose place in the sheet cannot be worked out fails the read, as
/// it fails `cells`: a count that skipped it would not be the sheet's.
#[test]
fn a_cell_with_no_readable_address_fails_the_read_as_it_fails_cells() {
    let package = package_with(
        "unreadable",
        r#"<row r="1"><c r="A1"><f>1+1</f><v>2</v></c><c r="B"><f>1+2</f><v>3</v></c></row>"#,
    );

    let cells = under_json(verb::cells(&package, &targets(&["Inputs"]), &Trace::Off));
    let out = under_json(verb::formulas(&package, &targets(&["Inputs"]), &Trace::Off));

    assert_eq!(envelope(&cells)["error"]["code"], json!("unreadable"));
    assert_eq!(envelope(&out)["error"]["code"], json!("unreadable"));
}

/// A value `cells` cannot read is no part of any formula, so it does not
/// stop `formulas`, as a cell does not stop `merged`.
#[test]
fn a_value_cells_cannot_read_does_not_stop_the_formulas_being_read() {
    let package = package_with(
        "unread-value",
        r#"<row r="1"><c r="A1"><f>1+1</f><v>2</v></c><c r="B1"><v>abc</v></c></row>"#,
    );

    let cells = under_json(verb::cells(&package, &targets(&["Inputs"]), &Trace::Off));
    assert_eq!(envelope(&cells)["error"]["code"], json!("unreadable"));

    assert_eq!(
        of_inputs(&package),
        json!([{"r1c1": "1+1", "text": "1+1", "first": "Inputs!A1", "count": 1}])
    );
}

#[test]
fn formulas_needs_a_package_and_at_least_one_sheet() {
    let out = run(&["formulas", "book.xlsx"]);

    assert_eq!(exit_code(&out), 2);
}

#[test]
fn formulas_runs_from_the_command_line() {
    let package = package_with("binary", &fill_down(4));
    let path = package.to_str().expect("a UTF-8 path");

    let out = run(&["formulas", "--json", "--", path, "Inputs"]);

    assert_eq!(exit_code(&out), 0);
    let body: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    assert_eq!(body["sheets"][0]["formulas"][0]["count"], json!(4));
}
