//! The promotions #156 asks about, as packages to write and the cells a
//! promotion must leave, for the promotion suite and the oracle suite.
//!
//! Every text a member is left with was moved by hand from Excel's rules,
//! the prototype's hand-worked table of ADR-0014, and never by running
//! `r1c1::shifted`. Each shape's group is group 0, and every cell holds a
//! cached value of 0 before the write.
#![allow(dead_code)]

use super::formula_cases::{self, PUBLISHED, Role};
use xlsplice::reference::Cell;

/// What moving a case's first formula two rows down and one column right
/// comes to, worked out by hand: the text moved, or what it holds that is
/// refused, as the refusal names it.
#[derive(Debug, Clone, Copy)]
pub enum Hand {
    Moved(&'static str),
    Refused(&'static str),
}

use Hand::{Moved, Refused};

/// The hand-worked answer for the published formula case `case`.
pub fn by_hand(case: &str) -> Hand {
    match case {
        // B1's A1 is one column left; from C3 that is B3.
        "a relative reference copied down" => Moved("B3*2"),
        "a relative reference copied across" => Moved("B3+1"),
        "an absolute reference" => Moved("$A$1"),
        // B2 to C4: the row of the first moves, the column of the second.
        "mixed references copied down and across" => Moved("$A4*C$1"),
        "one mixed text in two columns" => Moved("B$1"),
        // A whole column moves along columns only, a whole row along rows.
        "whole columns copied along and across" => Moved("SUM(B:B)"),
        "whole rows copied along and across" => Moved("SUM(3:3)"),
        // Excel never shares a sheet prefix, a table's selector or another
        // workbook's index (ADR-0014).
        "a bare sheet prefix" => Refused("a reference with the sheet prefix Sheet2!"),
        "a quoted sheet prefix" => Refused("a reference with the sheet prefix 'My Sheet'!"),
        "a defined name that looks like a cell" => Moved("A1_rate*B3"),
        "a table column that looks like a cell" => Refused("the structured reference Sales[Q1]"),
        "a function that looks like a cell" => Moved("LOG10(B3)"),
        "a string holding an address" => Moved("\"A1\"&B3"),
        "an external reference" | "a relative external reference copied down" => {
            Refused("a reference into another workbook, [1]")
        }
        "a shared formula copied down" => Moved("B3*2"),
        "a shared formula beside a plain copy of it" => Moved("B3+1"),
        // C1 to D3.
        "an array formula beside plain formulas" => Moved("SUM(B3:B4*C3:C4)"),
        // Excel writes a reference in upper case.
        "a reference in lower case" => Moved("B3*2"),
        "a function name in lower case" => Moved("SUM(B3)"),
        "a space" => Moved("B3+1"),
        other => panic!("no hand-worked answer for the case \"{other}\""),
    }
}

/// A shared master of group 0 over `range`, holding `text`.
pub fn master(text: &str, range: &str) -> String {
    let text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(r#"<f t="shared" ref="{range}" si="0">{text}</f><v>0</v>"#)
}

/// A child of group 0.
pub const CHILD: &str = r#"<f t="shared" si="0"/><v>0</v>"#;

/// What a write of the number 7 leaves in a cell.
pub const SEVEN: &str = "<v>7</v>";

/// One promotion: a group as a sheet holds it, the cells a batch writes the
/// number 7 into, the master first and promoting, and what the sheet holds
/// after, with the answer's `promoted` for the master's write.
pub struct Shape {
    pub what: String,
    pub before: Vec<(String, String)>,
    pub written: Vec<String>,
    pub after: Vec<(String, String)>,
    pub promoted: serde_json::Value,
}

/// The batch writing the number 7 into each of `written`, licensed to
/// replace a formula, the first asked to promote.
pub fn batch(sheet: &str, written: &[String]) -> serde_json::Value {
    written
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            serde_json::json!({
                "op": "set", "target": format!("{sheet}!{cell}"), "type": "number",
                "value": "7", "replace_formula": true, "promote": index == 0
            })
        })
        .collect()
}

fn cells(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(at, inner)| ((*at).to_owned(), (*inner).to_owned()))
        .collect()
}

fn shape(
    what: &str,
    before: &[(&str, &str)],
    written: &[&str],
    after: &[(&str, &str)],
    promoted: serde_json::Value,
) -> Shape {
    Shape {
        what: what.to_owned(),
        before: cells(before),
        written: written.iter().map(|at| (*at).to_owned()).collect(),
        after: cells(after),
        promoted,
    }
}

/// The promotions (a) to (d) and (f) of the prototype, by shape, and (e) one
/// for each formula case a group can hold: its first formula cell X the
/// master over X to the cell three rows down and one right, with children
/// two and three rows down and one right, so that the promotion is the
/// hand-worked move of [`by_hand`].
pub fn shapes() -> Vec<Shape> {
    let json =
        |cell: Option<&str>, range: Option<&str>| serde_json::json!({"cell": cell, "range": range});
    let mut all = vec![
        shape(
            "(a) a column fill, its master at the top",
            &[
                ("B1", &master("A1*2", "B1:B4")),
                ("B2", CHILD),
                ("B3", CHILD),
                ("B4", CHILD),
            ],
            &["B1"],
            &[
                ("B1", SEVEN),
                ("B2", &master("A2*2", "B2:B4")),
                ("B3", CHILD),
                ("B4", CHILD),
            ],
            json(Some("B2"), Some("B2:B4")),
        ),
        // B1's C1 is one column right; from A2 that is B2.
        shape(
            "(b) a master that is not the top-left of its range",
            &[
                ("B1", &master("C1*2", "A1:B3")),
                ("A2", CHILD),
                ("B2", CHILD),
                ("A3", CHILD),
                ("B3", CHILD),
            ],
            &["B1"],
            &[
                ("B1", SEVEN),
                ("A2", &master("B2*2", "A2:B3")),
                ("B2", CHILD),
                ("A3", CHILD),
                ("B3", CHILD),
            ],
            json(Some("A2"), Some("A2:B3")),
        ),
        // A1's C1 and D$1 move one column right to B1, and A2 and A3 are
        // left of it, so the box of the members left is A1:B3.
        shape(
            "(c) a group over rows and columns, members left of the new master",
            &[
                ("A1", &master("C1+D$1", "A1:B3")),
                ("B1", CHILD),
                ("A2", CHILD),
                ("B2", CHILD),
                ("A3", CHILD),
                ("B3", CHILD),
            ],
            &["A1"],
            &[
                ("A1", SEVEN),
                ("B1", &master("D1+E$1", "A1:B3")),
                ("A2", CHILD),
                ("B2", CHILD),
                ("A3", CHILD),
                ("B3", CHILD),
            ],
            json(Some("B1"), Some("A1:B3")),
        ),
        shape(
            "(d) a group of two, leaving a plain formula",
            &[("B1", &master("A1*2", "B1:B2")), ("B2", CHILD)],
            &["B1"],
            &[("B1", SEVEN), ("B2", "<f>A2*2</f><v>0</v>")],
            json(Some("B2"), None),
        ),
        // B2 is named by another write, so B3 is promoted, two rows below.
        shape(
            "(f) the next member written by another operation",
            &[
                ("B1", &master("A1*2", "B1:B5")),
                ("B2", CHILD),
                ("B3", CHILD),
                ("B4", CHILD),
                ("B5", CHILD),
            ],
            &["B1", "B2"],
            &[
                ("B1", SEVEN),
                ("B2", SEVEN),
                ("B3", &master("A3*2", "B3:B5")),
                ("B4", CHILD),
                ("B5", CHILD),
            ],
            json(Some("B3"), Some("B3:B5")),
        ),
    ];
    for case in case_groups() {
        let Moved(moved) = case.hand else { continue };
        let (x, y, z) = (&case.master, &case.next, &case.last);
        all.push(shape(
            &format!("(e) \"{}\"", case.name),
            &[
                (x, &master(&case.text, &format!("{x}:{z}"))),
                (y, CHILD),
                (z, CHILD),
            ],
            &[x],
            &[
                (x, SEVEN),
                (y, &master(moved, &format!("{y}:{z}"))),
                (z, CHILD),
            ],
            json(Some(y), Some(&format!("{y}:{z}"))),
        ));
    }
    all
}

/// One published formula case as the master of a group of three: the
/// master X, its first formula cell; the next member, two rows down and one
/// column right; and the last, three rows down and one right.
pub struct CaseGroup {
    pub name: String,
    pub text: String,
    pub master: String,
    pub next: String,
    pub last: String,
    pub hand: Hand,
}

/// Every published formula case as [`CaseGroup`].
pub fn case_groups() -> Vec<CaseGroup> {
    formula_cases::read(PUBLISHED)
        .expect("the published file is read")
        .into_iter()
        .map(|case| {
            let first = case
                .cells
                .iter()
                .find(|cell| cell.role != Role::SharedChild && cell.formula.is_some())
                .expect("a case has a formula");
            let x = Cell::parse(&first.at).expect("a cell");
            let moved = |rows| Cell::new(x.column() + 1, x.row() + rows).expect("on the grid");
            CaseGroup {
                hand: by_hand(&case.name),
                text: first.formula.clone().unwrap_or_default(),
                master: x.a1(),
                next: moved(2).a1(),
                last: moved(3).a1(),
                name: case.name,
            }
        })
        .collect()
}
