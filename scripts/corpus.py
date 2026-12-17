"""Which files under a corpus directory are packages: the one home of that rule.

    import sys; sys.path.insert(0, "<this checkout>/scripts")
    from corpus import packages, directories

A package is a file whose name ends in .xlsx or .xlsm, in any case, under one
of the directories given. Two kinds of file are passed over:

- Excel's lock files, whose names start with `~$`. Excel leaves one beside
  every workbook it has open, and it holds no package. On 2026-12-17 a count
  that took them in reported 336 of 1,794 packages where there were 1,576.
- Anything under a directory named `src`. A corpus may keep sources beside its
  packages that are not to be opened at all, so the walk never goes in.

`scripts/corpus-compare.py` walks the corpus through this module, and so
should any one-off count over it, so that every number about the corpus is a
number about the same packages. Paths are given back for reading where they
are: a corpus file is never copied, and a package written from one is never
put inside the repository.
"""

import os


def directories(given):
    """The directories given, or else the one `XLSPLICE_CORPUS` names, if any."""
    return list(given) or [d for d in [os.environ.get("XLSPLICE_CORPUS")] if d]


def packages(dirs):
    """Every package under `dirs`, in a stable order: directories, then names, sorted."""
    found = []
    for root in dirs:
        for directory, subdirectories, files in os.walk(root):
            subdirectories[:] = sorted(d for d in subdirectories if d != "src")
            for name in sorted(files):
                if name.startswith("~$") or not name.lower().endswith((".xlsx", ".xlsm")):
                    continue
                found.append(os.path.join(directory, name))
    return found
