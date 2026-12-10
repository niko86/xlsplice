# vbasplice: reading and splicing the VBA project inside a package

Researched 2026-12-10, for the question of whether a sibling tool should read, and later
splice, `xl/vbaProject.bin`. The immediate need is reading: a caller fingerprinting workbook
templates wants a hash of each module's source that does not move when a different Excel last
saved the file. Writing is the longer-term interest: diffable macros in review, and fixes
applied without opening Excel.

Primary sources: [MS-OVBA] v20260519 (release 2026-05-19), [MS-CFB] (release 2026-10-26),
[MS-OSHARED] v20251113, [MS-XLSB] (page updated 2026-11-18), all as PDFs from Microsoft's
Open Specifications site; crate sources cloned from their repositories; reference
implementations read at the commits named below. A throwaway cargo probe (described in §6) ran
`cfb` 0.17.0 and an own MS-OVBA codec over three `vbaProject.bin` files that Excel saved,
taken from the test fixtures of `Beakerboy/vbaProject-Compiler` at `da753f7` (MIT):
`tests/blank/vbaProject.bin`, and `tests/drupal/` and `tests/sqllib/vbaProject.bin.txt`
rebuilt from their hex dumps. No Excel was run for this note.

Each finding is marked **Seen** (read in a source or measured), **Inferred** (follows from
what was seen, not observed), or **Not checked**.

## Summary

1. **Reading is well specified and small.** A module's source is the tail of its module
   stream from `MODULEOFFSET` on, compressed with MS-OVBA's own run-length scheme; the
   bytes before it are p-code that "MUST be ignored on read" ([MS-OVBA] 2.3.4.3). Everything
   a reader needs is in the `dir` stream, itself compressed. An own reader is a few hundred
   lines over the `cfb` crate. **Seen.**
2. **For a fingerprint, Microsoft already defines a cache-free hash.** The signature's
   Contents Hash ([MS-OVBA] 2.4.2.1) is computed over the project name, constants,
   references and each module's decompressed source with `Attribute` lines dropped and line
   breaks removed. It never touches p-code, `_VBA_PROJECT` or `__SRP_*`. A caller can hash
   the decompressed source per module directly, or adopt that normalisation. **Seen.**
3. **Excel runs the p-code, not the source, whenever the project's version matches its own.**
   [MS-OVBA] 1.6: when `_VBA_PROJECT.Version` "matches the version used by Office,
   performance caches … will be used instead of the interoperable representation within the
   file. To be interoperable, this version number MUST be set to 0xFFFF so that performance
   caches are ignored." So replacing a module's source and leaving its p-code is VBA
   stomping: a matching Excel runs the old code. **Seen** (spec, plus Mandiant's and Evil
   Clippy's accounts, §3).
4. **"Drop the caches and let Excel recompile" is spec-mandated for writers and is what
   VBA-purging tools do**: `_VBA_PROJECT` cut to its 7-byte header with version `0xFFFF`,
   `__SRP_*` streams removed ("MUST NOT be present on write", [MS-OVBA] 2.2.6), module
   p-code dropped and `MODULEOFFSET` set to 0. LibreOffice writes VBA projects in exactly
   that form. That Excel then opens the file and runs the new source is **reported** by
   Mandiant and NVISO for `.doc`/`.xls`/`.pub`, and **Not checked** here for `.xlsm`.
5. **The container can be edited in place, sector by sector.** CFB is a FAT file system in a
   file; a stream is rewritten through its existing chain, growing into free or appended
   sectors. With `cfb` 0.17.0 in place over a `Cursor<Vec<u8>>`, replacing one module
   stream left 258 of 260 sectors byte-identical in one sample and 443 of 445 in another; the
   only other bytes changed were that stream's 128-byte directory entry and, where it grew,
   a few miniFAT entries. **Seen.**
6. **Compressed streams cannot be reproduced byte for byte.** The spec's compression
   algorithm, implemented from its pseudocode, round-trips but does not reproduce Excel's
   compressed bytes for 36 of 37 streams tried; Excel compresses less tightly. So a stream
   that is recompressed changes whole, and an untouched module must never be recompressed.
   The `dir` stream is recompressed whole whenever a `MODULEOFFSET` changes. **Seen.**
7. **Signatures cover source, not p-code, and live outside `vbaProject.bin`.** In a package
   the signature is its own part, reached by a relationship from the VBA project part
   ([MS-XLSB]). Any source write invalidates it. **Seen**; what Excel then shows is **Not
   checked**.
8. **Crates.** `cfb` 0.17.0 (MIT, active, 133 reverse dependencies including `calamine`) reads
   and writes in place and is the container layer. `ovba` 0.7.1 is read-only, last released
   2024-12-22, on `cfb` 0.10; a 2025 fork adds a write that keeps the p-code, which is
   stomping. Nothing in Rust writes VBA projects correctly. **Seen.**
9. **Recommendation: build vbasplice as its own tool, read-only first.** Read verbs (list
   modules, print a module's source, hash it) can ship on the spec alone. Writes wait until
   the oracle has answered the three unknowns in §9: whether Excel for Mac and for Windows
   take a purged `.xlsm` and run the new source, whether Excel accepts the spec compressor's
   output, and whether the decompressed source of an unchanged project is byte-stable across
   the Excel versions that save it.

## 1. The container: [MS-CFB]

### What the format is (Seen)

- A compound file is divided into equal sectors, 512 bytes in version 3 and 4096 in version
  4; sector N sits at file offset (N + 1) × sector size, after a one-sector header
  ([MS-CFB] 2.2, 2.3). All three samples are version 3, 512-byte sectors.
- The FAT is an array of next-sector numbers, itself stored in FAT sectors that the header's
  DIFAT (and, past 109 of them, DIFAT sectors) locates. Special values mark the end of a
  chain, free sectors, and FAT and DIFAT sectors (2.1, 2.3, 2.5).
- Streams smaller than the 4096-byte cutoff live in the **mini stream**, in 64-byte mini
  sectors allocated by the miniFAT. The mini stream is itself an ordinary chain whose start
  and length are held in the root directory entry (2.4, 2.6.2). In every sample, every module
  stream under 4096 bytes was a mini stream, and so were `dir`, `PROJECT` and `PROJECTwm`.
- The directory is an array of 128-byte entries (2.6.1): a UTF-16 name, type, colour,
  left/right sibling and child ids forming one red-black tree per storage, sorted by name
  length then by simple-case-folded code unit (2.6.4), plus start sector and stream size.
  "The simplest implementation of the preceding invariants would be to mark every node as
  black" (2.6.4).
- Storage entries carry creation and modified times; stream entries "MUST be all zeroes"
  there (2.6.1). In version 3 the stream size's upper 32 bits were not initialised by older
  writers and "current implementations MUST accept" that (2.6.3).
- Bytes a stream does not use are not cleared by the format; implementations that leave them
  uninitialised "might unintentionally leak user data" (4.3).

### Replacing one stream (Seen in the format, Inferred as a procedure)

Nothing in the format forces a whole-container rewrite. To replace a stream's bytes:

- same chain length: overwrite its sectors (or mini sectors) and nothing else; if the length
  changes within the same number of sectors, only its directory entry's size changes;
- longer: extend the chain into free sectors or past the end, which changes FAT (or miniFAT)
  entries and, for a mini stream that runs out of room, the mini stream's own chain and the
  root entry's size;
- across the 4096-byte cutoff: the stream moves between the mini stream and ordinary
  sectors, freeing one chain and allocating the other;
- adding or removing a stream: a directory entry is allocated or freed and the storage's
  red-black tree is relinked, which rewrites the few entries on the path.

Every other sector stays as it was. The parts shared between streams are the FAT and miniFAT
sectors (4-byte entries), the directory sectors (128-byte entries), and the 512-byte sectors
of the mini stream, each of which holds eight 64-byte mini sectors that may belong to
different streams.

## 2. The VBA project: [MS-OVBA]

### Layout (Seen)

- The root storage holds a `VBA` storage and a `PROJECT` stream, and optionally `PROJECTwm`,
  `PROJECTlk` and designer storages for forms (2.2.1). `VBA` holds `_VBA_PROJECT`, `dir`,
  one module stream per module, and optionally `__SRP_*` streams (2.2.2).
- **`_VBA_PROJECT`** (2.3.4.1): `Reserved1` 0x61CC, `Version` ("MUST be ignored on read.
  MUST be 0xFFFF on write"), `Reserved2`, `Reserved3`, then a `PerformanceCache` that "MUST
  be ignored on read. MUST NOT be present on write." The samples carry versions 0x00B5,
  0x00AF and 0x00B2 and caches of 2537 to 11300 bytes.
- **`__SRP_*`** (2.2.6): "implementation-specific and version-dependent performance cache.
  MUST be ignored on read. MUST NOT be present on write." Two samples hold 16 and 38 of
  them, two and three of them over 4096 bytes.
- **`dir`** (2.3.4.2): "The entire stream MUST be compressed" (2.4.1). Records are `Id`
  (u16), `Size` (u32), data, except `PROJECTVERSION` (0x0009), whose `Size` does not count
  its last 2 bytes. Project information, references, then `PROJECTMODULES` (0x000F: count,
  `PROJECTCOOKIE`, one `MODULE` record each). A `MODULE` (2.3.4.2.3.2) holds `MODULENAME`
  (0x0019), optional `MODULENAMEUNICODE` (0x0047), `MODULESTREAMNAME` (0x001A, with a
  Unicode copy under 0x0032), `MODULEDOCSTRING`, **`MODULEOFFSET`** (0x0031, `TextOffset`
  u32), help context, `MODULECOOKIE`, `MODULETYPE` (0x0021 procedural, 0x0022 document,
  class or designer), optional read-only and private flags, terminator 0x002B.
  `PROJECTCOMPATVERSION` (0x004A) is a recent addition that older readers did not expect
  (oletools added it in 2021: `oletools/olevba.py:237,1708-1716` at `ec10260`).
- **Module stream** (2.3.4.3): `PerformanceCache` of exactly `MODULEOFFSET` bytes ("MUST be
  ignored on read"), then `CompressedSourceCode`, which decompresses to source "as
  specified in [MS-VBAL] section 4.2", in the project's code page (`PROJECTCODEPAGE`). The
  stored source includes `Attribute VB_Name = …` and the other attribute lines the editor
  hides. In the samples p-code is most of each stream: `TextOffset` 643 to 22069 bytes
  against sources of 31 to 8625 bytes.
- **`PROJECT`** (2.3.1) is MBCS text: `ID=`, one `Document=`/`Module=`/`Class=`/`BaseClass=`
  line per module (each "MUST have a corresponding MODULE Record", 2.3.1.3), `Name=`,
  `CMG=`/`DPB=`/`GC=` (protection state, password and visibility, obfuscated by 2.4.3),
  `[Host Extender Info]`, and `[Workspace]` window positions per module (2.3.1.19-20). The
  obfuscation takes a seed and ignored bytes whose value is free ("SET TempValue TO any
  value", 2.4.3.2), so those lines are not a function of the state alone.
- **`PROJECTwm`** (2.3.3) maps each module's MBCS name to its UTF-16 name, "in the same
  order as they appear in the PROJECTMODULES Record".

### Compression (Seen)

2.4.1: a signature byte 0x01, then chunks of at most 4096 decompressed bytes, each with a
2-byte header (12-bit size minus 3, signature 0b011, compressed flag). Inside a chunk, groups
of eight tokens follow a flag byte; a token is a literal byte or a 2-byte copy token whose
split between offset and length bits depends on how far into the chunk it sits (table in
2.4.1.3.19). A chunk that does not shrink is stored raw and padded to 4096 bytes with zeros,
so "it is possible for an application of the Compression algorithm followed by an
application of the Decompression algorithm to result in a DecompressedBuffer that contains
more bytes than the original" (2.4.1.3.10). The matcher in 2.4.1.3.19.4 is an exhaustive
backward search for the longest match, closest candidate on a tie.

The spec describes *an* encoder, not *the* encoder: implemented from the pseudocode, it
round-trips every stream in the samples but reproduces Excel's bytes for one tiny module
only (§6). Excel's output is up to about 16% larger, consistent with a cheaper matcher.

### What one source change must keep consistent

- **Replace one module's source, keeping the module list.** The module stream changes. Then
  the caches must stop being used (§3), which in the spec's terms means `_VBA_PROJECT`
  becomes its 7-byte header with version 0xFFFF and the `__SRP_*` streams go. The module's
  own p-code may be kept, with `MODULEOFFSET` unchanged and `dir` untouched, or dropped, with
  its `MODULEOFFSET` set to 0 and `dir` decompressed, patched and recompressed. **Seen** in
  the spec; which of the two Excel prefers is **Not checked**.
- Nothing else references the source: `PROJECT`, `PROJECTwm`, cookies and help ids do not
  change. `MODULECOOKIE` and `PROJECTCOOKIE` "MUST be ignored on read". **Seen.**
- **Add a module**: a `MODULE` record in `dir` and its count; a `Module=` or `Class=` line in
  `PROJECT` (and optionally a `[Workspace]` line); a `NAMEMAP` entry in `PROJECTwm`, in
  module order; a new stream in `VBA`; caches dropped as above. A document module is bound to
  a sheet or the workbook through the `codeName` attributes in the workbook's XML parts, so
  only procedural and class modules can be added on their own. **Seen** for the VBA side;
  the `codeName` binding is from ECMA-376 and **Not checked** in this pass.
- **Remove a module**: the reverse, plus removing its stream from the `VBA` storage's tree.
- Forms (designer modules) carry a storage of `[MS-OFORMS]` data each and are out of scope.

## 3. What Excel does with p-code, source and the caches

- **Seen, spec:** [MS-OVBA] 1.6, quoted in the summary. The section is informative (only
  1.7 and 2 are normative, per section 1), but it is Microsoft's own statement of the
  behaviour.
- **Seen, Mandiant** ("Purgalicious VBA", Oliveau, Rahman and Hawkins, 2020-11-19,
  <https://cloud.google.com/blog/topics/threat-intelligence/purgalicious-vba-macro-obfuscation-with-vba-purging>):
  "an Office application will only access the PerformanceCache if its version and
  architecture match what was used to compile the original VBA code … If the versions do not
  match, the compressed source code is decompressed, compiled, and run instead." Purging
  "completely removes the PerformanceCache data from the module stream and the _VBA_PROJECT
  stream, changes the value of the MODULEOFFSET to 0, and removes all SRP streams (this is
  necessary because the _VBA_PROJECT and SRP streams contain version-dependent
  PerformanceCache data that will result in a runtime error when there is no
  PerformanceCache in the module stream)." Their tool and samples cover CFB-format
  `.doc`/`.xls`/`.pub`, not OOXML. OfficePurge (`mandiant/OfficePurge` at `0e838fa`)
  writes `_VBA_PROJECT` as `CC 61 FF FF 00 00 00` (`OfficePurge/Program.cs:162-164`),
  recompresses `dir` with offsets zeroed (`:159`, `Utils.cs:161-190`), and deletes only
  `__SRP_0` to `__SRP_3` (`Program.cs:170-173`).
- **Seen, NVISO** (Didier Stevens, 2020-02-25,
  <https://blog.nviso.eu/2020/02/25/evidence-of-vba-purging-found-in-malicious-documents/>):
  a purged sample in the wild had a 7-byte `_VBA_PROJECT`, no SRP streams, `MODULEOFFSET`
  0, and its macro still ran. No Office version is named.
- **Seen, Evil Clippy** (`outflanknl/EvilClippy` at `fa610c6`, `README.md`): stomping
  "abuses an undocumented feature of module streams … the VBA project version must match the
  host program in order for the P-code to be executed"; with `-t`, "Word 2016 on x86 will
  execute the P-code, while other versions of Word will execute the code from fakecode.vba
  instead." Its table of version bytes (`evilclippy.cs:508-550`) gives 0x0097 for 2010 x86,
  0x00A3 for 2013 x86, 0x00A6 for 2013 x64, 0x00AF for 2016/2019 x86 and 0x00B2 for
  2016/2019 x64. It notes that stomping "does not work for files saved in the Excel 97-2003
  Workbook (.xls) format".
- **Seen, pcodedmp** (`bontchev/pcodedmp` at `5ae3fea`, `pcodedmp/pcodedmp.py:603-712`):
  p-code opcodes and identifier encoding are decoded differently by VBA version and by
  32/64-bit, which is why a cache is only usable by the build that wrote it.
- **Seen, olevba** (`oletools/olevba.py:3923-3990`): stomping is detected by comparing names
  in the p-code against the source. A file whose source was replaced and whose p-code was
  kept will be reported as stomped by analysis tools.
- **Inferred:** the samples, all Office 16 era, carry three different version values
  (0xB5, 0xAF, 0xB2), and 32-bit and 64-bit Office differ. So an Excel opening a template
  saved by another build or bitness already takes the recompile-from-source path, routinely,
  and that path is well exercised. Dropping the caches makes every Excel take it.
- **Inferred:** after a purge, the next save by Excel writes fresh caches; a source hash is
  unaffected.
- **Not checked:** Excel for Mac at all (its version bytes, whether it honours 0xFFFF the
  same way); Excel 2010 and 2013; whether keeping the module p-code under version 0xFFFF is
  accepted as readily as dropping it; whether a cache-less project raises Excel's repair
  dialog. The Walmart Labs stomping write-up that the security literature cites returned
  HTTP 403 and was not read.

## 4. Signatures

- **Seen:** the signature's digest is "produced by means of the hash algorithm specified in
  [MS-OVBA] section 2.4.2" ([MS-OSHARED] 2.3.2.4.3.1). In the V2 content structure,
  `compiledHash` "SHOULD be empty" and `sourceHash` carries the 2.4.2 hash (2.3.2.4.3.2).
  The Contents Hash, Agile Content Hash and V3 Content Hash ([MS-OVBA] 2.4.2.3-2.4.2.7) all
  hash decompressed source and `dir`/`PROJECT` facts, never p-code. Stevens (NVISO,
  2020-06-04) shows p-code edits leave a signature valid.
- **Seen:** in a package, "the VBA Project Signature part … MUST be the target of an implicit
  relationship from the VBA project part", content type
  `application/vnd.ms-office.vbaProjectSignature` ([MS-XLSB], VBA Project Signature;
  Agile and V3 parts are its siblings). So a write to `vbaProject.bin` leaves the signature
  part byte-identical and no longer matching.
- **Seen:** "when code in a signed macro project is changed in any way, its digital signature
  is removed" (Microsoft Support, "Digitally sign your macro project") — that is the
  editor's behaviour, not a statement about out-of-band edits. Stevens: under "signed macros
  only", code "with an invalid signature, can not execute".
- **Inferred:** a source write to a signed project should either refuse or remove the
  signature parts and their relationship, as a *settlement* would in xlsplice's terms; a
  stale signature is worse than none.
- **Not checked:** what Excel shows for a present-but-invalid signature on open.

## 5. Crates and reference implementations

| Crate / tool | Version, date | Licence | Read | Write | Untouched bytes on write |
|---|---|---|---|---|---|
| `cfb` (mdsteele/rust-cfb) | 0.17.0, 2026-12-05 (master `71068d5`, 2026-12-07) | MIT | yes | yes, in place | identical outside touched entries (§6) |
| `ovba` (tim-weis/ovba) | 0.7.1, 2024-12-22 | MIT (licence file) | source, dir | no | n/a |
| `ovba-tonysd-fork` | 0.7.1, 2025-05-18 | MIT (licence file) | as `ovba` | one module, p-code kept | stomps |
| `oletools_rs` | 0.1.0, 2026-02-15 | MIT | analysis | no | n/a |
| olefile (Python) | master | BSD | yes | same-size streams only | n/a |
| OpenMcdf (C#), used by Evil Clippy, OfficePurge | — | MPL-2.0 | yes | yes | both tools then call `ShrinkCompoundFile`, a whole rewrite |
| LibreOffice `oox/source/ole/vbaexport.cxx` | master `bce3ef60a8`, 2026-02-06 | MPL-2.0 | — | whole project from scratch | n/a |

- **`cfb`** (Seen, from source). 24 releases since 2017; recent commits fix permissive
  reading of malformed files. Dependencies: `fnv`, `uuid`, `web-time`; MSRV 1.74. Writes go
  to the underlying `Read + Write + Seek` at the smallest grain: one 128-byte directory entry
  (`src/internal/directory.rs:950-958`), runs of 4-byte FAT and miniFAT entries
  (`alloc.rs:439-462`, `minialloc.rs:645-728`), and a stream's own chain
  (`stream.rs:464-546`, including the moves across the cutoff). Inserting an entry rebalances
  the red-black tree and writes only the entries it touched (`directory.rs:681-745`).
  Caveats for a byte-identity guarantee:
  - Freed sectors are marked free in the FAT and not cleared (`alloc.rs:539-558`), and the
    file never shrinks ("TODO: Truncate FAT", `:557`). Purged p-code stays readable in free
    sectors (§6).
  - Under the default `Permissive` validation, values it repairs on read (bad sibling links,
    stream CLSIDs and times, storage start sectors: `direntry.rs:189-275`) are written back
    when that entry is rewritten, and FAT and miniFAT repairs are persisted on the first write
    (`alloc.rs:580`, PR #106 of 2026-12-06). `open_strict` (`lib.rs:425-427`) refuses such
    files instead. All three samples open under Strict.
  - A rewritten directory entry is re-encoded from parsed fields (`direntry.rs:297-325`):
    bytes after the name's terminator become zeros and the version-3 size is masked to 32
    bits (`version.rs:52-57`).
- **`ovba`** (Seen): reads `dir` and module sources (`src/lib.rs:252-327`); depends on `cfb`
  0.10 and `nom` 7; looks a module stream up by its MBCS stream name. Read-only and quiet for
  two years.
- **The fork's write** (Seen, `TonySD/ovba` `src/lib.rs:381-478`): keeps the module's p-code,
  appends a single compressed chunk (refusing sources whose compressed form exceeds one
  chunk), removes and recreates the stream, and says itself that "the `dir` stream is NOT
  updated". `_VBA_PROJECT` is untouched, so a matching Excel runs the old p-code.
- **olevba** (Seen, `oletools/olevba.py` at `ec10260`): tries the stream name, its Unicode
  copy, the module name and its Unicode copy in turn (`:1601-1612`). Evil Clippy's README
  notes that Office uses the Unicode name while most tools use the MBCS one, and its `-r`
  option sets random MBCS names that "fool analyst tools" while the macros still run.
- **LibreOffice** (Seen, `vbaexport.cxx`): writes `_VBA_PROJECT` as 0x61CC, 0xFFFF, 0x00,
  0x0000 and no cache (`:824-829`), `TextOffset` 0 (`:683-688`), cookies 0xFFFF, and its
  own spec-shaped compressor (`:86-357`). Calc uses it when saving `.xlsm`
  (`sc/source/filter/excel/xestream.cxx`, found by code search). So a shipping office suite
  writes cache-less projects. Whether Excel runs them is **Not checked**.
- **vbaProject-Compiler** (Python, Seen): builds a project from source with version 0xFFFF
  and an empty cache by default (`src/ms_ovba/vbaProject.py:24-25`); its README calls the CLI
  future work.
- Evil Clippy and OfficePurge open the module stream by the *module* name
  (`evilclippy.cs:297`, `OfficePurge/Program.cs:141`), and OfficePurge re-encodes source
  as UTF-8 regardless of `PROJECTCODEPAGE` (`Utils.cs:135-142`). Both are errors a writer
  must not copy.

## 6. Probe: in-place edits with `cfb` 0.17.0

A throwaway cargo project depending on `cfb = "=0.17.0"`, with MS-OVBA decompression,
compression (from the 2.4.1 pseudocode) and a generic `dir` record walker written for it, and
an own reading of the FAT, miniFAT and directory to label each sector. Each edit was made with
`CompoundFile::open` over a `Cursor<Vec<u8>>`, then `open_stream`, `write_all`, `set_len`,
`flush`, and the result compared with the original sector by sector.

Samples (all CFB version 3, 512-byte sectors, all opening under `open_strict`):

| Sample | Size | `_VBA_PROJECT` version | Modules | SRP streams |
|---|---|---|---|---|
| blank | 9,728 | 0x00B5 | 3 | 0 |
| drupal | 133,120 | 0x00AF | 9 | 16 |
| sqllib | 227,840 | 0x00B2 | 22 | 38 |

**Compression.** For every `dir` and module source (37 streams), decompress → compress →
decompress returned the same bytes; compress reproduced Excel's stored bytes for 1 of 37 (a
31-byte module). Every mismatch starts at byte 1, the first chunk's size: Excel's output is
larger (for example `dir` 562 against 536, a 7840-byte source 3197 against 2863).

**A. One procedural module's source replaced, p-code kept** (`dir`, `_VBA_PROJECT` and every
other stream untouched; this is the stomping shape, measured only for the container):

| Sample | Stream | Sectors identical | What else changed |
|---|---|---|---|
| blank | Module1, 681 → 705 | 14 of 19 | the stream's directory entry; the root entry (mini stream length); two miniFAT entries; one newly used mini sector |
| drupal | DrupalHelperFunctions, 2072 → 2089 | 258 of 260 | the stream's directory entry only |
| sqllib | SQLFactory, 5014 → 5022 (ordinary sectors) | 443 of 445 | the stream's directory entry only |

Inside the 512-byte mini stream sectors that changed, only the 64-byte mini sectors owned by
the target stream differed; neighbours' mini sectors in the same sector were identical.

**B. Purge** (every module stream cut to its source, every `MODULEOFFSET` 0, `dir`
recompressed, `_VBA_PROJECT` 7 bytes, all `__SRP_*` removed): 4 of 19, 167 of 260 and 236
of 445 sectors identical, file lengths unchanged, all three reopen under Strict, and every
module's source reads back byte-identical. Streams that shrank below 4096 bytes moved into
the mini stream; their old sectors were freed holding the partly overwritten old contents.

What this shows: the container layer can honour "everything not targeted stays
byte-identical" at the grain of directory entries, FAT entries and mini sectors. What it does
not show: that Excel accepts any of these files.

## 7. Reading for a fingerprint

**Seen** pieces a reader must get right:

- Find the `VBA` storage case-insensitively (2.2.2); in `.xls` it is under
  `_VBA_PROJECT_CUR`, in `.doc` under `Macros` (Evil Clippy `evilclippy.cs:187-189`).
- Walk `dir` generically by `Id`/`Size`, with the `PROJECTVERSION` exception and the
  optional `PROJECTCOMPATVERSION`, `MODULENAMEUNICODE`, read-only and private records.
- Open the module stream by the Unicode stream name, then the MBCS one.
- Decompress from `TextOffset`; decode with `PROJECTCODEPAGE`; expect trailing zeros from a
  raw last chunk.

**Inferred** recommendation for the hash: per module, hash the module's Unicode name, its
type, and its decompressed source bytes with CRLF/LF normalised; or adopt [MS-OVBA] 2.4.2.1's
normalisation, which also drops `Attribute` lines (and with them `VB_Name`). Leave out
`_VBA_PROJECT`, `__SRP_*`, every `PerformanceCache`, the cookies, the compressed bytes of
anything, the `PROJECT` stream's `[Workspace]` section (window positions) and its
`CMG`/`DPB`/`GC` lines (re-obfuscated with free seed bytes). A project-level hash can then
be the ordered list of module hashes plus the references from `dir`.

**Not checked:** that Excel writes an unchanged module's decompressed source byte for byte
the same when a different version saves it. The corpus holds packages written by Excel 14
and 16; a read-only pass over it, comparing source hashes of the same template across
saves, would answer it.

## 8. Weighing the shape

xlsplice's ADRs, read across to a VBA layer:

- **ADR-0001 (splice parts, never re-serialise).** The same rule one level down: splice
  streams, never re-serialise the container. `cfb` in place gives it (§6). Two limits the
  rule has to state: a compressed stream that is touched changes whole (compression is not
  canonical), and a write that changes a `MODULEOFFSET` touches all of `dir`. At the zip
  level, `vbaProject.bin` is one part rewritten whole, which is an ordinary part edit.
- **ADR-0002 (own parser over a library).** Same reasoning: `ovba` exposes too little, is
  stale and pins `cfb` 0.10, and the write path needs exact stream and record positions
  anyway. Own MS-OVBA code (codec and `dir` walker, a few hundred lines) over `cfb`, as
  xlsplice's own XML code sits over `roxmltree` and `zip`.
- **ADR-0006 (the oracle).** Today it answers clean, repair or unavailable. For VBA it needs
  a second question: *which code ran*.

On new tool against xlsplice verb, the owner now leans towards a new tool, and the evidence
does not argue against it. The VBA layer shares nothing with xlsplice's worksheet model;
`vbaProject.bin` is the same structure in `.xlsm`, `.xlsb`, `.docm` and, as a storage, inside
`.xls` and `.doc`, so a tool for it reaches past spreadsheets; and xlsplice can still take it
as a library later if a batch ever needs to touch cells and macros at once. What a new tool
must repeat from xlsplice is the package plumbing: zip raw copy, the JSON envelope, exit
codes, the report.

## 9. Recommendation

**Read-only first, as vbasplice.** `list` (modules: name, Unicode name, stream, type,
offset), `get MODULE` (decoded source), `hash` (per module and per project, §7), and
`info` (`_VBA_PROJECT` version, signature parts present, protection lines present). All of
it rests on normative spec text and on `cfb`'s reader, and none of it needs Excel.

**Writes after the oracle answers.** The write that the sources support is a *purge of the
target*: the target module's stream becomes its new compressed source; its `MODULEOFFSET`
becomes 0 in a recompressed `dir`; `_VBA_PROJECT` becomes `CC 61 FF FF 00 00 00`; every
`__SRP_*` is removed; signature parts are refused or removed with their relationship; other
modules' streams are left byte-identical. Open with `open_strict` and refuse what it
refuses, so no repair is written silently. Never offer the stomping shape (source replaced,
caches kept): it runs the old code on matching Excel, and analysis tools flag it.

**The three riskiest unknowns, and how to test each:**

1. **Does Excel, on Mac and on Windows 32/64-bit, open a purged `.xlsm` clean and run the new
   source?** Everything here says yes for `.doc`/`.xls`; nothing seen covers `.xlsm` or Mac.
   Test: a fixture with `Function Probe() As String: Probe = "old"`, written in three
   variants — stomp (p-code kept, version kept), version-only (`0xFFFF`, p-code kept),
   purge — each changing the source to return `"new"`. The oracle opens each, presses
   *Enable Macros* through the accessibility interface the way it presses *No* on the repair
   dialog, runs `Probe` (Excel's AppleScript `run VB macro`, **Not checked**), and reads the
   answer. Expected: stomp gives `"old"` on the Excel that saved the fixture; the other two
   give `"new"` everywhere. This also tells whether module p-code may be kept.
2. **Does Excel accept the spec compressor's output?** It differs from Excel's own; Evil
   Clippy, OfficePurge and LibreOffice ship similar encoders and report working files, but
   none of that was observed here. Test: the same oracle case, plus one source over 4096
   bytes (several chunks) and one with a raw chunk.
3. **Is decompressed source byte-stable across Excel versions that save an unchanged
   project?** If not, the fingerprint needs more normalisation than line endings. Test: a
   read-only pass over the corpus (Excel 14 and 16 packages), and a fixture saved by Mac and
   Windows Excel from the same source.

Lesser unknowns: whether a cache-less project raises the repair dialog (the oracle would
see it); how Excel treats a present-but-invalid signature; whether purged p-code left in free
sectors matters to the caller (removing it means rewriting the whole container, which the
splice rule forbids, so it would be a separate, explicit operation).
