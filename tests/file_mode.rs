//! What a write leaves a file's permission bits as (#95).
//!
//! A package can carry names and paths, so a write must never leave it
//! readable by more people than it was. The file a write publishes is a new
//! one renamed over the old, and a new file gets the umask's mode unless
//! something says otherwise; these tests are that something being said.
//!
//! All of them spawn. The mode is the disk's account of what one whole
//! invocation did, and the suite's own process has a umask of its own that an
//! in-process call would share.
//!
//! Unix only: a permission bit is a unix thing, and the other targets keep
//! whatever a new file is given there.

#![cfg(unix)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use support::binary::{exit_code, run, stderr};
use support::workspace::copy_of;

/// The permission bits of the file at `path`, and nothing of its type.
fn mode(path: &Path) -> u32 {
    fs::metadata(path)
        .unwrap_or_else(|err| panic!("{} must be there: {err}", path.display()))
        .permissions()
        .mode()
        & 0o7777
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .unwrap_or_else(|err| panic!("{} must take a mode: {err}", path.display()));
}

/// A `set` that changes `Sheet1!A1`, so that the package is rewritten.
fn set(package: &Path, flags: &[&str]) {
    let mut args = vec![
        "set",
        package.to_str().expect("a UTF-8 path"),
        "Sheet1!A1",
        "7",
        "--type",
        "number",
    ];
    args.extend(flags);
    let out = run(&args);
    assert_eq!(exit_code(&out), 0, "{}", stderr(&out));
}

#[test]
fn a_package_only_its_owner_can_read_stays_that_way_after_a_write_in_place() {
    let package = copy_of("mode-private", "plain.xlsx");
    chmod(&package, 0o600);

    set(&package, &[]);

    assert_eq!(mode(&package), 0o600, "{:o}", mode(&package));
}

/// The mode is kept, not merely narrowed: a package its group may write is
/// one the umask would take that from.
#[test]
fn a_package_its_group_may_write_stays_that_way_after_a_write_in_place() {
    let package = copy_of("mode-group", "plain.xlsx");
    chmod(&package, 0o664);

    set(&package, &[]);

    assert_eq!(mode(&package), 0o664, "{:o}", mode(&package));
}

/// A file already at `--out` is the one being replaced, so its mode is the
/// one that stands, whatever the package read from has.
#[test]
fn a_file_already_at_the_output_keeps_its_own_mode() {
    for (source, existing) in [(0o644, 0o600), (0o600, 0o640)] {
        let package = copy_of(&format!("mode-out-{existing:o}"), "plain.xlsx");
        chmod(&package, source);
        let out = package.beside("out.xlsx");
        fs::write(&out, b"what was there before").expect("a file to replace");
        chmod(&out, existing);

        set(&package, &["--out", out.to_str().expect("a UTF-8 path")]);

        assert_eq!(mode(&out), existing, "{:o}", mode(&out));
        assert_eq!(mode(&package), source, "the source is not written to");
    }
}

/// Nothing at `--out` yet: the new file is a copy of the package with one
/// cell changed, and takes the package's mode as `cp` would give it.
#[test]
fn a_new_output_takes_the_mode_of_the_package_it_was_made_from() {
    for source in [0o600, 0o664] {
        let package = copy_of(&format!("mode-new-{source:o}"), "plain.xlsx");
        chmod(&package, source);
        let out = package.beside("out.xlsx");

        set(&package, &["--out", out.to_str().expect("a UTF-8 path")]);

        assert_eq!(mode(&out), source, "{:o}", mode(&out));
    }
}
