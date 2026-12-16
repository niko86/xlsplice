//! The formula guard over the cells of an array formula or a data table.
//!
//! An array formula is changed only whole. Its anchor carries the formula and
//! every other cell of its `ref` is a spill cell, holding only a cached value
//! of it, so a write to one cell of a `ref` wider than one cell is refused
//! whatever the operation says about replacing a formula: replacing the
//! anchor would leave the spill cells holding constants no formula produces,
//! and writing a spill cell would put a constant inside the formula's result.
//! One whose `ref` is its own cell is an ordinary formula.
//!
//! No fixture holds one, so every package here is built in the test: a sheet
//! of one array formula over `E1:E2`, beside one over `G1` alone, both with
//! calc chain entries. The three kinds are the three a part can spell: a
//! dynamic array as Excel 365 writes one, its anchor flagged by cell metadata;
//! a legacy array, with no metadata; and a data table, keyed on its `ref` the
//! same way.

mod support;

use std::path::{Path, PathBuf};

use support::binary::{exit_code, json, run};
use support::container::{
    CALC_CHAIN, CONTENT_TYPES, ROOT_RELS, SHEET1, WORKBOOK, WORKBOOK_RELS, assert_same_bytes,
    assert_spliced, part_text,
};
use support::library::{envelope, op, under_json};
use support::workspace::{ROOT_RELS_XML, Workspace, built, workbook_xml};
use xlsplice::batch::{Batch, Destination, Operation, WriteType};
use xlsplice::render::Rendered;
use xlsplice::verb::{self, Trace};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const METADATA: &str = "xl/metadata.xml";

/// The three ways a part spells a formula over a rectangle.
#[derive(Debug, Clone, Copy)]
enum Kind {
    /// What Excel 365 writes: the anchor flagged `cm="1"`, pointing at the
    /// dynamic-array flag in the metadata part.
    Dynamic,
    /// An array formula entered the old way, with no cell metadata.
    Legacy,
    /// A what-if data table, whose formula element carries no text.
    DataTable,
}

const KINDS: [Kind; 3] = [Kind::Dynamic, Kind::Legacy, Kind::DataTable];

impl Kind {
    /// The anchor cell over `range`, carrying the formula element.
    fn anchor(self, at: &str, range: &str, text: &str, cached: u32) -> String {
        match self {
            Kind::Dynamic => format!(
                r#"<c r="{at}" cm="1"><f t="array" ref="{range}">{text}</f><v>{cached}</v></c>"#
            ),
            Kind::Legacy => {
                format!(r#"<c r="{at}"><f t="array" ref="{range}">{text}</f><v>{cached}</v></c>"#)
            }
            Kind::DataTable => format!(
                r#"<c r="{at}"><f t="dataTable" ref="{range}" dt2D="0" dtr="0" r1="D1"/><v>{cached}</v></c>"#
            ),
        }
    }

    /// What the refusal names the formula by.
    fn named_by(self) -> &'static str {
        match self {
            Kind::Dynamic | Kind::Legacy => "'D1:D2*2'",
            Kind::DataTable => "data table",
        }
    }
}

/// A package of one sheet, Inputs, holding `D1:D2` as inputs, a formula of
/// `kind` over `E1:E2` and another over `G1` alone, with a calc chain entry
/// for each anchor.
fn package(workspace: &Workspace, kind: Kind) -> PathBuf {
    let sheet = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{NS}"><sheetData><row r="1"><c r="D1"><v>1</v></c>{}{}</row><row r="2"><c r="D2"><v>2</v></c><c r="E2"><v>4</v></c></row></sheetData></worksheet>"#,
        kind.anchor("E1", "E1:E2", "D1:D2*2", 2),
        kind.anchor("G1", "G1", "SUM(D1:D2)", 3),
    );
    let chain = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<calcChain xmlns="{NS}"><c r="E1" i="1" a="1"/><c r="G1" a="1"/></calcChain>"#
    );
    let dynamic = matches!(kind, Kind::Dynamic);
    let (metadata_type, metadata_rel) = match dynamic {
        true => (
            r#"<Override PartName="/xl/metadata.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml"/>"#,
            r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sheetMetadata" Target="metadata.xml"/>"#,
        ),
        false => ("", ""),
    };
    let content_types = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/>{metadata_type}</Types>"#
    );
    let workbook_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/>{metadata_rel}</Relationships>"#
    );
    // The metadata Excel 365 writes for a workbook holding dynamic arrays:
    // one metadata type, XLDAPR, and the one cell metadata record `cm="1"`
    // points at, saying the formula is dynamic.
    let metadata = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<metadata xmlns="{NS}" xmlns:xda="http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray"><metadataTypes count="1"><metadataType name="XLDAPR" minSupportedVersion="120000" copy="1" pasteAll="1" pasteValues="1" merge="1" splitFirst="1" rowColShift="1" clearFormats="1" clearComments="1" assign="1" coerce="1" cellMeta="1"/></metadataTypes><futureMetadata name="XLDAPR" count="1"><bk><extLst><ext uri="{{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}}"><xda:dynamicArrayProperties fDynamic="1" fCollapsed="0"/></ext></extLst></bk></futureMetadata><cellMetadata count="1"><bk><rc t="1" v="0"/></bk></cellMetadata></metadata>"#
    );
    let workbook =
        workbook_xml(r#"<sheets><sheet name="Inputs" sheetId="1" r:id="rId1"/></sheets>"#);
    let mut parts = vec![
        (CONTENT_TYPES, content_types.as_str()),
        (ROOT_RELS, ROOT_RELS_XML),
        (WORKBOOK, workbook.as_str()),
        (WORKBOOK_RELS, workbook_rels.as_str()),
        (SHEET1, sheet.as_str()),
        (CALC_CHAIN, chain.as_str()),
    ];
    if dynamic {
        parts.push((METADATA, metadata.as_str()));
    }
    workspace.zip("original.xlsx", &parts)
}

/// A writable copy of the package for `kind`, beside the original it was
/// copied from, which nothing writes to.
fn copies(label: &str, kind: Kind) -> (support::workspace::Copied, PathBuf) {
    let copied = built(&format!("{label}-{kind:?}"), |workspace| {
        let original = package(workspace, kind);
        let copy = workspace.dir().join("package.xlsx");
        std::fs::copy(&original, &copy).expect("a test must be able to copy its own package");
        copy
    });
    let original = copied.beside("original.xlsx");
    (copied, original)
}

fn batch(package: &Path, operations: Vec<Operation>) -> Rendered {
    under_json(verb::run(
        package,
        &Batch { operations },
        &Destination::InPlace,
        false,
        &Trace::Off,
    ))
}

/// Every single-cell write to `target`: `set` and `clear`, each with the
/// licence to replace a formula and without it.
fn every_write(target: &str) -> Vec<Operation> {
    let set = op::writing(target, WriteType::Number, "9");
    let clear = op::clearing(target);
    vec![
        set.clone(),
        op::replacing(set),
        clear.clone(),
        op::replacing(clear),
    ]
}

/// The message of a refusal, asserting it is one.
fn refusal(out: &Rendered, what: &str) -> String {
    assert_eq!(out.exit, 4, "{what}: {}", out.stdout);
    let body = envelope(out);
    assert_eq!(
        body["error"]["code"],
        serde_json::json!("refused"),
        "{what}"
    );
    body["error"]["message"]
        .as_str()
        .expect("a failed envelope carries a message")
        .to_owned()
}

#[test]
fn a_spill_cell_is_refused_whatever_the_flag_naming_the_anchor_and_its_ref() {
    for kind in KINDS {
        let (package, original) = copies("spill", kind);

        for operation in every_write("Inputs!E2") {
            let what = format!("{kind:?} {operation:?}");
            let message = refusal(&batch(&package, vec![operation]), &what);

            for named in ["E2", "E1", "E1:E2", kind.named_by()] {
                assert!(message.contains(named), "{what}: no {named} in: {message}");
            }
        }
        assert_same_bytes(&original, &package);
    }
}

#[test]
fn an_anchor_whose_ref_is_more_than_itself_is_refused_even_with_the_flag() {
    for kind in KINDS {
        let (package, original) = copies("anchor", kind);

        for operation in every_write("Inputs!E1") {
            let what = format!("{kind:?} {operation:?}");
            let message = refusal(&batch(&package, vec![operation]), &what);

            for named in ["E1", "E1:E2", kind.named_by()] {
                assert!(message.contains(named), "{what}: no {named} in: {message}");
            }
        }
        assert_same_bytes(&original, &package);
    }
}

/// A `ref` of one cell has no spill cells to strand, so the formula is an
/// ordinary one: refused without the licence, replaced with it, and its calc
/// chain entry goes with it while the other anchor's stays.
#[test]
fn an_array_formula_over_its_own_cell_alone_is_an_ordinary_formula() {
    for kind in KINDS {
        let (package, original) = copies("single", kind);

        let message = refusal(
            &batch(&package, vec![op::clearing("Inputs!G1")]),
            &format!("{kind:?}"),
        );
        assert!(message.contains("--replace-formula"), "{kind:?}: {message}");
        assert_same_bytes(&original, &package);

        let out = batch(&package, vec![op::replacing(op::clearing("Inputs!G1"))]);

        assert_eq!(out.exit, 0, "{kind:?}: {}", out.stdout);
        // Every attribute but the type stays where it was, as for any
        // cleared cell, the cell metadata pointer of a dynamic array with it.
        let cleared = match kind {
            Kind::Dynamic => r#"<c r="G1" cm="1"/>"#,
            Kind::Legacy | Kind::DataTable => r#"<c r="G1"/>"#,
        };
        assert_spliced(
            &part_text(&original, SHEET1),
            &part_text(&package, SHEET1),
            &kind.anchor("G1", "G1", "SUM(D1:D2)", 3),
            cleared,
        );
        let chain = part_text(&package, CALC_CHAIN);
        assert!(
            !chain.contains(r#"r="G1""#) && chain.contains(r#"r="E1""#),
            "{kind:?}: {chain}"
        );
    }
}

#[test]
fn a_batch_naming_a_spill_cell_is_refused_whole() {
    for kind in KINDS {
        let (package, original) = copies("batch", kind);

        let out = batch(
            &package,
            vec![
                op::writing("Inputs!D1", WriteType::Number, "5"),
                op::replacing(op::clearing("Inputs!E2")),
            ],
        );

        let message = refusal(&out, &format!("{kind:?}"));
        assert!(message.contains("E2"), "{kind:?}: {message}");
        assert_same_bytes(&original, &package);
    }
}

/// The guard reaches the cells of a `ref` and no others: the inputs it reads,
/// a cell beside its spill cell, and the row below it are written as before.
#[test]
fn a_cell_outside_every_ref_is_written_as_before() {
    for kind in KINDS {
        let (package, _) = copies("outside", kind);

        for target in ["Inputs!D2", "Inputs!F2", "Inputs!E3"] {
            let out = batch(&package, vec![op::writing(target, WriteType::Number, "5")]);
            assert_eq!(out.exit, 0, "{kind:?} {target}: {}", out.stdout);
        }
    }
}

/// The command line says the same as a batch: exit 4, `refused`.
#[test]
fn the_command_line_refuses_a_spill_cell_with_exit_4() {
    let (package, original) = copies("cli", Kind::Dynamic);
    let file = package.display().to_string();

    for args in [
        vec!["set", &file, "Inputs!E2", "9", "--type", "number", "--json"],
        vec!["clear", &file, "Inputs!E2", "--replace-formula", "--json"],
        vec!["clear", &file, "Inputs!E1", "--replace-formula", "--json"],
    ] {
        let out = run(&args);

        assert_eq!(exit_code(&out), 4, "{args:?}");
        assert_eq!(json(&out)["error"]["code"], serde_json::json!("refused"));
    }
    assert_same_bytes(&original, &package);
}
