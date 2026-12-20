//! PROTOTYPE for #156: throwaway, not for master.
//!
//! The texts each published formula case's first formula comes to, moved by
//! hand from Excel's rules, for `promotion_prototype.rs` and the oracle
//! suite's promotions. They are worked out by hand, never by `shifted`.
#![allow(dead_code)]

use xlsplice::r1c1::Refused;

/// What a shift should come to, worked out by hand.
#[derive(Debug)]
pub enum Hand {
    Moved(&'static str),
    Refused(Refused),
}

use Hand::{Moved, Refused as No};

/// For each case, by name: the first formula cell's text moved two rows
/// down and one column right, and moved to the first cell of its column.
pub fn by_hand(case: &str) -> (Hand, Hand) {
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
        // Any sheet prefix is refused, as MS-XLS counts it a 3D reference,
        // which Excel never shares (decided for #156, 2026-12-20).
        "a bare sheet prefix" => (No(Refused::SheetPrefix), No(Refused::SheetPrefix)),
        "a quoted sheet prefix" => (No(Refused::SheetPrefix), No(Refused::SheetPrefix)),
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
