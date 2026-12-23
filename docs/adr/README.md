# Decisions

Each line says what an ADR decides and what it turns down, so that a design can be checked
against every ADR before it is built. A change that does what an ADR turns down amends it:
it adds a dated note, or a new ADR that says which one it amends, as ADR-0012 amends
ADR-0010. ADR-0005 turned down a shared parse until one was measured, and #168 built that
shared parse before anyone had read the ADR.

| ADR | Decides | Turns down |
|---|---|---|
| [0001](0001-splice-parts-never-reserialise.md) | A write splices a part's bytes; a package is never re-serialised. | An XML round-trip; byte identity of the whole file. |
| [0002](0002-own-parser-over-roxmltree-not-calamine.md) | Reads locate with xlsplice's own code over roxmltree. | calamine; quick-xml as the locator; the `a1` crate. |
| [0003](0003-a-batch-that-changes-nothing-writes-nothing.md) | A batch that changes no byte writes no file. | Rebuilding anyway and calling it unchanged. |
| [0004](0004-a-batch-is-a-set-of-edits-over-one-snapshot.md) | A batch is edits over one snapshot, so one cell named twice is refused before a part is read. | Last write wins; leaving it to the overlap guard; a flag to allow a repeat. |
| [0005](0005-operations-own-their-reading-and-the-package-memoises.md) | Each operation reads what it needs, and the package memoises a part's text. A sheet is parsed once for a batch's writes to one cell (note of 2026-12-21, #168). An operation that writes cells is read once into which kind of write it is (note of 2026-12-23). | Resolving every operation to a cell first; the batch handing each operation its text. |
| [0006](0006-the-oracle-hands-excel-the-file-and-reads-the-screen.md) | Moved to the office-oracle crate, as its ADR-0001. | |
| [0007](0007-an-empty-value-element-means-what-the-cell-type-says.md) | An empty `<v>` means what the cell's declared type says it means. | |
| [0008](0008-a-sheet-is-read-by-its-occupied-cells-not-by-a-range.md) | A sheet is read by its occupied cells, through `cells`. | Range targets in `get`; a whole-sheet flag; the dimension in `sheets`; style-only cells by default. |
| [0009](0009-merged-areas-are-read-through-a-verb-of-their-own.md) | Merged areas are read through `merged`. | An `areas` field on `cells`; a read that stops after `<mergeCells>`; areas as bare strings. |
| [0010](0010-read-verbs-stream-writes-keep-the-tree.md) | Read verbs stream a worksheet part; writes keep the tree (amended by 0012). | Filters in place of streaming; the `xml` and `xmlparser` crates. |
| [0011](0011-a-range-clear-is-the-single-cell-clear-of-every-cell.md) | A range clear is the single-cell clear of every cell, and refuses only a cut. | Removing the cell elements; refusing any range that cuts a group; a defined name clearing a rectangle. |
| [0012](0012-writes-stream-a-worksheet-part-in-two-passes.md) | A write streams a worksheet part in two passes, and the tree checks them. | One speculative pass; streaming only the range clear; a range clear held as one splice per cell. |
| [0013](0013-a-formula-over-a-range-is-one-shared-formula.md) | A formula written over a range is one shared formula (amended by 0014). | A plain formula in every cell; the same text unshifted; reusing a free group number. |
| [0014](0014-a-write-to-a-shared-master-promotes-the-next-member.md) | A write to a shared master promotes the next member, the one formula xlsplice shifts. | Keeping the refusal; unsharing the group; cutting it into rectangles; refusing a batch naming a member. |
