//! Contract tests for a _block_: `set` with `--csv`, a rectangle of values
//! read from a CSV file and written into the range at a top-left cell.
//!
//! A block is defined as the single-cell write of every field's cell, an
//! empty field being the single-cell clear of its cell, so the assertion
//! carrying the most weight is the one that says so: a block written, and
//! the same package written a cell at a time in one batch of `set`s and
//! `clear`s, are the same package part for part. The rest is what a block
//! adds: reading the file, refusing it whole, and counting what it did.
//!
//! In this ticket a block covers only cells the sheet already holds; one
//! reaching a cell it does not hold is refused.

mod support;

use std::path::{Path, PathBuf};

use support::binary::{self, exit_code, json};
use support::container::{CALC_CHAIN, assert_same_bytes, assert_same_parts, part_text};
use support::workspace::{ARRAY_OVER_E1_G1, built, copy_of, fixture};

/// Write `text` as a CSV file beside `package`, and answer its path.
fn csv(package: &Path, name: &str, text: &str) -> PathBuf {
    let path = package.with_file_name(name);
    std::fs::write(&path, text).expect("the test writes its CSV");
    path
}

/// Run the binary with `args`, under `--json`.
fn run(args: &[&str]) -> (i32, serde_json::Value) {
    let mut args = args.to_vec();
    args.push("--json");
    let out = binary::run(&args);
    (exit_code(&out), json(&out))
}

/// `set PACKAGE TARGET --csv CSV --type TYPE`, with any more flags.
fn block(
    package: &Path,
    target: &str,
    csv: &Path,
    kind: &str,
    more: &[&str],
) -> (i32, serde_json::Value) {
    let package = package.to_str().expect("a temporary path is text");
    let csv = csv.to_str().expect("a temporary path is text");
    let mut args = vec!["set", package, target, "--csv", csv, "--type", kind];
    args.extend_from_slice(more);
    run(&args)
}

/// `apply PACKAGE BATCH`, the batch written beside the package.
fn applied(package: &Path, batch: &str) -> (i32, serde_json::Value) {
    let path = package.with_file_name("batch.json");
    std::fs::write(&path, batch).expect("the test writes its batch");
    run(&[
        "apply",
        package.to_str().expect("a temporary path is text"),
        path.to_str().expect("a temporary path is text"),
    ])
}

/// The message of a refusal, its exit code and error code asserted.
fn refused(out: &(i32, serde_json::Value), exit: i32, code: &str) -> String {
    assert_eq!(out.0, exit, "{}", out.1);
    assert_eq!(out.1["error"]["code"], serde_json::json!(code), "{}", out.1);
    out.1["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned()
}

/// The cells of `sheet` in `area`, as `cells --json` reads them back: each
/// one's cell, type and value.
fn read_back(package: &Path, sheet: &str, area: &str) -> Vec<(String, String, serde_json::Value)> {
    let (exit, body) = run(&[
        "cells",
        package.to_str().expect("a temporary path is text"),
        sheet,
        "--ranges",
        area,
    ]);
    assert_eq!(exit, 0, "{body}");
    body["sheets"][0]["cells"]
        .as_array()
        .expect("cells come back as a list")
        .iter()
        .map(|cell| {
            (
                cell["cell"].as_str().unwrap_or_default().to_owned(),
                cell["type"].as_str().unwrap_or_default().to_owned(),
                cell["value"].clone(),
            )
        })
        .collect()
}

/// The guarantee a block is defined by. Each block is written on one copy,
/// and on another the batch of single-cell `set`s and `clear`s it stands
/// for; the two must be the same parts with the same bytes. The plain
/// fixture's block takes in a number, a shared string written over as text,
/// a styled date cleared by an empty field, a boolean written over as text,
/// and short rows padded with empty fields over cells the sheet does not
/// hold; the feature fixture's takes in styled cells inside a merged area,
/// one already empty and cleared again.
#[test]
fn a_block_is_the_single_cell_write_of_every_field() {
    for (name, target, text, kind, singly) in [
        (
            "plain.xlsx",
            "Sheet1!A1",
            "7,text,,TRUE\n2.5\n\n",
            "auto",
            r#"[{"op": "set", "target": "Sheet1!A1", "type": "number", "value": "7"},
                {"op": "set", "target": "Sheet1!B1", "type": "text", "value": "text"},
                {"op": "clear", "target": "Sheet1!C1"},
                {"op": "set", "target": "Sheet1!D1", "type": "text", "value": "TRUE"},
                {"op": "set", "target": "Sheet1!A2", "type": "number", "value": "2.5"},
                {"op": "clear", "target": "Sheet1!A3"}]"#,
        ),
        (
            "plain.xlsx",
            "Sheet1!A1",
            "1,2,3\n",
            "text",
            r#"[{"op": "set", "target": "Sheet1!A1", "type": "text", "value": "1"},
                {"op": "set", "target": "Sheet1!B1", "type": "text", "value": "2"},
                {"op": "set", "target": "Sheet1!C1", "type": "text", "value": "3"}]"#,
        ),
        (
            "feature.xlsx",
            "Inputs!A2",
            "20,x,y\n30,,z\n",
            "auto",
            r#"[{"op": "set", "target": "Inputs!A2", "type": "number", "value": "20"},
                {"op": "set", "target": "Inputs!B2", "type": "text", "value": "x"},
                {"op": "set", "target": "Inputs!C2", "type": "text", "value": "y"},
                {"op": "set", "target": "Inputs!A3", "type": "number", "value": "30"},
                {"op": "clear", "target": "Inputs!B3"},
                {"op": "set", "target": "Inputs!C3", "type": "text", "value": "z"}]"#,
        ),
    ] {
        let blocked = copy_of("blocked", name);
        let single = copy_of("singly", name);
        let values = csv(&blocked, "block.csv", text);

        let out = block(&blocked, target, &values, kind, &[]);
        assert_eq!(out.0, 0, "{name} {text:?}: {}", out.1);
        let one_by_one = applied(&single, singly);
        assert_eq!(one_by_one.0, 0, "{}", one_by_one.1);

        assert_same_parts(&single, &blocked);
    }
}

/// Under `auto`, a field reading as a number is a number and anything else
/// is text, never a boolean or a date; the values read back as written, and
/// the cell an empty field cleared holds nothing to read.
#[test]
fn auto_stores_a_number_as_a_number_and_anything_else_as_text() {
    let package = copy_of("auto", "plain.xlsx");
    let values = csv(&package, "auto.csv", "1.5,S-001,,TRUE\n");

    let out = block(&package, "Sheet1!A1", &values, "auto", &[]);

    assert_eq!(out.0, 0, "{}", out.1);
    assert_eq!(
        read_back(&package, "Sheet1", "A1:D1"),
        [
            ("A1".to_owned(), "n".to_owned(), serde_json::json!(1.5)),
            (
                "B1".to_owned(),
                "inlineStr".to_owned(),
                serde_json::json!("S-001")
            ),
            (
                "D1".to_owned(),
                "inlineStr".to_owned(),
                serde_json::json!("TRUE")
            ),
        ]
    );
}

/// A field the type cannot read refuses the whole block, naming its row and
/// column in the file and the cell it was bound for, and nothing is written.
#[test]
fn a_field_the_type_cannot_read_refuses_the_block_naming_where_it_is() {
    let package = copy_of("typed", "plain.xlsx");
    let values = csv(&package, "typed.csv", "1,2\nS-001\n");

    let out = block(&package, "Sheet1!A2", &values, "number", &[]);

    let message = refused(&out, 2, "usage");
    assert!(message.contains("row 2, column 1"), "{message}");
    assert!(message.contains("Sheet1!A3"), "{message}");
    assert!(message.contains("'S-001' is not a number"), "{message}");
    assert_same_bytes(&fixture("plain.xlsx"), &package);
}

/// A quoted field holding a comma, a doubled quote and a line break is one
/// value; a byte order mark is skipped, and CRLF and LF read the same.
#[test]
fn a_quoted_field_is_one_value_and_crlf_lf_and_a_bom_read_alike() {
    let lf = copy_of("lf", "plain.xlsx");
    let crlf = copy_of("crlf", "plain.xlsx");
    let quoted = "\"a, \"\"b\"\"\nc\",2\n3\n";

    let out = block(&lf, "Sheet1!A1", &csv(&lf, "lf.csv", quoted), "auto", &[]);
    assert_eq!(out.0, 0, "{}", out.1);
    let with_bom = format!("\u{FEFF}{}", quoted.replace('\n', "\r\n"));
    let out = block(
        &crlf,
        "Sheet1!A1",
        &csv(&crlf, "crlf.csv", &with_bom),
        "auto",
        &[],
    );
    assert_eq!(out.0, 0, "{}", out.1);

    let cells = read_back(&lf, "Sheet1", "A1:B2");
    assert_eq!(cells[0].2, serde_json::json!("a, \"b\"\nc"));
    assert_eq!(cells[1].2, serde_json::json!(2));
    assert_eq!(
        read_back(&crlf, "Sheet1", "A1:B2"),
        [
            (
                "A1".to_owned(),
                "inlineStr".to_owned(),
                serde_json::json!("a, \"b\"\r\nc")
            ),
            ("B1".to_owned(), "n".to_owned(), serde_json::json!(2)),
            ("A2".to_owned(), "n".to_owned(), serde_json::json!(3)),
        ],
        "a line break inside a quoted field is kept as the file spells it"
    );
}

/// What a caller can get wrong whatever the package holds is a usage error,
/// and nothing is written: a value and a file together, neither, `auto`
/// without a file, a file holding nothing, one that is not CSV, and a block
/// reaching past the last column or the last row; on the command line and in
/// a batch alike, where a property is offered no `auto` either.
#[test]
fn what_a_caller_gets_wrong_whatever_the_package_holds_is_a_usage_error() {
    let package = copy_of("usage", "plain.xlsx");
    let path = package.to_str().expect("a temporary path is text");
    let file = |name: &str, text: &str| csv(&package, name, text).display().to_string();
    let one = file("one.csv", "1\n");
    let empty = file("empty.csv", "");
    let wide = file("wide.csv", "1\n1,2\n");
    let long = file("long.csv", "1\n2\n");
    let stray = file("stray.csv", "1\n2\"\n");

    for (args, says) in [
        (
            vec![
                "set",
                path,
                "Sheet1!A1",
                "1",
                "--csv",
                &one,
                "--type",
                "number",
            ],
            "--csv",
        ),
        (
            vec!["set", path, "Sheet1!A1", "--type", "number"],
            "<VALUE>",
        ),
        (
            vec!["set", path, "Sheet1!A1", "1", "--type", "auto"],
            "auto",
        ),
        (
            vec![
                "set",
                path,
                "Sheet1!A1",
                "--csv",
                &empty,
                "--type",
                "number",
            ],
            "holds no rows",
        ),
        (
            vec![
                "set",
                path,
                "Sheet1!A1",
                "--csv",
                &stray,
                "--type",
                "number",
            ],
            "row 2 of the CSV file",
        ),
        (
            vec![
                "set",
                path,
                "Sheet1!XFD1",
                "--csv",
                &wide,
                "--type",
                "number",
            ],
            "row 2",
        ),
        (
            vec![
                "set",
                path,
                "Sheet1!A1048576",
                "--csv",
                &long,
                "--type",
                "number",
            ],
            "row 2",
        ),
    ] {
        let out = run(&args);
        let message = refused(&out, 2, "usage");
        assert!(message.contains(says), "{args:?}: {message}");
    }
    for (batch, says) in [
        (
            r#"[{"op": "set", "target": "Sheet1!A1", "type": "number"}]"#.to_owned(),
            "not both",
        ),
        (
            format!(
                r#"[{{"op": "set", "target": "Sheet1!A1", "type": "number", "value": "1", "csv": "{one}"}}]"#
            ),
            "not both",
        ),
        (
            r#"[{"op": "set", "target": "Sheet1!A1", "type": "auto", "value": "1"}]"#.to_owned(),
            "auto is for a block alone",
        ),
        (
            r#"[{"op": "props.set", "name": "Stamp", "type": "auto", "value": "1"}]"#.to_owned(),
            "auto is for a block of cells alone",
        ),
    ] {
        let out = applied(&package, &batch);
        let message = refused(&out, 2, "usage");
        assert!(message.contains(says), "{batch}: {message}");
    }
    let out = run(&["props", "set", path, "Stamp", "1", "--type", "auto"]);
    let message = refused(&out, 2, "usage");
    assert!(message.contains("invalid value 'auto'"), "{message}");
    assert_same_bytes(&fixture("plain.xlsx"), &package);
}

/// A block over a formula is held to the range clear's rules, and a refused
/// block writes nothing: any formula without the licence, naming how many
/// and the first; a shared formula's master without every member of its
/// group, as a cut; and an array formula's spill cell without its anchor.
#[test]
fn a_block_over_a_formula_is_refused_as_a_range_clear_is() {
    let arrayed = built("arrayed", |workspace| {
        workspace.feature_edited("arrayed.xlsx", &ARRAY_OVER_E1_G1)
    });
    for (package, target, text, more, exit, code, says) in [
        (
            copy_of("unlicensed", "feature.xlsx"),
            "Inputs!D1",
            "1,2\n",
            &[][..],
            4,
            "refused",
            "block Inputs!D1:E1 holds 2 formulas, the first in Inputs!D1",
        ),
        (
            copy_of("cut", "feature.xlsx"),
            "Inputs!E2",
            "1\n2\n",
            &["--replace-formula"][..],
            4,
            "refused",
            "block Inputs!E2:E3 cuts shared group 0",
        ),
        (
            arrayed,
            "Inputs!F1",
            "1\n",
            &["--replace-formula"][..],
            4,
            "refused",
            "cell Inputs!F1 is a spill cell of the array formula 'A1:C1*2' anchored at E1",
        ),
    ] {
        let before = std::fs::read(&*package).expect("the package reads");
        let values = csv(&package, "formulas.csv", text);

        let out = block(&package, target, &values, "number", more);

        let message = refused(&out, exit, code);
        assert!(message.contains(says), "{target}: {message}");
        assert_eq!(
            std::fs::read(&*package).expect("the package reads"),
            before,
            "{target}"
        );
    }
}

/// A block reaching a cell the sheet does not hold is refused for now,
/// naming the first such cell, and nothing is written; an empty field over
/// one asks nothing of it, as a clear of an absent cell does not.
#[test]
fn a_block_reaching_a_cell_the_sheet_does_not_hold_is_refused() {
    let package = copy_of("absent", "plain.xlsx");
    let values = csv(&package, "absent.csv", "1,\n2,3,4\n");

    let out = block(&package, "Sheet1!A2", &values, "number", &[]);

    let message = refused(&out, 3, "not_found");
    assert!(message.contains("Sheet1!B3"), "{message}");
    assert_same_bytes(&fixture("plain.xlsx"), &package);
}

/// With the licence, a block takes a whole shared group, master and all, and
/// a whole array formula, and their calc chain entries go with them.
#[test]
fn with_the_licence_a_block_replaces_a_whole_group_and_a_whole_array() {
    let grouped = copy_of("grouped", "feature.xlsx");
    let arrayed = built("arrayed-whole", |workspace| {
        workspace.feature_edited("arrayed.xlsx", &ARRAY_OVER_E1_G1)
    });
    for (package, target, text, area, gone) in [
        (
            &*grouped,
            "Inputs!E2",
            "1\n2\n3\n4\n",
            "E2:E5",
            ["E2", "E3", "E4", "E5"].as_slice(),
        ),
        (
            &*arrayed,
            "Inputs!E1",
            "1,2,3\n",
            "E1:G1",
            ["E1"].as_slice(),
        ),
    ] {
        let values = csv(package, "whole.csv", text);

        let out = block(package, target, &values, "number", &["--replace-formula"]);

        assert_eq!(out.0, 0, "{target}: {}", out.1);
        let chain = part_text(package, CALC_CHAIN);
        for cell in gone {
            assert!(
                !chain.contains(&format!(r#"r="{cell}""#)),
                "{cell}: {chain}"
            );
        }
        let (exit, body) = run(&[
            "cells",
            package.to_str().expect("a temporary path is text"),
            "Inputs",
            "--formulas",
            "--ranges",
            area,
        ]);
        assert_eq!(exit, 0, "{body}");
        assert_eq!(body["sheets"][0]["cells"], serde_json::json!([]), "{area}");
    }
}

/// ADR-0004: another operation naming a cell inside the block is refused,
/// naming both operation indices, before anything is read.
#[test]
fn a_batch_naming_a_cell_inside_a_block_is_refused() {
    let package = copy_of("overlap", "plain.xlsx");
    let values = csv(&package, "overlap.csv", "1,2\n3\n");

    let (exit, body) = applied(
        &package,
        &format!(
            r#"[{{"op": "set", "target": "Sheet1!A1", "type": "number", "csv": "{}"}},
                {{"op": "clear", "target": "Sheet1!A2"}}]"#,
            values.display()
        ),
    );

    assert_eq!(exit, 2, "{body}");
    let message = body["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("index 0 and 1"), "{message}");
    assert!(message.contains("Sheet1!A2"), "{message}");
    assert!(message.contains("block Sheet1!A1:B2"), "{message}");
    assert_same_bytes(&fixture("plain.xlsx"), &package);
}

/// A block's entry gives its range, top-left first, and counts the cells it
/// wrote a value into, the cells it cleared by an empty field, the cells it
/// inserted and the formulas it replaced, each cell counted where it
/// changed; every other entry carries the counts as null.
#[test]
fn a_block_reports_its_range_and_what_it_did() {
    let package = copy_of("reported", "feature.xlsx");
    let values = csv(&package, "reported.csv", "1,,9\n,,9\n");

    let (exit, body) = applied(
        &package,
        &format!(
            r#"[{{"op": "set", "target": "Inputs!A2", "type": "number", "csv": "{}"}},
                {{"op": "calc", "full_calc_on_load": true}}]"#,
            values.display()
        ),
    );

    assert_eq!(exit, 0, "{body}");
    assert_eq!(
        body["operations"][0],
        serde_json::json!({
            "target": "Inputs!A2",
            "name": null,
            "sheet": "Inputs",
            "cell": "A2:C3",
            "address": "Inputs!A2:C3",
            "changed": true,
            "cells": 4,
            "written": 3,
            "cleared": 1,
            "inserted": 0,
            "formulas": 0,
        })
    );
    for key in ["cells", "written", "cleared", "inserted", "formulas"] {
        assert_eq!(body["operations"][1][key], serde_json::Value::Null, "{key}");
    }
}
