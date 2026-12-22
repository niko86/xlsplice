//! Surgical edits to Excel packages.
//!
//! The library is where the work happens, the verbs included: the `xlsplice`
//! binary in front of it parses arguments, calls a [`verb`], and writes what
//! comes back. Anything that is not a process can call the same verb.
//!
//! Underneath everything is the contract every command speaks: the typed
//! [`Error`] whose stable code maps to a frozen exit code, and the JSON
//! [`Envelope`] that is the one document a `--json` invocation writes to
//! stdout. At the top of it, a verb comes back with an [`Answer`], and
//! [`render()`] turns that into the bytes of the two streams and the code to
//! exit with, so the whole contract can be observed without a process. Between
//! the two sit the reading layers: a [`package`] of parts joined by
//! [`relationships`], the [`workbook`] model over one of them, the
//! [`worksheet`] and [`strings`] parts a cell's content is spread across, the
//! [`walk`] that streams a worksheet part for the verbs that only read one,
//! and [`cells`], [`merged`], [`validations`] and [`formulas`], where an
//! operand becomes an answer, a formula's text put in R1C1 form by [`r1c1`] where it is asked
//! for. Both paths point at a cell through [`target`], which is where an
//! operand becomes a part and a cell.
//! The write path runs the other way: a [`batch`] of operations answers with
//! the edits it wants made to each part, and the package is rebuilt around
//! them. A worksheet part it writes into is read and written in
//! [`two_passes`] over it, the first by the same walker the read verbs use,
//! so a write holds no more of a sheet than the rows it writes into. A
//! _block_ is kept off a table's header row by what [`tables`] reads of it.
//!
//! See `CONTEXT.md` for the vocabulary, `docs/adr/README.md` for the decisions.

// The docs are written for whoever maintains xlsplice, and link the private
// items they explain. CI builds them with `--document-private-items`, where
// those links resolve, and refuses any other warning.
#![allow(rustdoc::private_intra_doc_links)]

pub mod answer;
pub mod array_formulas;
pub mod atomic;
pub mod batch;
pub mod calc_chain;
pub mod calculation;
pub mod cells;
pub mod crash;
pub mod csv;
pub mod date;
pub mod declared;
pub mod diff;
pub mod envelope;
pub mod error;
pub mod formulas;
pub mod help;
pub mod merged;
pub mod package;
pub mod progress;
pub mod properties;
pub mod r1c1;
pub mod reference;
pub mod relationships;
pub mod render;
pub mod splice;
pub mod strings;
pub mod styles;
pub mod sweep;
pub mod tables;
pub mod target;
pub mod two_passes;
pub mod unused_strings;
pub mod validations;
pub mod verb;
pub mod walk;
pub mod wanted;
pub mod workbook;
pub mod worksheet;
pub mod xml;

pub use answer::Answer;
pub use envelope::{Envelope, JsonStyle, SCHEMA_VERSION};
pub use error::{EXIT_SUCCESS, Error, ErrorCode, Result};
pub use render::{OutputMode, Rendered, TextStyle, render};
