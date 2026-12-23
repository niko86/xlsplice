# xlsplice

A small command-line tool for surgical edits to Excel packages (`.xlsx`, `.xlsm`):
read and write cells by address or defined name, read and write custom document
properties, set the calculate-on-load flag, and report which parts of a package
differ. Every part it does not target stays byte-identical; there is no formula
engine and no whole-file re-serialisation.

```
xlsplice set --type number -- book.xlsx Inputs!A1 42
xlsplice set --type formula -- book.xlsx Inputs!D3 A1+A2
xlsplice set --type formula -- book.xlsx Inputs!D3:D502 A3+1
xlsplice props set --type date -- book.xlsx Run.At 2026-09-13
xlsplice calc --full-calc-on-load -- book.xlsx
xlsplice diff -- template.xlsx book.xlsx
```

A formula is written as the cell stores it, without a leading `=`, which is
refused; a newer function carries the `_xlfn.` prefix Excel stores it with,
which xlsplice never adds. The cell holds the formula and no value. Nothing is
recalculated here, so put a `calc` with `full_calc_on_load` in the same `apply`
batch as the formulas it writes. A formula written over a range is the formula
at its top-left cell, stored as one shared formula, so Excel moves it to each
cell and nothing is shifted here (ADR-0013). A batch `set` at a shared
formula's master that names the master's range as `group` gives the whole group
new text and keeps the group (#155); one with `promote` writes the master and
hands the group to the next member, its formula moved to that member's cell,
the one formula xlsplice shifts (ADR-0014).

`SKILL.md` is the whole of what an agent needs to drive it, and ships in every
release archive beside the binary. `xlsplice help json` and
`xlsplice help exit-codes` say the same things from the binary itself.

## Installing

### From a release

Each release carries one archive per target:

| Target                     | Archive                                              |
|----------------------------|------------------------------------------------------|
| macOS, Apple silicon       | `xlsplice-vX.Y.Z-aarch64-apple-darwin.tar.gz`        |
| Windows, x64               | `xlsplice-vX.Y.Z-x86_64-pc-windows-msvc.zip`         |
| Linux, x64                 | `xlsplice-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz`    |

Each holds the binary, `SKILL.md` and the licence. Unpack it and put the binary
somewhere on `PATH`:

```
gh release download vX.Y.Z --repo niko86/xlsplice --pattern '*aarch64-apple-darwin*'
tar xzf xlsplice-vX.Y.Z-aarch64-apple-darwin.tar.gz
install xlsplice-vX.Y.Z-aarch64-apple-darwin/xlsplice ~/.local/bin/
```

macOS quarantines a binary downloaded through a browser; one fetched with `gh`
or `curl` is not quarantined. If Gatekeeper does object, clear it with
`xattr -d com.apple.quarantine ./xlsplice`.

### From source

```
cargo install --git https://github.com/niko86/xlsplice --locked
```

The fallback when there is no archive for the platform, and the way to install
from a branch. It needs a Rust toolchain; a release archive does not.

### Cutting one

`docs/releasing.md`. The binaries are built by hand on the machines themselves
rather than on runners, because Actions minutes are limited here and a macOS
runner spends them ten times over.

## Finding the binary from a caller

A caller that shells out — the Python hydration wrapper is the one this exists
for — looks for `xlsplice` on `PATH`, and **`XLSPLICE_BIN` overrides that**:
set it to the full path of the binary to use.

```
export XLSPLICE_BIN=/opt/xlsplice/bin/xlsplice
```

It is what lets a wrapper pin a version, or run against a build out of
`target/release`, without touching `PATH` for everything else on the machine.
Unset, the wrapper resolves `xlsplice` the way any other command is resolved.

## What it guarantees

- **Any non-zero exit means nothing was written.** A write goes to a temporary
  file and is renamed, so a command that was killed leaves the package it was
  pointed at exactly as it was.
- **A write never opens a file to more people than before.** On macOS and
  Linux the package keeps its permission bits through a write, and a new file
  at `--out` takes the package's. A package only its owner could read stays
  that way.
- **A write that changes nothing writes nothing.** Re-running a hydration is
  safe and leaves the file's bytes alone.
- **`--json` is the stable interface.** The tab-separated human output is not,
  and may be laid out differently in a later version. Changes to the envelope
  are additive: ignore a field, or an `error.code`, you do not recognise.

`CONTEXT.md` carries the vocabulary and `docs/adr/` the decisions.

## Seeing it work

`scripts/demo.sh` hydrates a template start to finish with every command
shown: it reads the sheets and the input cells behind their defined names,
refuses a write over a formula, fills two cells and a date and stamps who ran
it in one batch, sets the recalculate flag, and then holds the result against
the template part by part. Nothing is written beside the package it reads —
the output goes to a temporary directory, and the path is printed for opening
in Excel.

```
scripts/demo.sh                      # the fixture committed here
scripts/demo.sh ~/templates/a.xlsm   # or a template of your own
```

## Testing

`cargo test` runs everywhere and needs nothing: the suites work over four
small fixtures committed to `tests/fixtures/`, and hold every write to the
byte-level guarantee with a comparator that reads both containers itself.

Two suites want more than a checkout, and both are off unless they are asked
for.

**The corpus.** Point `XLSPLICE_CORPUS` at a directory of real templates and
the same fixed operation set runs over every `.xlsx` and `.xlsm` under it. The
templates are vendor material: they are read, never written, and never enter
this repository. Each package is put through what it can take — a template
whose sheets start empty takes a row but no write over a cell — and the run
says how many cases each answered. Absent the variable, those cases skip and
the rest of the suite is unaffected.

```
XLSPLICE_CORPUS=~/templates cargo test --test corpus
```

**The oracle.** A real Excel, asked whether a package opens clean or demands a
repair. It drives the application through the screen, so it is ignored by
default and asked for by name, one case at a time:

```
scripts/oracle.sh                    # over the fixtures
scripts/oracle.sh ~/templates        # and over a corpus
```

The script is the way to run it. It exports what the suite reads — a variable
typed on a line of its own sets a shell variable the child process never sees,
which silently turns `require` off and makes a suite of skips look like a suite
of verdicts — checks the screen can be read before Excel is launched, and
passes `--nocapture` so the counts the suite prints are visible. Underneath it
is `cargo test --test oracle -- --ignored --test-threads=1`.

On a machine with no Excel each case skips and says why;
`OFFICE_ORACLE=require`, which the script exports, turns that skip into a
failure, for the machine the oracle is meant to run on. A case putting many
packages in front of Excel says how many of them Excel answered about, because
a skip is not a pass and a green run on its own does not tell you which it
was. The verdict is read off the screen, so it needs
Accessibility permission for the terminal the tests are started from — without
it every case skips saying so — and `OFFICE_ORACLE_TRACE=1` prints what Excel
was seen to do. The oracle itself is the
[`office-oracle`](https://github.com/niko86/office-oracle) crate, a dev-dependency
pinned by `rev`; its ADR-0001, once ADR-0006 here, says how it drives Excel.

## The formula cases

`formulas` decides when two cells hold the same formula. What it decides is
published as a list of formula cases in
[`tests/formula-cases.json`](tests/formula-cases.json), so that another tool
that groups formula cells can hold itself to the same answers. This
repository's own suite runs from that file and nothing else: a case added to
it is run with no change to any code.

```json
{
  "version": 1,
  "cases": [
    {
      "name": "a shared formula beside a plain copy of it",
      "why": "Excel's R1C1 form is RC[-1]+1 in the master B1, its child B2 and the plain C1: how a formula is stored is no part of what it is.",
      "needs_roles": true,
      "cells": [
        {"at": "B1", "formula": "A1+1", "role": "shared_master", "group": 0, "range": "B1:B2"},
        {"at": "C1", "formula": "B1+1"},
        {"at": "B2", "role": "shared_child", "group": 0}
      ],
      "distinct": [["B1", "C1", "B2"]]
    }
  ]
}
```

A case is one sheet.

- `name` says what the case holds, and no two cases share one.
- `why` says where the expected answer comes from. For most cases that is
  the R1C1 form of each cell in Excel's notation. A few say instead that the
  answer is xlsplice's choice, because the text in question is not one Excel
  is known to store: a reference or a function name in lower case, or a
  space before an operator.
- `cells` are the sheet's formula cells in the order the sheet holds them,
  row by row and left to right, so a reader never has to sort. `at` is the
  cell and `formula` its A1 text as the package stores it, without a leading
  `=`.
- `role` is how the package stores the formula, where that is not as a plain
  one. A `shared_master` carries the `group` and `range` of a shared formula;
  a `shared_child` carries its `group` and no `formula`, because it takes its
  master's; an `array` carries the `ref` its result fills.
- `needs_roles` is `true` on a case holding any role. A tool that works from
  each cell's text alone skips those cases, because a child has no text to
  work from.
- `distinct` holds the distinct formulas expected: each is the list of every
  cell holding one formula, the first cell first, and the lists come in the
  order each formula is first met. The R1C1 form itself is not in the file,
  so a tool that tells formulas apart some other way can still be held to it.

`version` rises only when a field changes what it means. A case added, or a
`why` reworded, leaves it alone, so a copy of the file taken at a release can
tell a new case from a changed format. Nothing more is promised: there is no
schema file and no separate crate.

Each case's grouping, and every R1C1 form a `why` gives, was read off Excel
for Mac 16.118 on 2026-12-19 by the oracle case
`excel_groups_every_formula_case_as_the_file_says` (#142). That case asks Excel
for each cell's `FormulaR1C1`. Each case is built in a package that holds the
sheets, defined names, table and other workbooks its formulas name.

Three cases are xlsplice's choice and not Excel's display, as their `why` says.
Excel's forms for them are recorded, not held to the file. Excel read `a1` as
`A1` and kept the space in `A2 +1`, as the file does. It gave `sum` in upper
case, so `SUM(A1)` and `sum(A2)` are one formula to Excel and two here. What a
`why` says Excel does when a formula is typed comes from knowledge of Excel,
not from a recorded run.

The grouping of the case "a relative external reference copied down" was read
off Excel in the same #142 run, like the others: Excel gave `[1]Sheet1!A1` in
B1 and `[1]Sheet1!A2` in B2 one form. That run read it before the case joined
the file, in #151, which made `formulas` give them one formula too.

The file holds no formula xlsplice cannot give an R1C1 form, such as one
whose string never closes, and no data table. How `formulas` answers for
those is this tool's own business and is tested beside the suite.

## Origin

Grilled out of the findings of an OfficeCLI trial on 2026-09-10 (upstream bugs
iOfficeAI/OfficeCLI #389, #390, #391) and the zip-level hydration layer of a
private reference implementation.
