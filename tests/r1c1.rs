//! Contract tests for `--r1c1` on `cells` and `get` (#74).
//!
//! The flag adds each formula's R1C1 form beside its text. What is asserted
//! here is the contract around the translation: that every copy of a
//! fill-down reports its master's form, whether or not the master was read;
//! that a formula with no form reports `null` and the read goes on; and that
//! without the flag nothing moves. The spelling of each form is asserted
//! case by case in `src/r1c1.rs`, where the fixture set is.

mod support;

use serde_json::{Value, json};
use support::binary::{exit_code, json as json_of, run};
use support::container::SHEET1;
use support::library::{envelope, in_text, targets, under_json};
use support::workspace::{Copied, built};
use xlsplice::cells::Filter;
use xlsplice::reference::Area;
use xlsplice::verb::{self, Trace};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

/// A mixed-anchor formula at C2 filled down to C5, a cross-sheet formula at
/// D2, a formula whose text cannot be read through at D3, and a child at D4
/// of a group whose master the sheet does not hold.
fn filled(label: &str) -> Copied {
    let sheet = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="{NS}"><sheetData>
<row r="1"><c r="A1"><v>1</v></c><c r="B1"><v>2</v></c></row>
<row r="2"><c r="C2"><f t="shared" ref="C2:C5" si="0">$A2*B$1</f><v>2</v></c><c r="D2"><f>'My Sheet'!$A$1+B2</f><v>1</v></c></row>
<row r="3"><c r="C3"><f t="shared" si="0"/><v>2</v></c><c r="D3"><f>"unterminated</f><v>0</v></c></row>
<row r="4"><c r="C4"><f t="shared" si="0"/><v>2</v></c><c r="D4"><f t="shared" si="7"/><v>0</v></c></row>
<row r="5"><c r="C5"><f t="shared" si="0"/><v>2</v></c></row>
</sheetData></worksheet>"#
    );
    built(label, |w| {
        let base = w.feature_package("base.xlsx");
        w.like("filled.xlsx", &base)
            .with_part(SHEET1, &sheet)
            .written()
    })
}

/// Each formula cell of the one sheet `body` answers for, by address, with
/// its formula object.
fn formulas(body: &Value) -> Vec<(String, Value)> {
    body["sheets"][0]["cells"]
        .as_array()
        .expect("cells is a list")
        .iter()
        .filter(|cell| !cell["formula"].is_null())
        .map(|cell| {
            (
                cell["cell"].as_str().expect("a cell").to_owned(),
                cell["formula"].clone(),
            )
        })
        .collect()
}

/// `cells --r1c1` on the Inputs sheet of `package`, under `filter`.
fn read(package: &std::path::Path, filter: &Filter) -> Value {
    let out = under_json(verb::cells_in(
        package,
        &targets(&["Inputs"]),
        filter,
        true,
        &Trace::Off,
    ));
    assert_eq!(out.exit, 0, "{}", out.stdout);
    envelope(&out)
}

#[test]
fn every_copy_of_a_fill_down_reports_its_masters_r1c1_form() {
    let package = filled("fill-down");

    let body = read(&package, &Filter::default());

    let forms: Vec<(String, Value)> = formulas(&body)
        .into_iter()
        .map(|(cell, formula)| (cell, formula["r1c1"].clone()))
        .collect();
    assert_eq!(
        forms,
        [
            ("C2".to_owned(), json!("RC1*R1C[-1]")),
            ("D2".to_owned(), json!("'My Sheet'!R1C1+RC[-2]")),
            ("C3".to_owned(), json!("RC1*R1C[-1]")),
            ("D3".to_owned(), json!(null)),
            ("C4".to_owned(), json!("RC1*R1C[-1]")),
            ("D4".to_owned(), json!(null)),
            ("C5".to_owned(), json!("RC1*R1C[-1]")),
        ]
    );
}

/// The text beside the form is what it always was: a child still carries
/// none of its own, and the formula that has no form keeps its text.
#[test]
fn the_text_beside_the_form_is_unchanged() {
    let package = filled("text-kept");

    let body = read(&package, &Filter::default());

    let found = formulas(&body);
    let text = |cell: &str| {
        let (_, formula) = found.iter().find(|(at, _)| at == cell).expect("a formula");
        formula["text"].clone()
    };
    assert_eq!(text("C2"), json!("$A2*B$1"));
    assert_eq!(text("C3"), json!(""));
    assert_eq!(text("D3"), json!("\"unterminated"));
}

/// A filter that drops the master still leaves its children their form.
#[test]
fn a_child_kept_without_its_master_still_has_the_masters_form() {
    let package = filled("master-dropped");
    let filter = Filter {
        areas: vec![Area::parse("C4:C5").expect("an area")],
        ..Filter::default()
    };

    let body = read(&package, &filter);

    let forms: Vec<Value> = formulas(&body)
        .into_iter()
        .map(|(_, formula)| formula["r1c1"].clone())
        .collect();
    assert_eq!(forms, [json!("RC1*R1C[-1]"), json!("RC1*R1C[-1]")]);
}

/// `get` reads the whole sheet in order, so a child asked for alone is
/// answered from a master nobody asked for.
#[test]
fn get_answers_a_child_asked_for_alone_with_its_masters_form() {
    let package = filled("get-child");

    let out = under_json(verb::get_in(
        &package,
        &targets(&["Inputs!C5", "Inputs!D3", "Inputs!A1"]),
        true,
        &Trace::Off,
    ));

    assert_eq!(out.exit, 0, "{}", out.stdout);
    let cells = &envelope(&out)["cells"];
    assert_eq!(cells[0]["formula"]["r1c1"], json!("RC1*R1C[-1]"));
    assert_eq!(cells[1]["formula"]["r1c1"], json!(null));
    assert_eq!(cells[2]["formula"], json!(null));
}

/// Without the flag a formula object has the four keys it always had.
#[test]
fn without_the_flag_no_formula_carries_an_r1c1_key() {
    let package = filled("no-flag");

    let body = envelope(&under_json(verb::cells(
        &package,
        &targets(&["Inputs"]),
        &Trace::Off,
    )));
    let got = envelope(&under_json(verb::get(
        &package,
        &targets(&["Inputs!C3"]),
        &Trace::Off,
    )));

    let keys = |formula: &Value| {
        let mut keys: Vec<String> = formula
            .as_object()
            .expect("a formula is an object")
            .keys()
            .cloned()
            .collect();
        keys.sort();
        keys
    };
    for (_, formula) in formulas(&body) {
        assert_eq!(keys(&formula), ["group", "range", "role", "text"]);
    }
    assert_eq!(
        keys(&got["cells"][0]["formula"]),
        ["group", "range", "role", "text"]
    );
}

/// The rows gain one column, last, and only under the flag: empty for a
/// cell with no formula and for a formula with no form.
#[test]
fn the_rows_end_with_an_r1c1_column_only_under_the_flag() {
    let package = filled("rows");
    let filter = Filter {
        areas: vec![
            Area::parse("A1").expect("an area"),
            Area::parse("C3:D3").expect("an area"),
        ],
        ..Filter::default()
    };
    let rows = |r1c1: bool| {
        let out = in_text(verb::cells_in(
            &package,
            &targets(&["Inputs"]),
            &filter,
            r1c1,
            &Trace::Off,
        ));
        assert_eq!(out.exit, 0, "{}", out.stderr);
        out.stdout
    };

    assert_eq!(
        rows(false),
        "Inputs!A1\tn\t1\t1\t0\t\t\t\t\ttrue\tfalse\n\
         Inputs!C3\tn\t2\t2\t0\t\tshared_child\t\t0\ttrue\tfalse\n\
         Inputs!D3\tn\t0\t0\t0\t\"unterminated\tplain\t\t\ttrue\tfalse\n"
    );
    assert_eq!(
        rows(true),
        "Inputs!A1\tn\t1\t1\t0\t\t\t\t\ttrue\tfalse\t\n\
         Inputs!C3\tn\t2\t2\t0\t\tshared_child\t\t0\ttrue\tfalse\tRC1*R1C[-1]\n\
         Inputs!D3\tn\t0\t0\t0\t\"unterminated\tplain\t\t\ttrue\tfalse\t\n"
    );
}

/// The flag is on the command line of both verbs.
#[test]
fn both_verbs_take_the_flag_from_the_command_line() {
    let package = filled("binary");
    let path = package.to_str().expect("a UTF-8 path");

    let cells = run(&["cells", path, "Inputs", "--formulas", "--r1c1", "--json"]);
    let got = run(&["get", path, "Inputs!C4", "--r1c1", "--json"]);

    assert_eq!(exit_code(&cells), 0, "{cells:?}");
    assert_eq!(
        json_of(&cells)["sheets"][0]["cells"][2]["formula"]["r1c1"],
        json!("RC1*R1C[-1]")
    );
    assert_eq!(exit_code(&got), 0, "{got:?}");
    assert_eq!(
        json_of(&got)["cells"][0]["formula"]["r1c1"],
        json!("RC1*R1C[-1]")
    );
}
