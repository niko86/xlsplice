//! What a run does when the reader of its stdout stops reading (#171).
//!
//! `xlsplice … | head` is the case: `head` takes what it wants and closes the
//! pipe, and the next write to it fails with a broken pipe. Rust ignores
//! SIGPIPE, so the process is not killed by the signal; the write returns
//! `EPIPE`, and what xlsplice does with that is what these hold it to. The
//! run's outcome was decided before its answer was written, so only the
//! answer is lost: the exit code is the run's own, and stderr says nothing
//! about the pipe.
//!
//! These spawn, because a closed pipe exists only between processes. They
//! close it in two ways, without a shell, so that they run the same on Linux
//! and on macOS. [`reading`] reads a few bytes and then drops its end, which
//! is what `head` does; the answer it is given is longer than a pipe holds on
//! either system (64 KiB), so the child is still writing when the end goes.
//! [`into_closed_pipe`] hands the child a pipe whose reading end is already
//! closed, for an answer too short to outrun a reader, so that even its first
//! write meets the broken pipe.

mod support;

use std::io::Read;
use std::process::{Command, Output, Stdio};

use support::binary::{crash_probe, stderr};
use support::container::{SHEET1, part_text};
use support::workspace::{Copied, copy_of};

/// The binary with `args`, its stdin empty and its stderr captured.
fn xlsplice(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xlsplice"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    command
}

/// Run `command` with stdout piped, read ten bytes of it, close the pipe, and
/// wait for the child.
///
/// Stderr is drained on a thread of its own while stdout is read, so a child
/// that says more on stderr than a pipe holds before its tenth byte on stdout
/// fails the test on what it said rather than hanging it.
fn reading(mut command: Command) -> Output {
    let mut child = command
        .stdout(Stdio::piped())
        .spawn()
        .expect("the binary under test must be runnable");
    let mut on_stderr = child.stderr.take().expect("stderr was piped");
    let stderr = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        on_stderr
            .read_to_end(&mut bytes)
            .expect("the child's stderr must be readable");
        bytes
    });
    let mut stdout = child.stdout.take().expect("stdout was piped");
    let mut first = [0u8; 10];
    stdout
        .read_exact(&mut first)
        .expect("the child must write at least ten bytes");
    drop(stdout);
    Output {
        status: child
            .wait()
            .expect("the child must finish and be waited for"),
        stdout: first.to_vec(),
        stderr: stderr.join().expect("the stderr reader must not panic"),
    }
}

/// Run `command` with a stdout no one will ever read: a pipe whose reading
/// end is closed before the child starts.
fn into_closed_pipe(mut command: Command) -> Output {
    let (reader, writer) = std::io::pipe().expect("a pipe must be available");
    drop(reader);
    command
        .stdout(writer)
        .output()
        .expect("the binary under test must be runnable")
}

/// A copy of the feature fixture, and a batch of 8,000 `set`s of a number to
/// `Inputs!B1001:B9000` beside it, whose answer is 256,000 bytes in text and
/// more under `--json`: four times what a pipe holds.
fn large_batch(label: &str) -> (Copied, String) {
    let package = copy_of(label, "feature.xlsx");
    let operations: Vec<String> = (1001..=9000)
        .map(|row| {
            format!(r#"{{"op":"set","target":"Inputs!B{row}","type":"number","value":"7"}}"#)
        })
        .collect();
    let batch = package.workspace().file(
        "batch.json",
        format!("[{}]", operations.join(",")).as_bytes(),
    );
    (package, batch.display().to_string())
}

/// What a crashed or aborted run would have said is the reason a test failed,
/// so it is in the message.
fn says(out: &Output) -> String {
    format!("status {:?}, stderr: {}", out.status, stderr(out))
}

#[test]
fn a_dry_run_in_text_whose_reader_stops_exits_zero_and_says_nothing() {
    let (package, batch) = large_batch("closed-text");
    let file = package.display().to_string();

    let out = reading(xlsplice(&["apply", &file, &batch, "--dry-run"]));

    assert_eq!(out.status.code(), Some(0), "{}", says(&out));
    assert_eq!(stderr(&out), "");
}

#[test]
fn a_dry_run_under_json_whose_reader_stops_exits_zero_and_says_nothing() {
    let (package, batch) = large_batch("closed-json");
    let file = package.display().to_string();

    let out = reading(xlsplice(&["apply", &file, &batch, "--dry-run", "--json"]));

    assert_eq!(out.status.code(), Some(0), "{}", says(&out));
    assert_eq!(stderr(&out), "");
}

/// The refusal's envelope goes to stdout under `--json`, and the refusal is
/// still what the run exits with when no one reads it.
#[test]
fn a_refusal_under_json_into_a_closed_pipe_exits_four() {
    let package = copy_of("closed-refusal", "feature.xlsx");
    let file = package.display().to_string();

    let out = into_closed_pipe(xlsplice(&[
        "set",
        &file,
        "Inputs!D1",
        "9",
        "--type",
        "number",
        "--json",
    ]));

    assert_eq!(out.status.code(), Some(4), "{}", says(&out));
    assert_eq!(stderr(&out), "");
}

/// The package lands before the answer is written, so a write whose answer
/// no one reads has still written, and exits as a write that has.
#[test]
fn a_write_into_a_closed_pipe_lands_and_exits_zero() {
    let package = copy_of("closed-write", "feature.xlsx");
    let file = package.display().to_string();

    let out = into_closed_pipe(xlsplice(&[
        "set",
        &file,
        "Inputs!A1",
        "42.5",
        "--type",
        "number",
    ]));

    assert_eq!(out.status.code(), Some(0), "{}", says(&out));
    assert_eq!(stderr(&out), "");
    assert!(
        part_text(&package, SHEET1).contains(r#"<c r="A1"><v>42.5</v></c>"#),
        "the write landed"
    );
}

/// A real panic under `--json` puts its envelope on stdout. With stdout
/// closed the hook still exits with the crash's code rather than panicking
/// inside itself and aborting, and still reports the crash on stderr.
#[test]
fn a_crash_under_json_into_a_closed_pipe_exits_one_and_reports_on_stderr() {
    let mut probe = Command::new(crash_probe());
    probe
        .arg("--json")
        .stdin(Stdio::null())
        .stderr(Stdio::piped());

    let out = into_closed_pipe(probe);

    assert_eq!(out.status.code(), Some(1), "{}", says(&out));
    assert!(
        stderr(&out).starts_with("error: internal error at "),
        "{}",
        says(&out)
    );
}
