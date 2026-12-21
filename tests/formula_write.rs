//! Contract tests for writing a formula into one cell: `set --type formula`
//! on the command line and a batch `set` of type `formula` (#138).
//!
//! A written formula is the cell's formula element and nothing else: no
//! value, no declared type, the cell's style kept. It lands where a single
//! value `set` lands, and is refused where one is refused. What it writes is
//! read back through the read verbs, as a caller would read it, and the
//! package around the sheet is held to the comparator in `support`.

mod support;

use std::path::Path;

use support::binary::{exit_code, run, stderr};
use support::container::{
    CALC_CHAIN, SHEET1, assert_only_these_differ, assert_same_bytes, assert_spliced, part_text,
};
use support::library::{envelope, under_json};
use support::workspace::{Workspace, copy_of, fixture};
use xlsplice::batch::{Destination, WriteType};
use xlsplice::cells::Filter;
use xlsplice::verb::{self, Trace};

/// A formula `set` that must succeed, and the envelope it answers with.
fn formula_set(package: &Path, target: &str, text: &str, replace: bool) -> serde_json::Value {
    let rendered = under_json(verb::set(
        package,
        target,
        WriteType::Formula,
        text,
        replace,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(rendered.exit, 0, "set {target} {text}: {}", rendered.stdout);
    envelope(&rendered)
}

#[test]
fn a_formula_is_written_as_the_cells_formula_with_no_value_and_no_type() {
    let package = copy_of("plain-cell", "plain.xlsx");

    let body = formula_set(&package, "Sheet1!A1", "B1+1", false);

    assert_eq!(body["operations"][0]["changed"], serde_json::json!(true));
    assert_only_these_differ(&fixture("plain.xlsx"), &package, &[SHEET1]);
    assert_spliced(
        &part_text(&fixture("plain.xlsx"), SHEET1),
        &part_text(&package, SHEET1),
        r#"<c r="A1"><v>1</v></c>"#,
        r#"<c r="A1"><f>B1+1</f></c>"#,
    );
}

/// argv end to end: clap offers `formula`, the text reaches the sheet
/// escaped as XML, and the read verbs give it back exactly as it was given,
/// with no value beside it. The cell is one the sheet does not hold, so it is
/// put in as a single write puts one in.
#[test]
fn a_formula_given_on_the_command_line_is_read_back_exactly_and_holds_no_value() {
    let package = copy_of("argv", "plain.xlsx");
    let given = r#"IF(A1<2,"a&b",A2&"<c>")"#;

    let out = run(&[
        "set",
        "--type",
        "formula",
        "--json",
        "--",
        &package.to_string_lossy(),
        "Sheet1!B3",
        given,
    ]);

    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_spliced(
        &part_text(&fixture("plain.xlsx"), SHEET1),
        &part_text(&package, SHEET1),
        r#"<c r="A3"><v>-3</v></c>"#,
        r#"<c r="A3"><v>-3</v></c><c r="B3"><f>IF(A1&lt;2,"a&amp;b",A2&amp;"&lt;c&gt;")</f></c>"#,
    );
    let listed = envelope(&under_json(verb::cells_filtered(
        &package,
        &["Sheet1".to_owned()],
        &Filter {
            formulas: true,
            ..Filter::default()
        },
        &Trace::Off,
    )));
    assert_eq!(
        listed["sheets"][0]["cells"]
            .as_array()
            .expect("cells answers with a list")
            .iter()
            .map(|cell| (cell["cell"].clone(), cell["formula"]["text"].clone()))
            .collect::<Vec<_>>(),
        [(serde_json::json!("B3"), serde_json::json!(given))],
        "the one formula on the sheet is the one written, as given"
    );
    let got = envelope(&under_json(verb::get(
        &package,
        &["Sheet1!B3".to_owned()],
        &Trace::Off,
    )));
    assert_eq!(
        got["cells"][0]["formula"]["role"],
        serde_json::json!("plain")
    );
    assert_eq!(got["cells"][0]["raw"], serde_json::Value::Null);
    assert_eq!(got["cells"][0]["value"], serde_json::Value::Null);
}

/// The cell keeps its element's other attributes: a styled cell written
/// self-closing, as Excel writes one holding nothing, is opened to take the
/// formula and keeps its style.
#[test]
fn a_formula_written_into_a_styled_empty_cell_keeps_its_style() {
    let package = copy_of("styled", "feature.xlsx");

    formula_set(&package, "Inputs!G7", "A1", false);

    assert_only_these_differ(&fixture("feature.xlsx"), &package, &[SHEET1]);
    assert_spliced(
        &part_text(&fixture("feature.xlsx"), SHEET1),
        &part_text(&package, SHEET1),
        r#"<c r="G7" s="3"/>"#,
        r#"<c r="G7" s="3"><f>A1</f></c>"#,
    );
}

/// The message of a `set` that failed, with its exit code and error code
/// asserted, and the package asserted untouched.
fn refused_set(fixture_name: &str, target: &str, text: &str, replace: bool) -> (u8, String) {
    let package = copy_of(&format!("refused-{target}-{text}"), fixture_name);
    let out = under_json(verb::set(
        &package,
        target,
        WriteType::Formula,
        text,
        replace,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_same_bytes(&fixture(fixture_name), &package);
    let message = envelope(&out)["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned();
    (out.exit, message)
}

/// A formula has one spelling, the stored one, so a leading `=` is refused
/// rather than taken off; text that is empty, or that the R1C1 reader cannot
/// read to its end, is no formula to store. Each is a usage error naming the
/// cell, and nothing else about the text is checked.
#[test]
fn a_leading_equals_sign_empty_text_and_unreadable_text_are_refused() {
    for (text, expected) in [
        (
            "=B1+1",
            "operation at index 0 (set Sheet1!A1): the formula for Sheet1!A1 begins with '=', \
             and a formula is given as the cell stores it, without one: give 'B1+1'.",
        ),
        (
            "",
            "operation at index 0 (set Sheet1!A1): the formula for Sheet1!A1 is empty. Give the \
             formula's text, or use clear to empty the cell.",
        ),
        (
            "=",
            "operation at index 0 (set Sheet1!A1): the formula for Sheet1!A1 is empty. Give the \
             formula's text, or use clear to empty the cell.",
        ),
        (
            r#"CONCAT("open,A1)"#,
            r#"operation at index 0 (set Sheet1!A1): the formula for Sheet1!A1, 'CONCAT("open,A1)', cannot be read to its end, so it is not stored. A string, a quoted sheet name or a square bracket left open is the usual cause; nothing else about a formula is checked, not even a parenthesis left open."#,
        ),
        (
            "Table1[Col",
            "operation at index 0 (set Sheet1!A1): the formula for Sheet1!A1, 'Table1[Col', \
             cannot be read to its end, so it is not stored. A string, a quoted sheet name or a \
             square bracket left open is the usual cause; nothing else about a formula is \
             checked, not even a parenthesis left open.",
        ),
    ] {
        let (exit, message) = refused_set("plain.xlsx", "Sheet1!A1", text, false);

        assert_eq!(exit, 2, "{text:?}: {message}");
        assert_eq!(message, expected, "{text:?}");
    }
}

/// Reading to the end is the one check, and the reader pairs no parenthesis:
/// a parenthesis left open, a trailing operator and an unknown function read
/// to their end, so each is written as given, as the refusal's message and
/// the docs say. The three are the issue's table (#150).
#[test]
fn a_parenthesis_left_open_a_trailing_operator_and_an_unknown_function_are_written() {
    for (text, written) in [
        ("SUM(B1", r#"<c r="A1"><f>SUM(B1</f></c>"#),
        ("B1+", r#"<c r="A1"><f>B1+</f></c>"#),
        ("NOTAFUNC(1)", r#"<c r="A1"><f>NOTAFUNC(1)</f></c>"#),
    ] {
        let package = copy_of("unchecked", "plain.xlsx");

        formula_set(&package, "Sheet1!A1", text, false);

        assert_spliced(
            &part_text(&fixture("plain.xlsx"), SHEET1),
            &part_text(&package, SHEET1),
            r#"<c r="A1"><v>1</v></c>"#,
            written,
        );
    }
}

/// A formula lands where a single value `set` lands: a cell holding a
/// formula is refused without `replace_formula`, naming the formula, and a
/// shared formula's master is refused even with it, since the group's
/// children take their text from it.
#[test]
fn a_formula_over_a_formula_is_refused_as_a_value_over_one_is() {
    // In feature.xlsx, D1 holds SUM(A1:A5), E2 is the master of the shared
    // group over E2:E5, and E3 a child of it.
    for (target, replace, expected) in [
        (
            "Inputs!D1",
            false,
            "operation at index 0 (set Inputs!D1): xl/worksheets/sheet1.xml: \
             cell Inputs!D1 holds the formula \
             'SUM(A1:A5)'; pass --replace-formula, or replace_formula: true in a batch, to \
             replace it and take its calc chain entry with it.",
        ),
        (
            "Inputs!E3",
            false,
            "operation at index 0 (set Inputs!E3): xl/worksheets/sheet1.xml: \
             cell Inputs!E3 takes its formula from shared \
             group 0; pass --replace-formula, or replace_formula: true in a batch, to replace \
             it and take its calc chain entry with it.",
        ),
        (
            "Inputs!E2",
            true,
            "operation at index 0 (set Inputs!E2): xl/worksheets/sheet1.xml: \
             cell Inputs!E2 carries the formula shared \
             across E2:E5; overwriting it would orphan the rest of the range. In a batch, \
             \"promote\": true hands the group to the first member left, and \"group\": \
             \"E2:E5\" on a formula gives every member the new text, each with \
             \"replace_formula\": true; otherwise write to a cell outside it.",
        ),
    ] {
        let (exit, message) = refused_set("feature.xlsx", target, "A1+1", replace);

        assert_eq!(exit, 4, "{target}: {message}");
        assert_eq!(message, expected, "{target}");
    }
}

/// A replaced formula takes its calc chain entry with it, and the formula
/// written in its place is given none: the calc chain is Excel's record of
/// what it calculated, and a formula xlsplice wrote has none until Excel
/// next saves.
#[test]
fn a_replaced_formula_takes_its_calc_chain_entry_and_the_written_one_gets_none() {
    let package = copy_of("replaced", "feature.xlsx");

    formula_set(&package, "Inputs!D1", "AVERAGE(A1:A5)", true);

    assert_only_these_differ(&fixture("feature.xlsx"), &package, &[SHEET1, CALC_CHAIN]);
    assert_spliced(
        &part_text(&fixture("feature.xlsx"), SHEET1),
        &part_text(&package, SHEET1),
        r#"<c r="D1"><f>SUM(A1:A5)</f><v>15</v></c>"#,
        r#"<c r="D1"><f>AVERAGE(A1:A5)</f></c>"#,
    );
    assert_spliced(
        &part_text(&fixture("feature.xlsx"), CALC_CHAIN),
        &part_text(&package, CALC_CHAIN),
        r#"<c r="E1" i="1"/><c r="D1" i="1"/>"#,
        r#"<c r="E1" i="1"/>"#,
    );
}

/// A batch is a document a caller writes, so the batch spelling of the type
/// is `"type": "formula"`, and what it writes is what the command line
/// writes, byte for byte.
#[test]
fn a_formula_in_a_batch_writes_the_same_sheet_bytes_as_the_command_line() {
    let by_verb = copy_of("by-verb", "feature.xlsx");
    let by_batch = copy_of("by-batch", "feature.xlsx");
    let text = r#"IF($A3=0,"zero","big")"#;
    let batch = by_batch.workspace().file(
        "batch.json",
        serde_json::json!([
            {"op": "set", "target": "Inputs!F3", "type": "formula", "value": text}
        ])
        .to_string()
        .as_bytes(),
    );

    formula_set(&by_verb, "Inputs!F3", text, false);
    let out = under_json(verb::apply(
        &by_batch,
        &batch,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));

    assert_eq!(out.exit, 0, "{}", out.stdout);
    assert_ne!(
        part_text(&by_batch, SHEET1),
        part_text(&fixture("feature.xlsx"), SHEET1),
        "the batch must have written the sheet"
    );
    assert_eq!(part_text(&by_batch, SHEET1), part_text(&by_verb, SHEET1));
}

/// The message of a batch that failed, from a batch document holding the
/// one operation `operation`, with the package asserted untouched.
fn refused_batch(label: &str, operation: serde_json::Value) -> (u8, String) {
    let package = copy_of(label, "feature.xlsx");
    let batch = package.workspace().file(
        "batch.json",
        serde_json::json!([operation]).to_string().as_bytes(),
    );
    let out = under_json(verb::apply(
        &package,
        &batch,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_same_bytes(&fixture("feature.xlsx"), &package);
    let message = envelope(&out)["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned();
    (out.exit, message)
}

/// A property holds a value, never a formula, and a block's fields are
/// values; a formula over a range is a write of its own (#139). Each is a
/// usage error saying so.
#[test]
fn a_property_and_a_block_refuse_the_formula_write_type() {
    let workspace = Workspace::new("block-csv");
    let csv = workspace.file("values.csv", b"A1+1,A2+1\n");
    for (label, operation, expected) in [
        (
            "props",
            serde_json::json!({"op": "props.set", "name": "Formula", "type": "formula", "value": "A1+1"}),
            "operation at index 0 (props.set Formula): write type formula is for a cell alone; \
             a property takes number, text, bool or date.",
        ),
        (
            "block",
            serde_json::json!({"op": "set", "target": "Inputs!F1", "type": "formula", "csv": csv}),
            "operation at index 0 (set Inputs!F1): a block's fields are values, and write \
             type formula is not one: give the block number, text, bool, date or auto. To \
             write one formula over a range, name the range in place of the target: as TARGET \
             on the command line, or with \"range\" in a batch.",
        ),
    ] {
        let (exit, message) = refused_batch(label, operation);

        assert_eq!(exit, 2, "{label}: {message}");
        assert_eq!(message, expected, "{label}");
    }
}

/// What `diff` tells a caller about a formula written into a package with no
/// calc chain: the sheet part differs and no other, so no calc chain part is
/// put in for the formula.
#[test]
fn diff_shows_only_the_sheet_part_changed_and_no_calc_chain_is_added() {
    let package = copy_of("diffed", "plain.xlsx");

    formula_set(&package, "Sheet1!A2", "A1*2", false);

    let compared = envelope(&under_json(verb::difference(
        &fixture("plain.xlsx"),
        &package,
        false,
        &Trace::Off,
    )));
    let differing: Vec<_> = compared["parts"]
        .as_array()
        .expect("diff answers with a list of parts")
        .iter()
        .filter(|part| part["status"] != serde_json::json!("identical"))
        .map(|part| (part["part"].clone(), part["status"].clone()))
        .collect();
    assert_eq!(
        differing,
        [(serde_json::json!(SHEET1), serde_json::json!("differs"))]
    );
}

/// clap reads `props set --type` before a verb is reached, so it does not
/// offer `formula` there, as it does not offer `auto`.
#[test]
fn props_set_on_the_command_line_does_not_offer_formula() {
    let package = copy_of("props-argv", "plain.xlsx");

    let out = run(&[
        "props",
        "set",
        &package.to_string_lossy(),
        "Stamp",
        "A1",
        "--type",
        "formula",
        "--json",
    ]);

    assert_eq!(exit_code(&out), 2);
    let message = support::binary::json(&out)["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned();
    assert!(message.contains("invalid value 'formula'"), "{message}");
    assert_same_bytes(&fixture("plain.xlsx"), &package);
}

/// A caller reading the answer cannot tell a formula's write from a value's:
/// the operation's entry and the parts are the ones a single value `set` of
/// the same cell answers with.
#[test]
fn a_formula_set_answers_as_a_single_value_set_does() {
    let by_formula = copy_of("answer-formula", "plain.xlsx");
    let by_value = copy_of("answer-value", "plain.xlsx");

    let formula = formula_set(&by_formula, "Sheet1!A2", "A1*2", false);
    let value = under_json(verb::set(
        &by_value,
        "Sheet1!A2",
        WriteType::Number,
        "5",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));

    let value = envelope(&value);
    assert_eq!(
        formula["operations"],
        serde_json::json!([{
            "address": "Sheet1!A2",
            "cell": "A2",
            "changed": true,
            "name": null,
            "sheet": "Sheet1",
            "target": "Sheet1!A2"
        }])
    );
    assert_eq!(formula["operations"], value["operations"]);
    assert_eq!(formula["parts"], value["parts"]);
}

/// A formula declares no type, so a cell that declared one loses it with its
/// value: a shared string's index, a boolean, and an inline string's text all
/// go, and what is left is the formula alone.
#[test]
fn a_formula_over_a_typed_cell_takes_its_type_away() {
    // In plain.xlsx, B1 holds shared string 0 and D1 a boolean.
    for (target, before, after) in [
        (
            "Sheet1!B1",
            r#"<c r="B1" t="s"><v>0</v></c>"#,
            r#"<c r="B1"><f>A1</f></c>"#,
        ),
        (
            "Sheet1!D1",
            r#"<c r="D1" t="b"><v>1</v></c>"#,
            r#"<c r="D1"><f>A1</f></c>"#,
        ),
    ] {
        let package = copy_of(&format!("typed-{target}"), "plain.xlsx");

        formula_set(&package, target, "A1", false);

        assert_only_these_differ(&fixture("plain.xlsx"), &package, &[SHEET1]);
        assert_spliced(
            &part_text(&fixture("plain.xlsx"), SHEET1),
            &part_text(&package, SHEET1),
            before,
            after,
        );
    }
}
