---
name: xlsplice
description: Read and write cells, custom document properties and the calculate-on-load flag in Excel packages (.xlsx, .xlsm) without re-serialising them. Use when filling in a template, stamping a package, or checking which parts a write touched.
---

# xlsplice

A command-line tool for surgical edits to Excel packages. Every part it is not
pointed at comes out byte-identical, so a template's formatting, formulas,
charts and VBA survive a write untouched. There is no formula engine: a
formula's cached value is what the package holds until Excel recalculates.

Every example below is written with `--` before the operands, because a
defined name may contain characters a shell or a parser would take for
something else, and a package path may start with `-`.

## The two output shapes

Without `--json`, a verb writes tab-separated rows to stdout, one per thing it
answered about, with no header. With `--json`, it writes exactly one JSON
document and nothing else. **`--json` is the stable interface**; the rows are
not, and may be laid out differently in a later version.

```
xlsplice help json
xlsplice help exit-codes
xlsplice version --json
```

## Naming a cell

A target is a cell address or a defined name:

- `Inputs!A1` — a cell on the sheet called `Inputs`. The sheet name is matched
  without regard to case; it comes back in the package's own spelling.
- `MergedInput` — a workbook-scoped defined name.
- `Notes!LocalNote` — a defined name scoped to one sheet.

A defined name resolves to its **anchor**: the top-left cell of the first area
it refers to. A name that refers to no cell is not found.

## Reading

```
xlsplice sheets -- book.xlsx
xlsplice names -- book.xlsx
xlsplice get -- book.xlsx Inputs!A1 MergedInput
xlsplice cells -- book.xlsx Inputs
xlsplice cells --formulas --ranges A1:Z50,AB3 -- book.xlsx Inputs
xlsplice cells --formulas --r1c1 -- book.xlsx Inputs
xlsplice merged -- book.xlsx Inputs
xlsplice validations -- book.xlsx Inputs
xlsplice formulas -- book.xlsx Inputs
xlsplice props get -- book.xlsx
xlsplice calc -- book.xlsx
xlsplice diff -- book.xlsx other.xlsx
```

`sheets` lists every sheet in workbook order, with its `state`, which is
`visible`, `hidden` or `veryHidden`, and its `kind`, which is `worksheet`,
`chartsheet`, `dialogsheet` or `macrosheet`. Under `--json` each sheet is
`{"name", "state", "kind"}`; without it each is one row: the name, the state
and the kind. Only a worksheet's cells are read or written: every verb that
reaches a cell refuses a sheet of any other kind, with exit 4 `refused`.

`get` reads cells by name: one row per target, in the order given. A cell
the sheet does not hold reads as `empty` rather than as a failure. A target
is one cell; `get` refuses a range.

Every cell `get` or `cells` reads carries `locked` and `hidden`, from the
format its `style` names: `locked` is whether the cell can be edited once its
sheet is protected, and `hidden` whether its formula is shown there. A
template's input cells are the ones with `"locked": false`. A format saying
nothing about protection gives `true` and `false`, as does a package with no
styles part. A cell the sheet does not hold answers for the format it would
show under, its row's or its column's, though its `style` is `null`. Without
`--json` the two are the last two fields of a row, after the formula's.

`cells` reads by sheet: every **occupied** cell of each sheet named, meaning
every cell holding a value or a formula, in the order the sheet holds them.
A cell carrying only formatting is left out. Under `--json` each sheet is one
block, `{"sheet", "extent", "protected", "cells"}`, and each cell carries the
fields `get` gives it apart from `target` and `name`. `extent` is the smallest
range covering those cells, such as `A1:AF44`, or `null` for a sheet holding
none. `protected` is whether the sheet is protected, so that its locked cells
cannot be edited; it has no field in a row, as `extent` has none.
Use `cells` to scan a sheet whose layout you do not know.

Three flags narrow what `cells` reports, and only ever drop cells.
`--formulas` keeps the cells holding a formula, of any role. `--strings`
keeps the cells whose `type` is `s`, `inlineStr` or `str`; `str` is a
formula's string result, so this keeps those formula cells too. Given both, a
cell matching either is kept. `--ranges A1:Z50,AB3` keeps only the cells
inside one of the areas, written in A1 form with no sheet name, comma-separated
or with the flag repeated; the areas apply to every sheet named, on top of the
other two. A cell the sheet does not hold is never a row, even inside a range:
use `get` to ask about cells that may be empty. `extent` and `protected` are
still the whole sheet's under any filter. A malformed area exits 2 `usage`
before the package is opened.

`--r1c1`, on `get` and on `cells`, adds each formula's **R1C1 form** beside
its `text`, as `r1c1`: every reference spelled relative to the cell holding
it, as Excel shows it in R1C1 mode, so `$A2*B$1` at C2 is `RC1*R1C[-1]`, and
so is every copy of it filled down. A shared formula's child, whose `text` is
`""`, has its master's form, whether or not the master was read or kept.
Strings, names, functions, sheet prefixes, structured references and another
workbook's index are left as written, and a reference after the index moves
with its cell, as Excel's form has it: `[1]Sheet1!A1` at B1 is
`[1]Sheet1!RC[-1]`. A formula whose text cannot be read through, a data
table, or a child met before its master has `"r1c1": null`, and the read goes
on. Without `--json` the form is one
more field, the last of a row, empty where there is none. Without the flag
there is no `r1c1` key and no such field.

`merged` reads the merged areas of each sheet named, as the sheet declares
them. A merged area's value is held in its top-left cell and the other cells
it covers hold nothing, so read it before stepping along a row or down a
column of values. Under `--json` each sheet is one block, `{"sheet",
"areas"}`, and each area is `{"area", "anchor"}`, in the order the sheet
declares them: `area` is an A1 range such as `B2:C3`, in upper case and
without `$`, and `anchor` is its top-left cell as an address `get` accepts,
such as `Inputs!B2`. A sheet with none has `"areas": []`. Without `--json`
each area is one row: the sheet, the area and the anchor.

`validations` reads the data validations of each sheet named: what each input
cell accepts, such as a list's choices or a number's bounds. Read it before
writing to a cell you do not know. Under `--json` each sheet is one block,
`{"sheet", "validations"}`, and each validation is `{"type", "operator",
"formula1", "formula2", "ranges", "allow_blank", "source"}`, every fact as
the sheet spells it. `type` is `list`, `whole`, `decimal`, `date`, `time`,
`textLength`, `custom`, or `none` where the sheet spells none. `operator`,
`formula1` and `formula2` are `null` where the sheet has none; a list's
`formula1` is its choices, such as `"\"yes,no\""`, or the range they come
from, such as `"Lists!$A$1:$A$9"`, and is not worked out into values.
`ranges` is a list of the areas covered, as spelled, such as `["B2",
"D4:D9"]`. `allow_blank` is false where the sheet says nothing. `source` is
`plain`, or `x14` for the form Excel 2010 writes, which is where a list drawn
from another sheet goes; the plain ones come first, each form in the order
the sheet declares it. A sheet with none has `"validations": []`. Without
`--json` each validation is one row: the sheet, then the seven fields in that
order, with the ranges joined by a space and a `null` left empty.

`formulas` reads the **distinct formulas** of each sheet named: one per
**R1C1 form**, with the first cell holding it and how many cells do, so a
column filled down a million rows is one. Use it to learn what a sheet
calculates without reading every cell. Under `--json` each sheet is one
block, `{"sheet", "formulas"}`, and each distinct formula is `{"r1c1",
"text", "first", "count"}`, in the order each form is first met in the
sheet. `r1c1` is the form, spelled as `--r1c1` spells it, so `=A1` in B1 and
`=A2` in B2 are one formula with `"count": 2`. `text` is the A1 text at
`first`, without the `=`; a shared formula's child is counted with its
master and takes its master's text. `first` is an address `get` accepts,
such as `Inputs!B1`. `count` is how many cells hold the formula, array and
data-table formulas included, and the counts of a sheet add up to the cells
`cells --formulas` reports. A formula with no R1C1 form (text that cannot be
read through, a data table, a child met before its master) is one of its
own, told apart by its text, with `"r1c1": null`. A sheet with none has
`"formulas": []`. Without `--json` each distinct formula is one row: the
sheet, the form (empty where there is none), the text, the first cell and
the count.

`diff` compares two packages part by part and exits 0 whether or not they
differ; `--exit-code` makes a difference exit 1, as diff(1) does.

## Writing

```
xlsplice set --type number -- book.xlsx Inputs!A1 42
xlsplice set --type text -- book.xlsx Inputs!A2 hello
xlsplice set --type bool -- book.xlsx Inputs!A3 true
xlsplice set --type date -- book.xlsx Inputs!A4 2026-09-13
xlsplice set --type auto --csv values.csv -- book.xlsx Inputs!B2
xlsplice set --type formula -- book.xlsx Inputs!D3 A1+A2
xlsplice set --type formula -- book.xlsx Inputs!D3:D502 A3+1
xlsplice clear -- book.xlsx Inputs!A1
xlsplice clear -- book.xlsx Inputs!B2:D9
xlsplice props set --type text -- book.xlsx Stamp.Text hydrated
xlsplice props unset -- book.xlsx Stamp.Flag
xlsplice calc --full-calc-on-load -- book.xlsx
xlsplice strings blank -- book.xlsx
```

Every writing verb takes:

- `--out PATH` — write the result there and leave the package alone. On
  macOS and Linux a new file there takes the package's permission bits, and a
  file already there keeps its own.
- `--dry-run` — do everything, write nothing, and report what would have
  changed.

A write to a cell the sheet does not hold puts the cell in, and the row it
sits in with it. A write to a cell holding a formula is refused unless
`--replace-formula` says otherwise; a shared formula's master is refused even
then while another cell carries its group, because overwriting it orphans that
cell, unless a batch asks it to promote another member (below). A master whose
group no other cell carries is replaced as any formula is.

`set --type formula` writes a formula into one cell. The value is the formula
as the cell stores it, without a leading `=`: text beginning with `=` is
refused, so one formula has one spelling, and so is empty text and text with a
string, a quoted sheet name or a square bracket left open. A newer function is
given with the `_xlfn.` prefix Excel stores it with, `_xlfn.XLOOKUP(...)` and
not `XLOOKUP(...)`; xlsplice never adds it, and checks nothing else about the
formula, because there is no formula engine: a parenthesis left open, a
trailing operator or an unknown function is written as given. The cell holds
the formula and no value, so `get` reads `raw` and `value` as null until Excel
calculates it, and it keeps its style. It lands where a value lands, under the
same rules about a formula already there. A replaced formula's calc chain entry
goes with it, and the written formula is given none. Nothing is set on the
workbook: put a `calc` with `full_calc_on_load` in the same batch so that Excel
works the workbook out when it next opens it. A block and `props set` refuse
the type.

A formula is also written over a range: a `Sheet!D3:D502` target on the
command line, or `"range"` in place of `"target"` in a batch, with type
`formula` alone. The text is the formula at the range's top-left cell, held to
the same checks. A range of more than one cell is stored as one shared
formula: the top-left cell is its master, carrying the text and the range, and
every other cell takes the master's formula moved to its place, as Excel moves
a formula, so nothing is shifted here and `formulas` lists the range as one
distinct formula counted over every cell. Its group is one above the highest
the sheet holds. A range of one cell is a plain formula. It lands where a block
lands: a cell holding a value is written over, a formula needs
`--replace-formula`, a shared or array formula goes only whole and a cut is
refused, and a spill cell, part of a merged area and a table's header row are
refused. A cell or row the sheet does not hold is put in. The report gives the
range where a cell would go and counts `cells` written and `formulas`
replaced, as a range clear's does. Values over a range are a block's to write.

A batch `set` of type `formula` at a shared formula's master gives its whole
group new text and keeps the group: name the master as `"target"`, the range
it carries as `"group"`, exactly as `cells` or `formulas` report it, and pass
`"replace_formula": true`. The master's formula text becomes the text given,
its group and range stay, and every child keeps its formula, so Excel moves the
new text to each child's place, as it does for any shared formula. Every
member, the cells carrying the group, loses its cached value and its calc
chain entry. A cell inside the range that carries no group, or another, is
left as it is, and another operation may write or clear it with a cell of its
own. Refused: `group` on a cell that is no master, a `group` other than the
master's range, `group` with `range`, a group with a member outside its range,
another operation naming a member, and a range clear, block or formula over a
range reaching into the group's range at all. The report gives the group's
range and counts `cells` and `formulas` as the members changed, master
included. Without `group`, a write to a master is refused as before, unless
it promotes.

A batch `set` of one cell at a shared formula's master with `"promote": true`
and `"replace_formula": true` writes the master as any cell is written and
hands its group on: the first member, in the sheet's order, that no operation
of the batch names becomes the master, carrying the old master's formula moved
to its own cell, as Excel moves a formula, under the group's `si`, with the box
of the members no operation names as its range. It keeps its cached value and
its calc chain entry; the target loses both. A group left with one member
makes it a plain formula; with none left, because no other cell carries the
group or every other member is written by the batch, the write is a formula
replace. It is refused, and writes nothing, where the formula holds a sheet
prefix, another workbook's index, a structured reference, a union, a
cell-shaped name before a space and a bracket, or a reference the move would
take off the sheet; at a cell that is no master; and with `range`, `csv` or
`group`. Every entry of a
report holding a promotion carries `promoted`: `{"cell": "E3", "range":
"E3:E5"}`, `range` null where the member became a plain formula, both null
where nothing was promoted, and `null` on the other entries.

`clear` also takes a range by address, `Sheet!B2:D9`: the clear of every cell
in it. A cell the sheet does not hold is not put in, and no row is put in or
taken out. Without `--replace-formula` a range holding any formula is refused
whole, naming the first; with it, each cell is cleared as it would be on its
own, and a shared formula's master goes too where every cell carrying its
`group` is inside the range, as does an array formula or data table whose whole
`ref` is. A range taking a master or an array's top-left cell and not every
cell of its formula is a cut, refused with exit 4 naming the formula and the
cells left outside; so is a range taking an array's spill cells without its
top-left cell. A defined name still
resolves to its anchor, even one that refers to a rectangle. The report gives
the range where a cell would go, top-left first, and counts `cells` emptied and
`formulas` taken out; every operation in a report holding a range clear carries
the two, null where it is not one.

`set --csv PATH` in place of a value writes a block: the CSV file's values, a
row of it to a row of the sheet and a field to a cell, into the range whose
top-left cell is the target. The file is comma-separated UTF-8 with no header
row, a quoted field may hold commas, quotes and line breaks, and a short row is
read as padded with empty fields. Each field is the `set` of its cell under
`--type`, or under `--type auto`, for a block alone, a number where it reads as
one and text otherwise; an empty field is the `clear` of its cell. A cell the
block gives a value that the sheet does not hold is put in, and its row with it,
as a single `set` puts one in. A block over a formula is held to the rules a
range clear is. A block covering only part of a merged area, or any cell of a
table's header row, is refused; one over a whole merged area, or over a table's
body, is written. A block sets nothing on the workbook: put a `calc
--full-calc-on-load` in the same batch for that. The report gives the range
where a cell would go, and counts `cells` changed, `written` with a value,
`cleared` by an empty field, `inserted` and `formulas` replaced.

A shared formula holds the cells that carry its group, which `get` reports as
`group`. The master's `range` is advisory and is reported as stored: it may name
cells that are in no group, both in templates Excel wrote and after a licensed
write over a child. Read `group` to know what a shared formula holds, never
`range`.

A write of the value already there changes nothing, reports `"changed": false`
and leaves the file untouched, so re-running a hydration is safe.

A clear, or a set over a cell holding a shared string, leaves the string in
the package's string table, still readable by anyone who opens it. `strings
blank` empties every shared string no cell refers to, in place, so no other
string moves and no sheet is written; its entry reports `strings`, how many it
emptied. It blanks shared strings and nothing else: formulas' cached values,
comments and document properties keep whatever text they hold.

Set the calculate-on-load flag after a hydration. The cached values a package
carries are the ones Excel last worked out, and nothing here recalculates
them.

## A batch

`apply` runs a list of operations over one package, all of them or none. It is
validated whole before a byte is written, so a failure anywhere leaves the
package as it was.

```
xlsplice apply --json -- book.xlsx batch.json
```

`batch.json` is a JSON array. Every value is given as text under the type that
says how to read it, so the batch carries what you wrote rather than what JSON
made of it:

```json
[
  {"op": "set", "target": "Inputs!A1", "type": "number", "value": "42"},
  {"op": "set", "target": "Inputs!A2", "type": "text", "value": "hello"},
  {"op": "set", "target": "Inputs!B2", "type": "auto", "csv": "values.csv"},
  {"op": "set", "target": "Inputs!D3", "type": "formula", "value": "SUM(A1:A2)"},
  {"op": "set", "range": "Inputs!E3:E502", "type": "formula", "value": "A3*2"},
  {"op": "clear", "target": "Inputs!A3"},
  {"op": "clear", "range": "Inputs!C1:D9"},
  {"op": "props.set", "name": "Run.At", "type": "date", "value": "2026-09-13"},
  {"op": "props.unset", "name": "Draft"},
  {"op": "calc", "full_calc_on_load": true},
  {"op": "strings.blank"}
]
```

A `set` or a `clear` also takes `"replace_formula": true`. A `strings.blank`
blanks what the package holds unused once the rest of the batch is done, so a
batch that clears cells and blanks leaves none of their strings behind.

Pass `-` instead of a path to read the batch from stdin.

A batch is a set of edits over the package as it was read, not a sequence over
a document that changes under it. One cell cannot be named twice, and neither
can one document property: the batch is refused whole rather than one write
silently winning. A cell inside a range being cleared, or a block being
written, counts as named.

## Exit codes

| Exit | `error.code` | Meaning                                            |
|------|--------------|----------------------------------------------------|
| 0    | —            | Success.                                           |
| 1    | `internal`   | An unexpected failure, including a caught panic.   |
| 2    | `usage`      | The command line or the batch was wrong.           |
| 3    | `not_found`  | A sheet, name, cell, property or part was not found. |
| 4    | `refused`    | A guard said no; some are licensed by a flag.      |
| 5    | `unreadable` | Not a package, or the package cannot be read.      |

Any non-zero code guarantees no package was written. `diff --exit-code` exits
1 for a difference, which is not a failure. Codes may be added, never removed
or renumbered: treat one you do not recognise as a failure and read
`error.message`.

## The envelope

```json
{"ok":true,"schema_version":1,"cells":[{"target":"Inputs!A1","value":42, "...": null}]}
{"ok":false,"schema_version":1,"error":{"code":"not_found","message":"..."}}
```

Read `ok`, not the presence of a field. Changes are additive: ignore a field
or an `error.code` you do not recognise, and do not depend on field order. A
field that does not apply is `null` rather than absent; `cells` and `formulas`
are there only in a report holding a range clear or a block, `written`,
`cleared` and `inserted` only in one holding a block, and `strings` only in one
holding a `strings.blank`, `null` on its other entries.
