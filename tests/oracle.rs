//! What real Excel makes of what xlsplice wrote.
//!
//! Every other suite holds a written package against bytes the test spells
//! out, which says the splice landed where it was meant to and nothing else
//! moved. It cannot say whether Excel will open the result without complaint,
//! because the only thing that knows that is Excel. So these open the package
//! in Excel and ask.
//!
//! They are ignored, all of them. Driving a GUI application needs a
//! logged-in session, has Excel to itself while it runs, and takes the
//! better part of a minute for a cold Excel. Nothing here runs
//! unless it is asked for:
//!
//! ```text
//! cargo test --test oracle -- --ignored --test-threads=1
//! ```
//!
//! One at a time, because on the Mac there is one Excel, and the cases have
//! to take turns at it. It opens each package behind whatever is in front,
//! so the machine stays usable while it runs, for anything but Excel. Windows needs no such thing: Excel
//! is invisible there and every case gets its own, and the lab machine ran the
//! whole suite both ways on 2026-09-14 to the same verdicts. The flag stays in
//! the line above because that line is the one that is right on both.
//!
//! On a machine with no Excel, or an operating system with no backend, they
//! skip and say so. `EXCEL_ORACLE=require` turns a skip into a failure,
//! for the machine where the oracle is meant to run.
//!
//! The oracle itself is the `excel-oracle` crate, which holds how Excel is
//! driven and the tests of its policy that need no Excel. What is here is
//! what xlsplice puts in front of it.
//!
//! ## What is put in front of Excel
//!
//! The four fixtures Excel saved, which must open clean, and a package whose
//! worksheet envelope has been put out of order, which must not — the pair
//! that says a clean verdict means something.
//!
//! Then every shape the spec names: each write type over a cell that was
//! there; a cell and a row that were not; a date serial in an inserted cell
//! taking a date style from its column and, separately, from its row; a
//! shared-string cell overwritten with inline text; a replaced formula with
//! its chain entry removed; two children of one shared formula overwritten, so
//! that the master's range is left naming cells in no group; the chain part
//! removed when it became empty; a
//! created custom properties part; a created calculation element; and a
//! macro-enabled package written into.
//!
//! Then the four shapes the per-verb suites write that none of those reach: a
//! cell cleared to its style, a custom property taken out from between two
//! that stay, a write through a defined name into a merged anchor, and a
//! mixed batch landing in one rebuild.
//!
//! Then what a range clear takes out whole (#106): a shared group, master
//! and all; an array formula with its spill cells; a calc chain thinned on
//! two sheets by one range clear each; and a chain emptied by a range clear.
//!
//! Then a single-cell dynamic array replaced by a value (#113), its cell left
//! without the `cm` that pointed at the metadata part's record for it.
//!
//! Then what a block writes (#124): cells and whole rows the sheet did not
//! hold, numbers and inline text, put in by one batch that also sets the
//! flag; and a whole shared group written over with values under
//! `--replace-formula`.
//!
//! Then the fixed operation set of [`support::corpus`] over every fixture,
//! and over every corpus package where there is a corpus. That set is what
//! the byte-preservation suite in `corpus.rs` puts a whole package through;
//! the per-operation suites go further over the fixtures, and what they write
//! reaches Excel through the named cases above rather than through this.
//!
//! Three of the shapes no fixture has, because Excel saved none like them: a
//! row whose custom format is a date format, a workbook with no calculation
//! element, and a chain short enough to empty. Each is built or derived by
//! the case that needs it, and each such case asks Excel about the package it
//! starts from as well as the one xlsplice wrote, so that a repair is never
//! ambiguous about which of the two Excel objected to.
//!
//! Then the formula cells #135 will write, built by hand before any of it is
//! (#137): a plain formula with no cached value and no calc chain entry, in a
//! package with a chain and in one without; and one shared formula over 500
//! rows, master and 499 children, none of them with a cached value or an
//! entry. Each is asked about with full calc on load off and on, and what
//! Excel shows in the written cells is printed for the record on #137. Beside
//! them, a formula whose cached value is stale, under full calc on load off,
//! says whether Excel calculated anything on opening that had a cached value
//! already.
//!
//! Then the formula writes of #135 themselves, as xlsplice writes them
//! (#140): a single formula into an empty cell and over a value, a formula
//! written over 500 rows under both settings of full calc on load, a shared
//! group Excel wrote replaced whole, a formula over a range in the
//! macro-enabled fixture, and formulas in one batch with `calc`. Each prints
//! what Excel shows in the written cells. Beside them, the two group numbers
//! #139 can write that #137 did not show Excel: one above unused numbers, and
//! one near the top of what `si` holds.
//!
//! Then the published formula cases (#142): each case built as the formula
//! cases suite builds it, in a package holding what its formulas name, and
//! Excel asked for every cell's R1C1 form, which must group the cells as the
//! file says. The three cases the file calls xlsplice's choice are printed
//! and not judged.
//!
//! And one package that is not about writing at all (#61): cells spelling
//! their protection each of the ways that issue lists, built in code, where
//! Excel is asked not whether it opens the package but whether each cell is
//! locked and its formula hidden, and `cells` is held to the same answer.

mod support;

use std::path::Path;

use std::collections::HashMap;

use excel_oracle::{Protection, Verdict, asked, asked_protection, asked_r1c1, asked_shown};
use support::container::{
    CALC_CHAIN, CONTENT_TYPES, SHEET1, WORKBOOK, WORKBOOK_RELS, part_text, parts,
};
use support::corpus;
use support::formula_cases::{self, PUBLISHED, Role, grouped, package_of, package_of_cells};
use support::library::op;
use support::library::{envelope, under_json};
use support::promotion::{Hand, by_hand};
use support::workspace::{
    ARRAY_OVER_E1_G1, Copied, DYNAMIC_ARRAY_METADATA, GROUPS_ON_TWO_SHEETS, PROTECTION_SPELLINGS,
    Workspace, built, copy_from, copy_of, fixture,
};
use xlsplice::batch::Batch;
use xlsplice::batch::Destination;
use xlsplice::batch::WriteType;
use xlsplice::cells::Filter;
use xlsplice::reference::Cell;
use xlsplice::verb::{self, Trace};

/// The four fixtures, which Excel saved and so must open clean.
const FIXTURES: [&str; 4] = [
    "plain.xlsx",
    "macros.xlsm",
    "feature.xlsx",
    "dated-row.xlsx",
];

/// The calls that put a package in front of Excel: a case makes the first
/// itself, or the second, which makes the first for every output of a set,
/// or the third and fourth, which ask Excel about the cells of the packages
/// they put in front of it, and the fifth, which asks for R1C1 forms.
/// Nothing else here reaches Excel.
///
/// Named up here, above the first case, so that the test that reads this file
/// for them does not find its own body among the things it is looking for.
/// They used to be spelled in halves and joined at run time for that reason.
const REACHES_EXCEL: [&str; 6] = [
    "assert_verdict(",
    "opens_clean_after_the_fixed_set(",
    "assert_protection_as_excel_reads_it(",
    "shown_on_clean_opens(",
    "r1c1_forms_as_excel_gives_them(",
    "promotions_as_excel_reads_them(",
];

/// The gate that keeps Excel out of an ordinary build, as a case carries it.
/// Every case that reaches Excel has this and nothing else here does, which
/// is the pairing the test at the foot of this file holds both ways round.
const DRIVES_EXCEL: &str = "\n#[ignore = \"drives Excel\"]";

/// Ask the oracle, and assert the answer, unless there is no oracle to ask.
///
/// Answers whether there was an oracle to ask, so that a case putting many
/// packages in front of Excel can say how many of them Excel actually saw. A
/// skip is not a pass, and a run that counted cases rather than answers would
/// say it had opened packages it never opened.
fn assert_verdict(package: &Path, wanted: Verdict, what: &str) -> bool {
    let Some(said) = asked(package) else {
        return false;
    };
    assert_eq!(said, wanted, "{what}");
    true
}

/// Ask Excel whether each cell #61 asks about is locked and hidden, and
/// assert that `cells` says the same of every one; unless there is no oracle
/// to ask. Answers whether there was.
///
/// Every disagreement is gathered before anything fails, because what a
/// disagreement means is which question it answers: one row wrong is one
/// rule to correct, and a run that stopped at the first would hide the rest.
/// A cell `cells` did not answer for is a disagreement too, not a row left
/// out. Excel's whole answer is printed either way, for the record on #61.
fn assert_protection_as_excel_reads_it(package: &Path) -> bool {
    let asked: Vec<&str> = PROTECTION_SPELLINGS.iter().map(|(cell, _)| *cell).collect();
    let Some(answer) = asked_protection(package, &asked) else {
        return false;
    };
    let excel = answer.unwrap_or_else(|verdict| {
        panic!("Excel must open the package clean before it can say anything: {verdict:?}")
    });
    let read = envelope(&under_json(verb::cells(
        package,
        &["Protection".to_owned()],
        &Trace::Off,
    )));
    let ours = |wanted: &str| {
        read["sheets"][0]["cells"]
            .as_array()
            .expect("the sheet's cells")
            .iter()
            .find(|cell| cell["cell"] == wanted)
            .map(|cell| Protection {
                locked: cell["locked"].as_bool().expect("locked"),
                hidden: cell["hidden"].as_bool().expect("hidden"),
            })
    };
    let mut disagreements = Vec::new();
    for ((cell, question), said) in PROTECTION_SPELLINGS.iter().zip(&excel) {
        let ours = ours(cell);
        eprintln!("{cell}: Excel says {said:?}; cells says {ours:?} ({question})");
        if ours != Some(*said) {
            disagreements.push(format!(
                "{cell} ({question}): Excel {said:?}, cells {ours:?}"
            ));
        }
    }
    assert!(
        disagreements.is_empty(),
        "Excel and cells disagree on {} of {} cells:\n{}",
        disagreements.len(),
        asked.len(),
        disagreements.join("\n")
    );
    true
}

/// Ask Excel to open each of `packages`, named by its setting of full calc on
/// load, and what it shows in each of `cells`; unless there is no oracle to
/// ask, which is `None`. Answers what was shown, a list for each package in
/// the order given.
///
/// What Excel said of every package is printed before any is held to opening
/// clean, because #137's record is each case under both settings: a repair
/// under one must not cost the answer under the other.
fn shown_on_clean_opens(
    packages: &[(&str, Copied)],
    cells: &[&str],
    what: &str,
) -> Option<Vec<Vec<String>>> {
    let mut answers = Vec::new();
    for (setting, package) in packages {
        let answer = asked_shown(package, cells)?;
        match &answer {
            Ok(shown) => {
                for (cell, text) in cells.iter().zip(shown) {
                    eprintln!(
                        "{what}, full calc on load {setting}: Clean, and Excel shows {text:?} in {cell}"
                    );
                }
            }
            Err(verdict) => eprintln!("{what}, full calc on load {setting}: {verdict:?}"),
        }
        answers.push(answer);
    }
    Some(
        answers
            .into_iter()
            .zip(packages)
            .map(|(answer, (setting, _))| {
                answer.unwrap_or_else(|verdict| {
                    panic!(
                        "{what}, full calc on load {setting}: Excel must open it clean, \
                         and said {verdict:?}"
                    )
                })
            })
            .collect(),
    )
}

#[test]
#[ignore = "drives Excel"]
fn the_fixtures_excel_saved_open_clean() {
    for name in FIXTURES {
        let path = copy_of("oracle-fixture", name);

        assert_verdict(&path, Verdict::Clean, name);
    }
}

/// The other half of the pair: a package that is wrong in a way Excel minds,
/// so that a clean verdict is known to mean something. The worksheet's
/// envelope elements have a fixed order, and `dimension` moved to after
/// `sheetData` breaks it while leaving the part valid XML and the container
/// intact — the smallest thing that is wrong at the schema and nowhere else.
#[test]
#[ignore = "drives Excel"]
fn a_worksheet_whose_envelope_is_out_of_order_demands_repair() {
    let plain = fixture("plain.xlsx");
    let sheet = part_text(&plain, SHEET1);
    let dimension = element(&sheet, "<dimension");
    let reordered = sheet.replacen(&dimension, "", 1).replacen(
        "</sheetData>",
        &format!("</sheetData>{dimension}"),
        1,
    );
    assert_ne!(reordered, sheet, "the test must have moved something");
    // The container is rebuilt around the fixture's own parts rather than
    // spliced, because this is a test building a package that is deliberately
    // wrong, not the tool writing one.
    let broken = built("oracle-broken", |workspace| {
        workspace
            .like("broken.xlsx", &plain)
            .with_part(SHEET1, &reordered)
            .written()
    });

    assert_verdict(&broken, Verdict::Repair, "a reordered worksheet envelope");
}

/// The writes the byte-preservation suites make, put in front of Excel. Each
/// is the write those suites already assert the bytes of; what is new here is
/// that Excel opens the result without a word.
#[test]
#[ignore = "drives Excel"]
fn a_number_write_opens_clean() {
    let path = copy_of("oracle-number", "plain.xlsx");
    verb::set(
        &path,
        "Sheet1!A1",
        WriteType::Number,
        "42",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a number write must land");

    assert_verdict(&path, Verdict::Clean, "a number written over a number");
}

#[test]
#[ignore = "drives Excel"]
fn a_text_write_opens_clean() {
    let path = copy_of("oracle-text", "plain.xlsx");
    verb::set(
        &path,
        "Sheet1!A2",
        WriteType::Text,
        "written",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a text write must land");

    assert_verdict(&path, Verdict::Clean, "text written over a number");
}

#[test]
#[ignore = "drives Excel"]
fn a_boolean_write_opens_clean() {
    let path = copy_of("oracle-boolean", "plain.xlsx");
    verb::set(
        &path,
        "Sheet1!D1",
        WriteType::Bool,
        "false",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a boolean write must land");

    assert_verdict(&path, Verdict::Clean, "a boolean written over a boolean");
}

/// The one that ADR-0001 rests on. Text is written as an inline string, so a
/// cell that pointed into the shared string table stops pointing at it and
/// the entry it used is left orphaned with a `count` that no longer adds up.
/// The claim there is that Excel does not mind; this is what says so.
#[test]
#[ignore = "drives Excel"]
fn a_shared_string_cell_overwritten_inline_opens_clean() {
    let path = copy_of("oracle-shared", "plain.xlsx");
    verb::set(
        &path,
        "Sheet1!B1",
        WriteType::Text,
        "goodbye",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a write over a shared string must land");
    assert!(
        part_text(&path, SHEET1).contains(r#"<c r="B1" t="inlineStr">"#),
        "the write must have gone in as an inline string for this to be the case it is"
    );

    assert_verdict(&path, Verdict::Clean, "an orphaned shared string");
}

/// A date is a number under a format, so what lands in the cell is a serial
/// and what says it is a date is the style the cell already carried. C1 of
/// the plain fixture is Excel's own date cell, which is the one to write into
/// for the question to be about the serial rather than about the format.
#[test]
#[ignore = "drives Excel"]
fn a_date_write_opens_clean() {
    let path = copy_of("oracle-date", "plain.xlsx");
    verb::set(
        &path,
        "Sheet1!C1",
        WriteType::Date,
        "2026-12-25",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a date write must land");

    assert_verdict(&path, Verdict::Clean, "a serial written over a serial");
}

/// A template carries an element only for the cells something is already in,
/// so a hydration writes into cells the part does not hold. Row 1 of the
/// feature fixture holds A1, D1 and E1, so B1 goes in between two of them.
#[test]
#[ignore = "drives Excel"]
fn an_inserted_cell_opens_clean() {
    let path = copy_of("oracle-cell", "feature.xlsx");
    verb::set(
        &path,
        "Inputs!B1",
        WriteType::Number,
        "9",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a write to an absent cell must land");
    assert!(
        part_text(&path, SHEET1).contains(r#"<c r="B1"><v>9</v></c>"#),
        "the cell must have gone in for this to be the case it is"
    );

    assert_verdict(&path, Verdict::Clean, "a cell put into a row");
}

/// The same, one level up: the sheet holds rows 1 to 5 and row 7, and the
/// row put in after the last of them takes the cell with it. The dimension
/// element still says `A1:G7`, which is what this case is really asking Excel
/// about: a sheet holding a cell outside the range it declares.
#[test]
#[ignore = "drives Excel"]
fn an_inserted_row_opens_clean() {
    let path = copy_of("oracle-row", "feature.xlsx");
    verb::set(
        &path,
        "Inputs!A9",
        WriteType::Number,
        "9",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a write to an absent row must land");
    let written = part_text(&path, SHEET1);
    assert!(
        written.contains(r#"<row r="9"><c r="A9"><v>9</v></c></row>"#),
        "the row must have gone in for this to be the case it is"
    );
    assert!(
        written.contains(r#"<dimension ref="A1:G7"/>"#),
        "and the dimension must still be the one the fixture declared"
    );

    assert_verdict(&path, Verdict::Clean, "a row put into the sheet data");
}

/// A cell that was not there has no style of its own, so it takes the one
/// Excel would show it under. Column G of the feature fixture is styled with
/// a date format, so a date written into G1 renders as a date only if the
/// inherited style came with it.
#[test]
#[ignore = "drives Excel"]
fn a_date_inheriting_a_date_style_from_its_column_opens_clean() {
    let path = copy_of("oracle-date-column", "feature.xlsx");
    verb::set(
        &path,
        "Inputs!G1",
        WriteType::Date,
        "2026-09-11",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a date written into an absent cell must land");
    assert!(
        part_text(&path, SHEET1).contains(r#"<c r="G1" s="2"><v>46276</v></c>"#),
        "the cell must have taken the column's date style for this to be the case it is"
    );

    assert_verdict(&path, Verdict::Clean, "a date under a column's style");
}

/// The other half of the inheritance, and the fixture saved for it: row 7 of
/// `dated-row.xlsx` carries a custom row format that is a date format, and
/// `B7` is a cell of that row which is not there. So a date written into it
/// can render as a date only if the style it took is the row's.
///
/// No other fixture can be asked for this. Row 7 of `feature.xlsx` declares a
/// custom format too, but a bold one, which is why this case derived the
/// package it needed until #28 saved one.
#[test]
#[ignore = "drives Excel"]
fn a_date_inheriting_a_date_style_from_its_row_opens_clean() {
    let path = copy_of("oracle-date-row", "dated-row.xlsx");
    verb::set(
        &path,
        "Inputs!B7",
        WriteType::Date,
        "2026-09-11",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a date written into an absent cell must land");
    assert!(
        part_text(&path, SHEET1).contains(r#"<c r="B7" s="1"><v>46276</v></c>"#),
        "the cell must have taken the row's date style for this to be the case it is"
    );

    assert_verdict(&path, Verdict::Clean, "a date under a row's style");
}

/// A formula replaced by a value leaves its entry in the calc chain naming a
/// cell that no longer holds a formula, which is the inconsistency the chain
/// maintenance exists to prevent. D1 of the feature fixture is a plain
/// formula with an entry of its own, and both go in the one operation.
#[test]
#[ignore = "drives Excel"]
fn a_replaced_formula_and_the_chain_entry_it_took_with_it_open_clean() {
    let path = copy_of("oracle-formula", "feature.xlsx");
    verb::run(
        &path,
        &Batch {
            operations: vec![op::replacing(op::writing(
                "Inputs!D1",
                WriteType::Number,
                "15",
            ))],
        },
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a licensed write over a formula must land");
    assert!(
        !part_text(&path, "xl/calcChain.xml").contains(r#"r="D1""#),
        "the entry must have gone for this to be the case it is"
    );

    assert_verdict(&path, Verdict::Clean, "a formula replaced by its value");
}

/// A child overwritten stops carrying its group and the master keeps its
/// range, which then names a cell that is in no group. #46 settled that the
/// range is advisory and nothing narrows it, on the corpus finding that Excel
/// writes the shape itself: 1,070 groups over-cover, 777 of them at a hole
/// inside the range — see
/// `docs/research/2026-09-16-the-shared-formula-range-in-the-corpus.md`.
///
/// What the corpus cannot say is whether Excel minds the shape *xlsplice*
/// produces, because the fixed operation set carries no flag and so passes
/// over every formula cell, never writing into a group. This is the case that
/// asks. `Inputs!E2` of the feature fixture is a master over `E2:E5`, so one
/// batch makes both holes there are: `E3` inside the range, and `E5` past the
/// last member it has left.
#[test]
#[ignore = "drives Excel"]
fn a_shared_range_left_naming_cells_in_no_group_opens_clean() {
    let path = copy_of("oracle-shared-range", "feature.xlsx");
    verb::run(
        &path,
        &Batch {
            operations: vec![
                op::replacing(op::writing("Inputs!E3", WriteType::Number, "31")),
                op::replacing(op::writing("Inputs!E5", WriteType::Number, "53")),
            ],
        },
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a licensed write over two children must land");

    let sheet = part_text(&path, SHEET1);
    assert!(
        sheet.contains(r#"<f t="shared" ref="E2:E5" si="0">A2*2</f>"#),
        "the master must keep its range for this to be the case it is: {sheet}"
    );
    for (cell, value) in [("E3", "31"), ("E5", "53")] {
        assert!(
            sheet.contains(&format!(r#"<c r="{cell}"><v>{value}</v></c>"#)),
            "{cell} must be a plain value cell in no group: {sheet}"
        );
    }
    assert!(
        sheet.contains(r#"<c r="E4"><f t="shared" si="0"/>"#),
        "E4 must still take its formula from the master: {sheet}"
    );

    assert_verdict(
        &path,
        Verdict::Clean,
        "a shared range naming cells that are in no group",
    );
}

/// The last formula of a package takes the whole chain with it: the part
/// goes, and so do the relationship that reached it and the content-type
/// override that named it, because a package naming a part it does not hold
/// is exactly what Excel offers to repair. No fixture carries a chain short
/// enough to empty, so the package is built for the case, and Excel is asked
/// about it before it is written into as well as after.
#[test]
#[ignore = "drives Excel"]
fn a_package_whose_calc_chain_became_empty_opens_clean() {
    let workspace = Workspace::new("oracle-chain");
    let path = workspace.chained_package(
        "chained.xlsx",
        r#"<c r="A1"><f>1+1</f><v>2</v></c>"#,
        r#"<c r="A1" i="1"/>"#,
    );
    assert_verdict(&path, Verdict::Clean, "the package this case starts from");

    verb::run(
        &path,
        &Batch {
            operations: vec![op::replacing(op::writing(
                "Inputs!A1",
                WriteType::Number,
                "2",
            ))],
        },
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a licensed write over the one formula must land");

    assert!(
        !support::container::parts(&path)
            .iter()
            .any(|part| part.path == "xl/calcChain.xml"),
        "the chain must have gone for this to be the case it is"
    );
    assert_verdict(&path, Verdict::Clean, "a package whose chain was emptied");
}

/// A template with no custom properties gets the part, its relationship and
/// its content-type override, all three at once. The plain fixture carries
/// none, so it is the one to stamp.
#[test]
#[ignore = "drives Excel"]
fn a_created_custom_properties_part_opens_clean() {
    let path = copy_of("oracle-props", "plain.xlsx");
    assert!(
        !support::container::parts(&path)
            .iter()
            .any(|part| part.path == "docProps/custom.xml"),
        "the plain fixture carries no custom properties, which is why it is this case"
    );

    verb::run(
        &path,
        &Batch {
            operations: vec![op::stamping(
                "Stamp.Text",
                WriteType::Text,
                "xlsplice was here",
            )],
        },
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a property set must land");

    assert_verdict(&path, Verdict::Clean, "a created custom properties part");
}

/// A workbook with no calculation element gets one, after its sheets. Every
/// fixture carries the element Excel writes, so the case derives a package
/// without it — the element is optional, and a package Excel saved without
/// one is a package Excel opens — and asks Excel about that as well.
#[test]
#[ignore = "drives Excel"]
fn a_created_calculation_element_opens_clean() {
    let plain = fixture("plain.xlsx");
    let workbook = part_text(&plain, WORKBOOK);
    let without = workbook.replacen(r#"<calcPr calcId="181029"/>"#, "", 1);
    assert_ne!(
        without, workbook,
        "the test must have taken the element out"
    );
    let derived = built("oracle-calc", |workspace| {
        workspace
            .like("no-calc.xlsx", &plain)
            .with_part(WORKBOOK, &without)
            .written()
    });
    assert_verdict(&derived, Verdict::Clean, "the package this case derives");

    verb::run(
        &derived,
        &Batch {
            operations: vec![op::calculating(true)],
        },
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("the flag must land");

    assert!(
        part_text(&derived, "xl/workbook.xml").contains(r#"<calcPr fullCalcOnLoad="1"/>"#),
        "the element must have been created for this to be the case it is"
    );
    assert_verdict(&derived, Verdict::Clean, "a created calculation element");
}

/// A macro-enabled package passes through with its VBA project untouched, and
/// Excel is the one that says whether a project it did not write the
/// container around still loads.
#[test]
#[ignore = "drives Excel"]
fn a_write_into_a_macro_enabled_package_opens_clean() {
    let path = copy_of("oracle-macros", "macros.xlsm");
    verb::set(
        &path,
        "Sheet1!A1",
        WriteType::Number,
        "42",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a write into a macro-enabled package must land");
    assert_eq!(
        support::container::part(&path, "xl/vbaProject.bin"),
        support::container::part(&fixture("macros.xlsm"), "xl/vbaProject.bin"),
        "the project must have been copied raw for this to be the case it is"
    );

    assert_verdict(
        &path,
        Verdict::Clean,
        "a macro-enabled package written into",
    );
}

/// A cell cleared keeps its element and its style and loses everything else,
/// which is how Excel leaves an empty formatted cell. C1 of the plain fixture
/// is Excel's own date cell, so what is left is a cell carrying a date format
/// and no date.
#[test]
#[ignore = "drives Excel"]
fn a_cleared_cell_opens_clean() {
    let path = copy_of("oracle-clear", "plain.xlsx");
    verb::clear(
        &path,
        "Sheet1!C1",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a clear must land");
    assert!(
        part_text(&path, SHEET1).contains(r#"<c r="C1" s="1"/>"#),
        "the cell must have kept its element and its style for this to be the case it is"
    );

    assert_verdict(&path, Verdict::Clean, "a cell cleared to its style");
}

/// Clear `range` in place with the licence to take formulas out, and say
/// what the report says it did.
fn range_cleared(path: &Path, range: &str) -> serde_json::Value {
    envelope(&under_json(verb::clear(
        path,
        range,
        true,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )))["operations"][0]
        .clone()
}

/// #106: a range taking a shared group whole takes its master with it, and
/// every cell of the group is left an element carrying only its style. The
/// feature fixture's group is exactly `Inputs!E2:E5`, each cell with a calc
/// chain entry, all four of which go.
#[test]
#[ignore = "drives Excel"]
fn a_whole_shared_group_cleared_by_a_range_opens_clean() {
    let path = copy_of("oracle-whole-group", "feature.xlsx");
    let entry = range_cleared(&path, "Inputs!E2:E5");
    assert_eq!(
        entry["formulas"], 4,
        "the whole group must have gone: {entry}"
    );
    let sheet = part_text(&path, SHEET1);
    assert!(
        sheet.contains(r#"<c r="E2"/>"#) && !sheet.contains(r#"t="shared""#),
        "every cell of the group must be left its element alone: {sheet}"
    );

    assert_verdict(&path, Verdict::Clean, "a whole shared group cleared");
}

/// #106: an array formula taken out with its whole `ref`, its anchor and
/// both spill cells left elements and nothing else. No fixture holds one, so
/// the feature fixture's `E1` is made a legacy array over `E1:G1`, and Excel
/// is asked about that package first.
#[test]
#[ignore = "drives Excel"]
fn a_whole_array_formula_cleared_by_a_range_opens_clean() {
    let path = built("oracle-whole-array", |workspace| {
        workspace.feature_edited("arrayed.xlsx", &ARRAY_OVER_E1_G1)
    });
    assert_verdict(&path, Verdict::Clean, "the package this case starts from");

    let entry = range_cleared(&path, "Inputs!E1:G1");
    assert_eq!(
        entry["cells"], 3,
        "the anchor and both spill cells: {entry}"
    );
    assert!(
        part_text(&path, SHEET1).contains(r#"<c r="E1"/><c r="F1"/><c r="G1"/>"#),
        "the whole ref must be left elements alone for this to be the case it is"
    );

    assert_verdict(&path, Verdict::Clean, "a whole array formula cleared");
}

/// #113: a single-cell dynamic array replaced by `set --replace-formula`,
/// its cell left holding the value and no `cm`, while the metadata part keeps
/// the record nothing points at any more. No fixture holds a dynamic array,
/// so the feature fixture's `E1` is made one, as Excel 365 writes it, and
/// Excel is asked about that package first.
#[test]
#[ignore = "drives Excel"]
fn a_replaced_dynamic_array_opens_clean() {
    let path = built("oracle-dynamic-array", |workspace| {
        let mut edits = vec![(
            SHEET1,
            r#"<c r="E1"><f>A1*2</f><v>2</v></c>"#,
            r#"<c r="E1" cm="1"><f t="array" ref="E1">A1*2</f><v>2</v></c>"#,
        )];
        edits.extend(DYNAMIC_ARRAY_METADATA);
        workspace.feature_edited("dynamic.xlsx", &edits)
    });
    assert_verdict(&path, Verdict::Clean, "the package this case starts from");

    verb::set(
        &path,
        "Inputs!E1",
        WriteType::Number,
        "7",
        true,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a dynamic array replaced must land");
    assert!(
        part_text(&path, SHEET1).contains(r#"<c r="E1"><v>7</v></c>"#),
        "the cell must be left its value and no cm for this to be the case it is"
    );

    assert_verdict(&path, Verdict::Clean, "a dynamic array replaced by a value");
}

/// #106: one range clear on each of two sheets, in one batch, thinning the
/// one chain both sheets' entries are in: Inputs loses its shared group and
/// Notes its own, and each sheet keeps a plain formula and its entry, the one
/// on Notes now naming the sheet it had leaned on. Built on the feature
/// fixture, whose Notes sheet holds no formula, and asked about first.
#[test]
#[ignore = "drives Excel"]
fn a_calc_chain_thinned_across_sheets_by_range_clears_opens_clean() {
    let path = built("oracle-two-sheets", |workspace| {
        workspace.feature_edited("two-sheets.xlsx", &GROUPS_ON_TWO_SHEETS)
    });
    assert_verdict(&path, Verdict::Clean, "the package this case starts from");

    verb::run(
        &path,
        &Batch::parse(
            r#"[{"op": "clear", "range": "Inputs!E2:E5", "replace_formula": true},
                {"op": "clear", "range": "Notes!B1:B3", "replace_formula": true}]"#,
        )
        .expect("the case writes a batch"),
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("two range clears must land");
    assert!(
        part_text(&path, "xl/calcChain.xml")
            .ends_with(r#"<c r="E1" i="1"/><c r="D1" i="1"/><c r="C1" i="2"/></calcChain>"#),
        "the chain must keep one entry for each sheet's plain formulas"
    );

    assert_verdict(&path, Verdict::Clean, "a calc chain thinned on two sheets");
}

/// #106: a range clear taking every formula in the package takes the chain
/// too, as the last single-cell write does in the case above it: the part,
/// its relationship and its content-type override go. Built, and asked about
/// first, because no fixture's chain is short enough to empty.
#[test]
#[ignore = "drives Excel"]
fn a_calc_chain_emptied_by_a_range_clear_opens_clean() {
    let workspace = Workspace::new("oracle-chain-range");
    let path = workspace.chained_package(
        "chained.xlsx",
        r#"<c r="A1"><f>1+1</f><v>2</v></c><c r="B1"><f>A1*2</f><v>4</v></c>"#,
        r#"<c r="A1" i="1"/><c r="B1"/>"#,
    );
    assert_verdict(&path, Verdict::Clean, "the package this case starts from");

    let entry = range_cleared(&path, "Inputs!A1:B1");
    assert_eq!(entry["formulas"], 2, "{entry}");
    assert!(
        !parts(&path)
            .iter()
            .any(|part| part.path == "xl/calcChain.xml"),
        "the chain must have gone for this to be the case it is"
    );

    assert_verdict(
        &path,
        Verdict::Clean,
        "a calc chain emptied by a range clear",
    );
}

/// A property taken out leaves the identifiers of the ones around it where
/// they were, so the part comes back with a gap in them — 2, 3, 5 where the
/// fixture had 2, 3, 4, 5. Nothing renumbers, because renumbering would move
/// bytes nothing asked to move; whether Excel minds the gap is this case.
#[test]
#[ignore = "drives Excel"]
fn a_property_taken_out_opens_clean() {
    let path = copy_of("oracle-unset", "feature.xlsx");
    verb::run(
        &path,
        &Batch {
            operations: vec![op::unstamping("Stamp.Flag")],
        },
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a property removed must land");
    let written = part_text(&path, "docProps/custom.xml");
    assert!(
        !written.contains("Stamp.Flag"),
        "the property must have gone"
    );
    assert!(
        written.contains(r#"pid="3""#) && written.contains(r#"pid="5""#),
        "and the identifiers around it must have stayed: {written}"
    );

    assert_verdict(&path, Verdict::Clean, "a custom property removed");
}

/// The write a hydration actually makes: through a defined name, into a range
/// that is merged. `MergedInput` refers to `Inputs!$B$2:$C$3`, so the write
/// lands in B2, the anchor, and the cell keeps the style the merge is drawn
/// with. A merged range is something Excel is particular about, and the cell
/// it is anchored at now holds a value it did not.
#[test]
#[ignore = "drives Excel"]
fn a_write_through_a_name_into_a_merged_anchor_opens_clean() {
    let path = copy_of("oracle-merged", "feature.xlsx");
    verb::set(
        &path,
        "MergedInput",
        WriteType::Text,
        "hydrated",
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a write through a name must land");
    assert!(
        part_text(&path, SHEET1)
            .contains(r#"<c r="B2" s="4" t="inlineStr"><is><t>hydrated</t></is></c>"#),
        "the write must have landed in the anchor with its style kept"
    );

    assert_verdict(&path, Verdict::Clean, "a name resolving to a merged anchor");
}

/// The one invocation the wrapper makes in anger: several cell writes, a
/// property and the flag, landing in one rebuild. Each of them is a case of
/// its own above; what is new is that Excel opens a package where all of them
/// happened at once, across three parts.
#[test]
#[ignore = "drives Excel"]
fn a_mixed_batch_opens_clean() {
    let path = copy_of("oracle-batch", "feature.xlsx");
    verb::run(
        &path,
        &Batch {
            operations: vec![
                op::writing("Inputs!A1", WriteType::Number, "100"),
                op::writing("Inputs!B1", WriteType::Text, "put in"),
                op::writing("Inputs!C6", WriteType::Date, "2026-09-11"),
                op::clearing("Inputs!A2"),
                op::stamping("Run.At", WriteType::Date, "2026-09-13"),
                op::calculating(true),
            ],
        },
        &Destination::InPlace,
        false,
        &Trace::Off,
    )
    .expect("a mixed batch must land");
    let written = part_text(&path, SHEET1);
    assert!(written.contains(r#"<c r="A1"><v>100</v></c>"#), "{written}");
    assert!(written.contains(r#"<c r="B1" t="inlineStr">"#), "{written}");
    assert!(written.contains(r#"<row r="6">"#), "{written}");
    assert!(written.contains(r#"<c r="A2"/>"#), "{written}");
    assert!(
        part_text(&path, "xl/workbook.xml").contains(r#"fullCalcOnLoad="1""#),
        "the flag must have been set"
    );

    assert_verdict(&path, Verdict::Clean, "a mixed batch in one rebuild");
}

/// The entry a verb's envelope gives for the operation at `index`, the verb
/// held to having come back with exit 0.
fn landed(rendered: &xlsplice::render::Rendered, index: usize) -> serde_json::Value {
    assert_eq!(rendered.exit, 0, "{}", rendered.stdout);
    envelope(rendered)["operations"][index].clone()
}

/// #124: a block putting in cells and rows the sheet does not hold, mixing
/// numbers and inline text, written by one `apply` batch that also sets the
/// flag. The feature fixture's Inputs sheet holds rows 1 to 5 and 7, so a
/// block over F4:H9 puts cells into rows 4, 5 and 7 after the cells they
/// hold, puts row 6 in the gap between them, and puts rows 8 and 9 in after
/// the last; G7, which the row holds, is written over. Column G is styled
/// with a date format and row 7 with a custom format, so the cells put in
/// under them take those styles, and the text under the date style is text.
#[test]
#[ignore = "drives Excel"]
fn a_block_putting_in_cells_and_rows_with_the_flag_opens_clean() {
    let path = copy_of("oracle-block-inserted", "feature.xlsx");
    let values = path.beside("inserted.csv");
    std::fs::write(&values, "1,a,2\n3,b,4\n5,c,6\n7,d,8\n9,e,10\n11,f,12\n")
        .expect("the case writes its CSV");
    let batch = path.beside("batch.json");
    std::fs::write(
        &batch,
        serde_json::json!([
            {"op": "set", "target": "Inputs!F4", "type": "auto", "csv": values},
            {"op": "calc", "full_calc_on_load": true},
        ])
        .to_string(),
    )
    .expect("the case writes its batch");

    let rendered = under_json(verb::apply(
        &path,
        &batch,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    let entry = landed(&rendered, 0);
    assert_eq!(
        (&entry["inserted"], &entry["written"], &entry["cleared"]),
        (
            &serde_json::json!(17),
            &serde_json::json!(1),
            &serde_json::json!(0)
        ),
        "{entry}"
    );
    let sheet = part_text(&path, SHEET1);
    for wanted in [
        r#"<c r="E4"><f t="shared" si="0"/><v>8</v></c><c r="F4"><v>1</v></c><c r="G4" s="2" t="inlineStr"><is><t>a</t></is></c><c r="H4"><v>2</v></c></row>"#,
        r#"<row r="6"><c r="F6"><v>5</v></c><c r="G6" s="2" t="inlineStr"><is><t>c</t></is></c><c r="H6"><v>6</v></c></row>"#,
        r#"<c r="F7" s="1"><v>7</v></c><c r="G7" s="3" t="inlineStr"><is><t>d</t></is></c><c r="H7" s="1"><v>8</v></c></row>"#,
        r#"<row r="9"><c r="F9"><v>11</v></c><c r="G9" s="2" t="inlineStr"><is><t>f</t></is></c><c r="H9"><v>12</v></c></row></sheetData>"#,
    ] {
        assert!(
            sheet.contains(wanted),
            "the block must have written {wanted} for this to be the case it is: {sheet}"
        );
    }
    assert!(
        part_text(&path, WORKBOOK).contains(r#"<calcPr calcId="191029" fullCalcOnLoad="1"/>"#),
        "the flag must have been set in the same batch"
    );

    assert_verdict(
        &path,
        Verdict::Clean,
        "a block putting in cells and rows, with the flag",
    );
}

/// #124: a block over cells the sheet holds, taking the feature fixture's
/// shared group `Inputs!E2:E5` whole under `--replace-formula`, so that every
/// cell of it, master and children, is left a value and no formula, and the
/// group's four calc chain entries go with them.
#[test]
#[ignore = "drives Excel"]
fn a_block_replacing_a_whole_shared_group_opens_clean() {
    let path = copy_of("oracle-block-group", "feature.xlsx");
    let values = path.beside("group.csv");
    std::fs::write(&values, "10\n20\n30\n40\n").expect("the case writes its CSV");

    let rendered = under_json(verb::run(
        &path,
        &Batch::of(xlsplice::batch::Operation::Set {
            target: Some("Inputs!E2".to_owned()),
            range: None,
            write_type: WriteType::Number,
            value: None,
            csv: Some(values),
            replace_formula: true,
        }),
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    let entry = landed(&rendered, 0);
    assert_eq!(
        (&entry["written"], &entry["formulas"]),
        (&serde_json::json!(4), &serde_json::json!(4)),
        "the whole group must have been written over: {entry}"
    );
    let sheet = part_text(&path, SHEET1);
    for wanted in [
        r#"<c r="E2"><v>10</v></c>"#,
        r#"<c r="E3"><v>20</v></c>"#,
        r#"<c r="E4"><v>30</v></c>"#,
        r#"<c r="E5"><v>40</v></c>"#,
    ] {
        assert!(
            sheet.contains(wanted),
            "the block must have left {wanted} for this to be the case it is: {sheet}"
        );
    }
    assert!(!sheet.contains(r#"t="shared""#), "{sheet}");
    assert!(
        part_text(&path, "xl/calcChain.xml")
            .ends_with(r#"<calcChain xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><c r="E1" i="1"/><c r="D1" i="1"/></calcChain>"#),
        "the chain must keep only the two plain formulas' entries"
    );

    assert_verdict(
        &path,
        Verdict::Clean,
        "a block replacing a whole shared group",
    );
}

/// The feature fixture's calculation element, as Excel for Mac saved it: full
/// calc on load off.
const CALC_AS_SAVED: &str = r#"<calcPr calcId="191029"/>"#;

/// The two settings #137 asks each of its formula packages under: the
/// fixture's calculation element, and the same with full calc on load. The
/// `calcId` is the one Excel wrote when it saved the fixture, and it is kept
/// in both, so that the flag is the only thing the two differ in. Each case
/// takes Excel's answers back in this order, off and then on.
const FULL_CALC_ON_LOAD: [(&str, &str); 2] = [
    ("off", CALC_AS_SAVED),
    ("on", r#"<calcPr calcId="191029" fullCalcOnLoad="1"/>"#),
];

/// For a formula package without a calc chain: the relationship that reached
/// the feature fixture's chain and its content-type override, both taken out,
/// as a package with no chain has neither.
const NO_CALC_CHAIN: [(&str, &str, &str); 2] = [
    (
        CONTENT_TYPES,
        r#"<Override PartName="/xl/calcChain.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"/>"#,
        "",
    ),
    (
        WORKBOOK_RELS,
        r#"<Relationship Id="rId7" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/calcChain" Target="calcChain.xml"/>"#,
        "",
    ),
];

/// #137: the feature fixture with `edits` made, under each setting of
/// [`FULL_CALC_ON_LOAD`], and without its calc chain where `chained` is
/// false. Built by hand, because what is being asked is whether Excel opens
/// these shapes before anything in xlsplice writes them.
fn formula_packages(
    label: &str,
    edits: &[(&str, &str, &str)],
    chained: bool,
) -> Vec<(&'static str, Copied)> {
    FULL_CALC_ON_LOAD
        .iter()
        .map(|(setting, calc)| {
            let package = built(&format!("oracle-{label}-{setting}"), |workspace| {
                let mut all = edits.to_vec();
                all.push((WORKBOOK, CALC_AS_SAVED, calc));
                let name = format!("{label}-{setting}.xlsx");
                if chained {
                    return workspace.feature_edited(&name, &all);
                }
                all.extend(NO_CALC_CHAIN);
                let edited = workspace.feature_edited("edited.xlsx", &all);
                workspace
                    .like(&name, &edited)
                    .without_part(CALC_CHAIN)
                    .written()
            });
            (*setting, package)
        })
        .collect()
}

/// `Inputs!F1` holding a plain formula and nothing else: no cached value, no
/// type, as #135 writes one. Row 1 holds A1 to A5's sum in `D1` already, so
/// the formula is that times two, and a calculated `F1` shows 30.
const F1_AS_WRITTEN: &str = r#"<c r="F1"><f>SUM(A1:A5)*2</f></c>"#;

/// For [`formula_packages`]: [`F1_AS_WRITTEN`] put into row 1 after `E1`.
const PLAIN_FORMULA_IN_F1: [(&str, &str, &str); 1] = [(
    SHEET1,
    r#"<c r="E1"><f>A1*2</f><v>2</v></c></row>"#,
    concat!(
        r#"<c r="E1"><f>A1*2</f><v>2</v></c>"#,
        r#"<c r="F1"><f>SUM(A1:A5)*2</f></c>"#,
        "</row>"
    ),
)];

/// What a case asked under [`FULL_CALC_ON_LOAD`] was shown with full calc on
/// load, which is the setting #135 tells a caller to add: the second of the
/// answers, as the first is off.
fn with_full_calc_on_load(shown: &[Vec<String>]) -> &[String] {
    let [_off, on] = shown else {
        panic!("one answer for each setting of full calc on load: {shown:?}")
    };
    on
}

/// #137: a plain formula with no cached value, in a package whose calc chain
/// names the fixture's six formula cells but not this one.
#[test]
#[ignore = "drives Excel"]
fn a_formula_with_no_value_and_no_chain_entry_opens_clean() {
    let packages = formula_packages("formula-chained", &PLAIN_FORMULA_IN_F1, true);
    for (_, package) in &packages {
        assert!(
            part_text(package, SHEET1).contains(F1_AS_WRITTEN),
            "F1 must hold its formula and nothing else for this to be the case it is"
        );
        let chain = part_text(package, CALC_CHAIN);
        assert!(
            chain.contains(r#"<c r="D1" i="1"/>"#) && !chain.contains(r#"r="F1""#),
            "the chain must name other cells and not F1: {chain}"
        );
    }

    let Some(shown) = shown_on_clean_opens(&packages, &["F1"], "a formula with no chain entry")
    else {
        return;
    };
    assert_eq!(
        with_full_calc_on_load(&shown),
        ["30"],
        "with full calc on load, Excel must show the formula's value"
    );
}

/// #137: the same formula, in a package with no calc chain part at all, nor
/// the relationship and override that would name one.
#[test]
#[ignore = "drives Excel"]
fn a_formula_with_no_value_in_a_package_with_no_calc_chain_opens_clean() {
    let packages = formula_packages("formula-unchained", &PLAIN_FORMULA_IN_F1, false);
    for (_, package) in &packages {
        assert!(
            part_text(package, SHEET1).contains(F1_AS_WRITTEN),
            "F1 must hold its formula and nothing else for this to be the case it is"
        );
        assert!(
            !parts(package).iter().any(|part| part.path == CALC_CHAIN),
            "the chain must have gone"
        );
        for part in [CONTENT_TYPES, WORKBOOK_RELS] {
            assert!(
                !part_text(package, part).contains("calcChain"),
                "{part} must not name the chain"
            );
        }
    }

    let Some(shown) = shown_on_clean_opens(&packages, &["F1"], "a formula with no calc chain")
    else {
        return;
    };
    assert_eq!(
        with_full_calc_on_load(&shown),
        ["30"],
        "with full calc on load, Excel must show the formula's value"
    );
}

/// What gives #137's cases their meaning under full calc on load off: the
/// feature fixture with `E1`, `A1*2`, holding a cached value of 99 where its
/// value is 2. Excel showing 99 says it shows a formula's cached value rather
/// than calculating it on opening, so a written formula showing its value was
/// calculated because it had none. Excel showing 2 says it calculated the
/// workbook whole on opening, and then the cases say nothing about formulas
/// without cached values under that setting. Which it is, is printed for the
/// record on #137; only the clean open is held to.
#[test]
#[ignore = "drives Excel"]
fn a_stale_cached_value_with_full_calc_on_load_off_opens_clean() {
    let package = built("oracle-stale-value", |workspace| {
        workspace.feature_edited(
            "stale-off.xlsx",
            &[(
                SHEET1,
                r#"<c r="E1"><f>A1*2</f><v>2</v></c>"#,
                r#"<c r="E1"><f>A1*2</f><v>99</v></c>"#,
            )],
        )
    });
    assert!(
        part_text(&package, WORKBOOK).contains(CALC_AS_SAVED),
        "full calc on load must be off for this to be the case it is"
    );

    shown_on_clean_opens(
        &[("off", package)],
        &["E1"],
        "a stale cached value (99 for 2)",
    );
}

/// For #137's shared formula: the feature fixture's sheet data, and the same
/// with `Inputs!H1:H500` made one shared formula, `A1+ROW()`, that Excel did
/// not write. The master in `H1` carries the text and the range, and each of
/// the 499 children only the group; none has a cached value, and the chain
/// gains no entry. The dimension and each held row's `spans` are left as the
/// fixture has them, as xlsplice leaves them when it puts a cell in. The group is `si="1"`, one above the fixture's one group. `H` is
/// past every cell the fixture holds, so each cell goes on the end of its
/// row: rows 1 to 5 and 7 are the fixture's, and row 6 and rows 8 to 500 are
/// put in. A calculated `H1` shows 2, `A1` being 1, and `H500` shows 500,
/// `A500` being empty.
fn shared_formula_over_h1_h500() -> (String, String) {
    let sheet = part_text(&fixture("feature.xlsx"), SHEET1);
    let start = sheet.find("<sheetData>").expect("the fixture's sheet data");
    let end = sheet
        .find("</sheetData>")
        .expect("the fixture's sheet data")
        + "</sheetData>".len();
    let data = &sheet[start..end];
    assert!(
        data.contains(r#"si="0""#) && !data.contains(r#"si="1""#),
        "the fixture's one group must be si 0, which makes 1 the next"
    );
    let inner = &data["<sheetData>".len()..data.len() - "</sheetData>".len()];
    let mut held = inner
        .split_inclusive("</row>")
        .map(|row| {
            let number: u32 = row["<row r=\"".len()..]
                .split('"')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("a row of the fixture has a number: {row}"));
            (number, row)
        })
        .peekable();
    let mut rows = String::new();
    for r in 1..=500 {
        let cell = match r {
            1 => r#"<c r="H1"><f t="shared" ref="H1:H500" si="1">A1+ROW()</f></c>"#.to_owned(),
            _ => format!(r#"<c r="H{r}"><f t="shared" si="1"/></c>"#),
        };
        match held.next_if(|(number, _)| *number == r) {
            Some((_, row)) => {
                rows.push_str(row.strip_suffix("</row>").expect("a whole row"));
                rows.push_str(&cell);
                rows.push_str("</row>");
            }
            None => rows.push_str(&format!(r#"<row r="{r}">{cell}</row>"#)),
        }
    }
    assert!(
        held.next().is_none(),
        "every row of the fixture is under 500"
    );
    (data.to_owned(), format!("<sheetData>{rows}</sheetData>"))
}

/// #137: one shared formula over 500 rows that Excel did not write, as
/// [`shared_formula_over_h1_h500`] builds it, in the fixture's package with
/// its chain naming none of the 500.
#[test]
#[ignore = "drives Excel"]
fn a_shared_formula_over_500_rows_excel_did_not_write_opens_clean() {
    let (was, now) = shared_formula_over_h1_h500();
    let packages = formula_packages("shared-500", &[(SHEET1, &was, &now)], true);
    for (_, package) in &packages {
        let sheet = part_text(package, SHEET1);
        assert!(
            sheet
                .contains(r#"<c r="H1"><f t="shared" ref="H1:H500" si="1">A1+ROW()</f></c></row>"#),
            "the master must end row 1 for this to be the case it is"
        );
        assert_eq!(
            sheet.matches(r#"<f t="shared" si="1"/></c></row>"#).count(),
            499,
            "each of the 499 children must end its row, with no value"
        );
        assert!(
            sheet.contains(
                r#"<row r="500"><c r="H500"><f t="shared" si="1"/></c></row></sheetData>"#
            ),
            "the last row must be put in after the fixture's"
        );
        assert!(
            !part_text(package, CALC_CHAIN).contains(r#"r="H"#),
            "the chain must name none of the 500"
        );
    }

    let Some(shown) =
        shown_on_clean_opens(&packages, &["H1", "H500"], "a shared formula over 500 rows")
    else {
        return;
    };
    assert_eq!(
        with_full_calc_on_load(&shown),
        ["2", "500"],
        "with full calc on load, Excel must show the formula's value in master and child"
    );
}

/// #140: `package` with the batch `operations` applied to it in place by
/// `apply`, which must succeed: what a caller of the formula writes of #135
/// would have.
fn formula_written(package: &Copied, operations: serde_json::Value) -> serde_json::Value {
    let batch = package.beside("batch.json");
    std::fs::write(&batch, operations.to_string()).expect("the case writes its batch");
    let rendered = under_json(verb::apply(
        package,
        &batch,
        false,
        &Destination::InPlace,
        false,
        &Trace::Off,
    ));
    assert_eq!(rendered.exit, 0, "{}", rendered.stdout);
    envelope(&rendered)
}

/// #140: the bytes `wanted` must be in the package's first sheet for the
/// case to be the case it says it is.
fn assert_written(package: &Path, wanted: &[&str]) {
    let sheet = part_text(package, SHEET1);
    for wanted in wanted {
        assert!(
            sheet.contains(wanted),
            "the write must have left {wanted} for this to be the case it is: {sheet}"
        );
    }
}

/// #140: a single formula written by `set --type formula` into a cell the
/// sheet does not hold, `Inputs!F1`, after `E1` in row 1. Full calc on load
/// is off, as the fixture saved it, so what Excel shows is what it worked
/// out for a cell with no cached value: 30, from `SUM(A1:A5)*2`.
#[test]
#[ignore = "drives Excel"]
fn a_single_formula_written_into_an_empty_cell_opens_clean() {
    let package = copy_of("oracle-140-single-empty", "feature.xlsx");
    formula_written(
        &package,
        serde_json::json!([
            {"op": "set", "target": "Inputs!F1", "type": "formula", "value": "SUM(A1:A5)*2"}
        ]),
    );
    assert_written(
        &package,
        &[r#"<c r="E1"><f>A1*2</f><v>2</v></c><c r="F1"><f>SUM(A1:A5)*2</f></c></row>"#],
    );

    let Some(shown) = shown_on_clean_opens(
        &[("off", package)],
        &["F1"],
        "a single formula written into an empty cell",
    ) else {
        return;
    };
    assert_eq!(shown, [["30"]], "Excel must show the formula's value");
}

/// #140: a single formula written over a value, `Inputs!A5`, which held 5.
/// The cells that refer to it, `D1`'s sum and `E5`'s shared child, keep the
/// cached values they had, 15 and 10, and full calc on load is off; what
/// Excel shows in them is printed for the record, and only `A5`, which has no
/// cached value, is held to its value, 14.
#[test]
#[ignore = "drives Excel"]
fn a_single_formula_written_over_a_value_opens_clean() {
    let package = copy_of("oracle-140-single-value", "feature.xlsx");
    formula_written(
        &package,
        serde_json::json!([
            {"op": "set", "target": "Inputs!A5", "type": "formula", "value": "A4+10"}
        ]),
    );
    assert_written(&package, &[r#"<c r="A5"><f>A4+10</f></c>"#]);

    let Some(shown) = shown_on_clean_opens(
        &[("off", package)],
        &["A5", "D1", "E5"],
        "a single formula written over a value",
    ) else {
        return;
    };
    assert_eq!(
        shown[0][0], "14",
        "Excel must show the written formula's value"
    );
}

/// #140: `A1+ROW()` written over `Inputs!H1:H500` by `set`, which stores it
/// as one shared formula under `si="1"`, the fixture's one group being 0:
/// #137's hand-built shape, as xlsplice writes it. The two differ in `H7`,
/// which takes row 7's custom format here, as a cell put into a row whose
/// format is custom does. Asked under both settings of full calc on load.
#[test]
#[ignore = "drives Excel"]
fn a_formula_written_over_500_rows_opens_clean() {
    let packages: Vec<(&str, Copied)> = FULL_CALC_ON_LOAD
        .iter()
        .map(|(setting, calc)| {
            let package = built(&format!("oracle-140-range-{setting}"), |workspace| {
                workspace.feature_edited(
                    &format!("range-{setting}.xlsx"),
                    &[(WORKBOOK, CALC_AS_SAVED, calc)],
                )
            });
            let body = formula_written(
                &package,
                serde_json::json!([
                    {"op": "set", "range": "Inputs!H1:H500", "type": "formula", "value": "A1+ROW()"}
                ]),
            );
            assert_eq!(body["operations"][0]["cells"], serde_json::json!(500));
            (*setting, package)
        })
        .collect();
    for (_, package) in &packages {
        assert_written(
            package,
            &[
                r#"<c r="H1"><f t="shared" ref="H1:H500" si="1">A1+ROW()</f></c></row>"#,
                r#"<c r="G7" s="3"/><c r="H7" s="1"><f t="shared" si="1"/></c></row>"#,
                r#"<row r="500"><c r="H500"><f t="shared" si="1"/></c></row></sheetData>"#,
            ],
        );
        assert!(
            !part_text(package, CALC_CHAIN).contains(r#"r="H"#),
            "the chain must name none of the 500"
        );
    }

    let Some(shown) = shown_on_clean_opens(
        &packages,
        &["H1", "H7", "H500"],
        "a formula written over 500 rows",
    ) else {
        return;
    };
    for answer in &shown {
        assert_eq!(
            answer,
            &["2", "7", "500"],
            "master and children show their values"
        );
    }
}

/// #140: the shared group Excel wrote over `Inputs!E2:E5`, replaced whole by
/// a formula written over the same range under `replace_formula`: a new
/// master in `E2` under group 1, three children, and the four calc chain
/// entries of the old group gone. `A2*3` shows 6 in `E2` and 15 in `E5`.
#[test]
#[ignore = "drives Excel"]
fn a_shared_group_replaced_whole_by_a_formula_over_its_range_opens_clean() {
    let package = copy_of("oracle-140-group-replaced", "feature.xlsx");
    let body = formula_written(
        &package,
        serde_json::json!([{
            "op": "set", "range": "Inputs!E2:E5", "type": "formula", "value": "A2*3",
            "replace_formula": true
        }]),
    );
    assert_eq!(body["operations"][0]["formulas"], serde_json::json!(4));
    assert_written(
        &package,
        &[
            r#"<c r="E2"><f t="shared" ref="E2:E5" si="1">A2*3</f></c>"#,
            r#"<c r="E5"><f t="shared" si="1"/></c>"#,
        ],
    );
    let chain = part_text(&package, CALC_CHAIN);
    assert!(
        !chain.contains(r#"r="E2""#) && !chain.contains(r#"r="E5""#),
        "the old group's entries must have gone: {chain}"
    );

    let Some(shown) = shown_on_clean_opens(
        &[("off", package)],
        &["E2", "E5"],
        "a shared group replaced whole",
    ) else {
        return;
    };
    assert_eq!(
        shown,
        [["6", "15"]],
        "Excel must show the new formula's values"
    );
}

/// #140: a formula written over a range in the macro-enabled fixture, whose
/// sheet holds only `A1` and no formula: `Sheet1!B1:B3`, `$A$1*2`, under
/// group 0. The VBA project goes across untouched, as every part but the
/// sheet does, and Excel must open the package clean.
///
/// Only the verdict is asked. On the run of 2026-12-19, Excel opened the
/// package clean, past its question about macros, and then would not say
/// what `B1` shows: "Can’t make «class XRgt» of «class X117» "B1" of «class
/// XwSH» 1 of «class 1172» of application "Microsoft Excel" into type
/// Unicode text. (-1700)". What the formula shows is asked of the other
/// cases.
#[test]
#[ignore = "drives Excel"]
fn a_formula_over_a_range_in_a_macro_enabled_package_opens_clean() {
    let package = copy_of("oracle-140-macros", "macros.xlsm");
    formula_written(
        &package,
        serde_json::json!([
            {"op": "set", "range": "Sheet1!B1:B3", "type": "formula", "value": "$A$1*2"}
        ]),
    );
    assert_written(
        &package,
        &[
            r#"<c r="B1"><f t="shared" ref="B1:B3" si="0">$A$1*2</f></c>"#,
            r#"<row r="3"><c r="B3"><f t="shared" si="0"/></c></row>"#,
        ],
    );

    assert_verdict(
        &package,
        Verdict::Clean,
        "a formula over a range in a macro-enabled package",
    );
}

/// #140: what #135 tells a caller to do, in one batch: a formula written over
/// a range, a single formula, and `calc` setting full calc on load. `D1`'s
/// sum keeps its cached value, 15, which full calc on load works out again.
#[test]
#[ignore = "drives Excel"]
fn formulas_in_a_batch_with_full_calc_on_load_open_clean() {
    let package = copy_of("oracle-140-batch-calc", "feature.xlsx");
    formula_written(
        &package,
        serde_json::json!([
            {"op": "set", "range": "Inputs!I1:I20", "type": "formula", "value": "A1*10"},
            {"op": "set", "target": "Inputs!J1", "type": "formula", "value": "SUM(I1:I20)"},
            {"op": "calc", "full_calc_on_load": true}
        ]),
    );
    assert_written(
        &package,
        &[
            r#"<c r="I1"><f t="shared" ref="I1:I20" si="1">A1*10</f></c><c r="J1"><f>SUM(I1:I20)</f></c></row>"#,
        ],
    );
    assert!(
        part_text(&package, WORKBOOK).contains(r#"fullCalcOnLoad="1""#),
        "the flag must have been set in the same batch"
    );

    let Some(shown) = shown_on_clean_opens(
        &[("on", package)],
        &["I1", "I5", "J1", "D1"],
        "formulas in a batch with full calc on load",
    ) else {
        return;
    };
    assert_eq!(shown, [["10", "50", "150", "15"]]);
}

/// #140, beyond its ticket: the two group numbers #139 can write that #137
/// did not show Excel. The feature fixture's one group renumbered from 0 to
/// `from`, by hand, and the same with a formula written over `Inputs!H1:H3`,
/// which takes the group one above it, `written`. Both are put in front of
/// Excel, so that a repair says which of the two it objected to: the first
/// is the renumbered package and the second the written one. `E3`, `A3*2`,
/// shows 6 in each, and `H3`, `A3+1`, shows 4 in the second.
fn above_a_renumbered_group(label: &str, from: &str, written: &str) -> Vec<(&'static str, Copied)> {
    let renumbered = built(&format!("oracle-140-{label}"), |workspace| {
        let mut edits = vec![(
            SHEET1.to_owned(),
            r#"<f t="shared" ref="E2:E5" si="0">"#.to_owned(),
            format!(r#"<f t="shared" ref="E2:E5" si="{from}">"#),
        )];
        for child in ["E3", "E4", "E5"] {
            edits.push((
                SHEET1.to_owned(),
                format!(r#"<c r="{child}"><f t="shared" si="0"/>"#),
                format!(r#"<c r="{child}"><f t="shared" si="{from}"/>"#),
            ));
        }
        let edits: Vec<(&str, &str, &str)> = edits
            .iter()
            .map(|(part, was, now)| (part.as_str(), was.as_str(), now.as_str()))
            .collect();
        workspace.feature_edited(&format!("{label}.xlsx"), &edits)
    });
    let package = copy_from(&format!("oracle-140-{label}-written"), &renumbered);
    formula_written(
        &package,
        serde_json::json!([
            {"op": "set", "range": "Inputs!H1:H3", "type": "formula", "value": "A1+1"}
        ]),
    );
    assert_written(
        &package,
        &[&format!(
            r#"<c r="H1"><f t="shared" ref="H1:H3" si="{written}">A1+1</f></c>"#
        )],
    );
    vec![("off", renumbered), ("off", package)]
}

/// #140: a group one above a group 5, with 0 to 4 unused below it.
#[test]
#[ignore = "drives Excel"]
fn a_group_above_unused_group_numbers_opens_clean() {
    let packages = above_a_renumbered_group("gap", "5", "6");

    let Some(shown) = shown_on_clean_opens(
        &packages,
        &["E3", "H3"],
        "group 5, and group 6 written above it",
    ) else {
        return;
    };
    assert_eq!(shown[1], ["6", "4"], "the written group shows its values");
}

/// #140: a group near the top of what `si` can hold.
#[test]
#[ignore = "drives Excel"]
fn a_very_large_group_number_opens_clean() {
    let packages = above_a_renumbered_group("large", "4294967290", "4294967291");

    let Some(shown) = shown_on_clean_opens(
        &packages,
        &["E3", "H3"],
        "group 4294967290, and group 4294967291 written above it",
    ) else {
        return;
    };
    assert_eq!(shown[1], ["6", "4"], "the written group shows its values");
}

/// Ask Excel for the R1C1 form of every cell of each formula case, each case
/// built as the formula cases suite builds it; unless there is no oracle to
/// ask, which is `None`. Answers, for each case in the file's order, its
/// forms by cell, or the verdict of a package Excel did not open clean.
/// Every form is printed, for the record on #142.
fn r1c1_forms_as_excel_gives_them(
    cases: &[formula_cases::Case],
) -> Option<Vec<Result<HashMap<String, String>, Verdict>>> {
    let mut answers = Vec::new();
    for case in cases {
        let package = package_of(case)
            .unwrap_or_else(|why| panic!("the case \"{}\" cannot be built: {why}", case.name));
        let cells: Vec<&str> = case.cells.iter().map(|cell| cell.at.as_str()).collect();
        let answer = asked_r1c1(&package, &cells)?;
        match &answer {
            Ok(forms) => {
                for (cell, form) in cells.iter().zip(forms) {
                    eprintln!("\"{}\": Excel gives {cell} the form {form:?}", case.name);
                }
            }
            Err(verdict) => eprintln!("\"{}\": {verdict:?}", case.name),
        }
        answers.push(answer.map(|forms| {
            cells
                .iter()
                .map(|cell| cell.to_string())
                .zip(forms)
                .collect()
        }));
    }
    Some(answers)
}

/// The formula cases whose grouping is xlsplice's choice and not Excel's
/// display, as each one's `why` says: a writer other than Excel put the text
/// there. Excel's forms for them are printed for the record and not held to
/// the file; what Excel gave them is in the README's section "The formula
/// cases". The file has no field to say this, so the names are kept here and
/// each is checked to be in the file.
const XLSPLICE_CHOICES: [&str; 3] = [
    "a reference in lower case",
    "a function name in lower case",
    "a space",
];

/// #142: every published formula case, opened by Excel, groups its cells as
/// the file says, but for [`XLSPLICE_CHOICES`]. Excel's `FormulaR1C1` gives
/// each cell its R1C1 form, and the file's distinct formulas are held to them
/// by the same rule the formula cases suite holds `cells --r1c1` to. Every
/// case is asked before any is judged, so a run names each case that
/// disagreed.
#[test]
#[ignore = "drives Excel"]
fn excel_groups_every_formula_case_as_the_file_says() {
    let cases = formula_cases::read(PUBLISHED).expect("the published file is read");
    for choice in XLSPLICE_CHOICES {
        assert!(
            cases.iter().any(|case| case.name == choice),
            "the file holds no case \"{choice}\", so it is judged under its new name"
        );
    }

    let Some(answers) = r1c1_forms_as_excel_gives_them(&cases) else {
        return;
    };
    let disagreed: Vec<String> = cases
        .iter()
        .zip(&answers)
        .filter(|(case, _)| !XLSPLICE_CHOICES.contains(&case.name.as_str()))
        .filter_map(|(case, answer)| {
            let why = match answer {
                Ok(forms) => grouped(case, forms, "Excel").err()?,
                Err(verdict) => format!("Excel did not open it clean, and said {verdict:?}"),
            };
            Some(format!("\"{}\": {why}", case.name))
        })
        .collect();
    assert!(
        disagreed.is_empty(),
        "{} of {} formula cases disagree with Excel:\n{}",
        disagreed.len(),
        cases.len(),
        disagreed.join("\n")
    );
}

/// PROTOTYPE for #156: throwaway, not for master.
///
/// A promotion done by hand: one shared group as Excel would hold it
/// (`before`), and the same group after a write to its master, the first
/// child in part order become the master with the old master's text moved to
/// its own cell by hand and its range the box of the children left
/// (`after`). The old master holds a value after. Every cell but the old
/// master must have the same R1C1 form in both.
struct Promotion {
    what: String,
    /// The cells the batch writes: the old master, and in (f) another
    /// member a second operation names. Every other cell keeps its form.
    written: Vec<String>,
    before: Vec<(String, String)>,
    after: Vec<(String, String)>,
}

/// A shared master of group 0 over `range`, with a cached value of 0.
fn shared_master(text: &str, range: &str) -> String {
    let text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(r#"<f t="shared" ref="{range}" si="0">{text}</f><v>0</v>"#)
}

/// A child of group 0, with a cached value of 0.
const SHARED_CHILD: &str = r#"<f t="shared" si="0"/><v>0</v>"#;

/// What the write to the old master left in it.
const WRITTEN_VALUE: &str = "<v>7</v>";

/// The promotions #156 asks the oracle about: (a) to (d) and (f) by shape, and (e)
/// one for each formula case a group can hold, which is each case whose text
/// moved by hand two rows down and one column right is not refused. In (e)
/// the master is the case's first formula cell X, its children X moved two
/// rows down and one right and three down and one right, so the promotion is
/// that hand-worked move.
fn promotions() -> Vec<Promotion> {
    let cells = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter()
            .map(|(at, inner)| ((*at).to_owned(), (*inner).to_owned()))
            .collect()
    };
    let (child, value) = (SHARED_CHILD, WRITTEN_VALUE);
    let mut all = vec![
        Promotion {
            what: "(a) a column fill, its master at the top-left".to_owned(),
            written: vec!["B1".to_owned()],
            before: cells(&[
                ("B1", &shared_master("A1*2", "B1:B4")),
                ("B2", child),
                ("B3", child),
                ("B4", child),
            ]),
            after: cells(&[
                ("B1", value),
                ("B2", &shared_master("A2*2", "B2:B4")),
                ("B3", child),
                ("B4", child),
            ]),
        },
        // B1's C1 is one column right; from A2 that is B2.
        Promotion {
            what: "(b) a master that is not the top-left of its range".to_owned(),
            written: vec!["B1".to_owned()],
            before: cells(&[
                ("B1", &shared_master("C1*2", "A1:B3")),
                ("A2", child),
                ("B2", child),
                ("A3", child),
                ("B3", child),
            ]),
            after: cells(&[
                ("B1", value),
                ("A2", &shared_master("B2*2", "A2:B3")),
                ("B2", child),
                ("A3", child),
                ("B3", child),
            ]),
        },
        // A1's C1 and D$1 move one column right from A1 to B1. Promoted in
        // row order, B1 has A2 and A3 left of it, and the box of what is left
        // keeps A1, the target, as its top-left corner though A1 is no longer
        // in the group.
        Promotion {
            what: "(c) a two-dimensional group, children left of the new master".to_owned(),
            written: vec!["A1".to_owned()],
            before: cells(&[
                ("A1", &shared_master("C1+D$1", "A1:B3")),
                ("B1", child),
                ("A2", child),
                ("B2", child),
                ("A3", child),
                ("B3", child),
            ]),
            after: cells(&[
                ("A1", value),
                ("B1", &shared_master("D1+E$1", "A1:B3")),
                ("A2", child),
                ("B2", child),
                ("A3", child),
                ("B3", child),
            ]),
        },
        Promotion {
            what: "(d) a group of two, leaving a plain formula".to_owned(),
            written: vec!["B1".to_owned()],
            before: cells(&[("B1", &shared_master("A1*2", "B1:B2")), ("B2", child)]),
            after: cells(&[("B1", value), ("B2", "<f>A2*2</f><v>0</v>")]),
        },
        // #156's Q12: the member promoted is the first no operation of the
        // batch names. A batch writing B1 and B2 promotes B3, two rows below
        // the old master, so B1's A1 is A3 from B3.
        Promotion {
            what: "(f) the next member named by another operation, so the one after is promoted"
                .to_owned(),
            written: vec!["B1".to_owned(), "B2".to_owned()],
            before: cells(&[
                ("B1", &shared_master("A1*2", "B1:B5")),
                ("B2", child),
                ("B3", child),
                ("B4", child),
                ("B5", child),
            ]),
            after: cells(&[
                ("B1", value),
                ("B2", value),
                ("B3", &shared_master("A3*2", "B3:B5")),
                ("B4", child),
                ("B5", child),
            ]),
        },
    ];
    for case in formula_cases::read(PUBLISHED).expect("the published file is read") {
        let (Hand::Moved(moved), _) = by_hand(&case.name) else {
            continue;
        };
        let first = case
            .cells
            .iter()
            .find(|cell| cell.role != Role::SharedChild && cell.formula.is_some())
            .expect("a case has a formula");
        let text = first.formula.as_deref().unwrap_or_default();
        let master = Cell::parse(&first.at).expect("a cell");
        let next = Cell::new(master.column() + 1, master.row() + 2).expect("on the grid");
        let last = Cell::new(master.column() + 1, master.row() + 3).expect("on the grid");
        let (master, next, last) = (master.a1(), next.a1(), last.a1());
        all.push(Promotion {
            what: format!("(e) \"{}\"", case.name),
            written: vec![master.clone()],
            before: cells(&[
                (&master, &shared_master(text, &format!("{master}:{last}"))),
                (&next, child),
                (&last, child),
            ]),
            after: cells(&[
                (&master, value),
                (&next, &shared_master(moved, &format!("{next}:{last}"))),
                (&last, child),
            ]),
        });
    }
    all
}

/// Ask Excel for the R1C1 form of every cell of each promotion, before and
/// after, unless there is no oracle to ask, which is `None`. Answers each
/// disagreement: a package Excel did not open clean, or a cell other than the
/// old master whose form changed. Every form is printed.
fn promotions_as_excel_reads_them(promotions: &[Promotion]) -> Option<Vec<String>> {
    let mut disagreed = Vec::new();
    for promotion in promotions {
        let cells: Vec<&str> = promotion.before.iter().map(|(at, _)| at.as_str()).collect();
        let mut forms = Vec::new();
        for (state, held) in [("before", &promotion.before), ("after", &promotion.after)] {
            let package = package_of_cells(held);
            let answer = asked_r1c1(&package, &cells)?;
            match &answer {
                Ok(given) => {
                    for (cell, form) in cells.iter().zip(given) {
                        eprintln!(
                            "{}, {state}: Clean, and Excel gives {cell} the form {form:?}",
                            promotion.what
                        );
                    }
                }
                Err(verdict) => {
                    eprintln!("{}, {state}: {verdict:?}", promotion.what);
                    disagreed.push(format!(
                        "{}, {state}: Excel did not open it clean, and said {verdict:?}",
                        promotion.what
                    ));
                }
            }
            forms.push(answer.ok());
        }
        if let [Some(before), Some(after)] = &forms[..] {
            for ((cell, was), now) in cells.iter().zip(before).zip(after) {
                if !promotion.written.iter().any(|at| at == cell) && was != now {
                    disagreed.push(format!(
                        "{}: Excel gave {cell} the form {was:?} before and {now:?} after",
                        promotion.what
                    ));
                }
            }
        }
    }
    Some(disagreed)
}

/// PROTOTYPE for #156: after each promotion done by hand, Excel opens the
/// package clean and reads every cell but the old master as it read it
/// before, as Excel itself would leave them.
#[test]
#[ignore = "drives Excel"]
fn excel_reads_every_cell_of_a_promoted_group_as_before() {
    let Some(disagreed) = promotions_as_excel_reads_them(&promotions()) else {
        return;
    };
    assert!(
        disagreed.is_empty(),
        "{} disagreement(s):\n{}",
        disagreed.len(),
        disagreed.join("\n")
    );
}

/// PROTOTYPE for #156: what the oracle case above stands on, held without
/// Excel. `cells --r1c1` reads every cell but the old master the same before
/// and after each promotion, which says the hand-worked texts are right by
/// xlsplice's own reading; and no package built for it carries a `docProps`
/// part or a home directory, so none carries a name.
#[test]
fn every_promotion_done_by_hand_keeps_its_cells_forms_and_carries_no_identity() {
    let filter = Filter {
        formulas: true,
        ..Filter::default()
    };
    let forms = |held: &[(String, String)]| -> HashMap<String, Option<String>> {
        let package = package_of_cells(held);
        for part in parts(&package) {
            assert!(!part.path.starts_with("docProps/"), "{}", part.path);
            let text = String::from_utf8_lossy(&part.bytes);
            assert!(
                !text.contains("/Users/") && !text.contains("\\Users\\"),
                "{} names a home directory",
                part.path
            );
        }
        let sheets = [formula_cases::SHEET.to_owned()];
        let out = under_json(verb::cells_in(
            &package,
            &sheets,
            &filter,
            true,
            &Trace::Off,
        ));
        envelope(&out)["sheets"][0]["cells"]
            .as_array()
            .expect("the sheet's cells")
            .iter()
            .map(|cell| {
                let at = cell["cell"].as_str().expect("a cell").to_owned();
                (at, cell["formula"]["r1c1"].as_str().map(str::to_owned))
            })
            .collect()
    };
    let mut changed = Vec::new();
    for promotion in promotions() {
        let (before, after) = (forms(&promotion.before), forms(&promotion.after));
        for (at, _) in &promotion.before {
            if promotion.written.contains(at) {
                continue;
            }
            let (was, now) = (
                before.get(at).cloned().flatten(),
                after.get(at).cloned().flatten(),
            );
            if was != now || was.is_none() {
                changed.push(format!("{}: {at} {was:?} then {now:?}", promotion.what));
            }
        }
    }
    assert!(changed.is_empty(), "{changed:#?}");
}

/// Every output of the byte-preservation cases, put in front of Excel: the
/// fixed operation set of `support::corpus`, over the four fixtures. What
/// those suites assert is that nothing outside the target moved; what this
/// asserts is that Excel opens the result of each.
#[test]
#[ignore = "drives Excel"]
fn every_output_of_the_fixed_operation_set_over_the_fixtures_opens_clean() {
    let mut opened = Opened::default();
    for name in FIXTURES {
        opened = opened.and(opens_clean_after_the_fixed_set(&fixture(name)));
    }
    eprintln!("{}", opened.said("the fixtures"));
}

/// Two of the cases here put a package in front of Excel that was built from a
/// fixture's parts with one of them put differently, and each is the pair that
/// gives a clean verdict its meaning: it must be wrong, or different, in
/// exactly the way the case says and in no other. So the rebuild is held to
/// that here, where no Excel is needed to say it — every part the base package
/// held is carried across byte for byte, in the order it held them, and only
/// the named part is anything else.
///
/// The container around the parts is not compared. A rebuild writes every
/// entry fresh, so compressed sizes and timestamps are its own; what the cases
/// turn on is what the parts say.
#[test]
fn a_package_built_from_another_carries_every_other_part_across_unchanged() {
    let plain = fixture("plain.xlsx");
    let rebuilt = built("oracle-rebuilt", |workspace| {
        workspace
            .like("rebuilt.xlsx", &plain)
            .with_part(SHEET1, "<worksheet/>")
            .without_part(WORKBOOK)
            .written()
    });

    let (was, now) = (parts(&plain), parts(&rebuilt));
    let kept: Vec<String> = was
        .iter()
        .map(|part| part.path.clone())
        .filter(|path| path != WORKBOOK)
        .collect();
    assert_eq!(
        now.iter().map(|part| part.path.clone()).collect::<Vec<_>>(),
        kept,
        "the same parts, less the one left out, in the order they were held"
    );
    for part in &now {
        if part.path == SHEET1 {
            continue;
        }
        let before = was
            .iter()
            .find(|other| other.path == part.path)
            .unwrap_or_else(|| panic!("{} came from somewhere", part.path));
        assert!(
            before.bytes == part.bytes,
            "{} is not the bytes the fixture held",
            part.path
        );
    }
    assert_eq!(part_text(&rebuilt, SHEET1), "<worksheet/>");
}

/// What a case of this suite does about there being no corpus, said apart
/// from Excel so that it can be held to without one.
///
/// It is a skip, not a failure: a machine with no corpus has not failed. But
/// the case passes either way, so a green run is not evidence the corpus was
/// opened, and the count it prints under `--nocapture` is.
#[test]
fn no_corpus_is_a_skip_and_the_run_says_which_it_was() {
    assert_eq!(corpus::named(None), None, "unset is no corpus to open");
}

/// The same, over the real templates, which is the pair of cases the spec
/// asks for: every output of the byte-preservation suites, over the corpus
/// and over the fixtures. Absent the corpus variable there is no corpus, and
/// this skips whether or not there is an Excel.
#[test]
#[ignore = "drives Excel"]
fn every_output_of_the_fixed_operation_set_over_the_corpus_opens_clean() {
    let Some(packages) = corpus::packages() else {
        return;
    };

    let mut opened = Opened::default();
    for package in &packages {
        opened = opened.and(opens_clean_after_the_fixed_set(package));
    }
    // Said out loud, because this case passes whether Excel saw anything or
    // not: there may be no corpus, and there may be no oracle. `--nocapture`
    // is what shows which of the three happened.
    eprintln!(
        "{} across {} package(s)",
        opened.said("the corpus"),
        packages.len()
    );
}

/// Put one package through the fixed set, a case at a time, and ask Excel
/// about each result. What the case did to the package is asserted by the
/// byte-preservation suite over the same set; what is asked here is only
/// whether Excel opens it.
fn opens_clean_after_the_fixed_set(package: &Path) -> Opened {
    let cases = corpus::cases(package);
    let mut opened = Opened {
        answered: 0,
        asked: cases.len(),
    };
    for case in &cases {
        let workspace = Workspace::new("oracle-set");

        let (copy, _) = corpus::applied(&workspace, package, case);

        if assert_verdict(
            &copy,
            Verdict::Clean,
            &format!("{}: {}", package.display(), case.label),
        ) {
            opened.answered += 1;
        }
    }
    opened
}

/// How many packages a case put in front of Excel, and how many of those
/// Excel answered about. The two differ wherever there was no oracle to ask,
/// which is the difference between a case that passed and a case that ran.
#[derive(Debug, Default, Clone, Copy)]
struct Opened {
    answered: usize,
    asked: usize,
}

impl Opened {
    /// Add one package's tally to another's.
    fn and(self, other: Opened) -> Opened {
        Opened {
            answered: self.answered + other.answered,
            asked: self.asked + other.asked,
        }
    }

    /// What became of them, for a run to print.
    fn said(self, whose: &str) -> String {
        match self.answered {
            0 => format!(
                "{whose}: none of {} output(s) reached Excel, so this case passed \
                 without opening anything",
                self.asked
            ),
            answered if answered == self.asked => {
                format!("{whose}: {answered} output(s) opened clean")
            }
            answered => format!(
                "{whose}: {answered} of {} output(s) opened clean, and the rest could not \
                 be asked",
                self.asked
            ),
        }
    }
}

/// #61: what Excel itself makes of each way a cell's protection can be
/// spelled, against what `cells` and `get` report by #55's rule. The corpus
/// cannot settle it: no format there pairs `applyProtection="0"` with a
/// `<protection>` element, so the readings only part on packages built to
/// part them.
#[test]
#[ignore = "drives Excel"]
fn excel_reads_every_spelling_of_protection_as_cells_does() {
    let package = built("oracle-protection", |w| {
        w.protection_spellings("protection.xlsx")
    });

    assert_protection_as_excel_reads_it(&package);
}

/// The `--ignored` gate is what keeps Excel out of an ordinary build, so it is
/// held to rather than trusted, and held to both ways round. A case that puts
/// a package in front of Excel must carry the gate, or an ordinary `cargo
/// test` would drive Excel; and a case that carries the gate must put a
/// package in front of Excel, or it is a case that has stopped doing the one
/// thing it was written to do and says nothing about having stopped. The suite
/// reads itself to say either, because both are things a case is edited into
/// rather than things it does when it runs.
///
/// There was a hand-kept `CASES` constant here, bumped when a case was added.
/// It was there to catch the second half, which the pairing catches without a
/// number to keep: a case that stops reaching Excel still carries the gate,
/// and now fails. What the count was good for besides — saying how many
/// packages a full run puts in front of Excel — is printed instead, for
/// `--nocapture` to show.
#[test]
fn a_case_drives_excel_if_and_only_if_the_gate_says_it_does() {
    let source = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file!()))
        .expect("the suite must be able to read itself");
    let mut driving = 0;

    for case in source.split("\n#[test]").skip(1) {
        let name = case
            .split_once("\nfn ")
            .and_then(|(_, rest)| rest.split_once('('))
            .map(|(name, _)| name)
            .expect("a test has a name");
        let reaches = REACHES_EXCEL.iter().any(|call| case.contains(call));
        let gated = case.starts_with(DRIVES_EXCEL);

        assert_eq!(
            reaches,
            gated,
            "{name} {}",
            match reaches {
                true =>
                    "puts a package in front of Excel without \
                         #[ignore = \"drives Excel\"] over it",
                false =>
                    "is gated #[ignore = \"drives Excel\"] and puts no package \
                          in front of Excel",
            }
        );
        driving += usize::from(gated);
    }

    eprintln!("{driving} case(s) drive Excel");
    assert!(driving > 0, "a suite with no oracle cases is not this one");
}

/// One element of `xml`, from its opening angle bracket to the `/>` that
/// closes it. Enough for the empty elements this suite moves about.
fn element(xml: &str, opening: &str) -> String {
    let start = xml
        .find(opening)
        .unwrap_or_else(|| panic!("the part must hold {opening}: {xml}"));
    let end = xml[start..]
        .find("/>")
        .expect("the element must be an empty one")
        + start
        + 2;
    xml[start..end].to_owned()
}
