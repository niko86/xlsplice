# xlsplice

A command-line tool for surgical edits to Excel packages. It exists because whole-package re-serialisation produced files that Excel demanded to repair; this tool changes only what it is told to and copies everything else byte for byte.

## Language

### Package

**Package**:
One `.xlsx` or `.xlsm` file: a zip container of parts. The container is what
makes it one, so a package a test holds as bytes, with no file under it, is a
package too.
_Avoid_: workbook, file, document

**Part**:
One zip entry in a package, identified by its path, such as `xl/worksheets/sheet1.xml`.
_Avoid_: entry, member, component

**Splice**:
An edit that replaces the bytes of named nodes inside one part and leaves every other byte of that part unchanged.
_Avoid_: patch, update, rewrite

**Part edit**:
One thing to be done to one part, named by its path: a _splice_ of its bytes,
a _sweep_ of its cells, the creation of a part the package does not hold, or
the removal of one it does. A splice is one species of part edit, so the two
are not synonyms: an _operation_ answers with part edits, and what a batch
applies is the edits on each part merged. Said in full wherever an
_operation_ is also in play, because an operation is not an edit.
_Avoid_: change, patch, mutation

**Sweep**:
A _part edit_ that names cells rather than bytes: one rule applied to every
cell of a _range_ as the part streams past, each cell's new text worked out
from the cell itself and, for a _block_, the field bound for it; or to every
_calc chain_ entry naming a cell whose
formula a write took out. Held once for the range, however many cells it
covers, where splices are held one per place they land.
_Avoid_: bulk splice, pattern edit, fill

**Target**:
What a command is pointed at. On the command line, one operand naming a cell,
by address or by defined name, or, for a clear, a _range_ by address. Inside the tool, the parts and nodes a command
names for change; everything outside the target is untouched.
_Avoid_: scope, selection

**Relationship**:
What one part says another is to it, declared by id in the `_rels` part beside
the part that names it. A sheet's worksheet part is reached this way, and so
is the shared string table. Nothing but a relationship says which worksheet
part belongs to which sheet.
_Avoid_: link, pointer

**Envelope**:
Everything in a worksheet part outside `<sheetData>`. Say _worksheet envelope_
wherever the JSON envelope is also in play.
_Avoid_: header, wrapper

**Declaration**:
What a package says about a part besides holding it: its content type in
`[Content_Types].xml`, and the _relationship_ that reaches it. A part is
created and removed with both of them, because a package naming a part it does
not hold is what Excel offers to repair.
_Avoid_: registration, manifest entry

**Calc chain**:
The order Excel last calculated a workbook's formulas in, cached in
`xl/calcChain.xml`, one entry per formula cell. An entry names its sheet by
the number the workbook gives it, and one that names none is on the sheet the
entry before it named. Nothing depends on the chain being right, but an entry
for a cell that no longer holds a formula is one Excel repairs the package
for (see `src/calc_chain.rs`), so a formula replaced takes its entry with it. A formula xlsplice wrote has no entry until
Excel next saves the workbook, and a package with no calc chain is given none.
_Avoid_: dependency graph, formula cache

**Full calc on load**:
Excel's standing instruction to work every formula out again on the way in
rather than trusting the _cached values_, carried as `fullCalcOnLoad` on the
workbook's calculation element. Set after a write whose consequences the
_calc chain_ and the caches no longer describe. Off is the absence of the
attribute, which is how Excel spells a workbook that does not ask for it.
_Avoid_: recalc flag, dirty flag

### Cells

**Address**:
A `Sheet!A1` reference to one cell.
_Avoid_: ref, coordinate, location

**Range**:
A rectangle of cells on one sheet named by two corners, `Sheet!D10:CI1000000`:
what a clear can be pointed at instead of one cell, what a _block_ is
written into, and what one formula can be written over. Only an address names one for a write; a defined name that
refers to a rectangle still resolves to its _anchor_. Not the range a _shared
formula_'s master carries, which is advisory.
_Avoid_: area, selection

**Defined name**:
A workbook- or sheet-scoped name declared in the workbook part that refers to a cell or range.
_Avoid_: named range, label

**Cached value**:
The last result Excel stored in a formula cell.
_Avoid_: result, computed value, saved value, stored value

**Anchor**:
The top-left cell of an area, the one cell the area comes down to. For a
defined name, that of the first area it refers to: the cell the name resolves
to. For a _merged area_, the cell holding what the area shows. For an
_array formula_, the cell carrying the formula.
_Avoid_: first cell, origin

**Scope**:
Where a defined name can be seen from: the whole workbook, or one sheet.
Nothing to do with a command's _target_.
_Avoid_: level, visibility

**Sheet state**:
Whether a sheet's tab is shown: `visible`, `hidden` or `veryHidden`, spelled
as the package spells them. What is meant by a sheet's visibility.
_Avoid_: hidden flag, tab state

**Sheet kind**:
What a sheet is, as the relationship reaching its part says: `worksheet`,
`chartsheet`, `dialogsheet` or `macrosheet`. Only a worksheet's cells are
read; a sheet whose relationship names no other kind is a worksheet.
_Avoid_: sheet type

**Stored type**:
How a cell's value is stored, spelled as the cell's `t` attribute spells it:
`n`, `s`, `str`, `inlineStr`, `b`, `e` or `d`. A cell that is absent, or
present and holding no value, is `empty`.
_Avoid_: data type, cell type

**Shared string**:
Text a cell holds as an index into the package's one string table rather than
in the cell. An _inline string_ is the same text held in the cell itself. The
rich-text runs of either are one string, and phonetic text is no part of it.
_Avoid_: sst entry, interned string

**Unused string**:
A _shared string_ no cell refers to. Excel leaves none, because it rebuilds
the table on every save; a writer that clears or overwrites a cell holding
one leaves its string behind, still readable by anyone who opens the table.
_Avoid_: orphan string, dead string, stale string

**Shared formula**:
One formula filled across a range. Its _master_ carries the formula text and
the range; each _child_ carries only the _group_ the two have in common, and
takes its formula from the master. A master is never overwritten while a
child is left without a _promotion_, because that orphans the child: else it
goes only with its whole group, in a clear of a _range_ that is no _cut_. A
_group write_ gives the master new text without overwriting it. The _group_ is what puts a cell in a shared formula; the
range is advisory, and covers cells that are in no group at all in templates
Excel wrote (see `docs/research/2026-09-16-the-shared-formula-range-in-the-corpus.md`).
A formula written over a _range_ of more than one cell is stored as one, under
a group one above the highest its sheet holds (ADR-0013).
_Avoid_: filled formula, formula group

**Member**:
A cell of a _shared formula_: its master, or a child carrying its _group_.
The group is what makes a member and nothing else, so a cell inside the
master's range that carries no group, or another, is no member.
_Avoid_: group cell, sibling

**Promotion**:
The first _member_ left, in part order, becoming its _shared formula_'s
master when the master leaves the group, so that the members left keep the
formula they had. It carries the old master's formula moved from the old
master's cell to its own, and as its range the box of the members left: the
least rectangle holding every member no operation of the batch names
(ADR-0014).
_Avoid_: split, unshare, detach, re-mastering

**Group write**:
A formula written at a _shared formula_'s master that names the master's range
as its group, giving every _member_ the new text and keeping the group: the
master's text changes, every child keeps its formula, and every member loses
its _cached value_ and its _calc chain_ entry. A cell of the range that is no
member is left as it is (#155).
_Avoid_: group rewrite, refill, regroup

**Cut**:
A _range_ that takes a formula's master but not every cell the formula holds:
a _shared formula_'s master with a member of its group outside, or an array
formula's or data table's top-left cell with part of its `ref` outside. A
clear refuses a cut, because what is left would take its formula from nothing.
A range taking children whose master is outside it is no cut: each child
could be cleared on its own. A range taking _spill cells_ whose anchor is
outside it is no cut either, and is refused all the same, because no write
may land on a spill cell.
_Avoid_: split, partial group

**Array formula**:
One formula whose result fills a rectangle, its `ref`. The _anchor_ carries the
formula; every other cell of the `ref` is a _spill cell_, holding only a
_cached value_ of it, and carries no formula at all. A _dynamic array_, the
kind Excel 365 lets spill, is one, flagged by cell metadata; every array
formula in the corpus is one. A data table is held the same way. Changed only
whole: an anchor whose `ref` is more than itself goes only with the whole
`ref`, and no write lands on a spill cell. One whose `ref` is its own cell is
an ordinary formula.
_Avoid_: CSE formula, spill range, array range

**Spill cell**:
A cell of an _array formula_'s `ref` other than its _anchor_: it shows part of
the formula's result and holds nothing of its own.
_Avoid_: ghost cell, spilled cell, array member

**Style index**:
The number on a cell pointing into the package's formats. A cell declaring
none carries index 0, the default format.
_Avoid_: format id, xf

**Occupied cell**:
A cell holding a value or a formula. A cell element carrying nothing but a
_style index_ is not occupied, and a formula Excel never calculated is,
though its _stored type_ is `empty`.
_Avoid_: used cell, non-empty cell, populated cell

**Extent**:
The smallest rectangle covering every _occupied cell_ of a sheet; a sheet
with none has no extent. Not the `<dimension>` the _envelope_ declares, which
is advisory, and not Excel's used range, which counts formatted cells too.
_Avoid_: used range, dimension, bounds

**Merged area**:
A rectangle of cells Excel shows as one, declared in the worksheet
_envelope_. What the area shows is held in its top-left cell, and the cells
under the rest of it hold nothing a user sees. Not the "merged" said of
_part edits_, which is the ordinary word for several becoming one.
_Avoid_: merged cell, merged range, merge

**R1C1 form**:
A formula spelled with each reference relative to the cell holding it, as
Excel's R1C1 notation spells it: `R[-1]C[2]` for a relative reference, `R3C2`
for an absolute one. Every cell of a _shared formula_ has the same R1C1 form;
that sameness is what a fill-down is. The A1 text a cell carries is not its
R1C1 form, and two cells with different A1 text can share one.
_Avoid_: relative formula, normalised formula

**Distinct formula**:
One _R1C1 form_ as it occurs on one sheet: the first cell holding it, in part
order, and how many cells do. What `formulas` answers with, so a sheet filled
down a million rows answers with a handful.
_Avoid_: unique formula, formula pattern, template formula

**Role**:
How a cell stores its formula: plain, a _shared formula_'s master or child, an
_array formula_, or a data table. No part of what makes a formula _distinct_.
_Avoid_: formula type, formula kind

**Formula case**:
A small sheet of formula cells with the _distinct formulas_ expected of it,
published so another tool can hold its own grouping to the same answers. Not
a fixture, which is a package Excel saved.
_Avoid_: fixture

### Writing

**Operation**:
One thing a command does to a package: writing a cell or a _block_, clearing
one cell or a _range_ of them, setting a
property, setting the calculate-on-load flag. Named by what it does, not by the
verb that carried it.
_Avoid_: action, change, edit

**Cell write**:
An _operation_ that writes cells, a `set` or a `clear`, read into which of the
six it is: a write or clear of one cell, a _promotion_, a _range_ clear, a
_block_, a formula over a range, or a _group write_. It is read before any
_part_ is, and one place reads it, so nothing after that asks an operation which
fields it was given.
_Avoid_: write request, command

**Batch**:
The list of operations one invocation asks of one package, validated whole
before anything is spliced and applied whole afterwards. A command line builds
a batch of one.
_Avoid_: transaction, job, plan

**Settlement**:
An answer a batch gives once for a part, where no operation can give it: whether
an emptied calc chain still belongs in the package, how many properties are
being added and which identifiers they take, what goes into one row or one
sheet data, so that each is put in or opened once however many operations put
something into it. Settled over one snapshot, after the operations' edits are
merged and before anything is written.
_Avoid_: pass, phase, fixup

**Report**:
What came of a batch: a result per operation with whether it changed anything,
the parts changed, added and removed, where the result went, and whether it was
a dry run.
_Avoid_: summary, result, log

**Write type**:
What a write says the text it is given is to become in the cell: `number`,
`text`, `bool` or `date`; for a _block_ alone, `auto`, which is a `number`
where the text reads as one and `text` otherwise, and never a `bool` or a
`date`; and `formula`, for one cell or written over a _range_ but never in a
block, which stores the text, given without a leading `=`, as the cell's
formula, with no value and no declared type. Not a _stored type_, which is how
the cell then spells it: a write type of `text` is stored as `inlineStr`, and
one of `number` declares no type at all. A `date` is a `number` too, under
whatever format the cell already carries.
_Avoid_: value type, data type

**Block**:
A rectangle of values read from a CSV file, one per field, written by one
_operation_ into the _range_ whose top-left cell the write names. Each field is
the single-cell write of its cell under the block's _write type_, and an empty
field, quoted or not, is the single-cell clear of its cell, so the block says
what its whole range holds afterwards. A block over a formula is held to the
rules a range clear is, and one covering only part of a _merged area_, or any
cell of a _table_'s header row, is refused. Not the range itself, which is
cells where a block is values.
_Avoid_: fill, paste, grid, table

**Table**:
A rectangle of a sheet Excel treats as a table, declared in a table part of its
own that the worksheet part relates to. Its `ref` covers its header row, which
names its columns, then its body, then any totals row; the header is one row
unless the table part says how many, and 0 is none. Not the shared string
table, and not a data table, which is a kind of formula.
_Avoid_: list object, structured range

**Date system**:
Which day a workbook counts its date _serials_ from, declared by `date1904` in
the workbook part: the 1900 system, where serial 1 is 1900-01-01, or the 1904
system, where serial 0 is 1904-01-01. The two are 1462 days apart. The 1900
system counts a 29th of February 1900 that never happened, kept for
compatibility with Lotus 1-2-3, so no serial below 61 names the day a calendar
would.
_Avoid_: epoch, base date

**Serial**:
The number a workbook stores a date as, whole days from the day its _date
system_ counts from, with a time of day as the fraction after the point.
_Avoid_: date value, timestamp

**Custom property**:
One of the named, typed values a package carries about itself, in
`docProps/custom.xml`, beside the author and title Excel fills in. A property
carries a name, matched exactly, and one child element naming its _variant
type_ and holding the value. Every property also carries an identifier, unique
within the part and counting from 2; one replaced keeps the identifier it had.
_Avoid_: metadata, tag, attribute

**Variant type**:
What a _custom property_ says its value is, spelled as the package spells it:
`lpwstr` for text, `i4` for a whole number, `r8` for one that is not, `bool`,
`filetime` for a moment. Not a _write type_, which is what a caller asks for:
a write type of `number` becomes `i4` or `r8` depending on the value, and one
of `date` becomes a `filetime` holding a moment in UTC rather than the _serial_
a cell would hold.
_Avoid_: property type, vt type

**Insertion**:
A cell or a row put into a worksheet because a write named one the part does
not hold. A template carries an element only for the cells something is
already in, so writing into one is ordinary rather than exceptional. A cell
goes into its row before the first cell of a greater column; a row goes into
the sheet data before the first row of a greater number, holding every cell
the _batch_ writes into it, in column order. An inserted cell takes the _style
index_ Excel would show it under: its row's, where the row declares a custom
format, else the one a column definition covering it gives, else none. A row
being put in declares no custom format, so its cells take only what the
columns give them.
_Avoid_: creation, add, append

**Dry run**:
A batch done in full and put nowhere. It writes no file at all, and reports
what a real run would have changed.
_Avoid_: preview, simulation, check

**Phase**:
One of the stretches a batch runs in, as `--verbose` names them: opening the
package; deciding the batch, ADR-0012's first pass, which resolves every
operation, holds them up against each other and makes every settlement; and
writing the result, the second pass, which copies each part into the package
that replaces it with the decided edits applied. A dry run is the first two.
Not a settlement, which is one answer the deciding phase gives.
_Avoid_: stage, step

**Difference**:
What two packages come to, compared _part_ by part: for each part, whether
both hold it with the same bytes, both hold it with different bytes, or only
one holds it at all; and, over all of them, whether the two are the same
package twice. Part-level only: nothing in a difference says what inside a
part moved. The container around the parts is no part of it, so two packages
whose entries sit in a different order, or carry different moments, still hold
the same parts.
_Avoid_: delta, changeset, comparison

### The contract

**Answer**:
What a verb comes back with: one result that can be said in either of two
shapes, the payload the JSON envelope carries or the same facts as rows under
column headers. Every row is as wide as the headers. Rendering an answer, or the error in its place,
is what produces the two streams and the exit code.
_Avoid_: response, output, result

**JSON envelope**:
The single JSON document a `--json` command writes to stdout: `ok`,
`schema_version`, the verb's payload, and, on failure, `error` with a stable
code. Distinct from the worksheet envelope.
_Avoid_: response, output, wrapper

**Exit code**:
The small integer a command exits with, one per error code, published and
frozen.
_Avoid_: status, return code, errorlevel

### Testing

**Oracle**:
A real Excel instance used by tests to say whether a package opens clean or demands repair,
and, of one that opens clean, what Excel itself makes of a cell.
_Avoid_: validator, checker

**Verdict**:
What the oracle answered about one package: clean, repair, or unavailable.
_Avoid_: result, status, outcome

**Repair**:
Excel refusing a package as it stands and offering to recover what it can.
_Avoid_: corrupt, invalid, broken

**Corpus**:
The real-world packages the test suites run over, kept outside the repository.
_Avoid_: fixtures, samples

**Fixture**:
A small package Excel saved, committed to the repository for tests that run anywhere; never re-saved, and edited only to take identity out.
_Avoid_: corpus, sample, built package
