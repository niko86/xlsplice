//! Contract tests for a _group write_: a batch `set` of type `formula` at a
//! shared formula's master, naming the group's range with `group` (#155).
//!
//! The master's formula text becomes the text given, its `t`, `ref` and `si`
//! staying, and every member, master included, loses its cached value, the
//! cell type that described it, and its calc chain entry. Every child keeps
//! its formula element as it was, so Excel reads it as the new text moved to
//! its place, as it reads any group (ADR-0013). A cell inside the range that
//! carries no `si`, or another, is no member, and is left byte for byte.

mod support;

use std::path::Path;

use support::container::{
    CALC_CHAIN, SHARED_STRINGS, SHEET1, assert_only_these_differ, assert_same_parts, part_text,
};
use support::library::{envelope, under_json};
use support::workspace::{Copied, built, copy_of, fixture};
use xlsplice::batch::{self, Batch, Destination, WritePath};
use xlsplice::cells::Filter;
use xlsplice::verb::{self, Trace};

/// The feature fixture with its group over `E2:E5` given a hole at E4, a
/// value in no group, and E5's cached value an error, declared with `t="e"`.
/// The master's `ref` still says `E2:E5`, as Excel writes 1,070 of the
/// corpus's 76,432 groups (`docs/research/2026-09-16-the-shared-formula-range-in-the-corpus.md`).
/// E4's calc chain entry is taken out, since Excel keeps none for a value:
/// with it left in, Excel for Mac 16.118 repaired the package before any
/// write (#155's oracle run, 2026-12-20).
fn holed(label: &str) -> Copied {
    built(label, |workspace| {
        workspace.feature_edited(
            "holed.xlsx",
            &[
                (
                    SHEET1,
                    r#"<c r="E4"><f t="shared" si="0"/><v>8</v></c>"#,
                    r#"<c r="E4"><v>8</v></c>"#,
                ),
                (
                    SHEET1,
                    r#"<c r="E5"><f t="shared" si="0"/><v>10</v></c>"#,
                    r#"<c r="E5" t="e"><f t="shared" si="0"/><v>#N/A</v></c>"#,
                ),
                (CALC_CHAIN, r#"<c r="E4" i="1"/>"#, ""),
            ],
        )
    })
}

/// A batch `set` giving the group mastered at `target` the formula `text`,
/// naming the group as `group`, licensed to replace formulas.
fn group_write(target: &str, group: &str, text: &str) -> serde_json::Value {
    serde_json::json!({
        "op": "set", "target": target, "group": group, "type": "formula", "value": text,
        "replace_formula": true
    })
}

/// The batch document `operations`, run through `apply` in place, which must
/// succeed, and the envelope it answers with.
fn applied(package: &Path, operations: &[serde_json::Value]) -> serde_json::Value {
    let file = package.with_extension("json");
    std::fs::write(&file, serde_json::json!(operations).to_string()).expect("the batch is written");
    let out = under_json(verb::apply(
        package,
        &file,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(out.exit, 0, "{}", out.stdout);
    envelope(&out)
}

/// The failure of the batch document `operations` over `package`: decided
/// alike, in the same words, by the two passes and by the tree, and through
/// `apply` leaving the package as it was. Answers the exit code and the
/// message.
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
        Ok(_) => panic!("{document}: refused by either path"),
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

/// The batch `operations` written to a file beside `package` by each write
/// path, the two passes and the tree: the two files.
fn by_both_paths(
    package: &Copied,
    operations: &[serde_json::Value],
) -> (std::path::PathBuf, std::path::PathBuf) {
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

/// The acceptance case: a group whose `ref` covers a hole. The master's text
/// changes and nothing else of its formula element; every member loses its
/// cached value and the type that described it; the members' calc chain
/// entries go; the hole, and every other byte, stays. The two write paths
/// write the same bytes.
#[test]
fn a_group_write_gives_every_member_new_text_and_leaves_the_hole() {
    let package = holed("holed");
    let before = part_text(&package, SHEET1);

    let (two_passes, tree) = by_both_paths(&package, &[group_write("Inputs!E2", "E2:E5", "A2*3")]);

    assert_same_parts(&two_passes, &tree);
    assert_only_these_differ(&package, &two_passes, &[SHEET1, CALC_CHAIN]);
    let expected = before
        .replace(
            r#"<c r="E2"><f t="shared" ref="E2:E5" si="0">A2*2</f><v>4</v></c>"#,
            r#"<c r="E2"><f t="shared" ref="E2:E5" si="0">A2*3</f></c>"#,
        )
        .replace(
            r#"<c r="E3"><f t="shared" si="0"/><v>6</v></c>"#,
            r#"<c r="E3"><f t="shared" si="0"/></c>"#,
        )
        .replace(
            r#"<c r="E5" t="e"><f t="shared" si="0"/><v>#N/A</v></c>"#,
            r#"<c r="E5"><f t="shared" si="0"/></c>"#,
        );
    assert_ne!(expected, before, "the test's replacements all land");
    assert_eq!(part_text(&two_passes, SHEET1), expected);
    assert!(
        part_text(&two_passes, SHEET1).contains(r#"<c r="E4"><v>8</v></c>"#),
        "the hole is left as it was"
    );
    assert_eq!(
        part_text(&two_passes, CALC_CHAIN),
        part_text(&fixture("feature.xlsx"), CALC_CHAIN).replace(
            r#"<c r="E2" i="1" l="1"/><c r="E3" i="1"/><c r="E4" i="1"/><c r="E5" i="1"/>"#,
            ""
        )
    );
}

/// What a caller checks the write with: the answer gives the group's range
/// and how many cells the write changed, the members, master included; and
/// `cells --formulas --r1c1` gives every member the new formula's R1C1 form,
/// and the hole none, since it holds no formula.
#[test]
fn a_group_write_answers_with_its_reach_and_reads_back_as_one_formula() {
    let package = holed("read-back");

    let body = applied(&package, &[group_write("Inputs!E2", "E2:E5", "A2*3")]);

    let operation = &body["operations"][0];
    assert_eq!(operation["address"], serde_json::json!("Inputs!E2:E5"));
    assert_eq!(operation["cells"], serde_json::json!(3));
    assert_eq!(operation["formulas"], serde_json::json!(3));
    assert_eq!(operation["changed"], serde_json::json!(true));
    let listed = envelope(&under_json(verb::cells_in(
        &package,
        &["Inputs".to_owned()],
        &Filter::default(),
        true,
        &Trace::Off,
    )));
    let column_e: Vec<(String, serde_json::Value)> = listed["sheets"][0]["cells"]
        .as_array()
        .expect("cells answers with a list")
        .iter()
        .filter(|cell| cell["cell"].as_str().is_some_and(|at| at.starts_with('E')))
        .map(|cell| {
            (
                cell["cell"].as_str().unwrap_or_default().to_owned(),
                cell["formula"]["r1c1"].clone(),
            )
        })
        .collect();
    assert_eq!(
        column_e,
        [
            ("E1".to_owned(), serde_json::json!("RC[-4]*2")),
            ("E2".to_owned(), serde_json::json!("RC[-4]*3")),
            ("E3".to_owned(), serde_json::json!("RC[-4]*3")),
            ("E4".to_owned(), serde_json::Value::Null),
            ("E5".to_owned(), serde_json::json!("RC[-4]*3")),
        ]
    );
}

/// The hole is no member, so another operation of the batch may write it:
/// the two do not disagree about any cell.
#[test]
fn another_operation_may_write_a_cell_inside_the_range_that_is_no_member() {
    let package = holed("hole-written");
    let hole = serde_json::json!({
        "op": "set", "target": "Inputs!E4", "type": "number", "value": "9"
    });

    let (two_passes, tree) =
        by_both_paths(&package, &[group_write("Inputs!E2", "E2:E5", "A2*3"), hole]);

    assert_same_parts(&two_passes, &tree);
    let sheet = part_text(&two_passes, SHEET1);
    for expected in [
        r#"<c r="E2"><f t="shared" ref="E2:E5" si="0">A2*3</f></c>"#,
        r#"<c r="E4"><v>9</v></c>"#,
        r#"<c r="E5"><f t="shared" si="0"/></c>"#,
    ] {
        assert!(sheet.contains(expected), "{expected} in {sheet}");
    }
}

/// Another operation writing or clearing a member asks that cell a second
/// thing over one snapshot, so the batch is refused whole, in ADR-0004's
/// words, naming both operations and the member, whichever comes first.
#[test]
fn another_operation_naming_a_member_is_refused_whole() {
    let package = holed("member-named");
    for (operations, earlier, later, group) in [
        (
            vec![
                group_write("Inputs!E2", "E2:E5", "A2*3"),
                serde_json::json!({
                    "op": "set", "target": "Inputs!E3", "type": "number", "value": "1",
                    "replace_formula": true
                }),
            ],
            0,
            1,
            0,
        ),
        (
            vec![
                serde_json::json!({
                    "op": "clear", "target": "Inputs!E3", "replace_formula": true
                }),
                group_write("Inputs!E2", "E2:E5", "A2*3"),
            ],
            0,
            1,
            1,
        ),
    ] {
        let (exit, message) = refused(&package, &operations);

        assert_eq!(exit, 2, "{message}");
        assert!(
            message.ends_with(&format!(
                "the operations at index {earlier} and {later} both name cell Inputs!E3, a \
                 member of the shared group the set at index {group} gives new text over \
                 Inputs!E2:E5; a batch is applied to the package as it was read, so one cell \
                 cannot be asked two things at once. Give each cell to one operation."
            )),
            "{message}"
        );
    }
}

/// A range clear, a block or a formula over a range reaching into the
/// group's range is refused before any part is read, member or not: the
/// group write sweeps its whole range, and no two sweeps hold one cell. A
/// range taking the hole alone is refused as one taking a member is.
#[test]
fn a_range_reaching_into_the_groups_range_is_refused_member_or_not() {
    let package = holed("range-reaching");
    for (reaching, what, cell) in [
        (
            serde_json::json!({"op": "clear", "range": "Inputs!E4:F9", "replace_formula": true}),
            "a range clear Inputs!E4:F9",
            "Inputs!E4",
        ),
        (
            serde_json::json!({"op": "clear", "range": "Inputs!E4", "replace_formula": true}),
            "a range clear Inputs!E4",
            "Inputs!E4",
        ),
        (
            serde_json::json!({
                "op": "set", "range": "Inputs!D5:F5", "type": "formula", "value": "A5",
                "replace_formula": true
            }),
            "a formula written over a range Inputs!D5:F5",
            "Inputs!E5",
        ),
    ] {
        let (exit, message) = refused(
            &package,
            &[reaching, group_write("Inputs!E2", "E2:E5", "A2*3")],
        );

        assert_eq!(exit, 2, "{message}");
        assert_eq!(
            message,
            format!(
                "the operations at index 0 and 1 both name cell {cell}: {what} reaches into \
                 Inputs!E2:E5, the range of the shared group the set at index 1 gives new \
                 text. A group write sweeps its whole range, so no range clear, block, formula \
                 written over a range or other group write may reach into it; write a cell of \
                 it that is no member with a set or clear of its own."
            )
        );
    }

    let (exit, message) = refused(
        &package,
        &[
            group_write("Inputs!E2", "E2:E5", "A2*3"),
            serde_json::json!({"op": "clear", "range": "Inputs!E4:F9", "replace_formula": true}),
        ],
    );
    assert_eq!(exit, 2, "{message}");
    assert!(
        message.starts_with(
            "the operations at index 0 and 1 both name cell Inputs!E4: a range clear \
             Inputs!E4:F9 reaches into Inputs!E2:E5, the range of the shared group the set at \
             index 0 gives new text."
        ),
        "{message}"
    );
}

/// A master whose group xlsplice cannot be sure of is refused: one carrying
/// no `si`, one whose range is no range of cells, and one whose range does
/// not hold it, since what such a master shares, and with which cells, is
/// not a shape Excel was seen to write.
#[test]
fn a_master_xlsplice_cannot_be_sure_of_is_refused() {
    for (label, master, carried, unsure) in [
        (
            "no-si",
            r#"<c r="E2"><f t="shared" ref="E2:E5">A2*2</f><v>4</v></c>"#,
            "E2:E5",
            "no group",
        ),
        (
            "no-range",
            r#"<c r="E2"><f t="shared" ref="E:E" si="0">A2*2</f><v>4</v></c>"#,
            "E:E",
            "a range that is no range of cells",
        ),
        (
            "off-range",
            r#"<c r="E2"><f t="shared" ref="E3:E5" si="0">A2*2</f><v>4</v></c>"#,
            "E3:E5",
            "a range that does not hold it",
        ),
    ] {
        let package = built(label, |workspace| {
            workspace.feature_edited(
                &format!("{label}.xlsx"),
                &[(
                    SHEET1,
                    r#"<c r="E2"><f t="shared" ref="E2:E5" si="0">A2*2</f><v>4</v></c>"#,
                    master,
                )],
            )
        });

        let (exit, message) = refused(&package, &[group_write("Inputs!E2", carried, "A2*3")]);

        assert_eq!(exit, 4, "{label}: {message}");
        assert_eq!(
            message,
            format!(
                "operation at index 0 (set Inputs!E2): xl/worksheets/sheet1.xml: cell Inputs!E2 \
                 carries the formula shared across {carried} with {unsure}, so xlsplice cannot \
                 tell which cells take their formula from it and gives the group no new text. \
                 Write the group over its range instead, as a formula written over a range, \
                 once a range clear licensed to replace formulas has taken it out."
            ),
            "{label}"
        );
    }
}

/// The hole is read as the part stores it when the batch asks which
/// strings are unused, so a string only the hole refers to is not blanked.
#[test]
fn a_string_the_hole_refers_to_is_not_blanked() {
    let package = built("hole-string", |workspace| {
        workspace.feature_edited(
            "hole-string.xlsx",
            &[
                (
                    SHEET1,
                    r#"<c r="E4"><f t="shared" si="0"/><v>8</v></c>"#,
                    r#"<c r="E4" t="s"><v>1</v></c>"#,
                ),
                (
                    SHARED_STRINGS,
                    r#"count="1" uniqueCount="1"><si><t>any text</t></si>"#,
                    r#"count="2" uniqueCount="2"><si><t>any text</t></si><si><t>hole</t></si>"#,
                ),
                (CALC_CHAIN, r#"<c r="E4" i="1"/>"#, ""),
            ],
        )
    });
    let strings = part_text(&package, SHARED_STRINGS);

    let (two_passes, tree) = by_both_paths(
        &package,
        &[
            group_write("Inputs!E2", "E2:E5", "A2*3"),
            serde_json::json!({"op": "strings.blank"}),
        ],
    );

    assert_same_parts(&two_passes, &tree);
    assert_eq!(part_text(&two_passes, SHARED_STRINGS), strings);
    assert!(
        part_text(&two_passes, SHEET1).contains(r#"<c r="E4" t="s"><v>1</v></c>"#),
        "the hole is left as it was"
    );
}

/// Without `group`, a write to a master is refused exactly as it always was.
#[test]
fn without_group_a_write_to_a_master_is_refused_as_before() {
    let package = copy_of("no-group", "feature.xlsx");
    let (exit, message) = refused(
        &package,
        &[serde_json::json!({
            "op": "set", "target": "Inputs!E2", "type": "formula", "value": "A2*3",
            "replace_formula": true
        })],
    );

    assert_eq!(exit, 4);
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

/// `group` names the group at its master, and only there: at a child or a
/// plain formula it is refused, saying the cell is no master.
#[test]
fn a_group_named_at_a_cell_that_is_no_master_is_refused() {
    let package = copy_of("no-master", "feature.xlsx");
    for (target, holds) in [
        ("Inputs!E3", "takes its formula from shared group 0"),
        ("Inputs!D1", "holds the formula 'SUM(A1:A5)'"),
        ("Inputs!A1", "holds no formula"),
    ] {
        let (exit, message) = refused(&package, &[group_write(target, "E2:E5", "A2*3")]);

        assert_eq!(exit, 4, "{target}: {message}");
        assert_eq!(
            message,
            format!(
                "operation at index 0 (set {target}): xl/worksheets/sheet1.xml: cell {target} \
                 {holds}, so it is no shared formula's master and has no group to give new \
                 text. Name the group at its master, the cell carrying its formula text and \
                 its range."
            ),
            "{target}"
        );
    }
}

/// `group` must be the range the master carries, exactly, so the caller has
/// named every cell the write reaches, spelled as the master spells it, `$`,
/// case and corner order included; the refusal gives the master's range.
#[test]
fn a_group_other_than_the_range_the_master_carries_is_refused_giving_it() {
    let package = copy_of("other-range", "feature.xlsx");
    for group in [
        "E2:E4",
        "E2:E6",
        "Inputs!E2:E5",
        "$E$2:$E$5",
        "e2:e5",
        "E5:E2",
    ] {
        let (exit, message) = refused(&package, &[group_write("Inputs!E2", group, "A2*3")]);

        assert_eq!(exit, 4, "{group}: {message}");
        assert!(
            message.ends_with(&format!(
                "cell Inputs!E2 carries the formula shared across E2:E5, and the group named \
                 is {group}. Name the group exactly as the master carries it, \"group\": \
                 \"E2:E5\", having read it with cells or formulas."
            )),
            "{group}: {message}"
        );
    }
}

/// A group write needs `replace_formula`, as any write replacing a formula
/// does, and is a formula's alone, at one cell, never with a range.
#[test]
fn a_group_write_is_a_licensed_formula_set_at_one_cell() {
    let package = copy_of("licensed", "feature.xlsx");
    let unlicensed = serde_json::json!({
        "op": "set", "target": "Inputs!E2", "group": "E2:E5", "type": "formula",
        "value": "A2*3"
    });
    let (exit, message) = refused(&package, &[unlicensed]);
    assert_eq!(exit, 4, "{message}");
    assert_eq!(
        message,
        "operation at index 0 (set Inputs!E2): xl/worksheets/sheet1.xml: cell Inputs!E2 \
         carries the formula shared across E2:E5; pass replace_formula: true in the batch to \
         give its group new text and take each member's calc chain entry with it."
    );

    for (operation, says) in [
        (
            serde_json::json!({
                "op": "set", "range": "Inputs!E2:E5", "group": "E2:E5", "type": "formula",
                "value": "A2*3", "replace_formula": true
            }),
            "a set naming a group with \"group\" names the group's master with \"target\", \
             and takes no \"range\": the group is the range the master carries.",
        ),
        (
            serde_json::json!({
                "op": "set", "target": "Inputs!E2", "group": "E2:E5", "type": "number",
                "value": "3", "replace_formula": true
            }),
            "only a formula gives a group new text: a set naming a group with \"group\" is \
             of type formula.",
        ),
    ] {
        let (exit, message) = refused(&package, &[operation]);

        assert_eq!(exit, 2, "{message}");
        assert!(message.ends_with(says), "{message}");
    }
}

/// A member the master's range does not reach would keep its cached value,
/// so a group with one is refused, naming it. Every member of every group
/// in the corpus lies inside its master's range (ADR-0014).
#[test]
fn a_group_with_a_member_outside_its_range_is_refused_naming_it() {
    let package = built("beyond", |workspace| {
        workspace.feature_edited(
            "beyond.xlsx",
            &[(
                SHEET1,
                r#"<c r="E3"><f t="shared" si="0"/><v>6</v></c>"#,
                r#"<c r="E3"><f t="shared" si="0"/><v>6</v></c><c r="G3"><f t="shared" si="0"/><v>6</v></c>"#,
            )],
        )
    });

    let (exit, message) = refused(&package, &[group_write("Inputs!E2", "E2:E5", "A2*3")]);

    assert_eq!(exit, 4, "{message}");
    assert!(
        message.ends_with(
            "shared group 0, mastered at Inputs!E2 over E2:E5, has a member outside that \
             range, Inputs!G3, which a group write would leave holding its cached value, so \
             xlsplice gives this group no new text. Write that member with a set of its own, \
             licensed to replace its formula, in a run before this one, and the group has none \
             outside its range."
        ),
        "{message}"
    );
}

/// A cell of the range carrying another group is no member, so it keeps its
/// formula, its cached value and its calc chain entry: here E4 is a child of
/// group 1, mastered at G4 outside the range, and the write to group 0 leaves
/// both as they were.
#[test]
fn a_member_of_another_group_inside_the_range_is_left_as_it_was() {
    let package = built("other-group", |workspace| {
        workspace.feature_edited(
            "other-group.xlsx",
            &[
                (
                    SHEET1,
                    r#"<c r="E4"><f t="shared" si="0"/><v>8</v></c>"#,
                    r#"<c r="E4"><f t="shared" si="1"/><v>8</v></c><c r="G4"><f t="shared" ref="E4:G4" si="1">C4*2</f><v>0</v></c>"#,
                ),
                (
                    CALC_CHAIN,
                    r#"<c r="D1" i="1"/>"#,
                    r#"<c r="D1" i="1"/><c r="G4" i="1"/>"#,
                ),
            ],
        )
    });
    let before = part_text(&package, SHEET1);

    let (two_passes, tree) = by_both_paths(&package, &[group_write("Inputs!E2", "E2:E5", "A2*3")]);

    assert_same_parts(&two_passes, &tree);
    let expected = before
        .replace(
            r#"<c r="E2"><f t="shared" ref="E2:E5" si="0">A2*2</f><v>4</v></c>"#,
            r#"<c r="E2"><f t="shared" ref="E2:E5" si="0">A2*3</f></c>"#,
        )
        .replace(
            r#"<c r="E3"><f t="shared" si="0"/><v>6</v></c>"#,
            r#"<c r="E3"><f t="shared" si="0"/></c>"#,
        )
        .replace(
            r#"<c r="E5"><f t="shared" si="0"/><v>10</v></c>"#,
            r#"<c r="E5"><f t="shared" si="0"/></c>"#,
        );
    assert_eq!(part_text(&two_passes, SHEET1), expected);
    assert_eq!(
        part_text(&two_passes, CALC_CHAIN),
        part_text(&package, CALC_CHAIN).replace(
            r#"<c r="E2" i="1" l="1"/><c r="E3" i="1"/><c r="E4" i="1"/><c r="E5" i="1"/>"#,
            r#"<c r="E4" i="1"/>"#
        )
    );
}
