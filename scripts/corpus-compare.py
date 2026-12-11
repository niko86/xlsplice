#!/usr/bin/env python3
"""Compare what two builds of xlsplice write, over every package of a corpus.

    python3 -I scripts/corpus-compare.py [--base REF] [--tty-every N] [--names] [DIR ...]

The base is a git ref, `master` unless given; the other side is this
checkout's working tree, uncommitted changes and all. Both are built here,
each into its own target directory under target/corpus-compare/, the base
from its own detached worktree, and both binaries are named `xlsplice` so
that what clap writes about itself is the same on both sides. Nothing is
taken from target/release: a binary copied from there can predate the source
beside it, and on 2026-12-10 one did, and reported 3,538 differences that
were not there.

The packages are every .xlsx and .xlsm under each DIR, or under
XLSPLICE_CORPUS when no DIR is given, skipping Office lock files (`~$`) and
any directory named `src`. They are read where they are and never copied.

Each package is put through every reading verb (`sheets`, `names`, `props
get`, `calc`, `diff` against itself, `cells` plain, under `--r1c1` and under
`--formulas --strings`, `merged`, `validations`, `formulas`, `get` plain and
under `--r1c1` on a handful of its cells and three cells it does not hold)
and one `set --dry-run`, each with and without `--json`, down a pipe. For
every Nth package (`--tty-every`, 10 unless given; 0 for none) four of them
are run again on a terminal, which is where JSON is pretty and rows are an
aligned table. The terminal is a pseudo-terminal in raw mode, read directly:
`script(1)` relays what a program writes in chunks of its own and adds bytes
of its own at their edges, and on 2026-12-10 that made 253 comparisons
differ that wrote the same bytes.

A comparison is stdout, stderr and the exit code, byte for byte. What is
printed is counts: comparisons, differences by kind, and the first few
differences by package number. Package paths are printed only with
`--names`, because a corpus's names can be its owner's business; never paste
them anywhere public. Exits 0 when nothing differs, 1 when something does,
and 2 when it could not compare.
"""

import argparse
import json
import os
import pty
import select
import subprocess
import sys
import tty
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "corpus-compare"


def built(ref):
    """Build `ref` (None for the working tree) and give back its binary."""
    if ref is None:
        source, label = ROOT, "head"
    else:
        sha = git("rev-parse", "--verify", f"{ref}^{{commit}}")
        source, label = WORK / f"worktree-{sha[:12]}", "base"
        if not source.exists():
            git("worktree", "add", "--detach", str(source), sha)
    target = WORK / f"target-{label}"
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--quiet", "--bin", "xlsplice"],
        cwd=source,
        env={**os.environ, "CARGO_TARGET_DIR": str(target)},
        check=True,
    )
    binary = WORK / f"bin-{label}" / "xlsplice"
    binary.parent.mkdir(parents=True, exist_ok=True)
    binary.write_bytes((target / "release" / "xlsplice").read_bytes())
    binary.chmod(0o755)
    return binary, source


def git(*args):
    return subprocess.run(
        ["git", *args], cwd=ROOT, check=True, capture_output=True, text=True
    ).stdout.strip()


def piped(binary, args):
    out = subprocess.run([str(binary), *args], capture_output=True, stdin=subprocess.DEVNULL)
    return out.returncode, out.stdout, out.stderr


def on_a_terminal(binary, args):
    """Run with stdout on a raw pseudo-terminal, and read exactly what was written."""
    leader, follower = pty.openpty()
    tty.setraw(follower)
    process = subprocess.Popen(
        [str(binary), *args], stdin=subprocess.DEVNULL, stdout=follower, stderr=subprocess.PIPE
    )
    # Our copy of the follower stays open until the child has exited: if the
    # child closes the last one before the leader is read, macOS drops what
    # it wrote, and on 2026-12-11 that emptied up to 20 terminal runs in 600 (#85).
    errors = process.stderr.fileno()
    written = {leader: [], errors: []}
    reading = set(written)

    def read_what_is_ready(timeout):
        ready = select.select(list(reading), [], [], timeout)[0]
        for fd in ready:
            chunk = os.read(fd, 65536)
            if chunk:
                written[fd].append(chunk)
            else:
                reading.discard(fd)
        return ready

    try:
        while process.poll() is None:
            read_what_is_ready(0.01)
        # The child is gone and all it wrote is queued: take what is there,
        # without waiting on anything it may have left holding either end.
        while reading and read_what_is_ready(0):
            pass
    finally:
        os.close(follower)
        os.close(leader)
        process.stderr.close()
        process.wait()
    return process.returncode, b"".join(written[leader]), b"".join(written[errors])


def packages(dirs):
    found = []
    for root in dirs:
        for directory, subdirectories, files in os.walk(root):
            subdirectories[:] = sorted(d for d in subdirectories if d != "src")
            for name in sorted(files):
                if name.startswith("~$") or not name.lower().endswith((".xlsx", ".xlsm")):
                    continue
                found.append(os.path.join(directory, name))
    return found


def cases(base, package):
    """Every comparison for one package, as (kind, args, on a terminal)."""
    listed = json.loads(piped(base, ["sheets", "--json", "--", package])[1] or b"{}")
    # A build from before `kind` (#59) lists worksheets only, and says no kind.
    sheets = [
        s["name"] for s in listed.get("sheets", []) if s.get("kind", "worksheet") == "worksheet"
    ]
    read = json.loads(piped(base, ["cells", "--json", "--", package, *sheets])[1] or b"{}")
    targets = []
    for block in read.get("sheets", []):
        held = block["cells"]
        targets += [cell["address"] for cell in held[:3] + held[-2:]]
        quoted = "'" + block["sheet"].replace("'", "''") + "'"
        targets += [f"{quoted}!A1", f"{quoted}!XFD1048576", f"{quoted}!ZZ9999"]
    out = []
    for shape in (["--json"], []):
        verbs = [
            ["sheets"],
            ["names"],
            ["props", "get"],
            ["calc"],
            ["diff", "@", package],
            ["cells", "@", *sheets],
            ["cells", "--r1c1", "@", *sheets],
            ["cells", "--formulas", "--strings", "@", *sheets],
            ["merged", "@", *sheets],
            ["validations", "@", *sheets],
            ["formulas", "@", *sheets],
        ]
        if targets:
            verbs += [
                ["get", "@", *targets],
                ["get", "--r1c1", "@", *targets],
                ["set", "--dry-run", "--type", "number", "@", targets[0], "7"],
            ]
        for verb in verbs:
            at = verb.index("@") if "@" in verb else len(verb)
            args = [*verb[:at], *shape, "--", package, *verb[at + 1 :]]
            kind = " ".join(word for word in verb[:at] + shape)
            out.append((kind, args, False))
    for verb in (["cells", "--json"], ["cells"], ["formulas", "--json"]):
        out.append(("terminal " + " ".join(verb), [*verb, "--", package, *sheets], True))
    out.append(("terminal sheets", ["sheets", "--", package], True))
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--base", default="master")
    parser.add_argument("--tty-every", type=int, default=10)
    parser.add_argument("--names", action="store_true")
    parser.add_argument("dirs", nargs="*")
    options = parser.parse_args()
    dirs = options.dirs or [d for d in [os.environ.get("XLSPLICE_CORPUS")] if d]
    if not dirs:
        print("no corpus: give a directory, or set XLSPLICE_CORPUS", file=sys.stderr)
        return 2
    found = packages(dirs)
    if not found:
        print("no .xlsx or .xlsm under the corpus given", file=sys.stderr)
        return 2

    base, worktree = built(options.base)
    try:
        head, _ = built(None)
        return compared_all(options, found, base, head)
    finally:
        git("worktree", "remove", "--force", str(worktree))


def compared_all(options, found, base, head):
    """Run every comparison, print the counts, and say whether anything differed."""
    dirty = " (with uncommitted changes)" if git("status", "--porcelain") else ""
    print(f"base {options.base} at {git('rev-parse', '--short', options.base)}")
    print(f"head the working tree at {git('rev-parse', '--short', 'HEAD')}{dirty}")
    print(f"{len(found)} packages", flush=True)

    def compare(numbered):
        number, package = numbered
        results = []
        for kind, args, terminal in cases(base, package):
            if terminal and (options.tty_every == 0 or number % options.tty_every):
                continue
            run = on_a_terminal if terminal else piped
            results.append((number, package, kind, run(base, args) == run(head, args)))
        return results

    compared, differing, by_kind, first = 0, 0, {}, []
    with ThreadPoolExecutor(max_workers=min(6, os.cpu_count() or 1)) as pool:
        for results in pool.map(compare, enumerate(found, 1)):
            for number, package, kind, same in results:
                compared += 1
                if same:
                    continue
                differing += 1
                by_kind[kind] = by_kind.get(kind, 0) + 1
                if len(first) < 5:
                    first.append(f"package {number}" + (f" ({package})" if options.names else "") + f": {kind}")

    print(f"comparisons {compared}, differences {differing}")
    for kind, count in sorted(by_kind.items()):
        print(f"  {kind}: {count}")
    for line in first:
        print(f"  first: {line}")
    return 1 if differing else 0


if __name__ == "__main__":
    sys.exit(main())
