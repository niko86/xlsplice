//! What `--verbose` says while a batch runs (#169): a line ending each of
//! ADR-0012's phases with how long it took, and between them a line saying
//! how far a phase has got, at most once per interval.
//!
//! The phases are opening the package, deciding the batch (the first pass,
//! which is all a dry run does) and writing the result (the second). Only the
//! line ending a phase carries a time, and the time is a measurement, so these
//! tests hold every word of a line and match only its number by pattern.

mod support;

use std::time::Duration;

use support::binary::{exit_code, run, stderr};
use support::container::SHEET1;
use support::library::op;
use support::workspace::Workspace;
use xlsplice::batch::{self, Batch, Destination, Progress, WriteType};
use xlsplice::verb::Trace;

/// A batch setting `count` cells of `Inputs` to numbers, none of which the
/// feature fixture holds, so every one of them changes the sheet.
fn numbers(count: u32) -> String {
    let operations: Vec<String> = (1..=count)
        .map(|row| {
            format!(r#"{{"op":"set","target":"Inputs!Z{row}","value":"{row}","type":"number"}}"#)
        })
        .collect();
    format!("[{}]", operations.join(","))
}

/// `line` with the time it ends with, `in 0.01 s`, made `in <t> s`, so that a
/// test holds the words and not the measurement. A line that ends with no
/// time comes back as it was.
fn untimed(line: &str) -> String {
    let Some((words, seconds)) = line.rsplit_once(" in ") else {
        return line.to_owned();
    };
    let Some(number) = seconds.strip_suffix(" s") else {
        return line.to_owned();
    };
    let digits = |part: &str| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit());
    match number.split_once('.') {
        Some((whole, tenths)) if digits(whole) && digits(tenths) => format!("{words} in <t> s"),
        _ => line.to_owned(),
    }
}

/// What `xlsplice -v apply` said on stderr, every line's time made `<t>`.
fn said(args: &[&str]) -> Vec<String> {
    let out = run(args);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
    stderr(&out).lines().map(untimed).collect()
}

#[test]
fn a_write_under_verbose_ends_each_of_its_three_phases_with_its_time() {
    let workspace = Workspace::new("verbose-write");
    let package = workspace.copy_of("feature.xlsx");
    let batch = workspace.file("batch.json", numbers(2).as_bytes());
    let package = package.to_str().unwrap();

    let lines = said(&["-v", "apply", package, batch.to_str().unwrap()]);

    assert_eq!(
        lines[2..],
        [
            format!("writing Inputs!Z1, Inputs!Z2 in {package}"),
            "opened the package in <t> s".to_owned(),
            "decided 2 operations in <t> s".to_owned(),
            format!("wrote {package} in <t> s"),
            format!("1 part(s) changed: {SHEET1}"),
        ],
        "{lines:#?}"
    );
}

#[test]
fn a_dry_run_under_verbose_opens_and_decides_and_writes_nothing() {
    let workspace = Workspace::new("verbose-dry-run");
    let package = workspace.copy_of("feature.xlsx");
    let batch = workspace.file("batch.json", numbers(1).as_bytes());
    let package = package.to_str().unwrap();

    let lines = said(&["-v", "apply", package, batch.to_str().unwrap(), "--dry-run"]);

    assert_eq!(
        lines[2..],
        [
            format!("writing Inputs!Z1 in {package} (dry run)"),
            "opened the package in <t> s".to_owned(),
            "decided 1 operation in <t> s".to_owned(),
            format!("1 part(s) changed: {SHEET1}"),
        ],
        "{lines:#?}"
    );
}

/// A batch that changes nothing, written in place, leaves the package's bytes
/// as they were (ADR-0003), and the phase that would have written it says so
/// rather than claiming a write.
#[test]
fn a_batch_changing_nothing_in_place_says_it_wrote_nothing() {
    let workspace = Workspace::new("verbose-unchanged");
    let package = workspace.copy_of("feature.xlsx");
    let batch = workspace.file("batch.json", br#"[{"op":"clear","target":"Inputs!Z1"}]"#);
    let package = package.to_str().unwrap();

    let lines = said(&["-v", "apply", package, batch.to_str().unwrap()]);

    assert_eq!(
        lines[lines.len() - 2],
        "wrote nothing, since no part changed, in <t> s",
        "{lines:#?}"
    );
}

/// The envelope is the answer, and `--verbose` moves only stderr: stdout is
/// the same bytes with it or without it.
#[test]
fn verbose_leaves_the_json_envelope_byte_for_byte_as_it_was() {
    let workspace = Workspace::new("verbose-json");
    let package = workspace.copy_of("feature.xlsx");
    let batch = workspace.file("batch.json", numbers(3).as_bytes());
    let to = workspace.dir().join("out.xlsx");
    let args = [
        "apply",
        package.to_str().unwrap(),
        batch.to_str().unwrap(),
        "--json",
        "--out",
        to.to_str().unwrap(),
    ];

    let without = run(&args);
    let with = run(&[&["-v"], &args[..]].concat());

    assert_eq!(exit_code(&without), 0, "{}", stderr(&without));
    assert_eq!(exit_code(&with), 0, "{}", stderr(&with));
    assert!(
        stderr(&with).contains("decided 3 operations in "),
        "{}",
        stderr(&with)
    );
    assert_eq!(without.stdout, with.stdout);
}

/// A progress line comes only once a phase has run for the interval since the
/// last line, and a batch this small is done long before two seconds: every
/// line `-v` says is one that ends a phase, or one of the lines it said before
/// this change.
#[test]
fn a_short_batch_says_no_line_of_progress() {
    let workspace = Workspace::new("verbose-short");
    let package = workspace.copy_of("feature.xlsx");
    let batch = workspace.file("batch.json", numbers(50).as_bytes());

    let lines = said(&[
        "-v",
        "apply",
        package.to_str().unwrap(),
        batch.to_str().unwrap(),
    ]);

    assert_eq!(lines.len(), 7, "{lines:#?}");
    assert!(
        !lines
            .iter()
            .any(|line| line.starts_with("deciding") || line.starts_with("writing:")),
        "{lines:#?}"
    );
}

/// With an interval of nothing, every point a phase reports from is past it,
/// so the lines of progress the interval holds back are all said: deciding
/// says which operation it is resolving, then which it has reached and the
/// part that one writes into, then that it is settling the batch; writing says
/// which part it is writing and how much of it is written.
#[test]
fn progress_is_said_by_each_phase_once_its_interval_has_passed() {
    let workspace = Workspace::new("progress-every");
    let package = workspace.copy_of("feature.xlsx");
    let said = std::cell::RefCell::new(Vec::new());
    let sink = |line: &str| said.borrow_mut().push(line.to_owned());
    let trace = Trace::To(&sink);
    let batch = Batch {
        operations: vec![
            op::writing("Inputs!Z1", WriteType::Number, "1"),
            op::writing("Inputs!Z2", WriteType::Number, "2"),
        ],
    };

    batch::run(
        &package,
        &batch,
        &Destination::InPlace,
        false,
        &Progress::every(&trace, Duration::ZERO),
    )
    .expect("the batch is written");

    let said: Vec<String> = said.borrow().iter().map(|line| untimed(line)).collect();
    for line in [
        "deciding: resolving 1 of 2 operations".to_owned(),
        "deciding: resolving 2 of 2 operations".to_owned(),
        format!("deciding: 1 of 2 operations ({SHEET1})"),
        format!("deciding: 2 of 2 operations ({SHEET1})"),
        "deciding: settling the batch".to_owned(),
        format!("writing: {SHEET1}, 0 kB of it so far"),
    ] {
        assert!(said.contains(&line), "{line:?} not in {said:#?}");
    }
}

/// A part is written a piece at a time, and a line of progress written after
/// the first piece says how much of the part is behind it, so that a long
/// write into one part can be seen moving. The sheet here holds one cell of
/// two megabytes of letters in no order deflate can shorten much, and the
/// compressor takes in only as much as fills its output buffer at a time, so
/// the part is written in more than one piece.
#[test]
fn writing_says_how_much_of_its_part_it_has_written() {
    let workspace = Workspace::new("progress-written");
    let mut seed: u32 = 1;
    let text: String = (0..2_000_000)
        .map(|_| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            char::from(b'a' + (seed >> 16) as u8 % 26)
        })
        .collect();
    let package = workspace.sheet_package(
        "large.xlsx",
        "",
        &format!(r#"<c r="A1" t="inlineStr"><is><t>{text}</t></is></c>"#),
    );
    let said = std::cell::RefCell::new(Vec::new());
    let sink = |line: &str| said.borrow_mut().push(line.to_owned());
    let trace = Trace::To(&sink);

    batch::run(
        &package,
        &Batch {
            operations: vec![op::writing("Inputs!B2", WriteType::Number, "1")],
        },
        &Destination::InPlace,
        false,
        &Progress::every(&trace, Duration::ZERO),
    )
    .expect("the batch is written");

    let said = said.into_inner();
    let written: Vec<&String> = said
        .iter()
        .filter(|line| line.starts_with("writing: "))
        .collect();
    assert_eq!(
        written.first().map(|line| line.as_str()),
        Some(format!("writing: {SHEET1}, 0 kB of it so far").as_str()),
        "{said:#?}"
    );
    assert!(
        written
            .iter()
            .any(|line| line.ends_with(" MB of it so far")),
        "{said:#?}"
    );
}
