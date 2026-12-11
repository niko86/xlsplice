//! No committed package carries identity (#62).
//!
//! A committed fixture is the one way identifying content reaches this public
//! repository. Excel stamps the saving user into `docProps`, and a real
//! package can carry an e-mail address or a home directory in a cell, a
//! defined name or its VBA project. So every `.xlsx`, `.xlsm`, `.xltx` and
//! `.xltm` under `tests/` is opened and refused, by package and part, when
//!
//! - `docProps/core.xml` has a non-empty `dc:creator` or `cp:lastModifiedBy`,
//!   or `docProps/app.xml` a non-empty `Company` or `Manager`;
//! - any part holds an e-mail-shaped string, or a path with a `\Users\` or
//!   `/Users/` segment: Excel on Windows writes the first, on macOS the second.
//!
//! The packages are found by walking `tests/` on disk rather than by asking
//! git, so a package added later is covered before it is ever committed, and
//! the suite needs nothing but the checkout.
//!
//! Every part is read as bytes, once as single-byte text and once as UTF-16LE
//! at both alignments, because a VBA project's `dir` stream records reference
//! paths in both. What is not seen: most streams of a VBA project are
//! MS-OVBA-compressed, and compression can split a string so that no run of
//! its bytes is left whole. Reading the decompressed streams is not this
//! check's job.
//!
//! One path is let through, in one part of one fixture, until #65 takes it
//! out: see [`allowed`].

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use support::container::{SHARED_STRINGS, WORKBOOK, parts};
use support::workspace::{Workspace, fixture};

/// What to do instead, said once at the end of every refusal.
const INSTEAD: &str = "Build a fixture by hand, in code, as tests/support/workspace.rs does, \
                       and leave docProps out.";

/// Every package under `tests/`, by walking the directory.
fn committed_packages() -> Vec<PathBuf> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        let entries = fs::read_dir(dir)
            .unwrap_or_else(|err| panic!("{} must be readable: {err}", dir.display()));
        for entry in entries {
            let path = entry.expect("an entry of the directory").path();
            let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if path.is_dir() {
                walk(&path, found);
            } else if ["xlsx", "xlsm", "xltx", "xltm"]
                .iter()
                .any(|kind| extension.eq_ignore_ascii_case(kind))
            {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests"),
        &mut found,
    );
    found.sort();
    found
}

/// The refusal for `packages`, or `None` when none of them carries identity.
fn refusal(packages: &[PathBuf]) -> Option<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut lines = Vec::new();
    for package in packages {
        let shown = package.strip_prefix(root).unwrap_or(package).display();
        for part in parts(package) {
            for what in refused(package, &part.path, &part.bytes) {
                lines.push(format!("  {shown}: {}: {what}", part.path));
            }
        }
    }
    (!lines.is_empty()).then(|| {
        format!(
            "a committed package carries identity:\n{}\n{INSTEAD}",
            lines.join("\n")
        )
    })
}

/// What in one part of `package` names somebody, less the one allowance.
fn refused(package: &Path, part: &str, bytes: &[u8]) -> Vec<String> {
    identity_in(part, bytes)
        .into_iter()
        .filter(|finding| !allowed(package, part, finding))
        .map(|finding| finding.what)
        .collect()
}

/// One thing in a part that names somebody.
struct Finding {
    /// What it is, as the refusal says it.
    what: String,
    /// When it is a path: the path, and the reading it was found in.
    path: Option<(String, &'static str)>,
}

/// The one known exception, which #65 removes.
///
/// `macros.xlsm` was saved by Excel on a Mac, and its VBA project records
/// where that Excel keeps the Microsoft Forms type library: a path under the
/// saving user's home directory, in UTF-16LE. Taking it out is a part edit to
/// a VBA project, and that is #65. Until it lands this one path is let
/// through and nothing else: only in that package, only in that part, only in
/// that reading, and only with a single directory between `/Users/` and the
/// rest. That directory's name is not written here.
fn allowed(package: &Path, part: &str, finding: &Finding) -> bool {
    const FORMS: &str =
        "/Library/Containers/com.microsoft.Excel/Data/Library/Preferences/MSForms.exd";
    let Some((path, reading)) = &finding.path else {
        return false;
    };
    let home = path
        .strip_prefix("/Users/")
        .and_then(|rest| rest.strip_suffix(FORMS));
    package == fixture("macros.xlsm")
        && part == "xl/vbaProject.bin"
        && *reading == "as UTF-16LE"
        && home.is_some_and(|home| !home.is_empty() && !home.contains('/'))
}

/// What in one part names somebody, one finding each.
fn identity_in(part: &str, bytes: &[u8]) -> Vec<Finding> {
    let mut found = Vec::new();
    let fields: &[&str] = match part {
        "docProps/core.xml" => &["creator", "lastModifiedBy"],
        "docProps/app.xml" => &["Company", "Manager"],
        _ => &[],
    };
    if !fields.is_empty() {
        let text = String::from_utf8_lossy(bytes);
        let document = roxmltree::Document::parse(&text)
            .unwrap_or_else(|err| panic!("{part} must be XML: {err}"));
        for node in document.descendants().filter(|node| node.is_element()) {
            let name = node.tag_name().name();
            let value = node.text().unwrap_or("").trim();
            if fields.contains(&name) && !value.is_empty() {
                let what = format!("{name} is \"{value}\"");
                found.push(Finding { what, path: None });
            }
        }
    }
    for (reading, text) in readings(bytes) {
        if let Some(address) = email_in(&text) {
            let what = format!("an e-mail address, {address}, {reading}");
            found.push(Finding { what, path: None });
        }
        let folded = text.to_ascii_lowercase();
        for segment in [r"\users\", "/users/"] {
            for (at, _) in folded.match_indices(segment) {
                // A VBA reference ends its path at `#`, and markup ends one
                // at a quote or a bracket.
                let path: String = text[at..]
                    .chars()
                    .take_while(|c| !"\0\"'<>#".contains(*c))
                    .collect();
                let what = format!("a path, {path}, {reading}");
                found.push(Finding {
                    what,
                    path: Some((path, reading)),
                });
            }
        }
    }
    found
}

/// The ASCII text in `bytes`, read three ways: one byte to a character, and
/// two bytes to a character starting at an even and at an odd offset. Anything
/// that is not printable ASCII becomes `\0`, which no pattern crosses.
fn readings(bytes: &[u8]) -> [(&'static str, String); 3] {
    let narrow = |byte: u8| match byte {
        b' '..=b'~' => char::from(byte),
        _ => '\0',
    };
    let wide = |offset: usize| -> String {
        bytes[offset.min(bytes.len())..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[low, high]| match high {
                0 => narrow(low),
                _ => '\0',
            })
            .collect()
    };
    [
        (
            "as single-byte text",
            bytes.iter().map(|b| narrow(*b)).collect(),
        ),
        ("as UTF-16LE", wide(0)),
        ("as UTF-16LE at an odd offset", wide(1)),
    ]
}

/// The first e-mail-shaped string in `text`: a local part, `@`, and a domain
/// of at least two labels whose last is two letters or more.
fn email_in(text: &str) -> Option<&str> {
    let local = |c: char| c.is_ascii_alphanumeric() || "._%+-".contains(c);
    let domain = |c: char| c.is_ascii_alphanumeric() || ".-".contains(c);
    text.match_indices('@').find_map(|(at, _)| {
        let start = text[..at].rfind(|c| !local(c)).map_or(0, |i| i + 1);
        let end = text[at + 1..]
            .find(|c| !domain(c))
            .map_or(text.len(), |i| at + 1 + i);
        let host = text[at + 1..end].trim_end_matches('.');
        let tld = host.rsplit_once('.').map(|(_, tld)| tld)?;
        (start < at && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
            .then(|| &text[start..at + 1 + host.len()])
    })
}

/// The feature package with `part` holding `text`, built in `workspace`.
fn feature_with(workspace: &Workspace, part: &str, text: &str) -> PathBuf {
    let base = workspace.feature_package("base.xlsx");
    workspace
        .like("built.xlsx", &base)
        .with_part(part, text)
        .written()
}

#[test]
fn no_committed_package_carries_identity() {
    let packages = committed_packages();
    for name in [
        "plain.xlsx",
        "feature.xlsx",
        "dated-row.xlsx",
        "macros.xlsm",
    ] {
        assert!(
            packages.contains(&fixture(name)),
            "the walk of tests/ must find {name}, or it is not looking where the fixtures are"
        );
    }
    if let Some(refusal) = refusal(&packages) {
        panic!("{refusal}");
    }
}

#[test]
fn a_populated_creator_is_refused_by_package_and_part() {
    let workspace = Workspace::new("hygiene-creator");
    let core = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>Synthetic Author</dc:creator><cp:lastModifiedBy></cp:lastModifiedBy></cp:coreProperties>"#;
    let package = feature_with(&workspace, "docProps/core.xml", core);
    let refusal = refusal(&[package]).expect("a populated creator must be refused");
    assert!(refusal.contains("built.xlsx: docProps/core.xml: creator is \"Synthetic Author\""));
    assert!(
        !refusal.contains("lastModifiedBy"),
        "an empty field is clean"
    );
    assert!(refusal.ends_with(INSTEAD));
}

#[test]
fn an_email_address_in_a_shared_string_is_refused_by_package_and_part() {
    let workspace = Workspace::new("hygiene-email");
    let strings = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1" uniqueCount="1"><si><t>Ask someone@example.com.</t></si></sst>"#;
    let package = feature_with(&workspace, SHARED_STRINGS, strings);
    let refusal = refusal(&[package]).expect("an e-mail address must be refused");
    assert!(refusal.contains(&format!(
        "built.xlsx: {SHARED_STRINGS}: an e-mail address, someone@example.com, as single-byte text"
    )));
    assert!(refusal.ends_with(INSTEAD));
}

#[test]
fn a_windows_home_directory_is_refused_by_package_and_part() {
    let workspace = Workspace::new("hygiene-windows-path");
    let base = workspace.feature_package("base.xlsx");
    let workbook = support::container::part_text(&base, WORKBOOK).replace(
        "<sheets>",
        r#"<x15ac:absPath xmlns:x15ac="http://schemas.microsoft.com/office/spreadsheetml/2010/11/ac" url="C:\Users\example-user\Documents\"/><sheets>"#,
    );
    let package = workspace
        .like("built.xlsx", &base)
        .with_part(WORKBOOK, &workbook)
        .written();
    let refusal = refusal(&[package]).expect("a home directory must be refused");
    assert!(refusal.contains(&format!(
        r"built.xlsx: {WORKBOOK}: a path, \Users\example-user\Documents\, as single-byte text"
    )));
    assert!(refusal.ends_with(INSTEAD));
}

#[test]
fn a_utf16_home_directory_in_a_binary_part_is_refused_by_package_and_part() {
    let workspace = Workspace::new("hygiene-utf16-path");
    // One byte ahead, so the path sits at an odd offset as a stream's
    // record can, and NULs either side, as a binary part has them.
    let wide: String = "/Users/example-user/Library/"
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .map(char::from)
        .collect();
    let project = format!("\u{1}\0\0{wide}\0\0");
    let package = workspace
        .like("built.xlsm", &fixture("macros.xlsm"))
        .with_part("xl/vbaProject.bin", &project)
        .written();
    let refusal = refusal(&[package]).expect("a UTF-16LE home directory must be refused");
    assert!(refusal.contains(
        "built.xlsm: xl/vbaProject.bin: a path, /Users/example-user/Library/, \
         as UTF-16LE at an odd offset"
    ));
    assert!(
        !refusal.contains("as single-byte text"),
        "the NULs between its characters hide it from a single-byte reading"
    );
    assert!(refusal.ends_with(INSTEAD));
}

/// `text` as UTF-16LE bytes.
fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

#[test]
fn the_allowance_lets_through_the_forms_path_of_macros_xlsm_and_nothing_else() {
    const FORMS: &str =
        "/Library/Containers/com.microsoft.Excel/Data/Library/Preferences/MSForms.exd";
    let here = fixture("macros.xlsm");
    let project = support::container::part(&here, "xl/vbaProject.bin").bytes;
    assert!(
        !identity_in("xl/vbaProject.bin", &project).is_empty()
            && refused(&here, "xl/vbaProject.bin", &project).is_empty(),
        "the allowance must have the fixture's own path to let through, and let it; \
         once #65 has taken that path out, remove the allowance"
    );

    // Four more paths in the same part, each one step outside the allowance:
    // another path, another depth, another alignment, another reading.
    let mut grown = project;
    grown.resize(grown.len().next_multiple_of(2) + 2, 0);
    let other = "/Users/example-user/Documents/".to_owned();
    let nested = format!("/Users/example-user/nested{FORMS}");
    let forms = format!("/Users/example-user{FORMS}");
    for text in [&other, &nested] {
        grown.extend(utf16(text));
        grown.extend([0, 0]);
    }
    grown.push(0);
    grown.extend(utf16(&forms));
    grown.extend([0, 0, 0]);
    grown.extend(forms.bytes());
    grown.push(0);

    let refused = refused(&here, "xl/vbaProject.bin", &grown);
    let expected = [
        format!("a path, {other}, as UTF-16LE"),
        format!("a path, {nested}, as UTF-16LE"),
        format!("a path, {forms}, as UTF-16LE at an odd offset"),
        format!("a path, {forms}, as single-byte text"),
    ];
    for line in &expected {
        assert!(
            refused.contains(line),
            "{line} must still be refused: {refused:?}"
        );
    }
    assert_eq!(refused.len(), expected.len(), "{refused:?}");
}

#[test]
fn the_allowance_does_not_follow_the_forms_path_into_another_package() {
    let workspace = Workspace::new("hygiene-allowance-elsewhere");
    // The same name in another directory: the allowance is for one package.
    let copy = workspace.copy_of("macros.xlsm");
    let refusal = refusal(&[copy]).expect("the same path elsewhere must be refused");
    assert!(refusal.contains("macros.xlsm: xl/vbaProject.bin: a path, /Users/"));
    assert!(refusal.contains("/Preferences/MSForms.exd, as UTF-16LE\n"));
}
