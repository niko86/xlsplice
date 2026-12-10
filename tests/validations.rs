//! Contract tests for `validations` (#56).
//!
//! A caller filling in a sheet needs to know what each input cell accepts,
//! and a list's choices most of all. `validations` answers with each sheet's
//! data validations as the part spells them: one block per sheet named, the
//! plain ones in part order and then the ones Excel 2010 keeps in the
//! extension list, which is where a list drawn from another sheet goes.
//!
//! These call the library in process, as `merged.rs` does. One spawns, for
//! what clap does with a sheet missing.

mod support;

use serde_json::json;
use support::binary::{exit_code, run};
use support::container::{CONTENT_TYPES, SHEET1, SHEET2, WORKBOOK, WORKBOOK_RELS};
use support::library::{envelope, in_text, targets, under_json};
use support::workspace::{
    Copied, FEATURE_CONTENT_TYPES_XML, WORKBOOK_RELS_XML, built, feature_workbook,
};
use xlsplice::render::Rendered;
use xlsplice::verb::{self, Trace};

const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";

/// A worksheet part holding one occupied cell and `envelope`, which is put
/// where Excel puts what follows the sheet data.
fn sheet_with(envelope: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>
  {envelope}
</worksheet>"#
    )
}

/// An extension list holding `validations` as Excel 2010 writes them, with
/// the two prefixes `x14` and `xm` bound as Excel binds them.
fn x14(validations: &str) -> String {
    format!(
        r#"<extLst><ext uri="{{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}}" xmlns:x14="{X14}"><x14:dataValidations count="1" xmlns:xm="{XM}">{validations}</x14:dataValidations></ext></extLst>"#
    )
}

/// The both-forms sheet: a plain list over two areas, a whole number
/// between two bounds, and an x14 list drawn from another sheet.
fn both_forms() -> String {
    let plain = r#"<dataValidations count="2"><dataValidation type="list" allowBlank="1" showErrorMessage="1" sqref="B2 D4:D9"><formula1>"yes,no"</formula1></dataValidation><dataValidation type="whole" operator="between" sqref="E2"><formula1>1</formula1><formula2>10</formula2></dataValidation></dataValidations>"#;
    let x14 = x14(
        r#"<x14:dataValidation type="list" allowBlank="1"><x14:formula1><xm:f>Notes!$A$1:$A$9</xm:f></x14:formula1><xm:sqref>C2:C5 F1</xm:sqref></x14:dataValidation>"#,
    );
    // Where Excel puts each: the plain ones before the page margins, the
    // extension list last of all.
    sheet_with(&format!(
        r#"{plain}<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/>{x14}"#
    ))
}

/// The feature package with validations in both forms on Inputs and one
/// plain one on Notes. Parameters has none, and no element either.
fn validated_package(label: &str) -> Copied {
    built(label, |w| {
        let base = w.feature_package("base.xlsx");
        w.like("validated.xlsx", &base)
            .with_part(SHEET1, &both_forms())
            .with_part(
                SHEET2,
                &sheet_with(
                    r#"<dataValidations count="1"><dataValidation type="decimal" operator="greaterThan" sqref="A1:A3"><formula1>0.5</formula1></dataValidation></dataValidations>"#,
                ),
            )
            .written()
    })
}

/// One sheet holding `xml` after its sheet data, in a package of its own.
fn one_sheet(label: &str, xml: &str) -> Copied {
    built(label, |w| {
        let base = w.feature_package("base.xlsx");
        w.like("one.xlsx", &base)
            .with_part(SHEET1, &sheet_with(xml))
            .written()
    })
}

/// The feature package with a fourth sheet, `Extra`, whose relationship has
/// the type `kind` and whose part at `part` holds `xml`.
fn with_extra_sheet(label: &str, kind: &str, part: &str, xml: &str) -> Copied {
    let workbook = feature_workbook().replace(
        "</sheets>",
        r#"<sheet name="Extra" sheetId="4" r:id="rId9"/></sheets>"#,
    );
    let rels = WORKBOOK_RELS_XML.replace(
        "</Relationships>",
        &format!(
            r#"<Relationship Id="rId9" Type="{kind}" Target="{}"/></Relationships>"#,
            part.trim_start_matches("xl/")
        ),
    );
    let content_types = FEATURE_CONTENT_TYPES_XML.replace(
        "</Types>",
        &format!(r#"<Override PartName="/{part}" ContentType="application/xml"/></Types>"#),
    );
    built(label, |w| {
        let base = w.feature_package("base.xlsx");
        w.like("extra.xlsx", &base)
            .with_part(CONTENT_TYPES, &content_types)
            .with_part(WORKBOOK, &workbook)
            .with_part(WORKBOOK_RELS, &rels)
            .with_part(part, xml)
            .written()
    })
}

fn validations_of(package: &std::path::Path, sheets: &[&str]) -> Rendered {
    under_json(verb::validations(package, &targets(sheets), &Trace::Off))
}

/// The envelope `validations` answers with for `sheets` of `package`, which
/// must succeed.
fn validations(package: &std::path::Path, sheets: &[&str]) -> serde_json::Value {
    let out = validations_of(package, sheets);
    assert_eq!(out.exit, 0, "validations {sheets:?}: {}", out.stdout);
    envelope(&out)
}

/// The envelope of a `validations` that must fail, for the sheets named.
fn failed(package: &std::path::Path, sheets: &[&str]) -> serde_json::Value {
    let out = validations_of(package, sheets);
    assert_ne!(out.exit, 0, "validations {sheets:?}: {}", out.stdout);
    envelope(&out)
}

#[test]
fn plain_validations_come_first_in_part_order_then_the_x14_ones() {
    let package = validated_package("both");

    let body = validations(&package, &["Inputs"]);

    assert_eq!(
        body["sheets"],
        json!([{"sheet": "Inputs", "validations": [
            {"type": "list", "operator": null, "formula1": "\"yes,no\"", "formula2": null,
             "ranges": ["B2", "D4:D9"], "allow_blank": true, "source": "plain"},
            {"type": "whole", "operator": "between", "formula1": "1", "formula2": "10",
             "ranges": ["E2"], "allow_blank": false, "source": "plain"},
            {"type": "list", "operator": null, "formula1": "Notes!$A$1:$A$9", "formula2": null,
             "ranges": ["C2:C5", "F1"], "allow_blank": true, "source": "x14"},
        ]}])
    );
}

/// Ranges are the `sqref` split on whitespace, in the order spelled and as
/// spelled: a case or a `$` the part writes is kept, and a run of spaces or
/// a line break between two areas parts them as one space does.
#[test]
fn every_area_a_validation_names_comes_back_in_the_order_spelled() {
    let package = one_sheet(
        "areas",
        &format!(
            r#"<dataValidations count="1"><dataValidation type="list" sqref="D4:D9  b2
$A$1:A3"><formula1>Notes!$A$1:$A$3</formula1></dataValidation></dataValidations>{}"#,
            x14(
                r#"<x14:dataValidation type="list"><x14:formula1><xm:f>Notes!$A$1</xm:f></x14:formula1><xm:sqref> H9 G1:G2
 a7</xm:sqref></x14:dataValidation>"#
            )
        ),
    );

    let body = validations(&package, &["Inputs"]);

    let ranges: Vec<_> = body["sheets"][0]["validations"]
        .as_array()
        .expect("validations is a list")
        .iter()
        .map(|validation| validation["ranges"].clone())
        .collect();
    assert_eq!(
        ranges,
        [
            json!(["D4:D9", "b2", "$A$1:A3"]),
            json!(["H9", "G1:G2", "a7"])
        ]
    );
}

/// Every type is answered, with its operator and both formulas as spelled;
/// a validation spelling no type has the schema's default, `none`.
#[test]
fn every_type_is_answered_with_its_operator_and_formulas() {
    let package = one_sheet(
        "types",
        r#"<dataValidations count="6">
  <dataValidation type="whole" operator="notBetween" allowBlank="true" sqref="A1"><formula1>-5</formula1><formula2>5</formula2></dataValidation>
  <dataValidation type="date" operator="lessThan" allowBlank="0" sqref="A2"><formula1>45000</formula1></dataValidation>
  <dataValidation type="time" operator="equal" allowBlank="false" sqref="A3"><formula1>0.5</formula1></dataValidation>
  <dataValidation type="textLength" operator="lessThanOrEqual" sqref="A4"><formula1>Inputs!$B$1</formula1></dataValidation>
  <dataValidation type="custom" sqref="A5"><formula1>ISNUMBER(A5)</formula1></dataValidation>
  <dataValidation allowBlank="1" sqref="A6"/>
</dataValidations>"#,
    );

    let body = validations(&package, &["Inputs"]);

    let answered: Vec<_> = body["sheets"][0]["validations"]
        .as_array()
        .expect("validations is a list")
        .iter()
        .map(|v| {
            json!([
                v["type"],
                v["operator"],
                v["formula1"],
                v["formula2"],
                v["allow_blank"],
                v["source"]
            ])
        })
        .collect();
    assert_eq!(
        answered,
        [
            json!(["whole", "notBetween", "-5", "5", true, "plain"]),
            json!(["date", "lessThan", "45000", null, false, "plain"]),
            json!(["time", "equal", "0.5", null, false, "plain"]),
            json!([
                "textLength",
                "lessThanOrEqual",
                "Inputs!$B$1",
                null,
                false,
                "plain"
            ]),
            json!(["custom", null, "ISNUMBER(A5)", null, false, "plain"]),
            json!(["none", null, null, null, true, "plain"]),
        ]
    );
}

/// The x14 form carries the same facts in other places: each formula inside
/// an `<xm:f>`, and the ranges in an `<xm:sqref>` element.
#[test]
fn an_x14_validation_that_is_not_a_list_is_answered_the_same_way() {
    let package = one_sheet(
        "x14-whole",
        &x14(
            r#"<x14:dataValidation type="whole" operator="between" allowBlank="1"><x14:formula1><xm:f>Notes!$A$1</xm:f></x14:formula1><x14:formula2><xm:f>Notes!$A$2</xm:f></x14:formula2><xm:sqref>B7</xm:sqref></x14:dataValidation>"#,
        ),
    );

    let body = validations(&package, &["Inputs"]);

    assert_eq!(
        body["sheets"][0]["validations"],
        json!([{"type": "whole", "operator": "between", "formula1": "Notes!$A$1",
                "formula2": "Notes!$A$2", "ranges": ["B7"], "allow_blank": true, "source": "x14"}])
    );
}

/// What makes an element an x14 validation is its namespace, not its
/// prefix: other prefixes read the same, and an element spelled `x14:` in
/// some other namespace is not one.
#[test]
fn x14_validations_are_known_by_namespace_not_by_prefix() {
    let package = one_sheet(
        "prefixes",
        &format!(
            r#"<extLst>
  <ext uri="{{CCE6A557-97BC-4b89-ADB6-D9C93CAAB3DF}}" xmlns:p="{X14}" xmlns:q="{XM}"><p:dataValidations count="1"><p:dataValidation type="list"><p:formula1><q:f>Notes!$A$1:$A$2</q:f></p:formula1><q:sqref>K1</q:sqref></p:dataValidation></p:dataValidations></ext>
  <ext uri="{{00000000-0000-0000-0000-000000000000}}" xmlns:x14="urn:example:other"><x14:dataValidations count="1"><x14:dataValidation type="list"><x14:formula1>1</x14:formula1></x14:dataValidation></x14:dataValidations></ext>
</extLst>"#
        ),
    );

    let body = validations(&package, &["Inputs"]);

    assert_eq!(
        body["sheets"][0]["validations"],
        json!([{"type": "list", "operator": null, "formula1": "Notes!$A$1:$A$2", "formula2": null,
                "ranges": ["K1"], "allow_blank": false, "source": "x14"}])
    );
}

/// A part a re-serialising tool wrote carries a prefix on every element of
/// the main namespace, and reads the same as one without.
#[test]
fn a_prefixed_worksheet_reads_the_same_as_an_unprefixed_one() {
    let package = built("prefixed", |w| {
        let base = w.feature_package("base.xlsx");
        w.like("prefixed.xlsx", &base)
            .with_part(
                SHEET1,
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<x:worksheet xmlns:x="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><x:sheetData/><x:dataValidations count="1"><x:dataValidation type="list" sqref="C2"><x:formula1>"a,b"</x:formula1></x:dataValidation></x:dataValidations></x:worksheet>"#,
            )
            .written()
    });

    let body = validations(&package, &["Inputs"]);

    assert_eq!(
        body["sheets"][0]["validations"],
        json!([{"type": "list", "operator": null, "formula1": "\"a,b\"", "formula2": null,
                "ranges": ["C2"], "allow_blank": false, "source": "plain"}])
    );
}

#[test]
fn a_sheet_without_validations_answers_with_none() {
    let package = validated_package("none");
    let empty = one_sheet(
        "empty-element",
        &format!(
            r#"<dataValidations count="0"/>{}"#,
            x14("").replace(r#"count="1""#, r#"count="0""#)
        ),
    );

    let body = validations(&package, &["Parameters"]);
    let emptied = validations(&empty, &["Inputs"]);

    assert_eq!(
        body["sheets"],
        json!([{"sheet": "Parameters", "validations": []}])
    );
    assert_eq!(emptied["sheets"][0]["validations"], json!([]));
}

/// Sheets come back one block each, in the order named and in the package's
/// own spelling, and a sheet named twice is answered twice.
#[test]
fn a_sheet_named_twice_is_answered_twice_in_the_packages_spelling() {
    let package = validated_package("twice");

    let body = validations(&package, &["notes", "PARAMETERS", "Notes"]);

    let sheets: Vec<_> = body["sheets"]
        .as_array()
        .expect("sheets is a list")
        .iter()
        .map(|block| block["sheet"].clone())
        .collect();
    assert_eq!(
        sheets,
        [json!("Notes"), json!("Parameters"), json!("Notes")]
    );
    assert_eq!(body["sheets"][0], body["sheets"][2]);
    assert_eq!(
        body["sheets"][0]["validations"],
        json!([{"type": "decimal", "operator": "greaterThan", "formula1": "0.5", "formula2": null,
                "ranges": ["A1:A3"], "allow_blank": false, "source": "plain"}])
    );
}

/// One row per validation: the sheet, then the fields in payload order, the
/// ranges joined by a space and a field the payload has as `null` empty.
#[test]
fn the_rows_are_one_per_validation_with_the_sheet_beside_it() {
    let package = validated_package("rows");

    let out = in_text(verb::validations(
        &package,
        &targets(&["Parameters", "inputs", "Notes"]),
        &Trace::Off,
    ));

    assert_eq!(out.exit, 0);
    assert_eq!(out.stderr, "");
    assert_eq!(
        out.stdout,
        "Inputs\tlist\t\t\"yes,no\"\t\tB2 D4:D9\ttrue\tplain\n\
         Inputs\twhole\tbetween\t1\t10\tE2\tfalse\tplain\n\
         Inputs\tlist\t\tNotes!$A$1:$A$9\t\tC2:C5 F1\ttrue\tx14\n\
         Notes\tdecimal\tgreaterThan\t0.5\t\tA1:A3\tfalse\tplain\n"
    );
}

#[test]
fn an_unknown_sheet_is_not_found_and_the_message_lists_the_sheets() {
    let package = validated_package("unknown");

    let body = failed(&package, &["Inputs", "Nowhere"]);

    assert_eq!(body["error"]["code"], json!("not_found"));
    let message = body["error"]["message"].as_str().expect("a message");
    assert!(message.contains("Nowhere"), "{message}");
    assert!(message.contains("Inputs, Notes, Parameters"), "{message}");
    assert_eq!(body.get("sheets"), None);
}

/// A sheet that is not a worksheet is refused as `cells` and `merged`
/// refuse it, rather than answered with no validations.
#[test]
fn a_sheet_that_is_not_a_worksheet_is_refused() {
    for (kind, part, xml, said) in [
        (
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet",
            "xl/chartsheets/sheet1.xml",
            r#"<chartsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
            "chartsheet",
        ),
        (
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/dialogsheet",
            "xl/dialogsheets/sheet1.xml",
            r#"<dialogsheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#,
            "dialogsheet",
        ),
        (
            "http://schemas.microsoft.com/office/2006/relationships/xlMacrosheet",
            "xl/macrosheets/sheet1.xml",
            r#"<xm:macrosheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><sheetData/></xm:macrosheet>"#,
            "macrosheet",
        ),
    ] {
        let package = with_extra_sheet(said, kind, part, xml);

        let out = validations_of(&package, &["Extra"]);

        assert_eq!(out.exit, 4, "{said}: {}", out.stdout);
        let body = envelope(&out);
        assert_eq!(body["error"]["code"], json!("refused"), "{said}");
        let message = body["error"]["message"].as_str().expect("a message");
        assert!(message.contains("'Extra'"), "{said}: {message}");
        assert!(message.contains(said), "{said}: {message}");
    }
}

/// `sqref` is required, and a validation naming no cells is the part
/// disagreeing with itself: the read fails naming the sheet, in either form.
#[test]
fn a_validation_naming_no_cells_is_unreadable_and_names_its_sheet() {
    for xml in [
        r#"<dataValidations count="1"><dataValidation type="list"><formula1>"a"</formula1></dataValidation></dataValidations>"#.to_owned(),
        x14(
            r#"<x14:dataValidation type="list"><x14:formula1><xm:f>Notes!$A$1</xm:f></x14:formula1></x14:dataValidation>"#,
        ),
    ] {
        let package = one_sheet("no-sqref", &xml);

        let body = failed(&package, &["inputs"]);

        assert_eq!(body["error"]["code"], json!("unreadable"), "{xml}");
        let message = body["error"]["message"].as_str().expect("a message");
        assert!(message.contains("'Inputs'"), "{message}");
        assert_eq!(body.get("sheets"), None);
    }
}

/// `validations` reads the envelope and no cell, so a cell `cells` would
/// refuse as unreadable does not stop it.
#[test]
fn a_cell_that_cannot_be_read_does_not_stop_the_validations_being_read() {
    let package = built("unread-cell", |w| {
        let base = w.feature_package("base.xlsx");
        w.like("unread-cell.xlsx", &base)
            .with_part(
                SHEET1,
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1"><c r="B1"><v>abc</v></c></row></sheetData>
  <dataValidations count="1"><dataValidation type="list" sqref="B1"><formula1>"a"</formula1></dataValidation></dataValidations>
</worksheet>"#,
            )
            .written()
    });

    let cells = under_json(verb::cells(&package, &targets(&["Inputs"]), &Trace::Off));
    assert_eq!(envelope(&cells)["error"]["code"], json!("unreadable"));

    let body = validations(&package, &["Inputs"]);
    assert_eq!(body["sheets"][0]["validations"][0]["ranges"], json!(["B1"]));
}

#[test]
fn validations_needs_a_package_and_at_least_one_sheet() {
    let out = run(&["validations", "book.xlsx"]);

    assert_eq!(exit_code(&out), 2);
}
