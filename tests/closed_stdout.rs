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
//! [`closed_pipe`] is a pipe whose reading end is closed before the child
//! starts, for an answer too short to outrun a reader, so that even its first
//! write meets the broken pipe.

mod support;

use std::io::Read;
use std::process::{Command, Output, Stdio};

use support::binary::{crash_into, drain, run, stderr};
use support::container::{SHEET1, part_text};
use support::workspace::{Copied, copy_of};

/// What a pipe holds on Linux and on macOS, which an answer read by
/// [`reading`] must be longer than.
const PIPE_HOLDS: usize = 64 * 1024;

/// The binary with `args`, its stdin empty and its stderr captured.
fn command(args: &[&str]) -> Command {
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
    let stderr = drain(child.stderr.take().expect("stderr was piped"));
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

/// A pipe no one will ever read: its reading end is closed before it is
/// handed to the child.
fn closed_pipe() -> Stdio {
    let (reader, writer) = std::io::pipe().expect("a pipe must be available");
    drop(reader);
    writer.into()
}

/// Run `command` with [`closed_pipe`] for its stdout.
fn into_closed_pipe(mut command: Command) -> Output {
    command
        .stdout(closed_pipe())
        .output()
        .expect("the binary under test must be runnable")
}

/// A copy of the feature fixture, and a batch of 8,000 `set`s of a number to
/// `Inputs!B1001:B9000` beside it, whose dry run answers with more than a
/// pipe holds in either mode.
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

/// The premise of the two tests that read and then close: an answer that a
/// pipe holds whole is written before the reader closes, and they would pass
/// whatever a broken pipe did.
#[test]
fn the_large_batch_answers_with_more_than_a_pipe_holds() {
    let (package, batch) = large_batch("closed-premise");
    let file = package.display().to_string();

    for json in [&[][..], &["--json"][..]] {
        let out = run(&[&["apply", &file, &batch, "--dry-run"][..], json].concat());
        assert_eq!(out.status.code(), Some(0), "{}", says(&out));
        assert!(
            out.stdout.len() > 2 * PIPE_HOLDS,
            "{json:?}: {}",
            out.stdout.len()
        );
    }
}

#[test]
fn a_dry_run_in_text_whose_reader_stops_exits_zero_and_says_nothing() {
    let (package, batch) = large_batch("closed-text");
    let file = package.display().to_string();

    let out = reading(command(&["apply", &file, &batch, "--dry-run"]));

    assert_eq!(out.status.code(), Some(0), "{}", says(&out));
    assert_eq!(stderr(&out), "");
}

#[test]
fn a_dry_run_under_json_whose_reader_stops_exits_zero_and_says_nothing() {
    let (package, batch) = large_batch("closed-json");
    let file = package.display().to_string();

    let out = reading(command(&["apply", &file, &batch, "--dry-run", "--json"]));

    assert_eq!(out.status.code(), Some(0), "{}", says(&out));
    assert_eq!(stderr(&out), "");
}

/// The refusal's envelope goes to stdout under `--json`, and the refusal is
/// still what the run exits with when no one reads it.
#[test]
fn a_refusal_under_json_into_a_closed_pipe_exits_four() {
    let package = copy_of("closed-refusal", "feature.xlsx");
    let file = package.display().to_string();

    let out = into_closed_pipe(command(&[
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

/// A refusal in text puts its error on stderr. A closed stderr is not the
/// reader of the answer stopping, so the run does not end as if the error had
/// been said: it is reported as a failure to write, as before #171.
#[test]
fn a_refusal_in_text_into_a_closed_stderr_is_not_taken_for_a_closed_stdout() {
    let package = copy_of("closed-stderr", "feature.xlsx");
    let file = package.display().to_string();

    let out = Command::new(env!("CARGO_BIN_EXE_xlsplice"))
        .args(["set", &file, "Inputs!D1", "9", "--type", "number"])
        .stdin(Stdio::null())
        .stderr(closed_pipe())
        .output()
        .expect("the binary under test must be runnable");

    assert_ne!(out.status.code(), Some(4), "{:?}", out.status);
}

/// The package lands before the answer is written, so a write whose answer
/// no one reads has still written, and exits as a write that has.
#[test]
fn a_write_into_a_closed_pipe_lands_and_exits_zero() {
    let package = copy_of("closed-write", "feature.xlsx");
    let file = package.display().to_string();

    let out = into_closed_pipe(command(&[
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
    let out = crash_into(&["--json"], closed_pipe());

    assert_eq!(out.status.code(), Some(1), "{}", says(&out));
    assert!(
        stderr(&out).starts_with("error: internal error at "),
        "{}",
        says(&out)
    );
}
