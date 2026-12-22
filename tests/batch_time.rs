//! How the time of a batch grows with its size, one test to each shape of
//! batch: many operations each naming one cell, timed at n, 4n and 16n
//! operations, and one operation covering a range, timed at n, 4n and 16n
//! cells.
//!
//! A batch of single-cell writes on one sheet took time growing with the
//! square of its size (#168): each operation parsed the sheet again, and on
//! the two passes what it parsed was the sheet's skeleton, which grows with
//! the batch; each found its row by walking the sheet from the top; and the
//! batch copied its splices once for each operation as it merged them.
//! Measured 2026-12-21 on an Apple M5, release build, the issue's synthetic
//! book of 6,000 rows: 1,000 formula writes took 0.35 s and 4,000 took
//! 5.77 s. The reporter saw 1.1 s and 11.8 s on Windows. A batch four times
//! the size then took about sixteen times as long, where time growing with
//! its size makes it about four. #168 found five such places one profile at
//! a time, so every shape is timed here, not only the one that was reported
//! (#173).
//!
//! Each size of a shape runs over a package of its own, built from the
//! feature fixture with as many rows as the batch names, so that work done
//! once for each operation over the whole sheet grows with the square too,
//! as it does when a batch writes every row of a sheet. The one shape that
//! writes into rows the sheet does not hold runs over the fixture itself.
//! The sizes were picked so that each shape took about a second on a debug
//! build at n and 4n, since CI runs the suite; with 16n added, each takes
//! 3 s to 6 s on a debug build (measured 2026-12-22 on an Apple M5, each row
//! run alone).
//!
//! Each shape is held to two size steps, n to 4n and 4n to 16n, because one
//! step lets through a time that is linear plus a smaller square term while
//! the square term is still small at n. In #178, with two of its three fixes
//! in, 1,000 promotions against 4,000 took 4.7 times as long and passed, and
//! 4,000 against 16,000 took 6.9 times as long; that second step led to the
//! third fix, in `Skeleton::moved`.
//!
//! A run is timed by the CPU time of this process, not by the clock on the
//! wall. On a shared CI runner, other processes take the CPU for stretches
//! shorter than a long run, so they slow a large size more than a small one
//! and push the ratio up with nothing in xlsplice changed: on #183's first
//! run, which changed no code, the formula sets gave 6.0 at 1,000 against
//! 4,000 (#184). Measured 2026-12-22 on an Apple M5, debug build, two runs
//! of each clock under 12 busy processes that ran for 0.7 s and rested for
//! 0.9 s: the wall clock gave the 16 steps ratios of 2.39 to 5.40, and CPU
//! time 3.01 to 4.67, where a quiet machine gives about 4 on either.
//!
//! While a shape is timed it holds [`ALONE`] and every other shape waits on
//! it, so the process's CPU time is the batch's own. That includes the
//! threads `walk` starts when it reads more than one part at once, which are
//! the batch's work too. Off Unix there is no `getrusage`, so the suite
//! times by the wall clock there and says so in what a failure prints: CI
//! runs it on Linux, so that is only for a run on Windows.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use support::container::SHEET1;
use support::workspace::Workspace;
use xlsplice::batch::{self, Batch, Destination};

/// The first row this suite gives the Inputs sheet, past the fixture's own.
const FIRST: u32 = 1001;

/// The `count` rows from [`FIRST`].
fn rows(count: usize) -> impl Iterator<Item = u32> {
    FIRST..FIRST + u32::try_from(count).expect("a size fits a row number")
}

/// The feature fixture with `count` rows added to its Inputs sheet from
/// [`FIRST`], each holding the cells `cells` gives for its number.
fn with_rows(workspace: &Workspace, count: usize, cells: impl Fn(u32) -> String) -> PathBuf {
    let rows: String = rows(count)
        .map(|r| format!(r#"<row r="{r}">{}</row>"#, cells(r)))
        .collect();
    workspace.feature_edited(
        &format!("rows-{count}.xlsx"),
        &[(SHEET1, "</sheetData>", &format!("{rows}</sheetData>"))],
    )
}

/// A number in A and a formula in C, as the issue's synthetic book holds.
fn number_and_formula(r: u32) -> String {
    format!(r#"<c r="A{r}"><v>{r}</v></c><c r="C{r}"><f>A{r}+1</f></c>"#)
}

/// The batch of `operations`.
fn batch_of(operations: impl Iterator<Item = serde_json::Value>) -> Batch {
    let operations: Vec<serde_json::Value> = operations.collect();
    Batch::parse(&serde_json::Value::Array(operations).to_string())
        .expect("the test writes a batch")
}

/// The last row of `k` rows from [`FIRST`].
fn last_row(k: usize) -> u32 {
    rows(k).last().expect("a size holds a row")
}

/// The batch of the one operation `operation`.
fn one_operation(operation: serde_json::Value) -> Batch {
    batch_of(std::iter::once(operation))
}

/// The least time of three runs of `batch` over `package` on [`CLOCK`], each
/// written to `out` over the last, so that one slow run on a busy machine does not
/// decide it. Every operation must change something, so that what is timed
/// is a write and not a batch that found nothing to do.
fn best_of_three(package: &Path, batch: &Batch, out: &Path) -> Duration {
    (0..3)
        .map(|_| {
            let started = clock();
            let report = batch::run(
                package,
                batch,
                &Destination::Out(out.to_owned()),
                false,
                &xlsplice::batch::Progress::OFF,
            )
            .expect("the batch is applied");
            let elapsed = clock() - started;
            assert!(
                report.operations.iter().all(|operation| operation.changed),
                "every operation of the batch changes something"
            );
            elapsed
        })
        .min()
        .expect("three runs")
}

/// The clock [`best_of_three`] reads, as a failure names it.
#[cfg(unix)]
const CLOCK: &str = "CPU time";
/// The clock [`best_of_three`] reads, as a failure names it.
#[cfg(not(unix))]
const CLOCK: &str = "wall-clock time";

/// The CPU time this process has used so far, in user and system mode
/// together and over all its threads, as `getrusage` gives it.
#[cfg(unix)]
fn clock() -> Duration {
    // SAFETY: `rusage` is a plain C struct of integers and `timeval`s, for
    // which all zeros is a valid value.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `RUSAGE_SELF` is a valid `who`, and `usage` is a valid,
    // writable `rusage` that lives until the call returns, which is all
    // `getrusage` writes into.
    let failed = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    assert_eq!(failed, 0, "getrusage answers for this process");
    let as_duration = |time: libc::timeval| {
        let seconds = u64::try_from(time.tv_sec).expect("a CPU time is not negative");
        let micros = u64::try_from(time.tv_usec).expect("a CPU time is not negative");
        Duration::from_secs(seconds) + Duration::from_micros(micros)
    };
    as_duration(usage.ru_utime) + as_duration(usage.ru_stime)
}

/// The time on the wall since this suite first asked, off Unix, where it has
/// no CPU clock.
#[cfg(not(unix))]
fn clock() -> Duration {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed()
}

/// Linear growth makes the ratio of a batch four times the size about 4 and
/// the square about 16; 6 leaves room for a noisy machine without letting
/// the square through.
const AT_MOST: f64 = 6.0;

/// Held while a shape is timed, so that the shapes, which the harness runs
/// on threads of their own, are not timed against each other.
static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Times the package and the batch that `case_at` builds in the workspace
/// for a size, at `n`, `4n` and `16n`, on [`CLOCK`], and asserts of each
/// step, `n` to `4n` and `4n` to `16n`, that the larger took at most
/// [`AT_MOST`] times as long as the smaller. `what` names the shape in the failure.
fn grows_linearly(what: &str, n: usize, case_at: impl Fn(&Workspace, usize) -> (PathBuf, Batch)) {
    let workspace = Workspace::new(what);
    let out = workspace.dir().join("out.xlsx");
    let timed = |k: usize| {
        let (package, batch) = case_at(&workspace, k);
        best_of_three(&package, &batch, &out)
    };
    let _alone = ALONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut small_n, mut small) = (n, timed(n));
    for large_n in [4 * n, 16 * n] {
        let large = timed(large_n);
        let ratio = large.as_secs_f64() / small.as_secs_f64();
        assert!(
            ratio <= AT_MOST,
            "{what}, the step from {small_n} to {large_n}: at {small_n} the batch took \
             {small:?} of {CLOCK} and at {large_n} it took {large:?}, {ratio:.1} times \
             as long",
        );
        (small_n, small) = (large_n, large);
    }
}

/// The shape #168 reported, and the only one this suite timed before #173.
#[test]
fn formula_sets_into_each_row_the_sheet_holds_grow_with_their_number() {
    grows_linearly("formula sets into rows held", 1000, |workspace, k| {
        let package = with_rows(workspace, k, number_and_formula);
        let batch = batch_of(rows(k).map(|r| {
            serde_json::json!({
                "op": "set", "target": format!("Inputs!B{r}"), "type": "formula",
                "value": format!("A{r}*2"),
            })
        }));
        (package, batch)
    });
}

/// Each row is an insertion: the feature fixture holds no row past 7.
#[test]
fn sets_into_rows_the_sheet_does_not_hold_grow_with_their_number() {
    grows_linearly("sets into rows not held", 4000, |workspace, k| {
        let batch = batch_of(rows(k).map(|r| {
            serde_json::json!({
                "op": "set", "target": format!("Inputs!B{r}"), "type": "number",
                "value": r.to_string(),
            })
        }));
        (workspace.copy_of("feature.xlsx"), batch)
    });
}

#[test]
fn clears_of_single_formula_cells_grow_with_their_number() {
    grows_linearly("clears of formula cells", 1000, |workspace, k| {
        let package = with_rows(workspace, k, number_and_formula);
        let batch = batch_of(rows(k).map(|r| {
            serde_json::json!({
                "op": "clear", "target": format!("Inputs!C{r}"), "replace_formula": true,
            })
        }));
        (package, batch)
    });
}

/// Each row holds a shared formula of two members, its master in D and its
/// child in E, so that each write at a master promotes the child. The
/// fixture's own group is 0, so each row's group is its place past it.
///
/// Measured on 2026-12-22 on an Apple M5, debug build, quiet machine, the
/// row run alone three times on each. On master 1d34728, before #178, 1,000
/// promotions took 0.167 s to 0.169 s and 4,000 took 1.66 s to 1.73 s, 9.9
/// to 10.3 times as long; after it, 1,000 took 0.082 s to 0.084 s and 4,000
/// took 0.322 s to 0.323 s, 3.8 to 3.9 times as long. Three places each
/// went through the whole batch for every member, master or splice:
/// `Members::carried` and `Named::in_part`, which the profile in #173's
/// second comment named, and `Skeleton::moved`, which `scripts/hot.py` gave
/// 55% of a release run of 16,000 promotions once the first two were
/// fixed.
#[test]
fn promotions_at_many_masters_grow_with_their_number() {
    grows_linearly("promotions", 1000, |workspace, k| {
        let package = with_rows(workspace, k, |r| {
            let group = r - FIRST + 1;
            format!(
                r#"<c r="A{r}"><v>{r}</v></c><c r="D{r}"><f t="shared" ref="D{r}:E{r}" si="{group}">A{r}+1</f><v>0</v></c><c r="E{r}"><f t="shared" si="{group}"/><v>0</v></c>"#
            )
        });
        let batch = batch_of(rows(k).map(|r| {
            serde_json::json!({
                "op": "set", "target": format!("Inputs!D{r}"), "type": "number", "value": "7",
                "replace_formula": true, "promote": true,
            })
        }));
        (package, batch)
    });
}

#[test]
fn a_range_clear_grows_with_its_cells() {
    grows_linearly("a range clear over formulas", 1000, |workspace, k| {
        let package = with_rows(workspace, k, number_and_formula);
        let batch = one_operation(serde_json::json!({
            "op": "clear", "range": format!("Inputs!C{FIRST}:C{}", last_row(k)),
            "replace_formula": true,
        }));
        (package, batch)
    });
}

/// Two columns, the first over numbers and the second into cells the rows
/// do not hold.
#[test]
fn a_block_grows_with_its_cells() {
    grows_linearly("a block", 1000, |workspace, k| {
        let package = with_rows(workspace, k, number_and_formula);
        let text: String = rows(k).map(|r| format!("{},{r}\n", r + 1)).collect();
        let csv = workspace.file(&format!("block-{k}.csv"), text.as_bytes());
        let batch = one_operation(serde_json::json!({
            "op": "set", "target": format!("Inputs!A{FIRST}"), "type": "number",
            "csv": csv.to_str().expect("a temporary path is text"),
        }));
        (package, batch)
    });
}

#[test]
fn a_formula_set_over_a_range_grows_with_its_cells() {
    grows_linearly("a formula set over a range", 1000, |workspace, k| {
        let package = with_rows(workspace, k, number_and_formula);
        let batch = one_operation(serde_json::json!({
            "op": "set", "range": format!("Inputs!B{FIRST}:B{}", last_row(k)), "type": "formula",
            "value": format!("A{FIRST}*2"),
        }));
        (package, batch)
    });
}

/// One shared formula, its master at the top of D and a child in each row
/// below it.
#[test]
fn a_group_write_grows_with_its_members() {
    grows_linearly("a group write", 1000, |workspace, k| {
        let package = with_rows(workspace, k, |r| {
            let formula = match r {
                FIRST => format!(
                    r#"<f t="shared" ref="D{FIRST}:D{}" si="1">A{r}+1</f>"#,
                    last_row(k)
                ),
                _ => r#"<f t="shared" si="1"/>"#.to_owned(),
            };
            format!(r#"<c r="A{r}"><v>{r}</v></c><c r="D{r}">{formula}<v>0</v></c>"#)
        });
        let batch = one_operation(serde_json::json!({
            "op": "set", "target": format!("Inputs!D{FIRST}"),
            "group": format!("D{FIRST}:D{}", last_row(k)), "type": "formula",
            "value": format!("A{FIRST}*3"), "replace_formula": true,
        }));
        (package, batch)
    });
}
