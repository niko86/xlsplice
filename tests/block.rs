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
//! A cell or a row the sheet does not hold is an _insertion_, put in where a
//! single `set` of it would put it, and held to the same guarantee.

mod support;

use std::path::{Path, PathBuf};

use support::binary::{self, exit_code, json};
use support::container::{
    CALC_CHAIN, CONTENT_TYPES, SHEET1, assert_same_bytes, assert_same_parts, part_text,
};
use support::workspace::{ARRAY_OVER_E1_G1, Copied, built, copy_of, fixture};
use xlsplice::batch::{self, Batch, Operation, WritePath, WriteType};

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

/// The feature fixture with a table on its Inputs sheet over A9:B11, whose
/// `displayName` is Samples and whose `name` is Table1: row 9 names its two
/// columns, put in after the sheet's last row, and rows 10 and 11, its body,
/// are rows the sheet does not hold. `header` is its `headerRowCount`,
/// absent where it is `None`, which is a header row of one.
///
/// No fixture holds a table, so the table part, the worksheet's relationship
/// to it, its content type and the worksheet's `<tableParts>` are put in
/// here, each by an edit that must change its part.
fn with_a_table(label: &str, header: Option<&str>) -> Copied {
    let count = header
        .map(|count| format!(r#" headerRowCount="{count}""#))
        .unwrap_or_default();
    let filter = match header {
        Some("0") => "",
        _ => r#"<autoFilter ref="A9:B11"/>"#,
    };
    let table = format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            "\n",
            r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
            r#"id="1" name="Table1" displayName="Samples" ref="A9:B11"{count} "#,
            r#"totalsRowShown="0">{filter}<tableColumns count="2">"#,
            r#"<tableColumn id="1" name="Depth"/><tableColumn id="2" name="Moisture"/>"#,
            r#"</tableColumns><tableStyleInfo name="TableStyleMedium2" showFirstColumn="0" "#,
            r#"showLastColumn="0" showRowStripes="1" showColumnStripes="0"/></table>"#
        ),
        count = count,
        filter = filter
    );
    let name = format!("{label}.xlsx");
    built(label, |workspace| {
        workspace.feature_edited(
            &name,
            &[
                (
                    SHEET1,
                    "</row></sheetData>",
                    concat!(
                        r#"</row><row r="9"><c r="A9" t="inlineStr"><is><t>Depth</t></is></c>"#,
                        r#"<c r="B9" t="inlineStr"><is><t>Moisture</t></is></c></row></sheetData>"#
                    ),
                ),
                (
                    SHEET1,
                    "</worksheet>",
                    r#"<tableParts count="1"><tablePart r:id="rId1"/></tableParts></worksheet>"#,
                ),
                (
                    "xl/worksheets/_rels/sheet1.xml.rels",
                    "",
                    concat!(
                        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
                        "\n",
                        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                        r#"<Relationship Id="rId1" "#,
                        r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/table" "#,
                        r#"Target="../tables/table1.xml"/></Relationships>"#
                    ),
                ),
                ("xl/tables/table1.xml", "", &table),
                (
                    CONTENT_TYPES,
                    "</Types>",
                    concat!(
                        r#"<Override PartName="/xl/tables/table1.xml" "#,
                        r#"ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/>"#,
                        "</Types>"
                    ),
                ),
            ],
        )
    })
}

/// The edits a block is refused over decide nothing on the way to them, so
/// the block over `target` of `text` must be refused alike by the two passes
/// and by the tree, in the same words; the binary must then refuse it as
/// `refused`, saying `says`, and leave the package as it was.
fn refused_on_either_path(package: &Path, target: &str, text: &str, says: &str) {
    let before = std::fs::read(package).expect("the package reads");
    let values = csv(package, "refused.csv", text);
    let asked = Batch::of(Operation::Set {
        target: target.to_owned(),
        write_type: WriteType::Auto,
        value: None,
        csv: Some(values.clone()),
        replace_formula: false,
    });
    let decided = |write_path: WritePath| match batch::decide(package, &asked, write_path) {
        Ok(_) => panic!("{target}: the block is refused by either path"),
        Err(err) => err,
    };
    let (two_passes, tree) = (decided(WritePath::TwoPasses), decided(WritePath::Tree));
    assert_eq!(two_passes, tree, "{target}");

    let out = block(package, target, &values, "auto", &[]);

    let message = refused(&out, 4, "refused");
    assert!(message.contains(says), "{target}: {message}");
    assert_eq!(message, two_passes.message(), "{target}");
    assert_eq!(
        std::fs::read(package).expect("the package reads"),
        before,
        "{target}"
    );
}

/// A block covering only part of a merged area is refused, naming the area,
/// and writes nothing: one over a column of it, one over a corner of it, and
/// one over a single cell of it that is not where its value is held. The
/// feature fixture's Inputs sheet merges B2:C3.
#[test]
fn a_block_cutting_a_merged_area_is_refused_naming_the_area() {
    for (target, text) in [
        ("Inputs!B2", "1\n2\n"),
        ("Inputs!A1", "1,2\n3,4\n"),
        ("Inputs!C3", "x\n"),
    ] {
        let package = copy_of("merge-cut", "feature.xlsx");
        refused_on_either_path(
            &package,
            target,
            text,
            "covers only part of the merged area Inputs!B2:C3",
        );
    }
}

/// A block over the whole of a merged area, or more, is written as the batch
/// of single-cell writes it stands for, and the area stays merged.
#[test]
fn a_block_wholly_covering_a_merged_area_is_written_and_the_area_stays_merged() {
    for (target, top_left, text) in [
        ("Inputs!B2", (2, 2), "1,2\n3,4\n"),
        ("Inputs!B1", (2, 1), ",\n5,\n,6\n"),
    ] {
        let blocked = copy_of("merge-whole", "feature.xlsx");
        let single = copy_of("merge-whole-singly", "feature.xlsx");
        let values = csv(&blocked, "whole.csv", text);

        let out = block(&blocked, target, &values, "auto", &[]);
        let one_by_one = applied(
            &single,
            &format!("[{}]", singles("Inputs", top_left, text, "auto").join(",")),
        );

        assert_eq!(out.0, 0, "{target}: {}", out.1);
        assert_eq!(one_by_one.0, 0, "{}", one_by_one.1);
        assert_same_parts(&single, &blocked);
        let (exit, body) = run(&[
            "merged",
            blocked.to_str().expect("a temporary path is text"),
            "Inputs",
        ]);
        assert_eq!(exit, 0, "{body}");
        assert_eq!(
            body["sheets"][0]["areas"][0]["area"],
            serde_json::json!("B2:C3"),
            "{body}"
        );
    }
}

/// A block over any cell of a table's header row is refused, naming the
/// table by its display name with its range, and writes nothing: one over a
/// header cell alone, and one reaching up into the header row from the body.
#[test]
fn a_block_over_a_tables_header_row_is_refused_naming_the_table() {
    for (target, text) in [("Inputs!B9", "x\n"), ("Inputs!A8", "1\n2\n")] {
        let package = with_a_table("header", None);
        refused_on_either_path(
            &package,
            target,
            text,
            "header row of the table Samples, Inputs!A9:B11",
        );
    }
}

/// A table's body may be written: a block over it, and a block over the top
/// row of a table with no header row, which has none to refuse, are each the
/// batch of single-cell writes they stand for.
#[test]
fn a_block_over_a_tables_body_is_its_batch_of_single_cell_writes() {
    for (header, target, top_left, text) in [
        (None, "Inputs!A10", (1, 10), "1,2\nS-001,3\n"),
        (Some("1"), "Inputs!B10", (2, 10), "7\n"),
        (Some("0"), "Inputs!A9", (1, 9), "4,x\n5\n"),
    ] {
        let blocked = with_a_table("body", header);
        let single = with_a_table("body-singly", header);
        let values = csv(&blocked, "body.csv", text);

        let out = block(&blocked, target, &values, "auto", &[]);
        let one_by_one = applied(
            &single,
            &format!("[{}]", singles("Inputs", top_left, text, "auto").join(",")),
        );

        assert_eq!(out.0, 0, "{header:?} {target}: {}", out.1);
        assert_eq!(one_by_one.0, 0, "{}", one_by_one.1);
        assert_same_parts(&single, &blocked);
    }
}

/// The batch of single-cell `set`s and `clear`s a block from `top_left`
/// of `text` stands for, under `kind`, in row order: what the guarantee a
/// block is defined by holds it to.
fn singles(sheet: &str, top_left: (u32, u32), text: &str, kind: &str) -> Vec<String> {
    let mut singles = Vec::new();
    for (row, line) in (top_left.1..).zip(text.lines()) {
        for (column, field) in (top_left.0..).zip(line.split(',')) {
            let target = format!("{sheet}!{}{row}", letter(column));
            singles.push(match field {
                "" => format!(r#"{{"op": "clear", "target": "{target}"}}"#),
                _ => format!(
                    r#"{{"op": "set", "target": "{target}", "type": "{}", "value": "{field}"}}"#,
                    match kind {
                        // The fields these tests write under auto are
                        // numbers spelled in digits and a point, or text.
                        "auto" if field.bytes().all(|b| b.is_ascii_digit() || b == b'.') => {
                            "number"
                        }
                        "auto" => "text",
                        kind => kind,
                    }
                ),
            });
        }
    }
    singles
}

/// The letter of column `column`, for the few columns these tests name.
fn letter(column: u32) -> char {
    char::from(b'A' + u8::try_from(column - 1).expect("a column these tests name"))
}

/// A block reaching cells and rows the sheet does not hold puts them in,
/// byte for byte as the batch of single-cell writes it stands for does. The
/// feature fixture's Inputs sheet holds rows 1 to 5 and 7, so a block over
/// F4:H9 puts cells into rows 4, 5 and 7, which it holds, puts row 6 in
/// between them, and puts rows 8 and 9 in after the last; row 8's fields are
/// all empty, and puts nothing in, as clears of absent cells do not, and so
/// does the empty field over G5.
#[test]
fn a_block_puts_in_the_cells_and_rows_the_sheet_does_not_hold() {
    let text = "1,a,2\n3,,4\n5,b\n6,7,8\n,,\nx,9,y\n";
    let blocked = copy_of("inserted", "feature.xlsx");
    let single = copy_of("inserted-singly", "feature.xlsx");
    let values = csv(&blocked, "inserted.csv", text);

    let out = block(&blocked, "Inputs!F4", &values, "auto", &[]);
    let one_by_one = applied(
        &single,
        &format!("[{}]", singles("Inputs", (6, 4), text, "auto").join(",")),
    );

    assert_eq!(out.0, 0, "{}", out.1);
    assert_eq!(one_by_one.0, 0, "{}", one_by_one.1);
    assert_same_parts(&single, &blocked);
    let entry = &out.1["operations"][0];
    assert_eq!(
        (&entry["inserted"], &entry["written"], &entry["cleared"]),
        (
            &serde_json::json!(12),
            &serde_json::json!(1),
            &serde_json::json!(0)
        ),
        "{entry}"
    );
    assert_eq!(
        read_back(&blocked, "Inputs", "F6:H9"),
        [
            ("F6".to_owned(), "n".to_owned(), serde_json::json!(5)),
            (
                "G6".to_owned(),
                "inlineStr".to_owned(),
                serde_json::json!("b")
            ),
            ("F7".to_owned(), "n".to_owned(), serde_json::json!(6)),
            ("G7".to_owned(), "n".to_owned(), serde_json::json!(7)),
            ("H7".to_owned(), "n".to_owned(), serde_json::json!(8)),
            (
                "F9".to_owned(),
                "inlineStr".to_owned(),
                serde_json::json!("x")
            ),
            ("G9".to_owned(), "n".to_owned(), serde_json::json!(9)),
            (
                "H9".to_owned(),
                "inlineStr".to_owned(),
                serde_json::json!("y")
            ),
        ]
    );
}

/// A cell a block puts in takes the style Excel would show it under: row 7
/// of the feature fixture declares a custom format, style 1, so F7 takes it;
/// column G is styled 2, so a cell put in under it takes that, in a row the
/// sheet holds and in one being put in; and F4, under neither, takes none.
/// A row put in carries its number and nothing else.
#[test]
fn a_cell_a_block_puts_in_takes_its_rows_style_else_its_columns_else_none() {
    let package = copy_of("styled", "feature.xlsx");
    let values = csv(&package, "styled.csv", "1,2\n\n3,4\n5\n");

    let out = block(&package, "Inputs!F4", &values, "number", &[]);

    assert_eq!(out.0, 0, "{}", out.1);
    let sheet = part_text(&package, SHEET1);
    for expected in [
        r#"<c r="F4"><v>1</v></c><c r="G4" s="2"><v>2</v></c></row>"#,
        r#"<row r="6"><c r="F6"><v>3</v></c><c r="G6" s="2"><v>4</v></c></row>"#,
        r#"<c r="F7" s="1"><v>5</v></c><c r="G7" s="3"/>"#,
    ] {
        assert!(sheet.contains(expected), "{expected}: {sheet}");
    }
}

/// A worksheet part whose sheet data is `empty`, holding no rows, in a
/// package of its own.
fn holding_no_rows(label: &str, empty: &str) -> support::workspace::Copied {
    let sheet = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1"/>{empty}<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/></worksheet>"#
    );
    built(label, |workspace| {
        let bare = workspace.sheet_package("bare.xlsx", "", r#"<c r="A1"><v>1</v></c>"#);
        workspace
            .like("empty.xlsx", &bare)
            .with_part(SHEET1, &sheet)
            .written()
    })
}

/// A sheet holding no rows, its sheet data written self-closing or open and
/// closed, takes a block's rows as it takes a single cell's: the element is
/// opened where it is self-closing, and each row goes in in row order. A
/// block giving values in one row is byte for byte the batch of single-cell
/// writes it stands for; one giving values in two is held to the text a
/// single cell's write gives each row.
#[test]
fn a_block_into_a_sheet_holding_no_rows_opens_its_sheet_data() {
    for (label, empty) in [
        ("closed", "<sheetData/>"),
        ("open", "<sheetData></sheetData>"),
    ] {
        let (blocked, single) = (
            holding_no_rows(label, empty),
            holding_no_rows(&format!("{label}-singly"), empty),
        );
        let text = "1,x\n";
        let values = csv(&blocked, "empty.csv", text);

        let out = block(&blocked, "Inputs!B2", &values, "auto", &[]);
        let one_by_one = applied(
            &single,
            &format!("[{}]", singles("Inputs", (2, 2), text, "auto").join(",")),
        );

        assert_eq!(out.0, 0, "{label}: {}", out.1);
        assert_eq!(one_by_one.0, 0, "{label}: {}", one_by_one.1);
        assert_same_parts(&single, &blocked);

        let two_rows = holding_no_rows(&format!("{label}-rows"), empty);
        let values = csv(&two_rows, "rows.csv", "1,x\n\n,2\n");
        let out = block(&two_rows, "Inputs!B2", &values, "auto", &[]);
        assert_eq!(out.0, 0, "{label}: {}", out.1);
        assert!(
            part_text(&two_rows, SHEET1).contains(concat!(
                r#"<sheetData><row r="2"><c r="B2"><v>1</v></c><c r="C2" t="inlineStr">"#,
                r#"<is><t>x</t></is></c></row><row r="4"><c r="C4"><v>2</v></c></row></sheetData>"#
            )),
            "{label}: {}",
            part_text(&two_rows, SHEET1)
        );
    }
}

/// The same block over two rows, held to the batch of single-cell writes it
/// stands for. That batch fails on master as it is: two `set`s into two rows
/// of a self-closing sheet data element each open the element, and the two
/// splices overlap. Two `set`s into one self-closing row the sheet holds
/// fail the same way; a block opens either once.
#[test]
#[ignore = "a batch of single-cell sets into two rows of a self-closing <sheetData/> fails \
            as internal (two splices overlap), a fault in the single-cell path that predates \
            blocks"]
fn a_block_into_two_rows_of_an_empty_sheet_data_is_its_batch_of_single_cell_writes() {
    let (blocked, single) = (
        holding_no_rows("closed", "<sheetData/>"),
        holding_no_rows("closed-singly", "<sheetData/>"),
    );
    let text = "1,x\n\n,2\n";
    let values = csv(&blocked, "empty.csv", text);

    let out = block(&blocked, "Inputs!B2", &values, "auto", &[]);
    let one_by_one = applied(
        &single,
        &format!("[{}]", singles("Inputs", (2, 2), text, "auto").join(",")),
    );

    assert_eq!(out.0, 0, "{}", out.1);
    assert_eq!(one_by_one.0, 0, "{}", one_by_one.1);
    assert_same_parts(&single, &blocked);
}

/// Another operation in the batch putting a cell into a row the block also
/// writes into, outside the block, makes one row of the two and not two: a
/// row the sheet does not hold, inside the block's rows and after the last,
/// and a row it holds. Each batch is byte for byte the batch of single-cell
/// writes it stands for.
#[test]
fn a_row_another_operation_puts_in_is_the_row_the_block_writes_into() {
    let text = "1,2\n3,4\n5,6\n";
    for (label, top_left, other) in [
        ("between", (6, 5), "Inputs!J6"),
        ("held", (6, 4), "Inputs!J5"),
        ("after", (6, 8), "Inputs!J9"),
        ("below", (6, 8), "Inputs!J12"),
        ("above", (6, 8), "Inputs!J6"),
    ] {
        let blocked = copy_of(label, "feature.xlsx");
        let single = copy_of(&format!("{label}-singly"), "feature.xlsx");
        let values = csv(&blocked, "shared.csv", text);
        let set_other =
            format!(r#"{{"op": "set", "target": "{other}", "type": "number", "value": "99"}}"#);
        let target = format!("Inputs!{}{}", letter(top_left.0), top_left.1);

        let out = applied(
            &blocked,
            &format!(
                r#"[{set_other}, {{"op": "set", "target": "{target}", "type": "auto", "csv": "{}"}}]"#,
                values.display()
            ),
        );
        let mut each = singles("Inputs", top_left, text, "auto");
        each.insert(0, set_other.clone());
        let one_by_one = applied(&single, &format!("[{}]", each.join(",")));

        assert_eq!(out.0, 0, "{label}: {}", out.1);
        assert_eq!(one_by_one.0, 0, "{label}: {}", one_by_one.1);
        assert_same_parts(&single, &blocked);
    }
}

/// Two blocks side by side over the rows a sheet does not hold put each row
/// in once, holding the cells of both.
#[test]
fn two_blocks_over_one_row_the_sheet_does_not_hold_put_it_in_once() {
    let blocked = copy_of("beside", "feature.xlsx");
    let single = copy_of("beside-singly", "feature.xlsx");
    let (left, right) = ("1,2\n3,4\n", "a\n\nb\n");
    let (left_csv, right_csv) = (
        csv(&blocked, "left.csv", left),
        csv(&blocked, "right.csv", right),
    );

    let out = applied(
        &blocked,
        &format!(
            r#"[{{"op": "set", "target": "Inputs!I8", "type": "auto", "csv": "{}"}},
                {{"op": "set", "target": "Inputs!B6", "type": "auto", "csv": "{}"}}]"#,
            right_csv.display(),
            left_csv.display()
        ),
    );
    let mut each = singles("Inputs", (9, 8), right, "auto");
    each.extend(singles("Inputs", (2, 6), left, "auto"));
    let one_by_one = applied(&single, &format!("[{}]", each.join(",")));

    assert_eq!(out.0, 0, "{}", out.1);
    assert_eq!(one_by_one.0, 0, "{}", one_by_one.1);
    assert_same_parts(&single, &blocked);
}

/// A sheet with no sheet data element has nowhere to put a cell: a block
/// giving one a value is refused as a single `set` of it is, naming the
/// first, and nothing is written.
#[test]
fn a_block_into_a_sheet_with_no_sheet_data_is_refused_as_a_set_is() {
    let package = built("nowhere", |workspace| {
        let bare = workspace.sheet_package("bare.xlsx", "", r#"<c r="A1"><v>1</v></c>"#);
        workspace
            .like("nowhere.xlsx", &bare)
            .with_part(
                SHEET1,
                r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="A1"/></worksheet>"#,
            )
            .written()
    });
    let before = std::fs::read(&*package).expect("the package reads");
    let values = csv(&package, "nowhere.csv", ",\n,7\n");

    let out = block(&package, "Inputs!A1", &values, "number", &[]);

    let message = refused(&out, 3, "not_found");
    assert!(
        message.contains("no cell Inputs!B2 to write to"),
        "{message}"
    );
    assert!(message.contains("has no sheet data element"), "{message}");
    assert_eq!(std::fs::read(&*package).expect("the package reads"), before);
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
