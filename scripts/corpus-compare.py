#!/usr/bin/env python3
"""Compare what two builds of xlsplice write, over every package of a corpus.

    python3 -I scripts/corpus-compare.py [--base REF] [--writes] [--tty-every N] [--names] [DIR ...]

The base is a git ref. Unless one is given it is `origin/master`, fetched
first: the local `master` can be behind it, and on 2026-12-16 a comparison
ran against a local `master` a merge behind without saying so. The other
side is this checkout's working tree, uncommitted changes and all, as it stands
when the run starts: the head is built before any package is compared, so an
edit made while the comparisons run is not in it, and the report says whether
the tree it built had uncommitted changes. An edit made during the build itself
is caught by reading the tree's status before the build and after, and the run
stops rather than report on a binary that matches neither. The tree is free to
edit once the run has printed its `N packages` line, since both builds have
ended by then and nothing is built again. Both are built here,
each into its own target directory under target/corpus-compare/, the base
from its own detached worktree, and both binaries are named `xlsplice` so
that what clap writes about itself is the same on both sides. Nothing is
taken from target/release: a binary copied from there can predate the source
beside it, and on 2026-12-10 one did, and reported 3,538 differences that
were not there.

The packages are every .xlsx and .xlsm under each DIR, or under
XLSPLICE_CORPUS when no DIR is given, as `scripts/corpus.py` finds them: it
is the one home of which files count. They are read where they are and never
copied.

Each package is put through every reading verb (`sheets`, `names`, `props
get`, `calc`, `diff` against itself, `cells` plain, under `--r1c1` and under
`--formulas --strings`, `merged`, `validations`, `formulas`, `get` plain and
under `--r1c1` on a handful of its cells and three cells it does not hold)
and one `set --dry-run`, each with and without `--json`, down a pipe.

None of those writes a package, so with `--writes` each package is also put
through the writing verbs: `calc --full-calc-on-load`, a `set` of a number
far below the used range, a `set --replace-formula` of text at A1, a `clear
--replace-formula` of one cell and of a small range, and a block of a small
CSV file with `set --csv`, at A1 with `--replace-formula` and far below the
used range, each with and without `--json`. The block at A1 is often refused,
since it cuts a merged area in most packages, so the one far below is what
proves a block's written bytes. Each write runs on the base and then on the head with the same
`--out` path, so that a path either prints is the same on both sides, and
what is compared is the exit code, stdout, stderr and the bytes of the
package written. A written package is derived from the corpus, so it is
written under the system's temporary directory, never inside this
repository, and deleted as soon as both sides are read.

For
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
import hashlib
import json
import os
import pty
import select
import shutil
import subprocess
import sys
import tempfile
import tty
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
WORK = ROOT / "target" / "corpus-compare"
DEFAULT_BASE = "origin/master"

# `python3 -I` leaves the script's own directory off the path, which is what
# keeps a planted module out; this puts back only that directory, to reach
# the module beside it that says which files are packages.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from corpus import directories, packages  # noqa: E402

# The block the write cases put at A1: a number, text, and an empty field,
# which clears its cell.
BLOCK = "1,two\n,4\n"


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


def tree_state():
    """A digest of the working tree as the head is built from it: every change
    against HEAD, and the bytes of every untracked file, so that an edit to a
    file already changed shows as well as a new one."""
    digest = hashlib.sha256(git("diff", "HEAD", "--binary").encode())
    for name in sorted(git("ls-files", "--others", "--exclude-standard").splitlines()):
        digest.update(name.encode())
        digest.update((ROOT / name).read_bytes())
    return digest.hexdigest()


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


def written(binary, args, out):
    """Run a write to `out`, and give back what it said and the package it wrote."""
    at = args.index("--")
    code, stdout, stderr = piped(binary, [*args[:at], "--out", out, *args[at:]])
    try:
        with open(out, "rb") as package:
            return code, stdout, stderr, package.read()
    except FileNotFoundError:
        return code, stdout, stderr, None
    finally:
        if os.path.exists(out):
            os.remove(out)


def write_cases(sheets, package, csv):
    """The writes for one package, as (kind, args): `--out` goes in before `--` when each runs."""
    verbs = [["calc", "--full-calc-on-load", "@"]]
    if sheets:
        quoted = "'" + sheets[0].replace("'", "''") + "'"
        verbs += [
            ["set", "--type", "number", "@", f"{quoted}!XFA1048000", "1"],
            ["set", "--type", "text", "--replace-formula", "@", f"{quoted}!A1", "x"],
            ["clear", "--replace-formula", "@", f"{quoted}!B2"],
            ["clear", "--replace-formula", "@", f"{quoted}!B2:D4"],
            ["set", "--type", "auto", "--replace-formula", "--csv", csv, "@", f"{quoted}!A1"],
            ["set", "--type", "auto", "--csv", csv, "@", f"{quoted}!XFA1048000"],
        ]
    out = []
    for shape in (["--json"], []):
        for verb in verbs:
            at = verb.index("@")
            args = [*verb[:at], *shape, "--", package, *verb[at + 1 :]]
            kind = "write " + " ".join(word for word in verb[:at] + shape if word != csv)
            if ":" in verb[-1]:
                kind += " (range)"
            out.append((kind, args))
    return out


def worksheets(base, package):
    listed = json.loads(piped(base, ["sheets", "--json", "--", package])[1] or b"{}")
    # A build from before `kind` (#59) lists worksheets only, and says no kind.
    return [
        s["name"] for s in listed.get("sheets", []) if s.get("kind", "worksheet") == "worksheet"
    ]


def cases(base, package):
    """Every comparison for one package, as (kind, args, on a terminal)."""
    sheets = worksheets(base, package)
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
    parser.add_argument("--base")
    parser.add_argument("--writes", action="store_true")
    parser.add_argument("--tty-every", type=int, default=10)
    parser.add_argument("--names", action="store_true")
    parser.add_argument("dirs", nargs="*")
    options = parser.parse_args()
    if options.base is None:
        options.base = DEFAULT_BASE
        fetched = subprocess.run(["git", "fetch", "--quiet", "origin", "master"], cwd=ROOT)
        if fetched.returncode:
            print(f"could not fetch origin: comparing with {DEFAULT_BASE} as last fetched", file=sys.stderr)
    dirs = directories(options.dirs)
    if not dirs:
        print("no corpus: give a directory, or set XLSPLICE_CORPUS", file=sys.stderr)
        return 2
    found = packages(dirs)
    if not found:
        print("no .xlsx or .xlsm under the corpus given", file=sys.stderr)
        return 2

    base, worktree = built(options.base)
    try:
        before = tree_state()
        head, _ = built(None)
        if tree_state() != before:
            print(
                "the working tree changed while the head was built, so the binary may match "
                "neither state: run again once nothing is being edited",
                file=sys.stderr,
            )
            return 2
        return compared_all(options, found, base, head)
    finally:
        git("worktree", "remove", "--force", str(worktree))


def compared_all(options, found, base, head):
    """Run every comparison, print the counts, and say whether anything differed."""
    dirty = " (with uncommitted changes)" if git("status", "--porcelain") else ""
    print(f"base {options.base} at {git('rev-parse', '--short', options.base)}")
    print(f"head the working tree at {git('rev-parse', '--short', 'HEAD')}{dirty}")
    print(f"{len(found)} packages", flush=True)

    scratch = tempfile.mkdtemp(prefix="xlsplice-corpus-compare-")
    csv = os.path.join(scratch, "block.csv")
    with open(csv, "w", encoding="utf-8", newline="") as block:
        block.write(BLOCK)

    def compare(numbered):
        number, package = numbered
        results = []
        for kind, args, terminal in cases(base, package):
            if terminal and (options.tty_every == 0 or number % options.tty_every):
                continue
            run = on_a_terminal if terminal else piped
            results.append((number, package, kind, run(base, args) == run(head, args)))
        if options.writes:
            out = os.path.join(scratch, f"{number}{Path(package).suffix.lower()}")
            for kind, args in write_cases(worksheets(base, package), package, csv):
                results.append((number, package, kind, written(base, args, out) == written(head, args, out)))
        return results

    compared, differing, by_kind, first = 0, 0, {}, []
    try:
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
    finally:
        shutil.rmtree(scratch, ignore_errors=True)

    print(f"comparisons {compared}, differences {differing}")
    for kind, count in sorted(by_kind.items()):
        print(f"  {kind}: {count}")
    for line in first:
        print(f"  first: {line}")
    return 1 if differing else 0


if __name__ == "__main__":
    sys.exit(main())
