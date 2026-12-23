//! Contract tests for `apply`.
//!
//! `apply` is the verb that carries a batch of more than one operation. What
//! such a batch does to a package is asserted in `batches.rs`, against the
//! library; here is what only the verb has: where the batch comes from, what
//! a document that is not a batch does, and that a failure anywhere leaves
//! the package as it was.
//!
//! These spawn. The batch arrives as an operand or on stdin, and neither of
//! those exists without a process.

mod support;

use std::path::Path;

use support::binary::{exit_code, json, run, run_in, run_with_stdin, stderr, stdout};
use support::container::{SHEET1, SHEET2, assert_only_these_differ, assert_same_bytes, part_text};
use support::workspace::{Workspace, copy_of, fixture};

/// A batch of two operations, one on each of the fixture's first two sheets.
const ACROSS_TWO_SHEETS: &str = r#"[
  {"op": "set", "target": "Inputs!A1", "type": "number", "value": "42.5"},
  {"op": "set", "target": "Notes!A5", "type": "text", "value": "noted"}
]"#;

/// The batch written to a file in `workspace`, and its path as a string.
fn batch_file(workspace: &Workspace, name: &str, json: &str) -> String {
    workspace.file(name, json.as_bytes()).display().to_string()
}

#[test]
fn a_batch_across_two_sheets_applies_in_one_invocation() {
    let package = copy_of("two-sheets", "feature.xlsx");
    let workspace = package.workspace();
    let batch = batch_file(workspace, "batch.json", ACROSS_TWO_SHEETS);
    let file = package.display().to_string();

    let out = run(&["apply", &file, &batch, "--json"]);

    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let body = json(&out);
    assert_eq!(
        body["parts"]["changed"],
        serde_json::json!([SHEET1, SHEET2]),
        "both worksheets changed and nothing else did"
    );
    assert_eq!(
        body["operations"][0]["address"],
        serde_json::json!("Inputs!A1")
    );
    assert_eq!(
        body["operations"][1]["address"],
        serde_json::json!("Notes!A5")
    );
    assert_only_these_differ(&fixture("feature.xlsx"), &package, &[SHEET1, SHEET2]);
    assert!(part_text(&package, SHEET1).contains(r#"<c r="A1"><v>42.5</v></c>"#));
    assert!(
        part_text(&package, SHEET2)
            .contains(r#"<c r="A5" t="inlineStr"><is><t>noted</t></is></c>"#),
        "the shared-string cell became an inline string"
    );
}

/// The batch is validated whole before a byte is written, so an operation
/// that cannot be carried out stops the ones that could.
#[test]
fn one_bad_operation_in_the_middle_writes_nothing_and_names_its_index() {
    let package = copy_of("bad-middle", "feature.xlsx");
    let workspace = package.workspace();
    let batch = batch_file(
        workspace,
        "batch.json",
        r#"[
          {"op": "set", "target": "Inputs!A1", "type": "number", "value": "1"},
          {"op": "set", "target": "Inputs!A2", "type": "number", "value": "not a number"},
          {"op": "set", "target": "Inputs!A3", "type": "number", "value": "3"}
        ]"#,
    );
    let file = package.display().to_string();

    let out = run(&["apply", &file, &batch, "--json"]);

    assert_eq!(exit_code(&out), 2);
    let body = json(&out);
    assert_eq!(body["error"]["code"], serde_json::json!("usage"));
    let message = body["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message");
    assert!(
        message.starts_with("operation at index 1 (set Inputs!A2): "),
        "the failure must name the operation and why: {message}"
    );
    assert!(message.contains("is not a number"), "{message}");
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// A target the package does not hold names its operation too, not only a
/// value of the wrong type.
#[test]
fn an_operation_naming_a_sheet_the_package_lacks_names_its_index() {
    let package = copy_of("bad-sheet", "feature.xlsx");
    let workspace = package.workspace();
    let batch = batch_file(
        workspace,
        "batch.json",
        r#"[
          {"op": "set", "target": "Inputs!A1", "type": "number", "value": "1"},
          {"op": "set", "target": "Missing!A1", "type": "number", "value": "2"}
        ]"#,
    );
    let file = package.display().to_string();

    let out = run(&["apply", &file, &batch, "--json"]);

    assert_eq!(exit_code(&out), 3);
    let message = json(&out)["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned();
    assert!(
        message.starts_with("operation at index 1 (set Missing!A1): "),
        "{message}"
    );
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// A batch with two faults fails on the first operation that has one,
/// whatever kind of fault each is, where neither needs a part read to find:
/// a caller fixes a batch from the top, and ADR-0005 says so. Each pair puts
/// a fault of a value in front of one that used to be looked for sooner.
#[test]
fn a_batch_with_two_faults_names_the_first_operation_that_has_one() {
    let package = copy_of("two-faults", "feature.xlsx");
    let workspace = package.workspace();
    let file = package.display().to_string();
    let csv = workspace.file("bad.csv", b"abc\n").display().to_string();
    let number = r#"{"op": "set", "target": "Inputs!Z90", "type": "number", "value": "abc"}"#;
    let block = format!(
        r#"{{"op": "set", "target": "Inputs!Z95", "type": "number", "csv": {}}}"#,
        serde_json::json!(csv)
    );
    let formula = r#"{"op": "set", "target": "Inputs!Z90", "type": "formula", "value": "=A1"}"#;
    let nowhere = r#"{"op": "set", "target": "Nope!A1", "type": "number", "value": "1"}"#;

    for (label, first, second, named) in [
        (
            "a value",
            number,
            nowhere,
            "(set Inputs!Z90): 'abc' is not a number",
        ),
        (
            "a property's value",
            r#"{"op": "props.set", "name": "Pages", "type": "number", "value": "abc"}"#,
            nowhere,
            "(props.set Pages): 'abc' is not a number",
        ),
        (
            "a field",
            block.as_str(),
            nowhere,
            "(set Inputs!Z95): the field at row 1",
        ),
        (
            "a formula",
            formula,
            block.as_str(),
            "(set Inputs!Z90): the formula for Inputs!Z90",
        ),
    ] {
        let batch = batch_file(workspace, "batch.json", &format!("[{first}, {second}]"));

        let out = run(&["apply", &file, &batch, "--json"]);

        assert_eq!(exit_code(&out), 2, "{label}: {}", stdout(&out));
        let message = json(&out)["error"]["message"].to_string();
        assert!(
            message.contains(&format!("operation at index 0 {named}")),
            "{label}: {message}"
        );
    }
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

#[test]
fn a_dash_reads_the_batch_from_stdin() {
    let package = copy_of("stdin", "feature.xlsx");
    let file = package.display().to_string();

    let out = run_with_stdin(&["apply", &file, "-", "--json"], ACROSS_TWO_SHEETS);

    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        json(&out)["parts"]["changed"],
        serde_json::json!([SHEET1, SHEET2])
    );
    assert_only_these_differ(&fixture("feature.xlsx"), &package, &[SHEET1, SHEET2]);
}

#[test]
fn a_batch_operand_that_is_not_there_is_unreadable_and_the_package_is_untouched() {
    let package = copy_of("no-batch", "feature.xlsx");
    let workspace = package.workspace();
    let missing = workspace.dir().join("no-such-batch.json");
    let file = package.display().to_string();

    let out = run(&["apply", &file, &missing.display().to_string(), "--json"]);

    assert_eq!(exit_code(&out), 5, "{}", stdout(&out));
    assert_eq!(json(&out)["error"]["code"], serde_json::json!("unreadable"));
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

#[test]
fn a_missing_batch_operand_is_a_usage_error() {
    let package = copy_of("no-operand", "feature.xlsx");

    let out = run(&["apply", &package.display().to_string(), "--json"]);

    assert_eq!(exit_code(&out), 2);
    assert_eq!(json(&out)["error"]["code"], serde_json::json!("usage"));
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// A batch path beginning with a minus is an operand after the double dash,
/// as a value is for `set`. The path has to be relative for its first
/// character to be a minus, so the child runs in the directory holding it.
#[test]
fn a_batch_path_beginning_with_a_minus_is_an_operand_after_the_double_dash() {
    let package = copy_of("dashed-path", "feature.xlsx");
    let workspace = package.workspace();
    workspace.file("-batch.json", ACROSS_TWO_SHEETS.as_bytes());
    let file = package.display().to_string();

    let out = run_in(workspace.dir(), &["apply", "--", &file, "-batch.json"]);

    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_only_these_differ(&fixture("feature.xlsx"), &package, &[SHEET1, SHEET2]);
}

#[test]
fn an_unknown_operation_kind_is_a_usage_error_listing_the_known_kinds() {
    let package = copy_of("unknown-kind", "feature.xlsx");
    let workspace = package.workspace();
    let batch = batch_file(
        workspace,
        "batch.json",
        r#"[{"op": "sheet.rename", "target": "Inputs", "value": "X"}]"#,
    );
    let file = package.display().to_string();

    let out = run(&["apply", &file, &batch, "--json"]);

    assert_eq!(exit_code(&out), 2);
    let message = json(&out)["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned();
    assert!(message.contains("sheet.rename"), "{message}");
    assert!(
        message.contains(
            "The operation kinds are: set, clear, calc, props.set, props.unset, strings.blank."
        ),
        "the failure must say what this build knows: {message}"
    );
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

#[test]
fn a_field_no_operation_knows_is_ignored() {
    let package = copy_of("unknown-field", "feature.xlsx");
    let workspace = package.workspace();
    let batch = batch_file(
        workspace,
        "batch.json",
        r#"[{"op": "set", "target": "Inputs!A1", "type": "number", "value": "7",
             "comment": "a field no ticket has added"}]"#,
    );
    let file = package.display().to_string();

    let out = run(&["apply", &file, &batch, "--json"]);

    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_only_these_differ(&fixture("feature.xlsx"), &package, &[SHEET1]);
}

/// `--out` and `--dry-run` are the flags every writing verb takes, and
/// `apply` takes them the way `set` does.
#[test]
fn out_and_dry_run_work_as_they_do_for_set() {
    let package = copy_of("flags", "feature.xlsx");
    let workspace = package.workspace();
    let batch = batch_file(workspace, "batch.json", ACROSS_TWO_SHEETS);
    let file = package.display().to_string();
    let elsewhere = workspace.dir().join("elsewhere.xlsx");

    let dry = run(&["apply", &file, &batch, "--dry-run", "--json"]);
    assert_eq!(exit_code(&dry), 0, "{}", stderr(&dry));
    assert_eq!(json(&dry)["dry_run"], serde_json::json!(true));
    assert_same_bytes(&fixture("feature.xlsx"), &package);

    let out = run(&[
        "apply",
        &file,
        &batch,
        "--out",
        &elsewhere.display().to_string(),
        "--json",
    ]);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_same_bytes(&fixture("feature.xlsx"), &package);
    assert_only_these_differ(&fixture("feature.xlsx"), &elsewhere, &[SHEET1, SHEET2]);
}

/// An operation says for itself whether a formula may be replaced, and one
/// that does not say so is refused. What replacing one does to the calc chain
/// is asserted in `formulas.rs`.
#[test]
fn replace_formula_licenses_the_operation_that_carries_it_and_no_other() {
    let package = copy_of("replace-formula", "feature.xlsx");
    let workspace = package.workspace();
    let batch = batch_file(
        workspace,
        "batch.json",
        r#"[{"op": "set", "target": "Inputs!D1", "type": "number", "value": "1",
             "replace_formula": true},
            {"op": "set", "target": "Inputs!E1", "type": "number", "value": "2"}]"#,
    );
    let file = package.display().to_string();

    let out = run(&["apply", &file, &batch, "--json"]);

    assert_eq!(exit_code(&out), 4, "{}", stdout(&out));
    let message = json(&out)["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned();
    assert!(
        message.starts_with("operation at index 1 (set Inputs!E1): "),
        "the second operation is the one with no licence: {message}"
    );
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// An empty batch asks for nothing, which is not an error: it changes
/// nothing and writes nothing, as any batch that changes nothing does.
#[test]
fn an_empty_batch_changes_nothing_and_writes_nothing() {
    let package = copy_of("empty-batch", "feature.xlsx");
    let workspace = package.workspace();
    let batch = batch_file(workspace, "batch.json", "[]");
    let file = package.display().to_string();

    let out = run(&["apply", &file, &batch, "--json"]);

    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    assert_eq!(json(&out)["operations"], serde_json::json!([]));
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// The batch operand is a path, so a directory in its place is unreadable
/// rather than a crash.
#[test]
fn a_directory_in_place_of_a_batch_is_unreadable() {
    let package = copy_of("batch-is-a-dir", "feature.xlsx");
    let workspace = package.workspace();
    let file = package.display().to_string();

    let out = run(&[
        "apply",
        &file,
        &workspace.dir().display().to_string(),
        "--json",
    ]);

    assert_eq!(exit_code(&out), 5, "{}", stdout(&out));
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// The help lists both operands and the flags every writing verb takes.
#[test]
fn the_help_lists_both_operands_and_the_writing_flags() {
    let out = run(&["apply", "--help"]);

    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    let help = stdout(&out);
    for wanted in ["FILE", "BATCH", "--out", "--dry-run"] {
        assert!(
            help.contains(wanted),
            "apply --help must list {wanted}: {help}"
        );
    }
}

/// Nothing here should have written to the fixtures themselves.
#[test]
fn the_fixtures_are_never_written_to() {
    assert!(Path::new(&fixture("feature.xlsx")).exists());
}

/// A batch finds the row each cell goes in, or the row a new row goes in
/// front of, as a walk down the rows from the top would: a row numbered
/// wrongly stops the walk, so a write it meets first is refused naming the
/// part, and a write to a row above it is not (#168, which counts the rows
/// once for the whole batch rather than walking them for each write).
#[test]
fn a_row_numbered_wrongly_refuses_the_writes_below_it_and_not_those_above() {
    let workspace = Workspace::new("misnumbered");
    let package = workspace.feature_edited(
        "misnumbered.xlsx",
        &[(
            SHEET1,
            "</sheetData>",
            r#"<row r="q"/><row r="40"><c r="A40"><v>1</v></c></row></sheetData>"#,
        )],
    );
    let file = package.display().to_string();

    for (target, refused) in [
        ("Inputs!B2", false),
        ("Inputs!B40", true),
        ("Inputs!B30", true),
    ] {
        let batch = batch_file(
            &workspace,
            "batch.json",
            &format!(
                r#"[{{"op": "set", "target": "{target}", "type": "number", "value": "1"}},
                    {{"op": "set", "target": "Inputs!D2", "type": "number", "value": "2"}}]"#
            ),
        );

        let out = run(&["apply", "--dry-run", "--json", &file, &batch]);

        let body = json(&out);
        match refused {
            false => assert_eq!(exit_code(&out), 0, "{target}: {body}"),
            true => {
                assert_eq!(body["error"]["code"], "unreadable", "{target}: {body}");
                assert_eq!(
                    body["error"]["message"],
                    format!(
                        "operation at index 0 (set {target}): {SHEET1}: a row is numbered \
                         'q', which is not a row"
                    ),
                    "{target}"
                );
            }
        }
    }
}
