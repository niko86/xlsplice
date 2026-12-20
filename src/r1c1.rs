//! A formula's R1C1 form: its A1 text with every reference spelled relative
//! to the cell holding it, as Excel spells it in R1C1 mode.
//!
//! The tokenizer is our own, as the reference parsing is (ADR-0002), and is
//! scoped to what Excel writes in a cell's formula element: strings, sheet
//! prefixes quoted or bare, external workbook indexes, structured
//! references, error literals, numbers, names and functions. It reads only
//! as far as it has to in order to tell a reference from everything else,
//! and copies everything else through as written. A reference into another
//! workbook is a reference like any other: its index, `[1]`, is copied as
//! part of its sheet prefix, and the reference after it is spelled relative
//! to the cell, so `[1]Sheet1!A1` in B1 and `[1]Sheet1!A2` in B2 are one
//! form, as Excel for Mac 16.118 gave them in the #142 run. A structured
//! reference's selector is copied as written. Text it cannot read through,
//! such as a string with no closing quote, has no R1C1 form here, and the
//! caller reports `null` for it rather than failing the read.
//!
//! A shared formula's children carry no text of their own, and every cell of
//! a fill-down has the same R1C1 form, so a child is given its master's form
//! without translating anything: [`Forms`] remembers one form per group as
//! the sheet passes, never one per cell.

use std::collections::HashMap;
use std::fmt;

use crate::reference::{Cell, MAX_COLUMN, MAX_ROW, letters};
use crate::worksheet::{Formula, FormulaRole};

/// The R1C1 form of `text`, a formula's A1 text without its leading `=`, as
/// held in the cell `at`; `None` where the text cannot be read through.
pub fn form(text: &str, at: Cell) -> Option<String> {
    let mut translation = Translation::new(text, at, Mode::Form);
    translation.run()?;
    Some(translation.out)
}

/// PROTOTYPE for #156: throwaway, not for master.
///
/// The A1 text `text`, held in `from`, moved to `to`: each relative row and
/// column shifts by the distance between the two, and everything else is
/// copied as written. The walk is [`form`]'s, writing A1 where it writes
/// R1C1. What is shifted is held to [`form`]: its R1C1 form at `to` must be
/// that of `text` at `from`, or it is refused.
pub fn shifted(text: &str, from: Cell, to: Cell) -> Result<String, Refused> {
    let rows = i64::from(to.row()) - i64::from(from.row());
    let columns = i64::from(to.column()) - i64::from(from.column());
    let mut translation = Translation::new(text, from, Mode::Shift { rows, columns });
    if translation.run().is_none() {
        return Err(translation.refused.unwrap_or(Refused::Unreadable));
    }
    let (wanted, got) = (form(text, from), form(&translation.out, to));
    if wanted.is_none() || wanted != got {
        return Err(Refused::Changed { wanted, got });
    }
    Ok(translation.out)
}

/// PROTOTYPE for #156: why a text is not shifted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    OffSheet,
    SheetPrefix,
    External,
    Structured,
    Union,
    Unreadable,
    Changed {
        wanted: Option<String>,
        got: Option<String>,
    },
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::OffSheet => f.write_str(
                "A relative reference in the formula would move off the sheet, so it is not moved.",
            ),
            Refused::SheetPrefix => f.write_str(
                "The formula has a reference with a sheet prefix, which Excel never shares, so it \
                 is not moved.",
            ),
            Refused::External => f.write_str(
                "The formula has a reference into another workbook, which Excel never shares, \
                 so it is not moved.",
            ),
            Refused::Structured => f.write_str(
                "The formula has a structured reference, which Excel never shares, so it is not \
                 moved.",
            ),
            Refused::Union => f.write_str(
                "The formula has a reference union, which Excel never shares, so it is not moved.",
            ),
            Refused::Unreadable => {
                f.write_str("The formula cannot be read through, so it is not moved.")
            }
            Refused::Changed { wanted, got } => write!(
                f,
                "The moved formula would have the R1C1 form {got:?} where the formula has \
                 {wanted:?}, so it is not moved."
            ),
        }
    }
}

/// The R1C1 forms of the shared formulas one sheet has passed, by group.
///
/// Excel writes a group's master before its children, in part order, so a
/// sheet read in that order has met every master before it meets a child of
/// it. A child met before its master has no form.
#[derive(Debug, Default)]
pub struct Forms {
    masters: HashMap<u32, Option<String>>,
}

impl Forms {
    /// The R1C1 form of `formula`, held in the cell `at`, noting a master's
    /// form for its children to come.
    ///
    /// A data table's formula is not in its text but in attributes this does
    /// not read, so it has none.
    pub fn of(&mut self, formula: &Formula, at: Cell) -> Option<String> {
        match (formula.role, formula.group) {
            (FormulaRole::Plain | FormulaRole::Array, _) => form(&formula.text, at),
            (FormulaRole::DataTable, _) => None,
            (FormulaRole::SharedMaster, Some(group)) => {
                self.note(group, &formula.text, at);
                self.masters.get(&group).cloned().flatten()
            }
            (FormulaRole::SharedMaster, None) => form(&formula.text, at),
            (FormulaRole::SharedChild, group) => group
                .and_then(|group| self.masters.get(&group))
                .cloned()
                .flatten(),
        }
    }

    /// Note the master of `group`, whose text is `text`, held in `at`.
    pub fn note(&mut self, group: u32, text: &str, at: Cell) {
        self.masters.insert(group, form(text, at));
    }
}

/// One formula's text being read, and its R1C1 form so far.
struct Translation<'a> {
    rest: &'a str,
    out: String,
    at: Cell,
    /// PROTOTYPE for #156: what a reference is written as, and why the walk
    /// stopped, where a shift refused it.
    mode: Mode,
    refused: Option<Refused>,
    /// For each bracket open, whether a comma inside it separates arguments
    /// or array items rather than joining references; and whether the word
    /// just copied names a function, whose bracket comes next.
    groups: Vec<bool>,
    called: bool,
}

/// PROTOTYPE for #156: what a reference is written as.
#[derive(Clone, Copy)]
enum Mode {
    /// In R1C1, relative to the cell holding the formula.
    Form,
    /// In A1, moved by so many rows and columns.
    Shift { rows: i64, columns: i64 },
}

/// One reference the walk recognised.
#[derive(Clone, Copy)]
enum Reference {
    Cell { column: Coordinate, row: Coordinate },
    Rows(Coordinate, Coordinate),
    Columns(Coordinate, Coordinate),
}

impl Reference {
    /// Spelled in R1C1, relative to `at`.
    fn r1c1(self, at: Cell) -> String {
        match self {
            Reference::Cell { column, row } => {
                row.spelled('R', at.row()) + &column.spelled('C', at.column())
            }
            Reference::Rows(first, last) => span(first, last, 'R', at.row()),
            Reference::Columns(first, last) => span(first, last, 'C', at.column()),
        }
    }

    /// Spelled in A1 with every relative part moved, both ends of a whole
    /// row or column range written; `None` where a part leaves the sheet.
    fn moved(self, rows: i64, columns: i64) -> Option<String> {
        Some(match self {
            Reference::Cell { column, row } => {
                column.moved(columns, MAX_COLUMN)?.letters() + &row.moved(rows, MAX_ROW)?.digits()
            }
            Reference::Rows(first, last) => format!(
                "{}:{}",
                first.moved(rows, MAX_ROW)?.digits(),
                last.moved(rows, MAX_ROW)?.digits()
            ),
            Reference::Columns(first, last) => format!(
                "{}:{}",
                first.moved(columns, MAX_COLUMN)?.letters(),
                last.moved(columns, MAX_COLUMN)?.letters()
            ),
        })
    }
}

/// One coordinate of a reference: a row or a column number, and whether a
/// `$` holds it where it is.
#[derive(Clone, Copy)]
struct Coordinate {
    absolute: bool,
    number: u32,
}

impl Coordinate {
    /// Spelled after `letter`, relative to `here` unless absolute: `R3`,
    /// `R[-1]`, or the letter alone for an offset of nothing.
    fn spelled(self, letter: char, here: u32) -> String {
        let offset = i64::from(self.number) - i64::from(here);
        match (self.absolute, offset) {
            (true, _) => format!("{letter}{}", self.number),
            (false, 0) => letter.to_string(),
            (false, offset) => format!("{letter}[{offset}]"),
        }
    }

    /// Moved by `by` unless absolute, where it stays on a grid of `last`.
    fn moved(self, by: i64, last: u32) -> Option<Self> {
        if self.absolute {
            return Some(self);
        }
        let number = u32::try_from(i64::from(self.number) + by).ok()?;
        (1..=last)
            .contains(&number)
            .then_some(Coordinate { number, ..self })
    }

    /// As a column in A1, `$` kept.
    fn letters(self) -> String {
        format!(
            "{}{}",
            if self.absolute { "$" } else { "" },
            letters(self.number)
        )
    }

    /// As a row in A1, `$` kept.
    fn digits(self) -> String {
        format!("{}{}", if self.absolute { "$" } else { "" }, self.number)
    }
}

/// The error literals Excel writes, longest first where one begins another.
const ERRORS: [&str; 16] = [
    "#GETTING_DATA",
    "#DIV/0!",
    "#VALUE!",
    "#NULL!",
    "#NAME?",
    "#NUM!",
    "#REF!",
    "#N/A",
    "#SPILL!",
    "#CALC!",
    "#FIELD!",
    "#BLOCKED!",
    "#CONNECT!",
    "#BUSY!",
    "#UNKNOWN!",
    "#PYTHON!",
];

/// Whether `ch` may begin a name, a function, a bare sheet name or a
/// reference.
fn begins_word(ch: char) -> bool {
    ch.is_alphabetic() || matches!(ch, '_' | '\\' | '$')
}

/// The length of the word `text` begins with: the letters, digits and marks
/// a name, a bare sheet name or a reference is spelled in.
fn word_length(text: &str) -> usize {
    text.find(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '_' | '.' | '\\' | '?' | '$')))
        .unwrap_or(text.len())
}

/// The column `text` spells, `$` included, where all of it spells one.
fn column(text: &str) -> Option<Coordinate> {
    let (absolute, letters) = dollar(text);
    if letters.is_empty() || letters.len() > 3 || !letters.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return None;
    }
    let number = letters.bytes().fold(0, |number, letter| {
        number * 26 + u32::from(letter.to_ascii_uppercase() - b'A') + 1
    });
    (number <= MAX_COLUMN).then_some(Coordinate { absolute, number })
}

/// The row `text` spells, `$` included, where all of it spells one.
fn row(text: &str) -> Option<Coordinate> {
    let (absolute, digits) = dollar(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number: u32 = digits.parse().ok()?;
    (1..=MAX_ROW)
        .contains(&number)
        .then_some(Coordinate { absolute, number })
}

/// The cell `text` spells, `$` included, where all of it spells one.
fn cell(text: &str) -> Option<(Coordinate, Coordinate)> {
    let (_, unmarked) = dollar(text);
    let letters = unmarked.bytes().take_while(u8::is_ascii_alphabetic).count();
    let split = text.len() - unmarked.len() + letters;
    Some((column(&text[..split])?, row(&text[split..])?))
}

fn dollar(text: &str) -> (bool, &str) {
    match text.strip_prefix('$') {
        Some(rest) => (true, rest),
        None => (false, text),
    }
}

impl<'a> Translation<'a> {
    fn new(text: &'a str, at: Cell, mode: Mode) -> Self {
        Translation {
            rest: text,
            out: String::with_capacity(text.len() + text.len() / 2),
            at,
            mode,
            refused: None,
            groups: Vec::new(),
            called: false,
        }
    }

    fn run(&mut self) -> Option<()> {
        while let Some(first) = self.rest.chars().next() {
            match first {
                '"' => self.string()?,
                '\'' => self.quoted_prefix()?,
                '[' => {
                    let inside = self.rest[1..].split(']').next().unwrap_or_default();
                    match !inside.is_empty() && inside.bytes().all(|b| b.is_ascii_digit()) {
                        true => self.refuse(Refused::External)?,
                        false => self.refuse(Refused::Structured)?,
                    }
                    self.bracketed()?;
                }
                '(' | '{' => {
                    let listing = first == '{' || std::mem::take(&mut self.called);
                    self.groups.push(listing);
                    self.copy(1);
                }
                ')' | '}' => {
                    self.groups.pop();
                    self.copy(1);
                }
                ',' => {
                    if self.groups.last() != Some(&true) {
                        self.refuse(Refused::Union)?;
                    }
                    self.copy(1);
                }
                '#' => self.error(),
                '$' if self.rest[1..].starts_with(|ch: char| ch.is_ascii_digit()) => {
                    self.digits()?;
                }
                ch if ch.is_ascii_digit() => self.digits()?,
                ch if begins_word(ch) => self.word()?,
                ch => self.copy(ch.len_utf8()),
            }
        }
        Some(())
    }

    /// Copy the first `length` bytes of what is left through as written.
    fn copy(&mut self, length: usize) {
        self.out.push_str(&self.rest[..length]);
        self.rest = &self.rest[length..];
    }

    /// Put `reference` for the first `length` bytes, or refuse where a
    /// shift moves it off the sheet.
    fn put(&mut self, length: usize, reference: Reference) -> Option<()> {
        let spelled = match self.mode {
            Mode::Form => reference.r1c1(self.at),
            Mode::Shift { rows, columns } => match reference.moved(rows, columns) {
                Some(spelled) => spelled,
                None => return self.refuse(Refused::OffSheet),
            },
        };
        self.out.push_str(&spelled);
        self.rest = &self.rest[length..];
        Some(())
    }

    /// Stop the walk for `why` under a shift; a form goes on.
    fn refuse(&mut self, why: Refused) -> Option<()> {
        if let Mode::Form = self.mode {
            return Some(());
        }
        self.refused = Some(why);
        None
    }

    /// A string literal, its doubled quotes included.
    fn string(&mut self) -> Option<()> {
        let mut at = 1;
        loop {
            at += self.rest[at..].find('"')? + 1;
            if !self.rest[at..].starts_with('"') {
                break;
            }
            at += 1;
        }
        self.copy(at);
        Some(())
    }

    /// A quoted sheet prefix, `'My Sheet'!` or `'[1]My Sheet'!`, kept exactly
    /// as written.
    fn quoted_prefix(&mut self) -> Option<()> {
        let mut at = 1;
        loop {
            at += self.rest[at..].find('\'')? + 1;
            if !self.rest[at..].starts_with('\'') {
                break;
            }
            at += 1;
        }
        if !self.rest[at..].starts_with('!') {
            return None;
        }
        // A sheet's name holds no `[`, so one is another workbook's. Any
        // other prefix, one sheet or several, is a 3D reference to MS-XLS.
        match self.rest[1..at - 1].contains('[') {
            true => self.refuse(Refused::External)?,
            false => self.refuse(Refused::SheetPrefix)?,
        }
        self.copy(at + 1);
        Some(())
    }

    /// A bracketed group copied whole: an external workbook's index, or a
    /// structured reference's selector, inside which `'` escapes the
    /// character after it.
    fn bracketed(&mut self) -> Option<()> {
        let mut depth = 0;
        let mut escaped = false;
        for (at, ch) in self.rest.char_indices() {
            match (escaped, ch) {
                (true, _) => escaped = false,
                (false, '\'') => escaped = true,
                (false, '[') => depth += 1,
                (false, ']') => {
                    depth -= 1;
                    if depth == 0 {
                        self.copy(at + 1);
                        return Some(());
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// An error literal, or else the spill operator after a reference, which
    /// is the one other place a `#` stands outside a string.
    fn error(&mut self) {
        let length = ERRORS
            .iter()
            .find(|error| {
                self.rest
                    .get(..error.len())
                    .is_some_and(|text| text.eq_ignore_ascii_case(error))
            })
            .map_or(1, |error| error.len());
        self.copy(length);
    }

    /// A number, or a range of whole rows, `2:4`.
    fn digits(&mut self) -> Option<()> {
        if self.rows()? {
            return Some(());
        } else if self.rest.starts_with('$') {
            // A `$` before digits is only ever a row.
            return None;
        }
        let digits = |text: &str| {
            text.find(|ch: char| !ch.is_ascii_digit())
                .unwrap_or(text.len())
        };
        let mut length = digits(self.rest);
        if self.rest[length..].starts_with('.') {
            length += 1 + digits(&self.rest[length + 1..]);
        }
        let after = &self.rest[length..];
        if after.starts_with(['e', 'E']) {
            let signed = usize::from(after[1..].starts_with(['+', '-']));
            let exponent = digits(&after[1 + signed..]);
            if exponent > 0 {
                length += 1 + signed + exponent;
            }
        }
        self.copy(length);
        Some(())
    }

    /// Put a range of whole rows, where what is left begins with one.
    fn rows(&mut self) -> Option<bool> {
        let length = word_length(self.rest);
        let Some(second) = self.rest[length..].strip_prefix(':') else {
            return Some(false);
        };
        let other = word_length(second);
        let (Some(first), Some(last)) = (row(&self.rest[..length]), row(&second[..other])) else {
            return Some(false);
        };
        self.put(length + 1 + other, Reference::Rows(first, last))?;
        Some(true)
    }

    /// A word: a function's name, a table's, a bare sheet prefix, a
    /// reference, or a name, which is copied.
    fn word(&mut self) -> Option<()> {
        let length = word_length(self.rest);
        let word = &self.rest[..length];
        let after = &self.rest[length..];
        match after.chars().next() {
            Some('(') => {
                self.called = true;
                self.copy(length);
            }
            Some('[') => {
                self.refuse(Refused::Structured)?;
                self.copy(length);
                self.bracketed()?;
            }
            Some('!') => {
                self.refuse(Refused::SheetPrefix)?;
                self.copy(length + 1);
            }
            _ => {
                if let Some(second) = after.strip_prefix(':') {
                    let other = word_length(second);
                    if other > 0 && second[other..].starts_with('!') {
                        // A prefix spanning sheets, `Sheet1:Sheet3!`.
                        self.refuse(Refused::SheetPrefix)?;
                        self.copy(length + 1 + other + 1);
                        return Some(());
                    }
                    if let (Some(first), Some(last)) = (column(word), column(&second[..other])) {
                        return self.put(length + 1 + other, Reference::Columns(first, last));
                    }
                }
                match cell(word) {
                    Some((column, row)) => self.put(length, Reference::Cell { column, row })?,
                    None => self.copy(length),
                }
            }
        }
        Some(())
    }
}

/// A range of whole rows or columns, said once where both ends spell the
/// same, as `A:A` is `C[-1]` from column B.
fn span(first: Coordinate, last: Coordinate, letter: char, here: u32) -> String {
    let first = first.spelled(letter, here);
    let last = last.spelled(letter, here);
    match first == last {
        true => first,
        false => format!("{first}:{last}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(a1: &str) -> Cell {
        Cell::parse(a1).expect("the test names a cell")
    }

    /// The fixture set #58 asks for, each with the cell holding it and the
    /// R1C1 form Excel shows for it there.
    const FIXTURES: [(&str, &str, &str); 24] = [
        // Relative, with an offset of nothing written bare.
        ("A1+B2", "C3", "R[-2]C[-2]+R[-1]C[-1]"),
        ("C2*B3/C3", "C3", "R[-1]C*RC[-1]/RC"),
        ("D4", "C3", "R[1]C[1]"),
        // Absolute, and mixed.
        ("$A$1", "C3", "R1C1"),
        ("$A1*A$1", "C3", "R[-2]C1*R1C[-2]"),
        ("E$7-$B9", "C3", "R7C[2]-R[6]C2"),
        // Whole rows, one of them said once.
        ("SUM(2:4)", "C3", "SUM(R[-1]:R[1])"),
        ("SUM($3:$3)", "C3", "SUM(R3)"),
        ("SUM(3:3)", "C3", "SUM(R)"),
        // Whole columns, likewise.
        ("SUM(A:A)", "C3", "SUM(C[-2])"),
        ("SUM(A:E)", "C3", "SUM(C[-2]:C[2])"),
        ("SUM($B:$D)", "C3", "SUM(C2:C4)"),
        // An area.
        ("SUM(C2:F5)", "C3", "SUM(R[-1]C:R[2]C[3])"),
        // Another sheet's cells, its name kept exactly as written.
        (
            "Sheet2!B3+Sheet2!$A$1:B2",
            "C3",
            "Sheet2!RC[-1]+Sheet2!R1C1:R[-1]C[-1]",
        ),
        ("'My Sheet'!A1", "C3", "'My Sheet'!R[-2]C[-2]"),
        ("'Year''s'!$C$3", "C3", "'Year''s'!R3C3"),
        ("SUM(Sheet1:Sheet3!B3)", "C3", "SUM(Sheet1:Sheet3!RC[-1])"),
        // A defined name, and functions spelled like cells.
        ("Rate*A1", "C3", "Rate*R[-2]C[-2]"),
        (
            "LOG10(A1)+ATAN2(B3,C2)",
            "C3",
            "LOG10(R[-2]C[-2])+ATAN2(RC[-1],R[-1]C)",
        ),
        // A string holding a cell's address, its doubled quotes too.
        (
            r#""A1"&A1&"say ""B2""""#,
            "C3",
            r#""A1"&R[-2]C[-2]&"say ""B2""""#,
        ),
        // A structured reference, as written.
        (
            "SUM(Table1[Col])+Table1[[#This Row],[B2]]",
            "C3",
            "SUM(Table1[Col])+Table1[[#This Row],[B2]]",
        ),
        // Another workbook's cells, spelled like this workbook's. Excel
        // shows the workbook's path and file where the index is kept here.
        // Only a relative reference after a bare index was read off Excel
        // (#142); that a range, an absolute reference and a quoted prefix
        // follow it is xlsplice's choice.
        (
            "[1]Sheet1!A1+[1]Sheet1!B2:C3+'[2]My Sheet'!$A$1",
            "C3",
            "[1]Sheet1!R[-2]C[-2]+[1]Sheet1!R[-1]C[-1]:RC+'[2]My Sheet'!R1C1",
        ),
        // Errors, numbers and booleans, as written.
        (
            "IF(A1=1.5E+3,#N/A,TRUE)+#REF!",
            "C3",
            "IF(R[-2]C[-2]=1.5E+3,#N/A,TRUE)+#REF!",
        ),
        (
            "_xlfn.XLOOKUP(B3,A$1:A$9,{1,2;3,4})",
            "C3",
            "_xlfn.XLOOKUP(RC[-1],R1C[-2]:R9C[-2],{1,2;3,4})",
        ),
    ];

    #[test]
    fn each_fixture_has_the_r1c1_form_excel_shows_at_its_cell() {
        for (a1, holder, expected) in FIXTURES {
            assert_eq!(
                form(a1, at(holder)).as_deref(),
                Some(expected),
                "{a1} at {holder}"
            );
        }
    }

    #[test]
    fn every_copy_of_a_mixed_anchor_fill_down_has_one_form() {
        for (a1, holder) in [("$A2*B$1", "C2"), ("$A3*B$1", "C3"), ("$A4*B$1", "C4")] {
            assert_eq!(form(a1, at(holder)).as_deref(), Some("RC1*R1C[-1]"));
        }
    }

    /// Excel for Mac 16.118 gave `[1]Sheet1!A1` in B1 and `[1]Sheet1!A2` in
    /// B2 one form, `'<path>/[first.xlsx]Sheet1'!RC[-1]`, in the #142 run.
    #[test]
    fn a_reference_into_another_workbook_moves_with_its_cell() {
        for (a1, holder) in [("[1]Sheet1!A1", "B1"), ("[1]Sheet1!A2", "B2")] {
            assert_eq!(
                form(a1, at(holder)).as_deref(),
                Some("[1]Sheet1!RC[-1]"),
                "{a1} at {holder}"
            );
        }
        for holder in ["B1", "B9"] {
            assert_eq!(
                form("[1]Sheet1!$A$1", at(holder)).as_deref(),
                Some("[1]Sheet1!R1C1"),
                "at {holder}"
            );
        }
    }

    #[test]
    fn text_that_cannot_be_read_through_has_no_form() {
        for a1 in [
            "\"unterminated",
            "'Unterminated!A1",
            "'Quoted'+1",
            "Table1[Col",
            "$1+1",
        ] {
            assert_eq!(form(a1, at("C3")), None, "{a1}");
        }
    }

    fn formula(role: FormulaRole, text: &str, group: Option<u32>) -> Formula {
        Formula {
            text: text.to_owned(),
            role,
            range: None,
            group,
            r1c1: None,
        }
    }

    #[test]
    fn a_child_takes_its_masters_form_and_one_met_first_has_none() {
        let mut forms = Forms::default();
        let child = formula(FormulaRole::SharedChild, "", Some(0));
        assert_eq!(
            forms.of(&child, at("B9")),
            None,
            "its master is yet to come"
        );

        let master = formula(FormulaRole::SharedMaster, "A1*2", Some(0));
        assert_eq!(forms.of(&master, at("B1")).as_deref(), Some("RC[-1]*2"));
        assert_eq!(forms.of(&child, at("B9")).as_deref(), Some("RC[-1]*2"));
        let stranger = formula(FormulaRole::SharedChild, "", Some(1));
        assert_eq!(forms.of(&stranger, at("B9")), None);
    }

    #[test]
    fn a_data_table_has_no_form_because_its_formula_is_not_in_its_text() {
        let table = formula(FormulaRole::DataTable, "", None);
        assert_eq!(Forms::default().of(&table, at("B2")), None);
    }
}
