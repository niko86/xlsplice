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
//!   The folder each system shares between its users, which is nobody's
//!   home, is not refused: `\Users\Public\` on Windows, `/Users/Shared/` on
//!   macOS.
//!
//! The packages are found by walking `tests/` on disk rather than by asking
//! git, so a package added later is covered before it is ever committed, and
//! the suite needs nothing but the checkout.
//!
//! Every part is read as bytes, once as single-byte text and once as UTF-16LE
//! at both alignments, because a VBA project's `dir` stream records reference
//! paths in both. That is not enough for a VBA project: its `dir` stream and
//! each module's source are MS-OVBA-compressed, and compression can split a
//! string so that no run of its bytes is left whole. So a package's VBA
//! project is also opened through vbasplice, and its `dir` and every module's
//! source are read decompressed, the same three ways and under the same
//! rules (#87). A project vbasplice cannot read is refused, since what is
//! not read is not checked.

mod support;

use std::fs;
use std::path::{Path, PathBuf};

use support::container::{SHARED_STRINGS, WORKBOOK, parts};
use support::workspace::{Workspace, fixture};

/// What to do instead, said once at the end of every refusal.
const INSTEAD: &str = "Build a package by hand, in code, as tests/support/workspace.rs does, \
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
            for what in identity_in(&part.path, &part.bytes) {
                lines.push(format!("  {shown}: {}: {what}", part.path));
            }
        }
        for (place, what) in identity_decompressed(package) {
            lines.push(format!("  {shown}: {place}: {what}"));
        }
    }
    (!lines.is_empty()).then(|| {
        format!(
            "a committed package carries identity:\n{}\n{INSTEAD}",
            lines.join("\n")
        )
    })
}

/// What the package's VBA project names once decompressed, one finding each
/// with the part it is in: its `dir` stream and every module's source, each
/// read as a part's raw bytes are. A package without a VBA project gives
/// nothing. One whose project vbasplice cannot read gives that as a finding,
/// because a project that passed unread would pass unchecked.
fn identity_decompressed(package: &Path) -> Vec<(String, String)> {
    let bytes = fs::read(package)
        .unwrap_or_else(|err| panic!("{} must be readable: {err}", package.display()));
    let streams = vbasplice::open(&bytes).and_then(|opened| {
        let vbasplice::Opened::VbaProject(mut project) = opened else {
            return Ok(None);
        };
        let dir = project.stream("VBA/dir")?;
        let mut streams = vec![("dir".to_owned(), vbasplice::compression::decompress(&dir)?)];
        for module in project.modules()?.iter() {
            let stream = format!("module {}", module.stream_name());
            streams.push((stream, project.source(module)?));
        }
        let part = project.part().unwrap_or("the VBA project").to_owned();
        Ok(Some((part, streams)))
    });
    match streams {
        Ok(None) => Vec::new(),
        Ok(Some((part, streams))) => streams
            .iter()
            .flat_map(|(stream, bytes)| {
                let part = &part;
                identity_in(stream, bytes)
                    .into_iter()
                    .map(move |what| (part.clone(), format!("{stream}, decompressed: {what}")))
            })
            .collect(),
        Err(err) => vec![(
            "the VBA project".to_owned(),
            format!("vbasplice cannot read it, so it is unchecked: {err}"),
        )],
    }
}

/// What in one part names somebody, one finding each.
fn identity_in(part: &str, bytes: &[u8]) -> Vec<String> {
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
                found.push(format!("{name} is \"{value}\""));
            }
        }
    }
    for (reading, text) in readings(bytes) {
        if let Some(address) = email_in(&text) {
            found.push(format!("an e-mail address, {address}, {reading}"));
        }
        let folded = text.to_ascii_lowercase();
        for (separator, shared) in [('\\', "public"), ('/', "shared")] {
            let segment = format!("{separator}users{separator}");
            for (at, _) in folded.match_indices(&segment) {
                // A VBA reference ends its path at `#`, and markup ends one
                // at a quote or a bracket.
                let ends = |c: char| "\0\"'<>#".contains(c);
                let home = folded[at + segment.len()..]
                    .split(|c| ends(c) || c == separator)
                    .next();
                if home == Some(shared) {
                    continue;
                }
                let path: String = text[at..].chars().take_while(|c| !ends(*c)).collect();
                found.push(format!("a path, {path}, {reading}"));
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

/// `text` as UTF-16LE, one byte to a `char`, for a part written as text.
fn utf16(text: &str) -> String {
    text.encode_utf16()
        .flat_map(u16::to_le_bytes)
        .map(char::from)
        .collect()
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
    let wide = utf16("/Users/example-user/Library/");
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

#[test]
fn the_shared_folders_belong_to_no_one_and_are_not_refused() {
    let workspace = Workspace::new("hygiene-shared-folders");
    // macOS's shared folder in UTF-16LE, as a VBA project records a
    // reference path, and Windows's in single-byte text; then a home whose
    // name only starts like either, which is somebody's.
    let wide = utf16("/Users/Shared/Library/");
    let project = format!(
        "\0\0{wide}\0\0C:\\Users\\Public\\Documents\\\0\
         /Users/Sharedwork/\0C:\\Users\\Publicity\\\0"
    );
    let package = workspace
        .like("built.xlsm", &fixture("macros.xlsm"))
        .with_part("xl/vbaProject.bin", &project)
        .written();
    let refusal = refusal(&[package]).expect("a home under /Users/ must still be refused");
    assert!(refusal.contains(
        "built.xlsm: xl/vbaProject.bin: a path, /Users/Sharedwork/, as single-byte text"
    ));
    assert!(refusal.contains(
        r"built.xlsm: xl/vbaProject.bin: a path, \Users\Publicity\, as single-byte text"
    ));
    assert!(!refusal.contains("/Users/Shared/"), "{refusal}");
    assert!(!refusal.contains(r"\Users\Public\"), "{refusal}");
}

/// `macros.xlsm`'s VBA project, and the raw bytes of its stream at `path`.
fn macros_project(path: &str) -> (Vec<u8>, Vec<u8>) {
    let project = support::container::part(&fixture("macros.xlsm"), "xl/vbaProject.bin").bytes;
    let vbasplice::Opened::VbaProject(mut opened) =
        vbasplice::open(&project).expect("macros.xlsm's VBA project must open")
    else {
        panic!("a compound file on its own opens to a VBA project or fails");
    };
    let stream = opened
        .stream(path)
        .unwrap_or_else(|err| panic!("macros.xlsm's VBA project must hold {path}: {err}"));
    (project, stream)
}

/// `macros.xlsm` with `was`, which must occur once in its VBA project and
/// inside `stream`, overwritten in place by `now`, built in `workspace`. Its
/// raw bytes must not name anyone: what it hides, only decompressing shows.
fn macros_with(
    workspace: &Workspace,
    (project, stream): (Vec<u8>, Vec<u8>),
    was: &[u8],
    now: &[u8],
) -> PathBuf {
    let found = |bytes: &[u8]| {
        bytes
            .windows(was.len())
            .enumerate()
            .filter(|(_, window)| *window == was)
            .map(|(at, _)| at)
            .collect::<Vec<_>>()
    };
    assert_eq!(was.len(), now.len(), "an edit in place keeps the length");
    assert_eq!(found(&stream).len(), 1, "the stream must hold the run once");
    let [at] = found(&project)[..] else {
        panic!("the VBA project must hold the run once, so it is the stream's");
    };
    let mut project = project;
    project[at..at + now.len()].copy_from_slice(now);
    let package = workspace
        .like("built.xlsm", &fixture("macros.xlsm"))
        .with_bytes("xl/vbaProject.bin", &project)
        .written();
    for part in parts(&package) {
        assert_eq!(
            identity_in(&part.path, &part.bytes),
            Vec::<String>::new(),
            "{}'s raw bytes must pass, or this tests the raw reading",
            part.path
        );
    }
    package
}

#[test]
fn a_home_directory_only_the_decompressed_dir_stream_shows_is_refused() {
    let workspace = Workspace::new("hygiene-compressed-dir");
    // `dir` records the Forms library under /Users/Shared/, each letter of
    // `Shared` a literal byte but with a flag byte between the fifth and
    // the sixth. Another name there is a home, split where no raw reading
    // joins it; the plain UTF-16LE copy in `_VBA_PROJECT` stays shared.
    let (project, dir) = macros_project("VBA/dir");
    let at = dir
        .windows(7)
        .position(|run| run.starts_with(b"Share") && run[6] == b'd')
        .expect("dir must hold Shared as literal bytes");
    let flag = dir[at + 5];
    let was = [b"Share".as_slice(), &[flag], b"d"].concat();
    let now = [b"sampl".as_slice(), &[flag], b"e"].concat();
    let package = macros_with(&workspace, (project, dir), &was, &now);
    let refusal = refusal(&[package]).expect("a home in the decompressed dir must be refused");
    assert!(
        refusal.contains(
            "built.xlsm: xl/vbaProject.bin: dir, decompressed: a path, /Users/sample/Library/\
             Containers/com.microsoft.Excel/Data/Library/Preferences/MSForms.exd, \
             as single-byte text"
        ),
        "{refusal}"
    );
    assert!(refusal.ends_with(INSTEAD));
}

#[test]
fn a_home_directory_in_a_compressed_module_source_is_refused() {
    let workspace = Workspace::new("hygiene-compressed-module");
    // Module1's source opens `Attribute VB_Name = "Module1"`, its first
    // sixteen bytes literal, in two runs of eight with a flag byte ahead of
    // each. A path written over them is split by the second flag byte.
    let (project, module) = macros_project("VBA/Module1");
    let was = b"\0Attribut\0e VB_Nam\0e = \"Mod";
    let now = b"\0' /Users\0/sample\"\0e = \"Mod";
    let package = macros_with(&workspace, (project, module), was, now);
    let refusal = refusal(&[package]).expect("a home in a module's source must be refused");
    assert!(
        refusal.contains(
            "built.xlsm: xl/vbaProject.bin: module Module1, decompressed: a path, \
             /Users/sample, as single-byte text"
        ),
        "{refusal}"
    );
    assert!(refusal.ends_with(INSTEAD));
}

#[test]
fn a_vba_project_vbasplice_cannot_read_is_refused_unread() {
    let workspace = Workspace::new("hygiene-unreadable-project");
    let package = workspace
        .like("built.xlsm", &fixture("macros.xlsm"))
        .with_part("xl/vbaProject.bin", "not a compound file")
        .written();
    let refusal = refusal(&[package]).expect("a project nothing can read must not pass");
    assert!(
        refusal.contains("built.xlsm: the VBA project: vbasplice cannot read it"),
        "{refusal}"
    );
    assert!(refusal.ends_with(INSTEAD));
}
