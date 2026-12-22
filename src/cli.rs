//! The command line: clap's definitions, and the one question that must be
//! answered before clap runs.

use std::path::PathBuf;

use clap::builder::{PossibleValue, PossibleValuesParser, TypedValueParser};
use clap::{Parser, Subcommand};

use xlsplice::batch::{Destination, WriteType};
use xlsplice::help::Topic;
use xlsplice::reference::Area;

/// Surgical edits to Excel packages.
#[derive(Debug, Parser)]
// clap offers a `help` subcommand of its own that prints another subcommand's
// help. This one takes a topic instead, because what an agent reading the tool
// for the first time is missing is not a verb's flags — `--help` has those —
// but what everything that comes back means.
#[command(name = "xlsplice", version, about, long_about = None)]
#[command(disable_help_subcommand = true)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,

    #[command(flatten)]
    pub global: GlobalArgs,
}

/// Flags every verb accepts.
#[derive(Debug, clap::Args)]
pub struct GlobalArgs {
    /// Write one JSON envelope on stdout instead of human-readable text. Does
    /// not apply to `--help` or `--version`, which stay text; use the
    /// `version` verb for a version in the envelope.
    #[arg(long, global = true)]
    pub json: bool,

    /// Accepted and does nothing. A run says nothing on stderr unless
    /// `--verbose` asks it to, so there are no diagnostics left to suppress;
    /// the flag stays because it is on the published surface.
    #[arg(long, short, global = true, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Write extra diagnostics: what the command is doing and, for a writing
    /// verb, how long each phase of its batch took and, every few seconds,
    /// how far one has got. Affects stderr only.
    #[arg(long, short, global = true)]
    pub verbose: bool,
}

/// Where a writing verb's result lands: the two flags every one of them
/// takes.
///
/// Declared once and flattened into each writing verb, so that `set`,
/// `clear`, `apply`, `props` and `calc` cannot drift apart in how they spell
/// the same two questions. Not global, because a read verb has no result to
/// land anywhere.
#[derive(Debug, clap::Args)]
pub struct Landing {
    /// Write the result here instead, leaving FILE untouched. An existing
    /// file at this path is replaced.
    #[arg(long, value_name = "PATH")]
    pub out: Option<PathBuf>,

    /// Do everything but put the result anywhere, and report what would
    /// have changed.
    #[arg(long)]
    pub dry_run: bool,
}

impl Landing {
    /// Where the result goes: the path `--out` names, or the package itself.
    pub fn destination(&self) -> Destination {
        Destination::from(self.out.clone())
    }
}

/// What a writing verb may do to a formula in the cell it was pointed at.
///
/// Declared once and flattened into each cell-writing verb, as [`Landing`] is.
/// `apply` does not take it: a batch says it per operation, so that one
/// operation licensing a replacement cannot license another's.
#[derive(Debug, clap::Args)]
pub struct Formulas {
    /// Replace a formula in the target cell, dropping it and taking its calc
    /// chain entry with it. Without this a cell holding a formula is refused,
    /// so that a mis-addressed write cannot silently destroy one. A shared
    /// formula's master is refused even with this while another cell carries
    /// its group, because overwriting it orphans that cell (a batch can ask
    /// to promote another member instead, or give the whole group new text
    /// with a group write), and so is every
    /// cell of an array formula or data table over more than one cell, which
    /// goes only whole.
    /// A range clear or a block takes either whole, when it holds every
    /// cell carrying the master's group or the whole of the array's ref.
    #[arg(long)]
    pub replace_formula: bool,
}

/// Whether a cell-reading verb adds each formula's R1C1 form.
///
/// Declared once and flattened into `get` and `cells`, as [`Landing`] is
/// into the writing verbs, so the two cannot drift apart in how they spell
/// it.
#[derive(Debug, clap::Args)]
pub struct R1c1 {
    /// Add each formula's R1C1 form beside its text, as `r1c1`, and as an
    /// R1C1 column after the others: every reference spelled relative to the
    /// cell holding it, as Excel shows it in R1C1 mode, so every cell of a
    /// fill-down has the same form. A shared formula's child has its
    /// master's. A formula whose text cannot be read through, a data table,
    /// or a child whose master comes after it, has `null`, and the read goes
    /// on.
    #[arg(long = "r1c1")]
    pub on: bool,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List the package's sheets with their state and kind, in workbook order.
    #[command(after_help = "Example:\n  xlsplice sheets book.xlsx")]
    Sheets {
        /// The package to read.
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },

    /// List the package's defined names with their scope, what each refers
    /// to, and the cell each resolves to.
    #[command(after_help = "Example:\n  xlsplice names book.xlsx")]
    Names {
        /// The package to read.
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },

    /// Read cells named by address or defined name, each with whether its
    /// format locks it and hides its formula. To read every cell a sheet
    /// holds, use `cells`.
    #[command(after_help = "Example:\n  xlsplice get book.xlsx Inputs!A1 MergedInput")]
    Get {
        /// The package to read.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The cells to read: `Sheet!A1`, a workbook-scoped defined name, or
        /// `Sheet!Name` for one scoped to a sheet. A name resolves to its
        /// anchor. One result comes back per target, in the order given.
        #[arg(value_name = "TARGET", required = true)]
        targets: Vec<String>,

        #[command(flatten)]
        r1c1: R1c1,
    },

    /// List the occupied cells of one or more sheets: every cell holding a
    /// value or a formula, in the order the sheet holds them, each with
    /// whether its format locks it and hides its formula, and each sheet with
    /// whether it is protected. To read cells by address or defined name, use
    /// `get`.
    ///
    /// `--formulas`, `--strings` and `--ranges` narrow the cells reported,
    /// and only ever drop cells: a cell the sheet does not hold is never a
    /// row, even inside a range. Each sheet's extent is still that of every
    /// occupied cell, whatever the filters keep, so a narrowed answer still
    /// says how far the sheet goes.
    #[command(
        after_help = "Examples:\n  xlsplice cells book.xlsx Inputs\n  xlsplice cells book.xlsx Inputs --formulas --ranges A1:Z50,AB3"
    )]
    Cells {
        /// The package to read.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The sheets to read, by name. One block of cells comes back per
        /// sheet, in the order given.
        #[arg(value_name = "SHEET", required = true)]
        sheets: Vec<String>,

        /// Keep only the cells holding a formula, of any role: plain, a shared
        /// formula's master or child, array, or data table. With `--strings`,
        /// a cell matching either is kept.
        #[arg(long)]
        formulas: bool,

        /// Keep only the cells whose stored type is a string: `s`,
        /// `inlineStr`, or `str`, a formula's string result, so this keeps
        /// such formula cells too. With `--formulas`, a cell matching either
        /// is kept.
        #[arg(long)]
        strings: bool,

        /// Keep only the cells inside at least one of these areas: single
        /// cells or rectangles in A1 form with no sheet name, separated by
        /// commas, such as `A1:Z50,AB3`. The flag may be repeated. The areas
        /// apply to every sheet named, on top of `--formulas` and
        /// `--strings`. An occupied cell inside them is a row; an empty one
        /// is not, though `get` would answer it as `empty`.
        #[arg(long, value_name = "AREAS", value_delimiter = ',', value_parser = area)]
        ranges: Vec<Area>,

        #[command(flatten)]
        r1c1: R1c1,
    },

    /// List the merged areas of one or more sheets, as each sheet declares
    /// them.
    ///
    /// Use it before reading values laid along a row or down a column. A
    /// merged area's value is held in its top-left cell and the other cells
    /// it covers hold nothing, so stepping one cell at a time lands on blanks
    /// inside an area. Each area comes back as an A1 range such as `B2:C3`
    /// beside its anchor, the top-left cell as an address `get` accepts, in
    /// the order the sheet declares them; nothing about the cells inside is
    /// read.
    #[command(after_help = "Example:\n  xlsplice merged book.xlsx Inputs")]
    Merged {
        /// The package to read.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The sheets to read, by name. One block of areas comes back per
        /// sheet, in the order given.
        #[arg(value_name = "SHEET", required = true)]
        sheets: Vec<String>,
    },

    /// List the data validations of one or more sheets, as each sheet
    /// declares them.
    ///
    /// Use it to learn what an input cell accepts before writing to it: a
    /// list's choices, or a number's bounds. Each validation comes back with
    /// its type, operator, formulas, the ranges it covers and whether a blank
    /// passes, as the sheet spells them, and its source: `plain`, or `x14`
    /// for the form Excel 2010 writes, which is where a list drawn from
    /// another sheet goes. Plain ones come first, in the order the sheet
    /// declares them. A formula is not worked out into the values it offers.
    #[command(after_help = "Example:\n  xlsplice validations book.xlsx Inputs")]
    Validations {
        /// The package to read.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The sheets to read, by name. One block of validations comes back
        /// per sheet, in the order given.
        #[arg(value_name = "SHEET", required = true)]
        sheets: Vec<String>,
    },

    /// List the distinct formulas of one or more sheets: one row per R1C1
    /// form, with the first cell holding it and how many cells do.
    ///
    /// Use it to learn what a sheet calculates without reading every cell:
    /// a column filled down a million rows is one row. Two cells whose A1
    /// texts differ but whose R1C1 forms agree, such as `=A1` in B1 and
    /// `=A2` in B2, are one distinct formula. A formula with no R1C1 form is
    /// one of its own, told apart by its text. Rows come in the order each
    /// form is first met in the sheet; a shared formula's child is counted
    /// with its master, under its master's text.
    #[command(after_help = "Example:\n  xlsplice formulas book.xlsx Inputs")]
    Formulas {
        /// The package to read.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The sheets to read, by name. One block of distinct formulas comes
        /// back per sheet, in the order given.
        #[arg(value_name = "SHEET", required = true)]
        sheets: Vec<String>,
    },

    /// Write a value into one cell, named by an address or a defined name,
    /// a formula into one cell or over a range, or a block of values from a
    /// CSV file into the cells from it.
    ///
    /// The cell must not hold a formula. Every part of the package outside
    /// the cell is copied byte for byte.
    ///
    /// With `--type formula`, VALUE is the formula as the cell stores it,
    /// without a leading `=`: text beginning with `=` is refused, and so is
    /// empty text and text with a string, a quoted sheet name or a square
    /// bracket left open. A newer function is given with the `_xlfn.` prefix
    /// Excel stores it with, such as `_xlfn.XLOOKUP`; xlsplice never adds it
    /// and checks nothing else about the formula, so a parenthesis left open,
    /// a trailing operator or an unknown function is written as given. The
    /// cell then holds the formula and no value, and keeps its style. A
    /// formula sets nothing on the workbook: for full calculation when it is
    /// next opened, run `calc --full-calc-on-load` in the same batch with
    /// `apply`.
    ///
    /// A formula written over a range is the formula at the range's top-left
    /// cell, stored as one shared formula: the top-left cell is its master,
    /// and every other cell takes the master's formula moved to its place,
    /// so nothing is shifted here. A range of one cell is a plain formula.
    /// It lands where a block lands, and is refused where a block is.
    #[command(
        after_help = "Examples:\n  xlsplice set book.xlsx Inputs!A1 42 --type number\n  xlsplice set --type formula -- book.xlsx Inputs!D3 A1+A2\n  xlsplice set --type formula -- book.xlsx Inputs!D3:D502 A3+1\n  xlsplice set book.xlsx Inputs!B2 --csv values.csv --type auto"
    )]
    Set {
        /// The package to write. Written in place unless `--out` is given.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The cell to write: `Sheet!A1`, a workbook-scoped defined name, or
        /// `Sheet!Name` for one scoped to a sheet. A name resolves to its
        /// anchor. With `--csv`, the block's top-left cell. With `--type
        /// formula`, a range by address, `Sheet!D3:D502`, to write one
        /// formula over.
        #[arg(value_name = "TARGET")]
        target: String,

        /// The value, read according to `--type`. Not given with `--csv`.
        #[arg(value_name = "VALUE", required_unless_present = "csv")]
        value: Option<String>,

        /// Write a block: the values of this CSV file, a row of it to a row
        /// of the sheet and a field to a cell, into the range whose top-left
        /// cell is TARGET, in place of VALUE. Comma-separated, UTF-8, with
        /// no header row; a quoted field may hold commas, quotes and line
        /// breaks. Each field is the write of its cell under `--type`, and
        /// an empty field clears its cell, keeping its style; a short row
        /// is read as padded with empty fields. A cell the block gives a
        /// value that the sheet does not hold is put in, and its row with it,
        /// as a single write puts one in. A block over a formula is held to
        /// the rules a range clear is. A block covering only part of a
        /// merged area, or any cell of a table's header row, is refused. A
        /// block sets nothing on the workbook: for full calculation when it
        /// is next opened, run `calc --full-calc-on-load` in the same batch
        /// with `apply`.
        #[arg(long, value_name = "PATH", conflicts_with = "value")]
        csv: Option<PathBuf>,

        /// How to read VALUE, or each field of the CSV file, and store it: a
        /// number, text written as an inline string, a boolean or a date;
        /// with `--csv` alone, `auto`, a number where a field reads as one
        /// and text otherwise; with VALUE alone, `formula`, the cell's
        /// formula without its leading `=`.
        #[arg(long = "type", value_name = "TYPE", value_parser = write_type())]
        kind: WriteType,

        #[command(flatten)]
        formulas: Formulas,

        #[command(flatten)]
        landing: Landing,
    },

    /// Empty one cell, named by an address or a defined name, or every cell
    /// of a range.
    ///
    /// The cell keeps its element and its style and loses its value, its type
    /// and any inline string, which is how Excel leaves a cell whose contents
    /// were deleted. A cell holding a formula is refused. A range is the same
    /// clear done to every cell in it: a cell the sheet does not hold is not
    /// put in, and a range holding any formula is refused whole. With
    /// `--replace-formula` a range takes a shared or array formula out whole
    /// where it holds every cell of it, and refuses one it would cut.
    #[command(
        after_help = "Examples:\n  xlsplice clear book.xlsx Inputs!A1\n  xlsplice clear book.xlsx Inputs!B2:D9"
    )]
    Clear {
        /// The package to write. Written in place unless `--out` is given.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The cell to empty: `Sheet!A1`, a workbook-scoped defined name, or
        /// `Sheet!Name` for one scoped to a sheet. A name resolves to its
        /// anchor. Or a range by address, `Sheet!A1:B2`, to empty every cell
        /// in it.
        #[arg(value_name = "TARGET")]
        target: String,

        #[command(flatten)]
        formulas: Formulas,

        #[command(flatten)]
        landing: Landing,
    },

    /// Report whether the workbook recalculates fully when it is opened, or
    /// say that it should.
    ///
    /// With no flag this reads and writes nothing. With
    /// `--full-calc-on-load` it sets the flag, so that Excel works the
    /// workbook's values out again on the way in rather than trusting what
    /// the cache says.
    #[command(after_help = "Example:\n  xlsplice calc book.xlsx --full-calc-on-load")]
    Calc {
        /// The package. Read unless the flag is given; then written in place
        /// unless `--out` is.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// Flag the workbook to recalculate fully when it is next opened.
        #[arg(long)]
        full_calc_on_load: bool,

        #[command(flatten)]
        landing: Landing,
    },

    /// Read, write or take out the package's custom document properties.
    ///
    /// These are the named, typed values a package carries about itself,
    /// alongside the author and the title Excel fills in. A property is
    /// whatever a caller wants to stamp on a package: which template it came
    /// from, when it was filled in, which run produced it.
    #[command(after_help = "Example:\n  xlsplice props get book.xlsx")]
    Props {
        #[command(subcommand)]
        action: PropsAction,
    },

    /// Blank the package's unused strings: the shared strings no cell refers
    /// to.
    #[command(after_help = "Example:\n  xlsplice strings blank book.xlsx")]
    Strings {
        #[command(subcommand)]
        action: StringsAction,
    },

    /// Apply a batch of operations to a package, all of them or none.
    ///
    /// The batch is a JSON array of operations. It is validated whole before
    /// a byte is written and applied whole afterwards, so a failure anywhere
    /// leaves the package as it was, and the failure names the operation it
    /// came from by its place in the array.
    #[command(after_help = "Example:\n  xlsplice apply book.xlsx batch.json --json")]
    Apply {
        /// The package to write. Written in place unless `--out` is given.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The batch: a path to a JSON array of operations, or `-` to read
        /// one from stdin.
        #[arg(value_name = "BATCH")]
        batch: PathBuf,

        #[command(flatten)]
        landing: Landing,
    },

    /// Compare two packages part by part.
    ///
    /// Says of every part whether the two hold it identically, hold it
    /// differently, or whether only one of them holds it at all. Part-level
    /// only: nothing here says what inside a part moved. Neither package is
    /// written to.
    #[command(after_help = "Example:\n  xlsplice diff book.xlsx other.xlsx --exit-code")]
    Diff {
        /// The package to compare from.
        #[arg(value_name = "A")]
        file: PathBuf,

        /// The package to compare to.
        #[arg(value_name = "B")]
        other: PathBuf,

        /// Exit 1 where the two differ, as diff(1) does. Without it the
        /// command exits 0 whether they differ or not, and the answer is
        /// where the difference is read.
        #[arg(long)]
        exit_code: bool,
    },

    /// Explain part of the contract at length: what the JSON envelope
    /// carries, or what the exit codes mean.
    #[command(after_help = "Example:\n  xlsplice help json")]
    Help {
        /// What to explain.
        #[arg(value_name = "TOPIC", value_parser = topic())]
        topic: Topic,
    },

    /// Print the version of xlsplice.
    #[command(after_help = "Example:\n  xlsplice version --json")]
    Version,
}

/// What `props` does.
#[derive(Debug, Subcommand)]
pub enum PropsAction {
    /// List every custom document property with its type and its value, in
    /// the order the package holds them.
    #[command(after_help = "Example:\n  xlsplice props get book.xlsx")]
    Get {
        /// The package to read.
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },

    /// Give a custom document property a value.
    ///
    /// A property of that name is written over, keeping the identifier it
    /// had; one that is not there is added. A package holding no custom
    /// properties at all gets the part they live in, declared as Excel
    /// declares it.
    #[command(
        after_help = "Example:\n  xlsplice props set book.xlsx Stamp.Text hydrated --type text"
    )]
    Set {
        /// The package to write. Written in place unless `--out` is given.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The property, by name. Matched exactly: two names differing in
        /// case are two properties.
        #[arg(value_name = "NAME")]
        name: String,

        /// The value, read according to `--type`.
        #[arg(value_name = "VALUE")]
        value: String,

        /// How to read VALUE and store it. A date is stored as a moment in
        /// UTC rather than as the serial a cell would hold.
        #[arg(long = "type", value_name = "TYPE", value_parser = property_type())]
        kind: WriteType,

        #[command(flatten)]
        landing: Landing,
    },

    /// Take a custom document property out. A property that is not there is
    /// not found.
    #[command(after_help = "Example:\n  xlsplice props unset book.xlsx Stamp.Flag")]
    Unset {
        /// The package to write. Written in place unless `--out` is given.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// The property, by name.
        #[arg(value_name = "NAME")]
        name: String,

        #[command(flatten)]
        landing: Landing,
    },
}

/// What `strings` does.
#[derive(Debug, Subcommand)]
pub enum StringsAction {
    /// Empty every shared string no cell of any worksheet refers to, in
    /// place.
    ///
    /// A cleared or overwritten cell leaves the string it held in the
    /// package's string table, where anyone opening the table can still read
    /// it. Each such item is emptied where it stands, rich text and phonetic
    /// text with it, so no other string moves and no worksheet is written;
    /// the table's `count` becomes the number of cells that refer to it.
    /// Only the shared string table changes: formulas' cached values,
    /// comments, external link caches and document properties are not
    /// touched, so this does not scrub a workbook of text.
    #[command(after_help = "Example:\n  xlsplice strings blank book.xlsx")]
    Blank {
        /// The package to write. Written in place unless `--out` is given.
        #[arg(value_name = "FILE")]
        file: PathBuf,

        #[command(flatten)]
        landing: Landing,
    },
}

/// What `help` accepts: the topics the library carries, under the names and
/// descriptions it gives them, so the help lists them without this module
/// keeping its own copy of them.
fn topic() -> impl TypedValueParser<Value = Topic> {
    PossibleValuesParser::new(
        Topic::ALL.map(|topic| PossibleValue::new(topic.as_str()).help(topic.description())),
    )
    .map(|name| Topic::named(&name).expect("clap offers only the names it was given"))
}

/// What `--type` accepts: the write types the library offers, under the names
/// and descriptions it gives them, so a type outside them is clap's to refuse
/// and the help lists them without this module keeping its own copy of them.
fn write_type() -> impl TypedValueParser<Value = WriteType> {
    offering(WriteType::ALL.to_vec())
}

/// What `props set --type` accepts: the write types, but for `auto`, which
/// is for a block of cells alone, and `formula`, which is for a cell alone.
fn property_type() -> impl TypedValueParser<Value = WriteType> {
    offering(
        WriteType::ALL
            .into_iter()
            .filter(|write_type| !matches!(write_type, WriteType::Auto | WriteType::Formula))
            .collect(),
    )
}

/// A `--type` offering `types`.
fn offering(types: Vec<WriteType>) -> impl TypedValueParser<Value = WriteType> {
    PossibleValuesParser::new(
        types.into_iter().map(|write_type| {
            PossibleValue::new(write_type.as_str()).help(write_type.description())
        }),
    )
    .map(|name| WriteType::named(&name).expect("clap offers only the names it was given"))
}

/// What `--ranges` accepts for each area: a cell or a rectangle in A1 form,
/// read by the same rule as every reference the tool takes, so a malformed
/// one is clap's to refuse before any package is opened.
fn area(text: &str) -> Result<Area, String> {
    Area::parse(text).ok_or_else(|| {
        format!(
            "'{text}' is not an area: give a cell or a rectangle in A1 form, such as B2 or \
             A1:Z50, with no sheet name"
        )
    })
}

/// Whether `--json` appears in `argv` as a flag.
///
/// clap cannot answer this, because a usage error means clap never finished
/// parsing, and a panic may happen before it starts; where clap does finish,
/// its own answer is the one used. Everything after `--` is an operand, not a
/// flag, so the scan stops there, and `--json=...` counts, because that is how
/// clap lexes a long flag even when it goes on to reject the value.
pub fn json_requested<I, S>(argv: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    argv.into_iter()
        .skip(1)
        .take_while(|arg| arg.as_ref() != "--")
        .any(|arg| arg.as_ref() == "--json" || arg.as_ref().starts_with("--json="))
}
