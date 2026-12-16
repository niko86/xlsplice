# Writes stream a worksheet part in two passes, and the tree checks them

Amends ADR-0010, which kept writes on the tree "until a write needs a sheet too
large to hold". #99 is that write: a block filled down a million rows is
cleared from a sheet hundreds of megabytes long, and the tree, the part held
as one string, the merged splices and the package rebuilt in memory each
break ADR-0010's 200 MB on their own. So a write to a worksheet part the
walker can read makes two passes over its entry. Pass 1 walks it, resolves
every operation, runs every guard (a _cut_ included, which needs every member
of a group wherever it sits in the sheet) and settles the batch, deciding
everything before anything is written. Pass 2 copies the entry through into
the temp file `atomic::replace` renames, with the decided edits applied as the
bytes pass, and decides nothing: anything it meets that pass 1 did not plan
for, or an entry whose CRC-32 or size is not what pass 1 read, fails as
`internal` and leaves the package untouched. A range clear is held between the
passes as a _sweep_, one rule for the range, not a _splice_ per cell, so what
a write holds grows with its operations rather than its cells. The calc chain,
the one other part that grows with the cells, is streamed the same way.

## Considered options

- **One pass, writing speculatively and discarding the result on a
  refusal**: turned down. A cut is often found only after its range has been
  written, so a refusal becomes an undo, the batch is no longer validated
  before anything is spliced, and a calc chain placed before the sheet in the
  container cannot be written before the sheet has been read.
- **Stream only the range clear and keep the tree for every other write**:
  turned down. Two write paths that both grow are two places for the
  byte-for-byte guarantee to break.
- **Hold a range clear as splices, one per cell**: turned down. Three million
  `Splice` values, each owning its text, are over the limit by themselves.

## Consequences

- The tree is still the write path for a part the walker hands back to it
  ([`Walked::Tree`]), as it is for reads, and for the small parts: workbook,
  relationships, styles, custom properties. It gets nothing new. It is the
  reference the streamed path is held to: over the corpus, the two produce
  the same bytes, proved by `scripts/corpus-compare.py`.
- A dry run is pass 1 alone: it reports every operation's `changed`, the
  parts changed, added and removed, and the counts, and reads the sheet once.
  A batch pass 1 finds changes nothing never reaches pass 2 (ADR-0003).
- `rebuild` writes into the temp file and no longer returns the package as
  bytes, so a rewritten part is never held whole, compressed or not.
- Writes are held to ADR-0010's memory limit, 200 MB at peak whatever the
  sheet's size, on a benchmark that builds a sheet with a block filled down a
  million rows in code. Their rate is measured over a whole command, both
  passes and the deflate, and recorded here as a floor once measured; no
  number is set before it is, because deflate is slower than the inflate the
  read rate was measured on.
