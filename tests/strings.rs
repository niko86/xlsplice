//! Contract tests for `strings blank` and the `strings.blank` operation.
//!
//! A clear or a set over a shared-string cell leaves the string in the table,
//! where anyone opening the package can still read it: an _unused string_.
//! Blanking empties each one in place, so no index moves and no worksheet part
//! is written. What is asserted is what went from the table, what stayed, and
//! that a package with nothing to blank is not written at all.

mod support;

use std::path::Path;

use support::binary::{exit_code, json, run, stdout};
use support::container::{
    SHARED_STRINGS, SHEET1, assert_only_these_differ, assert_same_bytes, part_text,
};
use support::corpus;
use support::library::{envelope, in_text, op, under_json};
use support::workspace::{built, copy_from, copy_of, fixture};
use xlsplice::batch::{Batch, Destination, WriteType};
use xlsplice::verb::{self, Trace};

/// The plain fixture's table, holding the one string its `B1` refers to.
const PLAIN_TABLE: &str = r#"count="1" uniqueCount="1"><si><t>hello</t></si></sst>"#;

/// The same table once `hello` is blanked and nothing refers to it.
const PLAIN_BLANKED: &str = r#"count="0" uniqueCount="1"><si><t/></si></sst>"#;

/// `strings blank` in place, under `--json`, which must succeed.
fn blank(package: &Path) -> serde_json::Value {
    let rendered = under_json(verb::strings_blank(
        package,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(rendered.exit, 0, "strings blank: {}", rendered.stdout);
    envelope(&rendered)
}

/// A batch in place, under `--json`, which must succeed.
fn applied(package: &Path, batch: Batch) -> serde_json::Value {
    let rendered = under_json(verb::run(
        package,
        &batch,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(rendered.exit, 0, "the batch: {}", rendered.stdout);
    envelope(&rendered)
}

/// The plain fixture with `B1` cleared, which leaves `hello` unused.
fn plain_with_b1_cleared(label: &str) -> support::workspace::Copied {
    let package = copy_of(label, "plain.xlsx");
    let body = applied(&package, Batch::of(op::clearing("Sheet1!B1")));
    assert_eq!(body["parts"]["changed"], serde_json::json!([SHEET1]));
    assert!(
        part_text(&package, SHARED_STRINGS).contains(PLAIN_TABLE),
        "a clear leaves the string where it was"
    );
    package
}

/// The case the ticket opens with: `B1` cleared, its string blanked to an
/// empty item, `count` down to the cells that still refer to the table, and
/// `uniqueCount` left alone because every item is still there.
#[test]
fn a_string_a_clear_left_unused_is_blanked_in_place() {
    let package = plain_with_b1_cleared("after-clear");
    let cleared = package.beside("cleared.xlsx");
    std::fs::copy(&package, &cleared).expect("a copy of the cleared package");

    let body = blank(&package);

    assert_eq!(body["operations"][0]["changed"], serde_json::json!(true));
    assert_eq!(body["operations"][0]["strings"], serde_json::json!(1));
    assert_eq!(
        body["parts"]["changed"],
        serde_json::json!([SHARED_STRINGS])
    );
    assert_only_these_differ(&cleared, &package, &[SHARED_STRINGS]);
    assert_eq!(
        part_text(&package, SHARED_STRINGS),
        part_text(&cleared, SHARED_STRINGS).replacen(PLAIN_TABLE, PLAIN_BLANKED, 1)
    );
}

/// A clear and a blank in one batch: the string the clear stops referring to
/// counts as unused, because what is blanked is what the package becomes.
#[test]
fn a_batch_blanks_the_string_its_own_clear_left_unused() {
    let package = copy_of("clear-and-blank", "plain.xlsx");

    let body = applied(
        &package,
        Batch {
            operations: vec![op::clearing("Sheet1!B1"), op::blanking()],
        },
    );

    assert_eq!(body["operations"][0]["changed"], serde_json::json!(true));
    assert_eq!(body["operations"][1]["changed"], serde_json::json!(true));
    assert_eq!(body["operations"][1]["strings"], serde_json::json!(1));
    assert_only_these_differ(&fixture("plain.xlsx"), &package, &[SHEET1, SHARED_STRINGS]);
    assert_eq!(
        part_text(&package, SHARED_STRINGS),
        part_text(&fixture("plain.xlsx"), SHARED_STRINGS).replacen(PLAIN_TABLE, PLAIN_BLANKED, 1)
    );
}

/// A `set` over a shared-string cell stops it referring to the table just as
/// a clear does, since what it writes is a number or an inline string.
#[test]
fn a_batch_blanks_the_string_its_own_set_left_unused() {
    let package = copy_of("set-and-blank", "plain.xlsx");

    let body = applied(
        &package,
        Batch {
            operations: vec![
                op::writing("Sheet1!B1", WriteType::Text, "replaced"),
                op::blanking(),
            ],
        },
    );

    assert_eq!(body["operations"][1]["strings"], serde_json::json!(1));
    assert!(
        part_text(&package, SHARED_STRINGS).contains(PLAIN_BLANKED),
        "{}",
        part_text(&package, SHARED_STRINGS)
    );
}

/// The feature fixture's one string is referred to from its hidden second
/// sheet alone, and a table given a second, unused item with rich-text runs
/// and phonetic text keeps the first byte for byte and empties the second
/// whole.
#[test]
fn a_string_any_sheet_refers_to_stays_and_an_unused_rich_one_goes_whole() {
    let used = "<si><t>any text</t></si>";
    let rich = concat!(
        r#"<si><r><rPr><b/><sz val="11"/></rPr><t>secret</t></r>"#,
        r#"<r><t xml:space="preserve"> run</t></r>"#,
        r#"<rPh sb="0" eb="6"><t>セクレト</t></rPh><phoneticPr fontId="1"/></si>"#
    );
    let package = built("rich", |workspace| {
        let original = part_text(&fixture("feature.xlsx"), SHARED_STRINGS);
        let table = original.replacen(
            r#"uniqueCount="1"><si><t>any text</t></si>"#,
            &format!(r#"uniqueCount="2">{used}{rich}"#),
            1,
        );
        assert_ne!(table, original, "the test's table holds a second item");
        workspace
            .like("rich.xlsx", &fixture("feature.xlsx"))
            .with_part(SHARED_STRINGS, &table)
            .written()
    });
    let before = part_text(&package, SHARED_STRINGS);

    let body = blank(&package);

    assert_eq!(body["operations"][0]["strings"], serde_json::json!(1));
    assert_eq!(
        part_text(&package, SHARED_STRINGS),
        before.replacen(rich, "<si><t/></si>", 1),
        "the used item is untouched and `count` already says one cell"
    );
}

/// A table written with a prefix keeps it: the empty item is written the way
/// the table spells its own elements.
#[test]
fn a_prefixed_table_is_blanked_in_its_own_spelling() {
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let package = built("prefixed", |workspace| {
        let table = format!(
            r#"<x:sst xmlns:x="{ns}" count="1" uniqueCount="2"><x:si><x:t>hello</x:t></x:si><x:si><x:t>gone</x:t></x:si></x:sst>"#
        );
        assert_ne!(table, part_text(&fixture("plain.xlsx"), SHARED_STRINGS));
        workspace
            .like("prefixed.xlsx", &fixture("plain.xlsx"))
            .with_part(SHARED_STRINGS, &table)
            .written()
    });

    blank(&package);

    assert_eq!(
        part_text(&package, SHARED_STRINGS),
        format!(
            r#"<x:sst xmlns:x="{ns}" count="1" uniqueCount="2"><x:si><x:t>hello</x:t></x:si><x:si><x:t/></x:si></x:sst>"#
        )
    );
}

/// A package whose every string is referred to, and one with no table at
/// all, have nothing to blank: nothing is written (ADR-0003).
#[test]
fn a_package_with_nothing_unused_or_no_table_changes_nothing() {
    for name in [
        "plain.xlsx",
        "feature.xlsx",
        "dated-row.xlsx",
        "macros.xlsm",
    ] {
        let package = copy_of("nothing", name);

        let body = blank(&package);

        assert_eq!(body["operations"][0]["changed"], serde_json::json!(false));
        assert_eq!(body["operations"][0]["strings"], serde_json::json!(0));
        assert_eq!(body["parts"]["changed"], serde_json::json!([]));
        assert_same_bytes(&fixture(name), &package);
    }
}

/// Blanking twice is blanking once: an item already empty is not blanked
/// again, so the second run changes nothing.
#[test]
fn blanking_a_second_time_changes_nothing() {
    let package = plain_with_b1_cleared("twice");
    blank(&package);
    let once = package.beside("once.xlsx");
    std::fs::copy(&package, &once).expect("a copy of the blanked package");

    let body = blank(&package);

    assert_eq!(body["operations"][0]["changed"], serde_json::json!(false));
    assert_eq!(body["operations"][0]["strings"], serde_json::json!(0));
    assert_same_bytes(&once, &package);
}

/// On the command line: `--dry-run` says how many would go and writes
/// nothing, and the text table carries the count in a column of its own.
#[test]
fn a_dry_run_reports_the_count_and_writes_nothing() {
    let package = plain_with_b1_cleared("dry-run");
    let cleared = package.beside("cleared.xlsx");
    std::fs::copy(&package, &cleared).expect("a copy of the cleared package");
    let file = package.to_str().expect("a UTF-8 path");

    let out = run(&["strings", "blank", "--dry-run", "--json", "--", file]);
    let text = run(&["strings", "blank", "--dry-run", "--", file]);

    assert_eq!(exit_code(&out), 0);
    let body = json(&out);
    assert_eq!(body["dry_run"], serde_json::json!(true));
    assert_eq!(body["operations"][0]["strings"], serde_json::json!(1));
    assert_eq!(body["operations"][0]["changed"], serde_json::json!(true));
    assert_eq!(
        body["parts"]["changed"],
        serde_json::json!([SHARED_STRINGS])
    );
    assert_eq!(exit_code(&text), 0);
    assert_eq!(stdout(&text), "\t\t\ttrue\t1\n");
    assert_same_bytes(&cleared, &package);
}

/// A report holding a blank carries `strings` on every entry, null where it
/// does not apply, and its text rows are as wide as its headers; a report
/// holding none carries no such key, and every other verb answers exactly
/// as it did before there was a count.
#[test]
fn a_report_holding_a_blank_carries_the_count_on_every_entry_and_no_other_does() {
    let batch = || Batch {
        operations: vec![op::clearing("Sheet1!B1"), op::blanking()],
    };
    let dry = |package: &Path, batch: Batch| {
        verb::run(package, &batch, &Destination::InPlace, true, &Trace::Off)
    };

    let body = envelope(&under_json(dry(&copy_of("json", "plain.xlsx"), batch())));
    let text = in_text(dry(&copy_of("text", "plain.xlsx"), batch()));
    let alone = envelope(&under_json(dry(
        &copy_of("alone", "plain.xlsx"),
        Batch::of(op::clearing("Sheet1!B1")),
    )));
    let cleared = in_text(dry(
        &copy_of("cleared", "plain.xlsx"),
        Batch::of(op::clearing("Sheet1!B1")),
    ));

    assert_eq!(body["operations"][0]["strings"], serde_json::Value::Null);
    assert!(body["operations"][0].get("strings").is_some(), "{body}");
    assert_eq!(body["operations"][1]["strings"], serde_json::json!(1));
    assert_eq!(
        text.stdout,
        "Sheet1!B1\t\tSheet1!B1\ttrue\t\n\t\t\ttrue\t1\n"
    );
    assert!(alone["operations"][0].get("strings").is_none(), "{alone}");
    assert_eq!(cleared.stdout, "Sheet1!B1\t\tSheet1!B1\ttrue\n");
}

/// A licensed range clear over a shared-string cell, with a blank in the
/// same batch, leaves the string unused and the blank empties it; and the
/// batch is a set over one snapshot, so the blank coming first answers the
/// same. The range's references reach the blank through the sweep the
/// batch merged for the sheet, each cell it empties read as it leaves it.
#[test]
fn a_range_clear_and_a_blank_in_one_batch_blank_the_strings_the_range_held_in_either_order() {
    let ranged = || {
        op::replacing(xlsplice::batch::Operation::Clear {
            target: None,
            range: Some("Sheet1!A1:B1".to_owned()),
            replace_formula: false,
        })
    };
    for (label, operations, blank_at) in [
        ("range-first", vec![ranged(), op::blanking()], 1),
        ("blank-first", vec![op::blanking(), ranged()], 0),
    ] {
        let package = copy_of(label, "plain.xlsx");

        let body = applied(&package, Batch { operations });

        assert_eq!(
            body["operations"][blank_at]["strings"],
            serde_json::json!(1)
        );
        assert_eq!(
            body["operations"][1 - blank_at]["cells"],
            serde_json::json!(2)
        );
        assert_eq!(
            body["operations"][1 - blank_at]["strings"],
            serde_json::Value::Null
        );
        assert_eq!(
            body["operations"][blank_at]["cells"],
            serde_json::Value::Null
        );
        assert_eq!(
            part_text(&package, SHARED_STRINGS),
            part_text(&fixture("plain.xlsx"), SHARED_STRINGS).replacen(
                PLAIN_TABLE,
                PLAIN_BLANKED,
                1
            ),
            "{label}"
        );
        assert_only_these_differ(&fixture("plain.xlsx"), &package, &[SHEET1, SHARED_STRINGS]);
    }
}

/// A batch spells the operation with no target, and a document naming it is
/// read like any other.
#[test]
fn a_batch_document_spells_the_operation_with_no_target() {
    let batch =
        Batch::parse(r#"[{"op": "clear", "target": "Sheet1!B1"}, {"op": "strings.blank"}]"#)
            .expect("the batch reads");

    assert_eq!(
        batch.operations,
        [op::clearing("Sheet1!B1"), op::blanking()]
    );
}

/// Over every fixture and, where there is one, every corpus package: no
/// package Excel saved holds an unused string, so blanking changes nothing
/// and writes nothing.
#[test]
fn blanking_changes_nothing_in_any_package_excel_saved() {
    let mut packages: Vec<std::path::PathBuf> = [
        "plain.xlsx",
        "feature.xlsx",
        "dated-row.xlsx",
        "macros.xlsm",
    ]
    .map(fixture)
    .to_vec();
    let corpus = corpus::packages().unwrap_or_default();
    packages.extend(corpus.iter().cloned());

    for original in &packages {
        let package = copy_from("corpus-blank", original);

        let body = blank(&package);

        assert_eq!(
            body["operations"][0]["changed"],
            serde_json::json!(false),
            "a package changed: {body}"
        );
        assert_same_bytes(original, &package);
    }
    eprintln!(
        "strings blank: {} package(s), {} of them from the corpus, none changed",
        packages.len(),
        corpus.len()
    );
}
