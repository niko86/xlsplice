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

use std::path::PathBuf;

use support::container::{
    CALC_CHAIN, SHEET1, assert_only_these_differ, assert_same_bytes, part_text,
};
use support::library::{envelope, under_json};
use support::workspace::Copied;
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
        batch::decide(package, &asked, write_path)
            .and_then(|decided| decided.write(&Destination::Out(out.clone())))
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
