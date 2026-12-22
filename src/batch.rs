//! The batch and the report: what a caller asks a package to become, and
//! what came of asking.
//!
//! A batch is a list of operations over one package. It is validated whole
//! before a byte is spliced and applied whole afterwards, so a failure on any
//! operation leaves the package as it was. Nothing here reaches the disk until
//! every operation has answered with the edits it wants. Each is asked in
//! turn, so the failure a caller is told about is the first operation's that
//! has one, whatever kind of failure the ones after it would have had.
//!
//! An operation is handed the package and answers with [`PartEdit`]s, named
//! by part: a splice of a part's bytes, a sweep of its cells, the creation of
//! a part, or its removal. So the batch runs over parts rather than over cells, and an
//! operation that touches a part holding no cell at all, or none the package
//! holds yet, is a kind of operation rather than an impossibility. An
//! operation owns its own reading, and the package memoises the text of a
//! part it has read, so two operations landing on one part read it once
//! between them (ADR-0005). A worksheet part the batch writes into is the
//! exception: it is walked once, before any operation reads it, and what the
//! operations read is only the rows they write into, kept as the walk passed
//! them; the part is then written by copying it through with their edits
//! applied, so no write holds a sheet whole (ADR-0012, [`two_passes`]). A
//! batch is therefore decided whole, by [`decide`], before anything is
//! written, by [`Decided::write`].
//!
//! An operation carries what a caller gave and nothing derived from it: a
//! target, and a value as the text it was written as under the write type it
//! names. Reading that text into the value it becomes is done here, with the
//! workbook open, so a batch is a document a caller can write as readily as
//! the command line can build one.
//!
//! Two operations write a cell, `set` and `clear`, and each may write many: a
//! `clear` the cells of a _range_ ([`range`]), and a `set` a _block_, values
//! from a CSV file over the range at its target ([`block`]), or one formula
//! over a range, stored as one shared formula ([`formula_over`]). A cell the sheet does not
//! hold is put there by a `set`, and the row it sits in with it, because a
//! template carries an element only for the cells something is already in; a
//! `clear` puts nothing in, because an absent cell already holds nothing. A
//! cell holding a formula is [`refused`](crate::error::ErrorCode::Refused)
//! unless the caller says it may be replaced, so a mis-addressed write cannot
//! quietly destroy a template's formula. The rest write no cell at all:
//! `calc` sets a flag on the workbook, and `props.set` and `props.unset`
//! write the properties a package carries about itself.
//!
//! A few things a batch does have no per-operation answer, because one
//! snapshot is what every operation sees: whether an emptied calc chain still
//! belongs in the package, and how many properties are being added and which
//! identifiers they take. Those are settled once, for the part, after the
//! operations' edits are merged and before anything is written, and so is how
//! many cells a row being put into a sheet holds. Each is a settlement over
//! [`crate::wanted::Wanted`], which is what the batch wants written
//! and who asked for it; the three there are are listed in [`settlements`],
//! and what the whole of it comes to is worked out there too.
//!
//! A batch that would change nothing writes nothing. The container is rebuilt
//! rather than copied byte for byte (ADR-0001), so rebuilding a package whose
//! parts all still say what they said would change the file without changing
//! what it holds. Leaving it alone is what makes re-running a hydration safe.
//!
//! A batch is run in three phases, opening the package, deciding the batch
//! and writing the result, and each says on the [`Progress`] it is given how
//! far it has got and how long it took (#169). Deciding says so between one
//! operation and the next and before each settlement, and writing as each
//! part with edits is written, so a stretch inside one of those, or opening
//! the package, says nothing until it ends.

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use roxmltree::Node;
use serde::{Deserialize, Serialize};

use crate::atomic;
use crate::calc_chain::{self, Taken, Unchained};
use crate::calculation;
use crate::date;
use crate::declared;
use crate::error::{Error, Result};
use crate::package::{Content, FromBytes, FromFile, Package};
use crate::progress::Phase;
pub use crate::progress::Progress;
use crate::properties;
use crate::r1c1;
use crate::reference::{Address, Area};
use crate::relationships::{PACKAGE_ROOT, Relationships, SHARED_STRINGS, part_or_conventional};
use crate::splice::{self, Splice};
use crate::strings;
use crate::sweep::{Census, Rule, Sweep};
use crate::target::{Resolution, resolve};
use crate::two_passes::{self, Emptying, Keep, Skeleton, Spliced};
use crate::unused_strings;
use crate::walk::{self, Reading, Walked};
use crate::wanted::{Applied, Settlement, Wanted};
use crate::workbook::{DateSystem, SheetKind, Workbook};
use crate::worksheet::{
    self, FormulaRole, Located, Members, NamedCells, NewCell, Worksheet, Written, formula_of,
    value_splices,
};
use sheets::{Parsed, Sheets, Texts};

pub use block::Block;
pub use promotion::Promoted;
pub use range::Cleared;

mod block;
mod formula_over;
mod group_write;
mod promotion;
mod range;
mod sheets;

/// One thing to do to a package.
///
/// An operation is named by what it does, and carries what the caller gave and
/// nothing derived from it: a target, and a value as the text it was spelled
/// with under the [`WriteType`] it says that text is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    /// Write a value into the cell a target names, or a _block_ of them
    /// from a CSV file into the range whose top-left cell it names, or one
    /// formula over a range. Exactly one of `value` and `csv` is given, and
    /// exactly one of `target` and `range`.
    Set {
        /// The cell, by address or by defined name; a block's top-left cell.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        /// The range a formula is written over, by address alone, as a range
        /// clear names one: `Sheet!D3:D502`, or one cell. Only a formula is
        /// written over a range, as one shared formula ([`formula_over`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<String>,
        /// The range the shared formula mastered at the target carries, as
        /// its `ref` spells it, `E2:E5`: given, a formula at the master is
        /// a _group write_, giving every member of its group the new text
        /// and keeping the group ([`group_write`]). The caller names the
        /// range because the write reaches cells the target does not
        /// (ADR-0001).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        /// What the value is to become in the cell.
        #[serde(rename = "type")]
        write_type: WriteType,
        /// The value, exactly as the caller spelled it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        /// The path of the CSV file a block is read from, as the caller
        /// spelled it, read from the current directory where it is relative,
        /// as every path xlsplice is given is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        csv: Option<PathBuf>,
        /// Whether the caller says a formula in the cell may be replaced.
        /// Without it a cell holding one is refused, so that a mis-addressed
        /// write cannot silently destroy it; a shared formula's master is
        /// refused even with it while another cell carries its group,
        /// because overwriting one orphans its children, unless `group`
        /// makes the write a group write or `promote` a promotion.
        #[serde(default)]
        replace_formula: bool,
        /// Whether a write to a shared formula's master hands its group to
        /// the first member no operation of the batch names, a _promotion_
        /// ([`promotion`]), rather than being refused for orphaning it.
        /// Only a single cell's write, licensed by `replace_formula`,
        /// promotes.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        promote: bool,
    },
    /// Empty the cell a target names, or every cell of a range, keeping each
    /// element and its style. Exactly one of the two is given.
    Clear {
        /// The cell, by address or by defined name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        /// The range, by address alone: `Sheet!A1:B2`, or one cell. What it
        /// does is the single-cell clear of every cell in it (ADR-0011).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<String>,
        /// Whether the caller says a formula in the cell may be replaced.
        #[serde(default)]
        replace_formula: bool,
    },
    /// Say whether the workbook recalculates fully when it is opened. The
    /// first operation that names no cell.
    Calc {
        /// What the flag is to say. Setting it to what it already says
        /// changes nothing and writes nothing.
        full_calc_on_load: bool,
    },
    /// Give a custom document property a value, adding it where the package
    /// has none of that name.
    #[serde(rename = "props.set")]
    PropsSet {
        /// The property, by the name the package spells it with. Matched
        /// exactly: two names differing in case are two properties.
        name: String,
        /// What the value is to become.
        #[serde(rename = "type")]
        write_type: WriteType,
        /// The value, exactly as the caller spelled it.
        value: String,
    },
    /// Take a custom document property out.
    #[serde(rename = "props.unset")]
    PropsUnset {
        /// The property, by the name the package spells it with.
        name: String,
    },
    /// Blank every unused string: empty each shared string no cell refers
    /// to, as the package stands after the rest of the batch, in place.
    #[serde(rename = "strings.blank")]
    StringsBlank,
}

/// What an operation does, without what it does it to.
///
/// An [`Operation`] carries a target and a value; this is the half of it that
/// is only a name, which is what a report prints, what a failure says it was
/// doing, and what a batch naming a kind this build does not know is offered
/// instead. [`Kind::ALL`] is the list, and [`Kind::as_str`] the spelling, so
/// neither is written out beside the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Write a value into a cell.
    Set,
    /// Empty a cell.
    Clear,
    /// Say whether the workbook recalculates fully on load.
    Calc,
    /// Give a custom document property a value.
    PropsSet,
    /// Take a custom document property out.
    PropsUnset,
    /// Blank every unused string.
    StringsBlank,
}

impl Kind {
    /// Every operation kind, in the order a caller is offered them.
    ///
    /// A batch naming a kind that is not here is refused with this list, so a
    /// caller writing one against a later version and running it against this
    /// one is told what this one knows.
    pub const ALL: [Kind; 6] = [
        Kind::Set,
        Kind::Clear,
        Kind::Calc,
        Kind::PropsSet,
        Kind::PropsUnset,
        Kind::StringsBlank,
    ];

    /// The kind as a batch spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Set => "set",
            Kind::Clear => "clear",
            Kind::Calc => "calc",
            Kind::PropsSet => "props.set",
            Kind::PropsUnset => "props.unset",
            Kind::StringsBlank => "strings.blank",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Operation {
    /// The kind this operation is.
    pub fn kind(&self) -> Kind {
        match self {
            Operation::Set { .. } => Kind::Set,
            Operation::Clear { .. } => Kind::Clear,
            Operation::Calc { .. } => Kind::Calc,
            Operation::PropsSet { .. } => Kind::PropsSet,
            Operation::PropsUnset { .. } => Kind::PropsUnset,
            Operation::StringsBlank => Kind::StringsBlank,
        }
    }

    /// Whether the operation is a _group write_: a `set` naming the range a
    /// shared master carries as its `group` ([`group_write`]).
    fn is_a_group_write(&self) -> bool {
        matches!(self, Operation::Set { group: Some(_), .. })
    }

    /// Whether the operation asks to promote a member of the group whose
    /// master it writes ([`promotion`]).
    fn promotes(&self) -> bool {
        matches!(self, Operation::Set { promote: true, .. })
    }

    /// Whether the operation says a formula in the cell it names may be
    /// replaced.
    fn replaces_a_formula(&self) -> bool {
        match self {
            Operation::Set {
                replace_formula, ..
            }
            | Operation::Clear {
                replace_formula, ..
            } => *replace_formula,
            Operation::Calc { .. }
            | Operation::PropsSet { .. }
            | Operation::PropsUnset { .. }
            | Operation::StringsBlank => false,
        }
    }

    /// What the operation is pointed at, or `None` where it is pointed at
    /// nothing in particular.
    ///
    /// A cell for one that writes a cell, and a property for one that writes
    /// a property; the calculation flag is the workbook's, so it is pointed
    /// at nothing. This is what the report puts in its target column and what
    /// a failure names the operation by, so it is what the caller wrote
    /// rather than anything resolved from it.
    pub fn target(&self) -> Option<&str> {
        match self {
            Operation::Set { target, range, .. } | Operation::Clear { target, range, .. } => {
                target.as_deref().or(range.as_deref())
            }
            Operation::PropsSet { name, .. } | Operation::PropsUnset { name } => Some(name),
            Operation::Calc { .. } | Operation::StringsBlank => None,
        }
    }

    /// How a failure of this operation names it: its place in the batch, and
    /// what it asked of which target.
    ///
    /// A batch may ask of one cell in more than one way, and two operations
    /// may fail for the same reason, so neither the target nor the reason
    /// alone says which operation was wrong. The index is the one the report
    /// counts by, so a caller reading a failure and a caller reading a report
    /// are counting the same way.
    fn within(&self, index: usize) -> String {
        match self.target() {
            Some(target) => format!("operation at index {index} ({} {target})", self.kind()),
            None => format!("operation at index {index} ({})", self.kind()),
        }
    }

    /// The cell this operation names, resolved, or `None` where it names no
    /// cell.
    ///
    /// Answering reads nothing: a target is resolved against the workbook
    /// model and the relationships, which are in hand the moment the package
    /// is opened. So the batch can hold its operations up against each other
    /// before a single part comes out of the container, which is what lets
    /// two operations on one cell be refused rather than spliced.
    pub fn at<R: Read + Seek>(&self, opened: &Opened<R>) -> Result<Option<Resolution>> {
        match self {
            Operation::Set {
                target,
                range,
                group,
                write_type,
                value,
                csv,
                promote,
                ..
            } => {
                if *promote {
                    promotion::asked(range, group, csv)?;
                }
                if group.is_some() {
                    group_write::asked(*write_type, range)?;
                }
                block::asked_once(*write_type, value, csv)?;
                formula_over::resolved(opened, *write_type, target, range).map(Some)
            }
            Operation::Clear { target, range, .. } => range::resolved(opened, target, range),
            Operation::Calc { .. }
            | Operation::PropsSet { .. }
            | Operation::PropsUnset { .. }
            | Operation::StringsBlank => Ok(None),
        }
    }

    /// The range this operation covers, where it is a range clear, a block
    /// or a formula written over a range, worked out before any part is
    /// read; for a group write, the range it names as its group, where that
    /// is one; `None` for any other.
    ///
    /// `at` is what the operation answered to [`Operation::at`]. A block's
    /// range is as wide as its file's widest row and as tall as its rows, so
    /// the file is read here, once, for its shape, and every field is read
    /// under the write type, so that a field the type cannot read is refused
    /// before anything else is (see [`block::shaped`]).
    fn area(&self, at: Option<&Resolution>, dates: DateSystem) -> Result<Option<Area>> {
        match (self, at) {
            (
                Operation::Clear {
                    range: Some(range), ..
                }
                | Operation::Set {
                    range: Some(range), ..
                },
                _,
            ) => range::parsed(range).map(|(_, area)| Some(area)),
            (
                Operation::Set {
                    group: Some(group), ..
                },
                _,
            ) => Ok(group_write::area(group)),
            (
                Operation::Set {
                    csv: Some(csv),
                    write_type,
                    ..
                },
                Some(at),
            ) => block::shaped(&block::fields(csv, *write_type, dates), at).map(Some),
            _ => Ok(None),
        }
    }

    /// The edits this operation wants made, named by the part each lands in.
    ///
    /// `at` is what the operation answered to [`Operation::at`], handed back
    /// so that the cell the batch checked is the cell the operation acts on.
    /// The operation reads whatever parts it needs out of `opened`, which
    /// memoises them, and answers without changing anything: a batch is
    /// applied only once every operation has answered.
    ///
    /// `area` is the range a range clear or a block covers, as the batch
    /// worked it out before any part was read, and `None` for any other.
    ///
    /// `others` is what the batch's other operations name, which a group
    /// write asks of before it gives a member new text.
    pub(crate) fn edits<R: Read + Seek>(
        &self,
        at: Option<Resolution>,
        area: Option<Area>,
        others: Others,
        sheets: &Sheets,
        opened: &mut Opened<R>,
    ) -> Result<Asked> {
        match self {
            Operation::Calc { full_calc_on_load } => calculated(*full_calc_on_load, opened),
            Operation::Set {
                group: Some(group),
                value: Some(text),
                replace_formula,
                ..
            } => group_write::written(text, group, at, area, *replace_formula, others, opened),
            Operation::Set {
                range: Some(_),
                value: Some(text),
                replace_formula,
                ..
            } => formula_over::written(text, at, area, *replace_formula, opened),
            Operation::Set {
                write_type,
                csv: Some(csv),
                replace_formula,
                ..
            } => {
                let fields = block::fields(csv, *write_type, opened.dates());
                block::written(fields, at, area, *replace_formula, opened)
            }
            Operation::Clear {
                range: Some(range),
                replace_formula,
                ..
            } => range::cleared(range, at, *replace_formula, opened),
            Operation::Set { .. } | Operation::Clear { .. } => {
                self.written_into(at, others, sheets, opened)
            }
            Operation::PropsSet { name, .. } => {
                // The value is read here, so that a value that is not one
                // fails against the operation that gave it even though it is
                // the batch that adds a property the part does not hold.
                let value = self.property_value()?;
                property_written(name, &value, opened)
            }
            Operation::PropsUnset { name } => property_withdrawn(name, opened),
            // What is unused is a question about the package as the whole
            // batch leaves it, so the batch answers it; see
            // [`unused_strings::blank_the_unused_strings`].
            Operation::StringsBlank => Ok(nothing_asked()),
        }
    }

    /// What this operation puts on the property it names, read the way it
    /// says to.
    ///
    /// A property holds a moment rather than a serial, so a date here is not
    /// the number a cell would hold and the workbook's date system has no say
    /// in it.
    fn property_value(&self) -> Result<properties::Value> {
        let Operation::PropsSet {
            write_type, value, ..
        } = self
        else {
            return Err(Error::internal(
                "only props.set has a property value to read".to_owned(),
            ));
        };
        match write_type {
            WriteType::Text => Ok(properties::Value::Text(value.clone())),
            WriteType::Auto => Err(Error::usage(
                "write type auto is for a block of cells alone; a property takes number, \
                 text, bool or date."
                    .to_owned(),
            )),
            WriteType::Number => match read_number(value)? {
                Written::Number(number) => Ok(properties::Value::number(number)),
                other => Err(Error::internal(format!("a number was read as {other:?}"))),
            },
            WriteType::Bool => match read_boolean(value)? {
                Written::Bool(yes) => Ok(properties::Value::Bool(yes)),
                other => Err(Error::internal(format!("a boolean was read as {other:?}"))),
            },
            WriteType::Date => date::utc(value).map(properties::Value::Moment),
            WriteType::Formula => Err(Error::usage(
                "write type formula is for a cell alone; a property takes number, text, bool \
                 or date."
                    .to_owned(),
            )),
        }
    }

    /// The edits that put this operation's value into the cell `at`, and take
    /// a formula it replaced out of the calc chain.
    ///
    /// Where it promotes, `others` is asked which cells the batch names.
    fn written_into<R: Read + Seek>(
        &self,
        at: Option<Resolution>,
        others: Others,
        sheets: &Sheets,
        opened: &mut Opened<R>,
    ) -> Result<Asked> {
        match at {
            Some(at) => {
                let written = self.written(opened.dates(), &at.address)?;
                let licensed = self.replaces_a_formula();
                let promoting = self.promotes().then(|| others.named.in_part(&at.part));
                let sheet = sheets.sheet(&at.part, opened)?;
                let wrote = splices_of(sheet, &at, &written, licensed, promoting)
                    .map_err(|err| err.within(&at.part))?;
                let mut parts = vec![(at.part.clone(), PartEdit::Splice(wrote.splices))];
                if wrote.replaced {
                    let taken = Taken::Cell(at.address.cell);
                    parts.extend(uncalculated(opened, &at.address.sheet, taken)?);
                }
                Ok(Asked {
                    parts,
                    at: Some(at),
                    insertions: wrote.insertions,
                    cleared: None,
                    block: None,
                    promoted: wrote.promoted,
                })
            }
            None => Err(Error::internal(format!(
                "a {} names a cell, and this one was handed none",
                self.kind()
            ))),
        }
    }

    /// What this operation puts in the cell `address`, read the way it says
    /// to.
    ///
    /// `dates` is the workbook's, because a date is a number only once the
    /// workbook's date system has had its say, and clearing a cell puts
    /// nothing in it. A formula is read against the cell it goes in, so that
    /// a refusal of its text can name the cell.
    fn written(&self, dates: DateSystem, address: &Address) -> Result<Written> {
        match self {
            Operation::Set {
                write_type: WriteType::Formula,
                value: Some(value),
                ..
            } => read_formula(value, address),
            Operation::Set {
                write_type,
                value: Some(value),
                ..
            } => write_type.read(value, dates),
            Operation::Clear { .. } => Ok(Written::Nothing),
            // Only a cell-writing operation asks what it writes into a cell.
            other => Err(Error::internal(format!(
                "a {} was asked what it writes into a cell, and it writes into none",
                other.kind()
            ))),
        }
    }
}

/// What a write says a value is to become in the cell.
///
/// Not a stored type, which is how the cell then spells it: a write type of
/// `text` is stored as an inline string, and one of `number` declares no type
/// at all. `date` joins these once there is a workbook date system to read one
/// against, which is the reason this lives here and not on the command line.
/// `auto` is for a block alone, whose fields are not all of one type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteType {
    /// A finite decimal number, stored without a type attribute.
    Number,
    /// Text, stored in the cell as an inline string.
    Text,
    /// `true` or `false`, or `1` or `0`, stored as a boolean cell.
    Bool,
    /// An ISO 8601 date or datetime, or a serial, stored as the serial the
    /// workbook's date system gives it.
    Date,
    /// A number where the text reads as one under `number`'s rule, and text
    /// otherwise; never a boolean or a date. Only a block takes it, since a
    /// caller writing one value knows what it is.
    Auto,
    /// A formula's text without its leading `=`, stored as the cell's
    /// formula with no value. Not a property's type, nor a block's.
    Formula,
}

impl WriteType {
    /// Every write type, in the order a caller is offered them.
    pub const ALL: [WriteType; 6] = [
        WriteType::Number,
        WriteType::Text,
        WriteType::Bool,
        WriteType::Date,
        WriteType::Auto,
        WriteType::Formula,
    ];

    /// The type as a caller spells it, in a batch and after `--type`.
    pub fn as_str(self) -> &'static str {
        match self {
            WriteType::Number => "number",
            WriteType::Text => "text",
            WriteType::Bool => "bool",
            WriteType::Date => "date",
            WriteType::Auto => "auto",
            WriteType::Formula => "formula",
        }
    }

    /// The write type `name` spells, or `None` where it spells none of them.
    pub fn named(name: &str) -> Option<Self> {
        WriteType::ALL
            .into_iter()
            .find(|write_type| write_type.as_str() == name)
    }

    /// One line saying what this type asks for, for a caller choosing between
    /// them.
    pub fn description(self) -> &'static str {
        match self {
            WriteType::Number => "A finite decimal number, stored without a type attribute",
            WriteType::Text => "Text, stored in the cell as an inline string",
            WriteType::Bool => "`true` or `false`, or `1` or `0`, stored as a boolean cell",
            WriteType::Date => {
                "An ISO 8601 date or datetime, or a serial, stored as a serial in the \
                 workbook's date system"
            }
            WriteType::Auto => {
                "With --csv alone: a number where a field reads as one, text otherwise"
            }
            WriteType::Formula => {
                "A formula, without its leading =, stored as the cell's formula with no value"
            }
        }
    }

    /// Read `text` the way this type says to, or say why it is not of this
    /// type.
    ///
    /// `dates` is the workbook's date system, which only a date needs: which
    /// number a date is depends on the workbook, and nothing else here does.
    pub fn read(self, text: &str, dates: DateSystem) -> Result<Written> {
        match self {
            WriteType::Number => read_number(text),
            WriteType::Text => Ok(Written::text(text)),
            WriteType::Bool => read_boolean(text),
            WriteType::Date => date::serial(text, dates).map(Written::Number),
            WriteType::Auto => Ok(read_number(text).unwrap_or_else(|_| Written::text(text))),
            // A formula is read against the cell it goes in, or the top-left
            // cell of the range it is written over, by `read_formula`: a
            // block refuses the type before a field is read, and a property
            // refuses it too.
            WriteType::Formula => Err(Error::internal(
                "a formula was read as a field, and only a single cell takes one".to_owned(),
            )),
        }
    }
}

/// Read a formula's text for the cell `address`, or say why it is not one
/// to store.
///
/// The text is the formula as the cell stores it, without a leading `=`, and
/// one given with it is refused rather than taken off, so that one formula
/// has one spelling wherever a caller writes it. Empty text is no formula,
/// and neither is an `=` alone, which is refused as empty rather than told
/// to drop the `=` and give nothing.
/// Beyond that, the one check is that [`r1c1::form`] reads the text to its
/// end, which an unclosed string, quoted sheet name or square bracket stops.
/// The reader pairs no parenthesis, so `SUM(A1` reads to its end and is
/// stored as given, and so is `A1+`: there is no formula engine here to say
/// whether the parentheses balance, whether a function exists, how many
/// arguments it takes, or whether a newer one carries its `_xlfn.` prefix,
/// which is the caller's to give and never added here. Excel stores the
/// prefix in the formula's text: over the corpus on 2026-12-18, 5,310 of
/// 628,533 formulas, in 413 of 1,583 packages, carry it, `XLOOKUP` among
/// them 620 times as `_xlfn.XLOOKUP(`.
pub(super) fn read_formula(text: &str, address: &Address) -> Result<Written> {
    if text.is_empty() || text == "=" {
        return Err(Error::usage(format!(
            "the formula for {address} is empty. Give the formula's text, or use clear to \
             empty the cell."
        )));
    }
    if let Some(stored) = text.strip_prefix('=') {
        return Err(Error::usage(format!(
            "the formula for {address} begins with '=', and a formula is given as the cell \
             stores it, without one: give '{stored}'."
        )));
    }
    if r1c1::form(text, address.cell).is_none() {
        return Err(Error::usage(format!(
            "the formula for {address}, '{text}', cannot be read to its end, so it is not \
             stored. A string, a quoted sheet name or a square bracket left open is the usual \
             cause; nothing else about a formula is checked, not even a parenthesis left open."
        )));
    }
    Ok(Written::Formula(text.to_owned()))
}

/// Read a number.
///
/// Only a finite number is a number: Excel has no cell that holds an infinity
/// or a not-a-number, so asking for one is a usage error rather than something
/// to store.
fn read_number(text: &str) -> Result<Written> {
    text.parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
        .map(Written::Number)
        .ok_or_else(|| {
            Error::usage(format!(
                "'{text}' is not a number; write type number takes a finite \
                 decimal number such as 42, -2.5 or 1e6"
            ))
        })
}

/// Read a boolean, in either the spelling the schema uses or the one Excel
/// shows, and in any case.
fn read_boolean(text: &str) -> Result<Written> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(Written::Bool(true)),
        "false" | "0" => Ok(Written::Bool(false)),
        _ => Err(Error::usage(format!(
            "'{text}' is not a boolean; write type bool takes true or false, \
             or 1 or 0"
        ))),
    }
}

/// One thing to be done to one part.
///
/// A splice is one species of part edit rather than the whole of it: a part
/// may also be swept, created or removed, and an operation that does any of
/// those names a part the way an operation that splices one does. Which
/// parts a package holds is the container's business, so a created part
/// carries bytes alone and nothing about where its entry sits or what stamp
/// it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartEdit {
    /// Replace the bytes of named ranges of the part, and leave every other
    /// byte of it alone.
    Splice(Vec<Splice>),
    /// Apply each sweep's rule to the cells it names as the part streams
    /// past, and the splices besides, which land outside them: what a range
    /// clear asks of its sheet, and what a write taking formulas out asks of
    /// the calc chain, where the part is written in two passes (ADR-0012).
    Sweep {
        sweeps: Vec<Sweep>,
        splices: Vec<Splice>,
    },
    /// Put a part the package does not hold into it, holding these bytes.
    Create(Vec<u8>),
    /// Leave the part out of the package.
    Remove,
}

impl PartEdit {
    /// The two edits as the one edit they come to, or this one given back
    /// where they disagree about what is being done to the part.
    ///
    /// Splices merge, because they are ranges of one text and
    /// [`splice::apply`] is what says whether two of them collide; sweeps
    /// merge with each other and with splices, because the batch refuses two
    /// operations naming one cell before a part is read, so they land in
    /// different places; removals merge, because two operations may both be
    /// done with a part; two creations merge only if they carry the same
    /// bytes. A part is spliced and swept, created or removed, not two of
    /// the three.
    ///
    /// The two are taken rather than borrowed, so that a part many operations
    /// splice grows its one list of splices rather than copying it for each
    /// (#168).
    pub(crate) fn and(self, other: PartEdit) -> std::result::Result<PartEdit, PartEdit> {
        match (self, other) {
            (PartEdit::Splice(mut mine), PartEdit::Splice(theirs)) => {
                mine.extend(theirs);
                Ok(PartEdit::Splice(mine))
            }
            (
                mine @ (PartEdit::Splice(_) | PartEdit::Sweep { .. }),
                theirs @ (PartEdit::Splice(_) | PartEdit::Sweep { .. }),
            ) => {
                let (mut sweeps, mut splices) = mine.into_sweeps_and_splices();
                let (their_sweeps, their_splices) = theirs.into_sweeps_and_splices();
                sweeps.extend(their_sweeps);
                splices.extend(their_splices);
                Ok(PartEdit::Sweep { sweeps, splices })
            }
            (PartEdit::Create(mine), PartEdit::Create(theirs)) if mine == theirs => {
                Ok(PartEdit::Create(mine))
            }
            (PartEdit::Remove, PartEdit::Remove) => Ok(PartEdit::Remove),
            (mine, _) => Err(mine),
        }
    }

    /// The sweeps and the splices of an edit that splices or sweeps a part.
    /// A part created or removed has neither, as [`PartEdit::splices`] and
    /// [`PartEdit::sweeps`] answer for one.
    fn into_sweeps_and_splices(self) -> (Vec<Sweep>, Vec<Splice>) {
        match self {
            PartEdit::Splice(splices) => (Vec::new(), splices),
            PartEdit::Sweep { sweeps, splices } => (sweeps, splices),
            PartEdit::Create(_) | PartEdit::Remove => (Vec::new(), Vec::new()),
        }
    }

    /// The splices this edit is, or none at all where it is another kind of
    /// edit. A part created or removed is not spliced, so it has none.
    pub(crate) fn splices(&self) -> &[Splice] {
        match self {
            PartEdit::Splice(splices) | PartEdit::Sweep { splices, .. } => splices,
            PartEdit::Create(_) | PartEdit::Remove => &[],
        }
    }

    /// The sweeps this edit is, or none at all where it is another kind of
    /// edit.
    pub(crate) fn sweeps(&self) -> &[Sweep] {
        match self {
            PartEdit::Sweep { sweeps, .. } => sweeps,
            PartEdit::Splice(_) | PartEdit::Create(_) | PartEdit::Remove => &[],
        }
    }

    /// Whether this edit changes a byte of the part whose text, or whose
    /// skeleton's, is `xml`: a splice landing on other bytes than are there,
    /// or a sweep of cells the first pass found it changes or puts cells in.
    /// A sweep of the calc chain is not counted here; the clear that took
    /// the formulas out changed their cells.
    pub(crate) fn changes(&self, xml: &str) -> bool {
        self.splices().iter().any(|splice| splice.changes(xml))
            || self
                .sweeps()
                .iter()
                .any(|sweep| matches!(sweep, Sweep::Cells(cells) if cells.counted.changes()))
    }
}

/// What one operation asked of the package: its part edits, and where it
/// landed.
///
/// The edits are named by part, and there may be none: an operation that
/// finds the package already saying what it was asked for asks for nothing.
/// A cell operation also answers with the cell it resolved to, for the
/// report; an operation naming no cell answers with none, and the batch
/// resolves nothing on its behalf.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    /// The cell the operation named, or `None` where it named none.
    pub at: Option<Resolution>,
    /// What each part is to have done to it, named by part path.
    pub parts: Vec<(String, PartEdit)>,
    /// The cells this operation puts into the sheet that the sheet does not
    /// hold, where it does that, into their rows or into rows put in with
    /// them; the part is the one [`Asked::at`] names. A single cell's write
    /// puts in one at most; a _block_ on a part the tree reads puts in every
    /// cell it gives a value that the part does not hold.
    ///
    /// The operation answers with the cells rather than with splices, because
    /// what goes into one element is a question about the part: two
    /// operations writing cells of one absent row cannot see each other over
    /// one snapshot, and two putting cells into one row written self-closing,
    /// or rows into sheet data written so, would each open it. So the batch
    /// puts in what goes into each element once ([`put_the_insertions_in`]).
    pub insertions: Vec<NewCell>,
    /// What a range clear or a formula written over a range came to, for
    /// its report; `None` for every other operation, which reports no
    /// counts, or reports a block's.
    pub cleared: Option<Cleared>,
    /// What a block came to, for its report; `None` for every other
    /// operation.
    pub block: Option<Block>,
    /// What a write asking to promote came to, for its report; `None` for
    /// every other operation.
    pub promoted: Option<Promoted>,
}

/// A package open for writing, with the models an operation reads it through.
///
/// This is what an operation is handed, and it is the whole of what an
/// operation may do to a package: resolve a target, ask whether a part is
/// there, and read one. Rebuilding the container is no part of it, which is
/// why the batch alone reaches that, through [`Opened::land`].
///
/// The workbook and its relationships are read once, when the package is
/// opened, because every target goes through them; every other part is read
/// by the operation that wants it, and memoised by the package, so the second
/// operation to want a part pays nothing for it (ADR-0005). A worksheet part
/// the batch writes into is memoised as its skeleton, the rows the batch
/// writes into, rather than whole (ADR-0012).
pub struct Opened<R> {
    package: Package<R>,
    workbook: Workbook,
    rels: Relationships,
    /// The worksheet parts a batch writes into, by path, and how far the
    /// first of ADR-0012's two passes over each has got. A part named here
    /// is read through its skeleton, the rows the batch writes into; one not
    /// named, or the walker hands back, is read whole.
    sheets: BTreeMap<String, Sheet>,
    /// Whether the batch is written in two passes, so that the calc chain is
    /// swept as it streams rather than read whole.
    two_passes: bool,
    /// What streaming the calc chain with the entries a batch takes out of
    /// it came to, once it has been streamed.
    unchained: Option<(Vec<(u32, Taken)>, Unchained)>,
    /// The highest shared group handed to a formula written over a range,
    /// by the worksheet part it is written into.
    groups: BTreeMap<String, u32>,
}

/// One worksheet part a batch writes into, on its way through the first pass.
enum Sheet {
    /// Not yet walked: the rows to keep when it is.
    ToWalk(Keep),
    /// Walked, and kept as its skeleton.
    Walked(Skeleton),
    /// Read whole, by the tree.
    Tree,
}

impl Opened<FromFile> {
    /// Open the package at `path` and read the two parts every target is
    /// resolved through.
    pub fn open(path: &Path) -> Result<Self> {
        Opened::over(Package::open(path)?)
    }
}

impl Opened<FromBytes> {
    /// Open a package whose bytes are already in hand.
    ///
    /// The operations see the same package they would have seen had those
    /// bytes been a file: what an open package is over is no part of what an
    /// operation may do to it.
    pub fn of(bytes: Vec<u8>) -> Result<Self> {
        Opened::over(Package::of(bytes)?)
    }
}

impl<R: Read + Seek> Opened<R> {
    /// Read the two parts every target is resolved through, whatever the
    /// package is over.
    fn over(mut package: Package<R>) -> Result<Self> {
        let workbook = Workbook::read(&mut package)?;
        let rels = Relationships::read(&mut package, workbook.part())?;
        Ok(Opened {
            package,
            workbook,
            rels,
            sheets: BTreeMap::new(),
            two_passes: false,
            unchained: None,
            groups: BTreeMap::new(),
        })
    }

    /// Say which worksheet parts `operations` write into, and which of
    /// their rows, so that each is read by the first of ADR-0012's two
    /// passes. `land_at` is what each operation answered to
    /// [`Operation::at`]. Nothing is read here.
    ///
    /// `areas` is the range each range clear or block covers.
    fn plan(
        &mut self,
        operations: &[Operation],
        land_at: &[Option<Resolution>],
        areas: &[Option<Area>],
        named: &Named,
    ) -> Result<()> {
        self.two_passes = true;
        let dates = self.dates();
        for ((operation, at), area) in operations.iter().zip(land_at).zip(areas) {
            let Some(at) = at else { continue };
            let Sheet::ToWalk(keep) = self
                .sheets
                .entry(at.part.clone())
                .or_insert_with(|| Sheet::ToWalk(Keep::default()))
            else {
                continue;
            };
            let planned = match (operation, area) {
                // The master's row is kept, so that the write reads what the
                // master carries, and its group's range swept.
                (
                    Operation::Set {
                        group: Some(_),
                        value: Some(text),
                        ..
                    },
                    area,
                ) => {
                    keep.cell(at.address.cell.row());
                    match (area, group_write::counted_as(&at.address, text)) {
                        (Some(area), Some(rule)) => keep.range(*area, rule),
                        _ => Ok(()),
                    }
                }
                // The master's row is kept, and the row of the member it
                // promotes once the walk finds it.
                (Operation::Set { promote: true, .. }, _) => {
                    keep.promote(at.address.cell, named.in_part(&at.part));
                    Ok(())
                }
                (Operation::Clear { .. }, Some(area)) => keep.range(*area, Rule::Clear),
                (
                    Operation::Set {
                        csv: Some(csv),
                        write_type,
                        ..
                    },
                    Some(area),
                ) => keep.range(*area, Rule::Block(block::fields(csv, *write_type, dates))),
                (
                    Operation::Set {
                        range: Some(_),
                        value: Some(text),
                        ..
                    },
                    Some(area),
                ) => keep.range(*area, formula_over::counted_as(text, *area)),
                _ => {
                    keep.cell(at.address.cell.row());
                    Ok(())
                }
            };
            planned?;
        }
        Ok(())
    }

    /// The skeleton of `part`, where the batch writes into it and the walker
    /// read it, walking it now if it has not been.
    fn skeleton_of(&mut self, part: &str) -> Option<&Skeleton> {
        if let Some(Sheet::ToWalk(_)) = self.sheets.get(part)
            && let Some(Sheet::ToWalk(keep)) = self.sheets.remove(part)
        {
            let walked = self
                .package
                .streamed(part, |stored| two_passes::skeleton(stored, &keep));
            let sheet = match walked {
                Ok(Some(skeleton)) => Sheet::Walked(skeleton),
                Ok(None) | Err(_) => Sheet::Tree,
            };
            self.sheets.insert(part.to_owned(), sheet);
        }
        self.skeleton(part)
    }

    /// The skeleton of `part`, where the first pass has walked it.
    pub(crate) fn skeleton(&self, part: &str) -> Option<&Skeleton> {
        match self.sheets.get(part) {
            Some(Sheet::Walked(skeleton)) => Some(skeleton),
            _ => None,
        }
    }

    /// What the first pass counted of the range `area` of `part`, walking
    /// the part now if it has not been; `None` where the part is read whole,
    /// by the tree, and the range is counted off it there.
    pub(crate) fn census(&mut self, part: &str, area: Area) -> Option<Census> {
        self.skeleton_of(part)?;
        match self.sheets.get_mut(part) {
            Some(Sheet::Walked(skeleton)) => skeleton.census(area),
            _ => None,
        }
    }

    /// Whether the calc chain is swept as it streams, rather than read whole
    /// and spliced: so in the two passes, and not on the tree.
    pub(crate) fn sweeps_the_chain(&self) -> bool {
        self.two_passes
    }

    /// What taking the entries `taking` names out of the calc chain `part`
    /// comes to, streaming the chain once, however many times it is asked.
    pub(crate) fn unchained(&mut self, part: &str, taking: &[(u32, Taken)]) -> Result<Unchained> {
        if let Some((asked, unchained)) = &self.unchained
            && asked == taking
        {
            return Ok(*unchained);
        }
        let unchained = self
            .package
            .streamed(part, |stored| calc_chain::streamed(stored, taking, None))
            .and_then(|unchained| unchained)
            .map_err(|err| err.within(part))?;
        self.unchained = Some((taking.to_vec(), unchained));
        Ok(unchained)
    }

    /// The shared group a formula written over a range in `part` is stored
    /// under: one above `highest`, the highest any cell of the part carries,
    /// and above every group this batch has already handed to such a
    /// formula in the part, so that two of them in one batch never share
    /// one. Where there is no group above them, the group in the way, and
    /// whether this batch handed it out rather than the part holding it.
    pub(crate) fn group_above(
        &mut self,
        part: &str,
        highest: Option<u32>,
    ) -> std::result::Result<u32, (u32, bool)> {
        let handed = self.groups.get(part).copied();
        let group = match highest.max(handed) {
            Some(top) => top
                .checked_add(1)
                .ok_or((top, handed.is_some_and(|handed| Some(handed) > highest)))?,
            None => 0,
        };
        self.groups.insert(part.to_owned(), group);
        Ok(group)
    }

    /// The cell and part a target names.
    pub fn resolve(&self, target: &str) -> Result<Resolution> {
        resolve(&self.package, &self.rels, &self.workbook, target)
    }

    /// Read the part at `path` — once, however many operations ask for it —
    /// and answer what `of` makes of its text, with every failure raised
    /// through it attributed to the part.
    ///
    /// The only way into a part's bytes from the write path, so that naming
    /// the part is not something an operation or a settlement can forget. A
    /// part module answers about its own part's contents — "the root element
    /// is `<x>`, not `<worksheet>`", "a row is numbered 'q'" — and cannot say
    /// which part of the package that was, because a part's text does not
    /// carry its path. Saying so used to be the caller's duty at every site
    /// that read one here, eighteen of them. It is this one's now: the path
    /// is in hand because the read is.
    ///
    /// The read verbs still reach [`Package::read_part_text`] themselves and
    /// still attribute by hand — `props`, `calc` and `get` each read one part
    /// and have nothing to forget between them. This is the door for a batch,
    /// which reads many.
    ///
    /// A worksheet part the batch writes into is handed over as its skeleton
    /// (see [`two_passes`]): the rows the batch writes into, and the
    /// envelope, read as a part of their own. Where the walker hands the
    /// part back, it is the whole part.
    pub fn read_part<T>(&mut self, path: &str, of: impl FnOnce(&str) -> Result<T>) -> Result<T> {
        self.read_sheet(path, |text, _| of(text))
    }

    /// Read the part at `path` as [`Opened::read_part`] does, and hand `of`
    /// its text and which shared groups more than one cell of the whole part
    /// carries. Where the text is a skeleton, that is what the first pass
    /// counted, since a skeleton leaves rows out and its text cannot say.
    /// Where the text is the whole part, it is `None`, and the text can.
    pub(crate) fn read_sheet<T>(
        &mut self,
        path: &str,
        of: impl FnOnce(&str, Option<&Members>) -> Result<T>,
    ) -> Result<T> {
        let (text, members) = match self.skeleton_of(path) {
            Some(skeleton) => (skeleton.text(), Some(skeleton.members())),
            None => (self.package.read_part_text(path)?, None),
        };
        of(text, members).map_err(|err| err.within(path))
    }

    /// Whether the package holds a part at `part`.
    pub fn has_part(&self, part: &str) -> bool {
        self.package.has_part(part)
    }

    /// Which day the workbook counts its date serials from.
    pub fn dates(&self) -> DateSystem {
        self.workbook.dates()
    }

    /// The calc chain part, where the package holds one. The relationship
    /// names it, falling back to where Excel puts it, as every other part
    /// xlsplice follows by type does.
    pub fn calc_chain(&self) -> Option<String> {
        part_or_conventional(
            &self.package,
            self.rels.part_of_kind(calc_chain::CALC_CHAIN),
            calc_chain::CONVENTIONAL_PART,
        )
    }

    /// The workbook part, which owns the relationships every part under
    /// `xl/` is reached by.
    pub fn workbook_part(&self) -> &str {
        self.workbook.part()
    }

    /// Where the package's custom document properties are, and whether it
    /// holds them at all.
    ///
    /// A package with none still answers with a path: it is where the part
    /// would go, which is what a batch adding a property needs to know.
    pub fn properties(&mut self) -> Result<(String, bool)> {
        properties::part_of(&mut self.package)
    }

    /// The shared string table, where the package holds one. The
    /// relationship names it, falling back to where Excel puts it, as the
    /// calc chain does.
    pub fn shared_strings(&self) -> Option<String> {
        part_or_conventional(
            &self.package,
            self.rels.part_of_kind(SHARED_STRINGS),
            strings::CONVENTIONAL_PART,
        )
    }

    /// Every sheet of the workbook, in workbook order, with the kind of part
    /// its relationship says holds it.
    pub fn sheets(&self) -> Vec<(String, SheetKind)> {
        self.workbook
            .sheets()
            .iter()
            .map(|sheet| (sheet.name.clone(), SheetKind::of(sheet, &self.rels)))
            .collect()
    }

    /// The part holding the cells of the worksheet called `sheet`.
    pub fn sheet_part(&self, sheet: &str) -> Result<String> {
        worksheet::part_of_sheet(&self.package, &self.rels, &self.workbook, sheet)
    }

    /// Read each of `parts` with the walker, as the read verbs do, so that a
    /// sheet too large for a tree costs no more to read here than there
    /// (ADR-0010). None of them is memoised.
    pub fn walk<V: Reading>(&mut self, parts: Vec<(String, V)>) -> Result<Vec<V::Out>> {
        walk::read(&mut self.package, parts)
    }

    /// Read `part`, a worksheet part the first pass walked, as the batch
    /// leaves it, `splices` and `sweeps` being what the batch wants of it:
    /// the part as stored with the splices applied as it passes and each
    /// cell a sweep empties read as the sweep leaves it, as the second pass
    /// will write it, read by the walker; or whole by the tree, written as
    /// the second pass writes it, where the walker hands it back. The part is
    /// read again for this, and never held whole but there.
    pub fn walk_as_left<V: Reading>(
        &mut self,
        part: &str,
        splices: &[Splice],
        sweeps: &[Sweep],
        reading: V,
    ) -> Result<V::Out> {
        let ranges = Sweep::ranges(sweeps)?;
        let emptied = ranges
            .iter()
            .filter(|cells| cells.rule.leaves_no_shared_string())
            .map(|cells| cells.area)
            .collect();
        let mut reading = Emptying::new(reading, emptied);
        let planned = match self.skeleton(part) {
            Some(skeleton) => skeleton.planned(splices)?,
            None => {
                return Err(Error::internal(format!(
                    "part '{part}' was not walked by the first pass, so it cannot be read as \
                     the second will write it"
                )));
            }
        };
        let cannot = |err: std::io::Error| {
            Error::internal(format!(
                "{part}: read as the batch leaves it, it is not what the first pass read: {err}"
            ))
        };
        let walked = self.package.streamed(part, |stored| {
            walk::walk(Spliced::new(stored, &planned), &mut reading)
        })?;
        match walked.map_err(cannot)? {
            Walked::Done { envelope, failure } => {
                let envelope = worksheet::parsed(&envelope)?;
                worksheet::worksheet_root(&envelope)?;
                match failure {
                    Some(failure) => Err(failure),
                    None => reading.finish(&envelope),
                }
            }
            Walked::Tree => {
                let text = self.package.streamed(part, |stored| {
                    let mut text = Vec::new();
                    two_passes::swept(Spliced::new(stored, &planned), &ranges, &mut |bytes| {
                        text.extend_from_slice(bytes);
                        Ok(())
                    })
                    .and_then(|()| {
                        String::from_utf8(text).map_err(|err| Error::internal(err.to_string()))
                    })
                })??;
                reading.tree(&worksheet::parsed(&text)?)
            }
        }
        .map_err(|err| err.within(part))
    }

    /// The package itself, for the declarations a part removed has to be
    /// taken out of, and for the table parts a _block_'s guard reads
    /// ([`crate::tables::read`]). Nothing else reaches past this into the
    /// container.
    fn package(&mut self) -> &mut Package<R> {
        &mut self.package
    }

    /// The number the workbook gives the sheet called `sheet`, which is what
    /// the calc chain calls it.
    pub fn sheet_number(&self, sheet: &str) -> Option<u32> {
        self.workbook
            .sheet_named(sheet)
            .and_then(|found| found.sheet_id)
    }

    /// How many parts have been taken out of the container so far.
    pub fn reads(&self) -> usize {
        self.package.reads()
    }

    /// Put the result where it was asked for.
    ///
    /// A batch that changed nothing has nothing to rebuild: in place, the
    /// package already says what was asked for and is left alone; to another
    /// path, its own bytes are copied across, so the result is the input byte
    /// for byte rather than a container rebuilt around the same parts
    /// (ADR-0003). Whether anything was written.
    fn land(
        &mut self,
        path: &Path,
        destination: &Destination,
        content: &BTreeMap<String, Content>,
        writing: &mut Phase,
    ) -> Result<bool> {
        let to = destination.path(path);
        match (content.is_empty(), destination) {
            (true, Destination::InPlace) => Ok(false),
            (true, Destination::Out(_)) => {
                let cannot_copy = |err: std::io::Error| {
                    Error::internal(format!(
                        "cannot read {} back to copy it: {err}. Nothing was written.",
                        path.display()
                    ))
                };
                let mut input = std::fs::File::open(path).map_err(cannot_copy)?;
                atomic::replace_with(to, path, |out| {
                    std::io::copy(&mut input, out)
                        .map(drop)
                        .map_err(cannot_copy)
                })
                .map(|()| true)
            }
            // Written into the temporary file the rename publishes, part by
            // part, rather than built whole first (ADR-0012).
            (false, _) => {
                atomic::replace_with(to, path, |out| self.package.rebuild(content, out, writing))
                    .map(|()| true)
            }
        }
    }
}

/// Everything one invocation asks of one package.
///
/// A batch is one document: a JSON array of operations, which is what the
/// command line builds one of and what `apply` will read. The array is the
/// whole of it, so the batch is transparent to its operations rather than an
/// object wrapping them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Batch {
    /// The operations, in the order they were given.
    pub operations: Vec<Operation>,
}

impl Batch {
    /// A batch of one operation: what the command line builds.
    pub fn of(operation: Operation) -> Self {
        Batch {
            operations: vec![operation],
        }
    }

    /// The batch `json` spells, or why it is not one.
    ///
    /// A document that is not a batch is the caller's mistake rather than the
    /// package's, so it is a usage error. Where the document is JSON but not a
    /// batch, the message carries the operation kinds this build knows: the
    /// likeliest such mistake is a batch written for a kind a later ticket
    /// adds.
    pub fn parse(json: &str) -> Result<Self> {
        serde_json::from_str(json).map_err(|err| {
            let known = match err.classify() {
                serde_json::error::Category::Data => {
                    format!(
                        " The operation kinds are: {}.",
                        Kind::ALL.map(Kind::as_str).join(", ")
                    )
                }
                _ => String::new(),
            };
            Error::usage(format!("cannot read the batch: {err}.{known}"))
        })
    }
}

/// Where the result goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    /// Over the package that was read, through a temporary file and a rename.
    InPlace,
    /// To another path, leaving the input untouched.
    Out(PathBuf),
}

impl From<Option<PathBuf>> for Destination {
    /// What `--out` asks for: a path, or nothing and therefore in place.
    fn from(out: Option<PathBuf>) -> Self {
        match out {
            None => Destination::InPlace,
            Some(path) => Destination::Out(path),
        }
    }
}

impl Destination {
    /// The path written to, given the path read from.
    pub fn path<'a>(&'a self, input: &'a Path) -> &'a Path {
        match self {
            Destination::InPlace => input,
            Destination::Out(path) => path,
        }
    }
}

/// What one operation did.
#[derive(Debug, Clone, PartialEq)]
pub struct OperationReport {
    /// The target exactly as it was given, or `None` for an operation that
    /// names none.
    pub target: Option<String>,
    /// The defined name it went through, or `None` for an address.
    pub name: Option<String>,
    /// The cell it resolved to, in the package's own spelling, or `None` for
    /// an operation that names no cell.
    pub address: Option<Address>,
    /// Whether it changed a byte. A write of the value already there did not.
    pub changed: bool,
    /// What a range clear or a formula written over a range came to: the
    /// range, top-left first, how many cells it emptied or wrote, and how
    /// many formulas it took out or replaced. `None` for every other
    /// operation.
    pub cleared: Option<Cleared>,
    /// What a block came to: the range, top-left first, and its counts.
    /// `None` for every other operation.
    pub block: Option<Block>,
    /// How many unused strings it blanked, or `None` for an operation that
    /// blanks none by its nature.
    pub strings: Option<usize>,
    /// What a write asking to promote came to; `None` for every other
    /// operation.
    pub promoted: Option<Promoted>,
}

/// Which parts of the package a batch left different from the ones it read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parts {
    /// The parts whose bytes differ, in path order.
    pub changed: Vec<String>,
    /// The parts the batch created, in path order. `set` creates none; the
    /// custom properties operation will.
    pub added: Vec<String>,
    /// The parts the batch removed, in path order. `set` removes none;
    /// replacing the last chained formula will.
    pub removed: Vec<String>,
}

/// What a whole batch did.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// One result per operation, in the order the operations were given.
    pub operations: Vec<OperationReport>,
    /// What became of the package's parts.
    pub parts: Parts,
    /// Where the result was written, or would have been under a dry run.
    pub output: PathBuf,
    /// Whether this was a dry run, which does everything but put the result
    /// anywhere.
    pub dry_run: bool,
}

/// Apply `batch` to the package at `path`, putting the result at
/// `destination`.
///
/// Every operation answers with its edits before any of them is applied, and
/// the write itself is one atomic landing of the whole container, so a failure
/// anywhere leaves both the input and the destination as they were. It is
/// [`decide`] and then [`Decided::write`], or, for a dry run, [`decide`]
/// alone.
///
/// Each of its phases says on `progress` how far it has got and how long it
/// took: opening the package and deciding the batch, and then writing the
/// result unless this is a dry run.
pub fn run(
    path: &Path,
    batch: &Batch,
    destination: &Destination,
    dry_run: bool,
    progress: &Progress,
) -> Result<Report> {
    let decided = decide(path, batch, WritePath::TwoPasses, progress)?;
    match dry_run {
        true => Ok(decided.dry_run(destination)),
        false => decided.write(destination, progress),
    }
}

/// How a batch reads the worksheet parts it writes into (ADR-0012).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritePath {
    /// Two passes over the part as the container holds it, neither holding
    /// the part or a tree of it: the first walks it and decides everything, the second copies
    /// it into the rebuilt package with the decided edits applied as the
    /// bytes pass. A part the walker hands back to the tree is read whole
    /// all the same, as a read verb reads one. What every verb writes by.
    TwoPasses,
    /// The whole part as text and a tree of it, for every part, as every
    /// write was made before the two passes. No verb offers it: it is the
    /// reference the tests hold the two passes to, byte for byte.
    Tree,
}

/// A batch with everything decided and nothing written: the first of
/// ADR-0012's two passes, done.
///
/// Every operation has resolved, every guard has run, every settlement has
/// been made and every operation knows whether it changes anything. What is
/// left is putting the result somewhere, which is [`Decided::write`], the
/// second pass, and which decides nothing; or, for a dry run, nowhere.
pub struct Decided {
    opened: Opened<FromFile>,
    path: PathBuf,
    operations: Vec<OperationReport>,
    content: BTreeMap<String, Content>,
    parts: Parts,
}

impl Decided {
    /// What the batch comes to, written to `destination`: the second pass.
    ///
    /// A worksheet part the first pass walked is copied from the package's
    /// container as it is now, with the edits the first pass decided applied
    /// as its bytes pass. A package that is not the one the first pass read
    /// fails as [`internal`](crate::error::ErrorCode::Internal), and nothing
    /// is written.
    ///
    /// It says on `progress` which part it is writing, and how long the
    /// writing took.
    pub fn write(mut self, destination: &Destination, progress: &Progress) -> Result<Report> {
        let mut writing = progress.phase();
        let wrote = self
            .opened
            .land(&self.path, destination, &self.content, &mut writing)?;
        writing.ended(|took| match wrote {
            false => format!("wrote nothing, since no part changed, in {took}"),
            true => format!("wrote {} in {took}", destination.path(&self.path).display()),
        });
        Ok(self.report(destination, false))
    }

    /// What the batch comes to, put nowhere.
    pub fn dry_run(self, destination: &Destination) -> Report {
        self.report(destination, true)
    }

    fn report(self, destination: &Destination, dry_run: bool) -> Report {
        Report {
            output: destination.path(&self.path).to_owned(),
            operations: self.operations,
            parts: self.parts,
            dry_run,
        }
    }
}

/// Decide everything `batch` asks of the package at `path`, reading its
/// worksheet parts by `write_path`, and write nothing.
///
/// It says on `progress` how long opening the package took, and how far
/// deciding the batch has got and how long that took.
pub fn decide(
    path: &Path,
    batch: &Batch,
    write_path: WritePath,
    progress: &Progress,
) -> Result<Decided> {
    let opening = progress.phase();
    let mut opened = Opened::open(path)?;
    opening.ended(|took| format!("opened the package in {took}"));
    let mut deciding = progress.phase();
    let (operations, applied) = decided(&mut opened, batch, write_path, &mut deciding)?;
    deciding.ended(|took| format!("decided {} in {took}", operations_counted(batch)));
    Ok(Decided {
        operations,
        opened,
        path: path.to_owned(),
        content: applied.content,
        parts: applied.parts,
    })
}

/// Everything `batch` asks of the package `opened`, decided: the report on
/// each operation, and what each part is to become.
fn decided<R: Read + Seek>(
    opened: &mut Opened<R>,
    batch: &Batch,
    write_path: WritePath,
    deciding: &mut Phase,
) -> Result<(Vec<OperationReport>, Applied)> {
    // Where every operation lands is settled before any part is read, both
    // because the operations are held up against each other there and because
    // a batch naming a sheet the package does not have is wrong whatever is
    // in its parts.
    let land_at: Vec<Option<Resolution>> = batch
        .operations
        .iter()
        .enumerate()
        .map(|(index, operation)| {
            deciding.reached(|| {
                format!(
                    "deciding: resolving {} of {}",
                    index + 1,
                    operations_counted(batch)
                )
            });
            operation
                .at(opened)
                .map_err(|err| err.within(operation.within(index)))
        })
        .collect::<Result<_>>()?;
    // The range each range clear and each block covers, a block's read off
    // its file, which is read here once for its shape and every field
    // checked, before any part is.
    let areas: Vec<Option<Area>> = batch
        .operations
        .iter()
        .zip(&land_at)
        .enumerate()
        .map(|(index, (operation, at))| {
            operation
                .area(at.as_ref(), opened.dates())
                .map_err(|err| err.within(operation.within(index)))
        })
        .collect::<Result<_>>()?;
    let named = Named::of(&batch.operations, &land_at, &areas);
    range::refuse_a_cell_inside_a_range(&batch.operations, &land_at, &areas)?;
    group_write::refuse_a_range_reaching_in(&batch.operations, &land_at, &areas)?;
    refuse_a_repeated_cell(&land_at)?;
    refuse_a_repeated_property(&batch.operations)?;
    if write_path == WritePath::TwoPasses {
        opened.plan(&batch.operations, &land_at, &areas, &named)?;
    }

    // Every operation is then asked what it wants before anything is done to
    // a part, so a batch that fails on its last operation has changed nothing
    // for its first.
    let texts = Texts::of(&land_at);
    let sheets = Sheets::of(&texts);
    let asked: Vec<Asked> = batch
        .operations
        .iter()
        .zip(land_at.into_iter().zip(areas))
        .enumerate()
        .map(|(index, (operation, (at, area)))| {
            deciding.reached(|| {
                let part = at.as_ref().map(|at| format!(" ({})", at.part));
                format!(
                    "deciding: {} of {}{}",
                    index + 1,
                    operations_counted(batch),
                    part.unwrap_or_default()
                )
            });
            let others = Others {
                named: &named,
                index,
            };
            operation
                .edits(at, area, others, &sheets, opened)
                .map_err(|err| err.within(operation.within(index)))
        })
        .collect::<Result<_>>()?;

    let applied = apply(opened, &batch.operations, &asked, deciding)?;
    Ok((reports(&batch.operations, &asked, &applied), applied))
}

/// How many operations `batch` holds, as a trace says it: `1 operation`,
/// `2 operations`.
fn operations_counted(batch: &Batch) -> String {
    match batch.operations.len() {
        1 => "1 operation".to_owned(),
        count => format!("{count} operations"),
    }
}

/// The cells each operation of a batch names, by its target or its range,
/// worked out before any part is read: the cell a single write or clear
/// names, the range a range clear, a block or a formula written over a range
/// covers, and for a group write its master alone, since the members it
/// reaches are known only once its range is read. What ADR-0004's refusals
/// hold operations up against each other by, and what a group write asks of
/// the rest of the batch (ADR-0014).
pub(crate) struct Named {
    /// For each operation, in batch order, the part it names cells of and the
    /// range they make, or `None` for one naming no cell.
    spans: Vec<Option<(String, Area)>>,
    /// The cells of each part the batch names, gathered once, since every
    /// promotion in the part asks about all of them (#178).
    in_parts: BTreeMap<String, Arc<NamedCells>>,
}

impl Named {
    /// What `operations` name, where `land_at` is what each answered to
    /// [`Operation::at`] and `areas` to [`Operation::area`].
    fn of(
        operations: &[Operation],
        land_at: &[Option<Resolution>],
        areas: &[Option<Area>],
    ) -> Self {
        let spans = operations
            .iter()
            .zip(land_at)
            .zip(areas)
            .map(|((operation, at), area)| {
                let at = at.as_ref()?;
                let area = area.filter(|_| !operation.is_a_group_write());
                Some((
                    at.part.clone(),
                    area.unwrap_or_else(|| Area::from(at.address.cell)),
                ))
            })
            .collect::<Vec<_>>();
        let mut areas: BTreeMap<&str, Vec<Area>> = BTreeMap::new();
        for (part, area) in spans.iter().flatten() {
            areas.entry(part).or_default().push(*area);
        }
        let in_parts = areas
            .into_iter()
            .map(|(part, areas)| (part.to_owned(), Arc::new(NamedCells::of(areas))))
            .collect();
        Named { spans, in_parts }
    }

    /// Every cell the batch names of `part`: what a promotion leaves the
    /// members outside of.
    fn in_part(&self, part: &str) -> Arc<NamedCells> {
        self.in_parts.get(part).cloned().unwrap_or_default()
    }

    /// The operation at `index`'s part and range, or `None` where it names
    /// no cell.
    fn span(&self, index: usize) -> Option<(&str, Area)> {
        self.spans
            .get(index)?
            .as_ref()
            .map(|(part, area)| (part.as_str(), *area))
    }
}

/// What the operations of a batch other than one name: the one is at
/// `index`, and every other is asked about.
#[derive(Clone, Copy)]
pub(crate) struct Others<'a> {
    named: &'a Named,
    index: usize,
}

impl Others<'_> {
    /// Each other operation naming cells of `part`, in batch order, with the
    /// range of them it names.
    fn naming<'p>(&'p self, part: &'p str) -> impl Iterator<Item = (usize, Area)> + 'p {
        (0..self.named.spans.len())
            .filter(|index| *index != self.index)
            .filter_map(move |index| {
                let (named, area) = self.named.span(index)?;
                (named == part).then_some((index, area))
            })
    }
}

/// Refuse a batch that names one cell twice.
///
/// A batch is a set of edits over the package as it was read, not a sequence
/// over a document that changes under it: every operation computes its edits
/// against the same text, and ADR-0002's one-parse rule is what makes that
/// so. Two operations on one cell are therefore not a first write and then a
/// second, but two answers to one question, and xlsplice cannot tell a
/// deliberate overwrite from a mis-addressed one because a `set` asserts
/// nothing about what it expects to find. So the batch is refused whole,
/// before a part is read, and the message names both operations and the cell
/// they agree on (ADR-0004).
///
/// The two are compared on what they resolved to rather than on what they
/// said, so a batch naming one cell by its address and again by a defined
/// name that anchors there is the same contradiction and is refused the same
/// way.
///
/// Each cell is looked up among those named before it, so a batch of many
/// cells is checked in time growing with its size, not its square (#168).
/// The message names the first operation to name the cell again, and the
/// first to have named it.
fn refuse_a_repeated_cell(land_at: &[Option<Resolution>]) -> Result<()> {
    let mut first: HashMap<(&str, &Address), usize> = HashMap::new();
    for (later, one) in land_at.iter().enumerate() {
        let Some(one) = one else { continue };
        match first.entry((one.part.as_str(), &one.address)) {
            Entry::Vacant(vacant) => {
                vacant.insert(later);
            }
            Entry::Occupied(earlier) => {
                let earlier = *earlier.get();
                return Err(Error::usage(format!(
                    "the operations at index {earlier} and {later} both name cell {}; \
                     a batch is applied to the package as it was read, so one cell \
                     cannot be asked two things at once. Give one operation per cell.",
                    one.address
                )));
            }
        }
    }
    Ok(())
}

/// Refuse a batch that names one custom document property twice.
///
/// The rule is the cell rule and the reason is the same one: a batch is a set
/// of edits over the package as it was read, so two operations on one
/// property are not a first write and then a second but two answers to one
/// question (ADR-0004). Setting a property and then unsetting it in one batch
/// is the same contradiction as setting it twice, so both are refused
/// together, on the name rather than on what either meant to do with it.
fn refuse_a_repeated_property(operations: &[Operation]) -> Result<()> {
    let named: Vec<Option<&str>> = operations
        .iter()
        .map(|operation| match operation {
            Operation::PropsSet { name, .. } | Operation::PropsUnset { name } => {
                Some(name.as_str())
            }
            _ => None,
        })
        .collect();
    for (later, one) in named.iter().enumerate() {
        let Some(one) = one else { continue };
        for (earlier, other) in named[..later].iter().enumerate() {
            if other == &Some(*one) {
                return Err(Error::usage(format!(
                    "the operations at index {earlier} and {later} both name the custom \
                     document property '{one}'; a batch is applied to the package as it \
                     was read, so one property cannot be asked two things at once. Give \
                     one operation per property."
                )));
            }
        }
    }
    Ok(())
}

/// One result per operation, in the order the operations were given.
///
/// What an operation resolved to is what it answered with rather than
/// something looked up here: an operation that named no cell reports none,
/// and nothing resolves one on its behalf.
fn reports(operations: &[Operation], asked: &[Asked], applied: &Applied) -> Vec<OperationReport> {
    operations
        .iter()
        .zip(asked)
        .zip(applied.changed.iter().zip(&applied.strings))
        .map(|((operation, edits), (changed, strings))| OperationReport {
            target: operation.target().map(str::to_owned),
            name: edits.at.as_ref().and_then(|at| at.name.clone()),
            address: edits.at.as_ref().map(|at| at.address.clone()),
            changed: *changed,
            cleared: edits.cleared.clone(),
            block: edits.block.clone(),
            strings: *strings,
            promoted: edits.promoted,
        })
        .collect()
}

/// The four answers ADR-0004 settles once for the part, in the order they
/// are run.
///
/// The order is not load-bearing and a test holds them to that: each reads a
/// different corner of the package, and only the first and the last read
/// what the batch already wants. The last reads the worksheets the
/// insertions go into, and a cell put in holds only what a write gives it,
/// none of which refers to a shared string, so what it counts is the same
/// whichever runs first. No other two write to a part another reads. Two
/// that both merge into a declaration part merge into one splice list, which
/// `splice::apply` orders by where the splices land rather than by the order
/// they arrived in. A fourth settlement joins the list; nothing else moves.
fn settlements<R: Read + Seek>() -> [Settlement<R>; 4] {
    [
        withdraw_an_emptied_calc_chain,
        add_the_new_properties,
        put_the_insertions_in,
        unused_strings::blank_the_unused_strings,
    ]
}

/// Work every operation's edits out into what each part is to become.
///
/// What the operations asked for is merged part by part, the batch-level
/// questions are settled over that, and what the whole of it comes to is
/// worked out once. Nothing here knows what any of the three settlements is
/// about: they are answers to questions about parts, and a part is what they
/// are handed.
fn apply<R: Read + Seek>(
    opened: &mut Opened<R>,
    operations: &[Operation],
    asked: &[Asked],
    deciding: &mut Phase,
) -> Result<Applied> {
    let mut wanted = Wanted::of(operations, asked)?;
    for settle in settlements() {
        deciding.reached(|| "deciding: settling the batch".to_owned());
        settle(opened, &mut wanted)?;
    }
    wanted.into_applied(opened)
}

/// A calc chain with no entries left is not a calc chain, so it goes.
///
/// Whether the last entry has gone is a question about the part rather than
/// about any one operation: two operations may each take an entry out, and
/// neither can see the other's, so it is asked once, of the chain as the whole
/// batch leaves it. The part then goes with the relationship that reaches it
/// and its content type, because a package naming a part it does not hold is
/// the sort of inconsistency Excel offers to repair.
fn withdraw_an_emptied_calc_chain<R: Read + Seek>(
    opened: &mut Opened<R>,
    wanted: &mut Wanted,
) -> Result<()> {
    let Some(part) = opened.calc_chain() else {
        return Ok(());
    };
    let left = match wanted.of_part(&part) {
        Some(PartEdit::Splice(splices)) => opened.read_part(&part, |xml| {
            calc_chain::entries_in(&splice::apply(xml, splices)?)
        })?,
        // Swept as it streams, the chain is streamed once to count what is
        // left, and never held (ADR-0012).
        Some(edit @ PartEdit::Sweep { .. }) => {
            let taking = Sweep::entries(edit.sweeps(), edit.splices())?;
            opened.unchained(&part, &taking)?.remaining
        }
        _ => return Ok(()),
    };
    if left > 0 {
        return Ok(());
    }

    let owner = opened.workbook_part().to_owned();
    let declarations = declared::withdrawn(opened.package(), &owner, &part)?;
    wanted.merge_all(declarations, "the emptied calc chain")?;
    wanted.withdraw(part);
    Ok(())
}

/// Add the properties the package does not already hold.
///
/// How many properties are being added is a question about the part rather
/// than about any one operation: each is added after the last one there and
/// takes the next identifier free, and over one snapshot two operations
/// adding one would both add it in the same place and both call it the same
/// thing. So it is asked once, of the part as the whole batch leaves it, the
/// way an emptied calc chain is.
///
/// Where the package has no custom properties part at all, one is written
/// holding them, and its content type and the relationship reaching it go in
/// with it, because a package holding a part it does not declare is the sort
/// of inconsistency Excel offers to repair.
fn add_the_new_properties<R: Read + Seek>(
    opened: &mut Opened<R>,
    wanted: &mut Wanted,
) -> Result<()> {
    let (part, held) = opened.properties()?;
    let mut adding: Vec<(usize, &str, properties::Value)> = Vec::new();
    for (index, operation) in wanted.operations().iter().enumerate() {
        let Operation::PropsSet { name, .. } = operation else {
            continue;
        };
        let there = match held {
            false => false,
            true => opened.read_part(&part, |xml| properties::holds(xml, name))?,
        };
        if !there {
            let value = operation
                .property_value()
                .map_err(|err| err.within(operation.within(index)))?;
            adding.push((index, name, value));
        }
    }
    if adding.is_empty() {
        return Ok(());
    }

    let new: Vec<(&str, &properties::Value)> = adding
        .iter()
        .map(|(_, name, value)| (*name, value))
        .collect();
    let edit = match held {
        true => PartEdit::Splice(opened.read_part(&part, |xml| properties::added(xml, &new))?),
        false => {
            let declarations = declared::declared(
                opened.package(),
                PACKAGE_ROOT,
                &part,
                properties::CONTENT_TYPE,
                properties::CUSTOM_PROPERTIES,
            )?;
            wanted.merge_all(declarations, &format!("the declaration of {part}"))?;
            PartEdit::Create(properties::part_holding(&new))
        }
    };
    wanted.merge(part, edit, "the custom document properties")?;
    for (index, _, _) in adding {
        wanted.credit(index);
    }
    Ok(())
}

/// Put in the cells and rows the sheets do not hold: each row once however
/// many cells go into it, and each element opened once however much goes
/// into it.
///
/// What goes into one element is a question about the part rather than about
/// any one operation. Over one snapshot two operations writing cells of one
/// absent row cannot see each other, and both would put the row in; two
/// putting cells into one row written self-closing would each open it, and
/// so would two putting rows into sheet data written `<sheetData/>`, both
/// shapes common in packages Excel saved (see [`worksheet::cells_put_in`]). So it is asked once, of the batch, the
/// way an emptied calc chain and a package's new properties are, and every
/// cell an operation puts in, into a row the sheet holds or not, is put in
/// here (#127).
///
/// The cells of one row go in in column order and the rows of one sheet data
/// in row order, whatever order the batch named them in, because that is the
/// order they have to read in, and what the same writes made one at a time
/// come to. Each operation that put a cell in is credited with a change,
/// since a cell put in is always one.
fn put_the_insertions_in<R: Read + Seek>(
    opened: &mut Opened<R>,
    wanted: &mut Wanted,
) -> Result<()> {
    let mut by_part: BTreeMap<String, Vec<(usize, NewCell)>> = BTreeMap::new();
    for (index, edits) in wanted.asked().iter().enumerate() {
        let Some(at) = edits.at.as_ref() else {
            continue;
        };
        for cell in &edits.insertions {
            by_part
                .entry(at.part.clone())
                .or_default()
                .push((index, cell.clone()));
        }
    }
    for (part, members) in by_part {
        let cells: Vec<NewCell> = members.iter().map(|(_, cell)| cell.clone()).collect();
        let splices = opened.read_part(&part, |xml| worksheet::cells_put_in(xml, &cells))?;
        wanted.merge(part, PartEdit::Splice(splices), "the insertions")?;
        for (index, _) in members {
            wanted.credit(index);
        }
    }
    Ok(())
}

/// The splices that put `written` into the cell `at` names, in the part
/// `sheet`, and whether a formula was replaced to do it.
///
/// The part was parsed once for the whole batch ([`Sheets`]), and the splices
/// are byte ranges of its text: the same text every other operation on this
/// part is handed, so their ranges all mean the same thing.
///
/// Nothing here says which part it was reading. It is handed one part and
/// answers about it, and its caller puts the part's name in front of whatever
/// this comes back with.
///
/// A cell the part does not hold is answered as one to put there, and the
/// batch puts it in, with the row it would sit in where that is missing too.
/// There is nothing to replace in a cell that was not there, so a formula
/// never is.
///
/// The sheet's `members` is which shared groups more than one cell of the
/// part carries, where its text is a skeleton and cannot say; see
/// [`Opened::read_sheet`].
///
/// `licensed` is whether the operation said a formula may be replaced. A
/// formula that is replaced goes with the value that replaces it, because
/// what goes between the cell's tags is written whole, and its calc chain
/// entry goes with it, which is what the second half of the answer is for.
///
/// `promoting` is, where the operation asks to promote, every cell the batch
/// names in the part, which the member promoted is not among ([`promotion`]).
fn splices_of(
    sheet: &Parsed,
    at: &Resolution,
    written: &Written,
    licensed: bool,
    promoting: Option<Arc<NamedCells>>,
) -> Result<Wrote> {
    let Parsed {
        xml,
        members,
        document,
        arrays,
        rows,
    } = sheet;
    let sheet = Worksheet::indexed(document, rows)?;
    let cell = at.address.cell;
    // A spill cell's element says nothing of the formula it belongs to, so
    // what covers the cell is asked of the sheet's anchors, and asked before
    // anything else: no write lands in the cells of a formula over more than
    // one cell, a cell the part does not hold included.
    if let Some(formula) = arrays.covering(cell) {
        return Err(formula.refusal(&at.address));
    }
    let node = match sheet.locate(cell)? {
        Located::Cell(node) => node,
        Located::InRow(_) | Located::InSheetData(_) if promoting.is_some() => {
            return Err(not_a_master(&at.address, None));
        }
        // Clearing a cell that is not there would put an empty one where
        // there was nothing, which is a change with nothing behind it: an
        // absent cell already holds nothing and already shows the format its
        // row or its column gives it.
        _ if written == &Written::Nothing => return Ok(Wrote::default()),
        // The cell is put in by the batch, into its row or with the row,
        // because what else goes into the same element is a question no one
        // operation can answer: two writing cells of one absent row cannot
        // see each other over one snapshot, and both would put the row in;
        // two writing cells of one row written self-closing would both open
        // it.
        Located::InRow(_) | Located::InSheetData(_) => {
            return Ok(Wrote {
                insertions: vec![NewCell {
                    at: cell,
                    style: sheet.style_of_an_absent_cell(cell)?,
                    written: written.clone(),
                }],
                ..Wrote::default()
            });
        }
        Located::Nowhere => return Err(nowhere_to_put(&at.address)),
    };
    let asked = promoting.is_some();
    let replaced = formula_to_replace(node, at, licensed, asked, || match members {
        Some(members) => Ok(Cow::Borrowed(members)),
        None => Ok(Cow::Owned(sheet.members(promoting)?)),
    })?;
    let mut splices = value_splices(node, xml, written)?;
    let formula_replaced = replaced != Replaced::Nothing;
    let promoted = match replaced {
        Replaced::Master(promoting) => {
            let (moved, promoted) = promotion::promoted(&sheet, xml, at, promoting)?;
            splices.extend(moved);
            promoted
        }
        _ => Promoted::Nothing,
    };
    Ok(Wrote {
        replaced: formula_replaced,
        promoted: asked.then_some(promoted),
        splices,
        insertions: Vec::new(),
    })
}

/// The refusal of a write giving a value to the cell `address` names, in a
/// sheet whose part has no sheet data element: no row to put it in, and
/// nowhere to put one. A single cell's write and a block refuse alike.
pub(crate) fn nowhere_to_put(address: &Address) -> Error {
    Error::not_found(format!(
        "no cell {address} to write to: sheet '{}' has no sheet data element, so it holds \
         no rows and there is nowhere to put one. A worksheet part without one is not a \
         sheet Excel wrote.",
        address.sheet
    ))
}

/// What a write to one cell came to.
#[derive(Debug, Default)]
struct Wrote {
    /// The splices that put the value where it goes.
    splices: Vec<Splice>,
    /// Whether a formula was replaced to make room for it, so that its calc
    /// chain entry goes too.
    replaced: bool,
    /// The cell to go in where the sheet does not hold it, as the one cell
    /// of [`Asked::insertions`]. The batch puts it in; see
    /// [`put_the_insertions_in`].
    insertions: Vec<NewCell>,
    /// What a write asking to promote came to.
    promoted: Option<Promoted>,
}

/// The edit that makes the workbook say whether it recalculates fully on
/// load.
///
/// The flag is the workbook part's, so this is the one operation that names
/// its part rather than being handed it, and the one that reads no cell.
fn calculated<R: Read + Seek>(full_calc_on_load: bool, opened: &mut Opened<R>) -> Result<Asked> {
    let part = opened.workbook_part().to_owned();
    let splices = opened.read_part(&part, |xml| {
        calculation::set_full_calc_on_load(xml, full_calc_on_load)
    })?;
    Ok(Asked {
        at: None,
        parts: vec![(part, PartEdit::Splice(splices))],
        insertions: Vec::new(),
        cleared: None,
        block: None,
        promoted: None,
    })
}

/// The edit that writes `value` onto the property `name`.
///
/// A property the part already holds is written over where it stands, which
/// keeps its identifier and moves nothing else. One the part does not hold is
/// added by the batch instead — see [`add_the_new_properties`] — so this asks
/// for nothing and the batch marks the operation as having changed something.
fn property_written<R: Read + Seek>(
    name: &str,
    value: &properties::Value,
    opened: &mut Opened<R>,
) -> Result<Asked> {
    let (part, held) = opened.properties()?;
    if !held {
        return Ok(nothing_asked());
    }
    let written = opened.read_part(&part, |xml| properties::written(xml, name, value))?;
    Ok(match written {
        None => nothing_asked(),
        Some(splices) => Asked {
            at: None,
            parts: vec![(part, PartEdit::Splice(splices))],
            insertions: Vec::new(),
            cleared: None,
            block: None,
            promoted: None,
        },
    })
}

/// The edit that takes the property `name` out.
///
/// A property that is not there is the caller pointing at something the
/// package does not have, which is the one thing an unset can be wrong about.
fn property_withdrawn<R: Read + Seek>(name: &str, opened: &mut Opened<R>) -> Result<Asked> {
    let (part, held) = opened.properties()?;
    let splices = match held {
        false => None,
        true => opened.read_part(&part, |xml| properties::unset(xml, name))?,
    };
    let splices = splices.ok_or_else(|| no_such_property(name, opened))?;
    Ok(Asked {
        at: None,
        parts: vec![(part, PartEdit::Splice(splices))],
        insertions: Vec::new(),
        cleared: None,
        block: None,
        promoted: None,
    })
}

/// An operation that wants nothing done to any part.
fn nothing_asked() -> Asked {
    Asked {
        at: None,
        parts: Vec::new(),
        insertions: Vec::new(),
        cleared: None,
        block: None,
        promoted: None,
    }
}

/// Why there is no property called `name` to take out, and what is there
/// instead.
fn no_such_property<R: Read + Seek>(name: &str, opened: &mut Opened<R>) -> Error {
    let held = (|| -> Result<Vec<String>> {
        let (part, held) = opened.properties()?;
        match held {
            false => Ok(Vec::new()),
            true => opened.read_part(&part, |xml| {
                Ok(properties::read(xml)?
                    .into_iter()
                    .map(|property| property.name)
                    .collect::<Vec<String>>())
            }),
        }
    })()
    .unwrap_or_default();
    let names = match held.is_empty() {
        true => "the package has no custom document properties at all".to_owned(),
        false => format!("the package has {}", held.join(", ")),
    };
    Error::not_found(format!(
        "there is no custom document property called '{name}': {names}. A name is \
         matched exactly, so check its spelling and its case."
    ))
}

/// The edit that takes the entries of `taken` on `sheet` out of the calc
/// chain, where the package holds one: a formula one write replaced, or the
/// formulas a range clear took out.
///
/// The chain is a cache of the order the formulas were last calculated in, so
/// an entry for a cell that no longer holds a formula is an inconsistency
/// Excel may complain about. A package with no chain has nothing to maintain,
/// and a workbook that gives the sheet no number gives the chain no way to
/// name it: rather than guess at which entry is which, the chain is left as it
/// is, because a wrong entry removed is worse than a stale one kept.
///
/// In the two passes the chain is swept as it streams, every write's entries
/// in one pass over it, and never read whole (ADR-0012); whether it mentions
/// them is found then. On the tree it is read once, and spliced, and a chain
/// that does not mention them is not edited at all.
pub(crate) fn uncalculated<R: Read + Seek>(
    opened: &mut Opened<R>,
    sheet: &str,
    taken: Taken,
) -> Result<Option<(String, PartEdit)>> {
    let (Some(part), Some(number)) = (opened.calc_chain(), opened.sheet_number(sheet)) else {
        return Ok(None);
    };
    if opened.sweeps_the_chain() {
        let sweep = Sweep::Entries {
            sheet: number,
            taken,
        };
        return Ok(Some((
            part,
            PartEdit::Sweep {
                sweeps: vec![sweep],
                splices: Vec::new(),
            },
        )));
    }
    let taking = [(number, taken)];
    let removal = opened.read_part(&part, |xml| calc_chain::without_all(xml, &taking))?;
    Ok(match removal.splices.is_empty() {
        true => None,
        false => Some((part, PartEdit::Splice(removal.splices))),
    })
}

/// Whether a formula is being replaced, refusing where the operation was not
/// licensed to replace one.
///
/// The spec's guarantee is that a mis-addressed write cannot silently destroy
/// a template's formula, so a cell holding one is refused unless the operation
/// says it meant it. A shared master carries the formula its children take
/// theirs from, and overwriting it orphans them, so it is refused whatever the
/// operation says, and its range is in the message so the caller can see what
/// it would have taken with it; unless the operation asks to promote
/// (`promote`), when a licensed write hands the group to a member left
/// ([`promotion`]). A write asking to promote at a cell that is no master is
/// refused.
///
/// A master whose group no other cell of the part carries has no child to
/// orphan, so it is replaced as a plain formula is, licensed or refused in
/// the same words (#157). `members` answers whether that is so of a group,
/// and which members the batch leaves, asked only of a master's; a master
/// naming no group is refused as before, since nothing says what it shares.
fn formula_to_replace<'m>(
    node: Node,
    at: &Resolution,
    licensed: bool,
    promote: bool,
    members: impl FnOnce() -> Result<Cow<'m, Members>>,
) -> Result<Replaced> {
    let Some(formula) = formula_of(node, at.address.cell)? else {
        return match promote {
            true => Err(not_a_master(&at.address, None)),
            false => Ok(Replaced::Nothing),
        };
    };
    if promote && formula.role != FormulaRole::SharedMaster {
        return Err(not_a_master(&at.address, Some(&formula)));
    }
    if formula.role == FormulaRole::SharedMaster {
        let members = formula.group.map(|_| members()).transpose()?;
        let left = formula.group.zip(members.as_deref());
        match left {
            Some((group, members)) if members.alone(group) => {}
            Some((group, members)) if promote && licensed => {
                return Ok(Replaced::Master(promotion::Promoting {
                    group,
                    left: members.left(group),
                    text: formula.text,
                    range: formula.range,
                }));
            }
            Some(_) if promote => {}
            // A batch has two ways to write a master whose group another
            // member carries, each licensed by `replace_formula`. The command
            // line's `set --replace-formula` reaches this too and has
            // neither key, so the sentence says they are a batch's.
            Some(_) => {
                let range = formula.range.as_deref().unwrap_or("its group");
                return Err(Error::refused(format!(
                    "cell {} carries the formula shared across {range}; overwriting it \
                     would orphan the rest of the range. In a batch with \
                     \"replace_formula\": true, \"promote\": true hands the group to the \
                     first member left, and \"group\": \"{range}\" on a formula gives every \
                     member the new text; otherwise write to a cell outside it.",
                    at.address
                )));
            }
            // A master naming no group has no group to hand on in a
            // promotion, and a group write refuses it, so neither is offered.
            None => {
                return Err(Error::refused(format!(
                    "cell {} carries the formula shared across {}; overwriting it would \
                     orphan the rest of the range, so no flag licenses it. Write to a \
                     cell outside it.",
                    at.address,
                    formula.range.as_deref().unwrap_or("its group")
                )));
            }
        }
    }
    if licensed {
        // A child let through stops carrying its group, and the master keeps
        // the range it had, which then names a cell that is in no group. That
        // is the shape Excel writes too: 1,070 groups across the corpus cover
        // a cell that is not a member, 777 of them at a hole a range could not
        // spell anyway, so the range is advisory and narrowing it here would
        // reach a cell the caller never named and may not name. See
        // `docs/research/2026-09-16-the-shared-formula-range-in-the-corpus.md`
        // and ADR-0001.
        return Ok(Replaced::Formula);
    }
    // A shared child stores no formula text of its own, so what names it is
    // the group it takes one from.
    let what = match (&formula.role, formula.text.as_str()) {
        (FormulaRole::SharedChild, _) => format!(
            "takes its formula from shared group {}",
            formula
                .group
                .map_or_else(|| "it belongs to".to_owned(), |si| si.to_string())
        ),
        (_, "") => "holds a formula".to_owned(),
        (_, text) => format!("holds the formula '{text}'"),
    };
    Err(Error::refused(format!(
        "cell {} {what}; pass --replace-formula, or replace_formula: true in a \
         batch, to replace it and take its calc chain entry with it.",
        at.address
    )))
}

/// What a write found in the cell it writes.
#[derive(Debug, PartialEq, Eq)]
enum Replaced {
    /// No formula.
    Nothing,
    /// A formula it replaces, whose calc chain entry goes with it.
    Formula,
    /// A shared master it replaces, promoting a member left.
    Master(promotion::Promoting),
}

/// The refusal of a write asking to promote at the cell `address`, which
/// holds `formula` and so is no shared formula's master.
fn not_a_master(address: &Address, formula: Option<&worksheet::Formula>) -> Error {
    Error::refused(format!(
        "cell {address} {}, so it is no shared formula's master and has no group to hand \
         to another member: \"promote\" is for a write to a master, the cell carrying its \
         group's formula text and its range.",
        group_write::holding(formula)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::error::ErrorCode;
    use crate::reference::Cell;

    #[test]
    fn a_destination_is_the_input_in_place_and_the_given_path_otherwise() {
        let input = Path::new("book.xlsx");

        assert_eq!(Destination::from(None).path(input), input);
        assert_eq!(
            Destination::from(Some(PathBuf::from("out.xlsx"))).path(input),
            Path::new("out.xlsx")
        );
    }

    /// The names, transcribed rather than derived from the code, so a renaming
    /// fails the test. A caller spells a write type one way whatever is
    /// reading it: `--type`, a JSON batch, and whatever a batch is written
    /// back out as.
    const NAMES: [(WriteType, &str); 6] = [
        (WriteType::Number, "number"),
        (WriteType::Text, "text"),
        (WriteType::Bool, "bool"),
        (WriteType::Date, "date"),
        (WriteType::Auto, "auto"),
        (WriteType::Formula, "formula"),
    ];

    /// The 1900 system, which is what a workbook that says nothing is on: the
    /// system a test that is not about dates is reading against.
    const DATES: DateSystem = DateSystem::Date1900;

    #[test]
    fn a_write_type_is_spelled_the_same_way_wherever_it_is_read() {
        assert_eq!(WriteType::ALL.len(), NAMES.len(), "a type with no name");
        for (write_type, name) in NAMES {
            assert_eq!(write_type.as_str(), name);
            assert_eq!(WriteType::named(name), Some(write_type));
            assert_eq!(
                serde_json::to_value(write_type).expect("a type serialises"),
                name
            );
        }
        assert_eq!(
            WriteType::named("datetime"),
            None,
            "a name no write type carries is no write type"
        );
    }

    #[test]
    fn a_value_that_is_not_of_the_type_it_names_is_a_usage_error() {
        for text in ["", "hello", "1,5", "inf", "NaN", "2 "] {
            let err = WriteType::Number.read(text, DATES).expect_err(text);
            assert_eq!(err.code(), ErrorCode::Usage, "{text}");
        }
        for text in ["TRUE", "False", "1", "0"] {
            WriteType::Bool.read(text, DATES).expect(text);
        }
        for text in ["", "yes", "2"] {
            let err = WriteType::Bool.read(text, DATES).expect_err(text);
            assert_eq!(err.code(), ErrorCode::Usage, "{text}");
        }
        for text in ["", "hello", "42", "true"] {
            assert_eq!(
                WriteType::Text.read(text, DATES).expect(text),
                Written::text(text),
                "any text is text"
            );
        }
    }

    /// A batch may ask of one cell in more than one way, and two operations
    /// may fail for the same reason, so every failure of an operation says
    /// which operation it was, by the index the report counts by, as well as
    /// what it asked of which target.
    #[test]
    fn a_failure_of_an_operation_names_the_operation_it_came_from() {
        let operation = Operation::Set {
            target: Some("Inputs!A1".to_owned()),
            range: None,
            group: None,
            write_type: WriteType::Number,
            value: Some("hello".to_owned()),
            csv: None,
            replace_formula: false,
            promote: false,
        };

        let at = Address {
            sheet: "Inputs".to_owned(),
            cell: Cell::parse("A1").expect("A1 is a cell"),
        };
        let err = operation
            .written(DATES, &at)
            .expect_err("hello is not a number")
            .within(operation.within(1));

        assert_eq!(err.code(), ErrorCode::Usage);
        assert!(
            err.message()
                .starts_with("operation at index 1 (set Inputs!A1): 'hello' is not a number;"),
            "{err}"
        );
    }

    fn writing(target: &str, write_type: WriteType, value: &str) -> Operation {
        Operation::Set {
            target: Some(target.to_owned()),
            range: None,
            group: None,
            write_type,
            value: Some(value.to_owned()),
            csv: None,
            replace_formula: false,
            promote: false,
        }
    }

    /// The document `apply` parses a batch from, spelled out here rather than
    /// derived from the code: a change to any of this is a change to what a
    /// caller writes. An array of operations is the shape #8 asks for; a value
    /// is text under the type that says how to read it, which is what #20
    /// asks for; `replace_formula` is carried for #10 to honour.
    #[test]
    fn a_batch_round_trips_through_json() {
        let batch = Batch {
            operations: vec![
                writing("Inputs!A1", WriteType::Number, "42.5"),
                Operation::Set {
                    target: Some("Total".to_owned()),
                    range: None,
                    group: None,
                    write_type: WriteType::Text,
                    value: Some(" kept ".to_owned()),
                    csv: None,
                    replace_formula: true,
                    promote: false,
                },
            ],
        };

        let json = serde_json::to_value(&batch).expect("a batch serialises");

        assert_eq!(
            json,
            serde_json::json!([
                {"op": "set", "target": "Inputs!A1", "type": "number", "value": "42.5",
                 "replace_formula": false},
                {"op": "set", "target": "Total", "type": "text", "value": " kept ",
                 "replace_formula": true}
            ])
        );
        assert_eq!(
            serde_json::from_value::<Batch>(json).expect("a batch deserialises"),
            batch
        );
    }

    /// `replace_formula` may be left out, because most operations have no
    /// opinion about a formula and every one of them would otherwise have to
    /// say so.
    #[test]
    fn an_operation_that_says_nothing_about_a_formula_does_not_replace_one() {
        let batch =
            Batch::parse(r#"[{"op": "set", "target": "Inputs!A1", "type": "bool", "value": "1"}]"#)
                .expect("a batch may leave the flag out");

        assert_eq!(
            batch.operations,
            [writing("Inputs!A1", WriteType::Bool, "1")]
        );
    }

    /// A field an operation does not know is ignored, so a batch written
    /// against a later version still reads here.
    #[test]
    fn a_field_an_operation_does_not_know_is_ignored() {
        let batch = Batch::parse(
            r#"[{"op": "set", "target": "Inputs!A1", "type": "bool", "value": "1",
                 "why": "a field no ticket has added"}]"#,
        )
        .expect("a batch deserialises");

        assert_eq!(
            batch.operations,
            [writing("Inputs!A1", WriteType::Bool, "1")]
        );
    }

    /// Serde spells the kinds in its own attributes and [`Kind`] spells them
    /// in `as_str`; this is what holds the two together. Each kind is parsed
    /// from the name it gives itself, and the operation that comes back must
    /// say it is that kind, so a rename on either side fails here.
    ///
    /// The list itself is transcribed rather than derived, so that a kind
    /// added to the enum without being added to [`Kind::ALL`] fails too: the
    /// list is what a caller naming an unknown kind is told, and a kind
    /// missing from it is a kind nobody is told about.
    #[test]
    fn every_operation_kind_is_listed_under_the_name_a_batch_spells_it_with() {
        for kind in Kind::ALL {
            // Every field any kind takes, so that one document serves them
            // all: a field an operation does not know is ignored.
            let json = format!(
                r#"[{{"op": "{kind}", "target": "A1", "name": "P", "type": "text",
                      "value": "", "full_calc_on_load": true}}]"#
            );
            let batch = Batch::parse(&json).unwrap_or_else(|err| panic!("{kind}: {err}"));
            assert_eq!(batch.operations[0].kind(), kind);
        }
        assert_eq!(
            Kind::ALL.map(Kind::as_str),
            [
                "set",
                "clear",
                "calc",
                "props.set",
                "props.unset",
                "strings.blank"
            ],
            "a kind with no list entry"
        );
    }

    /// A kind this build does not know is the caller's mistake, and the
    /// likeliest one is a batch written for a later ticket, so the failure
    /// says what this build does know.
    #[test]
    fn a_kind_this_build_does_not_know_is_a_usage_error_listing_the_ones_it_does() {
        let err = Batch::parse(r#"[{"op": "props.set", "name": "Ref", "value": "1"}]"#)
            .expect_err("props.set is #12's to add");

        assert_eq!(err.code(), ErrorCode::Usage);
        assert!(err.message().contains("props.set"), "{}", err.message());
        // Derived from the list rather than transcribed, because the list
        // itself is transcribed in the test above: what matters here is that
        // the failure carries it.
        assert!(
            err.message().contains(&format!(
                "The operation kinds are: {}.",
                Kind::ALL.map(Kind::as_str).join(", ")
            )),
            "{}",
            err.message()
        );
    }

    /// A document that is not JSON at all fails on that alone: the operation
    /// kinds have nothing to do with it and would only be noise.
    #[test]
    fn a_document_that_is_not_json_says_so_and_nothing_about_kinds() {
        let err = Batch::parse("not json").expect_err("that is not JSON");

        assert_eq!(err.code(), ErrorCode::Usage);
        assert!(!err.message().contains("kinds are"), "{}", err.message());
    }

    fn splice() -> Splice {
        Splice::new(0..1, "x")
    }

    /// An operation that names no cell reports none, and the batch resolves
    /// nothing on its behalf. `calc` is the first such operation, and #12's
    /// properties are the next.
    #[test]
    fn an_operation_that_names_no_cell_is_reported_with_no_address() {
        let operations = [
            writing("Inputs!A1", WriteType::Number, "1"),
            Operation::Calc {
                full_calc_on_load: true,
            },
        ];
        let asked = [
            Asked {
                at: Some(Resolution {
                    target: "Inputs!A1".to_owned(),
                    name: None,
                    address: Address {
                        sheet: "Inputs".to_owned(),
                        cell: crate::reference::Cell::parse("A1").expect("a cell"),
                    },
                    part: "xl/worksheets/sheet1.xml".to_owned(),
                }),
                parts: vec![(
                    "xl/worksheets/sheet1.xml".to_owned(),
                    PartEdit::Splice(vec![splice()]),
                )],
                insertions: Vec::new(),
                cleared: None,
                block: None,
                promoted: None,
            },
            Asked {
                at: None,
                parts: vec![("xl/workbook.xml".to_owned(), PartEdit::Splice(Vec::new()))],
                insertions: Vec::new(),
                cleared: None,
                block: None,
                promoted: None,
            },
        ];

        let applied = Applied {
            content: BTreeMap::new(),
            changed: vec![true, false],
            strings: vec![None, None],
            parts: Parts::default(),
        };
        let reports = reports(&operations, &asked, &applied);

        assert_eq!(
            reports[0].address.as_ref().map(ToString::to_string),
            Some("Inputs!A1".to_owned())
        );
        assert_eq!(reports[1].address, None, "no cell, no address");
        assert_eq!(reports[1].target, None, "and no target either");
    }

    #[test]
    fn a_batch_of_one_holds_that_one_operation() {
        let operation = writing("Inputs!A1", WriteType::Number, "1");

        assert_eq!(Batch::of(operation.clone()).operations, [operation]);
    }

    /// The parts of a package these tests open: one sheet, reached the way
    /// Excel reaches it, and the declarations a part put in or taken out has
    /// to be declared in. Built here rather than copied from a fixture,
    /// because a settlement is about what it does to the parts rather than
    /// about any real workbook.
    const TYPES: &str = concat!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
        r#"<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#,
        r#"<Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/>"#,
        "</Types>"
    );

    const ROOT_RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>"#,
        "</Relationships>"
    );

    const WORKBOOK: &str = concat!(
        r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#,
        r#"<sheets><sheet name="Inputs" sheetId="1" r:id="rId1"/></sheets></workbook>"#
    );

    const WORKBOOK_RELS: &str = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>"#,
        r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/>"#,
        "</Relationships>"
    );

    const SHEET: &str = concat!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        r#"<sheetData><row r="1"><c r="A1"><f>1+1</f><v>2</v></c></row>"#,
        r#"<row r="4"><c r="A4"><v>4</v></c></row></sheetData></worksheet>"#
    );

    const CHAIN: &str = r#"<calcChain xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><c r="A1" i="1"/></calcChain>"#;

    const SHEET_PART: &str = "xl/worksheets/sheet1.xml";
    const CHAIN_PART: &str = "xl/calcChain.xml";
    const TYPES_PART: &str = "[Content_Types].xml";
    const ROOT_RELS_PART: &str = "_rels/.rels";

    /// The package as it is, with `parts` put in or over what it holds.
    ///
    /// The settlements are asked about a package rather than about a file, so
    /// the package is built where it is read and there is nothing to clean up
    /// after (ADR-0005).
    fn opened(parts: &[(&str, &str)]) -> Opened<FromBytes> {
        let mut all: Vec<(&str, &str)> = vec![
            (TYPES_PART, TYPES),
            (ROOT_RELS_PART, ROOT_RELS),
            ("xl/workbook.xml", WORKBOOK),
            ("xl/_rels/workbook.xml.rels", WORKBOOK_RELS),
            (SHEET_PART, SHEET),
        ];
        for (part, text) in parts {
            match all.iter_mut().find(|(held, _)| held == part) {
                Some(entry) => entry.1 = text,
                None => all.push((part, text)),
            }
        }
        Opened::of(crate::package::container_of(&all)).expect("the parts make a package")
    }

    /// A batch whose other operations name no cell.
    const NONE_NAMED: Named = Named {
        spans: Vec::new(),
        in_parts: BTreeMap::new(),
    };

    /// What the other operations of a batch name, for an operation asked on
    /// its own.
    fn alone(named: &Named) -> Others<'_> {
        Others { named, index: 0 }
    }

    /// Naming the part a failure came from belongs to [`Opened::read_part`],
    /// which is how everything on the write path reaches a part's bytes. What
    /// a part module raises is about the part's own contents and cannot say
    /// which part of the package that was, so a read that came back
    /// unattributed would be a caller having forgotten — and on this path
    /// there is no longer a caller who could.
    #[test]
    fn a_failure_raised_reading_a_part_comes_back_naming_the_part() {
        let mut opened = opened(&[(SHEET_PART, "<worksheet><sheetData>")]);
        let operation = writing("Inputs!A1", WriteType::Number, "1");
        let at = operation.at(&opened).expect("the target resolves");

        let texts = Texts::of(std::slice::from_ref(&at));
        let err = operation
            .edits(
                at,
                None,
                alone(&NONE_NAMED),
                &Sheets::of(&texts),
                &mut opened,
            )
            .expect_err("that worksheet part is not valid XML");

        assert_eq!(err.code(), ErrorCode::Unreadable);
        assert!(
            err.message().starts_with(&format!(
                "{SHEET_PART}: the worksheet part is not valid XML"
            )),
            "{err}"
        );
    }

    /// What the batch wants of `part` once the splices it holds are applied.
    fn spliced_text(wanted: &Wanted, part: &str, was: &str) -> String {
        let Some(PartEdit::Splice(splices)) = wanted.of_part(part) else {
            panic!("the batch wants nothing spliced in '{part}'");
        };
        splice::apply(was, splices).expect("the splices apply")
    }

    /// One operation, answering with one part edit: what a settlement is
    /// given to work over.
    fn asking(part: &str, edit: PartEdit) -> Asked {
        Asked {
            at: None,
            parts: vec![(part.to_owned(), edit)],
            insertions: Vec::new(),
            cleared: None,
            block: None,
            promoted: None,
        }
    }

    /// The splice that takes the one entry out of the chain, which is what an
    /// operation replacing that cell's formula would have answered with.
    fn emptying_the_chain() -> Splice {
        let from = CHAIN.find("<c ").expect("the chain holds an entry");
        let to = CHAIN.find("</calcChain>").expect("the chain closes");
        Splice::new(from..to, "")
    }

    #[test]
    fn a_chain_with_no_entries_left_is_withdrawn_with_the_declarations_that_name_it() {
        let mut opened = opened(&[(CHAIN_PART, CHAIN)]);
        let asked = [asking(
            CHAIN_PART,
            PartEdit::Splice(vec![emptying_the_chain()]),
        )];
        let mut wanted = Wanted::of(&[], &asked).expect("one operation, one part");

        withdraw_an_emptied_calc_chain(&mut opened, &mut wanted).expect("the chain is readable");

        assert_eq!(
            wanted.of_part(CHAIN_PART),
            Some(&PartEdit::Remove),
            "an emptied chain is not a chain"
        );
        assert!(
            !spliced_text(&wanted, TYPES_PART, TYPES).contains("calcChain"),
            "the content type of a part that has gone goes with it"
        );
        assert!(
            !spliced_text(&wanted, "xl/_rels/workbook.xml.rels", WORKBOOK_RELS)
                .contains("calcChain"),
            "and so does the relationship that reached it"
        );
    }

    #[test]
    fn a_chain_that_still_holds_an_entry_is_spliced_and_left_where_it_is() {
        let two = CHAIN.replace("</calcChain>", r#"<c r="A4" i="1"/></calcChain>"#);
        let mut opened = opened(&[(CHAIN_PART, &two)]);
        let from = two.find("<c ").expect("the chain holds an entry");
        let to = two.find(r#"<c r="A4""#).expect("it holds a second");
        let asked = [asking(
            CHAIN_PART,
            PartEdit::Splice(vec![Splice::new(from..to, "")]),
        )];
        let mut wanted = Wanted::of(&[], &asked).expect("one operation, one part");

        withdraw_an_emptied_calc_chain(&mut opened, &mut wanted).expect("the chain is readable");

        assert!(
            matches!(wanted.of_part(CHAIN_PART), Some(PartEdit::Splice(_))),
            "the chain is spliced and stays"
        );
        for declaring in [TYPES_PART, "xl/_rels/workbook.xml.rels"] {
            assert_eq!(
                wanted.of_part(declaring),
                None,
                "nothing is declared differently"
            );
        }
    }

    #[test]
    fn a_package_holding_no_chain_has_none_to_withdraw() {
        let mut opened = opened(&[]);
        let asked = [asking(
            SHEET_PART,
            PartEdit::Splice(vec![Splice::new(0..0, "")]),
        )];
        let mut wanted = Wanted::of(&[], &asked).expect("one operation, one part");

        withdraw_an_emptied_calc_chain(&mut opened, &mut wanted).expect("there is nothing to read");

        assert!(wanted.of_part(SHEET_PART).is_some());
        assert_eq!(
            wanted.of_part(CHAIN_PART),
            None,
            "the sheet's own edit, and nothing else"
        );
    }

    /// A property the package has no part for brings the part with it, and the
    /// declarations that reach a part it does not hold yet.
    #[test]
    fn a_property_added_to_a_package_with_no_properties_part_creates_one_and_declares_it() {
        let mut opened = opened(&[]);
        let operations = [Operation::PropsSet {
            name: "Reference".to_owned(),
            write_type: WriteType::Text,
            value: "R-1".to_owned(),
        }];
        let asked = [nothing_asked()];
        let mut wanted = Wanted::of(&operations, &asked).expect("one operation");

        add_the_new_properties(&mut opened, &mut wanted).expect("the property is added");

        let Some(PartEdit::Create(bytes)) = wanted.of_part(properties::CONVENTIONAL_PART) else {
            panic!("the properties part is created");
        };
        let part = String::from_utf8(bytes.clone()).expect("a part of XML text");
        assert!(part.contains("Reference"), "{part}");
        assert!(part.contains("R-1"), "{part}");
        assert!(
            spliced_text(&wanted, TYPES_PART, TYPES).contains(properties::CONTENT_TYPE),
            "a part the package holds is a part it declares"
        );
        assert!(
            spliced_text(&wanted, ROOT_RELS_PART, ROOT_RELS).contains("docProps/custom.xml"),
            "and a part it holds is one it can reach"
        );
        assert_eq!(
            wanted.credited(),
            [true],
            "the operation that added it changed it"
        );
    }

    /// Two properties over one snapshot are one part, because neither could
    /// have seen the other put in.
    #[test]
    fn two_properties_added_at_once_go_into_one_created_part() {
        let mut opened = opened(&[]);
        let operations = [
            Operation::PropsSet {
                name: "Reference".to_owned(),
                write_type: WriteType::Text,
                value: "R-1".to_owned(),
            },
            Operation::PropsSet {
                name: "Revision".to_owned(),
                write_type: WriteType::Number,
                value: "2".to_owned(),
            },
        ];
        let asked = [nothing_asked(), nothing_asked()];
        let mut wanted = Wanted::of(&operations, &asked).expect("two operations");

        add_the_new_properties(&mut opened, &mut wanted).expect("both properties are added");

        let Some(PartEdit::Create(bytes)) = wanted.of_part(properties::CONVENTIONAL_PART) else {
            panic!("the properties part is created");
        };
        let part = String::from_utf8(bytes.clone()).expect("a part of XML text");
        assert!(
            part.contains("Reference") && part.contains("Revision"),
            "{part}"
        );
        assert_eq!(wanted.credited(), [true, true]);
    }

    /// A property already there is written by the operation's own splice, so
    /// the settlement has nothing to add and says nothing about it.
    #[test]
    fn a_property_the_package_already_holds_is_not_added_again() {
        let held =
            properties::part_holding(&[("Reference", &properties::Value::Text("R-0".to_owned()))]);
        let held = String::from_utf8(held).expect("a part of XML text");
        let declared_rels = ROOT_RELS.replace(
            "</Relationships>",
            &format!(
                r#"<Relationship Id="rId2" Type="{}" Target="docProps/custom.xml"/></Relationships>"#,
                properties::CUSTOM_PROPERTIES
            ),
        );
        let mut opened = opened(&[
            (properties::CONVENTIONAL_PART, &held),
            (ROOT_RELS_PART, &declared_rels),
        ]);
        let operations = [Operation::PropsSet {
            name: "Reference".to_owned(),
            write_type: WriteType::Text,
            value: "R-1".to_owned(),
        }];
        let asked = [nothing_asked()];
        let mut wanted = Wanted::of(&operations, &asked).expect("one operation");

        add_the_new_properties(&mut opened, &mut wanted).expect("the property is there");

        assert_eq!(
            wanted.of_part(properties::CONVENTIONAL_PART),
            None,
            "nothing to add"
        );
        assert_eq!(
            wanted.credited(),
            [false],
            "whether it changed is the splice's to say"
        );
    }

    /// Two cells of one absent row are one row, holding both, in column order
    /// whatever order the batch named them in.
    #[test]
    fn two_cells_of_one_absent_row_are_put_in_as_one_row() {
        let mut opened = opened(&[]);
        let asked = [new_cell("Inputs!B2", 2, 2), new_cell("Inputs!A2", 1, 2)];
        let mut wanted = Wanted::of(&[], &asked).expect("two operations");

        put_the_insertions_in(&mut opened, &mut wanted).expect("the row goes in");

        let sheet = spliced_text(&wanted, SHEET_PART, SHEET);
        assert!(
            sheet.contains(concat!(
                r#"<row r="2"><c r="A2" t="inlineStr"><is><t>A2</t></is></c>"#,
                r#"<c r="B2" t="inlineStr"><is><t>B2</t></is></c></row>"#
            )),
            "one row, its cells in column order: {sheet}"
        );
        assert_eq!(wanted.credited(), [true, true]);
    }

    /// Two absent rows are two rows, each put in where it belongs.
    #[test]
    fn cells_of_two_absent_rows_are_two_rows() {
        let mut opened = opened(&[]);
        let asked = [new_cell("Inputs!A3", 1, 3), new_cell("Inputs!A2", 1, 2)];
        let mut wanted = Wanted::of(&[], &asked).expect("two operations");

        put_the_insertions_in(&mut opened, &mut wanted).expect("both rows go in");

        let sheet = spliced_text(&wanted, SHEET_PART, SHEET);
        let (row2, row3) = (
            sheet.find(r#"<row r="2""#).expect("row 2 went in"),
            sheet.find(r#"<row r="3""#).expect("row 3 went in"),
        );
        let row4 = sheet.find(r#"<row r="4""#).expect("row 4 was there");
        assert!(
            row2 < row3 && row3 < row4,
            "each row in its own place: {sheet}"
        );
    }

    /// Two operations landing on one worksheet read it once between them:
    /// the package memoises the text of a part it has read, which is what
    /// lets an operation own its own reading without every operation paying
    /// for it (ADR-0005).
    #[test]
    fn a_part_two_operations_both_read_is_read_once() {
        let mut opened = opened(&[]);
        let write = |target: &str| Operation::Set {
            target: Some(target.to_owned()),
            range: None,
            group: None,
            write_type: WriteType::Number,
            value: Some("7".to_owned()),
            csv: None,
            replace_formula: false,
            promote: false,
        };
        let (one, two) = (write("Inputs!A4"), write("Inputs!B4"));
        let at = |operation: &Operation| {
            operation
                .at(&opened)
                .expect("both cells are in the package")
        };

        let opening = opened.reads();
        let (at_one, at_two) = (at(&one), at(&two));
        let texts = Texts::of(&[at_one.clone(), at_two.clone()]);
        let sheets = Sheets::of(&texts);
        one.edits(at_one, None, alone(&NONE_NAMED), &sheets, &mut opened)
            .expect("A4 must be writable");
        let after_one = opened.reads();
        two.edits(at_two, None, alone(&NONE_NAMED), &sheets, &mut opened)
            .expect("B4 must be writable");

        assert_eq!(
            opening, 3,
            "opening a package reads the root relationships, the workbook part \
             they name, and that part's own relationships, and resolving a \
             target reads nothing more"
        );
        assert_eq!(
            after_one,
            opening + 1,
            "the first operation read the worksheet its cell sits in"
        );
        assert_eq!(
            opened.reads(),
            after_one,
            "the second operation read no part the first had not"
        );
    }

    /// A batch writing into a worksheet part reads it once, by the walker,
    /// and never holds it whole: what the operations and the settlements
    /// read is the rows they write into, kept as the walk passed them, and
    /// the part is written by copying it through (ADR-0012). What it writes
    /// is what the tree, which reads the whole part, writes.
    #[test]
    fn a_worksheet_part_written_into_is_read_once_never_whole_and_written_as_the_tree_writes_it() {
        let batch = Batch {
            operations: vec![
                writing("Inputs!B4", WriteType::Number, "7"),
                Operation::Clear {
                    target: Some("Inputs!A4".to_owned()),
                    range: None,
                    replace_formula: false,
                },
                writing(
                    "Inputs!B2",
                    WriteType::Text,
                    "a row the sheet does not hold",
                ),
            ],
        };
        let written = |write_path: WritePath| {
            let mut opened = opened(&[]);
            let opening = opened.reads();
            let (_, applied) = decided(&mut opened, &batch, write_path, &mut Progress::OFF.phase())
                .expect("the batch is decided");
            let reads = opened.reads() - opening;
            let whole = opened.package.holds_text(SHEET_PART);
            let streamed = matches!(applied.content.get(SHEET_PART), Some(Content::Through(_)));
            let mut out = std::io::Cursor::new(Vec::new());
            opened
                .package
                .rebuild(&applied.content, &mut out, &mut Progress::OFF.phase())
                .expect("the package is written");
            (reads, whole, streamed, out.into_inner())
        };

        let (reads, whole, streamed, two_passes) = written(WritePath::TwoPasses);
        let (_, tree_whole, tree_streamed, tree) = written(WritePath::Tree);

        assert_eq!(reads, 1, "the worksheet part, once");
        assert!(!whole, "and never whole");
        assert!(streamed, "and copied through");
        assert!(
            tree_whole && !tree_streamed,
            "where the tree holds it whole"
        );
        assert!(two_passes == tree, "and the two write the same bytes");
    }

    /// A block in a CSV file of its own, under the temporary directory, over
    /// the sheet from `target` down, licensed to replace a formula.
    fn block_of(label: &str, target: &str, csv: &str) -> (Batch, std::path::PathBuf) {
        let path =
            std::env::temp_dir().join(format!("xlsplice-block-{}-{label}.csv", std::process::id()));
        std::fs::write(&path, csv).expect("the test writes its CSV");
        let batch = Batch::of(Operation::Set {
            target: Some(target.to_owned()),
            range: None,
            group: None,
            write_type: WriteType::Auto,
            value: None,
            csv: Some(path.clone()),
            replace_formula: true,
            promote: false,
        });
        (batch, path)
    }

    /// A block is a sweep: the worksheet part is read once, by the walk,
    /// never whole, and copied through with the block written as it passes,
    /// its file read beside it, rows the sheet does not hold passed over and
    /// a formula replaced; and the two passes write the bytes the tree does.
    #[test]
    fn a_block_is_swept_by_the_two_passes_and_written_as_the_tree_writes_it() {
        let (batch, csv) = block_of("swept", "Inputs!A1", "x\n\n\n5\n");
        let written = |write_path: WritePath| {
            let mut opened = opened(&[]);
            let opening = opened.reads();
            let (_, applied) = decided(&mut opened, &batch, write_path, &mut Progress::OFF.phase())
                .expect("the batch is decided");
            let reads = opened.reads() - opening;
            let whole = opened.package.holds_text(SHEET_PART);
            let streamed = matches!(applied.content.get(SHEET_PART), Some(Content::Through(_)));
            let mut out = std::io::Cursor::new(Vec::new());
            opened
                .package
                .rebuild(&applied.content, &mut out, &mut Progress::OFF.phase())
                .expect("the package is written");
            (reads, whole, streamed, out.into_inner())
        };

        let (reads, whole, streamed, two_passes) = written(WritePath::TwoPasses);
        let (.., tree) = written(WritePath::Tree);
        std::fs::remove_file(csv).expect("the CSV goes");

        assert_eq!(reads, 1, "the worksheet part, once");
        assert!(!whole && streamed, "never whole, and copied through");
        assert!(two_passes == tree, "and the two write the same bytes");
        let sheet = crate::package::Package::of(two_passes)
            .and_then(|mut package| package.read_part_text(SHEET_PART).map(str::to_owned))
            .expect("the sheet reads");
        assert!(
            sheet.contains(r#"<c r="A1" t="inlineStr"><is><t>x</t></is></c>"#)
                && sheet.contains(r#"<c r="A4"><v>5</v></c>"#),
            "{sheet}"
        );
    }

    /// The package `batch` makes of the test package with `parts` put in,
    /// written by `write_path`, and its worksheet part's text.
    fn rebuilt(parts: &[(&str, &str)], batch: &Batch, write_path: WritePath) -> (Vec<u8>, String) {
        let mut opened = opened(parts);
        let (_, applied) = decided(&mut opened, batch, write_path, &mut Progress::OFF.phase())
            .expect("the batch is decided");
        let mut out = std::io::Cursor::new(Vec::new());
        opened
            .package
            .rebuild(&applied.content, &mut out, &mut Progress::OFF.phase())
            .expect("the package is written");
        let bytes = out.into_inner();
        let sheet = crate::package::Package::of(bytes.clone())
            .and_then(|mut package| package.read_part_text(SHEET_PART).map(str::to_owned))
            .expect("the sheet reads");
        (bytes, sheet)
    }

    /// A block giving values to cells the sheet does not hold puts them in,
    /// by both passes and by the tree alike, byte for byte: a row between
    /// two the sheet holds, a cell missing from a row it holds, a row after
    /// its last, and a row another operation of the batch puts a cell into,
    /// which goes in once, holding both.
    #[test]
    fn a_block_puts_cells_and_rows_in_alike_on_either_path() {
        for (label, target, csv, other, expected) in [
            (
                "row",
                "Inputs!A1",
                "1\n2\n",
                None,
                r#"</row><row r="2"><c r="A2"><v>2</v></c></row><row r="4">"#,
            ),
            (
                "cell",
                "Inputs!A1",
                "1\n\n\n4,5\n",
                None,
                r#"<row r="4"><c r="A4"><v>4</v></c><c r="B4"><v>5</v></c></row>"#,
            ),
            (
                "after",
                "Inputs!A1",
                "1\n\n\n4\n5\n",
                None,
                r#"</row><row r="5"><c r="A5"><v>5</v></c></row></sheetData>"#,
            ),
            (
                "shared",
                "Inputs!A2",
                "1\n2\n",
                Some("Inputs!C2"),
                concat!(
                    r#"</row><row r="2"><c r="A2"><v>1</v></c><c r="C2"><v>9</v></c></row>"#,
                    r#"<row r="3"><c r="A3"><v>2</v></c></row><row r="4">"#
                ),
            ),
        ] {
            let (mut batch, path) = block_of(label, target, csv);
            if let Some(other) = other {
                batch
                    .operations
                    .insert(0, writing(other, WriteType::Number, "9"));
            }

            let (two_passes, sheet) = rebuilt(&[], &batch, WritePath::TwoPasses);
            let (tree, _) = rebuilt(&[], &batch, WritePath::Tree);
            std::fs::remove_file(path).expect("the CSV goes");

            assert!(two_passes == tree, "{label}: the two write the same bytes");
            assert!(sheet.contains(expected), "{label}: {sheet}");
        }
    }

    /// A row the sheet holds written self-closing, as Excel writes a row
    /// holding no cell that carries a format of its own, is opened once to
    /// take the cells a block puts in, which take the row's custom format,
    /// by both passes and by the tree alike.
    #[test]
    fn a_self_closing_row_is_opened_once_to_take_the_cells_a_block_puts_in() {
        let sheet = concat!(
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
            r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row>"#,
            r#"<row r="2" s="3" customFormat="1" /></sheetData></worksheet>"#
        );
        let (batch, path) = block_of("self-closing", "Inputs!B2", "5,6\n");

        let (two_passes, written) = rebuilt(&[(SHEET_PART, sheet)], &batch, WritePath::TwoPasses);
        let (tree, _) = rebuilt(&[(SHEET_PART, sheet)], &batch, WritePath::Tree);
        std::fs::remove_file(path).expect("the CSV goes");

        assert!(two_passes == tree, "the two write the same bytes");
        assert!(
            written.contains(concat!(
                r#"<row r="2" s="3" customFormat="1"><c r="B2" s="3"><v>5</v></c>"#,
                r#"<c r="C2" s="3"><v>6</v></c></row>"#
            )),
            "{written}"
        );
    }

    /// A part the walker hands back to the tree is read by the tree, as
    /// every part was before the two passes, and comes to what it came to
    /// then: what the walker hands back the tree refuses too, so the write
    /// fails in the tree's words. So is a part whose rows or cells the walk
    /// cannot place, which the tree reads past where it does not look; one
    /// with a row that declares no number, which is numbered by the row
    /// before it, so that a skeleton leaving the row before it out would
    /// number it wrongly; and one with anything but rows in its sheet data,
    /// such as the whitespace of a part written indented, which a row put in
    /// copies from the row it goes beside.
    #[test]
    fn a_part_the_walker_hands_back_or_cannot_place_is_read_by_the_tree() {
        let into_row_3 = r#"<c r="A3"><v>3</v></c><c r="B3"><v>7</v></c>"#;
        let indented = SHEET
            .replace("<sheetData>", "<sheetData>\n  ")
            .replace(r#"<row r="4">"#, "\n    <row r=\"4\">")
            .replace("</sheetData>", "\n</sheetData>");
        for (sheet, written) in [
            (format!("<!DOCTYPE worksheet>{SHEET}"), None),
            (
                SHEET.replace(
                    r#"<row r="4">"#,
                    r#"<row r="2"><c r="A2"><v>2</v></c></row><row><c r="A3"><v>3</v></c></row><row r="4">"#,
                ),
                Some(into_row_3),
            ),
            (
                SHEET.replace(
                    r#"<row r="4">"#,
                    r#"<row r="2"><c r="A"><v>2</v></c></row><row r="3"><c r="A3"><v>3</v></c></row><row r="4">"#,
                ),
                Some(into_row_3),
            ),
            (
                indented,
                Some("</row>\n    <row r=\"3\"><c r=\"B3\"><v>7</v></c></row>\n    <row r=\"4\">"),
            ),
        ] {
            let batch = Batch::of(writing("Inputs!B3", WriteType::Number, "7"));
            let came_to = |write_path: WritePath| {
                let mut opened = opened(&[(SHEET_PART, &sheet)]);
                let outcome = decided(&mut opened, &batch, write_path, &mut Progress::OFF.phase()).map(|(_, applied)| {
                    let mut out = std::io::Cursor::new(Vec::new());
                    opened
                        .package
                        .rebuild(&applied.content, &mut out, &mut Progress::OFF.phase())
                        .expect("the package is written");
                    Package::of(out.into_inner())
                        .and_then(|mut rebuilt| rebuilt.read_part_text(SHEET_PART).map(str::to_owned))
                        .expect("the written package holds the sheet")
                });
                (opened.package.holds_text(SHEET_PART), outcome)
            };

            let (whole, outcome) = came_to(WritePath::TwoPasses);

            assert_eq!(outcome, came_to(WritePath::Tree).1, "{sheet}");
            assert!(whole, "read whole: {sheet}");
            match (outcome, written) {
                (Ok(bytes), Some(written)) => {
                    assert!(bytes.contains(written), "{bytes}");
                }
                (Err(err), None) => assert_eq!(err.code(), ErrorCode::Unreadable, "{err}"),
                (outcome, _) => panic!("{sheet}: {outcome:?}"),
            }
        }
    }

    /// The order the settlements run in is not load-bearing, which is what
    /// lets them be a list rather than lines that have to stay in that
    /// order. This runs a batch that fires all four — an emptied calc chain,
    /// a properties part that has to be created, a row that has to be put
    /// in, and an unused string to blank in a sheet that row goes into —
    /// forwards and backwards, and the package comes out the same.
    ///
    /// Two of them merge into `[Content_Types].xml`, which is where an order
    /// would show if there were one: the splices arrive in a different order
    /// and `splice::apply` puts them in the order they land in either way.
    #[test]
    fn the_settlements_answer_the_same_whatever_order_they_run_in() {
        let operations = [
            Operation::PropsSet {
                name: "Reference".to_owned(),
                write_type: WriteType::Text,
                value: "R-1".to_owned(),
            },
            writing("Inputs!A1", WriteType::Number, "1"),
            writing("Inputs!A2", WriteType::Number, "2"),
            Operation::StringsBlank,
        ];
        let asked = [
            nothing_asked(),
            asking(CHAIN_PART, PartEdit::Splice(vec![emptying_the_chain()])),
            new_cell("Inputs!A2", 1, 2),
            nothing_asked(),
        ];
        let table = r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1" uniqueCount="1"><si><t>gone</t></si></sst>"#;
        let settled = |backwards: bool| {
            let mut opened = opened(&[(CHAIN_PART, CHAIN), (strings::CONVENTIONAL_PART, table)]);
            let mut wanted = Wanted::of(&operations, &asked).expect("four operations");
            let mut order = settlements().to_vec();
            if backwards {
                order.reverse();
            }
            for settle in order {
                settle(&mut opened, &mut wanted).expect("every settlement answers");
            }
            wanted
                .into_applied(&mut opened)
                .expect("what the batch wants is what the parts become")
        };

        let (forwards, backwards) = (settled(false), settled(true));

        assert_eq!(
            forwards.parts.added,
            [properties::CONVENTIONAL_PART],
            "the properties part was created, so that settlement fired"
        );
        assert_eq!(
            forwards.parts.removed,
            [CHAIN_PART],
            "the chain was withdrawn, so that one did too"
        );
        assert!(
            forwards.parts.changed.contains(&SHEET_PART.to_owned()),
            "and the row went into the sheet: {:?}",
            forwards.parts.changed
        );
        assert_eq!(
            forwards.strings[3],
            Some(1),
            "and the unused string was blanked"
        );
        assert_eq!(forwards.content, backwards.content, "part for part");
        assert_eq!(forwards.parts, backwards.parts);
        assert_eq!(forwards.changed, backwards.changed);
        assert_eq!(forwards.strings, backwards.strings);
    }

    /// One operation putting one cell into a row the sheet does not hold.
    fn new_cell(target: &str, column: u32, row: u32) -> Asked {
        let cell = Cell::new(column, row).expect("a cell on the grid");
        Asked {
            at: Some(Resolution {
                target: target.to_owned(),
                name: None,
                address: Address {
                    sheet: "Inputs".to_owned(),
                    cell,
                },
                part: SHEET_PART.to_owned(),
            }),
            parts: Vec::new(),
            insertions: vec![NewCell {
                at: cell,
                style: None,
                written: Written::text(&cell.a1()),
            }],
            cleared: None,
            block: None,
            promoted: None,
        }
    }
}
