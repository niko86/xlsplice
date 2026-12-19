# A formula written over a range is one shared formula

#135 asks for one formula written down many rows, 500 being the common case,
and #139 builds it. `set` of type `formula` takes a `range` in a batch, and a
`Sheet!D3:D502` target on the command line. The text is the formula as the
range's top-left cell stores it. A range of more than one cell is stored as
one shared formula: the master at the top-left cell carries the text, the
range as `ref` and a group as `si`, and every other cell is a child carrying
`t="shared"` and the group alone. A range of one cell is a plain formula, the
cell a single formula's write leaves (#138). Where it lands is a block's rule,
and its refusals are a block's.

The group is one above the highest `si` any cell of the worksheet part
carries, and above any group the same batch has already given such a formula
in the part, so that it is a group no formula in the part uses. A part one of
whose cells carries 4294967295 has no group above it, and the write is
refused.

## Why a shared formula

A child's formula is its master's, moved from the master's cell to the
child's: every relative reference shifts by the distance between them, and
every absolute one stays. Excel does that shifting when it reads the part, so
a shared formula is the one way to write a formula over a range without
shifting a reference here. #137's oracle run (Excel for Mac 16.118,
2026-12-18) saw it: a hand-written group over `H1:H500` with the master text
`A1+ROW()` showed 2 in H1 and 500 in H500, which is `A500+ROW()` with A500
empty, not `A1+ROW()`, which would be 501.

What puts a cell in a group is its `si` and nothing else, and the range a
master carries is advisory: 1,070 of 76,432 groups in the corpus cover a cell
that is not a member, and Excel wrote every one of them
(`docs/research/2026-09-16-the-shared-formula-range-in-the-corpus.md`). In
#137's run the group was `si="1"` in a sheet whose only other group was
`si="0"`, and Excel read it.

## Considered options

- **A plain formula in every cell, each with its own text**: turned down.
  Each cell's text is the top-left cell's with every relative reference
  shifted, and shifting a reference correctly is a formula engine's work:
  references inside strings, structured references, external workbooks,
  whole rows and columns, names and the R1C1 forms of each. `r1c1.rs` reads a
  formula well enough to give its R1C1 form, and writing A1 text back from
  that form is a second tokenizer's worth of work, for a result Excel already
  gives from a shared formula.
- **The same text in every cell, unshifted**: turned down. It is a different
  formula in every cell but the first, and not what a caller writing one
  formula over a range means.
- **Reuse a free group below the highest**: turned down. One above the
  highest is free by construction, needs only the highest, and is found by
  the pass that already walks the sheet; finding a gap needs every group the
  sheet holds.

## Consequences

- `formulas` lists the range as one distinct formula with the range's cell
  count, and `cells --r1c1` gives every cell of it the same R1C1 form,
  because each child is the master moved to its place.
- The first of ADR-0012's two passes counts the cells the write changes
  before it knows the group, and the second is held to that count. It counts
  with group 4294967295, which no cell can carry once the write is allowed,
  so both passes change every cell of the range.
- The written cells hold no value and declare no type, and get no calc chain
  entry; formulas they replace take their entries with them. #137's oracle
  run found Excel opens a shared formula over 500 rows written so, with no
  cached values and no calc chain entries, with no repair prompt, and shows
  its calculated values whether full calc on load is on or off.
- Nothing on the workbook changes. A caller who wants full calc on load says
  so with `calc` in the same batch.
- A value written over a range is still a block's, from a CSV file. `set`
  with a range and any type but `formula` is refused, pointing at a block.
- Not yet seen: Excel opening a group whose `si` leaves unused numbers below
  it, as one above the highest does in a sheet whose groups are not numbered
  from 0 without gaps, or a very large `si`. #140's oracle run is the place to
  ask.
