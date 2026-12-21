//! How the time of a batch grows with the number of its operations.
//!
//! A batch of single-cell writes on one sheet took time growing with the
//! square of its size: each operation parsed the sheet again, and on the two
//! passes what it parsed was the sheet's skeleton, which grows with the batch
//! (#168). A batch four times the size took about sixteen times as long, on
//! the issue's synthetic book (1,000 to 4,000 operations, 0.35 s to 5.77 s on
//! a release build). Time that grows linearly makes it about four times.

mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use support::container::SHEET1;
use support::workspace::Workspace;
use xlsplice::batch::{self, Batch, Destination};

/// The rows the sheet is given, each holding a number in A and a formula in
/// C, as the issue's synthetic book does; past the fixture's own rows.
const ROWS: std::ops::RangeInclusive<u32> = 1001..=3000;

/// The feature fixture with [`ROWS`] added to its Inputs sheet.
fn with_rows(workspace: &Workspace) -> std::path::PathBuf {
    let rows: String = ROWS
        .map(|r| {
            format!(r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c><c r="C{r}"><f>A{r}+1</f></c></row>"#)
        })
        .collect();
    workspace.feature_edited(
        "rows.xlsx",
        &[(SHEET1, "</sheetData>", &format!("{rows}</sheetData>"))],
    )
}

/// A batch of `count` formula writes, one to column B of each of the first
/// `count` rows of [`ROWS`], each a cell the sheet does not hold.
fn batch_of(count: usize) -> Batch {
    let operations: Vec<serde_json::Value> = ROWS
        .take(count)
        .map(|r| {
            serde_json::json!({
                "op": "set",
                "target": format!("Inputs!B{r}"),
                "type": "formula",
                "value": format!("A{r}*2"),
            })
        })
        .collect();
    Batch::parse(&serde_json::Value::Array(operations).to_string())
        .expect("the test writes a batch")
}

/// The least time of three runs of `batch` over `package`, each written to a
/// new path, so that one slow run on a busy machine does not decide it.
fn best_of_three(package: &Path, batch: &Batch, out: &Path) -> Duration {
    (0..3)
        .map(|_| {
            let started = Instant::now();
            batch::run(package, batch, &Destination::Out(out.to_owned()), false)
                .expect("the batch is applied");
            started.elapsed()
        })
        .min()
        .expect("three runs")
}

#[test]
fn a_batch_four_times_the_size_takes_about_four_times_as_long() {
    let workspace = Workspace::new("batch-time");
    let package = with_rows(&workspace);
    let out = workspace.dir().join("out.xlsx");
    let small = best_of_three(&package, &batch_of(500), &out);
    let large = best_of_three(&package, &batch_of(2000), &out);
    // Linear growth makes the ratio about 4 and the square about 16; 6
    // leaves room for a noisy machine without letting the square through.
    let ratio = large.as_secs_f64() / small.as_secs_f64();
    assert!(
        ratio <= 6.0,
        "500 writes took {small:?} and 2,000 took {large:?}, {ratio:.1} times as long"
    );
}
