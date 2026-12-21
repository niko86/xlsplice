//! Contract tests for a formula written over a range: `set --type formula`
//! with a range as its target on the command line, and a batch `set` of type
//! `formula` with a `range` (#139).
//!
//! A range of more than one cell is stored as one shared formula: the master
//! at the top-left cell, carrying the text and the range, and every other
//! cell a child carrying only the group, so no reference is shifted here. A
//! range of one cell is a plain formula. It lands where a block lands. What it
//! writes is read back through the read verbs, as a caller would read it.

mod support;

use std::path::Path;

use support::container::{
    CALC_CHAIN, SHEET1, assert_only_these_differ, assert_same_bytes, assert_same_parts, part_text,
};
use support::library::{envelope, op, under_json};
use support::workspace::{ARRAY_OVER_E1_G1, built, copy_of, fixture, with_a_table};
use xlsplice::batch::{self, Batch, Destination, Operation, WritePath, WriteType};
use xlsplice::cells::Filter;
use xlsplice::verb::{self, Trace};

/// A formula `set` over `range` that must succeed, and the envelope it
/// answers with.
fn written_over(package: &Path, range: &str, text: &str, replace: bool) -> serde_json::Value {
    let rendered = under_json(verb::set(
        package,
        range,
        WriteType::Formula,
        text,
        replace,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(rendered.exit, 0, "set {range} {text}: {}", rendered.stdout);
    envelope(&rendered)
}

/// The rows of a sheet part, from the first row element to the end of the
/// sheet data, for asserting what a write left there.
fn sheet_data(xml: &str) -> &str {
    let start = xml.find("<sheetData>").expect("the part holds sheet data");
    let end = xml.find("</sheetData>").expect("the sheet data closes");
    &xml[start..end + "</sheetData>".len()]
}

#[test]
fn a_formula_over_a_range_is_one_shared_formula_master_first() {
    let package = copy_of("tracer", "plain.xlsx");

    let body = written_over(&package, "Sheet1!F1:F3", "A1*2", false);

    assert_eq!(body["operations"][0]["changed"], serde_json::json!(true));
    assert_only_these_differ(&fixture("plain.xlsx"), &package, &[SHEET1]);
    assert_eq!(
        sheet_data(&part_text(&package, SHEET1)),
        concat!(
            r#"<sheetData><row r="1" spans="1:4" x14ac:dyDescent="0.2"><c r="A1"><v>1</v></c>"#,
            r#"<c r="B1" t="s"><v>0</v></c><c r="C1" s="1"><v>46276</v></c>"#,
            r#"<c r="D1" t="b"><v>1</v></c>"#,
            r#"<c r="F1"><f t="shared" ref="F1:F3" si="0">A1*2</f></c></row>"#,
            r#"<row r="2" spans="1:4" x14ac:dyDescent="0.2"><c r="A2"><v>2.5</v></c>"#,
            r#"<c r="F2"><f t="shared" si="0"/></c></row>"#,
            r#"<row r="3" spans="1:4" x14ac:dyDescent="0.2"><c r="A3"><v>-3</v></c>"#,
            r#"<c r="F3"><f t="shared" si="0"/></c></row></sheetData>"#,
        )
    );
}

/// The read verbs a caller checks a write with: `formulas` lists the range
/// as one distinct formula counted over every cell of it, and `cells
/// --formulas --r1c1` gives every cell of it the same R1C1 form, which is
/// what a formula moved to each cell's place is. Rows the sheet does not hold
/// are put in, and nothing but the sheet part changes.
#[test]
fn a_formula_over_500_rows_is_one_distinct_formula_with_one_r1c1_form() {
    let package = copy_of("five-hundred", "plain.xlsx");

    let body = written_over(&package, "Sheet1!D3:D502", "A3*2", false);

    assert_eq!(body["operations"][0]["cells"], serde_json::json!(500));
    assert_eq!(body["operations"][0]["formulas"], serde_json::json!(0));
    assert_eq!(
        body["operations"][0]["address"],
        serde_json::json!("Sheet1!D3:D502")
    );
    let distinct = envelope(&under_json(verb::formulas(
        &package,
        &["Sheet1".to_owned()],
        &Trace::Off,
    )));
    assert_eq!(
        distinct["sheets"][0]["formulas"],
        serde_json::json!([{
            "count": 500,
            "first": "Sheet1!D3",
            "r1c1": "RC[-3]*2",
            "text": "A3*2"
        }])
    );
    let listed = envelope(&under_json(verb::cells_in(
        &package,
        &["Sheet1".to_owned()],
        &Filter {
            formulas: true,
            ..Filter::default()
        },
        true,
        &Trace::Off,
    )));
    let cells = listed["sheets"][0]["cells"]
        .as_array()
        .expect("cells answers with a list");
    assert_eq!(cells.len(), 500);
    assert!(
        cells
            .iter()
            .all(|cell| cell["formula"]["r1c1"] == serde_json::json!("RC[-3]*2")),
        "every cell of the range has the master's R1C1 form"
    );
    assert_eq!(differing(&fixture("plain.xlsx"), &package), [SHEET1]);
}

/// The parts `diff` says differ between two packages, in its order.
fn differing(before: &Path, after: &Path) -> Vec<String> {
    let compared = envelope(&under_json(verb::difference(
        before,
        after,
        false,
        &Trace::Off,
    )));
    compared["parts"]
        .as_array()
        .expect("diff answers with a list of parts")
        .iter()
        .filter(|part| part["status"] != serde_json::json!("identical"))
        .map(|part| part["part"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// A range of one cell is a plain formula, the bytes a single formula's write
/// gives, whether the command line spells it with two corners or a batch
/// names it as a one-cell range.
#[test]
fn a_range_of_one_cell_writes_what_a_single_formula_write_does() {
    let single = copy_of("one-single", "plain.xlsx");
    let by_corners = copy_of("one-corners", "plain.xlsx");
    let by_batch = copy_of("one-batch", "plain.xlsx");

    let rendered = under_json(verb::set(
        &single,
        "Sheet1!F2",
        WriteType::Formula,
        "A2+1",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(rendered.exit, 0, "{}", rendered.stdout);
    written_over(&by_corners, "Sheet1!F2:F2", "A2+1", false);
    applied(
        &by_batch,
        serde_json::json!([
            {"op": "set", "range": "Sheet1!F2", "type": "formula", "value": "A2+1"}
        ]),
    );

    let expected = part_text(&single, SHEET1);
    assert!(
        expected.contains(r#"<c r="F2"><f>A2+1</f></c>"#),
        "the single write is a plain formula: {expected}"
    );
    assert_eq!(part_text(&by_corners, SHEET1), expected);
    assert_eq!(part_text(&by_batch, SHEET1), expected);
}

/// `apply` the batch document `operations` to `package`, which must
/// succeed, and the envelope it answers with.
fn applied(
    package: &support::workspace::Copied,
    operations: serde_json::Value,
) -> serde_json::Value {
    let batch = package
        .workspace()
        .file("batch.json", operations.to_string().as_bytes());
    let out = under_json(verb::apply(
        package,
        &batch,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(out.exit, 0, "{}", out.stdout);
    envelope(&out)
}

/// The group is one above the highest any cell of the part carries, not the
/// next after however many there are, so it is one no formula uses; and two
/// formulas written over ranges of one sheet in one batch take two groups.
#[test]
fn a_formula_over_a_range_takes_a_group_no_formula_in_the_part_uses() {
    let package = built("groups", |workspace| {
        workspace.sheet_package(
            "groups.xlsx",
            "",
            concat!(
                r#"<c r="A1"><f t="shared" ref="A1:B1" si="5">1</f><v>1</v></c>"#,
                r#"<c r="B1"><f t="shared" si="5"/><v>1</v></c>"#,
                r#"<c r="C1"><f t="shared" ref="C1" si="0">2</f><v>2</v></c>"#
            ),
        )
    });

    applied(
        &package,
        serde_json::json!([
            {"op": "set", "range": "Inputs!A3:A4", "type": "formula", "value": "A1"},
            {"op": "set", "range": "Inputs!B3:B4", "type": "formula", "value": "B1"}
        ]),
    );

    let sheet = part_text(&package, SHEET1);
    for expected in [
        r#"<c r="A3"><f t="shared" ref="A3:A4" si="6">A1</f></c>"#,
        r#"<c r="A4"><f t="shared" si="6"/></c>"#,
        r#"<c r="B3"><f t="shared" ref="B3:B4" si="7">B1</f></c>"#,
        r#"<c r="B4"><f t="shared" si="7"/></c>"#,
    ] {
        assert!(sheet.contains(expected), "{expected} in {sheet}");
    }
}

/// With the licence, a range holding every cell of a shared group writes
/// over the whole of it: the new master and children land where the old
/// ones were, under a new group, the old group's calc chain entries go, and
/// the report counts the cells written and the formulas replaced. The two
/// passes and the tree write the same bytes.
#[test]
fn a_range_over_a_whole_shared_group_replaces_it_with_the_licence() {
    // In feature.xlsx, E2 is the master of the group 0 over E2:E5.
    let package = copy_of("whole-group", "feature.xlsx");
    let asked = Batch::of(op::replacing(Operation::Set {
        target: None,
        range: Some("Inputs!E2:E5".to_owned()),
        group: None,
        write_type: WriteType::Formula,
        value: Some("A2*3".to_owned()),
        csv: None,
        replace_formula: false,
        promote: false,
    }));
    let written = |write_path: WritePath, name: &str| {
        let out = package.beside(name);
        batch::decide(
            &package,
            &asked,
            write_path,
            &xlsplice::batch::Progress::OFF,
        )
        .and_then(|decided| {
            decided.write(
                &Destination::Out(out.clone()),
                &xlsplice::batch::Progress::OFF,
            )
        })
        .unwrap_or_else(|err| panic!("{write_path:?} must write: {err}"));
        out
    };
    let two_passes = written(WritePath::TwoPasses, "two-passes.xlsx");
    let tree = written(WritePath::Tree, "tree.xlsx");

    assert_same_parts(&two_passes, &tree);
    let sheet = part_text(&two_passes, SHEET1);
    for expected in [
        r#"<c r="E2"><f t="shared" ref="E2:E5" si="1">A2*3</f></c>"#,
        r#"<c r="E3"><f t="shared" si="1"/></c>"#,
        r#"<c r="E5"><f t="shared" si="1"/></c>"#,
    ] {
        assert!(sheet.contains(expected), "{expected} in {sheet}");
    }
    assert_eq!(
        part_text(&two_passes, CALC_CHAIN),
        part_text(&fixture("feature.xlsx"), CALC_CHAIN).replace(
            r#"<c r="E2" i="1" l="1"/><c r="E3" i="1"/><c r="E4" i="1"/><c r="E5" i="1"/><c r="E1" i="1"/>"#,
            r#"<c r="E1" i="1"/>"#
        )
    );
    assert_eq!(
        differing(&fixture("feature.xlsx"), &two_passes),
        [SHEET1, CALC_CHAIN]
    );

    let body = written_over(&package, "Inputs!E2:E5", "A2*3", true);
    assert_eq!(body["operations"][0]["cells"], serde_json::json!(4));
    assert_eq!(body["operations"][0]["formulas"], serde_json::json!(4));
}

/// The failure of the batch document holding the one operation `operation`
/// over `package`: decided alike, in the same words, by the two passes and
/// by the tree, and through `apply` leaving the package as it was. Answers
/// the exit code and the message.
fn refused(package: &Path, operation: serde_json::Value) -> (u8, String) {
    let before = std::fs::read(package).expect("the package reads");
    let document = serde_json::json!([operation]).to_string();
    let asked = Batch::parse(&document).expect("the batch parses");
    let decided = |write_path: WritePath| match batch::decide(
        package,
        &asked,
        write_path,
        &xlsplice::batch::Progress::OFF,
    ) {
        Ok(_) => panic!("{operation}: refused by either path"),
        Err(err) => err,
    };
    assert_eq!(
        decided(WritePath::TwoPasses),
        decided(WritePath::Tree),
        "{operation}"
    );
    let file = package.with_extension("json");
    std::fs::write(&file, &document).expect("the test writes its batch");
    let out = under_json(verb::apply(
        package,
        &file,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(
        std::fs::read(package).expect("the package reads"),
        before,
        "{operation}: a refused write leaves the package as it was"
    );
    let message = envelope(&out)["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned();
    (out.exit, message)
}

/// A batch `set` of type `formula` over `range`, licensed to replace
/// formulas where `replace` says so.
fn over(range: &str, text: &str, replace: bool) -> serde_json::Value {
    serde_json::json!({
        "op": "set", "range": range, "type": "formula", "value": text,
        "replace_formula": replace
    })
}

/// What the caller gave wrong, whatever the package holds, is a usage
/// error: values over a range, which a block writes; a set naming both a
/// target and a range, or neither; and a formula the single write refuses,
/// named by the range's top-left cell.
#[test]
fn a_range_set_the_caller_got_wrong_is_a_usage_error() {
    let package = copy_of("usage", "plain.xlsx");
    for (operation, expected) in [
        (
            serde_json::json!({"op": "set", "range": "Sheet1!D3:D5", "type": "number", "value": "5"}),
            "operation at index 0 (set Sheet1!D3:D5): 'Sheet1!D3:D5' is a range, and only a \
             formula is written over a range. To write values over one, write a block: --csv, \
             or \"csv\" in a batch, holding the values, with the range's top-left cell as the \
             target.",
        ),
        (
            serde_json::json!({
                "op": "set", "target": "Sheet1!D3", "range": "Sheet1!D3:D5",
                "type": "formula", "value": "A3"
            }),
            "operation at index 0 (set Sheet1!D3): a set names the cell it writes with \
             \"target\", or the range a formula is written over with \"range\": one of the \
             two, and not both.",
        ),
        (
            serde_json::json!({"op": "set", "type": "formula", "value": "A3"}),
            "operation at index 0 (set): a set names the cell it writes with \"target\", or \
             the range a formula is written over with \"range\": one of the two, and not both.",
        ),
        (
            over("Sheet1!D5:D3", "=A3", false),
            "operation at index 0 (set Sheet1!D5:D3): the formula for Sheet1!D3 begins with \
             '=', and a formula is given as the cell stores it, without one: give 'A3'.",
        ),
    ] {
        let (exit, message) = refused(&package, operation.clone());

        assert_eq!(exit, 2, "{operation}: {message}");
        assert_eq!(message, expected, "{operation}");
    }
}

/// Where a formula written over a range may land is a block's rule, and each
/// refusal is a block's, worded for a range: a formula without the licence,
/// a shared group cut, a merged area cut, a spill cell whose anchor is
/// outside, a table's header row, and a sheet with no group left above its
/// highest.
#[test]
fn a_formula_over_a_range_is_refused_where_a_block_is() {
    let arrayed = built("arrayed", |workspace| {
        workspace.feature_edited("arrayed.xlsx", &ARRAY_OVER_E1_G1)
    });
    let tabled = with_a_table("tabled", None);
    let topped = built("topped", |workspace| {
        workspace.sheet_package(
            "topped.xlsx",
            "",
            r#"<c r="A1"><f t="shared" ref="A1:B1" si="4294967295">1</f><v>1</v></c><c r="B1"><f t="shared" si="4294967295"/><v>1</v></c>"#,
        )
    });
    let feature = copy_of("refusals", "feature.xlsx");
    for (package, operation, expected) in [
        (
            &*feature,
            over("Inputs!D1:D2", "A1", false),
            "operation at index 0 (set Inputs!D1:D2): xl/worksheets/sheet1.xml: range \
             Inputs!D1:D2 holds a formula, in Inputs!D1; pass --replace-formula, or \
             replace_formula: true in a batch, to write over them and take their calc chain \
             entries with them.",
        ),
        (
            &*feature,
            over("Inputs!E2:E3", "A1", true),
            "operation at index 0 (set Inputs!E2:E3): xl/worksheets/sheet1.xml: range \
             Inputs!E2:E3 cuts shared group 0, whose master is Inputs!E2 with the formula \
             'A2*2': a master goes only with every cell carrying its group, wherever in the \
             sheet they sit, and the 2 cells it leaves outside the range are E4 and E5. Take \
             every one of them into the range, or leave Inputs!E2 out of it; no flag licenses \
             a cut.",
        ),
        (
            &*feature,
            over("Inputs!B3:B4", "A1", false),
            "operation at index 0 (set Inputs!B3:B4): xl/worksheets/sheet1.xml: range \
             Inputs!B3:B4 covers only part of the merged area Inputs!B2:C3: a formula written \
             over a range writes a merged area whole or leaves it alone. Take all of it into \
             the range, or none of it.",
        ),
        (
            &*arrayed,
            over("Inputs!E1:F1", "A1", true),
            "operation at index 0 (set Inputs!E1:F1): xl/worksheets/sheet1.xml: range \
             Inputs!E1:F1 cuts the array formula 'A1:C1*2' anchored at Inputs!E1 over E1:G1: \
             it goes only with its whole ref, and the one cell it leaves outside the range is \
             G1. Take all of Inputs!E1:G1 into the range, or leave Inputs!E1 out of it; no flag \
             licenses a cut.",
        ),
        (
            &*arrayed,
            over("Inputs!F1:F2", "A1", true),
            "operation at index 0 (set Inputs!F1:F2): xl/worksheets/sheet1.xml: cell \
             Inputs!F1 is a spill cell of the array formula 'A1:C1*2' anchored at E1 over \
             E1:G1: it shows part of that result and holds nothing of its own, so no flag \
             licenses a write to it. The array formula goes only with its whole ref: clear all \
             of Inputs!E1:G1 at once to remove it.",
        ),
        (
            &*tabled,
            over("Inputs!A9:A10", "A1", false),
            "operation at index 0 (set Inputs!A9:A10): xl/worksheets/sheet1.xml: range \
             Inputs!A9:A10 is over the header row of the table Samples, Inputs!A9:B11: a \
             formula written over a range may write a table's body, but not the header naming \
             its columns. Start the range below row 9, or keep it out of the table.",
        ),
        (
            &*topped,
            over("Inputs!A3:A4", "A1", false),
            "operation at index 0 (set Inputs!A3:A4): xl/worksheets/sheet1.xml: sheet \
             'Inputs' holds shared group 4294967295, the highest there can be, so a formula \
             written over a range has no group above it to be stored under. Write the formula \
             into each cell with a set of its own instead, each with its references as they \
             are in that cell.",
        ),
    ] {
        let (exit, message) = refused(package, operation.clone());

        assert_eq!(exit, 4, "{operation}: {message}");
        assert_eq!(message, expected, "{operation}");
    }
}

/// A formula written over a range writes every cell of it, so another
/// operation of the batch naming one of them names that cell twice.
#[test]
fn a_cell_inside_a_formula_range_named_again_refuses_the_batch() {
    let package = copy_of("twice", "plain.xlsx");

    let document = serde_json::json!([
        over("Sheet1!D3:D5", "A3", false),
        {"op": "set", "target": "Sheet1!D4", "type": "number", "value": "1"}
    ])
    .to_string();
    let file = package.workspace().file("batch.json", document.as_bytes());
    let out = under_json(verb::apply(
        &package,
        &file,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));

    assert_eq!(out.exit, 2);
    assert_eq!(
        envelope(&out)["error"]["message"],
        serde_json::json!(
            "the operations at index 0 and 1 both name cell Sheet1!D4, which the range \
             Sheet1!D3:D5 writes; a batch is applied to the package as it was read, so one \
             cell cannot be asked two things at once. Give each cell to one operation."
        )
    );
    assert_same_bytes(&fixture("plain.xlsx"), &package);
}

/// A batch names the range with `"range"`, the command line with a target
/// holding a colon, and both write the same bytes.
#[test]
fn a_formula_range_in_a_batch_writes_what_the_command_line_writes() {
    let by_verb = copy_of("range-verb", "feature.xlsx");
    let by_batch = copy_of("range-batch", "feature.xlsx");

    written_over(&by_verb, "Inputs!F2:G4", "$A2+B$1", false);
    applied(
        &by_batch,
        serde_json::json!([over("Inputs!F2:G4", "$A2+B$1", false)]),
    );

    let written = part_text(&by_batch, SHEET1);
    assert!(
        written.contains(r#"<c r="F2"><f t="shared" ref="F2:G4" si="1">$A2+B$1</f></c>"#),
        "{written}"
    );
    assert_eq!(written, part_text(&by_verb, SHEET1));
}

/// The group a batch has already given a formula written over a range of a
/// sheet counts as one the sheet holds: where it is the highest there can
/// be, the next such formula of the batch on that sheet is refused, saying
/// which group is in the way and that the batch gave it.
#[test]
fn a_group_the_batch_took_is_one_the_next_range_must_go_above() {
    let package = built("next-to-top", |workspace| {
        workspace.sheet_package(
            "next-to-top.xlsx",
            "",
            r#"<c r="A1"><f t="shared" ref="A1:B1" si="4294967294">1</f><v>1</v></c><c r="B1"><f t="shared" si="4294967294"/><v>1</v></c>"#,
        )
    });
    let document = serde_json::json!([
        over("Inputs!A3:A4", "A1", false),
        over("Inputs!B3:B4", "B1", false)
    ])
    .to_string();
    let file = package.workspace().file("batch.json", document.as_bytes());

    let out = under_json(verb::apply(
        &package,
        &file,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));

    assert_eq!(out.exit, 4);
    assert_eq!(
        envelope(&out)["error"]["message"],
        serde_json::json!(
            "operation at index 1 (set Inputs!B3:B4): xl/worksheets/sheet1.xml: a formula \
             written over another range of sheet 'Inputs' in this batch takes shared group \
             4294967295, the highest there can be, so a formula written over a range has no \
             group above it to be stored under. Write the formula into each cell with a set of \
             its own instead, each with its references as they are in that cell."
        )
    );
}

/// The two passes and the tree write the same package for a formula written
/// over a range that puts cells into rows the sheet holds, puts in rows it
/// does not, writes over held cells of every stored type, and takes two
/// groups in one batch.
#[test]
fn the_two_passes_and_the_tree_write_a_formula_range_alike() {
    for (fixture_name, operations) in [
        (
            "plain.xlsx",
            serde_json::json!([over("Sheet1!A1:F600", "$A1*2", false)]),
        ),
        (
            "feature.xlsx",
            serde_json::json!([
                over("Inputs!F1:G9", "A1", false),
                over("Inputs!H3:H3", "B1", false),
                over("Inputs!I2:J4", "C1", false)
            ]),
        ),
    ] {
        let package = copy_of(&format!("paths-{fixture_name}"), fixture_name);
        let asked = Batch::parse(&operations.to_string()).expect("the batch parses");
        let written = |write_path: WritePath, name: &str| {
            let out = package.beside(name);
            batch::decide(
                &package,
                &asked,
                write_path,
                &xlsplice::batch::Progress::OFF,
            )
            .and_then(|decided| {
                decided.write(
                    &Destination::Out(out.clone()),
                    &xlsplice::batch::Progress::OFF,
                )
            })
            .unwrap_or_else(|err| panic!("{fixture_name} {write_path:?} must write: {err}"));
            out
        };

        let two_passes = written(WritePath::TwoPasses, "two-passes.xlsx");
        let tree = written(WritePath::Tree, "tree.xlsx");

        assert_ne!(
            part_text(&two_passes, SHEET1),
            part_text(&fixture(fixture_name), SHEET1),
            "{fixture_name}: the batch writes the sheet"
        );
        assert_same_parts(&two_passes, &tree);
    }
}
