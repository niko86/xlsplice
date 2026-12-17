//! Contract tests for _insertions_ that share an element: several cells put
//! into one row the sheet holds, or several rows put into one sheet data, by
//! the operations of one batch.
//!
//! A batch is applied to one snapshot (ADR-0004), so no operation sees what
//! another puts in. What goes into one element is therefore settled once, by
//! the batch, and the assertion carrying the weight is that this comes to
//! what the same `set`s come to run one at a time: the batch written by the
//! two passes, the batch written by the tree, and the `set`s run one after
//! another, are the same package part for part. Where the element is written
//! self-closing, as Excel writes sheet data holding no rows and a row holding
//! no cells, each `set` alone opens it, and a batch of them opens it once
//! (#127).

mod support;

use std::path::{Path, PathBuf};

use support::binary::{self, exit_code, stderr};
use support::container::{SHEET1, SHEET3, assert_same_parts, part_text};
use support::workspace::{Workspace, built};
use xlsplice::batch::{self, Batch, Destination, WritePath};

/// One write: a target, the write type and the value.
type Write<'a> = (&'a str, &'a str, &'a str);

/// The feature fixture's Parameters sheet, as Excel saved it, holds no rows:
/// its sheet data is written `<sheetData/>`.
const PARAMETERS_EMPTY: &str = "<sheetData/>";

/// The feature fixture with a row 20 holding no cells added to its Inputs
/// sheet, after its last row, written as `row`.
fn with_row_20(workspace: &Workspace, row: &str) -> PathBuf {
    workspace.feature_edited(
        "row-20.xlsx",
        &[(SHEET1, "</sheetData>", &format!("{row}</sheetData>"))],
    )
}

/// The feature fixture as Excel saved it.
fn feature(workspace: &Workspace) -> PathBuf {
    workspace.feature_edited("feature.xlsx", &[])
}

/// `writes` as the JSON of one batch of `set`s.
fn batch_of(writes: &[Write]) -> String {
    let operations: Vec<String> = writes
        .iter()
        .map(|(target, kind, value)| {
            format!(
                r#"{{"op": "set", "target": "{target}", "type": "{kind}", "value": "{value}"}}"#
            )
        })
        .collect();
    format!("[{}]", operations.join(","))
}

/// `writes` made one at a time, each its own `set` through the binary, in
/// place.
fn one_at_a_time(package: &Path, writes: &[Write]) {
    let file = package.to_str().expect("a temporary path is text");
    for (target, kind, value) in writes {
        let out = binary::run(&["set", file, target, value, "--type", kind]);
        assert_eq!(exit_code(&out), 0, "set {target}: {}", stderr(&out));
    }
}

/// `writes` made as one batch, through `apply` and so by the two passes, in
/// place.
fn applied(package: &Path, writes: &[Write]) {
    let path = package.with_file_name("batch.json");
    std::fs::write(&path, batch_of(writes)).expect("the test writes its batch");
    let out = binary::run(&[
        "apply",
        package.to_str().expect("a temporary path is text"),
        path.to_str().expect("a temporary path is text"),
    ]);
    assert_eq!(exit_code(&out), 0, "apply {writes:?}: {}", stderr(&out));
}

/// `writes` made as one batch by the tree, in place.
fn by_the_tree(package: &Path, writes: &[Write]) {
    let batch = Batch::parse(&batch_of(writes)).expect("the test writes a batch");
    batch::decide(package, &batch, WritePath::Tree)
        .and_then(|decided| decided.write(&Destination::InPlace))
        .unwrap_or_else(|err| panic!("the tree writes {writes:?}: {err}"));
}

/// The guarantee: `writes` as one batch, by either path, is the package the
/// same writes made one at a time leave, part for part, on a package `build`
/// makes. Answers the text of `part` as the writes leave it, for a test to
/// pin besides.
fn as_one_at_a_time(
    label: &str,
    build: impl Fn(&Workspace) -> PathBuf,
    writes: &[Write],
    part: &str,
) -> String {
    let singly = built(&format!("{label}-singly"), &build);
    let two_passes = built(&format!("{label}-two-passes"), &build);
    let tree = built(&format!("{label}-tree"), &build);

    one_at_a_time(&singly, writes);
    applied(&two_passes, writes);
    by_the_tree(&tree, writes);

    assert_same_parts(&singly, &two_passes);
    assert_same_parts(&singly, &tree);
    part_text(&singly, part)
}

/// Rows put into sheet data written `<sheetData/>`, two and then three of
/// them and the three named out of row order, open the element once and go
/// in in row order, as the `set`s one at a time put them in.
#[test]
fn sets_into_absent_rows_of_an_empty_sheet_data_are_the_sets_one_at_a_time() {
    let two: &[Write] = &[
        ("Parameters!A1", "number", "1"),
        ("Parameters!A2", "text", "two"),
    ];
    let three: &[Write] = &[
        ("Parameters!B3", "number", "3"),
        ("Parameters!A1", "number", "1"),
        ("Parameters!C2", "text", "two"),
    ];
    for (label, writes, rows) in [
        (
            "two",
            two,
            r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>two</t></is></c></row></sheetData>"#,
        ),
        (
            "three",
            three,
            r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row><row r="2"><c r="C2" t="inlineStr"><is><t>two</t></is></c></row><row r="3"><c r="B3"><v>3</v></c></row></sheetData>"#,
        ),
    ] {
        let original = part_text(&built(label, feature), SHEET3);
        assert_eq!(original.matches(PARAMETERS_EMPTY).count(), 1);

        let written = as_one_at_a_time(label, feature, writes, SHEET3);

        assert_eq!(
            written,
            original.replacen(PARAMETERS_EMPTY, rows, 1),
            "{label}"
        );
    }
}

/// Cells put into a row the sheet holds but which holds no cells, two and
/// then three of them, each in both orders, open the row once and go in in
/// column order, as the `set`s one at a time put them in: in a row written
/// as bare as `<row r="20"/>`, and in one written as Excel writes a row
/// carrying a format, whose style each cell put in takes.
#[test]
fn sets_into_one_self_closing_row_are_the_sets_one_at_a_time() {
    let two: &[Write] = &[("Inputs!B20", "number", "2"), ("Inputs!C20", "text", "c")];
    let three: &[Write] = &[
        ("Inputs!B20", "number", "2"),
        ("Inputs!C20", "text", "c"),
        ("Inputs!F20", "bool", "true"),
    ];
    for (shape, row, cells) in [
        (
            "bare",
            r#"<row r="20"/>"#,
            r#"<row r="20"><c r="B20"><v>2</v></c><c r="C20" t="inlineStr"><is><t>c</t></is></c>"#,
        ),
        (
            "formatted",
            r#"<row r="20" s="1" customFormat="1" x14ac:dyDescent="0.2"/>"#,
            r#"<row r="20" s="1" customFormat="1" x14ac:dyDescent="0.2"><c r="B20" s="1"><v>2</v></c><c r="C20" s="1" t="inlineStr"><is><t>c</t></is></c>"#,
        ),
    ] {
        for (count, writes) in [("two", two), ("three", three)] {
            let mut reversed = writes.to_vec();
            reversed.reverse();
            for (order, writes) in [("forward", writes.to_vec()), ("reversed", reversed)] {
                let label = format!("{shape}-{count}-{order}");
                let build = |workspace: &Workspace| with_row_20(workspace, row);

                let written = as_one_at_a_time(&label, build, &writes, SHEET1);

                let opened = &written[written.find(r#"<row r="20""#).expect("row 20 is there")..];
                assert!(opened.starts_with(cells), "{label}: {opened}");
            }
        }
    }
}

/// Cells into a self-closing row of one sheet and rows into the `<sheetData/>`
/// of another, in one batch, land, each element opened once, as the `set`s
/// one at a time leave them.
#[test]
fn a_self_closing_row_and_an_empty_sheet_data_take_their_insertions_in_one_batch() {
    let writes: &[Write] = &[
        ("Inputs!C20", "number", "3"),
        ("Parameters!A2", "number", "2"),
        ("Inputs!B20", "number", "2"),
        ("Parameters!A1", "number", "1"),
    ];
    let build = |workspace: &Workspace| with_row_20(workspace, r#"<row r="20"/>"#);

    let inputs = as_one_at_a_time("mixed", build, writes, SHEET1);

    assert!(
        inputs.contains(r#"<row r="20"><c r="B20"><v>2</v></c><c r="C20"><v>3</v></c></row>"#),
        "{inputs}"
    );
}

/// A `set` of one cell of a self-closing row and a _block_ over others of
/// it, in one batch, open the row once between them, by either path, as the
/// cells written one at a time do: on the tree, the block's cells are put in
/// with the `set`'s rather than by a splice of the block's own.
#[test]
fn a_set_and_a_block_into_one_self_closing_row_open_it_once() {
    let build = |workspace: &Workspace| with_row_20(workspace, r#"<row r="20"/>"#);
    let singly = built("set-and-block-singly", build);
    let two_passes = built("set-and-block-two-passes", build);
    let tree = built("set-and-block-tree", build);
    let values = two_passes.with_file_name("values.csv");
    std::fs::write(&values, "3,4\n").expect("the test writes its CSV");
    let batch = format!(
        r#"[{{"op": "set", "target": "Inputs!D20", "type": "number", "value": "2"}},
            {{"op": "set", "target": "Inputs!B20", "type": "auto", "csv": "{}"}}]"#,
        values.display()
    );

    one_at_a_time(
        &singly,
        &[
            ("Inputs!B20", "number", "3"),
            ("Inputs!C20", "number", "4"),
            ("Inputs!D20", "number", "2"),
        ],
    );
    let path = two_passes.with_file_name("batch.json");
    std::fs::write(&path, &batch).expect("the test writes its batch");
    let out = binary::run(&[
        "apply",
        two_passes.to_str().expect("a temporary path is text"),
        path.to_str().expect("a temporary path is text"),
    ]);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let asked = Batch::parse(&batch).expect("the test writes a batch");
    batch::decide(&tree, &asked, WritePath::Tree)
        .and_then(|decided| decided.write(&Destination::InPlace))
        .unwrap_or_else(|err| panic!("the tree writes the batch: {err}"));

    assert_same_parts(&singly, &two_passes);
    assert_same_parts(&singly, &tree);
    assert!(
        part_text(&singly, SHEET1).contains(concat!(
            r#"<row r="20"><c r="B20"><v>3</v></c><c r="C20"><v>4</v></c>"#,
            r#"<c r="D20"><v>2</v></c></row>"#
        )),
        "one row, opened once"
    );
}
