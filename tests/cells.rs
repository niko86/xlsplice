//! Contract tests for `cells` (#50, ADR-0008).
//!
//! `get` answers about the cells a caller named; `cells` answers about what a
//! sheet holds. So what is asserted here is which cells come back as much as
//! what each holds: every occupied cell, in the order the part holds them,
//! and nothing that carries only a style.
//!
//! These call the library in process, as `get.rs` does. One spawns, for what
//! clap does with a sheet missing.

mod support;

use serde_json::json;
use support::binary::{exit_code, run};
use support::container::{SHARED_STRINGS, SHEET1, SHEET2, SHEET3};
use support::library::{envelope, in_text, targets, under_json};
use support::workspace::{Copied, Workspace, built};
use xlsplice::cells::Filter;
use xlsplice::reference::Area;
use xlsplice::verb::{self, Trace};

/// The feature package, and the workspace holding it alive for as long as the
/// test needs it.
fn feature(label: &str) -> Copied {
    built(label, |w| w.feature_package("feature.xlsx"))
}

/// The envelope `cells` answers with for `sheets` of `package`, which must
/// succeed.
fn cells(package: &std::path::Path, sheets: &[&str]) -> serde_json::Value {
    let out = under_json(verb::cells(package, &targets(sheets), &Trace::Off));
    assert_eq!(out.exit, 0, "cells {sheets:?}: {}", out.stdout);
    envelope(&out)
}

/// The addresses of one sheet's block, in the order they came back.
fn addresses(block: &serde_json::Value) -> Vec<String> {
    block["cells"]
        .as_array()
        .expect("cells is a list")
        .iter()
        .map(|cell| cell["address"].as_str().expect("an address").to_owned())
        .collect()
}

/// The feature sheet holds a cell of every stored type, formulas of every
/// role, and A6, which carries a style and nothing else. A6 is not occupied,
/// so it is not a row and the extent stops at row 3.
#[test]
fn every_occupied_cell_comes_back_in_part_order_and_a_style_alone_is_left_out() {
    let package = feature("occupied");

    let body = cells(&package, &["Inputs"]);

    let block = &body["sheets"][0];
    assert_eq!(block["sheet"], json!("Inputs"));
    assert_eq!(
        addresses(block),
        [
            "Inputs!A1",
            "Inputs!B1",
            "Inputs!C1",
            "Inputs!D1",
            "Inputs!E1",
            "Inputs!F1",
            "Inputs!G1",
            "Inputs!H1",
            "Inputs!I1",
            "Inputs!J1",
            "Inputs!K1",
            "Inputs!A2",
            "Inputs!B2",
            "Inputs!D2",
            "Inputs!E2",
            "Inputs!A3",
            "Inputs!E3",
        ]
    );
    assert_eq!(block["extent"], json!("A1:K3"));
}

/// The error cell is the one python-calamine reads as `""`, and the reason
/// #50 was asked for.
#[test]
fn an_error_cell_keeps_its_error_as_its_value() {
    let package = feature("error");

    let body = cells(&package, &["Inputs"]);

    let error = &body["sheets"][0]["cells"][4];
    assert_eq!(error["address"], json!("Inputs!E1"));
    assert_eq!(error["type"], json!("e"));
    assert_eq!(error["value"], json!("#DIV/0!"));
}

/// One parser reads both verbs: every cell `cells` answers with is the cell
/// `get` answers with for its address, field for field, without the two
/// fields only a target has.
#[test]
fn each_cell_is_the_cell_get_reads_at_its_address_without_target_and_name() {
    let package = feature("same-as-get");

    let body = cells(&package, &["Inputs"]);

    for listed in body["sheets"][0]["cells"]
        .as_array()
        .expect("cells is a list")
    {
        let address = listed["address"].as_str().expect("an address");
        let got = envelope(&under_json(verb::get(
            &package,
            &targets(&[address]),
            &Trace::Off,
        )))["cells"][0]
            .clone();
        let mut got = got.as_object().expect("a cell is an object").clone();
        got.remove("target");
        got.remove("name");
        assert_eq!(listed, &json!(got), "{address}");
    }
}

/// A formula Excel never calculated holds no value, and is occupied all the
/// same: `raw: null` on a formula cell is information (ADR-0007).
#[test]
fn a_formula_never_calculated_is_occupied_and_reads_as_empty() {
    let workspace = Workspace::new("uncalculated");
    let package = workspace.sheet_package(
        "uncalculated.xlsx",
        "",
        r#"<c r="A1"><f>SUM(B1:B9)</f><v></v></c><c r="B1" s="3"/><c r="C1"><v>7</v></c>"#,
    );

    let body = cells(&package, &["Inputs"]);

    let block = &body["sheets"][0];
    assert_eq!(addresses(block), ["Inputs!A1", "Inputs!C1"]);
    assert_eq!(block["cells"][0]["type"], json!("empty"));
    assert_eq!(block["cells"][0]["raw"], json!(null));
    assert_eq!(block["cells"][0]["formula"]["text"], json!("SUM(B1:B9)"));
    assert_eq!(block["extent"], json!("A1:C1"));
}

#[test]
fn a_sheet_holding_no_occupied_cell_has_no_cells_and_no_extent() {
    let package = feature("empty-sheet");

    let body = cells(&package, &["Parameters"]);

    assert_eq!(
        body["sheets"][0],
        json!({"sheet": "Parameters", "extent": null, "protected": false, "cells": []})
    );
}

#[test]
fn one_occupied_cell_is_an_extent_of_that_one_cell() {
    let package = feature("one-cell");

    let body = cells(&package, &["Notes"]);

    assert_eq!(body["sheets"][0]["extent"], json!("A5"));
}

/// Sheets come back one block each, in the order named and in the package's
/// own spelling, and a sheet named twice is answered twice, as a target
/// given twice is.
#[test]
fn several_sheets_come_back_one_block_each_in_the_order_named() {
    let package = feature("several");

    let body = cells(&package, &["notes", "Inputs", "NOTES"]);

    let sheets: Vec<_> = body["sheets"]
        .as_array()
        .expect("sheets is a list")
        .iter()
        .map(|block| block["sheet"].clone())
        .collect();
    assert_eq!(sheets, [json!("Notes"), json!("Inputs"), json!("Notes")]);
    assert_eq!(body["sheets"][0], body["sheets"][2]);
}

/// The rows are the cells alone, under `get`'s columns without the first
/// two: the extent has no row, and the address says which sheet a cell is on.
#[test]
fn the_rows_are_the_cells_one_after_another_with_every_field_in_its_place() {
    let package = feature("rows");

    let out = in_text(verb::cells(
        &package,
        &targets(&["Notes", "Parameters"]),
        &Trace::Off,
    ));

    assert_eq!(out.exit, 0);
    assert_eq!(out.stderr, "");
    assert_eq!(
        out.stdout,
        "Notes!A5\tinlineStr\tnote\tnote\t0\t\t\t\t\ttrue\tfalse\n"
    );
}

/// A sheet with no shared-string cell never needs the table, so a table that
/// cannot be read does not stop it being read: the table is only opened when
/// a cell turns out to want it.
#[test]
fn the_shared_string_table_is_read_only_when_a_cell_needs_it() {
    let package = built("unread-table", |w| {
        let base = w.feature_package("base.xlsx");
        w.like("broken-table.xlsx", &base)
            .with_part(SHARED_STRINGS, "<sst")
            .written()
    });

    cells(&package, &["Notes"]);

    let out = under_json(verb::cells(&package, &targets(&["Inputs"]), &Trace::Off));
    assert_eq!(envelope(&out)["error"]["code"], json!("unreadable"));
}

/// A number cell holding no number is the part disagreeing with itself, and
/// one such cell fails the whole read rather than leaving a hole in it.
#[test]
fn one_unreadable_cell_fails_the_whole_read_and_names_the_cell() {
    let workspace = Workspace::new("unreadable");
    let package = workspace.sheet_package(
        "unreadable.xlsx",
        "",
        r#"<c r="A1"><v>1</v></c><c r="B1"><v>abc</v></c>"#,
    );

    let out = under_json(verb::cells(&package, &targets(&["Inputs"]), &Trace::Off));

    let body = envelope(&out);
    assert_eq!(body["error"]["code"], json!("unreadable"));
    let message = body["error"]["message"].as_str().expect("a message");
    assert!(message.contains("Inputs!B1"), "{message}");
    assert_eq!(body.get("sheets"), None);
}

#[test]
fn an_unknown_sheet_is_not_found_and_the_message_lists_the_sheets() {
    let package = feature("unknown");

    let out = under_json(verb::cells(
        &package,
        &targets(&["Inputs", "Nowhere"]),
        &Trace::Off,
    ));

    let body = envelope(&out);
    assert_eq!(body["error"]["code"], json!("not_found"));
    let message = body["error"]["message"].as_str().expect("a message");
    assert!(message.contains("Nowhere"), "{message}");
    assert!(message.contains("Inputs, Notes, Parameters"), "{message}");
}

/// Cells and rows both carry a sheet's position by its own numbers, so cells
/// and rows that leave theirs out follow the one before them.
#[test]
fn cells_and_rows_that_declare_no_address_follow_the_one_before() {
    let workspace = Workspace::new("unaddressed");
    let package = workspace.sheet_package(
        "unaddressed.xlsx",
        "",
        r#"<c r="B1"><v>1</v></c><c><v>2</v></c>"#,
    );

    let body = cells(&package, &["Inputs"]);

    assert_eq!(addresses(&body["sheets"][0]), ["Inputs!B1", "Inputs!C1"]);
    assert_eq!(body["sheets"][0]["extent"], json!("B1:C1"));
}

#[test]
fn cells_needs_a_package_and_at_least_one_sheet() {
    let out = run(&["cells", "book.xlsx"]);

    assert_eq!(exit_code(&out), 2);
}

// Narrowing `cells` (#60): `--formulas`, `--strings` and `--ranges` keep some
// of the occupied cells and drop the rest as the sheet is walked. What they
// must not do is change what the sheet is said to be: its extent and its
// protection are the whole sheet's, whatever was kept.

/// A sheet holding a cell of each kind a filter tells apart: a number, a
/// shared string, an inline string, a plain formula, a shared master with two
/// children, a formula whose cached result is a string, and A2, which carries
/// a style and nothing else, inside the range the tests below name.
const NARROWED_SHEET_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1"><v>1</v></c>
      <c r="B1" t="s"><v>0</v></c>
      <c r="C1" t="inlineStr"><is><t>inline</t></is></c>
      <c r="D1"><f>A1*2</f><v>2</v></c>
      <c r="E1"><f t="shared" ref="E1:E3" si="0">A1+1</f><v>2</v></c>
      <c r="F1" t="str"><f>"x"&amp;"y"</f><v>xy</v></c>
    </row>
    <row r="2"><c r="A2" s="1"/><c r="E2"><f t="shared" si="0"/><v>3</v></c></row>
    <row r="3"><c r="E3"><f t="shared" si="0"/><v>4</v></c><c r="G3"><v>9</v></c></row>
  </sheetData>
</worksheet>"#;

fn narrowed(label: &str) -> Copied {
    built(label, |w| {
        let base = w.feature_package("base.xlsx");
        w.like("narrowed.xlsx", &base)
            .with_part(SHEET1, NARROWED_SHEET_XML)
            .written()
    })
}

/// A filter of kinds and areas, the areas spelled as a caller writes them.
fn filter(formulas: bool, strings: bool, areas: &[&str]) -> Filter {
    Filter {
        formulas,
        strings,
        areas: areas
            .iter()
            .map(|area| Area::parse(area).expect("the test names an area"))
            .collect(),
    }
}

/// The envelope `cells` answers with for `sheets` of `package` under
/// `filter`, which must succeed.
fn cells_kept(package: &std::path::Path, sheets: &[&str], filter: &Filter) -> serde_json::Value {
    let out = under_json(verb::cells_filtered(
        package,
        &targets(sheets),
        filter,
        &Trace::Off,
    ));
    assert_eq!(out.exit, 0, "cells {sheets:?} {filter:?}: {}", out.stdout);
    envelope(&out)
}

/// The addresses `filter` keeps of the narrowed sheet, which come back in
/// part order whatever the filter.
fn kept(package: &std::path::Path, filter: &Filter) -> Vec<String> {
    addresses(&cells_kept(package, &["Inputs"], filter)["sheets"][0])
}

#[test]
fn formulas_keeps_exactly_the_formula_cells_of_every_role() {
    let package = narrowed("formulas");

    assert_eq!(
        kept(&package, &filter(true, false, &[])),
        [
            "Inputs!D1",
            "Inputs!E1",
            "Inputs!F1",
            "Inputs!E2",
            "Inputs!E3"
        ],
        "a shared formula's children hold a formula as their master does"
    );
}

/// A formula whose cached result is a string is stored as `str`, so it is a
/// string cell as much as a formula cell.
#[test]
fn strings_keeps_exactly_the_cells_stored_as_a_string_a_formulas_string_included() {
    let package = narrowed("strings");

    assert_eq!(
        kept(&package, &filter(false, true, &[])),
        ["Inputs!B1", "Inputs!C1", "Inputs!F1"]
    );
}

#[test]
fn formulas_and_strings_together_keep_a_cell_matching_either() {
    let package = narrowed("union");

    assert_eq!(
        kept(&package, &filter(true, true, &[])),
        [
            "Inputs!B1",
            "Inputs!C1",
            "Inputs!D1",
            "Inputs!E1",
            "Inputs!F1",
            "Inputs!E2",
            "Inputs!E3",
        ]
    );
}

#[test]
fn no_filter_keeps_every_occupied_cell_as_cells_always_has() {
    let package = narrowed("unfiltered");

    let all = kept(&package, &Filter::default());

    assert_eq!(
        all,
        [
            "Inputs!A1",
            "Inputs!B1",
            "Inputs!C1",
            "Inputs!D1",
            "Inputs!E1",
            "Inputs!F1",
            "Inputs!E2",
            "Inputs!E3",
            "Inputs!G3",
        ]
    );
    assert_eq!(
        cells_kept(&package, &["Inputs"], &Filter::default()),
        cells(&package, &["Inputs"])
    );
}

/// `--ranges` narrows what `cells` reports and never pads it: A2 is inside
/// the rectangle and holds nothing but a style, so it is no row, where `get`
/// would have answered it as `empty`.
#[test]
fn ranges_keeps_the_occupied_cells_inside_them_and_an_empty_cell_is_no_row() {
    let package = narrowed("ranges");

    assert_eq!(
        kept(&package, &filter(false, false, &["A1:B2", "E3"])),
        ["Inputs!A1", "Inputs!B1", "Inputs!E3"]
    );
}

#[test]
fn ranges_with_a_kind_keeps_the_cells_of_that_kind_inside_them() {
    let package = narrowed("intersection");

    assert_eq!(
        kept(&package, &filter(true, false, &["A1:D1", "E3", "G3"])),
        ["Inputs!D1", "Inputs!E3"]
    );
}

/// The areas are not tied to a sheet, so each sheet named is narrowed to
/// the same cells.
#[test]
fn ranges_apply_to_every_sheet_named() {
    let package = narrowed("every-sheet");

    let body = cells_kept(
        &package,
        &["Inputs", "Notes"],
        &filter(false, false, &["A1", "A5"]),
    );

    assert_eq!(addresses(&body["sheets"][0]), ["Inputs!A1"]);
    assert_eq!(addresses(&body["sheets"][1]), ["Notes!A5"]);
}

/// One part named twice, here under two spellings, is answered in full both
/// times, however many cells the filter keeps: the second sheet's cells are
/// not left to whatever the first one's making used up (#81). The row is
/// long enough that the walk keeps its cells in several pieces.
#[test]
fn one_part_named_twice_under_a_filter_answers_both_sheets_in_full() {
    let workspace = Workspace::new("named-twice");
    let mut row = String::new();
    for index in 0..4_000 {
        for piece in 0..3 {
            row.push_str(&format!(
                r#"<c t="inlineStr"><is><t>s{}</t></is></c>"#,
                index * 3 + piece
            ));
        }
        row.push_str("<c><v>1</v></c>");
    }
    let package = workspace.sheet_package("named-twice.xlsx", "", &row);
    let strings = filter(false, true, &[]);

    let body = cells_kept(&package, &["Inputs", "inputs"], &strings);

    let blocks = body["sheets"].as_array().expect("sheets is a list");
    assert_eq!(blocks.len(), 2);
    for block in blocks {
        assert_eq!(block["sheet"], json!("Inputs"));
        assert_eq!(block["extent"], json!("A1:WQJ1"));
        let values: Vec<&str> = block["cells"]
            .as_array()
            .expect("cells is a list")
            .iter()
            .map(|cell| cell["value"].as_str().expect("a string"))
            .collect();
        assert_eq!(values.len(), 12_000);
        assert_eq!(values[0], "s0");
        assert_eq!(values[4_096], "s4096");
        assert_eq!(values[11_999], "s11999");
    }
    assert_eq!(blocks[0], blocks[1]);
    assert_eq!(
        blocks[0],
        cells_kept(&package, &["Inputs"], &strings)["sheets"][0]
    );
}

/// A filtered answer still says how far the sheet goes, and whether it is
/// protected: both are facts about the sheet, not about the rows kept.
#[test]
fn the_extent_and_the_protection_are_the_whole_sheets_under_every_filter() {
    let package = narrowed("extent");
    let whole = cells(&package, &["Inputs"]);

    for narrowing in [
        filter(true, false, &[]),
        filter(false, true, &[]),
        filter(true, true, &[]),
        filter(false, false, &["E3"]),
        filter(true, false, &["Z99"]),
    ] {
        let block = &cells_kept(&package, &["Inputs"], &narrowing)["sheets"][0];
        assert_eq!(block["extent"], json!("A1:G3"), "{narrowing:?}");
        assert_eq!(
            block["protected"], whole["sheets"][0]["protected"],
            "{narrowing:?}"
        );
    }
}

#[test]
fn the_text_rows_are_the_json_cells_under_every_filter() {
    let package = narrowed("text-rows");

    for narrowing in [
        Filter::default(),
        filter(true, false, &[]),
        filter(false, true, &[]),
        filter(true, true, &["A1:E2"]),
    ] {
        let json = kept(&package, &narrowing);
        let text = in_text(verb::cells_filtered(
            &package,
            &targets(&["Inputs"]),
            &narrowing,
            &Trace::Off,
        ));
        assert_eq!(text.exit, 0);
        let rows: Vec<&str> = text
            .stdout
            .lines()
            .map(|row| row.split('\t').next().expect("a row has an address"))
            .collect();
        assert_eq!(rows, json, "{narrowing:?}");
    }
}

/// On the command line the areas are comma-separated, and the flag may be
/// given more than once, before or after the sheets.
#[test]
fn the_ranges_flag_takes_areas_separated_by_commas_and_may_be_repeated() {
    let package = narrowed("flag");
    let path = package.to_str().expect("a UTF-8 path");

    for args in [
        vec![
            "cells", "--json", "--ranges", "A1:B2,E3", "--", path, "Inputs",
        ],
        vec![
            "cells",
            "--json",
            "--ranges",
            "A1:B2",
            "--ranges=E3",
            "--",
            path,
            "Inputs",
        ],
        vec!["cells", "--json", path, "Inputs", "--ranges", "A1:B2,E3"],
    ] {
        let out = run(&args);
        assert_eq!(exit_code(&out), 0, "{args:?}");
        let body = support::binary::json(&out);
        assert_eq!(
            addresses(&body["sheets"][0]),
            ["Inputs!A1", "Inputs!B1", "Inputs!E3"],
            "{args:?}"
        );
    }
}

#[test]
fn the_kind_flags_reach_the_filter_from_the_command_line() {
    let package = narrowed("kind-flags");
    let path = package.to_str().expect("a UTF-8 path");

    let out = run(&[
        "cells",
        "--json",
        "--formulas",
        "--strings",
        "--",
        path,
        "Inputs",
    ]);

    assert_eq!(exit_code(&out), 0);
    assert_eq!(
        addresses(&support::binary::json(&out)["sheets"][0]).len(),
        7
    );
}

/// A malformed area is the command line's fault, and is refused before any
/// package is opened: the package named here does not exist, and the answer
/// is still `usage` rather than `not_found`.
#[test]
fn a_malformed_area_fails_usage_before_anything_is_read() {
    for areas in [
        "A1:",
        "Inputs!A1",
        "A:A",
        "1:1",
        "A1:B2:C3",
        "A1,,B2",
        "",
        "R1C1",
    ] {
        let out = run(&[
            "cells",
            "--json",
            "--ranges",
            areas,
            "--",
            "nowhere.xlsx",
            "Inputs",
        ]);

        assert_eq!(exit_code(&out), 2, "{areas:?}");
        let body = support::binary::json(&out);
        assert_eq!(body["error"]["code"], json!("usage"), "{areas:?}");
        let message = body["error"]["message"].as_str().expect("a message");
        assert!(message.contains("is not an area"), "{areas:?}: {message}");
    }
}

/// Sheets named together are read at once, a thread each (ADR-0010), and
/// answered in the order named, each as it is answered alone.
#[test]
fn several_sheets_read_at_once_answer_as_each_does_alone_in_the_order_named() {
    let package = narrowed("several");
    let named = ["Parameters", "Inputs", "Notes", "Inputs"];

    let together = cells(&package, &named);

    let alone: Vec<serde_json::Value> = named
        .iter()
        .map(|sheet| cells(&package, &[sheet])["sheets"][0].clone())
        .collect();
    assert_eq!(together["sheets"], json!(alone));
}

/// Of several sheets that cannot be read, the one named first is the one
/// the failure is about, whichever thread got to it first.
#[test]
fn of_several_sheets_that_cannot_be_read_the_first_named_is_the_failure() {
    let package = built("several-failing", |w| {
        let base = w.feature_package("base.xlsx");
        let sheet = |body: &str| {
            format!(
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{body}</sheetData></worksheet>"#
            )
        };
        w.like("failing.xlsx", &base)
            .with_part(SHEET2, &sheet(r#"<row r="1"><c r="A"><v>1</v></c></row>"#))
            .with_part(SHEET3, &sheet(r#"<row r="one"/>"#))
            .written()
    });

    for (named, part, says) in [
        (["Notes", "Parameters"], SHEET2, "a cell is addressed 'A'"),
        (["Parameters", "Notes"], SHEET3, "a row is numbered 'one'"),
    ] {
        let out = under_json(verb::cells(
            &package,
            &targets(&["Inputs", named[0], named[1]]),
            &Trace::Off,
        ));
        let body = envelope(&out);

        assert_eq!(body["error"]["code"], json!("unreadable"), "{named:?}");
        let message = body["error"]["message"].as_str().expect("a message");
        assert!(
            message.starts_with(&format!("{part}: ")),
            "{named:?}: {message}"
        );
        assert!(message.contains(says), "{named:?}: {message}");
    }
}

/// An answer is written once it is whole (#77). A run whose first sheet
/// reads and whose second does not puts the error alone on stdout, and no
/// row of the sheet that did read, in either shape: the real binary, because
/// what it writes and when is the binary's.
#[test]
fn an_error_after_a_sheet_has_been_read_writes_the_error_alone() {
    let package = built("whole-or-nothing", |w| {
        let base = w.feature_package("base.xlsx");
        w.like("failing.xlsx", &base)
            .with_part(
                SHEET3,
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="one"/></sheetData></worksheet>"#,
            )
            .written()
    });
    let file = package.to_str().expect("a UTF-8 path");

    let enveloped = run(&["cells", "--json", file, "Inputs", "Parameters"]);
    let texted = run(&["cells", file, "Inputs", "Parameters"]);

    assert_eq!(exit_code(&enveloped), 5);
    let out = String::from_utf8(enveloped.stdout).expect("UTF-8");
    assert_eq!(
        out.lines().count(),
        1,
        "one envelope and nothing else: {out}"
    );
    let body: serde_json::Value = serde_json::from_str(&out).expect("one JSON document");
    assert_eq!(body["ok"], json!(false));
    assert_eq!(body["error"]["code"], json!("unreadable"));
    assert_eq!(body.get("sheets"), None, "{out}");
    assert!(
        enveloped.stderr.is_empty(),
        "the envelope is the whole response"
    );

    assert_eq!(exit_code(&texted), 5);
    assert!(texted.stdout.is_empty(), "no row of the sheet that read");
    let said = String::from_utf8(texted.stderr).expect("UTF-8");
    assert!(said.starts_with("error: xl/worksheets/"), "{said}");
    assert_eq!(said.lines().count(), 1, "{said}");
}
