# A batch is a set of edits over one snapshot, so one cell twice is refused

A batch names the same cell twice. Is that a first write and then a second, or
a caller contradicting itself? The answer follows from what a batch already is
here. ADR-0002 parses each part once, and every operation computes its edits
against that one text, so there is no moment at which the second operation
could see what the first did: the two are answers to one question, not steps in
a sequence. And a `set` asserts nothing about what it expects to find, so
xlsplice cannot tell a deliberate overwrite from a mis-addressed write. So the
batch is refused whole, with exit 2, during its own validation — on the cell
each operation resolved to, before any part is read — naming both operation
indices and the canonical address.

The research note of 2026-09-12,
`docs/research/2026-09-12-two-operations-on-one-target.md`, names the axis the
sources divide on: formats where an operation can assert prior state (RFC
6902's `test`, a diff hunk's context lines) define an order and allow a repeat;
formats that apply a batch to one snapshot refuse one. xlsplice is the second
kind by construction.

Exit 2 rather than 4: `refused` is the family where the package says no and a
flag may override it — the formula guard, the shared master, a name that is not
a reference. A repeated cell is wrong against every package and no flag makes
it right, and #8 already puts an unknown operation kind in `usage`. The sources
agree here: RFC 5789 §2.2 lists only 4xx, Kubernetes maps duplicate keys to
`Invalid`/422, DynamoDB rejects duplicate targets at HTTP 400, and PostgreSQL
raises a Class 21 cardinality violation kept deliberately distinct from Class
XX `internal_error`.

## Considered options

- Apply them in order, last write wins: rejected, it would mean re-reading and
  re-parsing the part between operations, which is the one-parse rule ADR-0002
  set aside, and it would make a mis-addressed write silent.
- Let the overlap guard in `splice::apply` catch it: rejected, and it never
  worked. It is an assertion about byte ranges, and two writes to a cell
  written `<c r="A1"></c>` produce two *empty* ranges at one byte, which do not
  overlap: verified 2026-09-12, the batch exited 0 having written a part
  carrying `t="inlineStr"` twice, which no longer parses as XML.
- Add a flag to license a repeat: rejected, there is nothing a second write
  could mean that one write of the final value does not say more plainly.

## Consequences

- The check is on the resolved part and cell, so one cell named by its address
  and again by a defined name anchoring there is one cell.
- It runs before any part is read, which is why an operation answers where it
  lands separately from what it wants done: `CellWrite::read` and
  `CellWrite::edits`, `Operation::at` and `Operation::edits` until 2026-12-23. Resolving reads nothing, so the batch pays no I/O to
  hold its operations up against each other.
- `splice::apply`'s overlap guard stays `internal` and its doc comment now says
  it is an assertion about splices rather than a check on targets, so it is not
  mistaken for this one again.
- Unreachable from the command line today, which builds a batch of one. #8
  makes it reachable, and two invocations of `set` on one cell remain two
  batches and both land.
- The rule is about what an operation is pointed at, not about cells in
  particular. #12's custom document properties are named twice the same way
  and are refused the same way, on the name rather than on what either
  operation meant to do with it — so setting a property and then unsetting it
  in one batch is the same contradiction as setting it twice.
- The batch-level questions have a shape as well as a rule (#35). What a batch
  wants written is [`Wanted`](../../src/wanted.rs): the edits merged part by
  part, who asked for which of them, and which operations turned out to change
  a byte. A **settlement** is one of the answers this decision calls for —
  `fn(&mut Opened, &mut Wanted) -> Result<()>` — and the three there are sit in
  a list `apply` runs over, so a fourth is one more adapter rather than a
  fourth mutable argument threaded through a fourth function.
- The settlements are independent of one another, and their order is therefore
  not part of this decision. Only the calc chain's reads what the batch already
  wants, and no two of them write to a part another reads. Two that both merge
  into a declaration part merge into one splice list, which `splice::apply`
  orders by where the splices land rather than by the order they arrived in.
  `the_settlements_answer_the_same_whatever_order_they_run_in` runs a batch
  that fires all three in both orders and holds them to it.
- A settlement may say a part is to go, whatever anyone wanted spliced into it:
  `Wanted::withdraw` replaces rather than merges, because splices into a part
  that is being removed land in text that will not be there. It is the one
  place replacing is right, and only a settlement can know it, because only a
  settlement sees the part as the whole batch leaves it.
- Where two edits insert at one byte, neither overlaps the other and the part
  cannot say which comes first, so whatever worked them out says:
  `Splice::ordered` carries the key. Two cells put into one row by #1 both go
  in front of the cell that follows them, and a row must read in column order
  however the batch was written, so they order themselves by column. This is
  the same gap the overlap guard was never able to cover, answered rather than
  guarded against.
- Ordering does not stretch to a row that is being put in: two operations
  writing cells of a row the sheet does not hold would each write the row's own
  tags, and a sheet holding one row twice is one Excel offers to repair. So
  that one is not ordered but answered, by the batch, in the paragraph below
  (#27). It was refused with exit 2 in between, which is what a gap in this
  rule should look like while it is open.
- A question with no per-operation answer is answered once, for the part, after
  every operation's edits are merged and before anything is written: whether
  an emptied calc chain still belongs in the package (#10), how many properties
  are being added and which identifiers they take (#12), and which cells a row
  being put into a sheet holds (#27). All three are questions one snapshot
  makes unanswerable per operation — two operations each removing a chain entry
  cannot see the other's, two adding a property would both add it in the same
  place and both call it the same thing, and two writing cells of one absent
  row would each put the row in — so the batch, which can see all of them, is
  where they belong.
