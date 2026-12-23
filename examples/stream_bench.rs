//! The benchmark ADR-0010 sets the walker: a sheet of tens of millions of
//! cells, built in code, read the way `cells --formulas --strings` reads it,
//! and then read by `formulas`.
//!
//! ```text
//! cargo build --release --example stream_bench
//! /usr/bin/time -l target/release/examples/stream_bench DIRECTORY [ROWS] [RUN]
//! ```
//!
//! It writes `stream-bench.xlsx` into `DIRECTORY`, which must exist and
//! should be somewhere scratch: never inside the repository. The package is
//! one sheet of `ROWS` rows (875,000 unless given) of 24 cells each, so 21
//! million occupied cells by default: six columns of numbers, one of shared
//! strings, and seventeen of formulas, which are shared-formula children but
//! for a master at the head of every block of 65,536 rows, a few hundred
//! masters in all. The sheet is written into the container as it is made,
//! row by row, so neither it nor the package is ever whole in memory.
//!
//! It then opens the package and walks the sheet once, on one thread,
//! keeping what `cells --formulas --strings` keeps, the cells holding a
//! formula or a string, and prints the time, the megabytes of sheet XML and
//! the rate, beside the rate ADR-0010 sets. Peak memory is the process's resident set, which is what
//! `/usr/bin/time -l` reports around the whole run; nothing is measured from
//! inside. The cells kept are counted rather than held, because what this
//! measures is the read, not the answer: the answer a verb builds of every
//! cell it reports grows with the cells reported, walker or no walker.
//!
//! The `formulas` run is the verb itself, answer and all, rendered as the
//! JSON it writes: its answer is one row per distinct formula, seventeen
//! here, so it holds the two figures with the answer included.
//!
//! The `answer` and `answer-text` runs are `cells --formulas --strings`
//! itself, answer and all (#77): every kept cell is held and rendered, as
//! the JSON a pipe gets or as the tab-separated rows, through the path the
//! binary writes stdout by, into a sink that counts the bytes. They print
//! the cells answered; the resident peak `/usr/bin/time -l` reports, divided
//! by that, is the bytes of peak memory per reported cell. Neither runs
//! unless asked for, since at the default size the answer is tens of
//! millions of cells: pass `ROWS` with them, such as 50,000.
//!
//! The `write` run is ADR-0012's: one `set` of a cell in the middle of the
//! sheet, written in place through the batch as the verb writes it, both
//! passes and the deflate, and it prints the time and the rate over the
//! whole of it. The resident peak `/usr/bin/time -l` reports is the peak of
//! the write, which ADR-0012 holds to 200 MB whatever the sheet's size.
//!
//! The `clear` and `clear-dry` runs are #99's write: the package is built
//! with a calc chain naming every formula, and the first two columns of
//! formulas, shared formulas filled down the whole sheet, are
//! cleared in one batch with the licence to take formulas out, so the range
//! is swept and the chain streams. `clear` writes it in place, both passes
//! and the deflate; `clear-dry` is the first pass alone, as a dry run. Each
//! prints the time and the rate over the whole of it, which ADR-0012 records
//! as the floor writes are held to.
//!
//! `RUN` is `cells`, `formulas`, `answer`, `answer-text`, `write`, `clear` or
//! `clear-dry` for one alone, which is how to read the peak of one; `cells`
//! and `formulas` both run when it is not given.
//!
//! An example rather than a test, so that CI never runs it.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use xlsplice::batch::{self, Batch, Destination, Detail, Operation, WriteType};
use xlsplice::cells::Filter;
use xlsplice::package::Package;
use xlsplice::render::render_to;
use xlsplice::verb::{self, Trace};
use xlsplice::walk::{self, CellElement, RowElement, Visit, Walked};
use xlsplice::worksheet::StoredType;
use xlsplice::{JsonStyle, OutputMode};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

/// The rate ADR-0010 sets, in megabytes of sheet XML a second per core.
const TARGET: f64 = 100.0;

/// Cells to a row: six numbers, a shared string, seventeen formulas.
const NUMBERS: u32 = 6;
const FORMULAS: u32 = 17;
const PER_ROW: u32 = NUMBERS + 1 + FORMULAS;

/// Rows in each shared-formula group; each group's first row is its master.
const GROUP: u32 = 65_536;

/// Distinct shared strings.
const STRINGS: u32 = 1_000;

const SHEET: &str = "xl/worksheets/sheet1.xml";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(directory) = args.next().map(PathBuf::from) else {
        eprintln!(
            "usage: stream_bench DIRECTORY [ROWS] \
             [cells|formulas|answer|answer-text|write|clear|clear-dry]"
        );
        return ExitCode::FAILURE;
    };
    let rows = match args.next().map(|rows| rows.parse::<u32>()) {
        None => 875_000,
        Some(Ok(rows)) if rows > 0 => rows,
        Some(_) => {
            eprintln!("ROWS is a whole number of rows");
            return ExitCode::FAILURE;
        }
    };
    let run = args.next();
    let (cells, formulas, answered) = match run.as_deref() {
        None => (true, true, None),
        Some("cells") => (true, false, None),
        Some("formulas") => (false, true, None),
        Some("answer") => (false, false, Some(OutputMode::new(true, false))),
        Some("answer-text") => (false, false, Some(OutputMode::new(false, false))),
        Some("write" | "clear" | "clear-dry") => (false, false, None),
        Some(_) => {
            eprintln!(
                "RUN is `cells`, `formulas`, `answer`, `answer-text`, `write`, `clear` or \
                 `clear-dry`"
            );
            return ExitCode::FAILURE;
        }
    };
    let writes = run.as_deref() == Some("write");
    let clears = match run.as_deref() {
        Some("clear") => Some(false),
        Some("clear-dry") => Some(true),
        _ => None,
    };
    let path = directory.join("stream-bench.xlsx");
    let started = Instant::now();
    let bytes = match build(&path, rows, clears.is_some()) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("cannot write {}: {err}", path.display());
            return ExitCode::FAILURE;
        }
    };
    println!(
        "built {} rows, {} cells, {:.1} MB of sheet XML, in {:.1} s",
        rows,
        u64::from(rows) * u64::from(PER_ROW),
        megabytes(bytes),
        started.elapsed().as_secs_f64()
    );
    let cells = match cells {
        true => read(&path, bytes),
        false => Ok(()),
    };
    let formulas = match formulas {
        true => cells.and_then(|()| distinct(&path, bytes)),
        false => cells,
    };
    let answered = match answered {
        Some(mode) => formulas.and_then(|()| answer(&path, rows, mode)),
        None => formulas,
    };
    let answered = match writes {
        true => answered.and_then(|()| write(&path, bytes, rows)),
        false => answered,
    };
    let answered = match clears {
        Some(dry_run) => answered.and_then(|()| clear(&path, bytes, rows, dry_run)),
        None => answered,
    };
    match answered {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("cannot read {}: {err}", path.display());
            ExitCode::FAILURE
        }
    }
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / 1_000_000.0
}

/// Write the package, with a calc chain naming every formula where
/// `chained`, and say how many bytes its sheet holds.
fn build(path: &Path, rows: u32, chained: bool) -> std::io::Result<u64> {
    let mut zip = ZipWriter::new(BufWriter::new(File::create(path)?));
    let options = SimpleFileOptions::default().compression_level(Some(1));
    let (types, rels) = match chained {
        true => (
            CONTENT_TYPES.replace("</Types>", CHAIN_TYPE),
            WORKBOOK_RELS.replace("</Relationships>", CHAIN_RELATIONSHIP),
        ),
        false => (CONTENT_TYPES.to_owned(), WORKBOOK_RELS.to_owned()),
    };
    for (part, text) in [
        ("[Content_Types].xml", types),
        ("_rels/.rels", ROOT_RELS.to_owned()),
        ("xl/workbook.xml", WORKBOOK.to_owned()),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/sharedStrings.xml", shared_strings()),
    ] {
        zip.start_file(part, options)?;
        zip.write_all(text.as_bytes())?;
    }
    zip.start_file(SHEET, options)?;
    let mut written = 0u64;
    let mut put = |zip: &mut ZipWriter<_>, text: &str| -> std::io::Result<()> {
        written += text.len() as u64;
        zip.write_all(text.as_bytes())
    };
    put(&mut zip, HEAD)?;
    let mut row = String::new();
    for r in 1..=rows {
        row.clear();
        row.push_str(&format!(r#"<row r="{r}">"#));
        for column in 0..PER_ROW {
            let a1 = format!("{}{r}", column_name(column));
            match column {
                c if c < NUMBERS => {
                    row.push_str(&format!(r#"<c r="{a1}"><v>{}.25</v></c>"#, r + c))
                }
                c if c == NUMBERS => {
                    row.push_str(&format!(r#"<c r="{a1}" t="s"><v>{}</v></c>"#, r % STRINGS))
                }
                c => {
                    let group = (r - 1) / GROUP * FORMULAS + (c - NUMBERS - 1);
                    let value = f64::from(r) * 2.5;
                    if (r - 1) % GROUP == 0 {
                        let last = (r - 1 + GROUP).min(rows);
                        let name = column_name(c);
                        row.push_str(&format!(
                            r#"<c r="{a1}"><f t="shared" ref="{a1}:{name}{last}" si="{group}">A{r}*2+B{r}</f><v>{value}</v></c>"#
                        ));
                    } else {
                        row.push_str(&format!(
                            r#"<c r="{a1}"><f t="shared" si="{group}"/><v>{value}</v></c>"#
                        ));
                    }
                }
            }
        }
        row.push_str("</row>");
        put(&mut zip, &row)?;
    }
    put(&mut zip, "</sheetData></worksheet>")?;
    if chained {
        // Every formula, a row at a time, the first entry alone naming its
        // sheet, as Excel writes the chain of a workbook of one sheet.
        zip.start_file("xl/calcChain.xml", options)?;
        zip.write_all(CHAIN_HEAD.as_bytes())?;
        let mut entries = String::new();
        for r in 1..=rows {
            entries.clear();
            for column in NUMBERS + 1..PER_ROW {
                let a1 = format!("{}{r}", column_name(column));
                match (r, column) {
                    (1, c) if c == NUMBERS + 1 => {
                        entries.push_str(&format!(r#"<c r="{a1}" i="1"/>"#))
                    }
                    _ => entries.push_str(&format!(r#"<c r="{a1}"/>"#)),
                }
            }
            zip.write_all(entries.as_bytes())?;
        }
        zip.write_all(b"</calcChain>")?;
    }
    zip.finish()?.flush()?;
    Ok(written)
}

/// The column letters of a zero-based column, which here is under 26.
fn column_name(column: u32) -> char {
    char::from(b'A' + column as u8)
}

fn shared_strings() -> String {
    let items: String = (0..STRINGS)
        .map(|index| format!("<si><t>string {index}</t></si>"))
        .collect();
    format!(
        r#"<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="{STRINGS}" uniqueCount="{STRINGS}">{items}</sst>"#
    )
}

/// What `cells --formulas --strings` keeps, counted: every occupied cell
/// holding a formula or a string, read as the verb reads it.
#[derive(Default)]
struct Kept {
    number: u32,
    column: u32,
    occupied: u64,
    kept: u64,
}

impl Visit for Kept {
    fn wants_cells(&self) -> bool {
        true
    }

    fn row(&mut self, row: &RowElement) -> xlsplice::Result<()> {
        self.number = row.number(self.number)?;
        self.column = 0;
        Ok(())
    }

    fn cell(&mut self, cell: &mut CellElement) -> xlsplice::Result<()> {
        let at = cell.address(self.column, self.number)?;
        self.column = at.column();
        let stored = cell.stored(at)?;
        if stored.raw.is_some() || stored.formula.is_some() {
            self.occupied += 1;
            let string = matches!(
                stored.kind,
                StoredType::Shared | StoredType::InlineString | StoredType::FormulaString
            );
            if stored.formula.is_some() || string {
                self.kept += 1;
            }
        }
        Ok(())
    }
}

/// Walk the sheet of the package at `path`, and report.
fn read(path: &Path, bytes: u64) -> xlsplice::Result<()> {
    let package = Package::open(path)?;
    let mut container = package.opener().open()?;
    let part = container
        .by_name(SHEET)
        .map_err(|err| xlsplice::Error::unreadable(err.to_string()))?;
    let mut kept = Kept::default();
    let started = Instant::now();
    let walked =
        walk::walk(part, &mut kept).map_err(|err| xlsplice::Error::unreadable(err.to_string()))?;
    let seconds = started.elapsed().as_secs_f64();
    match walked {
        Walked::Done { failure: None, .. } => {}
        Walked::Done {
            failure: Some(err), ..
        } => return Err(err),
        Walked::Tree => {
            return Err(xlsplice::Error::internal(
                "the walker left the sheet to the tree",
            ));
        }
    }
    println!(
        "walked {} occupied cells, kept {}, {:.1} MB of sheet XML, in {:.2} s on one thread: {:.0} MB/s (target: at least {TARGET:.0} MB/s per core)",
        kept.occupied,
        kept.kept,
        megabytes(bytes),
        seconds,
        megabytes(bytes) / seconds
    );
    Ok(())
}

/// Read the sheet's distinct formulas as `formulas --json` does, opening
/// the package and rendering the answer, and report.
fn distinct(path: &Path, bytes: u64) -> xlsplice::Result<()> {
    let started = Instant::now();
    let answer = verb::formulas(path, &["Bench".to_owned()], &Trace::Off);
    let rendered = xlsplice::render(answer, OutputMode::Json(JsonStyle::Compact));
    let seconds = started.elapsed().as_secs_f64();
    if rendered.exit != 0 {
        return Err(xlsplice::Error::internal(rendered.stderr));
    }
    let answer: serde_json::Value = serde_json::from_str(&rendered.stdout)
        .map_err(|err| xlsplice::Error::internal(err.to_string()))?;
    let rows = &answer["sheets"][0]["formulas"];
    let counted: u64 = rows
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["count"].as_u64())
        .sum();
    println!(
        "formulas answered {} distinct formulas counting {} cells, {} bytes of JSON, {:.1} MB of sheet XML, in {:.2} s on one thread: {:.0} MB/s (target: at least {TARGET:.0} MB/s per core)",
        rows.as_array().map_or(0, Vec::len),
        counted,
        rendered.stdout.len(),
        megabytes(bytes),
        seconds,
        megabytes(bytes) / seconds
    );
    Ok(())
}

/// Write one number into the cell of the first column in the middle row,
/// in place, as `set` does, and report.
fn write(path: &Path, bytes: u64, rows: u32) -> xlsplice::Result<()> {
    let target = format!("Bench!A{}", rows / 2 + 1);
    let started = Instant::now();
    let report = batch::run(
        path,
        &Batch::of(Operation::Set {
            target: Some(target.clone()),
            range: None,
            group: None,
            write_type: WriteType::Number,
            value: Some("7".to_owned()),
            csv: None,
            replace_formula: false,
            promote: false,
        }),
        &Destination::InPlace,
        false,
        &xlsplice::batch::Progress::OFF,
    )?;
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "wrote {target}, changing {:?}, {:.1} MB of sheet XML, in {:.2} s, both passes and the deflate: {:.0} MB/s",
        report.parts.changed,
        megabytes(bytes),
        seconds,
        megabytes(bytes) / seconds
    );
    Ok(())
}

/// Clear the first two columns of formulas, shared formulas filled down the whole
/// sheet, in one batch licensed to take formulas out, as `clear` does, and
/// report: in place, or as a dry run where `dry_run`.
fn clear(path: &Path, bytes: u64, rows: u32, dry_run: bool) -> xlsplice::Result<()> {
    let range = format!(
        "Bench!{}1:{}{rows}",
        column_name(NUMBERS + 1),
        column_name(NUMBERS + 2)
    );
    let started = Instant::now();
    let report = batch::run(
        path,
        &Batch::of(Operation::Clear {
            target: None,
            range: Some(range.clone()),
            replace_formula: true,
        }),
        &Destination::InPlace,
        dry_run,
        &xlsplice::batch::Progress::OFF,
    )?;
    let seconds = started.elapsed().as_secs_f64();
    let cleared = match &report.operations[0].detail {
        Detail::Range(cleared) => Some(cleared),
        _ => None,
    };
    println!(
        "cleared {range}{}, {} cells and {} formulas, changing {:?}, {:.1} MB of sheet XML, in {:.2} s, {}: {:.0} MB/s",
        if dry_run { " as a dry run" } else { "" },
        cleared.map_or(0, |cleared| cleared.cells),
        cleared.map_or(0, |cleared| cleared.formulas),
        report.parts.changed,
        megabytes(bytes),
        seconds,
        if dry_run {
            "the first pass alone"
        } else {
            "both passes and the deflate"
        },
        megabytes(bytes) / seconds
    );
    Ok(())
}

/// A stream that keeps nothing and counts what it was given.
#[derive(Default)]
struct Counted(u64);

impl Write for Counted {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Answer `cells --formulas --strings` over the sheet as the binary does
/// down a pipe in `mode`, and report.
fn answer(path: &Path, rows: u32, mode: OutputMode) -> xlsplice::Result<()> {
    let started = Instant::now();
    let filter = Filter {
        formulas: true,
        strings: true,
        areas: Vec::new(),
    };
    let answer = verb::cells_in(path, &["Bench".to_owned()], &filter, false, &Trace::Off);
    let (mut stdout, mut stderr) = (Counted::default(), Counted::default());
    let exit = render_to(answer, mode, &mut stdout, &mut stderr)
        .map_err(|err| xlsplice::Error::internal(err.to_string()))?;
    let seconds = started.elapsed().as_secs_f64();
    if exit != 0 || stderr.0 != 0 {
        return Err(xlsplice::Error::internal("the answer failed"));
    }
    let cells = u64::from(rows) * u64::from(FORMULAS + 1);
    println!(
        "answered {cells} cells, {} bytes of {}, {:.1} bytes a cell, in {:.2} s: divide the maximum resident set size by {cells} for the bytes of peak memory per reported cell",
        stdout.0,
        match mode {
            OutputMode::Json(_) => "JSON",
            OutputMode::Text(_) => "rows",
        },
        stdout.0 as f64 / cells as f64,
        seconds
    );
    Ok(())
}

const HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#;

const CHAIN_HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<calcChain xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#;

const CHAIN_TYPE: &str = r#"<Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/></Types>"#;

const CHAIN_RELATIONSHIP: &str = r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/></Relationships>"#;

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;

const WORKBOOK: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Bench" sheetId="1" r:id="rId1"/></sheets></workbook>"#;

const WORKBOOK_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#;
