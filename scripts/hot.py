#!/usr/bin/env python3
"""Where a run of xlsplice spends its time, as text an agent can read.

    python3 -I scripts/hot.py [--top N] [--trace DIR] -- <xlsplice arguments>

It builds xlsplice in release with line tables into target/hot/, records one
run of it with the given arguments under the Time Profiler of `xctrace`
(Instruments' command line, which macOS has and which needs no sudo), and
prints two lists, the functions named as Rust writes them:

- *self*: the functions the samples were taken in, each with the nearest
  function of xlsplice's own above it, so that time in `memmove` or the XML
  parser says which of xlsplice's functions spent it;
- *inclusive*: xlsplice's own functions by the share of samples they were on
  the stack for, which is where a loop doing too much shows.

It was written after #168, where five places a batch did work that grew with
the batch were each found by sampling with `sample` and reading mangled names
by hand, one profile at a time.

What it cannot see: a function the compiler inlined is counted as its caller,
because the Time Profiler's export gives no inlined frames. In #168
`refuse_a_cell_inside_a_range` was inlined into `batch::decide` and hid there.
`samply record` reads inlined frames from the line tables and shows them in
the Firefox Profiler, which is the tool for a person looking at one.

The command's own output is thrown away, so a run that fails is profiled as
it fails: run the command plainly first. Nothing in the corpus is copied; the
arguments name files where they are. Output names no file beyond what the
arguments named.
"""

import argparse
import collections
import os
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ElementTree
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = ROOT / "target" / "hot"


def built():
    """Build xlsplice in release with line tables, and give back its binary."""
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--quiet", "--bin", "xlsplice"],
        cwd=ROOT,
        env={
            **os.environ,
            "CARGO_TARGET_DIR": str(TARGET),
            "CARGO_PROFILE_RELEASE_DEBUG": "line-tables-only",
        },
        check=True,
    )
    return TARGET / "release" / "xlsplice"


def recorded(binary, arguments, directory):
    """Record one run under the Time Profiler, and give back its samples'
    exported table."""
    trace = Path(directory) / "run.trace"
    subprocess.run(
        [
            "xctrace", "record", "--template", "Time Profiler", "--output", str(trace),
            "--launch", "--", str(binary), *arguments,
        ],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        stdin=subprocess.DEVNULL,
    )
    table = Path(directory) / "time-profile.xml"
    with open(table, "wb") as out:
        subprocess.run(
            [
                "xctrace", "export", "--input", str(trace), "--xpath",
                '/trace-toc/run[@number="1"]/data/table[@schema="time-profile"]',
            ],
            check=True,
            stdout=out,
        )
    return table


def samples(table):
    """Each sample as its weight in nanoseconds and its frames' names, the one
    it was taken in first.

    The export writes each frame, backtrace and weight whole the first time it
    appears, with an `id`, and as a `ref` to that id after."""
    root = ElementTree.parse(table).getroot()
    seen = {element.attrib["id"]: element for element in root.iter() if "id" in element.attrib}

    def whole(element):
        return seen[element.attrib["ref"]] if "ref" in element.attrib else element

    for row in root.iter("row"):
        weight = row.find("weight")
        backtrace = row.find("tagged-backtrace")
        if backtrace is None:
            backtrace = row.find("backtrace")
        if weight is None or backtrace is None:
            continue
        weight = whole(weight)
        backtrace = whole(backtrace)
        frames = [whole(frame).attrib.get("name", "?") for frame in backtrace.findall("frame")]
        yield int(weight.text), frames


def ours(name):
    """Whether a frame is one of xlsplice's own functions."""
    return name.startswith("xlsplice::") or name.startswith("<xlsplice::")


def report(table, top, out=sys.stdout):
    """Print the two lists, from the samples in `table`."""
    total = 0
    alone = collections.Counter()
    under = collections.Counter()
    for weight, frames in samples(table):
        names = [demangled(frame) for frame in frames]
        total += weight
        leaf = names[0] if names else "?"
        owner = next((name for name in names if ours(name)), None)
        via = "" if owner is None or owner == leaf else f"  (in {owner})"
        alone[leaf + via] += weight
        for name in set(name for name in names if ours(name)):
            under[name] += weight
    if not total:
        print("no samples: the run ended before the profiler saw it", file=out)
        return
    print(f"{total / 1e9:.2f} s sampled", file=out)
    for title, counts in (("self", alone), ("inclusive, xlsplice's own", under)):
        print(f"\n{title}:", file=out)
        for name, weight in counts.most_common(top):
            print(f"{100 * weight / total:5.1f}%  {name}", file=out)


def demangled(name):
    """A Rust v0 symbol as Rust writes the path, generic arguments left out;
    any other name as it is."""
    if not name.startswith("_R"):
        return name
    try:
        return V0(name).symbol()
    except (IndexError, ValueError):
        return name


class V0:
    """A reader of the v0 mangling (RFC 2603), as far as a function's path:
    crate, modules, types, impls and trait impls. Generic arguments are read
    to be skipped and shown as `<…>`."""

    BASIC = {
        "a": "i8", "b": "bool", "c": "char", "d": "f64", "e": "str", "f": "f32",
        "h": "u8", "i": "isize", "j": "usize", "l": "i32", "m": "u32", "n": "i128",
        "o": "u128", "p": "_", "s": "i16", "t": "u16", "u": "()", "v": "...",
        "x": "i64", "y": "u64", "z": "!",
    }

    def __init__(self, text):
        self.text = text
        self.at = 2

    def symbol(self):
        if self.text[self.at].isdigit():
            self.number()
        return self.path()

    def peek(self):
        return self.text[self.at]

    def take(self):
        self.at += 1
        return self.text[self.at - 1]

    def number(self):
        start = self.at
        while self.peek().isdigit():
            self.at += 1
        return int(self.text[start:self.at])

    def base62(self):
        if self.peek() == "_":
            self.at += 1
            return 0
        value = 0
        while self.peek() != "_":
            c = self.take()
            digit = (
                ord(c) - 48 if c.isdigit()
                else ord(c) - 97 + 10 if c.islower()
                else ord(c) - 65 + 36
            )
            value = value * 62 + digit
        self.at += 1
        return value + 1

    def backref(self, read):
        target = self.base62() + 2
        here, self.at = self.at, target
        try:
            return read()
        finally:
            self.at = here

    def identifier(self):
        if self.peek() == "s":
            self.at += 1
            self.base62()
        if self.peek() == "u":
            raise ValueError("punycode")
        length = self.number()
        if self.peek() == "_":
            self.at += 1
        name = self.text[self.at:self.at + length]
        self.at += length
        return name

    def path(self):
        tag = self.take()
        if tag == "C":
            return self.identifier()
        if tag == "N":
            namespace = self.take()
            parent = self.path()
            name = self.identifier()
            if namespace.isupper():
                return f"{parent}::{{{'closure' if namespace == 'C' else namespace}}}"
            return f"{parent}::{name}" if name else parent
        if tag == "M":
            self.impl_path()
            return f"<{self.type()}>"
        if tag == "X":
            self.impl_path()
            on = self.type()
            trait = self.path()
            return f"<{on} as {trait}>"
        if tag == "Y":
            on = self.type()
            trait = self.path()
            return f"<{on} as {trait}>"
        if tag == "I":
            inner = self.path()
            while self.peek() != "E":
                self.generic_arg()
            self.at += 1
            return f"{inner}::<…>"
        if tag == "B":
            return self.backref(self.path)
        raise ValueError(f"path tag {tag}")

    def impl_path(self):
        if self.peek() == "s":
            self.at += 1
            self.base62()
        return self.path()

    def generic_arg(self):
        if self.peek() == "L":
            self.at += 1
            self.base62()
        elif self.peek() == "K":
            self.at += 1
            self.const()
        else:
            self.type()

    def const(self):
        if self.peek() == "B":
            self.at += 1
            return self.backref(self.const)
        if self.peek() == "p":
            self.at += 1
            return "_"
        self.type()
        if self.peek() == "n":
            self.at += 1
        while self.peek() != "_":
            self.at += 1
        self.at += 1
        return "…"

    def type(self):
        tag = self.peek()
        if tag in self.BASIC:
            self.at += 1
            return self.BASIC[tag]
        if tag in "RQ":
            self.at += 1
            if self.peek() == "L":
                self.at += 1
                self.base62()
            return ("&" if tag == "R" else "&mut ") + self.type()
        if tag in "PO":
            self.at += 1
            return ("*const " if tag == "P" else "*mut ") + self.type()
        if tag == "A":
            self.at += 1
            inner = self.type()
            self.const()
            return f"[{inner}; …]"
        if tag == "S":
            self.at += 1
            return f"[{self.type()}]"
        if tag == "T":
            self.at += 1
            parts = []
            while self.peek() != "E":
                parts.append(self.type())
            self.at += 1
            return f"({', '.join(parts)})"
        if tag == "F":
            self.at += 1
            if self.peek() == "G":
                self.at += 1
                self.base62()
            if self.peek() == "U":
                self.at += 1
            if self.peek() == "K":
                self.at += 1
                if self.peek() == "C":
                    self.at += 1
                else:
                    self.identifier()
            while self.peek() != "E":
                self.type()
            self.at += 1
            self.type()
            return "fn(…)"
        if tag == "D":
            self.at += 1
            if self.peek() == "G":
                self.at += 1
                self.base62()
            traits = []
            while self.peek() != "E":
                traits.append(self.dyn_trait())
            self.at += 1
            self.at += 1  # the lifetime's L
            self.base62()
            return "dyn " + " + ".join(traits)
        if tag == "B":
            self.at += 1
            return self.backref(self.type)
        return self.path()

    def dyn_trait(self):
        trait = self.path()
        while self.peek() == "p":
            self.at += 1
            self.identifier()
            self.type()
        return trait


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--top", type=int, default=15)
    parser.add_argument("--trace", help="keep the recording in this directory")
    parser.add_argument("arguments", nargs=argparse.REMAINDER)
    options = parser.parse_args()
    arguments = options.arguments[1:] if options.arguments[:1] == ["--"] else options.arguments
    if not arguments:
        parser.error("give the xlsplice arguments after --")
    binary = built()
    if options.trace:
        Path(options.trace).mkdir(parents=True, exist_ok=True)
        report(recorded(binary, arguments, options.trace), options.top)
        return 0
    with tempfile.TemporaryDirectory(prefix="xlsplice-hot-") as directory:
        report(recorded(binary, arguments, directory), options.top)
    return 0


if __name__ == "__main__":
    sys.exit(main())
