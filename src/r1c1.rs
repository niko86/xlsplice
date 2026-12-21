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
//! reference's selector is copied as written. A word, a `:`, a second word
//! and a `!` are a prefix spanning sheets, `Sheet1:Sheet3!`, copied as
//! written, unless the first word spells a cell. Then they are two cells
//! joined by `:`, the second with a sheet prefix of its own, and each cell is
//! spelled relative with its prefix kept: `SUM(A1:Inputs!B2)` in D1 is
//! `SUM(RC[-3]:Inputs!R[1]C[-2])`, as Excel for Mac 16.118 gave it in the
//! #158 run (issuecomment-7910186741), with or without a prefix on the first
//! cell. That a sheet named like a cell is always quoted, so that a bare word
//! spelling a cell is never a sheet's name, is inferred, not seen; it is what
//! [`crate::reference::quote_sheet_name`] assumes when xlsplice writes a
//! sheet's name. The same run showed that Excel reads
//! `LOG10 (A1)` as the cell LOG10, the space being the intersection
//! operator, as the walk does. Text it cannot read through,
//! such as a string with no closing quote, has no R1C1 form here, and the
//! caller reports `null` for it rather than failing the read.
//!
//! A shared formula's children carry no text of their own, and every cell of
//! a fill-down has the same R1C1 form, so a child is given its master's form
//! without translating anything: [`Forms`] remembers one form per group as
//! the sheet passes, never one per cell.
//!
//! The same walk moves a formula's text from one cell to another, for a
//! _promotion_ ([`shifted`], ADR-0014): each reference it finds is written
//! in A1 at the new cell rather than in R1C1, and nothing else changes. A
//! move refuses what Excel never puts in a shared formula, and is held to
//! [`form`]: the text moved must have, at its new cell, the R1C1 form the
//! text had at its old one.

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

/// The A1 text `text`, held in `from`, moved to `to`, as Excel moves a
/// formula filled from one to the other: each relative row and column moves
/// by the distance between the two cells, a `$` holds its part where it is,
/// a whole-row or whole-column range moves along its own axis only, and
/// names, strings and functions stay as written. A reference comes out in
/// upper case, as Excel writes it.
///
/// Refused where the text holds what Excel never shares, a reference the
/// move takes off the sheet, or a cell-shaped name before a space and a
/// bracket (#158); and where the guard finds the R1C1 form of the moved text
/// at `to` is not that of `text` at `from`, which checks the arithmetic of
/// the move but not which tokens are references, since both forms come out
/// of this one walk (ADR-0014).
pub fn shifted(text: &str, from: Cell, to: Cell) -> Result<String, Refused> {
    let by = Distance {
        rows: i64::from(to.row()) - i64::from(from.row()),
        columns: i64::from(to.column()) - i64::from(from.column()),
    };
    guarded(text, from, to, moved_by(text, from, by)?)
}

/// How far a move takes a formula: rows down and columns right.
#[derive(Debug, Clone, Copy)]
struct Distance {
    rows: i64,
    columns: i64,
}

/// `text`, held in `at`, with every reference moved `by` so far.
fn moved_by(text: &str, at: Cell, by: Distance) -> Result<String, Refused> {
    let mut translation = Translation::new(text, at, Mode::Shift(by));
    match translation.run() {
        Some(()) => Ok(translation.out),
        None => Err(translation.refused.unwrap_or(Refused::Unreadable)),
    }
}

/// `moved`, the text `text` at `from` moved to `to`, where its R1C1 form at
/// `to` is that of `text` at `from`, and the guard's refusal where it is not.
fn guarded(text: &str, from: Cell, to: Cell, moved: String) -> Result<String, Refused> {
    let (was, now) = (form(text, from), form(&moved, to));
    match was.is_some() && was == now {
        true => Ok(moved),
        false => Err(Refused::Changed { was, now }),
    }
}

/// Why a formula's text is not moved, each naming what the walk met as the
/// text spells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// A sheet prefix, bare or quoted, one sheet or several, which MS-XLS
    /// counts as a 3D reference and Excel never shares.
    SheetPrefix(String),
    /// An index into another workbook, bracketed or inside a quoted prefix.
    External(String),
    /// A structured reference: a table's selector, its name before it.
    Structured(String),
    /// A union of references: the bracket holding it.
    Union(String),
    /// A name spelled like a cell, then whitespace and a bracket. Excel reads
    /// it as a cell and an intersection, as the walk does (#158). It is still
    /// refused, because the refusals are drawn around what Excel puts in a
    /// shared formula (ADR-0014), and no formula of the corpus holds it
    /// (#158's count of 2026-12-20).
    BeforeBracket(String),
    /// A reference whose moved row or column is off the sheet. It is not
    /// wrapped round the sheet's edge and not written as `#REF!`.
    OffSheet(String),
    /// Text the walk cannot read through, such as a string left open.
    Unreadable,
    /// The guard: the moved text's R1C1 form at its new cell, `now`, is not
    /// the text's at its own, `was`.
    Changed {
        was: Option<String>,
        now: Option<String>,
    },
}

impl fmt::Display for Refused {
    /// What the text holds, as the object of a sentence saying so.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::SheetPrefix(prefix) => {
                write!(f, "a reference with the sheet prefix {prefix}")
            }
            Refused::External(index) => {
                write!(f, "a reference into another workbook, {index}")
            }
            Refused::Structured(reference) => {
                write!(f, "the structured reference {reference}")
            }
            Refused::Union(union) => write!(f, "the reference union {union}"),
            Refused::BeforeBracket(name) => write!(
                f,
                "{name} before whitespace and a bracket, an intersection that xlsplice does not \
                 move (#158)"
            ),
            Refused::OffSheet(reference) => write!(
                f,
                "the reference {reference}, which the move would take off the sheet"
            ),
            Refused::Unreadable => f.write_str("text xlsplice cannot read through"),
            Refused::Changed { was, now } => write!(
                f,
                "references the move gets wrong: moved, it has the R1C1 form {} where it had {}",
                now.as_deref().unwrap_or("of nothing"),
                was.as_deref().unwrap_or("of nothing")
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

/// One formula's text being read, and its R1C1 form so far, or under a
/// shift its moved text.
struct Translation<'a> {
    text: &'a str,
    rest: &'a str,
    out: String,
    at: Cell,
    mode: Mode,
    /// Why a shift stopped the walk, where it refused the text.
    refused: Option<Refused>,
    /// For each bracket open, where it opened and whether a comma inside it
    /// separates arguments or array items rather than joining references.
    brackets: Vec<(usize, bool)>,
    /// Whether the word just copied names a function, whose arguments the
    /// bracket next opens.
    called: bool,
}

/// What a reference is written as.
#[derive(Debug, Clone, Copy)]
enum Mode {
    /// In R1C1, relative to the cell holding the formula.
    Form,
    /// In A1, moved so far.
    Shift(Distance),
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

    /// Spelled in A1 with every relative part moved `by`, both ends of a
    /// whole-row or whole-column range written; `None` where a part leaves
    /// the sheet.
    fn moved(self, by: Distance) -> Option<String> {
        let row =
            |coordinate: Coordinate| coordinate.moved(by.rows, MAX_ROW).map(Coordinate::digits);
        let column = |coordinate: Coordinate| {
            coordinate
                .moved(by.columns, MAX_COLUMN)
                .map(Coordinate::letters)
        };
        Some(match self {
            Reference::Cell { column: c, row: r } => column(c)? + &row(r)?,
            Reference::Rows(first, last) => format!("{}:{}", row(first)?, row(last)?),
            Reference::Columns(first, last) => format!("{}:{}", column(first)?, column(last)?),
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

    /// Moved `by` unless absolute, where it is still on a grid whose last
    /// row or column is `last`.
    fn moved(self, by: i64, last: u32) -> Option<Self> {
        if self.absolute {
            return Some(self);
        }
        let number = u32::try_from(i64::from(self.number) + by).ok()?;
        (1..=last)
            .contains(&number)
            .then_some(Coordinate { number, ..self })
    }

    /// As a column in A1, its `$` kept.
    fn letters(self) -> String {
        format!("{}{}", self.dollar(), letters(self.number))
    }

    /// As a row in A1, its `$` kept.
    fn digits(self) -> String {
        format!("{}{}", self.dollar(), self.number)
    }

    fn dollar(self) -> &'static str {
        match self.absolute {
            true => "$",
            false => "",
        }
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
            text,
            rest: text,
            out: String::with_capacity(text.len() + text.len() / 2),
            at,
            mode,
            refused: None,
            brackets: Vec::new(),
            called: false,
        }
    }

    fn run(&mut self) -> Option<()> {
        while let Some(first) = self.rest.chars().next() {
            match first {
                '"' => self.string()?,
                '\'' => self.quoted_prefix()?,
                '[' => {
                    let selector = &self.rest[..bracket_length(self.rest)?];
                    let inside = &selector[1..selector.len() - 1];
                    match !inside.is_empty() && inside.bytes().all(|b| b.is_ascii_digit()) {
                        true => self.refuse(Refused::External(selector.to_owned()))?,
                        false => self.refuse(Refused::Structured(selector.to_owned()))?,
                    }
                    self.bracketed()?;
                }
                '(' | '{' => {
                    let listing = first == '{' || std::mem::take(&mut self.called);
                    self.brackets
                        .push((self.text.len() - self.rest.len(), listing));
                    self.copy(1);
                }
                ')' | '}' => {
                    self.brackets.pop();
                    self.copy(1);
                }
                ',' => {
                    // Only a shift asks, so that reading a form never scans
                    // for where a bracket closes.
                    if let Mode::Shift(_) = self.mode
                        && let Some(union) = self.union()
                    {
                        self.refuse(Refused::Union(union.to_owned()))?;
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
            Mode::Shift(by) => match reference.moved(by) {
                Some(spelled) => spelled,
                None => return self.refuse(Refused::OffSheet(self.rest[..length].to_owned())),
            },
        };
        self.out.push_str(&spelled);
        self.rest = &self.rest[length..];
        Some(())
    }

    /// Stop the walk for `why` under a shift; reading a form goes on.
    fn refuse(&mut self, why: Refused) -> Option<()> {
        if let Mode::Shift(_) = self.mode {
            self.refused = Some(why);
            return None;
        }
        Some(())
    }

    /// The bracket a comma about to be read joins references in, where it
    /// is in no function's arguments and no array: from where it opened to
    /// where it closes, or to the end of the text where it does not.
    fn union(&self) -> Option<&'a str> {
        let open = match self.brackets.last() {
            Some((_, true)) => return None,
            Some((open, false)) => *open,
            None => 0,
        };
        let mut depth = 0;
        for (at, ch) in self.text[open..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' if depth <= 1 => return Some(&self.text[open..open + at + 1]),
                ')' => depth -= 1,
                _ => {}
            }
        }
        Some(&self.text[open..])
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
        // A sheet's name holds no `[`, so a prefix holding one is another
        // workbook's.
        let prefix = self.rest[..at + 1].to_owned();
        match prefix.contains('[') {
            true => self.refuse(Refused::External(prefix))?,
            false => self.refuse(Refused::SheetPrefix(prefix))?,
        }
        self.copy(at + 1);
        Some(())
    }

    /// A bracketed group copied whole: an external workbook's index, or a
    /// structured reference's selector, inside which `'` escapes the
    /// character after it.
    fn bracketed(&mut self) -> Option<()> {
        self.copy(bracket_length(self.rest)?);
        Some(())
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

    /// Put a range of whole rows, where what is left begins with one, and
    /// say whether it did.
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
                let selector = bracket_length(after)?;
                self.refuse(Refused::Structured(
                    self.rest[..length + selector].to_owned(),
                ))?;
                self.copy(length);
                self.bracketed()?;
            }
            Some('!') => {
                self.refuse(Refused::SheetPrefix(self.rest[..length + 1].to_owned()))?;
                self.copy(length + 1);
            }
            _ => {
                let spelled = cell(word);
                if let Some(second) = after.strip_prefix(':') {
                    let other = word_length(second);
                    if other > 0 && second[other..].starts_with('!') && spelled.is_none() {
                        // A prefix spanning sheets, `Sheet1:Sheet3!`. A word
                        // that spells a cell is instead the first of two
                        // cells, the second prefixed, as in `A1:Inputs!B2`
                        // (#158).
                        let prefix = length + 1 + other + 1;
                        self.refuse(Refused::SheetPrefix(self.rest[..prefix].to_owned()))?;
                        self.copy(prefix);
                        return Some(());
                    }
                    if let (Some(first), Some(last)) = (column(word), column(&second[..other])) {
                        return self.put(length + 1 + other, Reference::Columns(first, last));
                    }
                }
                match spelled {
                    Some((column, row)) => {
                        if after.starts_with(char::is_whitespace)
                            && after.trim_start().starts_with('(')
                        {
                            self.refuse(Refused::BeforeBracket(word.to_owned()))?;
                        }
                        self.put(length, Reference::Cell { column, row })?;
                    }
                    None => self.copy(length),
                }
            }
        }
        Some(())
    }
}

/// The length of the bracketed group `text` begins with, its brackets
/// included: an external workbook's index, or a structured reference's
/// selector, inside which `'` escapes the character after it. `None` where
/// it does not close.
fn bracket_length(text: &str) -> Option<usize> {
    let mut depth = 0;
    let mut escaped = false;
    for (at, ch) in text.char_indices() {
        match (escaped, ch) {
            (true, _) => escaped = false,
            (false, '\'') => escaped = true,
            (false, '[') => depth += 1,
            (false, ']') => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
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
    const FIXTURES: &[(&str, &str, &str)] = &[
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
        // Two cells joined by `:`, the second with a prefix of its own: each
        // is spelled relative and keeps its prefix as written, whether the
        // first has one and whether the two prefixes name one sheet (#158).
        ("SUM(A1:Inputs!B2)", "D1", "SUM(RC[-3]:Inputs!R[1]C[-2])"),
        (
            "SUM(Inputs!A1:Inputs!B2)",
            "D1",
            "SUM(Inputs!RC[-3]:Inputs!R[1]C[-2])",
        ),
        (
            "SUM(Inputs!A1:Notes!B2)",
            "D1",
            "SUM(Inputs!RC[-3]:Notes!R[1]C[-2])",
        ),
        // A defined name, and functions spelled like cells.
        ("Rate*A1", "C3", "Rate*R[-2]C[-2]"),
        (
            "LOG10(A1)+ATAN2(B3,C2)",
            "C3",
            "LOG10(R[-2]C[-2])+ATAN2(RC[-1],R[-1]C)",
        ),
        // A cell-shaped name before a space and a bracket is a cell, the
        // space the intersection operator (#158).
        ("LOG10 (A1)", "E1", "R[9]C[8504] (RC[-4])"),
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
        let wrong: Vec<String> = FIXTURES
            .iter()
            .filter_map(|&(a1, holder, expected)| {
                let got = form(a1, at(holder));
                (got.as_deref() != Some(expected))
                    .then(|| format!("{a1} at {holder}: gave {got:?}, Excel shows {expected:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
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

    /// Texts moved by hand from Excel's rules, each from its cell to
    /// another, and what [`shifted`] must make of them: the text a
    /// promotion writes, or the refusal, naming what it refuses. Taken from
    /// the hand-worked table of the prototype of #156 (ADR-0014).
    const MOVES: &[(&str, &str, &str, Result<&str, &str>)] = &[
        // A relative part moves by the distance, a `$` holds it, and a
        // whole row or column range moves on its own axis only.
        ("A1*2", "B1", "B3", Ok("A3*2")),
        ("$A2*B$1", "B2", "C4", Ok("$A4*C$1")),
        ("SUM($A:B)+SUM(1:$3)", "C3", "D5", Ok("SUM($A:C)+SUM(3:$3)")),
        ("SUM(A1:B2 B1:C2)", "C3", "D5", Ok("SUM(B3:C4 C3:D4)")),
        ("A1", "B2", "XFD1048576", Ok("XFC1048575")),
        ("$XFD$1+A1", "C3", "D5", Ok("$XFD$1+B3")),
        // Lower case comes out in upper case, as Excel writes it.
        ("a1*2", "B1", "C3", Ok("B3*2")),
        // Names, strings, functions, numbers, errors and spills as written.
        ("A1_rate*A1", "B1", "C3", Ok("A1_rate*B3")),
        ("LOG10(A1)", "B1", "C3", Ok("LOG10(B3)")),
        ("\"A1\"&A1", "B1", "C3", Ok("\"A1\"&B3")),
        ("XFE1*A1", "C3", "D5", Ok("XFE1*B3")),
        ("#REF!+1E+3*A1", "C3", "D5", Ok("#REF!+1E+3*B3")),
        ("A1#", "C3", "D5", Ok("B3#")),
        // A comma between arguments, array items or in a string joins no
        // references.
        ("SUM(A1,B1)", "C3", "D5", Ok("SUM(B3,C3)")),
        ("SUM({1,2;3,4})*A1", "C3", "D5", Ok("SUM({1,2;3,4})*B3")),
        ("IF(A1>0,(B1),C1)", "C3", "D5", Ok("IF(B3>0,(C3),D3)")),
        ("_xlfn.LET(x,A1,x*2)", "C3", "D5", Ok("_xlfn.LET(x,B3,x*2)")),
        // What Excel never shares is refused, naming what was met.
        ("Sheet2!A1*2", "B1", "C3", Err("SheetPrefix(\"Sheet2!\")")),
        (
            "SUM('My Sheet'!B3)",
            "C3",
            "D5",
            Err("SheetPrefix(\"'My Sheet'!\")"),
        ),
        (
            "SUM(Sheet1:Sheet3!B3)",
            "C3",
            "D5",
            Err("SheetPrefix(\"Sheet1:Sheet3!\")"),
        ),
        // A word that spells a cell before `:` is no prefix (#158).
        (
            "SUM(A1:Inputs!B2)",
            "C3",
            "D5",
            Err("SheetPrefix(\"Inputs!\")"),
        ),
        ("[1]Sheet1!A1", "B1", "C3", Err("External(\"[1]\")")),
        (
            "'[1]My Sheet'!A1",
            "C3",
            "D5",
            Err("External(\"'[1]My Sheet'!\")"),
        ),
        ("Sales[Q1]*A1", "B1", "C3", Err("Structured(\"Sales[Q1]\")")),
        ("[@Q1]*A1", "C3", "D5", Err("Structured(\"[@Q1]\")")),
        // A `'` escapes the `]` after it in a selector.
        (
            "Sales[a']b]*A1",
            "B1",
            "C3",
            Err("Structured(\"Sales[a']b]\")"),
        ),
        (
            "INDEX((A1:A2,B1:B2),1,1,2)",
            "C3",
            "D5",
            Err("Union(\"(A1:A2,B1:B2)\")"),
        ),
        // A union holding a bracket of its own is named to its own close.
        ("SUM((A1,(B1)))", "C3", "D5", Err("Union(\"(A1,(B1))\")")),
        ("LOG10 (A1)", "C3", "D5", Err("BeforeBracket(\"LOG10\")")),
        ("A1+XFD1", "C3", "D3", Err("OffSheet(\"XFD1\")")),
    ];

    #[test]
    fn a_text_moves_as_worked_out_by_hand_or_is_refused_naming_what_it_met() {
        let wrong: Vec<String> = MOVES
            .iter()
            .filter_map(|&(text, from, to, wanted)| {
                let got = shifted(text, at(from), at(to));
                let got = got.as_deref().map_err(|why| format!("{why:?}"));
                let wanted = wanted.map_err(str::to_owned);
                (got != wanted)
                    .then(|| format!("{text} from {from} to {to}: gave {got:?}, wanted {wanted:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// The guard holds the arithmetic of a move: a writer moving the text by
    /// a row too many gives a text whose R1C1 form at its new cell is not the
    /// formula's, and it is refused saying both.
    #[test]
    fn a_text_moved_by_the_wrong_distance_is_refused_by_the_guard() {
        let one_row_too_many = Distance {
            rows: 3,
            columns: 0,
        };
        let wrong = moved_by("A1*2", at("B1"), one_row_too_many).expect("it moves");
        assert_eq!(wrong, "A4*2");

        assert_eq!(
            guarded("A1*2", at("B1"), at("B3"), wrong),
            Err(Refused::Changed {
                was: Some("RC[-1]*2".to_owned()),
                now: Some("R[1]C[-1]*2".to_owned()),
            })
        );
    }

    #[test]
    fn a_text_that_cannot_be_read_through_is_refused_as_unreadable() {
        assert_eq!(
            shifted("\"unterminated", at("B1"), at("B2")),
            Err(Refused::Unreadable)
        );
    }

    #[test]
    fn a_data_table_has_no_form_because_its_formula_is_not_in_its_text() {
        let table = formula(FormulaRole::DataTable, "", None);
        assert_eq!(Forms::default().of(&table, at("B2")), None);
    }
}
