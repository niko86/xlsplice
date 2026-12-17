//! Contract tests for a `clear` of a range.
//!
//! A range clear is defined as the single-cell clear of every cell in it
//! (ADR-0011), so the assertion that carries the most weight is the one that
//! says so: a range cleared, and the same package cleared one cell at a time
//! in separate invocations, are the same package part for part. The rest is
//! what a range can do that a cell cannot: be refused whole, overlap another
//! operation, and count what it did.

mod support;

use std::path::Path;

use support::container::{SHEET1, assert_same_bytes, assert_same_parts, assert_spliced, part_text};
use support::library::{envelope, in_text, under_json};
use support::workspace::{Workspace, built, copy_of, fixture};
use xlsplice::batch::{Batch, Destination};
use xlsplice::reference::Cell;
use xlsplice::render::Rendered;
use xlsplice::verb::{self, Trace};

/// `clear` from the command line, in place, with or without the licence to
/// replace a formula.
fn clear(package: &Path, operand: &str, replace_formula: bool) -> Rendered {
    under_json(verb::clear(
        package,
        operand,
        replace_formula,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ))
}

/// A batch written as JSON, the way `apply` reads one, run in place.
fn applied(package: &Path, batch: &str) -> Rendered {
    let batch = Batch::parse(batch).expect("the test writes a batch");
    under_json(verb::run(
        package,
        &batch,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ))
}

/// Clear every cell of `area` on `sheet`, one invocation a cell, the way a
/// caller with no range would have to.
fn one_cell_at_a_time(package: &Path, sheet: &str, area: &str, replace_formula: bool) {
    let corner = |text| Cell::parse(text).expect("the test names a corner");
    let (one, other) = area.split_once(':').expect("the test names two corners");
    let (one, other) = (corner(one), corner(other));
    for row in one.row().min(other.row())..=one.row().max(other.row()) {
        for column in one.column().min(other.column())..=one.column().max(other.column()) {
            let cell = Cell::new(column, row).expect("a cell on the grid");
            let target = format!("{sheet}!{cell}");
            let out = clear(package, &target, replace_formula);
            assert_eq!(out.exit, 0, "clear {target}: {}", out.stdout);
        }
    }
}

/// The refusal a range met, with its exit code and error code asserted.
fn refused(out: &Rendered, exit: u8, code: &str) -> String {
    assert_eq!(out.exit, exit, "{}", out.stdout);
    let body = envelope(out);
    assert_eq!(body["error"]["code"], serde_json::json!(code));
    body["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned()
}

/// The guarantee a range clear is defined by. Each range is cleared on one
/// copy and cell by cell on another, and the two must be the same parts with
/// the same bytes, calc chain included. The feature fixture's block takes in
/// values, cells carrying only a style, cells it does not hold, and three
/// shared children whose master is outside it, and its second is written
/// bottom-right first; the plain fixture's takes in
/// a shared string, a styled date, a boolean, and rows and columns the sheet
/// does not hold.
#[test]
fn a_range_clear_is_the_single_cell_clear_of_every_cell_in_it() {
    for (name, sheet, area, replace_formula) in [
        ("feature.xlsx", "Inputs", "A3:E5", true),
        ("feature.xlsx", "Inputs", "C5:A1", false),
        ("plain.xlsx", "Sheet1", "A1:F4", false),
    ] {
        let ranged = copy_of("ranged", name);
        let singly = copy_of("singly", name);

        let out = clear(&ranged, &format!("{sheet}!{area}"), replace_formula);
        assert_eq!(out.exit, 0, "{name} {area}: {}", out.stdout);
        one_cell_at_a_time(&singly, sheet, area, replace_formula);

        assert_same_parts(&singly, &ranged);
    }
}

/// An entry that names no sheet leans on the one before it, so taking out a
/// run of entries has to leave the next one naming the sheet it was on. Taken
/// out in one pass, the run comes to what taking it out an entry at a time
/// does; and a range that takes the last entry takes the chain with it, as
/// the last single-cell clear would.
#[test]
fn a_calc_chain_comes_out_of_a_range_clear_as_it_does_one_cell_at_a_time() {
    let cells = concat!(
        r#"<c r="A1"><f>1+1</f><v>2</v></c><c r="B1"><f>2+2</f><v>4</v></c>"#,
        r#"<c r="C1"><f>3+3</f><v>6</v></c>"#
    );
    let entries = r#"<c r="A1" i="1"/><c r="B1"/><c r="C1"/>"#;
    for area in ["A1:B1", "B1:C1", "A1:C1"] {
        let build =
            |workspace: &Workspace| workspace.chained_package("chained.xlsx", cells, entries);
        let ranged = built("chained-ranged", build);
        let singly = built("chained-singly", build);

        let out = clear(&ranged, &format!("Inputs!{area}"), true);
        assert_eq!(out.exit, 0, "{area}: {}", out.stdout);
        one_cell_at_a_time(&singly, "Inputs", area, true);

        assert_same_parts(&singly, &ranged);
        let removed = &envelope(&out)["parts"]["removed"];
        assert_eq!(
            removed.as_array().is_some_and(|parts| !parts.is_empty()),
            area == "A1:C1",
            "{area}: only the range taking every entry takes the chain: {removed}"
        );
    }
}

/// A range clear's entry gives the range, top-left first, where a single
/// cell's gives the cell, and counts the cells it emptied and the formulas
/// it took out: a cell carrying only its style was already empty. The text
/// row is as wide as any other, with the range in the address column.
#[test]
fn a_range_clear_reports_its_range_top_left_first_and_what_it_cleared() {
    let package = copy_of("reported", "feature.xlsx");

    let body = envelope(&clear(&package, "Inputs!E5:A3", true));

    assert_eq!(
        body["operations"],
        serde_json::json!([{
            "target": "Inputs!E5:A3",
            "name": null,
            "sheet": "Inputs",
            "cell": "A3:E5",
            "address": "Inputs!A3:E5",
            "changed": true,
            "cells": 6,
            "formulas": 3,
        }])
    );
    assert_eq!(
        body["parts"]["changed"],
        serde_json::json!(["xl/calcChain.xml", SHEET1])
    );

    let again = copy_of("reported-text", "feature.xlsx");
    let out = in_text(verb::clear(
        &again,
        "Inputs!E5:A3",
        true,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(out.stdout, "Inputs!E5:A3\t\tInputs!A3:E5\ttrue\n");
}

/// Every member of a report's list carries the keys the others carry, so in
/// a batch holding a range clear the other operations carry the counts too,
/// as null.
#[test]
fn beside_a_range_clear_every_other_operation_carries_the_counts_as_null() {
    let package = copy_of("beside", "feature.xlsx");

    let body = envelope(&applied(
        &package,
        r#"[{"op": "clear", "range": "Inputs!A1:A2"},
            {"op": "set", "target": "Inputs!A5", "type": "number", "value": "9"}]"#,
    ));

    assert_eq!(body["operations"][0]["cells"], serde_json::json!(2));
    assert_eq!(body["operations"][0]["formulas"], serde_json::json!(0));
    assert_eq!(body["operations"][1]["cells"], serde_json::Value::Null);
    assert_eq!(body["operations"][1]["formulas"], serde_json::Value::Null);
    assert_eq!(
        body["operations"][0]
            .as_object()
            .map(|entry| entry.keys().collect::<Vec<_>>()),
        body["operations"][1]
            .as_object()
            .map(|entry| entry.keys().collect::<Vec<_>>()),
    );
}

/// A cell the sheet does not hold is not put in, and no row is put in or
/// taken out, however much of the grid the range covers; a cleared cell
/// keeps its element and its style.
#[test]
fn a_range_clear_puts_no_cell_in_and_takes_no_row_out() {
    let package = copy_of("absent", "plain.xlsx");
    let before = part_text(&fixture("plain.xlsx"), SHEET1);

    let out = clear(&package, "Sheet1!A1:Z99", false);

    assert_eq!(out.exit, 0, "{}", out.stdout);
    let after = part_text(&package, SHEET1);
    for tag in ["<c ", "<row "] {
        assert_eq!(
            after.matches(tag).count(),
            before.matches(tag).count(),
            "{tag}"
        );
    }
    assert!(after.contains(r#"<c r="C1" s="1"/>"#), "{after}");
}

/// Without the licence, a range holding any formula is refused whole, naming
/// the first and how many there are, and nothing is written.
#[test]
fn without_the_licence_a_range_holding_a_formula_is_refused_whole() {
    let package = copy_of("unlicensed", "feature.xlsx");

    let message = refused(&clear(&package, "Inputs!A1:E5", false), 4, "refused");

    assert!(
        message.contains("6 formulas") && message.contains("Inputs!D1"),
        "the refusal names the first formula and the count: {message}"
    );
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// A shared formula's master is refused in a range as it is on its own, for
/// now: a range holding its whole group is #106's to let through.
#[test]
fn a_range_holding_a_shared_master_is_refused_as_a_single_cell_clear_is() {
    let package = copy_of("master", "feature.xlsx");

    for range in ["Inputs!E2:E5", "Inputs!E1:E4"] {
        let message = refused(&clear(&package, range, true), 4, "refused");
        assert!(message.contains("Inputs!E2"), "{range}: {message}");
    }
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// An array formula is changed only whole, and no write lands on a spill
/// cell (#100), so a range taking any of its cells is refused as a clear of
/// that cell alone is, its anchor or a spill cell, with the licence or
/// without: taking one whole is #106's to let through. No fixture holds an
/// array formula, so the test puts one over E1:F1.
#[test]
fn a_range_meeting_an_array_formula_is_refused_as_a_single_cell_clear_is() {
    let package = built("array", |workspace| {
        let sheet = part_text(&fixture("feature.xlsx"), SHEET1);
        let arrayed = sheet.replace(
            r#"<c r="E1"><f>A1*2</f><v>2</v></c>"#,
            r#"<c r="E1"><f t="array" ref="E1:F1">A1:B1*2</f><v>2</v></c><c r="F1"><v>0</v></c>"#,
        );
        assert_ne!(arrayed, sheet, "the array formula must have gone in");
        workspace
            .like("array.xlsx", &fixture("feature.xlsx"))
            .with_part(SHEET1, &arrayed)
            .written()
    });
    let before = part_text(&package, SHEET1);

    for (range, cell) in [("Inputs!F1:G2", "Inputs!F1"), ("Inputs!E1:F1", "Inputs!E1")] {
        for replace_formula in [true, false] {
            let message = refused(&clear(&package, range, replace_formula), 4, "refused");
            assert!(
                message.contains("array formula") && message.contains(&format!("cell {cell} ")),
                "{range}: {message}"
            );
        }
    }
    assert_eq!(part_text(&package, SHEET1), before);
}

/// A cell inside a range being cleared is named by the clear, so a batch
/// naming it again, or a second range taking it in, is refused before any
/// part is read, naming both operations. Two ranges side by side are not.
#[test]
fn a_batch_naming_a_cell_inside_a_cleared_range_is_refused() {
    let package = copy_of("overlap", "feature.xlsx");

    for batch in [
        r#"[{"op": "clear", "range": "Inputs!A1:A5"},
            {"op": "set", "target": "Inputs!A3", "type": "number", "value": "9"}]"#,
        r#"[{"op": "set", "target": "Inputs!A3", "type": "number", "value": "9"},
            {"op": "clear", "range": "Inputs!A5:A1"}]"#,
        r#"[{"op": "clear", "range": "Inputs!A1:A3"},
            {"op": "clear", "range": "Inputs!A3:B5"}]"#,
    ] {
        let message = refused(&applied(&package, batch), 2, "usage");
        assert!(
            message.contains("index 0 and 1") && message.contains("Inputs!A3"),
            "{message}"
        );
    }
    assert_same_bytes(&fixture("feature.xlsx"), &package);

    let out = applied(
        &package,
        r#"[{"op": "clear", "range": "Inputs!A1:A2"},
            {"op": "clear", "range": "Inputs!A3:A5"},
            {"op": "clear", "range": "Notes!A1:A5"}]"#,
    );
    assert_eq!(out.exit, 0, "{}", out.stdout);
}

/// A defined name resolves to its anchor wherever a write takes one, even a
/// name referring to a rectangle, so a `clear` through one reaches no
/// further than it ever did. The feature fixture's rectangle covers only
/// empty cells, so the test points it at five values.
#[test]
fn a_defined_name_referring_to_a_rectangle_still_clears_only_its_anchor() {
    let package = built("by-name", |workspace| {
        let workbook = part_text(&fixture("feature.xlsx"), "xl/workbook.xml");
        let pointed = workbook.replace("Inputs!$B$2:$C$3", "Inputs!$A$1:$A$5");
        assert_ne!(pointed, workbook, "the name must have moved");
        workspace
            .like("by-name.xlsx", &fixture("feature.xlsx"))
            .with_part("xl/workbook.xml", &pointed)
            .written()
    });
    let before = part_text(&package, SHEET1);

    let out = clear(&package, "MergedInput", false);

    assert_eq!(out.exit, 0, "{}", out.stdout);
    assert_spliced(
        &before,
        &part_text(&package, SHEET1),
        r#"<c r="A1"><v>1</v></c>"#,
        r#"<c r="A1"/>"#,
    );
}

/// A whole column, a whole row, a third corner and a range with no sheet are
/// not ranges, on the command line or in a batch.
#[test]
fn what_is_not_a_range_is_refused_as_not_one() {
    let package = copy_of("not-a-range", "feature.xlsx");

    for range in ["Inputs!D:D", "Inputs!10:10", "Inputs!A1:B2:C3", "A1:B2"] {
        let message = refused(&clear(&package, range, false), 2, "usage");
        assert!(message.contains("is not a range"), "{range}: {message}");

        let batch = format!(r#"[{{"op": "clear", "range": "{range}"}}]"#);
        let message = refused(&applied(&package, &batch), 2, "usage");
        assert!(message.contains("is not a range"), "{range}: {message}");
    }
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// A clear names one cell or one range: both, or neither, is the caller's
/// mistake.
#[test]
fn a_clear_naming_both_a_target_and_a_range_or_neither_is_refused() {
    let package = copy_of("both", "feature.xlsx");

    for batch in [
        r#"[{"op": "clear", "target": "Inputs!A1", "range": "Inputs!A1:A2"}]"#,
        r#"[{"op": "clear"}]"#,
    ] {
        let message = refused(&applied(&package, batch), 2, "usage");
        assert!(message.contains("not both"), "{batch}: {message}");
    }
    assert_same_bytes(&fixture("feature.xlsx"), &package);
}

/// Found writing the test above, and not this ticket's to fix: a batch of
/// single-cell clears whose calc chain entries sit side by side, the second
/// naming no sheet of its own, fails with an internal error. The first clear
/// gives the second entry the sheet it leaned on, the second takes that entry
/// out, and the two splices overlap. One invocation a cell, or a range, is
/// what works today.
#[test]
#[ignore = "a batch of single-cell clears over leaning calc chain entries overlaps; reported from #105"]
fn a_batch_of_single_cell_clears_over_leaning_chain_entries_lands() {
    let cells = r#"<c r="A1"><f>1+1</f><v>2</v></c><c r="B1"><f>2+2</f><v>4</v></c>"#;
    let entries = r#"<c r="A1" i="1"/><c r="B1"/><c r="C1" i="1"/>"#;
    let package = built("leaning", |workspace| {
        workspace.chained_package("chained.xlsx", cells, entries)
    });

    let out = applied(
        &package,
        r#"[{"op": "clear", "target": "Inputs!A1", "replace_formula": true},
            {"op": "clear", "target": "Inputs!B1", "replace_formula": true}]"#,
    );

    assert_eq!(out.exit, 0, "{}", out.stdout);
}
