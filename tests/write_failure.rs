//! What a write that fails part way leaves on the disk.
//!
//! A write puts the package straight into the temporary file the rename
//! publishes, part by part, rather than building it whole first (ADR-0012),
//! so a failure can now come after some of it is on the disk. These hold the
//! promise `atomic` makes to every non-zero exit through one whole
//! invocation: the package read is the file it was, byte for byte, and
//! nothing is left beside it.
//!
//! The failure is a part the write never reads, whose entry in the container
//! cannot be found where the container's directory says it is. Nothing looks
//! at it until the rebuild copies it across, and it is the last part in the
//! container, so every part before it has gone into the temporary file by
//! the time the write fails.

mod support;

use std::fs;
use std::io::Cursor;
use std::path::Path;

use support::binary::{exit_code, json, run, stderr};
use support::container::{assert_same_bytes, files_in};
use support::workspace::{Copied, built, fixture};
use zip::ZipArchive;

/// The last part in `plain.xlsx`, which a `set` of `Sheet1!A1` never reads.
const LAST: &str = "docProps/app.xml";

/// A copy of `plain.xlsx` whose last part's local header has lost its
/// signature, so the container opens and every part but that one reads.
fn broken_at_the_end(label: &str) -> Copied {
    built(label, |workspace| {
        let mut bytes = fs::read(fixture("plain.xlsx")).expect("the fixture must be readable");
        let names: Vec<String> = ZipArchive::new(Cursor::new(&bytes))
            .expect("the fixture is a container")
            .file_names()
            .map(str::to_owned)
            .collect();
        let at = {
            let mut archive =
                ZipArchive::new(Cursor::new(&bytes)).expect("the fixture is a container");
            let header = archive
                .by_name(LAST)
                .expect("the fixture holds the part")
                .header_start();
            usize::try_from(header).expect("an offset in a small file")
        };
        assert!(
            names.iter().position(|name| name == LAST) == Some(names.len() - 1),
            "{LAST} must be the last part for the failure to come part way: {names:?}"
        );
        assert_eq!(
            &bytes[at..at + 4],
            b"PK\x03\x04",
            "a local header's signature"
        );
        bytes[at..at + 4].copy_from_slice(b"XXXX");
        workspace.file("plain.xlsx", &bytes)
    })
}

/// A `set` of `Sheet1!A1`, which changes it, so the package is rewritten.
fn set(package: &Path, flags: &[&str]) -> std::process::Output {
    let mut args = vec![
        "set",
        package.to_str().expect("a UTF-8 path"),
        "Sheet1!A1",
        "7",
        "--type",
        "number",
        "--json",
    ];
    args.extend(flags);
    run(&args)
}

#[test]
fn a_write_in_place_that_fails_part_way_leaves_the_package_and_nothing_beside_it() {
    let package = broken_at_the_end("fails-in-place");
    let before = package.beside("before.xlsx");
    fs::copy(&package, &before).expect("a copy to compare against");

    let out = set(&package, &[]);

    assert_eq!(exit_code(&out), 5, "unreadable: {}", stderr(&out));
    let message = json(&out)["error"]["message"].to_string();
    assert!(
        message.contains("part 9 cannot be read"),
        "the failure is the last part's, met as it was copied: {message}"
    );
    assert_same_bytes(&before, &package);
    assert_eq!(
        files_in(package.workspace().dir()),
        ["before.xlsx", "plain.xlsx"],
        "the temporary file must not outlive the failure"
    );
}

#[test]
fn a_write_elsewhere_that_fails_part_way_leaves_nothing_there() {
    let package = broken_at_the_end("fails-out");
    let elsewhere = package.beside("elsewhere.xlsx");

    let out = set(
        &package,
        &["--out", elsewhere.to_str().expect("a UTF-8 path")],
    );

    assert_eq!(exit_code(&out), 5, "unreadable: {}", stderr(&out));
    assert_eq!(
        files_in(package.workspace().dir()),
        ["plain.xlsx"],
        "neither the output nor a temporary file may be left behind"
    );
}
