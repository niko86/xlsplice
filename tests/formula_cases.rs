//! The formula cases, run from `tests/formula-cases.json` (#136).
//!
//! A formula case is a small sheet of formula cells with the distinct
//! formulas expected of it. The file is published so another tool can hold
//! its own grouping to the same answers, and `README.md` describes its
//! format. Here each case is built as a package by `support::formula_cases`,
//! which the oracle suite builds it by too (#142), `formulas` is held to each
//! distinct formula's first cell and count, and `cells --r1c1` to which
//! cells hold it: every cell of one distinct formula has one R1C1 form, and
//! no two distinct formulas have the same.
//!
//! A case added to the file is run with no change here. What a case cannot
//! say (a formula with no R1C1 form, a data table, the order of sheets, an
//! error) is asserted in `distinct_formulas.rs`.

mod support;

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;
use support::formula_cases::{Case, PUBLISHED, SHEET, grouped, package_of, read};
use support::library::{envelope, targets, under_json};
use xlsplice::cells::Filter;
use xlsplice::verb::{self, Trace};

/// What `formulas` answers for the sheet of `package`: each distinct
/// formula's first cell and count.
fn firsts_and_counts(package: &Path) -> Result<Vec<(String, u64)>, String> {
    let out = under_json(verb::formulas(package, &targets(&[SHEET]), &Trace::Off));
    if out.exit != 0 {
        return Err(format!("`formulas` failed: {}", out.stdout));
    }
    let body = envelope(&out);
    let rows = body["sheets"][0]["formulas"].as_array().cloned();
    Ok(rows
        .unwrap_or_default()
        .iter()
        .map(|row| {
            let first = row["first"].as_str().unwrap_or_default().to_owned();
            (first, row["count"].as_u64().unwrap_or_default())
        })
        .collect())
}

/// The R1C1 form `cells --r1c1` gives each formula cell of `package`, by
/// the cell.
fn forms_by_cell(package: &Path) -> Result<HashMap<String, String>, String> {
    let filter = Filter {
        formulas: true,
        ..Filter::default()
    };
    let sheets = targets(&[SHEET]);
    let out = under_json(verb::cells_in(package, &sheets, &filter, true, &Trace::Off));
    if out.exit != 0 {
        return Err(format!("`cells --r1c1` failed: {}", out.stdout));
    }
    let body = envelope(&out);
    let cells = body["sheets"][0]["cells"].as_array().cloned();
    Ok(cells
        .unwrap_or_default()
        .iter()
        .filter_map(|cell| {
            let at = cell["cell"].as_str()?.to_owned();
            Some((at, cell["formula"]["r1c1"].as_str()?.to_owned()))
        })
        .collect())
}

/// Build `case` and hold `formulas` and `cells --r1c1` to it.
fn checked(case: &Case) -> Result<(), String> {
    let package = package_of(case)?;

    let expected: Vec<(String, u64)> = case
        .distinct
        .iter()
        .map(|cells| {
            let first = cells.first().map(String::as_str).unwrap_or_default();
            (format!("{SHEET}!{first}"), cells.len() as u64)
        })
        .collect();
    let answered = firsts_and_counts(&package)?;
    if answered != expected {
        return Err(format!(
            "`formulas` answered {answered:?} (first cell, count) where the case expects \
             {expected:?}"
        ));
    }

    grouped(case, &forms_by_cell(&package)?, "`cells --r1c1`")
}

/// Every problem with `file`, each a sentence: a file this suite cannot
/// read, a case it cannot build as written, or a case `formulas` or
/// `cells --r1c1` does not answer as the case expects.
fn problems(file: &str) -> Vec<String> {
    let cases = match read(file) {
        Ok(cases) => cases,
        Err(why) => return vec![why],
    };
    cases
        .iter()
        .filter_map(|case| {
            let problem = checked(case).err()?;
            Some(format!("The case \"{}\" fails: {problem}.", case.name))
        })
        .collect()
}

/// A file of version 1 holding `cases`.
fn file_of(cases: &str) -> String {
    format!(r#"{{"version": 1, "cases": [{cases}]}}"#)
}

#[test]
fn every_published_formula_case_is_answered_as_the_file_says() {
    let problems = problems(PUBLISHED);

    assert!(problems.is_empty(), "{}", problems.join("\n"));
    let cases: Value = serde_json::from_str(PUBLISHED).expect("the file is JSON");
    assert!(
        cases["cases"].as_array().is_some_and(|c| !c.is_empty()),
        "the file holds no case, so nothing was held to anything"
    );
}

/// The positive control: a case that expects the wrong answer is reported,
/// so a green run means `formulas` agreed with the file and not that
/// nothing was compared. B1 and B2 are one distinct formula, RC[-1].
#[test]
fn a_case_expecting_two_formulas_where_there_is_one_is_reported() {
    let file = file_of(
        r#"{
        "name": "wrongly apart",
        "why": "Made up for this test.",
        "cells": [{"at": "B1", "formula": "A1"}, {"at": "B2", "formula": "A2"}],
        "distinct": [["B1"], ["B2"]]
    }"#,
    );

    assert_eq!(
        problems(&file),
        [
            "The case \"wrongly apart\" fails: `formulas` answered [(\"Inputs!B1\", 2)] \
             (first cell, count) where the case expects [(\"Inputs!B1\", 1), \
             (\"Inputs!B2\", 1)]."
        ]
    );
}

/// First cells and counts can agree while the cells are dealt out wrongly:
/// here B1 and C2 are one distinct formula, RC[-1], and C1 and B2 another,
/// R1C1, and the case pairs them down the columns instead.
#[test]
fn a_case_with_the_right_counts_and_the_wrong_cells_is_reported() {
    let file = file_of(
        r#"{
        "name": "wrongly dealt",
        "why": "Made up for this test.",
        "cells": [
            {"at": "B1", "formula": "A1"}, {"at": "C1", "formula": "$A$1"},
            {"at": "B2", "formula": "$A$1"}, {"at": "C2", "formula": "B2"}
        ],
        "distinct": [["B1", "B2"], ["C1", "C2"]]
    }"#,
    );

    assert_eq!(
        problems(&file),
        [
            "The case \"wrongly dealt\" fails: `cells --r1c1` gave B2 the form `R1C1` and \
             B1 the form `RC[-1]`, where the case expects them to be one distinct formula."
        ]
    );
}

/// A consumer reads the cells in the order given and never sorts, so a case
/// out of part order is a mistake in the file, said by the case's name.
#[test]
fn a_case_whose_cells_are_out_of_part_order_is_refused_by_name() {
    let file = file_of(
        r#"{
        "name": "written backwards",
        "why": "Made up for this test.",
        "cells": [{"at": "B2", "formula": "A2"}, {"at": "B1", "formula": "A1"}],
        "distinct": [["B1", "B2"]]
    }"#,
    );

    assert_eq!(
        problems(&file),
        [
            "The case \"written backwards\" fails: its cells are not in part order: list \
             them row by row and left to right, each once."
        ]
    );
}

/// A consumer working from text alone skips a case by this flag, so one that
/// holds a role and does not say so would be handed a child with no text.
#[test]
fn a_case_holding_a_role_it_does_not_declare_is_refused() {
    let file = file_of(
        r#"{
        "name": "undeclared",
        "why": "Made up for this test.",
        "cells": [
            {"at": "B1", "formula": "A1", "role": "shared_master", "group": 0, "range": "B1:B2"},
            {"at": "B2", "role": "shared_child", "group": 0}
        ],
        "distinct": [["B1", "B2"]]
    }"#,
    );

    assert_eq!(
        problems(&file),
        ["The case \"undeclared\" fails: `needs_roles` is false where its cells say true."]
    );
}

/// The version rises when a field changes what it means, which this suite
/// would then misread, so it reads the one version it was written for.
#[test]
fn a_file_of_another_version_is_not_read() {
    assert_eq!(
        problems(r#"{"version": 2, "cases": []}"#),
        ["The file is version 2 and these suites read version 1."]
    );
}
