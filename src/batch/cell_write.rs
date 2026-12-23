//! A _cell write_: an operation that writes cells, read once into which of
//! the six kinds of write it is and everything that is known of it before any
//! part is read.
//!
//! [`Operation::Set`] and [`Operation::Clear`] are the document a caller
//! writes, so they are optional fields, and which fields are given is what
//! says what is being asked. [`CellWrite::read`] is the one place that is
//! worked out. It refuses a combination that asks for nothing, resolves the
//! target or the range, reads the value or every field of the CSV file, and
//! answers with a [`Form`] holding only what that kind of write needs. So a
//! kind added later is an arm the compiler asks for in each `match` here, and
//! nothing after this asks an operation which fields it was given.
//!
//! Each operation of a batch is read whole before the next, so a batch with
//! two faults that need no part to find fails on the first operation that has
//! one (ADR-0005).
//!
//! What a write covers is a [`Covers`], which is what the batch holds its
//! operations up against each other by; what the first of ADR-0012's two
//! passes keeps for it is [`CellWrite::keep`]; and its edits are
//! [`CellWrite::edits`], each kind's own module working them out.

use std::io::{Read, Seek};

use super::range::Swept;
use super::sheets::Sheets;
use super::{
    Asked, Named, Opened, Operation, Others, WriteType, block, cell_written, formula_over,
    group_write, promotion, range, read_formula,
};
use crate::error::Result;
use crate::reference::Area;
use crate::sweep::{Fields, Rule};
use crate::target::Resolution;
use crate::two_passes::Keep;
use crate::worksheet::Written;

/// One operation that writes cells, read.
#[derive(Debug)]
pub(crate) struct CellWrite {
    /// The cell it names, or the top-left cell of the range it covers.
    pub at: Resolution,
    /// Whether the caller says a formula may be replaced.
    licensed: bool,
    form: Form,
}

/// Which write it is, with what that write alone needs.
#[derive(Debug)]
enum Form {
    /// One value written into one cell, or one cell cleared.
    Cell(Written),
    /// One value written at a shared master, handing its group on.
    Promotion(Written),
    /// Every cell of a range cleared.
    RangeClear(Area),
    /// A CSV file's fields written over the range they cover.
    Block { area: Area, fields: Fields },
    /// One formula written over a range.
    FormulaOver { area: Area, text: String },
    /// New text for every member of a shared formula, whose range the caller
    /// spelled `group`. `area` is what that reads as, and `None` where it is
    /// no range, which is refused once the master's own range can be said.
    Group {
        group: String,
        area: Option<Area>,
        text: String,
    },
}

/// The cells a write covers, as far as is known before a part is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Covers {
    /// The one cell it lands on.
    Cell,
    /// Every cell of a range.
    Range(Area, Swept),
    /// Its master, and the members of its group, which lie in this range and
    /// are known only once it is read.
    Group(Option<Area>),
}

impl CellWrite {
    /// Read `operation`, or answer `None` where it writes no cell.
    ///
    /// No part is read: a target is resolved against the workbook model and
    /// the relationships, which are in hand once the package is open. A
    /// block's file is, once, for its shape and to check every field.
    pub(super) fn read<R: Read + Seek>(
        operation: &Operation,
        opened: &Opened<R>,
    ) -> Result<Option<Self>> {
        let (at, licensed, form) = match operation {
            Operation::Set {
                target,
                range,
                group,
                write_type,
                value,
                csv,
                replace_formula,
                promote,
            } => {
                if *promote {
                    promotion::asked(range, group, csv)?;
                }
                if group.is_some() {
                    group_write::asked(*write_type, range)?;
                }
                let given = block::given(*write_type, value, csv)?;
                let at = formula_over::resolved(opened, *write_type, target, range)?;
                let form = match (given, group, range) {
                    (block::Given::File(csv), _, _) => {
                        let fields = block::fields(csv, *write_type, opened.dates());
                        Form::Block {
                            area: block::shaped(&fields, &at)?,
                            fields,
                        }
                    }
                    (block::Given::Value(text), Some(group), _) => Form::Group {
                        group: group.clone(),
                        area: group_write::area(group),
                        text: read_formula(text, &at.address)?,
                    },
                    (block::Given::Value(text), None, Some(range)) => Form::FormulaOver {
                        area: range::parsed(range)?.1,
                        text: read_formula(text, &at.address)?,
                    },
                    (block::Given::Value(text), None, None) => {
                        let written = match write_type {
                            WriteType::Formula => {
                                Written::Formula(read_formula(text, &at.address)?)
                            }
                            _ => write_type.read(text, opened.dates())?,
                        };
                        match promote {
                            true => Form::Promotion(written),
                            false => Form::Cell(written),
                        }
                    }
                };
                (at, *replace_formula, form)
            }
            Operation::Clear {
                target,
                range,
                replace_formula,
            } => {
                let at = range::resolved(opened, target, range)?;
                let form = match range {
                    Some(range) => Form::RangeClear(range::parsed(range)?.1),
                    None => Form::Cell(Written::Nothing),
                };
                (at, *replace_formula, form)
            }
            Operation::Calc { .. }
            | Operation::PropsSet { .. }
            | Operation::PropsUnset { .. }
            | Operation::StringsBlank => return Ok(None),
        };
        Ok(Some(CellWrite { at, licensed, form }))
    }

    /// The cells it covers.
    pub(super) fn covers(&self) -> Covers {
        match &self.form {
            Form::Cell(_) | Form::Promotion(_) => Covers::Cell,
            Form::RangeClear(area) => Covers::Range(*area, Swept::Range),
            Form::Block { area, .. } => Covers::Range(*area, Swept::Block),
            Form::FormulaOver { area, .. } => Covers::Range(*area, Swept::Formula),
            Form::Group { area, .. } => Covers::Group(*area),
        }
    }

    /// Say what the first of ADR-0012's two passes keeps of the part for
    /// this write, where `named` is every cell the batch names.
    pub(super) fn keep(&self, keep: &mut Keep, named: &Named) -> Result<()> {
        let cell = self.at.address.cell;
        match &self.form {
            Form::Cell(_) => {
                keep.cell(cell.row());
                Ok(())
            }
            // The master's row is kept, and the row of the member it
            // promotes once the walk finds it.
            Form::Promotion(_) => {
                keep.promote(cell, named.in_part(&self.at.part));
                Ok(())
            }
            Form::RangeClear(area) => keep.range(*area, Rule::Clear),
            Form::Block { area, fields } => keep.range(*area, Rule::Block(fields.clone())),
            Form::FormulaOver { area, text } => {
                keep.range(*area, formula_over::before_its_group(text.clone(), *area))
            }
            // The master's row is kept, so that the write reads what the
            // master carries, and its group's range swept.
            Form::Group { area, text, .. } => {
                keep.cell(cell.row());
                match area {
                    Some(area) => {
                        keep.range(*area, group_write::before_its_group(cell, text.clone()))
                    }
                    None => Ok(()),
                }
            }
        }
    }

    /// The edits this write wants made, named by the part each lands in.
    ///
    /// `others` is what the batch's other operations name, which a promotion
    /// and a group write ask about.
    pub(super) fn edits<R: Read + Seek>(
        self,
        others: Others,
        sheets: &Sheets,
        opened: &mut Opened<R>,
    ) -> Result<Asked> {
        let CellWrite { at, licensed, form } = self;
        match form {
            Form::Cell(written) => cell_written(at, &written, licensed, None, sheets, opened),
            Form::Promotion(written) => {
                let named = others.named.in_part(&at.part);
                cell_written(at, &written, licensed, Some(named), sheets, opened)
            }
            Form::RangeClear(area) => range::cleared(at, area, licensed, opened),
            Form::Block { area, fields } => block::written(fields, at, area, licensed, opened),
            Form::FormulaOver { area, text } => {
                formula_over::written(text, at, area, licensed, opened)
            }
            Form::Group { group, area, text } => {
                group_write::written(text, &group, at, area, licensed, others, opened)
            }
        }
    }
}
