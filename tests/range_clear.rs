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

use support::container::{
    CALC_CHAIN, CONTENT_TYPES, ROOT_RELS, SHEET1, SHEET2, SHEET3, WORKBOOK, WORKBOOK_RELS,
    assert_same_bytes, assert_same_parts, assert_spliced, part_text,
};
use support::library::{envelope, in_text, under_json};
use support::workspace::{
    ARRAY_OVER_E1_G1, GROUPS_ON_TWO_SHEETS, ROOT_RELS_XML, Workspace, built, copy_from, copy_of,
    fixture, workbook_xml,
};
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

/// A package of three sheets, One, Two and Three, numbered 1 to 3, each
/// holding a formula in A1, B1 and C1, and a calc chain holding `entries`.
fn three_chained(workspace: &Workspace, entries: &str) -> std::path::PathBuf {
    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let sheet = format!(
        r#"<worksheet xmlns="{NS}"><sheetData><row r="1"><c r="A1"><f>1+1</f><v>2</v></c><c r="B1"><f>2+2</f><v>4</v></c><c r="C1"><f>3+3</f><v>6</v></c></row></sheetData></worksheet>"#
    );
    let overrides: String = ["/xl/workbook.xml", "/xl/calcChain.xml"]
        .iter()
        .zip(["sheet.main", "calcChain"])
        .map(|(part, kind)| format!(r#"<Override PartName="{part}" ContentType="{TYPE}.{kind}+xml"/>"#))
        .chain((1..=3).map(|number| {
            format!(
                r#"<Override PartName="/xl/worksheets/sheet{number}.xml" ContentType="{TYPE}.worksheet+xml"/>"#
            )
        }))
        .collect();
    let types = format!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>{overrides}</Types>"#
    );
    let sheets: String = ["One", "Two", "Three"]
        .iter()
        .zip(1..)
        .map(|(name, number)| {
            format!(r#"<sheet name="{name}" sheetId="{number}" r:id="rId{number}"/>"#)
        })
        .collect();
    let rels: String = (1..=3)
        .map(|number| {
            format!(
                r#"<Relationship Id="rId{number}" Type="{OFFICE}/worksheet" Target="worksheets/sheet{number}.xml"/>"#
            )
        })
        .collect();
    workspace.zip(
        "three-chained.xlsx",
        &[
            (CONTENT_TYPES, &types),
            (ROOT_RELS, ROOT_RELS_XML),
            (WORKBOOK, &workbook_xml(&format!("<sheets>{sheets}</sheets>"))),
            (
                WORKBOOK_RELS,
                &format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}<Relationship Id="rId4" Type="{OFFICE}/calcChain" Target="calcChain.xml"/></Relationships>"#
                ),
            ),
            (SHEET1, &sheet),
            (SHEET2, &sheet),
            (SHEET3, &sheet),
            (CALC_CHAIN, &format!(r#"<calcChain xmlns="{NS}">{entries}</calcChain>"#)),
        ],
    )
}

/// The calc chain is taken out in one pass however many sheets a batch
/// clears on: on a chain spanning three sheets, the entries going on two of
/// them leave each entry that leaned on them naming the sheet it was on, and
/// the result is what clearing each cell in turn comes to.
#[test]
fn a_calc_chain_over_three_sheets_keeps_every_entry_on_its_sheet() {
    let entries = concat!(
        r#"<c r="A1" i="1"/><c r="B1"/>"#,
        r#"<c r="A1" i="2"/><c r="B1"/><c r="C1"/>"#,
        r#"<c r="A1" i="3"/><c r="B1"/>"#,
        r#"<c r="C1" i="1"/><c r="C1" i="3"/>"#
    );
    let package = built("three-chained", |workspace| {
        three_chained(workspace, entries)
    });
    let singly = built("three-chained-singly", |workspace| {
        three_chained(workspace, entries)
    });

    let out = applied(
        &package,
        r#"[{"op": "clear", "range": "Two!A1:B1", "replace_formula": true},
            {"op": "clear", "range": "Three!A1", "replace_formula": true}]"#,
    );
    one_cell_at_a_time(&singly, "Two", "A1:B1", true);
    one_cell_at_a_time(&singly, "Three", "A1:A1", true);

    assert_eq!(out.exit, 0, "{}", out.stdout);
    assert_eq!(
        part_text(&package, CALC_CHAIN),
        concat!(
            r#"<calcChain xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
            r#"<c r="A1" i="1"/><c r="B1"/>"#,
            r#"<c r="C1" i="2"/>"#,
            r#"<c r="B1" i="3"/>"#,
            r#"<c r="C1" i="1"/><c r="C1" i="3"/>"#,
            "</calcChain>"
        )
    );
    assert_same_parts(&singly, &package);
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

/// What a range clear that landed reports it did: the cells it emptied and
/// the formulas it took out.
fn counted(out: &Rendered) -> (serde_json::Value, serde_json::Value) {
    assert_eq!(out.exit, 0, "{}", out.stdout);
    let entry = &envelope(out)["operations"][0];
    (entry["cells"].clone(), entry["formulas"].clone())
}

/// The feature fixture's shared group is exactly `E2:E5`, master `E2`, each
/// with a calc chain entry. A range taking all four takes the master with
/// them: each cell is left as a single-cell clear leaves one, its element and
/// nothing else, and the four entries go in the one pass over the chain,
/// leaving the entries of the two plain formulas beside them.
#[test]
fn a_range_taking_a_whole_shared_group_clears_its_master_with_it() {
    let package = copy_of("whole-group", "feature.xlsx");
    let before = part_text(&package, SHEET1);

    let out = clear(&package, "Inputs!E2:E5", true);

    assert_eq!(counted(&out), (4.into(), 4.into()));
    let mut expected = before.clone();
    for (cell, formula, cached) in [
        ("E2", r#"<f t="shared" ref="E2:E5" si="0">A2*2</f>"#, 4),
        ("E3", r#"<f t="shared" si="0"/>"#, 6),
        ("E4", r#"<f t="shared" si="0"/>"#, 8),
        ("E5", r#"<f t="shared" si="0"/>"#, 10),
    ] {
        let held = format!(r#"<c r="{cell}">{formula}<v>{cached}</v></c>"#);
        assert_eq!(expected.matches(&held).count(), 1, "{held}");
        expected = expected.replacen(&held, &format!(r#"<c r="{cell}"/>"#), 1);
    }
    assert_eq!(part_text(&package, SHEET1), expected);
    assert!(
        part_text(&package, CALC_CHAIN)
            .ends_with(r#"<c r="E1" i="1"/><c r="D1" i="1"/></calcChain>"#),
        "{}",
        part_text(&package, CALC_CHAIN)
    );
}

/// A cut, a range taking a master and not every cell of its group, is
/// refused with the licence or without, naming the group and the cells it
/// leaves outside, and nothing is written. A range of children whose master
/// is outside it is no cut: each could be cleared on its own.
#[test]
fn a_range_taking_a_master_and_not_its_whole_group_is_refused_as_a_cut() {
    let package = copy_of("cut", "feature.xlsx");

    for (range, outside) in [
        ("Inputs!E2:E4", "outside the range is E5."),
        ("Inputs!E1:E4", "outside the range is E5."),
        ("Inputs!A2:E3", "outside the range are E4 and E5."),
    ] {
        for replace_formula in [true, false] {
            let message = refused(&clear(&package, range, replace_formula), 4, "refused");
            assert!(
                message.contains(&format!("range {range} cuts shared group 0"))
                    && message.contains("master is Inputs!E2")
                    && message.contains(outside),
                "{range}: {message}"
            );
        }
    }
    assert_same_bytes(&fixture("feature.xlsx"), &package);

    assert_eq!(
        counted(&clear(&package, "Inputs!E3:E5", true)),
        (3.into(), 3.into())
    );
}

/// What puts a cell in a group is its `si`, never the master's `ref`. Here
/// the ref runs on past every member to E9 and E4 is a hole in it, a value in
/// no group, so a range covering the members clears the group without
/// covering the ref, and the hole is not a cell the group leaves outside. And
/// a member the ref does not reach, G3, is one the group does: a range
/// covering the whole ref and not G3 is a cut.
#[test]
fn a_group_is_judged_by_the_cells_carrying_its_si_and_never_by_the_ref() {
    let holed = built("holed", |workspace| {
        workspace.feature_edited(
            "holed.xlsx",
            &[
                (SHEET1, r#"ref="E2:E5""#, r#"ref="E2:E9""#),
                (
                    SHEET1,
                    r#"<c r="E4"><f t="shared" si="0"/><v>8</v></c>"#,
                    r#"<c r="E4"><v>8</v></c>"#,
                ),
            ],
        )
    });
    let message = refused(&clear(&holed, "Inputs!E2:E4", true), 4, "refused");
    assert!(message.contains("outside the range is E5."), "{message}");
    assert_eq!(
        counted(&clear(&holed, "Inputs!E2:E5", true)),
        (4.into(), 3.into())
    );

    let beyond = built("beyond", |workspace| {
        workspace.feature_edited(
            "beyond.xlsx",
            &[(
                SHEET1,
                r#"<c r="E3"><f t="shared" si="0"/><v>6</v></c>"#,
                r#"<c r="E3"><f t="shared" si="0"/><v>6</v></c><c r="G3"><f t="shared" si="0"/><v>6</v></c>"#,
            )],
        )
    });
    let before = part_text(&beyond, SHEET1);
    let message = refused(&clear(&beyond, "Inputs!E2:E5", true), 4, "refused");
    assert!(message.contains("outside the range is G3."), "{message}");
    assert_eq!(part_text(&beyond, SHEET1), before);
    assert_eq!(
        counted(&clear(&beyond, "Inputs!E2:G5", true)),
        (5.into(), 5.into())
    );
}

/// The corpus holds groups over two dimensions and groups whose master is
/// not the top-left of its group, so neither may be assumed away. Beside the
/// fixture's group, H2:I4 is one of six cells mastered at H2, and J2:J4 one
/// of three mastered at J3, the middle, with J2 a child met before its
/// master.
#[test]
fn a_group_in_two_dimensions_or_mastered_off_its_corner_goes_whole_or_not_at_all() {
    let package = built("shapes", |workspace| {
        let child =
            |at: &str, si: u32| format!(r#"<c r="{at}"><f t="shared" si="{si}"/><v>1</v></c>"#);
        workspace.feature_edited(
            "shapes.xlsx",
            &[
                (
                    SHEET1,
                    "<v>4</v></c></row>",
                    &format!(
                        r#"<v>4</v></c><c r="H2"><f t="shared" ref="H2:I4" si="1">A2+1</f><v>1</v></c>{}{}</row>"#,
                        child("I2", 1),
                        child("J2", 2)
                    ),
                ),
                (
                    SHEET1,
                    "<v>6</v></c></row>",
                    &format!(
                        r#"<v>6</v></c>{}{}<c r="J3"><f t="shared" ref="J2:J4" si="2">A3+2</f><v>1</v></c></row>"#,
                        child("H3", 1),
                        child("I3", 1)
                    ),
                ),
                (
                    SHEET1,
                    "<v>8</v></c></row>",
                    &format!(
                        "<v>8</v></c>{}{}{}</row>",
                        child("H4", 1),
                        child("I4", 1),
                        child("J4", 2)
                    ),
                ),
            ],
        )
    });
    let before = part_text(&package, SHEET1);

    for (range, master, outside) in [
        (
            "Inputs!H2:H4",
            "Inputs!H2",
            "outside the range are I2, I3 and I4.",
        ),
        (
            "Inputs!H2:I3",
            "Inputs!H2",
            "outside the range are H4 and I4.",
        ),
        ("Inputs!J3:J4", "Inputs!J3", "outside the range is J2."),
        (
            "Inputs!H2:J3",
            "Inputs!H2",
            "outside the range are H4 and I4.",
        ),
    ] {
        let message = refused(&clear(&package, range, true), 4, "refused");
        assert!(
            message.contains(&format!("master is {master}")) && message.contains(outside),
            "{range}: {message}"
        );
    }
    assert_eq!(part_text(&package, SHEET1), before);

    for (range, formulas) in [
        ("Inputs!H2:I4", 6),
        ("Inputs!J2:J4", 3),
        ("Inputs!H2:J4", 9),
    ] {
        let copy = copy_from(range, &package);
        assert_eq!(
            counted(&clear(&copy, range, true)),
            (formulas.into(), formulas.into()),
            "{range}"
        );
    }
}

/// What turns the feature fixture into one holding dynamic arrays: the
/// metadata part Excel 365 writes, one metadata type, XLDAPR, and the one
/// cell metadata record `cm="1"` points at, with its content type and its
/// relationship.
const DYNAMIC_ARRAY_METADATA: [(&str, &str, &str); 3] = [
    (
        CONTENT_TYPES,
        "</Types>",
        r#"<Override PartName="/xl/metadata.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml"/></Types>"#,
    ),
    (
        WORKBOOK_RELS,
        "</Relationships>",
        r#"<Relationship Id="rId8" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sheetMetadata" Target="metadata.xml"/></Relationships>"#,
    ),
    (
        "xl/metadata.xml",
        "",
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<metadata xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:xda="http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray"><metadataTypes count="1"><metadataType name="XLDAPR" minSupportedVersion="120000" copy="1" pasteAll="1" pasteValues="1" merge="1" splitFirst="1" rowColShift="1" clearFormats="1" clearComments="1" assign="1" coerce="1" cellMeta="1"/></metadataTypes><futureMetadata name="XLDAPR" count="1"><bk><extLst><ext uri="{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}"><xda:dynamicArrayProperties fDynamic="1" fCollapsed="0"/></ext></extLst></bk></futureMetadata><cellMetadata count="1"><bk><rc t="1" v="0"/></bk></cellMetadata></metadata>"#,
    ),
];

/// The three ways a part spells a formula over a rectangle, each over
/// `E1:G1` of the feature fixture with `F1` and `G1` its spill cells: a
/// dynamic array as Excel 365 writes one, its anchor flagged by cell
/// metadata; a legacy array; and a data table.
fn arrayed(label: &str, kind: &str) -> support::workspace::Copied {
    let anchor = match kind {
        "dynamic" => r#"<c r="E1" cm="1"><f t="array" ref="E1:G1">A1:C1*2</f><v>2</v></c>"#,
        "legacy" => r#"<c r="E1"><f t="array" ref="E1:G1">A1:C1*2</f><v>2</v></c>"#,
        _ => r#"<c r="E1"><f t="dataTable" ref="E1:G1" dt2D="0" dtr="1" r1="A1"/><v>2</v></c>"#,
    };
    let spilled = format!(r#"{anchor}<c r="F1"><v>0</v></c><c r="G1"><v>0</v></c>"#);
    built(label, |workspace| {
        let mut edits = vec![(SHEET1, ARRAY_OVER_E1_G1[0].1, spilled.as_str())];
        if kind == "dynamic" {
            edits.extend(DYNAMIC_ARRAY_METADATA);
        }
        workspace.feature_edited("arrayed.xlsx", &edits)
    })
}

/// An array formula or data table goes with its whole `ref`, spill cells and
/// all, taking its anchor's calc chain entry; a range taking its anchor and
/// not the whole ref is a cut, and one taking spill cells without the anchor
/// is refused as a write to a spill cell is (#100), the licence or not.
/// Without the licence a range taking one whole is a range holding a
/// formula, refused whole.
#[test]
fn an_array_formula_goes_with_its_whole_ref_and_is_refused_cut() {
    for kind in ["dynamic", "legacy", "data table"] {
        let package = arrayed(kind, kind);
        let before = part_text(&package, SHEET1);

        for (range, says) in [
            ("Inputs!E1:F1", "range Inputs!E1:F1 cuts the "),
            ("Inputs!F1:G2", "cell Inputs!F1 is a spill cell"),
            ("Inputs!G1", "cell Inputs!G1 is a spill cell"),
        ] {
            for replace_formula in [true, false] {
                let message = refused(&clear(&package, range, replace_formula), 4, "refused");
                assert!(message.contains(says), "{kind} {range}: {message}");
            }
        }
        let message = refused(&clear(&package, "Inputs!E1:E1", true), 4, "refused");
        assert!(
            message.contains("outside the range are F1 and G1."),
            "{kind}: {message}"
        );
        let message = refused(&clear(&package, "Inputs!E1:G1", false), 4, "refused");
        assert!(
            message.contains("a formula, in Inputs!E1"),
            "{kind}: {message}"
        );
        assert_eq!(part_text(&package, SHEET1), before);

        assert_eq!(
            counted(&clear(&package, "Inputs!E1:G1", true)),
            (3.into(), 1.into()),
            "{kind}"
        );
        let after = part_text(&package, SHEET1);
        assert!(
            !after.contains("<f t=\"array\"") && !after.contains("dataTable"),
            "{kind}: {after}"
        );
        assert!(
            after.contains(r#"<c r="F1"/><c r="G1"/>"#),
            "{kind}: {after}"
        );
        assert!(
            !part_text(&package, CALC_CHAIN).contains(r#"r="E1""#),
            "{kind}"
        );
    }
}

/// Where one range cuts two formulas, the refusal names the first of them
/// as the part holds them: here the array anchored at E1, ahead of the group
/// mastered at E2 that the range cuts as well.
#[test]
fn of_two_cuts_the_refusal_names_the_first_the_part_holds() {
    let package = arrayed("two-cuts", "legacy");

    let message = refused(&clear(&package, "Inputs!E1:F4", true), 4, "refused");

    assert!(
        message.contains("cuts the array formula") && !message.contains("group 0"),
        "{message}"
    );
}

/// The shape #99 was raised for, on a sheet small enough for the tree: a
/// block filled down as shared formulas, three columns of three groups each,
/// every formula with a calc chain entry, cleared in one operation. Every
/// entry goes, so the chain goes with them.
#[test]
fn a_block_filled_down_as_shared_formulas_is_cleared_in_one_operation() {
    let mut rows = String::new();
    let mut entries = String::new();
    for row in 2..=301u32 {
        rows.push_str(&format!(r#"<row r="{row}"><c r="A{row}"><v>{row}</v></c>"#));
        for (index, column) in ["B", "C", "D"].into_iter().enumerate() {
            let si = index as u32 * 3 + (row - 2) / 100;
            let formula = match (row - 2) % 100 {
                0 => format!(
                    r#"<f t="shared" ref="{column}{row}:{column}{}" si="{si}">A{row}*2</f>"#,
                    row + 99
                ),
                _ => format!(r#"<f t="shared" si="{si}"/>"#),
            };
            rows.push_str(&format!(
                r#"<c r="{column}{row}">{formula}<v>{}</v></c>"#,
                row * 2
            ));
            entries.push_str(&match entries.is_empty() {
                true => format!(r#"<c r="{column}{row}" i="1"/>"#),
                false => format!(r#"<c r="{column}{row}"/>"#),
            });
        }
        rows.push_str("</row>");
    }
    let package = built("filled-down", |workspace| {
        let base = workspace.chained_package("base.xlsx", "", "");
        let sheet = part_text(&base, SHEET1).replace(r#"<row r="1" spans="1:2"></row>"#, &rows);
        assert!(
            sheet.contains(r#"<c r="D301">"#),
            "the block must have gone in"
        );
        let chain =
            part_text(&base, CALC_CHAIN).replace("</calcChain>", &format!("{entries}</calcChain>"));
        workspace
            .like("filled.xlsx", &base)
            .with_part(SHEET1, &sheet)
            .with_part(CALC_CHAIN, &chain)
            .written()
    });

    let message = refused(&clear(&package, "Inputs!B2:D150", true), 4, "refused");
    assert!(
        message.contains("cuts shared group 1, whose master is Inputs!B102")
            && message.contains("it leaves 51 cells outside the range, the first B151."),
        "{message}"
    );

    let out = clear(&package, "Inputs!B2:D301", true);

    assert_eq!(counted(&out), (900.into(), 900.into()));
    assert_eq!(
        envelope(&out)["parts"]["removed"],
        serde_json::json!([CALC_CHAIN])
    );
    let sheet = part_text(&package, SHEET1);
    assert!(!sheet.contains("<f"), "{sheet}");
    assert_eq!(sheet.matches("<c ").count(), 1200);
}

/// One range clear on each of two sheets in one batch thins the one chain
/// both sheets' entries are in, each taking only its own sheet's entries;
/// the entry left after the second run names the sheet it leaned on.
#[test]
fn range_clears_on_two_sheets_thin_one_calc_chain() {
    let package = built("two-sheets", |workspace| {
        workspace.feature_edited("two-sheets.xlsx", &GROUPS_ON_TWO_SHEETS)
    });

    let out = applied(
        &package,
        r#"[{"op": "clear", "range": "Inputs!E2:E5", "replace_formula": true},
            {"op": "clear", "range": "Notes!B1:B3", "replace_formula": true}]"#,
    );

    assert_eq!(out.exit, 0, "{}", out.stdout);
    assert!(
        part_text(&package, CALC_CHAIN)
            .ends_with(r#"<c r="E1" i="1"/><c r="D1" i="1"/><c r="C1" i="2"/></calcChain>"#),
        "{}",
        part_text(&package, CALC_CHAIN)
    );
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

/// A batch of single-cell clears whose calc chain entries sit side by side,
/// the second naming no sheet of its own, lands as the same clears one
/// invocation a cell do (#115). Every entry the batch takes out is taken out
/// in one pass over the chain, so the first entry's going and the second's
/// are one answer, not two splices meeting over the second entry.
#[test]
fn a_batch_of_single_cell_clears_over_leaning_chain_entries_lands() {
    let cells = r#"<c r="A1"><f>1+1</f><v>2</v></c><c r="B1"><f>2+2</f><v>4</v></c>"#;
    let entries = r#"<c r="A1" i="1"/><c r="B1"/><c r="C1" i="1"/>"#;
    let package = built("leaning", |workspace| {
        workspace.chained_package("chained.xlsx", cells, entries)
    });

    let singly = built("leaning-singly", |workspace| {
        workspace.chained_package("chained.xlsx", cells, entries)
    });

    let out = applied(
        &package,
        r#"[{"op": "clear", "target": "Inputs!A1", "replace_formula": true},
            {"op": "clear", "target": "Inputs!B1", "replace_formula": true}]"#,
    );
    one_cell_at_a_time(&singly, "Inputs", "A1:B1", true);

    assert_eq!(out.exit, 0, "{}", out.stdout);
    assert_same_parts(&singly, &package);
}
