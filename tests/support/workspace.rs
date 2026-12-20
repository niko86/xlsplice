//! Somewhere to put a package, and the packages a test builds itself.
//!
//! Four fixtures saved from Excel live in `tests/fixtures/`. [`fixture`] names
//! one and [`copy_of`] takes a writable copy, because a fixture's bytes are
//! the baseline and nothing may write over them. For the shapes Excel cannot
//! be made to save, a test builds the package it needs here: the parts are
//! written out by hand, so what a test asserts is visible in the test rather
//! than buried in a binary.
//!
//! The packages this module builds are not fixtures in this repository's
//! sense. A fixture is a package Excel saved; everything built here is
//! scaffolding for a test, thrown away when the test ends.
//!
//! The constants are the *text* of a part. What a part is *called* is in
//! [`super::container`], which is where a part is named to be read back.

// Every suite compiles the whole of this and uses the part of it that suits
// what it is asking about, so what one suite does not reach is not dead.
#![allow(dead_code)]

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::container::{
    CALC_CHAIN, CONTENT_TYPES, ROOT_RELS, SHARED_STRINGS, SHEET1, SHEET2, SHEET3, WORKBOOK,
    WORKBOOK_RELS,
};

/// A directory of one test's files, removed when the test ends.
pub struct Workspace {
    dir: PathBuf,
}

/// A label reduced to what every filesystem the suites run on will take as
/// part of a directory name: ASCII letters and digits, and the three marks
/// that are safe everywhere. Everything else becomes `-`, which also disposes
/// of a trailing space, and a trailing dot goes after, because Windows will
/// not end a name with one.
///
/// A device name — `CON`, `NUL`, `COM1` — needs no handling: it is only
/// reserved as a whole component, and every component here begins
/// `xlsplice-`.
fn portable(label: &str) -> String {
    let swapped: String = label
        .chars()
        .map(
            |c| match c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                true => c,
                false => '-',
            },
        )
        .collect();
    swapped.trim_end_matches('.').to_owned()
}

/// Enough to keep two tests running at once out of each other's way.
static NEXT: AtomicU32 = AtomicU32::new(0);

impl Workspace {
    /// A fresh directory, named after the test that asked for it.
    ///
    /// The label only has to say which test a directory belongs to, and tests
    /// build one out of whatever they are testing — the value being written,
    /// a fixture's name. So a label carries whatever a test case carries, and
    /// several of the things a test case carries cannot be in a directory
    /// name on Windows: `<`, `>`, `:`, `"`, `|`, `?`, `*`, and a name may not
    /// end in a space or a dot. [`portable`] is what stands between the two.
    /// Uniqueness is the process id's and the counter's, never the label's,
    /// so nothing is lost by reducing it.
    pub fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "xlsplice-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            portable(label)
        ));
        fs::create_dir_all(&dir).expect("a test must be able to write a temporary directory");
        Workspace { dir }
    }

    /// Write a file of arbitrary bytes, and give back its path.
    pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.join(name);
        File::create(&path)
            .and_then(|mut file| file.write_all(bytes))
            .expect("a test must be able to write its own files");
        path
    }

    /// Write a zip container of `parts`, in the order given, and give back
    /// its path. Deflate is what Excel writes, so it is what the tests read.
    pub fn zip(&self, name: &str, parts: &[(&str, &str)]) -> PathBuf {
        let bytes: Vec<(&str, &[u8])> = parts
            .iter()
            .map(|(part, text)| (*part, text.as_bytes()))
            .collect();
        self.container(name, &bytes)
    }

    /// The same, for parts that are not text. What a package built out of
    /// another package's parts is written with, because one of the fixtures
    /// carries a macro project and a `.bin` is not a `&str`.
    fn container(&self, name: &str, parts: &[(&str, &[u8])]) -> PathBuf {
        let path = self.dir.join(name);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut writer = ZipWriter::new(
            File::create(&path).expect("a test must be able to write its own packages"),
        );
        for (part, bytes) in parts {
            writer
                .start_file(*part, options)
                .and_then(|()| writer.write_all(bytes).map_err(Into::into))
                .expect("a test must be able to write a part");
        }
        writer.finish().expect("the container must close");
        path
    }

    /// A package like the one at `from`, to be written under `name` here.
    ///
    /// See [`Like`]: what comes back takes the base package's parts and is
    /// told which of them to put differently.
    pub fn like(&self, name: &str, from: &Path) -> Like<'_> {
        Like {
            workspace: self,
            name: name.to_owned(),
            parts: super::container::parts(from)
                .into_iter()
                .map(|part| (part.path, part.bytes))
                .collect(),
        }
    }

    /// Write a package whose workbook part is `workbook`, with the content
    /// types and root relationships that make it one.
    pub fn package(&self, name: &str, workbook: &str) -> PathBuf {
        self.zip(
            name,
            &[
                (CONTENT_TYPES, CONTENT_TYPES_XML),
                (ROOT_RELS, ROOT_RELS_XML),
                (WORKBOOK, workbook),
            ],
        )
    }

    /// Write the whole feature package: the workbook of [`feature_workbook`]
    /// with the relationships, worksheets and shared strings that make its
    /// sheets readable.
    pub fn feature_package(&self, name: &str) -> PathBuf {
        let workbook = feature_workbook();
        self.zip(
            name,
            &[
                (CONTENT_TYPES, FEATURE_CONTENT_TYPES_XML),
                (ROOT_RELS, ROOT_RELS_XML),
                (WORKBOOK, &workbook),
                (WORKBOOK_RELS, WORKBOOK_RELS_XML),
                (SHEET1, INPUTS_SHEET_XML),
                (SHEET2, NOTES_SHEET_XML),
                (SHEET3, PARAMETERS_SHEET_XML),
                (SHARED_STRINGS, SHARED_STRINGS_XML),
            ],
        )
    }

    /// A package of one visible sheet called Inputs, whose workbook part
    /// carries `properties` before its sheets and whose sheet holds one row
    /// of `cells`.
    ///
    /// For the shapes Excel cannot be made to save, or can only be made to
    /// save by hand: a workbook on the 1904 date system, a cell written as an
    /// empty element. What such a test asserts is visible in the test.
    pub fn sheet_package(&self, name: &str, properties: &str, cells: &str) -> PathBuf {
        let workbook = workbook_xml(&format!(
            r#"{properties}<sheets><sheet name="Inputs" sheetId="1" r:id="rId1"/></sheets>"#
        ));
        let sheet = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1" spans="1:3">{cells}</row></sheetData>
</worksheet>"#
        );
        self.zip(
            name,
            &[
                (CONTENT_TYPES, FEATURE_CONTENT_TYPES_XML),
                (ROOT_RELS, ROOT_RELS_XML),
                (WORKBOOK, &workbook),
                (WORKBOOK_RELS, WORKBOOK_RELS_XML),
                (SHEET1, &sheet),
            ],
        )
    }

    /// A package of one sheet holding `cells` and a calc chain holding
    /// `entries`, with the relationship that reaches the chain and its
    /// content-type override.
    ///
    /// No fixture carries a chain short enough to empty, so the packages that
    /// say what happens when one does are written out here: what a test
    /// asserts goes is what the test put there.
    ///
    /// Its declarations name the parts it holds and no others, because this
    /// package is also put in front of a real Excel, and a package naming a
    /// part it does not hold is what Excel offers to repair.
    pub fn chained_package(&self, name: &str, cells: &str, entries: &str) -> PathBuf {
        const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        let sheet = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{NS}"><sheetData><row r="1" spans="1:2">{cells}</row></sheetData></worksheet>"#
        );
        let chain = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<calcChain xmlns="{NS}">{entries}</calcChain>"#
        );
        self.zip(
            name,
            &[
                (CONTENT_TYPES, CHAINED_CONTENT_TYPES_XML),
                (ROOT_RELS, ROOT_RELS_XML),
                (
                    WORKBOOK,
                    &workbook_xml(
                        r#"<sheets><sheet name="Inputs" sheetId="1" r:id="rId1"/></sheets>"#,
                    ),
                ),
                (WORKBOOK_RELS, CHAINED_WORKBOOK_RELS_XML),
                (SHEET1, &sheet),
                (CALC_CHAIN, &chain),
            ],
        )
    }

    /// The feature fixture with each of `edits`, `(part, from, to)`, made:
    /// the text `from`, which the part must hold exactly once, become `to`.
    /// A part the fixture does not hold starts empty, so `("", text)` puts
    /// one in.
    ///
    /// For the shapes of formula no fixture holds, built on a package Excel
    /// saved rather than from nothing, so that what a test asserts of them is
    /// asserted of everything else exactly as Excel wrote it. So the edits
    /// must leave a shape Excel writes, and one that leaves the calc chain
    /// naming a cell of Inputs with no formula panics: Excel keeps no entry
    /// for a value, and asked to repair a package holding one before any
    /// write (#155's oracle run, Excel for Mac 16.118, 2026-12-20). Take the
    /// entry out in the same edits.
    pub fn feature_edited(&self, name: &str, edits: &[(&str, &str, &str)]) -> PathBuf {
        let base = fixture("feature.xlsx");
        let mut texts: Vec<(&str, String)> = Vec::new();
        for (part, from, to) in edits {
            let at = match texts.iter().position(|(held, _)| held == part) {
                Some(at) => at,
                None => {
                    let held = super::container::parts(&base)
                        .into_iter()
                        .any(|held| held.path == *part);
                    let text = match held {
                        true => super::container::part_text(&base, part),
                        false => String::new(),
                    };
                    texts.push((part, text));
                    texts.len() - 1
                }
            };
            let text = &mut texts[at].1;
            assert_eq!(
                text.matches(from).count(),
                1,
                "{part} must hold {from} once"
            );
            *text = text.replacen(from, to, 1);
        }
        let edited = |part: &str| {
            texts.iter().find(|(held, _)| *held == part).map_or_else(
                || super::container::part_text(&base, part),
                |(_, text)| text.clone(),
            )
        };
        assert_chain_names_formulas(name, &edited(CALC_CHAIN), &edited(SHEET1));
        let mut like = self.like(name, &base);
        for (part, text) in &texts {
            like = like.with_part(part, text);
        }
        like.written()
    }

    /// The package #61 puts in front of Excel: one sheet, Protection, whose
    /// cells spell their protection each of the ways #61 lists, one cell to a
    /// row of [`PROTECTION_SPELLINGS`].
    ///
    /// Column A unlocks and column B hides. Row 1 says so in the cell format
    /// with `applyProtection="1"`; row 2 in the cell format with no
    /// `applyProtection`; row 3 in the cell format with
    /// `applyProtection="0"`; row 4 only in the cell style the format names
    /// through `xfId`; row 5 only in the cell style, with the format's
    /// `applyProtection="0"`. C1 carries no style index at all.
    ///
    /// Its styles part is as small as Excel will open without repair: one
    /// font, the two fills Excel insists on, one border, and the cell styles
    /// each `cellStyleXfs` entry belongs to. It is built here rather than
    /// saved by Excel, so it carries no `docProps` and no one's name.
    pub fn protection_spellings(&self, name: &str) -> PathBuf {
        const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        let xf = |style: u32, apply: &str, protection: &str| {
            format!(
                r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="{style}"{apply}>{protection}</xf>"#
            )
        };
        let mut formats = vec![xf(0, "", "")];
        for (style, inside) in [(1, r#"locked="0""#), (2, r#"hidden="1""#)] {
            let element = format!("<protection {inside}/>");
            formats.push(xf(0, r#" applyProtection="1""#, &element));
            formats.push(xf(0, "", &element));
            formats.push(xf(0, r#" applyProtection="0""#, &element));
            formats.push(xf(style, "", ""));
            formats.push(xf(style, r#" applyProtection="0""#, ""));
        }
        let styles = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="{NS}">
  <fonts count="1"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts>
  <fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>
  <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
  <cellStyleXfs count="3"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/><xf numFmtId="0" fontId="0" fillId="0" borderId="0"><protection locked="0"/></xf><xf numFmtId="0" fontId="0" fillId="0" borderId="0"><protection hidden="1"/></xf></cellStyleXfs>
  <cellXfs count="{count}">{formats}</cellXfs>
  <cellStyles count="3"><cellStyle name="Normal" xfId="0" builtinId="0"/><cellStyle name="Unlocked" xfId="1"/><cellStyle name="Hidden" xfId="2"/></cellStyles>
</styleSheet>"#,
            count = formats.len(),
            formats = formats.concat(),
        );
        let row = |r: u32| {
            let cell =
                |column: char, s: u32| format!(r#"<c r="{column}{r}" s="{s}"><v>{r}</v></c>"#);
            let extra = match r {
                1 => r#"<c r="C1"><v>0</v></c>"#.to_owned(),
                _ => String::new(),
            };
            format!(
                r#"<row r="{r}">{}{}{extra}</row>"#,
                cell('A', r),
                cell('B', r + 5)
            )
        };
        let sheet = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{NS}"><dimension ref="A1:C5"/><sheetData>{}</sheetData></worksheet>"#,
            (1..=5).map(row).collect::<String>()
        );
        self.zip(
            name,
            &[
                (CONTENT_TYPES, PROTECTION_CONTENT_TYPES_XML),
                (ROOT_RELS, ROOT_RELS_XML),
                (
                    WORKBOOK,
                    &workbook_xml(
                        r#"<sheets><sheet name="Protection" sheetId="1" r:id="rId1"/></sheets>"#,
                    ),
                ),
                (WORKBOOK_RELS, PROTECTION_WORKBOOK_RELS_XML),
                (SHEET1, &sheet),
                ("xl/styles.xml", &styles),
            ],
        )
    }

    /// A writable copy of the committed fixture called `name`, so that a test
    /// may write to it without touching the baseline its bytes are.
    pub fn copy_of(&self, name: &str) -> PathBuf {
        self.copy_from(&fixture(name))
    }

    /// A writable copy of the package at `path`, under its own name.
    ///
    /// What a corpus suite writes to: a corpus package is vendor material
    /// that is read and never written, and a workspace is under the
    /// temporary directory, so neither the corpus nor the repository is
    /// anywhere near what a case writes.
    pub fn copy_from(&self, path: &Path) -> PathBuf {
        let name = path
            .file_name()
            .unwrap_or_else(|| panic!("{} must name a file", path.display()));
        let copy = self.dir.join(name);
        fs::copy(path, &copy)
            .unwrap_or_else(|err| panic!("{} must be copyable into a test: {err}", path.display()));
        copy
    }

    /// The directory itself, for a test that needs to name a path in it.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A package being built from another package's parts, with some of them put
/// differently and some left out.
///
/// A test that needs a package Excel could not have saved usually needs one
/// that is a real package in every respect but one: a worksheet envelope out
/// of order, a sheet whose first row is not row 1, a workbook whose sheet is
/// not there. Spelling the whole part list out to change one of them puts
/// four parts in the test that say nothing about what it is asking, and every
/// suite that did it wrote the same list. This says the part that matters and
/// takes the rest from the package it started from, in the order that package
/// held them.
///
/// A part is taken as bytes, so a base package carrying a macro project
/// rebuilds as readily as one that is XML throughout.
pub struct Like<'a> {
    workspace: &'a Workspace,
    name: String,
    parts: Vec<(String, Vec<u8>)>,
}

impl Like<'_> {
    /// With `part` holding `text` instead of what the base package put there,
    /// or on the end where the base package holds no such part.
    pub fn with_part(self, part: &str, text: &str) -> Self {
        self.with_bytes(part, text.as_bytes())
    }

    /// With `part` holding `bytes`, as [`with_part`](Self::with_part) does,
    /// for a part that is not text.
    pub fn with_bytes(mut self, part: &str, bytes: &[u8]) -> Self {
        match self.parts.iter_mut().find(|(held, _)| held == part) {
            Some(held) => held.1 = bytes.to_vec(),
            None => self.parts.push((part.to_owned(), bytes.to_vec())),
        }
        self
    }

    /// And without the part called `part`, which the base package need not
    /// have held.
    pub fn without_part(mut self, part: &str) -> Self {
        self.parts.retain(|(held, _)| held != part);
        self
    }

    /// Write it, and give back its path.
    pub fn written(self) -> PathBuf {
        let parts: Vec<(&str, &[u8])> = self
            .parts
            .iter()
            .map(|(part, bytes)| (part.as_str(), bytes.as_slice()))
            .collect();
        self.workspace.container(&self.name, &parts)
    }
}

/// Panic where the calc chain `chain` names a cell of the first sheet, whose
/// part's text is `sheet`, that holds no formula: the package `name` would
/// be one Excel repairs, not one it writes (see [`Workspace::feature_edited`]).
/// The first sheet is the one the workbook numbers 1, as in the feature
/// fixture; an entry naming no sheet is on the sheet the entry before it
/// named.
fn assert_chain_names_formulas(name: &str, chain: &str, sheet: &str) {
    let chain = roxmltree::Document::parse(chain).expect("the calc chain must be XML");
    let sheet = roxmltree::Document::parse(sheet).expect("the worksheet part must be XML");
    let formulas: Vec<&str> = sheet
        .descendants()
        .filter(|node| node.has_tag_name("c"))
        .filter(|cell| cell.children().any(|child| child.has_tag_name("f")))
        .filter_map(|cell| cell.attribute("r"))
        .collect();
    let mut on = "1";
    for entry in chain.descendants().filter(|node| node.has_tag_name("c")) {
        on = entry.attribute("i").unwrap_or(on);
        let at = entry.attribute("r").unwrap_or_default();
        assert!(
            on != "1" || formulas.contains(&at),
            "{name}: the calc chain names Inputs!{at}, which the edits leave holding no formula; \
             Excel repairs such a package, so take the entry out in the same edits"
        );
    }
}

/// A writable copy of a package, and the directory holding it, as one value.
///
/// The directory goes when this does, which is the whole point. A copy that
/// hands back a bare path leaves the removal to whoever still holds the
/// workspace, so every suite invented the same tuple and every test carried a
/// binding whose only job was to stay alive — and a test that wrote
/// `copy(..).1` deleted the package before its own assertion ran. Here the
/// value a test uses is the value that owns the directory: nothing to
/// remember, and nothing to hold wrongly.
///
/// It stands in for the path it is. It derefs to one, and it is `AsRef<Path>`
/// and `AsRef<OsStr>` besides, for the generic callers — a `Command`
/// argument, say — that deref coercion does not reach.
pub struct Copied {
    workspace: Workspace,
    path: PathBuf,
}

impl Copied {
    /// The workspace the copy lives in, for a test that wants a second file
    /// beside it.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// A path beside this one, in the same directory and with the same
    /// lifetime — what a test comparing two packages writes its second to.
    pub fn beside(&self, name: &str) -> PathBuf {
        self.workspace.dir().join(name)
    }
}

impl std::ops::Deref for Copied {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for Copied {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<std::ffi::OsStr> for Copied {
    fn as_ref(&self) -> &std::ffi::OsStr {
        self.path.as_os_str()
    }
}

/// A writable copy of the committed fixture called `name`, in a workspace of
/// its own named after the test that asked.
pub fn copy_of(label: &str, name: &str) -> Copied {
    copy_from(label, &fixture(name))
}

/// The same for a package that is not a fixture: what a corpus suite writes
/// to, a corpus package being vendor material that is read and never written.
pub fn copy_from(label: &str, path: &Path) -> Copied {
    let workspace = Workspace::new(label);
    let path = workspace.copy_from(path);
    Copied { workspace, path }
}

/// A package built in a workspace of its own, owning both.
///
/// The copies above start from bytes Excel saved; this starts from bytes a
/// test writes, which is what the shapes no fixture carries are made of. What
/// it answers is the same value, so a built package is no more to hold than a
/// copied one.
pub fn built(label: &str, build: impl FnOnce(&Workspace) -> PathBuf) -> Copied {
    let workspace = Workspace::new(label);
    let path = build(&workspace);
    Copied { workspace, path }
}

/// The committed fixture called `name`, in `tests/fixtures/`.
///
/// A fixture is a package Excel saved and its bytes are the baseline every
/// byte-preservation test compares against, so nothing ever writes here: take
/// a [`Workspace::copy_of`] instead.
pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// For [`Workspace::feature_edited`]: the plain formula in `Inputs!E1` become
/// a legacy array formula over `E1:G1`, with `F1` and `G1` its spill cells.
/// Its calc chain entry is E1's, as it was.
pub const ARRAY_OVER_E1_G1: [(&str, &str, &str); 1] = [(
    SHEET1,
    r#"<c r="E1"><f>A1*2</f><v>2</v></c>"#,
    r#"<c r="E1"><f t="array" ref="E1:G1">A1:C1*2</f><v>2</v></c><c r="F1"><v>0</v></c><c r="G1"><v>0</v></c>"#,
)];

/// The metadata part Excel 365 writes for a package holding dynamic arrays:
/// one metadata type, XLDAPR, and the one cell metadata record a dynamic
/// array's anchor points at with `cm="1"`, saying the formula is dynamic.
pub const DYNAMIC_ARRAY_METADATA_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<metadata xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:xda="http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray"><metadataTypes count="1"><metadataType name="XLDAPR" minSupportedVersion="120000" copy="1" pasteAll="1" pasteValues="1" merge="1" splitFirst="1" rowColShift="1" clearFormats="1" clearComments="1" assign="1" coerce="1" cellMeta="1"/></metadataTypes><futureMetadata name="XLDAPR" count="1"><bk><extLst><ext uri="{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}"><xda:dynamicArrayProperties fDynamic="1" fCollapsed="0"/></ext></extLst></bk></futureMetadata><cellMetadata count="1"><bk><rc t="1" v="0"/></bk></cellMetadata></metadata>"#;

/// For [`Workspace::feature_edited`]: what turns the feature fixture into one
/// holding dynamic arrays: the metadata part of
/// [`DYNAMIC_ARRAY_METADATA_XML`], with its content type and its
/// relationship. The cells flagged `cm="1"` are the caller's to put in.
pub const DYNAMIC_ARRAY_METADATA: [(&str, &str, &str); 3] = [
    (
        CONTENT_TYPES,
        "</Types>",
        r#"<Override PartName="/xl/metadata.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml"/></Types>"#,
    ),
    (
        WORKBOOK_RELS,
        "</Relationships>",
        r#"<Relationship Id="rId8" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sheetMetadata" Target="metadata.xml"/></Relationships>"#,
    ),
    ("xl/metadata.xml", "", DYNAMIC_ARRAY_METADATA_XML),
];

/// For [`Workspace::feature_edited`]: a shared group on the Notes sheet as
/// well as the one on Inputs, `B1:B3` beside three values, with a plain
/// formula in `C1` over it, and calc chain entries for all four on the end
/// of the chain, the first naming sheet 2 and the rest leaning on it.
pub const GROUPS_ON_TWO_SHEETS: [(&str, &str, &str); 2] = [
    (
        SHEET2,
        "<sheetData>",
        concat!(
            r#"<sheetData><row r="1"><c r="A1"><v>1</v></c>"#,
            r#"<c r="B1"><f t="shared" ref="B1:B3" si="0">A1*2</f><v>2</v></c>"#,
            r#"<c r="C1"><f>SUM(B1:B3)</f><v>12</v></c></row>"#,
            r#"<row r="2"><c r="A2"><v>2</v></c><c r="B2"><f t="shared" si="0"/><v>4</v></c></row>"#,
            r#"<row r="3"><c r="A3"><v>3</v></c><c r="B3"><f t="shared" si="0"/><v>6</v></c></row>"#,
        ),
    ),
    (
        CALC_CHAIN,
        "</calcChain>",
        r#"<c r="B1" i="2"/><c r="B2"/><c r="B3"/><c r="C1"/></calcChain>"#,
    ),
];

/// The cells of [`Workspace::protection_spellings`], each with the question
/// about Excel's reading of protection it settles.
pub const PROTECTION_SPELLINGS: [(&str, &str); 11] = [
    (
        "A1",
        "unlocked in the cell format, applyProtection=\"1\": the control",
    ),
    (
        "A2",
        "unlocked in the cell format, no applyProtection: does its absence matter",
    ),
    (
        "A3",
        "unlocked in the cell format, applyProtection=\"0\": does the attribute switch the element off",
    ),
    (
        "A4",
        "unlocked only in the cell style: is protection inherited from the cell style",
    ),
    (
        "A5",
        "unlocked only in the cell style, applyProtection=\"0\": inherited when the attribute says so",
    ),
    (
        "B1",
        "hidden in the cell format, applyProtection=\"1\": the control",
    ),
    (
        "B2",
        "hidden in the cell format, no applyProtection: does its absence matter",
    ),
    (
        "B3",
        "hidden in the cell format, applyProtection=\"0\": does the attribute switch the element off",
    ),
    (
        "B4",
        "hidden only in the cell style: is protection inherited from the cell style",
    ),
    (
        "B5",
        "hidden only in the cell style, applyProtection=\"0\": inherited when the attribute says so",
    ),
    ("C1", "no style index: the defaults"),
];

/// What that package declares: its one sheet and its styles.
const PROTECTION_CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
</Types>"#;

/// What that package's workbook reaches: its one sheet, and its styles.
const PROTECTION_WORKBOOK_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

/// The content types of a [`Workspace::chained_package`]: the three parts it
/// holds, and nothing that is not there.
const CHAINED_CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/>
</Types>"#;

/// What that package's workbook reaches: its one sheet, and the chain.
const CHAINED_WORKBOOK_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/>
</Relationships>"#;

pub const CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
</Types>"#;

pub const ROOT_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

/// A workbook part around `body`, namespaced the way Excel writes it.
pub fn workbook_xml(body: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">{body}</workbook>"#
    )
}

/// A workbook part shaped like the feature fixture of issue #4, as far as
/// sheets and defined names go: a visible, a hidden and a very hidden sheet;
/// a workbook-scoped name on a merged range; a sheet-scoped name; a name
/// whose sheet is spelled in another case; and one name each for the three
/// reasons a name resolves to no cell.
pub fn feature_workbook() -> String {
    workbook_xml(
        r#"<sheets>
    <sheet name="Inputs" sheetId="1" r:id="rId1"/>
    <sheet name="Notes" sheetId="2" state="hidden" r:id="rId2"/>
    <sheet name="Parameters" sheetId="3" state="veryHidden" r:id="rId3"/>
  </sheets>
  <definedNames>
    <definedName name="MergedInput">Inputs!$B$2:$C$3</definedName>
    <definedName name="LocalNote" localSheetId="1">Notes!$A$5</definedName>
    <definedName name="LoudCase">INPUTS!$E$1</definedName>
    <definedName name="Gone">#REF!</definedName>
    <definedName name="Rate">0.175</definedName>
    <definedName name="Total">SUM(Inputs!$D$1:$D$9)</definedName>
  </definedNames>"#,
    )
}

/// The content types of the feature package, declaring every part in it.
pub const FEATURE_CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet3.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>
</Types>"#;

/// What the workbook's relationship ids point at: one per sheet, in the order
/// `feature_workbook` declares them, and the shared string table.
pub const WORKBOOK_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet3.xml"/>
  <Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/>
</Relationships>"#;

/// The Inputs sheet: one cell of every stored type, a plain formula, a shared
/// formula with a child, the anchor of the merged range, a cell holding a
/// style and no value, and a gap where row 4 and row 5 would be.
pub const INPUTS_SHEET_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <dimension ref="A1:K6"/>
  <sheetData>
    <row r="1" spans="1:11">
      <c r="A1"><v>1</v></c>
      <c r="B1" s="1" t="s"><v>0</v></c>
      <c r="C1" s="2" t="d"><v>2026-09-11T00:00:00</v></c>
      <c r="D1" t="b"><v>1</v></c>
      <c r="E1" t="e"><v>#DIV/0!</v></c>
      <c r="F1" t="str"><f>CONCATENATE("a","b")</f><v>ab</v></c>
      <c r="G1" t="inlineStr"><is><t xml:space="preserve">inline </t></is></c>
      <c r="H1" t="inlineStr"><is><r><t>in</t></r><r><t>line</t></r></is></c>
      <c r="I1" t="s"><v>1</v></c>
      <c r="J1" t="s"><v>3</v></c>
      <c r="K1" t="b"><v>0</v></c>
    </row>
    <row r="2" spans="1:5">
      <c r="A2"><v>2.5</v></c>
      <c r="B2" s="4" t="s"><v>2</v></c>
      <c r="D2"><f>SUM(A1:A5)</f><v>15</v></c>
      <c r="E2"><f t="shared" ref="E2:E3" si="0">A2*2</f><v>5</v></c>
    </row>
    <row r="3" spans="1:5">
      <c r="A3"><v>-3</v></c>
      <c r="E3"><f t="shared" si="0"/><v>-6</v></c>
    </row>
    <row r="6" spans="1:1"><c r="A6" s="5"/></row>
  </sheetData>
  <mergeCells count="1"><mergeCell ref="B2:C3"/></mergeCells>
</worksheet>"#;

/// The Notes sheet, holding the cell the sheet-scoped name points at.
pub const NOTES_SHEET_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="5" spans="1:1"><c r="A5" t="inlineStr"><is><t>note</t></is></c></row>
  </sheetData>
</worksheet>"#;

/// The Parameters sheet, which holds no cells at all.
const PARAMETERS_SHEET_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData/>
</worksheet>"#;

/// The shared string table: a plain string, one built of rich-text runs, the
/// string in the merged range's anchor, and one carrying phonetic text that
/// is no part of its value.
pub const SHARED_STRINGS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="5" uniqueCount="4">
  <si><t>hello</t></si>
  <si><r><rPr><b/></rPr><t>rich</t></r><r><t> text</t></r></si>
  <si><t>merged</t></si>
  <si><t>東京</t><rPh sb="0" eb="2"><t>トウキョウ</t></rPh><phoneticPr fontId="1"/></si>
</sst>"#;

/// The feature fixture with a table on its Inputs sheet over A9:B11, whose
/// `displayName` is Samples and whose `name` is Table1: row 9 names its two
/// columns, put in after the sheet's last row, and rows 10 and 11, its body,
/// are rows the sheet does not hold. `header` is its `headerRowCount`,
/// absent where it is `None`, which is a header row of one.
///
/// No fixture holds a table, so the table part, the worksheet's relationship
/// to it, its content type and the worksheet's `<tableParts>` are put in
/// here, each by an edit that must change its part.
pub fn with_a_table(label: &str, header: Option<&str>) -> Copied {
    let count = header
        .map(|count| format!(r#" headerRowCount="{count}""#))
        .unwrap_or_default();
    let filter = match header {
        Some("0") => "",
        _ => r#"<autoFilter ref="A9:B11"/>"#,
    };
    let table = format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            "\n",
            r#"<table xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" "#,
            r#"id="1" name="Table1" displayName="Samples" ref="A9:B11"{count} "#,
            r#"totalsRowShown="0">{filter}<tableColumns count="2">"#,
            r#"<tableColumn id="1" name="Depth"/><tableColumn id="2" name="Moisture"/>"#,
            r#"</tableColumns><tableStyleInfo name="TableStyleMedium2" showFirstColumn="0" "#,
            r#"showLastColumn="0" showRowStripes="1" showColumnStripes="0"/></table>"#
        ),
        count = count,
        filter = filter
    );
    let name = format!("{label}.xlsx");
    built(label, |workspace| {
        workspace.feature_edited(
            &name,
            &[
                (
                    SHEET1,
                    "</row></sheetData>",
                    concat!(
                        r#"</row><row r="9"><c r="A9" t="inlineStr"><is><t>Depth</t></is></c>"#,
                        r#"<c r="B9" t="inlineStr"><is><t>Moisture</t></is></c></row></sheetData>"#
                    ),
                ),
                (
                    SHEET1,
                    "</worksheet>",
                    r#"<tableParts count="1"><tablePart r:id="rId1"/></tableParts></worksheet>"#,
                ),
                (
                    "xl/worksheets/_rels/sheet1.xml.rels",
                    "",
                    concat!(
                        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
                        "\n",
                        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                        r#"<Relationship Id="rId1" "#,
                        r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/table" "#,
                        r#"Target="../tables/table1.xml"/></Relationships>"#
                    ),
                ),
                ("xl/tables/table1.xml", "", &table),
                (
                    CONTENT_TYPES,
                    "</Types>",
                    concat!(
                        r#"<Override PartName="/xl/tables/table1.xml" "#,
                        r#"ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/>"#,
                        "</Types>"
                    ),
                ),
            ],
        )
    })
}
