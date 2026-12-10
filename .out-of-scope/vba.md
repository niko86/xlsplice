# Reading VBA

xlsplice does not read the VBA project inside a macro package. It leaves
`xl/vbaProject.bin` byte-identical, as it leaves every part it is not told to
change, and that is all it does with it.

## Why this is out of scope

Reading a VBA module's source means three layers no part of xlsplice touches:
the Compound File Binary container `vbaProject.bin` is, the MS-OVBA
compression of its streams, and the `dir` stream's records, which say where
in each module stream the source starts after the compiled p-code. None of it
is XML, none of it shares anything with how xlsplice reads a package, and a
reader of it is a project of its own size.

It has one: **vbasplice** (`niko86/vbasplice`), a sibling tool that does for
the VBA project what xlsplice does for the package. Its first release reads
any OOXML package (`.xlsm`, `.xlsb`, `.docm`, `.pptm`) and lists the modules,
gives a module's source, and fingerprints a project by its source alone, so
that a re-save that changes only p-code does not change the fingerprint. A
caller that wants macros reads them there; a caller that wants cells, names,
validations or anything else in the workbook reads them here.

A thin `vba` verb here that called vbasplice as a library was considered and
turned down: it would repeat vbasplice's verbs behind a dependency, and give a
caller two ways to read one thing.

## Prior requests

- #57: "vba: list the VBA modules and their source"
