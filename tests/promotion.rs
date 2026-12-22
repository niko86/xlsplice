//! Contract tests for a _promotion_: a batch `set` at a _shared formula_'s
//! master with `"promote": true`, which writes the master as any cell is
//! written and makes the first _member_ in part order that no operation of
//! the batch names the group's master, carrying the old master's text moved
//! to its own cell (#156, ADR-0014).
//!
//! The member promoted may sit in a row no operation names, and the two
//! passes keep only the rows a write names (ADR-0012), so every case is
//! decided by both write paths and must come out the same. Every expected
//! text here was worked out by hand from Excel's rules, never by running the
//! shift.

mod support;

use std::path::{Path, PathBuf};

use support::container::{
    CALC_CHAIN, SHEET1, assert_only_these_differ, assert_same_bytes, part_text,
};
use support::formula_cases::{SHEET, package_of_cells};
use support::library::{envelope, under_json};
use support::promotion::{CHILD, Hand, SEVEN, Shape, batch, case_groups, master, shapes};
use support::workspace::{Copied, built, copy_of};
use xlsplice::batch::{self, Batch, Destination, WritePath};
use xlsplice::verb::{self, Trace};

/// The feature fixture's group 0 as Excel wrote it: the master E2 over
/// `E2:E5`, and E3, the first child.
const E2: &str = r#"<c r="E2"><f t="shared" ref="E2:E5" si="0">A2*2</f><v>4</v></c>"#;
const E3: &str = r#"<c r="E3"><f t="shared" si="0"/><v>6</v></c>"#;

/// A batch `set` of the number 7 at `target`, licensed to replace a formula
/// and asked to promote.
fn promoting(target: &str) -> serde_json::Value {
    serde_json::json!({
        "op": "set", "target": target, "type": "number", "value": "7",
        "replace_formula": true, "promote": true
    })
}

/// The batch `operations` written beside `package` by each write path, the
/// two passes and the tree, which must write the same bytes, and by `apply`,
/// which writes by the two passes: the file written and `apply`'s answer.
fn promoted(package: &Copied, operations: &[serde_json::Value]) -> (PathBuf, serde_json::Value) {
    let document = serde_json::json!(operations).to_string();
    let asked = Batch::parse(&document).expect("the batch parses");
    let written = |write_path: WritePath, name: &str| {
        let out = package.beside(name);
        batch::decide(package, &asked, write_path, &xlsplice::batch::Progress::OFF)
            .and_then(|decided| {
                decided.write(
                    &Destination::Out(out.clone()),
                    &xlsplice::batch::Progress::OFF,
                )
            })
            .unwrap_or_else(|err| panic!("{write_path:?} must write {document}: {err}"));
        out
    };
    let (two_passes, tree) = (
        written(WritePath::TwoPasses, "two-passes.xlsx"),
        written(WritePath::Tree, "tree.xlsx"),
    );
    assert_same_bytes(&two_passes, &tree);
    let file = package.beside("batch.json");
    std::fs::write(&file, &document).expect("the test writes its batch");
    let applied = package.beside("applied.xlsx");
    let out = under_json(verb::apply(
        package,
        &file,
        false,
        &Destination::Out(applied.clone()),
        false,
        &Trace::Off,
    ));
    assert_eq!(out.exit, 0, "{}", out.stdout);
    assert_same_bytes(&two_passes, &applied);
    (two_passes, envelope(&out))
}

/// The failure of the batch `operations` over `package`: decided alike, in
/// the same words, by the two passes and by the tree, and through `apply`
/// leaving the package as it was. Answers the exit code and the message.
fn refused(package: &Path, operations: &[serde_json::Value]) -> (u8, String) {
    let before = std::fs::read(package).expect("the package reads");
    let document = serde_json::json!(operations).to_string();
    let asked = Batch::parse(&document).expect("the batch parses");
    let decided = |write_path: WritePath| match batch::decide(
        package,
        &asked,
        write_path,
        &xlsplice::batch::Progress::OFF,
    ) {
        Ok(_) => panic!("{document}: refused by {write_path:?}"),
        Err(err) => err,
    };
    assert_eq!(
        decided(WritePath::TwoPasses),
        decided(WritePath::Tree),
        "{document}"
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
        "{document}: a refused write leaves the package as it was"
    );
    let message = envelope(&out)["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned();
    (out.exit, message)
}

/// What is wrong with `shape` written: its sheet other than the hand-worked
/// one, another part changed, or the answer other than the shape's.
fn wrong(shape: &Shape) -> Option<String> {
    let package = package_of_cells(&shape.before);
    let operations = batch(SHEET, &shape.written);
    let (written, answer) = promoted(&package, operations.as_array().expect("a batch"));
    assert_only_these_differ(&package, &written, &[SHEET1]);
    let wanted = part_text(&package_of_cells(&shape.after), SHEET1);
    let got = part_text(&written, SHEET1);
    let entries = answer["operations"]
        .as_array()
        .expect("an answer lists its operations");
    let answered: Vec<&serde_json::Value> =
        entries.iter().map(|entry| &entry["promoted"]).collect();
    let mut want_answered = vec![&shape.promoted];
    want_answered.extend(std::iter::repeat_n(
        &serde_json::Value::Null,
        entries.len() - 1,
    ));
    (got != wanted || answered != want_answered).then(|| {
        format!(
            "{}:\n  wrote  {got}\n  wanted {wanted}\n  answered {answered:?}",
            shape.what
        )
    })
}

/// The sentence a promotion is refused in where the text of the master at
/// `master`, over `range`, holds `what` and was to move to `member`.
fn refusal(master: &str, range: &str, member: &str, what: &str) -> String {
    format!(
        "operation at index 0 (set Inputs!{master}): xl/worksheets/sheet1.xml: cell \
         Inputs!{master} carries the formula shared across {range}, and its text holds {what}, \
         so it is not moved to {member} to promote that member, and nothing is written. To \
         write the cell, take its group out whole with a range clear over the group's range, \
         licensed to replace formulas."
    )
}

/// The acceptance case: E2 written with `promote` holds the new value and no
/// formula, and loses its calc chain entry; E3, in a row no operation names,
/// becomes the master over the members left, `E3:E5`, with E2's `A2*2` moved
/// down a row, and keeps its cached value and its entry. Nothing else of any
/// part moves, and the answer gives the cell promoted and its range.
#[test]
fn a_master_written_with_promote_hands_its_group_to_the_next_member() {
    let package = support::workspace::copy_of("promote-feature", "feature.xlsx");
    let sheet = part_text(&package, SHEET1);
    let chain = part_text(&package, CALC_CHAIN);

    let (written, answer) = promoted(&package, &[promoting("Inputs!E2")]);

    assert_only_these_differ(&package, &written, &[SHEET1, CALC_CHAIN]);
    assert_eq!(
        part_text(&written, SHEET1),
        sheet.replacen(E2, r#"<c r="E2"><v>7</v></c>"#, 1).replacen(
            E3,
            r#"<c r="E3"><f t="shared" ref="E3:E5" si="0">A3*2</f><v>6</v></c>"#,
            1
        )
    );
    assert_eq!(
        part_text(&written, CALC_CHAIN),
        chain.replacen(r#"<c r="E2" i="1" l="1"/>"#, "", 1)
    );
    let entry = &answer["operations"][0];
    assert_eq!(entry["changed"], true);
    assert_eq!(
        entry["promoted"],
        serde_json::json!({"cell": "E3", "range": "E3:E5"})
    );
}

/// Every shape #156 names, (a) to (f), and one for each formula case a group
/// can hold: the sheet holds the cells worked out by hand, nothing else of
/// the package moves, and the answer gives the cell promoted and its range,
/// or for (d) the cell made a plain formula, and `null` on the other write.
#[test]
fn every_promotion_leaves_the_cells_worked_out_by_hand() {
    let wrong: Vec<String> = shapes().iter().filter_map(wrong).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A member before its master in part order, which Excel does not write, is
/// promoted all the same: the first pass has passed its row unkept when it
/// meets the master, so the part is read by the tree, and the two paths write
/// the same bytes. B2's `A2*2` moves up a row to B1.
#[test]
fn a_member_before_its_master_is_the_one_promoted() {
    let cells = |list: [(&str, String); 3]| list.map(|(at, inner)| (at.to_owned(), inner)).to_vec();
    let shape = Shape {
        what: "a child at B1 before its master at B2".to_owned(),
        before: cells([
            ("B1", CHILD.to_owned()),
            ("B2", master("A2*2", "B1:B3")),
            ("B3", CHILD.to_owned()),
        ]),
        written: vec!["B2".to_owned()],
        after: cells([
            ("B1", master("A1*2", "B1:B3")),
            ("B2", SEVEN.to_owned()),
            ("B3", CHILD.to_owned()),
        ]),
        promoted: serde_json::json!({"cell": "B1", "range": "B1:B3"}),
    };
    assert_eq!(wrong(&shape), None);
}

/// A formula case holding what Excel never shares is refused, naming it,
/// and writes nothing.
#[test]
fn a_case_holding_what_excel_never_shares_is_refused_naming_it() {
    for case in case_groups() {
        let Hand::Refused(what) = case.hand else {
            continue;
        };
        let (x, y, z) = (&case.master, &case.next, &case.last);
        let range = format!("{x}:{z}");
        let package = package_of_cells(&[
            (x.clone(), master(&case.text, &range)),
            (y.clone(), CHILD.to_owned()),
            (z.clone(), CHILD.to_owned()),
        ]);

        let (exit, message) = refused(&package, &[promoting(&format!("Inputs!{x}"))]);

        assert_eq!(
            (exit, message),
            (4, refusal(x, &range, y, what)),
            "{}",
            case.name
        );
    }
}

/// The refusals no formula case reaches: a prefix over several sheets, a
/// union, a cell-shaped name before a space and a bracket (#158), and a
/// reference the move takes off the sheet, B1's A1 moved one column left to
/// A2.
#[test]
fn a_union_a_name_before_a_bracket_and_a_reference_off_the_sheet_are_refused() {
    let below = |text: &str| [("B1", master(text, "B1:B2")), ("B2", CHILD.to_owned())];
    let cases = [
        (
            below("SUM(Sheet2:Sheet3!A1)"),
            "B1:B2",
            "B2",
            "a reference with the sheet prefix Sheet2:Sheet3!",
        ),
        (
            below("SUM((A1,A2))"),
            "B1:B2",
            "B2",
            "the reference union (A1,A2)",
        ),
        (
            below("LOG10 (A1)"),
            "B1:B2",
            "B2",
            "LOG10 before whitespace and a bracket, an intersection that xlsplice does not \
             move (#158)",
        ),
        (
            [("B1", master("A1*2", "A1:B2")), ("A2", CHILD.to_owned())],
            "A1:B2",
            "A2",
            "the reference A1, which the move would take off the sheet",
        ),
    ];
    for (cells, range, member, what) in cases {
        let package = package_of_cells(&cells.map(|(at, inner)| (at.to_owned(), inner)));

        let (exit, message) = refused(&package, &[promoting("Inputs!B1")]);

        assert_eq!((exit, message), (4, refusal("B1", range, member, what)));
    }
}

/// `promote` at a cell that is no shared master is refused, saying what the
/// cell holds: a plain formula, a child, a value, and a cell the sheet does
/// not hold.
#[test]
fn promote_at_a_cell_that_is_no_master_is_refused() {
    let package = copy_of("promote-no-master", "feature.xlsx");
    for (cell, holds) in [
        ("E1", "holds the formula 'A1*2'"),
        ("E3", "takes its formula from shared group 0"),
        ("A1", "holds no formula"),
        ("F9", "holds no formula"),
    ] {
        let (exit, message) = refused(&package, &[promoting(&format!("Inputs!{cell}"))]);

        assert_eq!(exit, 4, "{message}");
        assert_eq!(
            message,
            format!(
                "operation at index 0 (set Inputs!{cell}): xl/worksheets/sheet1.xml: cell \
                 Inputs!{cell} {holds}, so it is no shared formula's master and has no group to \
                 hand to another member: \"promote\" is for a write to a master, the cell \
                 carrying its group's formula text and its range."
            )
        );
    }
}

/// `promote` with a range, a CSV file or a group is refused before the
/// package is read, as a usage error.
#[test]
fn promote_with_a_range_a_csv_file_or_a_group_is_a_usage_error() {
    let package = copy_of("promote-usage", "feature.xlsx");
    let with = |field: &str, value: &str| {
        let mut operation = promoting("Inputs!E2");
        if field == "range" {
            operation.as_object_mut().map(|op| op.remove("target"));
        }
        operation[field] = serde_json::json!(value);
        operation
    };
    let only_one_cell = "a set with \"promote\" writes the one cell its \"target\" names, a \
                         shared formula's master, and takes no \"range\" or \"csv\".";
    for (operation, target, says) in [
        (with("range", "Inputs!E2:E3"), "Inputs!E2:E3", only_one_cell),
        (with("csv", "block.csv"), "Inputs!E2", only_one_cell),
        (
            with("group", "E2:E5"),
            "Inputs!E2",
            "a set with \"promote\" writes its master and hands the group to another member, \
             and one with \"group\" gives the whole group new text: give one of the two.",
        ),
    ] {
        let (exit, message) = refused(&package, &[operation]);

        assert_eq!(exit, 2, "{message}");
        assert_eq!(
            message,
            format!("operation at index 0 (set {target}): {says}")
        );
    }
}

/// Where no other cell carries the master's group, or every other member is
/// written by another operation, no member is left: the master is replaced
/// as any formula is (#157), and the answer says nothing was promoted.
#[test]
fn with_no_member_left_nothing_is_promoted_and_the_answer_says_so() {
    let lone = built("promote-lone", |workspace| {
        workspace.feature_edited(
            "lone.xlsx",
            &[(
                SHEET1,
                r#"<c r="E1"><f>A1*2</f><v>2</v></c>"#,
                r#"<c r="E1"><f t="shared" ref="E1" si="1">A1*2</f><v>2</v></c>"#,
            )],
        )
    });
    let group: Vec<String> = ["E2", "E3", "E4", "E5"].map(str::to_owned).to_vec();
    let every_member = batch("Inputs", &group);
    let cases = [
        (lone, vec![promoting("Inputs!E1")], vec!["E1"]),
        (
            copy_of("promote-all-named", "feature.xlsx"),
            every_member.as_array().cloned().unwrap_or_default(),
            vec!["E2", "E3", "E4", "E5"],
        ),
    ];
    for (package, operations, sevens) in cases {
        let (written, answer) = promoted(&package, &operations);

        let sheet = part_text(&written, SHEET1);
        for cell in sevens {
            assert!(
                sheet.contains(&format!(r#"<c r="{cell}"><v>7</v></c>"#)),
                "{sheet}"
            );
        }
        assert_eq!(
            answer["operations"][0]["promoted"],
            serde_json::json!({"cell": null, "range": null})
        );
    }
}

/// A range clear in the batch names every cell of its range, not its first
/// alone, so the members it covers are not promoted: clearing E3:E4 beside
/// the write at E2 leaves E5, the one member left, which becomes a plain
/// formula with E2's `A2*2` moved down three rows and keeps its cached
/// value.
#[test]
fn the_members_a_range_clear_covers_are_not_the_one_promoted() {
    let package = copy_of("promote-past-a-range", "feature.xlsx");
    let operations = [
        promoting("Inputs!E2"),
        serde_json::json!({"op": "clear", "range": "Inputs!E3:E4", "replace_formula": true}),
    ];

    let (written, answer) = promoted(&package, &operations);

    let sheet = part_text(&written, SHEET1);
    for cell in [
        r#"<c r="E2"><v>7</v></c>"#,
        r#"<c r="E3"/>"#,
        r#"<c r="E4"/>"#,
        r#"<c r="E5"><f>A5*2</f><v>10</v></c>"#,
    ] {
        assert!(sheet.contains(cell), "no {cell} in: {sheet}");
    }
    assert_eq!(
        answer["operations"][0]["promoted"],
        serde_json::json!({"cell": "E5", "range": null})
    );
}

/// `promote` licenses no replace: without `replace_formula` a master with
/// children is refused as any formula is without the licence, naming its
/// text.
#[test]
fn promote_without_replace_formula_is_refused_as_a_formula_without_the_licence() {
    let package = copy_of("promote-unlicensed", "feature.xlsx");
    let mut operation = promoting("Inputs!E2");
    operation["replace_formula"] = serde_json::json!(false);

    let (exit, message) = refused(&package, &[operation]);

    assert_eq!(exit, 4, "{message}");
    assert_eq!(
        message,
        "operation at index 0 (set Inputs!E2): xl/worksheets/sheet1.xml: cell Inputs!E2 holds \
         the formula 'A2*2'; pass --replace-formula, or replace_formula: true in a batch, to \
         replace it and take its calc chain entry with it."
    );
}
