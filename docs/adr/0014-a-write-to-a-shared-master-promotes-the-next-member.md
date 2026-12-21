# A write to a shared master promotes the next member, the one formula xlsplice shifts

Amends ADR-0013, which turned down writing shifted formula text because
"shifting a reference correctly is a formula engine's work". #156 asks for a
write to a _shared formula_'s master, the top cell of a filled-down column,
which Excel allows a person to type into and which xlsplice has refused
whatever the flags. Its children take their formula from the master's text,
so the write can keep them only if another _member_ carries that text in its
place. That is a _promotion_, and it needs one shifted formula.

A `set` on a master with `"promote": true`, and `replace_formula` as for any
formula it replaces, writes the target as it writes any cell. The first member
in part order that no operation of the batch names becomes the master. Its
`<f>` gets the old master's text moved from the old master's cell to its own,
keeps the group's `si` and `t="shared"`, and gets as its `ref` the box of the
members left. Its cached value and its calc chain entry stay, because Excel
reads its formula as unchanged; the target loses both, as any formula write
does. A group left with one member makes that member a plain formula, as
ADR-0013 writes a range of one cell. A group with no member left needs no
promotion, and the target is a formula replace (#157).

The shift moves each relative row and column by the distance between the two
cells. It leaves absolute parts as they are, shifts a whole-row or whole-column
range only along its own axis, and leaves names, strings and function names as
written. It is a second output of the walk `src/r1c1.rs` already makes for
`r1c1::form`: the walk finds each reference with its parts, and writes it as
A1 text at the new cell rather than as R1C1. No second tokenizer is written.

## Why ADR-0013's reason does not hold here

ADR-0013 priced writing shifted text for every cell of a range, across
everything a formula can hold: strings, structured references, external
workbooks, whole rows and columns, names. A promotion writes one cell, and
refuses what Excel never puts in a shared formula. What that costs and what it
meets was measured on 2026-12-20, before this was decided:

- **Size.** The prototype on branch `prototype/promotion` adds 197 lines of
  code to `src/r1c1.rs`, 44 of them the refusals and their sentences, and
  `r1c1::form` answers byte for byte as before:
  `scripts/corpus-compare.py` found 0 differences in 44,128 comparisons.
- **The corpus.** Over 1,576 packages and 76,432 groups, counted through
  `scripts/corpus.py`:
  - no master text holds a sheet prefix, an external index, a structured
    reference, a union, a whole-row or whole-column range, or INDIRECT,
    OFFSET or ADDRESS;
  - no promotion would move a reference off the sheet;
  - every member lies inside its master's `ref`, so the box of the members
    left never leaves it;
  - part order is row order for every member.

  The prototype promoted every group with a member to promote, 70,623 of
  them: the guard below failed none, and no refusal fired.
- **Hand-worked answers.** Every published formula case moved by hand gives
  the text the prototype writes, or is refused where it should be.
- **The oracle.** Excel for Mac 16.118 opened 42 packages clean: the before
  and after state of 21 promotions done by hand. Every member the batch did
  not write had the same R1C1 form after as before. The cases included a
  master away from the top-left of its range, a group that spans rows and
  columns, so that members sit left of the new master, a group of two left as
  a plain formula, a promotion past a member another operation names, and one
  group per formula case a group can hold.

## What is refused, and why the guard is not enough

A wrong shifted formula changes a cell nobody named, silently. So the
promotion is refused, and nothing is written, where the formula holds any
reference with a sheet prefix, bare or quoted, one sheet or several (MS-XLS
counts each of them as 3D); an external index; a structured reference; a
union; a cell-shaped name followed by whitespace and `(` (#158); or a
reference the move would take off the sheet. Apache POI wraps that last one
round the sheet's edge; xlsplice does not guess. Each refusal says which
reference, in which cell. None refuses a group in the corpus.

After shifting, the R1C1 form of the new text at the new master must equal
the R1C1 form of the old text at the old master, or the promotion is refused.
This guard checks the arithmetic of the move: its sign and axis, every `$`,
column letters across a boundary, both ends of a span, the edge of the sheet.
It does not check which tokens are references. The two forms come out of one
walk, so a token the walk misreads is misread the same way on both sides and
passes: in the prototype, `LOG10 (A1)` became `LOH12 (B3)` and the guard
let it through. Recognition is checked only from outside the walk: by the
hand-worked texts in the tests, and by the oracle. That is why the refusals
are drawn around what Excel puts in a shared formula, not around what the
walk can read.

Note of 2026-12-21: `LOG10 (A1)` is not a misreading. Excel reads it as the
cell LOG10 intersected with A1, as the walk does ([#158](https://github.com/niko86/xlsplice/issues/158#issuecomment-7910186741)).
That a fill would then move it to `LOH12 (B3)` is inferred, not seen. The
guard's limit is still real, and the decision does not change.

## Which member, in a batch

ADR-0004 refuses a batch that gives one cell two answers. A batch already
takes several members out of one group through several operations, a write
to each child, and the result does not depend on their order (seen
2026-12-20: two child writes in one batch, and a formula over two children
beside a write to a third, both go through). So the member promoted is the
first that no operation of the batch names, by its target or its range, all
of which are known before any part is read. One snapshot gives one answer,
and no cell is given two. Where every other member is named, nothing is
promoted. #155's operation gives every member new text and refuses another
operation naming a member instead. The two share one set of the cells the
batch names.

## Considered options

- **Keep the refusal**: turned down. A caller cannot change the top cell of
  a filled-down column, which Excel does without fuss, and the shift has
  been measured to be small and checked from outside.
- **Unshare the group into plain formulas**: turned down. It shifts the text
  of every member, which is ADR-0013's rejected work at its full size, and
  changes every member's bytes.
- **Cut the group into rectangles, each with a new master and `si`, as
  EPPlus does**: turned down. It writes cells nobody named, and it gives
  groups the batch never asked for.
- **Refuse a group that spans rows and columns**, where row order leaves
  members left of the new master: turned down once the oracle read such a
  promotion as before. That is 1,075 of the corpus's groups.
- **Keep the old `ref`**: turned down. Both are advisory, and the box of the
  members left is what the members are, inside the old range by the corpus
  count.
- **Refuse a batch in which another operation names a member**: turned down.
  It would make a promotion the one operation that refuses its neighbours.
  Overwriting the top two cells of a column would take two runs, and two runs
  lose the batch's all-or-nothing write.
- **An independent tokenizer as the guard**: turned down. It is the second
  tokenizer ADR-0013 priced, and the oracle and the hand-worked texts already
  check the walk from outside.

## Consequences

- ADR-0013 stands for a formula over a range, which is still one shared
  formula with no text shifted. A promotion is the one place xlsplice writes
  a shifted formula.
- A worksheet write's first pass keeps the row of the promoted member as well
  as the rows a write names (ADR-0012). The pass already meets every member
  of a group wherever it sits, for a _cut_.
- The answer gives the cell promoted and its new range, or says it became a
  plain formula. Both the target and the promoted cell count as changed.
- A reference in lower case comes out in upper case, as Excel writes it. A
  `LAMBDA` called on the spot with two arguments, `LAMBDA(x, y, x+y)(A1, B1)`,
  is refused as a union: a
  safe refusal, and in no master in the corpus.
- The corpus has no whole-row or whole-column range in a master, so that path
  is held only by the hand-worked cases and the oracle.
- Not yet seen: the values Excel shows at each member after a full
  calculation. #156's acceptance asks the oracle's `shown` for them.
