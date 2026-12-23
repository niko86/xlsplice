//! A write to a worksheet part takes two passes over the part (ADR-0012).
//!
//! The first decides everything and writes nothing; the second copies the
//! part into the rebuilt package with what the first decided applied, and
//! decides nothing. These are the promises that split makes: a package that
//! changes between the two is not written over, and what the two passes write
//! is what the tree, the way every write was made before them, writes.

mod support;

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::Command;

use support::binary::{self, exit_code, json};
use support::container::{SHARED_STRINGS, SHEET1, assert_same_bytes, part_text};
use support::library::op::{blanking, clearing, writing};
use support::workspace::{self, Workspace};
use xlsplice::ErrorCode;
use xlsplice::batch::{self, Batch, Destination, WritePath, WriteType};
use xlsplice::reference::Cell;

/// The first pass read one package and the second finds another where it
/// was: the second pass's edits are byte ranges of a part that is no longer
/// there, so it fails as `internal`, and what is at the path stays what the
/// other writer left.
#[test]
fn a_package_changed_between_the_passes_fails_as_internal_and_is_left_untouched() {
    let package = workspace::copy_of("changed-between", "plain.xlsx");
    let decided = batch::decide(
        &package,
        &Batch::of(writing("Sheet1!A2", WriteType::Number, "7")),
        WritePath::TwoPasses,
        &xlsplice::batch::Progress::OFF,
    )
    .expect("the write is decided");

    // Another writer saves the package in place while the first pass's
    // decisions wait: the same package, with its first sheet's cell A3 put
    // differently, so the sheet's part has another size and another CRC.
    let other = Workspace::new("changed-between-other");
    let changed = other
        .like("other.xlsx", &package)
        .with_part(
            SHEET1,
            &part_text(&package, SHEET1).replace("<v>-3</v>", "<v>-33</v>"),
        )
        .written();
    fs::write(
        &package,
        fs::read(&changed).expect("the other package reads"),
    )
    .expect("the other writer writes");

    let Err(err) = decided.write(&Destination::InPlace, &xlsplice::batch::Progress::OFF) else {
        panic!("a package changed between the passes is not written over");
    };

    assert_eq!(err.code(), ErrorCode::Internal, "{err}");
    assert_same_bytes(&changed, &package);
}

/// What is unused is a question about the whole of every sheet as the batch
/// leaves it. The first pass keeps only the rows a batch writes into, so a
/// sheet it writes into is read again, whole and as the second pass will
/// write it, for the strings its other rows still refer to.
#[test]
fn a_string_a_row_the_batch_does_not_write_into_refers_to_is_not_blanked() {
    let package = workspace::built("strings-elsewhere", |workspace| {
        let plain = workspace::fixture("plain.xlsx");
        let sheet = part_text(&plain, SHEET1).replace(
            r#"<row r="3" spans="1:4" x14ac:dyDescent="0.2"><c r="A3"><v>-3</v></c></row>"#,
            r#"<row r="3" spans="1:4" x14ac:dyDescent="0.2"><c r="A3"><v>-3</v></c></row><row r="9"><c r="A9" t="s"><v>1</v></c></row>"#,
        );
        assert!(sheet.contains(r#"<c r="A9" t="s">"#), "row 9 went in");
        let table = part_text(&plain, SHARED_STRINGS)
            .replace(
                r#"count="1" uniqueCount="1""#,
                r#"count="2" uniqueCount="2""#,
            )
            .replace("</sst>", "<si><t>still shown</t></si></sst>");
        assert!(table.contains("still shown"), "the second string went in");
        workspace
            .like("strings-elsewhere.xlsx", &plain)
            .with_part(SHEET1, &sheet)
            .with_part(SHARED_STRINGS, &table)
            .written()
    });

    let report = batch::run(
        &package,
        &Batch {
            operations: vec![clearing("Sheet1!B1"), blanking()],
        },
        &Destination::InPlace,
        false,
        &xlsplice::batch::Progress::OFF,
    )
    .expect("the batch is applied");

    assert_eq!(
        report.operations[1].detail,
        batch::Detail::Strings(1),
        "hello, and only hello"
    );
    let table = part_text(&package, SHARED_STRINGS);
    assert!(table.contains("<t>still shown</t>"), "{table}");
    assert!(!table.contains("hello"), "{table}");
}

/// ADR-0012's limit, in bytes: a write peaks under it whatever the sheet's
/// size.
const LIMIT: u64 = 200_000_000;

/// ADR-0012's limit: a write peaks under 200 MB of memory whatever the
/// sheet's size. A single-cell write to a sheet built here, of more than
/// twice that much sheet XML, is run as the binary under `/usr/bin/time`,
/// and the peak it reports is held to the limit.
///
/// Measured 2026-12-17 on an Apple M5, through `examples/stream_bench.rs`'s
/// `write` run: 50.6 MB resident at peak for a `set` in the middle of
/// 1,078 MB of sheet XML.
#[test]
#[ignore = "builds and writes 450 MB of sheet XML, which takes minutes in a debug build: \
            cargo test --release --test two_passes -- --ignored"]
fn a_single_cell_write_to_a_sheet_far_larger_than_200_mb_peaks_under_200_mb() {
    let workspace = Workspace::new("far-larger");
    let path = workspace.dir().join("far-larger.xlsx");
    let rows = 1_000_000;
    let written = far_larger(&path, rows, 12, 1, false).expect("the package is written");
    assert!(written > 2 * LIMIT, "{written} bytes of sheet XML");
    let target = format!("Large!A{}", rows / 2);
    let package = path.to_str().expect("a temporary path is text");

    let peak = peak_of(&["set", package, &target, "7", "--type", "number"]);

    eprintln!("a single-cell write to {written} bytes of sheet XML peaked at {peak} bytes");
    assert!(peak < LIMIT, "the write peaked at {peak} bytes");
    let got = binary::run(&["get", package, &target, "--json"]);
    assert_eq!(exit_code(&got), 0);
    assert_eq!(json(&got)["cells"][0]["value"], 7, "{}", json(&got));
}

/// The same limit for the write #99 is about: two columns of shared formulas
/// filled down a million rows, two million formulas with their calc chain
/// entries, cleared in one batch. The range is swept, and the chain streams,
/// a third column of formulas left in it with every entry leaning on one
/// taken out.
#[test]
#[ignore = "builds and writes 600 MB of sheet XML, which takes minutes in a debug build: \
            cargo test --release --test two_passes -- --ignored"]
fn a_range_clear_of_shared_formulas_filled_down_a_million_rows_peaks_under_200_mb() {
    let workspace = Workspace::new("filled-down");
    let path = workspace.dir().join("filled-down.xlsx");
    let rows = 1_000_000;
    let written = far_larger(&path, rows, 12, 3, true).expect("the package is written");
    assert!(written > 2 * LIMIT, "{written} bytes of sheet XML");
    let package = path.to_str().expect("a temporary path is text");
    let range = format!("Large!M1:N{rows}");

    let peak = peak_of(&["clear", package, &range, "--replace-formula"]);

    eprintln!("a clear of {range} in {written} bytes of sheet XML peaked at {peak} bytes");
    assert!(peak < LIMIT, "the clear peaked at {peak} bytes");
    let middle = format!("M{}:O{}", rows / 2, rows / 2);
    let got = binary::run(&[
        "cells",
        package,
        "Large",
        "--formulas",
        "--ranges",
        &middle,
        "--json",
    ]);
    assert_eq!(exit_code(&got), 0, "{}", json(&got));
    let cells = &json(&got)["sheets"][0]["cells"];
    assert_eq!(
        cells.as_array().map(Vec::len),
        Some(1),
        "only O is left holding a formula: {cells}"
    );
    assert_eq!(cells[0]["cell"], format!("O{}", rows / 2), "{cells}");
}

/// The same limit for a block (#121): a sheet built here holding 100,000
/// rows of 80 numbers, written over by a block of 100,000 rows of 80 numbers
/// from a CSV file, which is read in both passes and never held whole.
#[test]
#[ignore = "builds 100,000 rows of 80 cells and a CSV file of as many, which takes minutes in \
            a debug build: cargo test --release --test two_passes -- --ignored"]
fn a_block_of_100_000_rows_of_80_numbers_peaks_under_200_mb() {
    let workspace = Workspace::new("block");
    let path = workspace.dir().join("block.xlsx");
    let (rows, columns) = (100_000, 80);
    let written = far_larger(&path, rows, columns, 0, false).expect("the package is written");
    let csv = workspace.dir().join("block.csv");
    let mut file = BufWriter::new(File::create(&csv).expect("the CSV is created"));
    let mut line = String::new();
    for r in 1..=rows {
        line.clear();
        for column in 1..=columns {
            if column > 1 {
                line.push(',');
            }
            line.push_str(&format!("{}.5", r + column));
        }
        line.push('\n');
        file.write_all(line.as_bytes()).expect("the CSV is written");
    }
    file.flush().expect("the CSV is written");
    let package = path.to_str().expect("a temporary path is text");
    let values = csv.to_str().expect("a temporary path is text");

    let started = std::time::Instant::now();
    let peak = peak_of(&[
        "set", package, "Large!A1", "--csv", values, "--type", "number",
    ]);

    eprintln!(
        "a block of {rows} rows of {columns} numbers over {written} bytes of sheet XML peaked at \
         {peak} bytes and took {:.1} s",
        started.elapsed().as_secs_f64()
    );
    assert!(peak < LIMIT, "the block peaked at {peak} bytes");
    let middle = format!("Large!CB{}", rows / 2);
    let got = binary::run(&["get", package, &middle, "--json"]);
    assert_eq!(exit_code(&got), 0);
    assert_eq!(
        json(&got)["cells"][0]["value"],
        f64::from(rows / 2 + 80) + 0.5,
        "{}",
        json(&got)
    );
}

/// The same limit for a block that puts in every row it writes (#122): a
/// sheet built here holding ten rows of twelve numbers, and a block of
/// 100,000 rows of 80 numbers from a CSV file written below them, every row
/// of it one the sheet does not hold. The rows put in are written as the
/// second pass passes the sheet data's end, and never held.
///
/// Measured 2026-12-17 on an Apple M5, in release: 52.1 MB resident at peak,
/// and 4.6 s for the whole command.
#[test]
#[ignore = "builds a CSV file of 100,000 rows of 80 numbers and writes as many rows into a \
            sheet, which takes minutes in a debug build: \
            cargo test --release --test two_passes -- --ignored"]
fn a_block_of_100_000_rows_of_80_numbers_into_rows_the_sheet_does_not_hold_peaks_under_200_mb() {
    let workspace = Workspace::new("block-inserted");
    let path = workspace.dir().join("block-inserted.xlsx");
    let (held, rows, columns) = (10, 100_000, 80);
    far_larger(&path, held, 12, 0, false).expect("the package is written");
    let csv = workspace.dir().join("block.csv");
    let mut file = BufWriter::new(File::create(&csv).expect("the CSV is created"));
    let mut line = String::new();
    for r in 1..=rows {
        line.clear();
        for column in 1..=columns {
            if column > 1 {
                line.push(',');
            }
            line.push_str(&format!("{}.5", r + column));
        }
        line.push('\n');
        file.write_all(line.as_bytes()).expect("the CSV is written");
    }
    file.flush().expect("the CSV is written");
    let package = path.to_str().expect("a temporary path is text");
    let values = csv.to_str().expect("a temporary path is text");
    let target = format!("Large!A{}", held + 1);

    let started = std::time::Instant::now();
    let peak = peak_of(&["set", package, &target, "--csv", values, "--type", "number"]);

    eprintln!(
        "a block of {rows} rows of {columns} numbers put in below {held} rows peaked at {peak} \
         bytes and took {:.1} s",
        started.elapsed().as_secs_f64()
    );
    assert!(peak < LIMIT, "the block peaked at {peak} bytes");
    let middle = format!("Large!CB{}", held + rows / 2);
    let got = binary::run(&["get", package, &middle, "--json"]);
    assert_eq!(exit_code(&got), 0);
    assert_eq!(
        json(&got)["cells"][0]["value"],
        f64::from(rows / 2 + 80) + 0.5,
        "{}",
        json(&got)
    );
}

/// Run the binary with `args` under `/usr/bin/time`, and answer the peak of
/// its resident memory, in bytes, once it has succeeded.
fn peak_of(args: &[&str]) -> u64 {
    let (flag, unit) = match cfg!(target_os = "macos") {
        true => ("-l", 1),
        false => ("-v", 1024),
    };
    let out = Command::new("/usr/bin/time")
        .arg(flag)
        .arg(env!("CARGO_BIN_EXE_xlsplice"))
        .args(args)
        .output()
        .expect("/usr/bin/time runs");

    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = String::from_utf8_lossy(&out.stderr);
    report
        .lines()
        .find(|line| {
            line.to_ascii_lowercase()
                .contains("maximum resident set size")
        })
        .and_then(|line| {
            line.split(|ch: char| !ch.is_ascii_digit())
                .find(|digits| !digits.is_empty())
        })
        .and_then(|digits| digits.parse::<u64>().ok())
        .map(|peak| peak * unit)
        .unwrap_or_else(|| panic!("/usr/bin/time reports a peak: {report}"))
}

/// Write a package of one sheet, Large, of `rows` rows of `numbers` numbers
/// and `formulas` columns after them of shared formulas, each filled down the
/// whole sheet as one group, into the container as it is made, and say how
/// many bytes of sheet XML it holds. Where `chained`, a calc chain names
/// every formula, a row at a time, the first entry alone naming its sheet,
/// as Excel writes a chain of one sheet.
fn far_larger(
    path: &Path,
    rows: u32,
    numbers: u32,
    formulas: u32,
    chained: bool,
) -> std::io::Result<u64> {
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let mut zip = ZipWriter::new(BufWriter::new(File::create(path)?));
    let options = SimpleFileOptions::default().compression_level(Some(1));
    let (chain_type, chain_rel) = match chained {
        true => (
            r#"<Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/>"#.to_owned(),
            format!(
                r#"<Relationship Id="rId2" Type="{OFFICE}/calcChain" Target="calcChain.xml"/>"#
            ),
        ),
        false => (String::new(), String::new()),
    };
    let letters = |column: u32| {
        let cell = Cell::new(column, 1).expect("a column on the grid").a1();
        cell.trim_end_matches('1').to_owned()
    };
    let columns: Vec<String> = (numbers + 1..=numbers + formulas).map(letters).collect();
    let number_columns: Vec<String> = (1..=numbers).map(letters).collect();
    for (part, text) in [
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/{SHEET1}" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>{chain_type}</Types>"#
            ),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="{RELATIONSHIPS}"><Relationship Id="rId1" Type="{OFFICE}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{NS}" xmlns:r="{OFFICE}"><sheets><sheet name="Large" sheetId="1" r:id="rId1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="{RELATIONSHIPS}"><Relationship Id="rId1" Type="{OFFICE}/worksheet" Target="worksheets/sheet1.xml"/>{chain_rel}</Relationships>"#
            ),
        ),
    ] {
        zip.start_file(part, options)?;
        zip.write_all(text.as_bytes())?;
    }
    zip.start_file(SHEET1, options)?;
    let mut written = 0;
    let mut put = |zip: &mut ZipWriter<_>, text: &str| {
        written += text.len() as u64;
        zip.write_all(text.as_bytes())
    };
    put(&mut zip, &format!(r#"<worksheet xmlns="{NS}"><sheetData>"#))?;
    let mut row = String::new();
    for r in 1..=rows {
        row.clear();
        row.push_str(&format!(r#"<row r="{r}">"#));
        for column in &number_columns {
            row.push_str(&format!(r#"<c r="{column}{r}"><v>{r}.25</v></c>"#));
        }
        for (group, column) in columns.iter().enumerate() {
            match r {
                1 => row.push_str(&format!(
                    r#"<c r="{column}1"><f t="shared" ref="{column}1:{column}{rows}" si="{group}">A1*2+B1</f><v>2.75</v></c>"#
                )),
                _ => row.push_str(&format!(
                    r#"<c r="{column}{r}"><f t="shared" si="{group}"/><v>1</v></c>"#
                )),
            }
        }
        row.push_str("</row>");
        put(&mut zip, &row)?;
    }
    put(&mut zip, "</sheetData></worksheet>")?;
    if chained {
        zip.start_file("xl/calcChain.xml", options)?;
        zip.write_all(format!(r#"<calcChain xmlns="{NS}">"#).as_bytes())?;
        let mut entries = String::new();
        for r in 1..=rows {
            entries.clear();
            for column in &columns {
                match (r, *column == columns[0]) {
                    (1, true) => entries.push_str(&format!(r#"<c r="{column}1" i="1"/>"#)),
                    _ => entries.push_str(&format!(r#"<c r="{column}{r}"/>"#)),
                }
            }
            zip.write_all(entries.as_bytes())?;
        }
        zip.write_all(b"</calcChain>")?;
    }
    zip.finish()?.flush()?;
    Ok(written)
}
