//! A census of the corpus: how many packages it holds, and how many of those
//! hold each thing a question about real packages keeps coming back to.
//!
//! ```text
//! cargo run --release --example corpus_census -- [DIRECTORY...]
//! ```
//!
//! With no directory it reads the one `XLSPLICE_CORPUS` names, as the corpus
//! suites do. With neither it says so and fails, because an empty census of a
//! corpus nobody named reads exactly like a corpus that holds nothing.
//!
//! **What it prints is counts and nothing else.** The corpus is vendor
//! material, and the point of a census is an answer that can be pasted into a
//! public issue as it stands, so no file, directory, sheet or template name
//! reaches the output, not even in an error about one package. A package that
//! cannot be read is counted as skipped, under the reason, and that is all.
//!
//! **How it counts.** A package is a file ending `.xlsx` or `.xlsm`. One whose
//! name starts `~$` is an Excel lock file and is skipped without being opened;
//! anything else is opened as a zip, and one that is not a zip is skipped.
//! Each count is of packages, not of occurrences, and each test is the
//! cheapest one that answers the question:
//!
//! - a macro sheet, a chartsheet or a dialog sheet is any part under
//!   `xl/macrosheets/`, `xl/chartsheets/` or `xl/dialogsheets/`; VBA, a calc
//!   chain and custom properties are the parts `xl/vbaProject.bin`,
//!   `xl/calcChain.xml` and `docProps/custom.xml`, by their exact names;
//! - the XML tests are byte-substring tests on the worksheet parts, the ones
//!   named `xl/worksheets/sheet*.xml`, and on `xl/styles.xml`. A plain
//!   validation is `<dataValidation ` with its space, so the
//!   `<dataValidations` list around it is not one; a shared or an array
//!   formula is `t="shared"` or `t="array"`, which no cell type spells;
//! - the `AppVersion` is read out of `docProps/app.xml`, and a package without
//!   one is counted under why.
//!
//! These are the tests the triage of 2026-12-10 used, so the counts can be set
//! beside its figures. A substring test cannot tell markup from text that
//! happens to spell it, but the text of a worksheet Excel wrote sits in the
//! shared strings, not in the worksheet part, so in this corpus the two agree.
//!
//! It follows symbolic links, as `tests/support/corpus.rs` does, and walks
//! each directory once however it is reached, so a link back up the tree or
//! two arguments that overlap are not counted twice. It opens every file
//! read-only and writes nothing anywhere.
//!
//! An example rather than a binary or a test, for the reason the crash probe
//! is one: `cargo build --release` does not build it and the release does not
//! ship it, but `cargo clippy --all-targets` holds it, and it runs unchanged
//! on any machine with the corpus.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use zip::ZipArchive;

/// The variable the corpus suites read, read the same way here.
const DIRECTORY: &str = "XLSPLICE_CORPUS";

/// The extensions a package is one of, as in `tests/support/corpus.rs`.
const EXTENSIONS: [&str; 2] = ["xlsx", "xlsm"];

/// What a package is counted as holding, in the order they are printed.
const HOLDINGS: [&str; 12] = [
    "a macro sheet",
    "a chartsheet",
    "a dialog sheet",
    "xl/vbaProject.bin",
    "a plain <dataValidation>",
    "an x14:dataValidation",
    "<sheetProtection> in a worksheet",
    "<protection> in xl/styles.xml",
    "a shared formula",
    "an array formula",
    "a calc chain",
    "custom properties",
];

// The index of each holding in `HOLDINGS`.
const MACRO_SHEET: usize = 0;
const CHARTSHEET: usize = 1;
const DIALOG_SHEET: usize = 2;
const VBA: usize = 3;
const PLAIN_VALIDATION: usize = 4;
const X14_VALIDATION: usize = 5;
const SHEET_PROTECTION: usize = 6;
const STYLE_PROTECTION: usize = 7;
const SHARED_FORMULA: usize = 8;
const ARRAY_FORMULA: usize = 9;
const CALC_CHAIN: usize = 10;
const CUSTOM_PROPERTIES: usize = 11;

/// The byte strings looked for in a worksheet part, and what each one is.
const IN_A_WORKSHEET: [(&[u8], usize); 5] = [
    (b"<dataValidation ", PLAIN_VALIDATION),
    (b"x14:dataValidation", X14_VALIDATION),
    (b"<sheetProtection", SHEET_PROTECTION),
    (b"t=\"shared\"", SHARED_FORMULA),
    (b"t=\"array\"", ARRAY_FORMULA),
];

/// Why a file with a package's extension was not read as one.
enum Skipped {
    NotAZip,
    /// The file would not open, or a part of the zip would not decompress.
    Unreadable,
}

/// What one package holds.
struct Survey {
    holds: [bool; HOLDINGS.len()],
    app_version: String,
}

/// The running totals over every package read.
#[derive(Default)]
struct Census {
    named_as_packages: usize,
    lock_files: usize,
    not_zips: usize,
    unreadable: usize,
    read: usize,
    holding: [usize; HOLDINGS.len()],
    app_versions: BTreeMap<String, usize>,
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "corpus_census [DIRECTORY...]\n\nCounts what the packages under each DIRECTORY hold, \
             or under {DIRECTORY} when none is given. Prints counts only, never a name."
        );
        return ExitCode::SUCCESS;
    }
    let directories = match directories(arguments) {
        Ok(directories) => directories,
        Err(reason) => {
            eprintln!("corpus_census: {reason}");
            return ExitCode::FAILURE;
        }
    };

    let started = Instant::now();
    let mut census = Census::default();
    let mut seen = HashSet::new();
    for directory in &directories {
        if let Err(reason) = walk(directory, &mut seen, &mut census) {
            eprintln!("corpus_census: {reason}");
            return ExitCode::FAILURE;
        }
    }
    print!("{}", census.render(directories.len()));
    // Apart from the counts, so that what is pasted is the counts alone.
    eprintln!("read in {:.1} s", started.elapsed().as_secs_f64());
    ExitCode::SUCCESS
}

/// The directories named, or the corpus's, or why there are none.
///
/// A directory that is not there is refused by its position rather than its
/// path, because the path is a corpus path and this tool names nothing in it.
fn directories(arguments: Vec<String>) -> Result<Vec<PathBuf>, String> {
    let directories: Vec<PathBuf> = if arguments.is_empty() {
        match std::env::var(DIRECTORY).ok().as_deref().map(str::trim) {
            None | Some("") => {
                return Err(format!(
                    "no directory given and {DIRECTORY} is not set, so there is no corpus to count"
                ));
            }
            Some(directory) => vec![PathBuf::from(directory)],
        }
    } else {
        arguments.into_iter().map(PathBuf::from).collect()
    };
    for (position, directory) in directories.iter().enumerate() {
        if !directory.is_dir() {
            return Err(format!(
                "directory {} of {} is not a directory",
                position + 1,
                directories.len()
            ));
        }
    }
    Ok(directories)
}

/// Counts every package under `directory`, and under anything under it.
fn walk(directory: &Path, seen: &mut HashSet<PathBuf>, census: &mut Census) -> Result<(), String> {
    let unreadable =
        |err: std::io::Error| format!("a directory under the corpus would not read: {err}");
    if !seen.insert(directory.canonicalize().map_err(unreadable)?) {
        return Ok(());
    }
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(directory).map_err(unreadable)? {
        entries.push(entry.map_err(unreadable)?.path());
    }
    for path in entries {
        if path.is_dir() {
            walk(&path, seen, census)?;
        } else if is_named_as_a_package(&path) {
            census.count(&path);
        }
    }
    Ok(())
}

fn is_named_as_a_package(path: &Path) -> bool {
    path.extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .is_some_and(|extension| EXTENSIONS.contains(&extension.as_str()))
}

impl Census {
    fn count(&mut self, path: &Path) {
        self.named_as_packages += 1;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with("~$") {
            self.lock_files += 1;
            return;
        }
        match survey(path) {
            Err(Skipped::NotAZip) => self.not_zips += 1,
            Err(Skipped::Unreadable) => self.unreadable += 1,
            Ok(survey) => {
                self.read += 1;
                for (total, held) in self.holding.iter_mut().zip(survey.holds) {
                    *total += usize::from(held);
                }
                *self.app_versions.entry(survey.app_version).or_default() += 1;
            }
        }
    }

    /// The census as aligned lines, a heading carrying no count of its own.
    fn render(&self, directories: usize) -> String {
        let count = |label: &str, total: usize| (label.to_owned(), Some(total));
        let heading = |label: &str| (label.to_owned(), None);
        let mut lines = vec![
            count("directories", directories),
            count("files named .xlsx or .xlsm", self.named_as_packages),
            count("  skipped: Excel lock file (~$)", self.lock_files),
            count("  skipped: not a zip", self.not_zips),
            count("  skipped: would not read", self.unreadable),
            count("packages read", self.read),
            heading(""),
            heading("packages with"),
        ];
        for (holding, total) in HOLDINGS.iter().zip(self.holding) {
            lines.push(count(&format!("  {holding}"), total));
        }
        lines.push(heading(""));
        lines.push(heading("packages by AppVersion"));
        for (version, total) in &self.app_versions {
            lines.push(count(&format!("  {version}"), *total));
        }

        let width = lines
            .iter()
            .map(|(label, _)| label.len())
            .max()
            .unwrap_or(0);
        let mut out = String::new();
        for (label, total) in lines {
            match total {
                Some(total) => out.push_str(&format!("{label:<width$}  {total:>6}\n")),
                None => out.push_str(&format!("{label}\n")),
            }
        }
        out
    }
}

/// What the package at `path` holds, from its part names and the bytes of the
/// few parts a test reads.
fn survey(path: &Path) -> Result<Survey, Skipped> {
    let file = File::open(path).map_err(|_| Skipped::Unreadable)?;
    let mut archive = ZipArchive::new(file).map_err(|_| Skipped::NotAZip)?;
    let mut holds = [false; HOLDINGS.len()];
    let mut app_version = "(no docProps/app.xml)".to_owned();
    let mut bytes = Vec::new();
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).map_err(|_| Skipped::Unreadable)?;
        let name = part.name().to_owned();
        let under = |folder: &str| name.starts_with(folder);
        holds[MACRO_SHEET] |= under("xl/macrosheets/");
        holds[CHARTSHEET] |= under("xl/chartsheets/");
        holds[DIALOG_SHEET] |= under("xl/dialogsheets/");
        holds[VBA] |= name == "xl/vbaProject.bin";
        holds[CALC_CHAIN] |= name == "xl/calcChain.xml";
        holds[CUSTOM_PROPERTIES] |= name == "docProps/custom.xml";

        let read = is_a_worksheet(&name) || name == "xl/styles.xml" || name == "docProps/app.xml";
        if !read {
            continue;
        }
        bytes.clear();
        part.read_to_end(&mut bytes)
            .map_err(|_| Skipped::Unreadable)?;
        if is_a_worksheet(&name) {
            for (needle, holding) in IN_A_WORKSHEET {
                holds[holding] |= contains(&bytes, needle);
            }
        } else if name == "xl/styles.xml" {
            holds[STYLE_PROTECTION] |= contains(&bytes, b"<protection");
        } else {
            app_version = read_app_version(&bytes);
        }
    }
    Ok(Survey { holds, app_version })
}

/// Whether `name` is a worksheet part by the name Excel gives one:
/// `xl/worksheets/sheet*.xml`, and not a part in a folder below it.
fn is_a_worksheet(name: &str) -> bool {
    name.strip_prefix("xl/worksheets/sheet")
        .and_then(|rest| rest.strip_suffix(".xml"))
        .is_some_and(|middle| !middle.contains('/'))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// The `AppVersion` of an extended-properties part, or why there is none.
///
/// A version string is a number Excel writes, `16.0300` and the like, and no
/// name; it is the one thing out of a package this tool prints.
fn read_app_version(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let Ok(text) = std::str::from_utf8(bytes) else {
        return "(docProps/app.xml is not UTF-8)".to_owned();
    };
    let Ok(document) = roxmltree::Document::parse(text) else {
        return "(docProps/app.xml does not parse)".to_owned();
    };
    document
        .root_element()
        .children()
        .find(|node| node.tag_name().name() == "AppVersion")
        .map(|node| match node.text().unwrap_or_default().trim() {
            "" => "(an empty AppVersion)".to_owned(),
            version => version.to_owned(),
        })
        .unwrap_or_else(|| "(no AppVersion)".to_owned())
}
