//! Contract tests for a write to a _shared formula_'s master that no other
//! cell of its part carries the group of (#157).
//!
//! Such a master has no child to orphan, so the write is a formula replace
//! like any other: licensed by `replace_formula` and refused without it, in
//! the words a plain formula is refused in, and taking the cell's calc chain
//! entry with it. A master with even one child is refused as it always was,
//! since overwriting it orphans that child (ADR-0014 is where a promotion
//! comes in, in #156). Whether a group has another member is a question
//! about the whole sheet, and the two passes read only the rows a write
//! names, so every case is decided by both write paths and must come out the
//! same.

mod support;

use std::path::{Path, PathBuf};

use support::container::{
    CALC_CHAIN, SHEET1, assert_only_these_differ, assert_same_parts, part_text,
};
use support::library::{envelope, under_json};
use support::workspace::{Copied, built};
use xlsplice::batch::{self, Batch, Destination, WritePath};
use xlsplice::verb::{self, Trace};

/// The feature fixture's calc chain, as Excel wrote it: group 0's members
/// E2 to E5, then E1 and D1.
const CHAIN: &str = r#"<c r="E2" i="1" l="1"/><c r="E3" i="1"/><c r="E4" i="1"/><c r="E5" i="1"/><c r="E1" i="1"/><c r="D1" i="1"/>"#;

/// The feature fixture with the plain formula `plain`, as Excel
/// wrote it, made `master`: the master of a group of its own, `si="1"`,
/// which no other cell carries. Its calc chain entry stays, as Excel keeps
/// one for every formula, so a replace has one to take out.
fn lone(label: &str, plain: &str, master: &str) -> Copied {
    built(label, |workspace| {
        workspace.feature_edited(&format!("{label}.xlsx"), &[(SHEET1, plain, master)])
    })
}

/// A lone master, and what writing the number 7 there leaves.
struct Lone {
    label: &'static str,
    target: &'static str,
    /// The cell element as the fixture holds it, a plain formula.
    plain: &'static str,
    /// The same cell made the master of a group no other cell carries.
    master: &'static str,
    /// The cell element the write leaves.
    written: &'static str,
    /// The calc chain's entries the write leaves, [`CHAIN`] less the cell's.
    chain: &'static str,
}

/// The two lone masters: E1 over the one cell `E1`, and D1 over `D1:D3`,
/// whose range reaches rows the sheet holds no cell of in column D.
const LONE: [Lone; 2] = [
    Lone {
        label: "one-cell",
        target: "Inputs!E1",
        plain: r#"<c r="E1"><f>A1*2</f><v>2</v></c>"#,
        master: r#"<c r="E1"><f t="shared" ref="E1" si="1">A1*2</f><v>2</v></c>"#,
        written: r#"<c r="E1"><v>7</v></c>"#,
        chain: r#"<c r="E2" i="1" l="1"/><c r="E3" i="1"/><c r="E4" i="1"/><c r="E5" i="1"/><c r="D1" i="1"/>"#,
    },
    Lone {
        label: "wider",
        target: "Inputs!D1",
        plain: r#"<c r="D1"><f>SUM(A1:A5)</f><v>15</v></c>"#,
        master: r#"<c r="D1"><f t="shared" ref="D1:D3" si="1">SUM(A1:A5)</f><v>15</v></c>"#,
        written: r#"<c r="D1"><v>7</v></c>"#,
        chain: r#"<c r="E2" i="1" l="1"/><c r="E3" i="1"/><c r="E4" i="1"/><c r="E5" i="1"/><c r="E1" i="1"/>"#,
    },
];

/// A batch `set` of the number 7 at `target`, licensed or not to replace a
/// formula.
fn seven(target: &str, replace_formula: bool) -> serde_json::Value {
    serde_json::json!({
        "op": "set", "target": target, "type": "number", "value": "7",
        "replace_formula": replace_formula
    })
}

/// The batch `operations` written to a file beside `package` by each write
/// path, the two passes and the tree: the two files.
fn by_both_paths(package: &Copied, operations: &[serde_json::Value]) -> (PathBuf, PathBuf) {
    let asked = Batch::parse(&serde_json::json!(operations).to_string()).expect("the batch parses");
    let written = |write_path: WritePath, name: &str| {
        let out = package.beside(name);
        batch::decide(package, &asked, write_path, &xlsplice::batch::Progress::OFF)
            .and_then(|decided| {
                decided.write(
                    &Destination::Out(out.clone()),
                    &xlsplice::batch::Progress::OFF,
                )
            })
            .unwrap_or_else(|err| panic!("{write_path:?} must write: {err}"));
        out
    };
    (
        written(WritePath::TwoPasses, "two-passes.xlsx"),
        written(WritePath::Tree, "tree.xlsx"),
    )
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

/// The acceptance case: a lone master written with `replace_formula` holds
/// the new value and no formula, and its calc chain entry goes; nothing else
/// of either part moves, and no other part does. The two write paths write
/// the same bytes.
#[test]
fn a_lone_master_written_with_replace_formula_is_a_formula_replace() {
    for lone_master in LONE {
        let label = lone_master.label;
        let package = lone(label, lone_master.plain, lone_master.master);
        let sheet = part_text(&package, SHEET1);
        let calc_chain = part_text(&package, CALC_CHAIN);
        assert!(
            calc_chain.contains(CHAIN),
            "{label}: the chain is the fixture's"
        );

        let (two_passes, tree) = by_both_paths(&package, &[seven(lone_master.target, true)]);

        assert_same_parts(&two_passes, &tree);
        assert_only_these_differ(&package, &two_passes, &[SHEET1, CALC_CHAIN]);
        assert_eq!(
            part_text(&two_passes, SHEET1),
            sheet.replacen(lone_master.master, lone_master.written, 1),
            "{label}"
        );
        assert_eq!(
            part_text(&two_passes, CALC_CHAIN),
            calc_chain.replacen(CHAIN, lone_master.chain, 1),
            "{label}"
        );
    }
}

/// Without `replace_formula` a lone master is refused as a plain formula is,
/// naming its text, and not as a master whose children it would orphan.
#[test]
fn a_lone_master_written_without_replace_formula_is_refused_as_a_plain_formula_is() {
    for (lone_master, expected) in LONE.into_iter().zip([
        "operation at index 0 (set Inputs!E1): xl/worksheets/sheet1.xml: cell Inputs!E1 holds \
         the formula 'A1*2'; pass --replace-formula, or replace_formula: true in a batch, to \
         replace it and take its calc chain entry with it.",
        "operation at index 0 (set Inputs!D1): xl/worksheets/sheet1.xml: cell Inputs!D1 holds \
         the formula 'SUM(A1:A5)'; pass --replace-formula, or replace_formula: true in a batch, \
         to replace it and take its calc chain entry with it.",
    ]) {
        let label = lone_master.label;
        let package = lone(label, lone_master.plain, lone_master.master);

        let (exit, message) = refused(&package, &[seven(lone_master.target, false)]);

        assert_eq!(exit, 4, "{label}: {message}");
        assert_eq!(message, expected, "{label}");
    }
}

/// A master with one child is refused as it always was, even licensed, and
/// even with the child in a row the write does not name: the two passes
/// keep only the rows a write names, and the child at E5 is three rows below
/// any of them.
#[test]
fn a_master_with_one_child_is_refused_as_before() {
    let package = built("one-child", |workspace| {
        workspace.feature_edited(
            "one-child.xlsx",
            &[
                (
                    SHEET1,
                    r#"<c r="E3"><f t="shared" si="0"/><v>6</v></c>"#,
                    r#"<c r="E3"><v>6</v></c>"#,
                ),
                (
                    SHEET1,
                    r#"<c r="E4"><f t="shared" si="0"/><v>8</v></c>"#,
                    r#"<c r="E4"><v>8</v></c>"#,
                ),
                (CALC_CHAIN, r#"<c r="E3" i="1"/><c r="E4" i="1"/>"#, ""),
            ],
        )
    });

    let (exit, message) = refused(&package, &[seven("Inputs!E2", true)]);

    assert_eq!(exit, 4, "{message}");
    assert_eq!(
        message,
        "operation at index 0 (set Inputs!E2): xl/worksheets/sheet1.xml: cell Inputs!E2 \
         carries the formula shared across E2:E5; overwriting it would orphan the rest of the \
         range. \
         In a batch with \"replace_formula\": true, \"promote\": true hands the group to the \
         first member left, and \"group\": \"E2:E5\" on a formula gives every member the new \
         text; otherwise write to a cell outside it."
    );
}

/// A master naming no group still has its range's cells to orphan, so it is
/// refused, asked to promote or not; and since a promotion needs a group to
/// hand on and a group write refuses a master naming none, the refusal
/// offers neither and says, as it always has, that no flag licenses the
/// write (#166). It is the fixture's master at E2 with its `si` taken out.
#[test]
fn a_master_naming_no_group_is_refused_saying_no_flag_licenses_it() {
    let package = built("no-group", |workspace| {
        workspace.feature_edited(
            "no-group.xlsx",
            &[(
                SHEET1,
                r#"<f t="shared" ref="E2:E5" si="0">"#,
                r#"<f t="shared" ref="E2:E5">"#,
            )],
        )
    });

    for promote in [false, true] {
        let mut operation = seven("Inputs!E2", true);
        operation["promote"] = promote.into();
        let (exit, message) = refused(&package, &[operation]);

        assert_eq!(exit, 4, "promote: {promote}: {message}");
        assert_eq!(
            message,
            "operation at index 0 (set Inputs!E2): xl/worksheets/sheet1.xml: cell Inputs!E2 \
             carries the formula shared across E2:E5; overwriting it would orphan the rest of \
             the range, so no flag licenses it. Write to a cell outside it.",
            "promote: {promote}"
        );
    }
}

/// A master whose group another master carries too is no lone master: the
/// group is what makes a member, so the other master is one, and the write
/// is refused as a write to a master with a child is. Both are made of the
/// fixture's plain formulas at E1 and D1, under one group.
#[test]
fn a_master_whose_group_another_master_carries_is_refused_as_before() {
    let [one_cell, wider] = LONE;
    let package = built("two-masters", |workspace| {
        workspace.feature_edited(
            "two-masters.xlsx",
            &[
                (SHEET1, one_cell.plain, one_cell.master),
                (SHEET1, wider.plain, wider.master),
            ],
        )
    });

    let (exit, message) = refused(&package, &[seven(one_cell.target, true)]);

    assert_eq!(exit, 4, "{message}");
    assert_eq!(
        message,
        "operation at index 0 (set Inputs!E1): xl/worksheets/sheet1.xml: cell Inputs!E1 \
         carries the formula shared across E1; overwriting it would orphan the rest of the \
         range. \
         In a batch with \"replace_formula\": true, \"promote\": true hands the group to the \
         first member left, and \"group\": \"E1\" on a formula gives every member the new \
         text; otherwise write to a cell outside it."
    );
}
