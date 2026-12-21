# Releasing

Cutting a release is building the binary on each operating system that gets
one, packing it with the skill file and the licence, and attaching the
archives to a GitHub Release.

**The builds can be done by hand, on the machines themselves.** That was once
forced: while this repository was private its Actions minutes were limited and
a macOS runner spent them ten times over. It is public now, so the minutes are
free and `release.yml` is the cheaper path for every platform — it still has to
be started deliberately, because a release is a deliberate act. What follows is
the by-hand path, which is what to do when a machine is to hand or the runners
are not.

Nothing here is clever. It is written down so that a release cut six months
from now is the same shape as this one.

## What an archive holds

One directory named for the version and target, holding the binary, `SKILL.md`
and `LICENSE`:

| Target                | Built on            | Archive                                           |
|-----------------------|---------------------|---------------------------------------------------|
| `aarch64-apple-darwin`| the Mac             | `xlsplice-vX.Y.Z-aarch64-apple-darwin.tar.gz`     |
| `x86_64-pc-windows-msvc` | the Windows machine | `xlsplice-vX.Y.Z-x86_64-pc-windows-msvc.zip`   |
| `x86_64-unknown-linux-gnu` | a container or a runner | `xlsplice-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz` |

The names are what `README.md` tells a reader to download, and what a caller
looking for a binary expects. They are not decorative.

## Before anything is built

1. **The version in `Cargo.toml` is the version being released.** The tag is
   that version with a `v` in front: `version = "0.1.0"` is tagged `v0.1.0`.
   If the version is being changed, change it, run `cargo check` so
   `Cargo.lock` follows, and commit both together — every build below uses
   `--locked`, which fails if the two disagree. The change goes through a pull
   request of its own, titled `Version 0.1.0`, as v0.1.9's, v0.1.10's and
   v0.1.11's did, since the owner merges every change to master. The tag goes
   on that pull request's merge commit.

2. **The suite is green, and so is the oracle.** `cargo test` everywhere, and
   `scripts/oracle.sh "$XLSPLICE_CORPUS_SMALL"` on the Mac at the bump's head,
   because a release is the one moment the Excel verdict is worth having fresh.
   The small corpus is the release's. With the fixtures, its 7 packages took
   607 s at v0.1.10 and 1,161 s at v0.1.11; the large corpus is 1,576
   packages, which Excel opens one at a time. Wait for the oracle before the
   bump merges. A Repair stops the release, and a bump
   already merged would leave master naming a version that was never released.

3. **The notes are written and read** (below), before anything is tagged. The
   owner reads them and says when to tag.

4. **Tag it with the notes and push the tag.**

   ```
   git tag -a v0.1.0 --cleanup=verbatim -F notes-v0.1.0.md
   git push origin v0.1.0
   ```

   Without `--cleanup=verbatim`, git deletes every line of the notes that
   starts with `#`, which is every heading.

   No workflow runs when you do this. The tag is what every machine below
   checks out, so that three binaries are three builds of one commit rather
   than of whatever each machine happened to have.

## On the Mac

```
git fetch --tags && git checkout v0.1.0
cargo build --release --locked

name=xlsplice-v0.1.0-aarch64-apple-darwin
mkdir -p "staging/$name"
cp target/release/xlsplice SKILL.md LICENSE "staging/$name/"
tar -C staging -czf "$name.tar.gz" "$name"

./staging/$name/xlsplice version    # says the version being released
```

## On the Windows machine

PowerShell, from the root of a checkout. A Rust toolchain is needed:
`winget install --id Rustlang.Rustup`, then a fresh terminal so `cargo` is on
`PATH`.

```powershell
git fetch --tags
git checkout v0.1.0
cargo build --release --locked

$name = "xlsplice-v0.1.0-x86_64-pc-windows-msvc"
New-Item -ItemType Directory -Force -Path "staging\$name" | Out-Null
Copy-Item target\release\xlsplice.exe "staging\$name\"
Copy-Item SKILL.md, LICENSE "staging\$name\"
Compress-Archive -Path "staging\$name" -DestinationPath "$name.zip" -Force

& "staging\$name\xlsplice.exe" version
```

Copy the `.zip` back to whichever machine is publishing — a share, `scp`, or
`gh release upload` from the Windows machine itself once the release exists.

## Linux

There is no Linux machine here, so there are three honest options.

- **Don't ship one.** If nothing consumes it, its absence costs nothing. Say
  so in the release notes rather than leaving a reader wondering.
- **A container on the Mac**, if Docker is running:

  ```
  docker run --rm -v "$PWD:/src" -w /src rust:latest \
    cargo build --release --locked --target x86_64-unknown-linux-gnu
  ```

  then pack it the same way as the Mac archive, with the Linux target's name.
- **The workflow.** A Linux runner bills at 1×, which is the cheapest minute
  Actions sells. See below.

## The release notes

`--generate-notes` lists the titles of the pull requests merged since the last
release, and says nothing of what changed for a caller. v0.1.7's notes had to
be edited after publishing to add an exit-code change. So the notes are a file
written first, with the generated list after it. They are kept outside the
repository, and they name no corpus file, template or sheet: counts only.

- **For callers** comes first, in three parts. *New* holds new verbs, keys and
  fields. *Changed* holds exit codes, messages, output, R1C1 forms, and the
  Rust library's public types. *Checked* gives the measurements below.
- **Each before-and-after claim is seen on both binaries**, the last release's
  and this one's, against `tests/fixtures/`. `scripts/corpus-compare.py` leaves
  both built, at `target/corpus-compare/bin-base/xlsplice` and
  `bin-head/xlsplice`. Say what an older binary does with a new key, since a
  caller may send it to one.
- **Byte-identity is claimed against the last release only when measured
  against its tag:** `scripts/corpus-compare.py --writes --base <the last
  tag>` over both corpora. Say which writes the compare's operation set never reaches, so
  that a 0 is not read as covering them.
- **The oracle's counts** go in *Checked*: cases passed, corpus outputs opened
  clean, and the negative control's Repair.

## Publishing

With the tag pushed:

```
gh release create v0.1.0 --title "v0.1.0" --notes-file notes-v0.1.0.md --generate-notes --verify-tag
```

The generated list carries each pull request's title as it was merged,
`FINAL: ` prefixes included. Strip them, and put the body back with
`gh release edit v0.1.0 --notes-file <the stripped body>`.

Then build the archives: `gh workflow run release.yml -f tag=v0.1.0 -f
platforms=all` (see the last section), or by hand as above.

To add an archive to a release that already exists — the Windows zip arriving
after the fact, say:

```
gh release upload v0.1.0 xlsplice-v0.1.0-x86_64-pc-windows-msvc.zip
```

## Afterwards

- Download one archive the way `README.md` tells a reader to, unpack it, and
  run the binary. A release nobody has installed is a release nobody has
  tested.
- On macOS, a binary fetched with `gh` is not quarantined and one fetched
  through a browser is. `README.md` says so; check that it is still true.

## The workflow, when a machine is not to hand

`.github/workflows/release.yml` builds the same archives on GitHub's runners.
It runs only when started by hand, from the Actions tab or:

```
gh workflow run release.yml -f tag=v0.1.0 -f platforms=linux
```

`platforms` is `linux` or `all`. It checks out the tag, refuses to build if
the tag and `Cargo.toml` disagree, and attaches what it built to the release —
creating it if it does not exist yet, uploading to it if it does. So it can be
used for the whole release, or for the one platform whose machine is elsewhere.

Minutes were billed at 1× on Linux, 2× on Windows and 10× on macOS against a
limited allowance, which is why the builds above were done by hand. A public
repository is billed none of it, so the workflow is now the ordinary path and
the by-hand builds are the fallback rather than the rule.
