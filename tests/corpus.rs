//! The per-part guarantee, held over whole packages rather than over one
//! splice at a time.
//!
//! Every other write suite pins what one operation does to one part: the part
//! afterwards is the part before it with exactly one substitution. That is the
//! assertion that says the splice landed where it was meant to. It says
//! nothing about the parts a template carries that the fixtures do not —
//! charts, drawings, media, printer settings, ActiveX controls, a VBA project
//! — because the fixtures carry none of them.
//!
//! So this suite runs the fixed operation set of [`support::corpus`] over
//! whole packages and asserts the guarantee itself: nothing outside the parts
//! the operation may touch moved a byte, nothing was added or removed that
//! was not accounted for, the parts stayed in the order the package held them
//! in, and the tool's own account of what it changed is exactly what the
//! container shows. The judge is the comparator in `support`, which reads both
//! containers itself.
//!
//! It runs over two sets of packages. The four fixtures run everywhere,
//! including CI, which is what keeps the machinery here honest on a machine
//! with no corpus. The corpus — real vendor templates, kept outside this
//! repository in the directory `XLSPLICE_CORPUS` names — runs where there is
//! one and skips where there is not.
//!
//! Nothing here writes to a corpus package or anywhere near the repository: a
//! case copies the package into a workspace under the temporary directory and
//! writes to the copy, comparing it against the original it never opened for
//! writing.

mod support;

use std::path::{Path, PathBuf};

use support::container::{
    SHEET1, SHEET2, SHEET3, assert_nothing_outside, assert_same_bytes, assert_same_parts, compare,
};
use support::corpus::{self, Case};
use support::library::{envelope, under_json};
use support::workspace::Workspace;
use xlsplice::batch::{self, Batch, Destination, Operation, Report, WritePath, WriteType};
use xlsplice::cells::Filter;
use xlsplice::reference::{Area, Cell, MAX_COLUMN, MAX_ROW, unquote_sheet_name};
use xlsplice::verb::{self, Trace};

/// The fixtures run everywhere, corpus or no corpus, which is what says the
/// machinery here still works on a machine that has never seen a template.
#[test]
fn the_fixed_operation_set_holds_the_guarantee_over_every_fixture() {
    for name in [
        "plain.xlsx",
        "macros.xlsm",
        "feature.xlsx",
        "dated-row.xlsx",
    ] {
        holds_the_guarantee(&support::workspace::fixture(name));
    }
}

/// The same, over the real templates. Absent the variable there is no corpus
/// and this is a skip, which is said out loud rather than passed over in
/// silence: a suite nobody notices has stopped running is one that has.
#[test]
fn the_fixed_operation_set_holds_the_guarantee_over_every_corpus_package() {
    let Some(packages) = corpus::packages() else {
        return;
    };

    for package in &packages {
        holds_the_guarantee(package);
    }
    eprintln!(
        "the corpus: {} package(s) held the guarantee",
        packages.len()
    );
}

/// A range clear is the single-cell clear of every cell in it (ADR-0011),
/// held over every fixture.
#[test]
fn a_range_clear_is_its_cells_cleared_one_at_a_time_over_every_fixture() {
    for name in [
        "plain.xlsx",
        "macros.xlsm",
        "feature.xlsx",
        "dated-row.xlsx",
    ] {
        clears_as_its_cells(&support::workspace::fixture(name));
    }
}

/// The same, over the real templates, with what came of each counted.
#[test]
fn a_range_clear_is_its_cells_cleared_one_at_a_time_over_every_corpus_package() {
    let Some(packages) = corpus::packages() else {
        return;
    };

    let mut came_to = [0; 3];
    for package in &packages {
        came_to[clears_as_its_cells(package) as usize] += 1;
    }
    eprintln!(
        "the corpus: {} range clear(s) came to their cells cleared one at a time, {} were \
         refused as one of their cells was, and {} package(s) held no cell to start from",
        came_to[CameTo::Matched as usize],
        came_to[CameTo::RefusedAlike as usize],
        came_to[CameTo::Nowhere as usize]
    );
}

/// What came of putting a range clear or a block beside its cells done one at
/// a time.
#[derive(Clone, Copy)]
enum CameTo {
    /// Both landed, as the same parts.
    Matched,
    /// One of the cells was refused, and the range was refused the same way.
    RefusedAlike,
    /// The package offered no cell to start a range from.
    Nowhere,
}

/// Clear a block of three by three cells, licensed to replace formulas, on
/// one copy of `package`, and the same cells one invocation at a time on
/// another: the two must come to the same parts, or, where a cell is refused,
/// the range must be refused with the same code and write nothing.
///
/// The block starts at the cell the fixed set writes over, the first holding
/// no formula, so that it reaches into what the sheet holds.
fn clears_as_its_cells(package: &Path) -> CameTo {
    let Some(present) = corpus::writable(package).and_then(|writable| writable.present) else {
        return CameTo::Nowhere;
    };
    let (sheet, cell) = present
        .rsplit_once('!')
        .expect("an address names its sheet");
    let from = Cell::parse(cell).expect("an address names a cell");
    let to = Cell::new(
        (from.column() + 2).min(MAX_COLUMN),
        (from.row() + 2).min(MAX_ROW),
    )
    .expect("a cell on the grid");
    let licensed = |target: Option<String>, range: Option<String>| {
        Batch::of(Operation::Clear {
            target,
            range,
            replace_formula: true,
        })
    };
    let (by_range, by_cell) = (Workspace::new("by-range"), Workspace::new("by-cell"));
    let (ranged, singly) = (by_range.copy_from(package), by_cell.copy_from(package));
    let by_tree = Workspace::new("by-tree");
    let (ranged_by_tree, singly_by_tree) = (
        by_tree.copy_from(package),
        by_tree.file(
            "singly.xlsx",
            &std::fs::read(package).expect("the package reads"),
        ),
    );
    let what = format!("{}: {sheet}!{from}:{to}", package.display());
    let both = |path: &Path, by_tree: &Path, batch: &Batch| both_ways(path, by_tree, batch, &what);

    let range = licensed(None, Some(format!("{sheet}!{from}:{to}")));
    let ranged_out = both(&ranged, &ranged_by_tree, &range);
    let mut refused = None;
    'cells: for row in from.row()..=to.row() {
        for column in from.column()..=to.column() {
            let cell = Cell::new(column, row).expect("a cell on the grid");
            let one = licensed(Some(format!("{sheet}!{cell}")), None);
            if let Err(err) = both(&singly, &singly_by_tree, &one) {
                refused = Some(err.code());
                break 'cells;
            }
        }
    }

    match (ranged_out, refused) {
        (Ok(_), None) => {
            assert_same_parts(&singly, &ranged);
            CameTo::Matched
        }
        (Err(err), Some(code)) => {
            assert_eq!(err.code(), code, "{what}: {err}");
            assert_same_bytes(package, &ranged);
            CameTo::RefusedAlike
        }
        (ranged, refused) => panic!(
            "{what}: the range came to {ranged:?} and its cells one at a time to {refused:?}"
        ),
    }
}

/// Apply `batch` to `path` in place by the two passes, and to `by_tree`, a
/// copy of the same package, by the tree: the two must come to the same
/// thing, the same bytes or a refusal with the same code.
fn both_ways(path: &Path, by_tree: &Path, batch: &Batch, what: &str) -> xlsplice::Result<Report> {
    let out = batch::run(
        path,
        batch,
        &Destination::InPlace,
        false,
        &xlsplice::batch::Progress::OFF,
    );
    let reference = corpus::run_by(by_tree, batch, WritePath::Tree);
    match (&out, &reference) {
        (Ok(_), Ok(_)) => assert_written_alike(by_tree, path, what),
        (Err(err), Err(by_tree)) => assert_eq!(err.code(), by_tree.code(), "{what}: {err}"),
        _ => panic!("{what}: the two passes came to {out:?} and the tree to {reference:?}"),
    }
    out
}

/// A block is the single-cell write of every field (#121), held over every
/// fixture.
#[test]
fn a_block_is_the_batch_of_its_cells_written_over_every_fixture() {
    for name in [
        "plain.xlsx",
        "macros.xlsm",
        "feature.xlsx",
        "dated-row.xlsx",
    ] {
        writes_as_its_cells(&support::workspace::fixture(name));
    }
}

/// The same, over the real templates, with what came of each counted.
#[test]
fn a_block_is_the_batch_of_its_cells_written_over_every_corpus_package() {
    let Some(packages) = corpus::packages() else {
        return;
    };

    let (mut came_to, mut widened) = ([0; 3], 0);
    for package in &packages {
        let (came, wider) = writes_as_its_cells(package);
        came_to[came as usize] += 1;
        widened += usize::from(wider);
    }
    eprintln!(
        "the corpus: {} block(s) came to the batch of single-cell writes they stand for, {} \
         were refused as that batch was, and {} package(s) held no cell to start from; {} \
         block(s) of three by three cut a merged area, were refused for it, and were widened \
         to take in whole every merged area they cut",
        came_to[CameTo::Matched as usize],
        came_to[CameTo::RefusedAlike as usize],
        came_to[CameTo::Nowhere as usize],
        widened
    );
}

/// The merged areas of `sheet` in `package`, as the `merged` verb reads them.
fn merged_areas(package: &Path, sheet: &str) -> Vec<Area> {
    let read = under_json(verb::merged(
        package,
        &[unquote_sheet_name(sheet)],
        &Trace::Off,
    ));
    assert_eq!(read.exit, 0, "{}", read.stdout);
    envelope(&read)["sheets"][0]["areas"]
        .as_array()
        .map(|areas| {
            areas
                .iter()
                .filter_map(|area| area["area"].as_str().and_then(Area::parse))
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `area` holds some of `merged` and not all of it: what a block
/// is refused over.
fn cuts(area: Area, merged: Area) -> bool {
    area.overlap(merged).is_some()
        && !(area.contains(merged.anchor()) && area.contains(merged.far_corner()))
}

/// `area`, widened until it cuts none of `merges`: each it cuts taken in
/// whole, over again until none is, since taking one in can cut another.
fn taking_in_whole(mut area: Area, merges: &[Area]) -> Area {
    while let Some(cut) = merges.iter().find(|merged| cuts(area, **merged)) {
        let (near, far) = (area.anchor(), area.far_corner());
        let (cut_near, cut_far) = (cut.anchor(), cut.far_corner());
        area = Area::spanning(
            Cell::new(
                near.column().min(cut_near.column()),
                near.row().min(cut_near.row()),
            )
            .expect("a cell on the grid"),
            Cell::new(
                far.column().max(cut_far.column()),
                far.row().max(cut_far.row()),
            )
            .expect("a cell on the grid"),
        );
    }
    area
}

/// Write a block of three by three cells, licensed to replace formulas, on
/// one copy of `package`, and on another the batch of single-cell `set`s and
/// `clear`s it stands for: the two must come to the same parts, or, where a
/// cell is refused, the block must be refused with the same code and write
/// nothing.
///
/// The block starts where the range clear's does. Its file gives a value to
/// each cell `cells` reads a value in, a number and a text in turn, read
/// under `auto`, and to two of every three other cells, and an empty field
/// to the rest, so that it writes over what the sheet holds, puts in cells
/// and rows it does not hold (#122), and clears what is left. A second block
/// in the same batch, of two rows of three, is written into the sheet's last
/// two rows, after every row the sheet holds, which it puts in.
///
/// A block covering only part of a merged area is refused (#123), where its
/// cells one at a time are not. So where the three by three cuts one, it
/// alone must be refused for it and write nothing; then the block is widened
/// to take in whole every merged area it cuts, and that is the block held to
/// its batch of single-cell writes. Whether it was widened is answered
/// beside what it came to.
fn writes_as_its_cells(package: &Path) -> (CameTo, bool) {
    let Some(present) = corpus::writable(package).and_then(|writable| writable.present) else {
        return (CameTo::Nowhere, false);
    };
    let (sheet, cell) = present
        .rsplit_once('!')
        .expect("an address names its sheet");
    let from = Cell::parse(cell).expect("an address names a cell");
    let to = Cell::new(
        (from.column() + 2).min(MAX_COLUMN),
        (from.row() + 2).min(MAX_ROW),
    )
    .expect("a cell on the grid");
    let three_by_three = Area::spanning(from, to);
    let area = taking_in_whole(three_by_three, &merged_areas(package, sheet));
    let widened = area != three_by_three;
    if widened {
        cut_is_refused(package, sheet, three_by_three);
    }
    let read = under_json(verb::cells_filtered(
        package,
        &[unquote_sheet_name(sheet)],
        &Filter {
            areas: vec![area],
            ..Filter::default()
        },
        &Trace::Off,
    ));
    assert_eq!(read.exit, 0, "{}", read.stdout);
    let valued: Vec<String> = envelope(&read)["sheets"][0]["cells"]
        .as_array()
        .map(|cells| {
            cells
                .iter()
                .filter_map(|cell| cell["cell"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let (by_block, by_cell) = (Workspace::new("by-block"), Workspace::new("by-cell"));
    let (blocked, singly) = (by_block.copy_from(package), by_cell.copy_from(package));
    let by_tree = Workspace::new("by-tree");
    let (blocked_by_tree, singly_by_tree) = (
        by_tree.copy_from(package),
        by_tree.file(
            "singly.xlsx",
            &std::fs::read(package).expect("the package reads"),
        ),
    );
    let what = format!("{}: block {sheet}!{}", package.display(), area.a1());

    // What each cell is given, row by row: a number or a text where the
    // sheet holds a value and at two of every three other cells, and
    // nothing elsewhere.
    let mut singles = Vec::new();
    let mut fields_of = |from: Cell, to: Cell, given: &dyn Fn(Cell) -> bool| {
        let mut text = String::new();
        for row in from.row()..=to.row() {
            let mut fields = Vec::new();
            for column in from.column()..=to.column() {
                let cell = Cell::new(column, row).expect("a cell on the grid");
                let target = format!("{sheet}!{cell}");
                let (field, single) = match given(cell) {
                    false => (
                        String::new(),
                        Operation::Clear {
                            target: Some(target),
                            range: None,
                            replace_formula: true,
                        },
                    ),
                    true => {
                        let (field, write_type) = match (column + row) % 2 {
                            0 => ("7.5", WriteType::Number),
                            _ => ("S-001", WriteType::Text),
                        };
                        (
                            field.to_owned(),
                            Operation::Set {
                                target: Some(target),
                                range: None,
                                group: None,
                                write_type,
                                value: Some(field.to_owned()),
                                csv: None,
                                replace_formula: true,
                                promote: false,
                            },
                        )
                    }
                };
                fields.push(field);
                singles.push(single);
            }
            text.push_str(&fields.join(","));
            text.push('\n');
        }
        text
    };
    let near = fields_of(area.anchor(), area.far_corner(), &|cell: Cell| {
        valued.contains(&cell.a1()) || !(cell.column() + cell.row()).is_multiple_of(3)
    });
    let last = Cell::new(from.column(), MAX_ROW - 1).expect("a cell on the grid");
    let far = fields_of(
        last,
        Cell::new(to.column(), MAX_ROW).expect("a cell on the grid"),
        &|_| true,
    );
    let block = |name: &str, target: String, text: String| Operation::Set {
        target: Some(target),
        range: None,
        group: None,
        write_type: WriteType::Auto,
        value: None,
        csv: Some(by_block.file(name, text.as_bytes())),
        replace_formula: true,
        promote: false,
    };
    let block = Batch {
        operations: vec![
            block("block.csv", format!("{sheet}!{}", area.anchor()), near),
            block("far.csv", format!("{sheet}!{last}"), far),
        ],
    };

    let blocked_out = both_ways(&blocked, &blocked_by_tree, &block, &what);
    let singles = Batch {
        operations: singles,
    };
    let refused = both_ways(&singly, &singly_by_tree, &singles, &what)
        .err()
        .map(|err| err.code());

    let came_to = match (blocked_out, refused) {
        (Ok(_), None) => {
            assert_same_parts(&singly, &blocked);
            CameTo::Matched
        }
        (Err(err), Some(code)) => {
            assert_eq!(err.code(), code, "{what}: {err}");
            assert_same_bytes(package, &blocked);
            CameTo::RefusedAlike
        }
        (blocked, refused) => panic!(
            "{what}: the block came to {blocked:?} and its cells one at a time to {refused:?}"
        ),
    };
    (came_to, widened)
}

/// A block over `area` of `sheet`, which cuts a merged area, is refused for
/// it by the two passes and by the tree alike, and writes nothing.
fn cut_is_refused(package: &Path, sheet: &str, area: Area) {
    let workspace = Workspace::new("cut");
    let (cut, cut_by_tree) = (
        workspace.copy_from(package),
        workspace.file(
            "by-tree.xlsx",
            &std::fs::read(package).expect("the package reads"),
        ),
    );
    let width = (area.far_corner().column() - area.anchor().column() + 1) as usize;
    let row = vec!["7.5"; width].join(",");
    let rows = (area.far_corner().row() - area.anchor().row() + 1) as usize;
    let text = format!("{row}\n").repeat(rows);
    let batch = Batch::of(Operation::Set {
        target: Some(format!("{sheet}!{}", area.anchor())),
        range: None,
        group: None,
        write_type: WriteType::Auto,
        value: None,
        csv: Some(workspace.file("cut.csv", text.as_bytes())),
        replace_formula: true,
        promote: false,
    });
    let what = format!("{}: block {sheet}!{}", package.display(), area.a1());

    let Err(err) = both_ways(&cut, &cut_by_tree, &batch, &what) else {
        panic!("{what}: a block cutting a merged area is refused");
    };

    assert_eq!(err.code(), xlsplice::ErrorCode::Refused, "{what}: {err}");
    assert!(err.message().contains("merged area"), "{what}: {err}");
    assert_same_bytes(package, &cut);
}

/// The corpus is vendor material and the repository is not where it, or
/// anything derived from it, may land. What a case writes to is a workspace,
/// so it is the workspace that is held to it.
#[test]
fn nothing_a_case_writes_lands_inside_the_repository() {
    let workspace = Workspace::new("outside");
    let package = workspace.copy_from(&support::workspace::fixture("plain.xlsx"));

    let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        !workspace.dir().starts_with(repository),
        "a workspace is outside the repository: {}",
        workspace.dir().display()
    );
    assert!(
        !package.starts_with(repository),
        "and so is the copy a case writes to: {}",
        package.display()
    );
}

/// The variable is the whole of what says there is a corpus, and unset is the
/// ordinary machine. Empty counts as unset, because a variable exported as
/// nothing is how a shell spells one it does not have.
#[test]
fn without_the_variable_there_is_no_corpus_to_run_over() {
    assert_eq!(corpus::named(None), None, "unset is no corpus");
    assert_eq!(corpus::named(Some("")), None, "and so is empty");
    assert_eq!(
        corpus::named(Some("/templates")),
        Some(PathBuf::from("/templates")),
        "a directory named is the corpus"
    );
}

/// What the fixed set is, spelled out, so that a case quietly dropped from it
/// is a failure rather than a suite that got shorter.
#[test]
fn the_fixed_set_is_the_eight_operations_the_spec_names() {
    let planned: Vec<String> = corpus::cases(&support::workspace::fixture("feature.xlsx"))
        .into_iter()
        .map(|case| case.label)
        .collect();

    assert_eq!(
        planned,
        [
            "a number write to Inputs!A1",
            "a text write to Inputs!A1",
            "a bool write to Inputs!A1",
            "a date write to Inputs!A1",
            "a write to Inputs!B1, a cell the sheet does not hold",
            "a write to Inputs!A6, in a row the sheet does not hold",
            "a property set",
            "the calculate-on-load flag",
        ]
    );
}

/// The cells the cases are pointed at are found rather than given, so what
/// the finding answers is asserted: a cell the sheet holds and no formula
/// sits in, one the sheet does not hold, and one in a row it does not hold.
#[test]
fn the_cells_a_package_is_written_at_are_a_present_one_and_two_absent_ones() {
    let writable = corpus::writable(&support::workspace::fixture("feature.xlsx"))
        .expect("the feature fixture holds a cell that can be written to");

    assert_eq!(writable.sheet, "Inputs");
    assert_eq!(writable.part, "xl/worksheets/sheet1.xml");
    assert_eq!(
        writable.present.as_deref(),
        Some("Inputs!A1"),
        "the first cell of the first row, which holds a number"
    );
    assert_eq!(
        writable.absent.as_deref(),
        Some("Inputs!B1"),
        "the first column that row does not hold"
    );
    assert_eq!(
        writable.in_an_absent_row, "Inputs!A6",
        "the first row the sheet does not hold, which is the gap at six"
    );
}

/// A formula cell is passed over, because a write to one is refused without
/// the replace-formula flag and the fixed set carries none. A sheet whose
/// cells are all formulas offers no cell to write over, and the four writes
/// that need one are not planned. What it still takes is a cell put into its
/// row, beside the formulas rather than over one, and a row of its own.
#[test]
fn a_sheet_of_nothing_but_formulas_offers_no_cell_to_write_over() {
    let workspace = Workspace::new("all-formulas");
    let package = workspace.sheet_package(
        "formulas.xlsx",
        "",
        r#"<c r="A1"><f>1+1</f><v>2</v></c><c r="B1"><f>2+2</f><v>4</v></c>"#,
    );

    let writable = corpus::writable(&package).expect("the sheet still takes a cell and a row");

    assert_eq!(
        writable.present, None,
        "every cell it holds holds a formula"
    );
    assert_eq!(
        writable.absent.as_deref(),
        Some("Inputs!C1"),
        "the first column its row does not hold, which no formula is in"
    );
    assert_eq!(writable.in_an_absent_row, "Inputs!A2");
}

/// A template that starts empty holds no cell to write over and no row to put
/// one in, and still takes a row. One of the corpus templates is exactly
/// that: every sheet a `<sheetData/>`, which is the shape a hydration fills
/// from nothing.
#[test]
fn a_sheet_holding_nothing_at_all_still_takes_a_row() {
    let workspace = Workspace::new("empty-sheet");
    let package = two_sheets(&workspace, "empty.xlsx", &empty_sheet(), &empty_sheet());

    let planned: Vec<String> = corpus::cases(&package)
        .into_iter()
        .map(|case| case.label)
        .collect();

    assert_eq!(
        planned,
        [
            "a write to Inputs!A1, in a row the sheet does not hold",
            "a property set",
            "the calculate-on-load flag",
        ]
    );
}

/// A sheet holding cells is preferred to one holding none, because it has six
/// cases to answer rather than one.
#[test]
fn a_sheet_holding_cells_is_preferred_to_one_holding_none() {
    let workspace = Workspace::new("prefer-cells");
    let package = two_sheets(
        &workspace,
        "mixed.xlsx",
        &empty_sheet(),
        support::workspace::NOTES_SHEET_XML,
    );

    let writable = corpus::writable(&package).expect("the second sheet holds a cell");

    assert_eq!(writable.sheet, "Notes");
    assert_eq!(writable.present.as_deref(), Some("Notes!A5"));
}

/// A sheet carrying a table is passed over while another sheet will do. A
/// table part declares its own range and the headers in it, so a write into
/// one of those cells leaves the two disagreeing — which is a question about
/// where the caller aimed rather than about the splice, and not one to have a
/// corpus case turn on.
#[test]
fn a_sheet_carrying_a_table_is_passed_over_while_another_sheet_will_do() {
    let workspace = Workspace::new("tables");
    let package = two_sheets(
        &workspace,
        "tabled.xlsx",
        &tabled(),
        support::workspace::NOTES_SHEET_XML,
    );

    let writable = corpus::writable(&package).expect("the second sheet holds a cell");

    assert_eq!(writable.sheet, "Notes", "the sheet with no table in it");
    assert_eq!(writable.present.as_deref(), Some("Notes!A5"));
}

/// Where every sheet carries one, the first is used anyway: no cell at all is
/// worse than an awkward one.
#[test]
fn where_every_sheet_carries_a_table_the_first_is_used_regardless() {
    let workspace = Workspace::new("all-tables");
    let package = two_sheets(&workspace, "tabled.xlsx", &tabled(), &tabled());

    let writable = corpus::writable(&package).expect("a sheet with a table still holds a cell");

    assert_eq!(writable.sheet, "Inputs");
    assert_eq!(writable.present.as_deref(), Some("Inputs!A1"));
}

/// A package of the feature workbook with only its first two sheets in it,
/// each written out by the caller. The third sheet the workbook declares is
/// not there, which is a sheet the finding cannot read and passes over.
fn two_sheets(workspace: &Workspace, name: &str, first: &str, second: &str) -> PathBuf {
    let feature = workspace.feature_package("feature.xlsx");
    workspace
        .like(name, &feature)
        .with_part(SHEET1, first)
        .with_part(SHEET2, second)
        .without_part(SHEET3)
        .written()
}

/// A worksheet holding no cells at all, which is what a template that starts
/// empty carries.
fn empty_sheet() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#
        .to_owned()
}

/// A worksheet holding one cell that could be written into, and a table that
/// says the cell is its header.
fn tabled() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheetData><row r="1" spans="1:1"><c r="A1" t="inlineStr"><is><t>Header</t></is></c></row></sheetData>
  <tableParts count="1"><tablePart r:id="rId9"/></tableParts>
</worksheet>"#
        .to_owned()
}

/// Put one package through the fixed set, a case at a time, each from the
/// package as it was, and say what it was put through.
///
/// The count is printed because six of the eight cases need something of the
/// package: four a cell holding no formula, one a row to put a cell into.
/// A template that offers less is put through less, and a run that says so is
/// one where that is noticed rather than passed over.
fn holds_the_guarantee(package: &Path) {
    let cases = corpus::cases(package);
    assert!(
        cases.len() >= 3,
        "{}: every package takes a row, a property and the flag at the least",
        package.display()
    );
    eprintln!("{}: {} case(s)", package.display(), cases.len());

    for case in cases {
        let workspace = Workspace::new("corpus");
        let by_tree = Workspace::new("corpus-by-tree");

        let (copy, report) = corpus::applied(&workspace, package, &case);
        let (reference, _) = corpus::applied_by(&by_tree, package, &case, WritePath::Tree);

        assert_the_guarantee(package, &copy, &report, &case);
        assert_written_alike(
            &reference,
            &copy,
            &format!("{}: {}", package.display(), case.label),
        );
    }
}

/// The two passes write what the tree writes, byte for byte, container and
/// all: the tree is the reference the two passes are held to (ADR-0012).
fn assert_written_alike(by_tree: &Path, by_two_passes: &Path, what: &str) {
    let read =
        |path: &Path| std::fs::read(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    assert!(
        read(by_tree) == read(by_two_passes),
        "{what}: the two passes and the tree wrote different bytes"
    );
}

/// The guarantee itself, for one case: what the container shows against what
/// the operation was allowed to do and what the tool said it did.
fn assert_the_guarantee(before: &Path, after: &Path, report: &Report, case: &Case) {
    let what = format!("{}: {}", before.display(), case.label);
    assert_nothing_outside(before, after, &case.may_touch, &what);

    // The tool says which parts it changed, added and removed. The container
    // says the same thing, read by something that is no part of the tool, and
    // the two are held against each other: a report that is wrong about what
    // it did is as much a failure as a splice that went astray.
    let comparison = compare(before, after);
    assert_eq!(
        sorted(&comparison.differs),
        sorted(&report.parts.changed),
        "{what}: the report and the container disagree about what changed"
    );
    assert_eq!(
        sorted(&comparison.added),
        sorted(&report.parts.added),
        "{what}: the report and the container disagree about what was added"
    );
    assert_eq!(
        sorted(&comparison.removed),
        sorted(&report.parts.removed),
        "{what}: the report and the container disagree about what was removed"
    );

    // And whether it changed anything at all. A write of the value already
    // there changes nothing and still landed, so what is held to is that the
    // tool's word and the container agree; two of the cases change something
    // whatever the package held, and a case that quietly did nothing is what
    // that catches.
    let moved = !comparison.differs.is_empty() || !comparison.added.is_empty();
    assert_eq!(
        report.operations[0].changed, moved,
        "{what}: the operation says it changed {}, and the container says {moved}",
        report.operations[0].changed
    );
    if case.must_change {
        assert!(moved, "{what}: this case changes something in any package");
    }
}

/// The same paths in one order, so that a report in path order and a container
/// in its own order are compared on what they hold rather than on how they
/// hold it.
fn sorted(paths: &[String]) -> Vec<String> {
    let mut sorted = paths.to_vec();
    sorted.sort();
    sorted
}
