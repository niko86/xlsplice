//! PROTOTYPE for #156: throwaway, not for master.
//!
//! What `r1c1::shifted` makes of each published formula case, and of a few
//! probes, against texts worked out by hand from Excel's rules: a relative
//! row or column moves with the cell, a `$` holds it, a whole row or column
//! range moves on its own axis only, and names, strings, function names and
//! sheet prefixes stay as written. The texts below are those hand-worked
//! answers, never `shifted`'s output.
//!
//! ```text
//! cargo test --test promotion_prototype -- --ignored --nocapture
//! ```
//!
//! The corpus sweep is here too, ignored, reading a list of packages that
//! `scripts/corpus.py` wrote, and printing counts only.

mod support;

use std::collections::BTreeMap;

use support::formula_cases::{PUBLISHED, Role, read};
use xlsplice::cells::{self, Filter};
use xlsplice::package::Package;
use xlsplice::r1c1::{Refused, form, shifted};
use xlsplice::reference::Cell;
use xlsplice::workbook::Workbook;
use xlsplice::worksheet::FormulaRole;

/// What a shift should come to, worked out by hand.
#[derive(Debug)]
enum Hand {
    Moved(&'static str),
    Refused(Refused),
}

use Hand::{Moved, Refused as No};

/// For each case, by name: the first formula cell's text moved two rows
/// down and one column right, and moved to the first cell of its column.
fn by_hand(case: &str) -> (Hand, Hand) {
    match case {
        // B1 A1*2 -> C3; B1 is the top already.
        "a relative reference copied down" => (Moved("B3*2"), Moved("A1*2")),
        // A2 A1+1 -> B4; to A1 the row of A1 would be 0.
        "a relative reference copied across" => (Moved("B3+1"), No(Refused::OffSheet)),
        "an absolute reference" => (Moved("$A$1"), Moved("$A$1")),
        // B2 $A2*B$1 -> C4: row of the first and column of the second move.
        "mixed references copied down and across" => (Moved("$A4*C$1"), Moved("$A1*B$1")),
        // B2 A$1 -> C4.
        "one mixed text in two columns" => (Moved("B$1"), Moved("A$1")),
        // B1 SUM(A:A) -> C3: columns move one, rows do not apply.
        "whole columns copied along and across" => (Moved("SUM(B:B)"), Moved("SUM(A:A)")),
        // A2 SUM(1:1) -> B4: rows move two; to A1 row 0.
        "whole rows copied along and across" => (Moved("SUM(3:3)"), No(Refused::OffSheet)),
        "a bare sheet prefix" => (Moved("Sheet2!B3"), Moved("Sheet2!A1")),
        "a quoted sheet prefix" => (Moved("'My Sheet'!B3"), Moved("'My Sheet'!A1")),
        "a defined name that looks like a cell" => (Moved("A1_rate*B3"), Moved("A1_rate*A1")),
        // Excel never shares a structured reference (#156), so it is refused.
        "a table column that looks like a cell" => {
            (No(Refused::Structured), No(Refused::Structured))
        }
        "a function that looks like a cell" => (Moved("LOG10(B3)"), Moved("LOG10(A1)")),
        "a string holding an address" => (Moved("\"A1\"&B3"), Moved("\"A1\"&A1")),
        "an external reference" => (No(Refused::External), No(Refused::External)),
        "a relative external reference copied down" => {
            (No(Refused::External), No(Refused::External))
        }
        "a shared formula copied down" => (Moved("B3*2"), Moved("A1*2")),
        "a shared formula beside a plain copy of it" => (Moved("B3+1"), Moved("A1+1")),
        // C1 SUM(A1:A2*B1:B2) -> D3.
        "an array formula beside plain formulas" => {
            (Moved("SUM(B3:B4*C3:C4)"), Moved("SUM(A1:A2*B1:B2)"))
        }
        // Excel stores upper case; a1 moved is B3 whichever way it was
        // spelled. Not moved at all, it is still A1, so upper case is as
        // right as the lower case it was.
        "a reference in lower case" => (Moved("B3*2"), Moved("A1*2")),
        "a function name in lower case" => (Moved("SUM(B3)"), Moved("SUM(A1)")),
        "a space" => (Moved("B3+1"), Moved("A1+1")),
        other => panic!("no hand-worked answer for the case \"{other}\""),
    }
}

/// Probes the cases do not reach: each text, its cell, where it goes, the
/// hand-worked answer, and where `shifted` is known to differ from it, why.
fn probes() -> Vec<(
    &'static str,
    &'static str,
    &'static str,
    Hand,
    Option<&'static str>,
)> {
    vec![
        (
            "SUM(Sheet1:Sheet3!B3)",
            "C3",
            "D5",
            No(Refused::SpansSheets),
            None,
        ),
        (
            "SUM('Sheet 1:Sheet 3'!B3)",
            "C3",
            "D5",
            No(Refused::SpansSheets),
            None,
        ),
        ("SUM((A1,B1))", "C3", "D5", No(Refused::Union), None),
        (
            "INDEX((A1:A2,B1:B2),1,1,2)",
            "C3",
            "D5",
            No(Refused::Union),
            None,
        ),
        ("SUM(A1,B1)", "C3", "D5", Moved("SUM(B3,C3)"), None),
        (
            "SUM({1,2;3,4})*A1",
            "C3",
            "D5",
            Moved("SUM({1,2;3,4})*B3"),
            None,
        ),
        (
            "IF(A1>0,(B1),C1)",
            "C3",
            "D5",
            Moved("IF(B3>0,(C3),D3)"),
            None,
        ),
        ("\"a,b\"&A1", "C3", "D5", Moved("\"a,b\"&B3"), None),
        (
            "_xlfn.LET(x,A1,x*2)",
            "C3",
            "D5",
            Moved("_xlfn.LET(x,B3,x*2)"),
            None,
        ),
        ("'[1]My Sheet'!A1", "C3", "D5", No(Refused::External), None),
        ("[@Q1]*A1", "C3", "D5", No(Refused::Structured), None),
        ("XFD1", "C3", "D3", No(Refused::OffSheet), None),
        ("A1", "C3", "C2", No(Refused::OffSheet), None),
        ("$XFD$1+A1", "C3", "D5", Moved("$XFD$1+B3"), None),
        ("XFE1*A1", "C3", "D5", Moved("XFE1*B3"), None),
        (
            "SUM($A:B)+SUM(1:$3)",
            "C3",
            "D5",
            Moved("SUM($A:C)+SUM(3:$3)"),
            None,
        ),
        ("A1#", "C3", "D5", Moved("B3#"), None),
        (
            "SUM(A1:B2 B1:C2)",
            "C3",
            "D5",
            Moved("SUM(B3:C4 C3:D4)"),
            None,
        ),
        ("#REF!+1E+3*A1", "C3", "D5", Moved("#REF!+1E+3*B3"), None),
        (
            "Sheet2!Rate*Sheet2!$A1",
            "C3",
            "D5",
            Moved("Sheet2!Rate*Sheet2!$A3"),
            None,
        ),
        // A1 from B2 is one up and one left, so from the last cell too.
        ("A1", "B2", "XFD1048576", Moved("XFC1048575"), None),
        ("$A1", "B2", "XFD1048576", Moved("$A1048575"), None),
        // A known blind spot of the walk: the second sheet prefix is read
        // as a span of sheets, so it is refused where Excel would move it.
        (
            "Sheet1!A1:Sheet1!B2",
            "C3",
            "D5",
            Moved("Sheet1!B3:Sheet1!C4"),
            Some("refused as spanning sheets: safe, not wrong"),
        ),
        // A known blind spot: with a space before its bracket LOG10 is read
        // as the cell LOG10, and moved. Excel 2007 and later reads LOG10 as
        // a cell too, so the space makes this an intersection; that is what
        // the hand answer assumes, and it wants an oracle to say so.
        ("LOG10 (A1)", "C3", "D5", Moved("LOH12 (B3)"), None),
        // An immediately invoked LAMBDA's arguments are in a bracket no
        // function name stands before, so their comma reads as a union.
        (
            "_xlfn.LAMBDA(_xlpm.x,_xlpm.y,_xlpm.x+_xlpm.y)(A1,B1)",
            "C3",
            "D5",
            Moved("_xlfn.LAMBDA(_xlpm.x,_xlpm.y,_xlpm.x+_xlpm.y)(B3,C3)"),
            Some("refused as a union: safe, not wrong"),
        ),
    ]
}

fn at(a1: &str) -> Cell {
    Cell::parse(a1).expect("a cell")
}

/// One line of the table, and whether `shifted` agreed with the hand.
fn judged(text: &str, from: Cell, to: Cell, hand: &Hand) -> (String, bool) {
    let ours = shifted(text, from, to);
    let right = match (hand, &ours) {
        (Moved(wanted), Ok(got)) => wanted == got,
        (No(wanted), Err(got)) => wanted == got,
        _ => false,
    };
    let said = match &ours {
        Ok(moved) => format!("{moved}   guard passed"),
        Err(Refused::Changed { .. }) => format!("guard FAILED: {}", ours.as_ref().unwrap_err()),
        Err(why) => format!("refused {why:?}: {why}"),
    };
    (
        format!(
            "  {from} -> {to}: {said}   hand {hand:?}   {}",
            if right { "RIGHT" } else { "WRONG" }
        ),
        right,
    )
}

#[test]
#[ignore = "PROTOTYPE for #156"]
fn every_formula_case_moves_as_worked_out_by_hand() {
    let mut wrong = Vec::new();
    for case in read(PUBLISHED).expect("the published file") {
        let first = case
            .cells
            .iter()
            .find(|cell| cell.role != Role::SharedChild && cell.formula.is_some())
            .expect("a case has a formula");
        let (text, from) = (first.formula.as_deref().unwrap_or_default(), at(&first.at));
        let down = Cell::new(from.column() + 1, from.row() + 2).expect("on the grid");
        let top = Cell::new(from.column(), 1).expect("on the grid");
        let (to_down, to_top) = by_hand(&case.name);
        println!("\"{}\": {text} at {from}", case.name);
        for (to, hand) in [(down, &to_down), (top, &to_top)] {
            let (line, right) = judged(text, from, to, hand);
            println!("{line}");
            if !right {
                wrong.push(format!("\"{}\" to {to}", case.name));
            }
        }
    }
    println!("\nprobes:");
    for (text, from, to, hand, known) in probes() {
        let (line, right) = judged(text, at(from), at(to), &hand);
        println!(
            "{text} at {from}\n{line}{}",
            known.map_or(String::new(), |why| format!("   KNOWN: {why}"))
        );
        if right == known.is_some() {
            wrong.push(format!("probe {text} to {to}"));
        }
    }
    assert!(wrong.is_empty(), "not as worked out by hand: {wrong:?}");
}

/// Counts over every shared group of the corpus, each promoted to its next
/// child in part order. The packages are the lines of the file
/// `PROMOTION_PACKAGES` names, which `scripts/corpus.py` wrote; they are read
/// where they are and never copied. Nothing but counts is printed.
#[test]
#[ignore = "PROTOTYPE for #156"]
fn every_corpus_group_promotes_its_next_child() {
    let Ok(list) = std::env::var("PROMOTION_PACKAGES") else {
        eprintln!("skipping: PROMOTION_PACKAGES is not set");
        return;
    };
    let list = std::fs::read_to_string(list).expect("the package list");
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut count = |what: &str| *counts.entry(what.to_owned()).or_default() += 1;
    let filter = Filter {
        formulas: true,
        ..Filter::default()
    };
    for path in list.lines().filter(|line| !line.is_empty()) {
        count("packages");
        let Ok(mut package) = Package::open(std::path::Path::new(path)) else {
            count("packages that would not open");
            continue;
        };
        let Ok(workbook) = Workbook::read(&mut package) else {
            count("packages whose workbook would not read");
            continue;
        };
        let names: Vec<String> = workbook.sheets().iter().map(|s| s.name.clone()).collect();
        for name in names {
            count("sheets");
            let Ok(reports) = cells::read_sheets(&mut package, &workbook, &[name], &filter, false)
            else {
                count("sheets not read (not a worksheet, or unreadable)");
                continue;
            };
            // Each group's master, and its first child after it.
            let mut masters: BTreeMap<u32, (Cell, String)> = BTreeMap::new();
            let mut next: BTreeMap<u32, Cell> = BTreeMap::new();
            for cell in reports.into_iter().flat_map(|report| report.cells) {
                let Some(formula) = cell.formula else {
                    continue;
                };
                let Some(group) = formula.group else { continue };
                match formula.role {
                    FormulaRole::SharedMaster => {
                        if masters
                            .insert(group, (cell.address.cell, formula.text))
                            .is_some()
                        {
                            count("groups with a second master");
                        }
                    }
                    FormulaRole::SharedChild => {
                        if masters.contains_key(&group) {
                            next.entry(group).or_insert(cell.address.cell);
                        } else {
                            count("children met before their master");
                        }
                    }
                    _ => {}
                }
            }
            for (group, (from, text)) in &masters {
                count("groups");
                let Some(to) = next.get(group) else {
                    count("groups of one: nothing to promote");
                    continue;
                };
                let moved = to.row() - from.row();
                count(match (moved, to.column().cmp(&from.column())) {
                    (0, _) => "next child: same row, to the right",
                    (_, std::cmp::Ordering::Equal) => "next child: below, same column",
                    (_, std::cmp::Ordering::Less) => "next child: below, to the left",
                    (_, std::cmp::Ordering::Greater) => "next child: below, to the right",
                });
                if form(text, *from).is_none() {
                    count("master with no R1C1 form");
                }
                match shifted(text, *from, *to) {
                    Ok(_) => count("promoted: guard passed"),
                    Err(Refused::Changed { .. }) => count("refused: guard failed"),
                    Err(why) => count(&format!("refused: {why:?}")),
                }
            }
        }
    }
    for (what, n) in &counts {
        println!("{n:>8}  {what}");
    }
}
