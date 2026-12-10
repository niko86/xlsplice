# Read verbs stream a worksheet part; writes keep the tree

ADR-0002 holds each targeted part whole, as a string, and parses it with
roxmltree, on the grounds that "at the sizes seen, a few hundred kilobytes per
sheet, that is nothing". Real workbooks callers read now reach 1.5 GB of sheet
XML in one part (#58): measured on 0.1.5, `cells` peaks at 1.4 to 2.6 KB of
memory per cell, a 519 MB sheet takes 17.3 s and 9.17 GB, and the largest
would not fit in 24 GB. So the verbs that only read a worksheet part (`cells`,
`get`, `merged`, `validations`, and `formulas`) read it with a pull parser,
streaming the zip entry through its decompressor, and never hold the part or
a tree of it. Writes keep ADR-0002's tree and splice by byte range, because
writes edit templates, the largest worksheet part in the corpus is 3.4 MB,
and the byte-for-byte guarantee those writes make is the one the Excel oracle
proves.

The streaming reader is a forward walker that reports each cell with its byte
range in the part. Reads need only the cells; the ranges are there so that a
write can later locate its targets in one forward pass and splice by copying
the raw bytes through with the ranges replaced, two passes over the entry and
no tree. Writes move onto the walker when a write needs a sheet too large to
hold, and not before.

The parser is `quick-xml`: it pulls from a `BufRead`, resolves namespaces, and
reports byte offsets. ADR-0002 turned it down because it strips a UTF-8
byte-order mark. A read copies nothing, so the stripped bytes cannot be lost,
but every offset after them would be wrong by three if `quick-xml` does not
count them, so a part that begins with a byte-order mark is a test the walker
must pass, with offsets checked, before anything relies on them.

## Considered options

- **Keep the tree and cut only the output** (filters, #60): rejected as the
  answer to #58. Filters cut the JSON and the caller's work, not the parse;
  the memory is the tree's.
- **Stream writes as well**: deferred, not rejected. It would make reads and
  writes one code path again, which is the half of ADR-0002 this ADR gives
  up, but it rewrites the largest module and the guarantee the oracle proves,
  for sheets no write has yet needed.
- **`xml` (formerly `xml-rs`)**: rejected; it reports line and column, not
  byte offsets, so a write could never use the walker.
- **`xmlparser`**: rejected; it takes the whole part as a `&str`.

## Consequences

- ADR-0009 turned down "a second way of reading a worksheet" for `merged`
  alone. That still holds in spirit: there is one way of reading for the read
  verbs, the walker, and one for writes, the tree, and the walker is shaped so
  that writes can join it.
- ADR-0005's package memo keeps serving writes and the small parts (the
  workbook, relationships, styles, shared strings). A streamed worksheet part
  is the exception: it is read from the entry each time and never memoised,
  since memoising it is exactly what holds 1.5 GB.
- Several sheets named in one read are read in parallel, one thread per sheet
  up to the cores available, and answered in the order named. Each sheet is
  its own zip entry, so the threads share no decompressor.
- What counts as fast enough is a rate, not a time: peak memory under 200 MB
  whatever the sheet's size, and at least 100 MB of sheet XML a second per
  core, measured by a benchmark that builds its sheet in code. The rate was
  first set at 200 and lowered on the measurement it now rests on: the
  walker reads 130 to 143 MB a second per core on an Apple M5 under load,
  where `quick-xml`'s bare event loop reads about 320 on the same bytes. The caller's
  own run on its 600 MB package is the outside proof #58 closes on.
