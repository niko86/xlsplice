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
//! skip and say so. `XLSPLICE_ORACLE=require` turns a skip into a failure,
//! for the machine where the oracle is meant to run.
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
//! And one package that is not about writing at all (#61): cells spelling
//! their protection each of the ways that issue lists, built in code, where
//! Excel is asked not whether it opens the package but whether each cell is
//! locked and its formula hidden, and `cells` is held to the same answer.

mod support;

use std::path::Path;

use support::container::{SHEET1, WORKBOOK, part_text, parts};
use support::corpus;
use support::library::op;
use support::library::{envelope, under_json};
use support::oracle::{
    Protection, Verdict, Where, asked, asked_protection, decided, opened_by, protections, requires,
};
use support::workspace::{PROTECTION_SPELLINGS, Workspace, built, copy_of, fixture};
use xlsplice::batch::Batch;
use xlsplice::batch::Destination;
use xlsplice::batch::WriteType;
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
/// or the third, which asks Excel about the cells of the package it opened.
/// Nothing else here reaches Excel.
///
/// Named up here, above the first case, so that the test that reads this file
/// for them does not find its own body among the things it is looking for.
/// They used to be spelled in halves and joined at run time for that reason.
const REACHES_EXCEL: [&str; 3] = [
    "assert_verdict(",
    "opens_clean_after_the_fixed_set(",
    "assert_protection_as_excel_reads_it(",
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

/// The skip is a behaviour, not an accident, so it is asserted rather than
/// left to be noticed. A machine with no Excel is simulated by pointing the
/// oracle where Excel is not — an application bundle that is not there on a
/// Mac, a program id nothing answers to on Windows — so the backend's real
/// absence check is what runs, rather than a flag telling it to pretend.
/// Nothing is launched either way, so this one runs in an ordinary build.
#[test]
fn a_machine_without_excel_answers_unavailable_rather_than_guessing() {
    let path = copy_of("oracle-absent", "plain.xlsx");

    let said = opened_by(&Where::nowhere(), &path);

    let Verdict::Unavailable(why) = said else {
        panic!("there is no Excel there, so there is no verdict to be had")
    };
    assert!(
        why.contains("not installed") || why.contains("no oracle backend"),
        "the reason must say which of the two it is: {why}"
    );
}

#[test]
fn no_oracle_is_a_skip_that_says_why_rather_than_a_failure() {
    let nothing = Verdict::Unavailable("Excel is not installed".to_owned());

    assert_eq!(decided(nothing, false), None, "absence is not a failure");
    assert_eq!(
        decided(Verdict::Clean, false),
        Some(Verdict::Clean),
        "an answer is passed through whatever the policy is"
    );
}

/// The other half: on the machine the oracle is meant to run on, a skip means
/// the harness has broken rather than the machine being the wrong one, and
/// the environment says so.
#[test]
#[should_panic(expected = "the oracle could not answer")]
fn requiring_an_oracle_turns_absence_into_a_failure() {
    decided(
        Verdict::Unavailable("Excel is not installed".to_owned()),
        true,
    );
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

/// What a backend prints about protection is one line a cell, the cell and
/// then whether it is locked and whether its formula is hidden. The Mac says
/// `true` and Windows says `True`, and both are the same answer. The cells
/// come back in the order they were asked about, whatever order the lines
/// are in, and a cell the backend said nothing about is no answer rather than
/// a guess.
#[test]
fn a_backends_lines_about_protection_are_read_one_cell_each_in_the_order_asked() {
    let read = protections("B1 True False\nA1 false true\n", &["A1", "B1"]);

    assert_eq!(
        read,
        Ok(vec![
            Protection {
                locked: false,
                hidden: true
            },
            Protection {
                locked: true,
                hidden: false
            },
        ])
    );
    let silent = protections("A1 false true\n", &["A1", "C1"]);
    assert!(
        silent.is_err_and(|why| why.contains("C1")),
        "a cell left out is named"
    );
    let garbled = protections("A1 maybe true\n", &["A1"]);
    assert!(
        garbled.is_err_and(|why| why.contains("maybe")),
        "what it said is shown"
    );
}

#[test]
fn only_require_requires_an_oracle() {
    assert!(requires(Some("require")));
    assert!(!requires(Some("skip")));
    assert!(!requires(Some("")));
    assert!(
        !requires(None),
        "unset is the ordinary machine, which skips"
    );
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
