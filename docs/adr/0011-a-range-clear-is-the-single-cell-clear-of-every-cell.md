# A range clear is the single-cell clear of every cell, and refuses only a cut

#99 asks for a filled-down block to be removed in one operation, and a block
filled down by Excel is shared formulas, every group of which has a master the
single-cell guard refuses outright. So `clear` takes a _range_, written as a
`range` field in a batch in place of `target` and as a `Sheet!A1:B2` operand on
the command line, and what it does is defined as the single-cell clear done to
every cell in it: each cell keeps its element and its style and loses its value
and its formula, a cell the sheet does not hold is not put in, a formula goes
only under `replace_formula` and takes its calc chain entry with it, and
nothing outside the cells is touched. The one thing a range licenses that a
cell cannot is a master, and only with every cell its formula holds: a _cut_,
a range taking a master and not every member of its group (by `si`, never by
the advisory range the master carries), or an array formula's or data table's
top-left cell and not its whole `ref`, is refused, naming the formula and the
cells left outside.

## Considered options

- **Remove the cell elements, as Excel's Clear All does**: turned down for now.
  It gives "clear" a second meaning that depends on how many cells were named,
  and a range clear that is exactly N single-cell clears is one that can be
  tested against them. A flag for formats too can come later without changing
  what a range clear without it does.
- **Refuse any range that cuts a group, as #99 first proposed**: turned down. A
  child whose master lies outside the range can already be cleared on its own
  with `replace_formula` (#46), so refusing it inside a range would make the
  range stricter than the cells it is made of.
- **Let a defined name that refers to a rectangle clear the rectangle**:
  turned down. A name resolves to its anchor everywhere a write takes one, and
  making `clear SomeName` reach every cell of the name would silently widen a
  command callers already run.
- **Give `set` a range too**: not asked for, and a value written into every
  cell of a range is a fill, which is another operation.

## Consequences

- A cleared block leaves an element carrying only its style for every cell it
  held, so a blanked template is not smaller by those elements, and no row is
  left empty, so rows are never removed.
- A range taking an array formula's spill cells without its anchor is refused
  (#100): a spill cell holds only a cached value, where a shared child is a
  formula of its own, so the child is cleared and the spill cell is not.
- ADR-0004's refusal of one cell named twice becomes a refusal of any
  operation touching a cell inside a cleared range, a second range included:
  a test of rectangles, still made before any part is read.
- A range over a sheet too large to hold is what ADR-0010 named as the moment
  writes move onto the walker; that move is its own decision.
- Merged areas, validations, conditional formats, defined names, the declared
  dimension and formulas elsewhere that refer into the range are left as they
  were, and full calc on load is not set; a caller who wants it says so with
  `calc` in the same batch.
