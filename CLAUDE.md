# xlsplice

## Agent skills

### Issue tracker

Issues and specs live in GitHub Issues on `niko86/xlsplice`, driven through the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

The five default triage labels, unchanged: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: one `CONTEXT.md` at the repo root plus `docs/adr/`. See `docs/agents/domain.md`.

## Constraints

- The test corpus is vendor material and lives outside this repository, in the directory named by `XLSPLICE_CORPUS`. Never commit a corpus file, and never copy one into the repository, not even under a gitignored path. To prove a change leaves output byte-identical over it, run `scripts/corpus-compare.py`, with `--writes` when the change touches what a write produces, rather than writing a comparison of your own; its header says how. A one-off count over the corpus finds its packages through `scripts/corpus.py`, so that every number is over the same packages.
- On the owner's Mac, the two corpora are named by `XLSPLICE_CORPUS_LARGE` and `XLSPLICE_CORPUS_SMALL`, set in user-level Claude settings. Pass them as directories (`scripts/corpus-compare.py "$XLSPLICE_CORPUS_LARGE" "$XLSPLICE_CORPUS_SMALL"`), or as `XLSPLICE_CORPUS=` on one command. Leave `XLSPLICE_CORPUS` itself unset in a session, because `cargo test` runs the corpus suites whenever it is set, and over the large corpus they take 40 minutes.
- Before pushing, run the four steps of `.github/workflows/test.yml`: `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, and `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked --document-private-items`. To see a new test fail, run `cargo mutants --file <the source it covers> -- --test <its suite>`. It edits a copy of the tree with a time limit on each run, and its missed list names each edit no test noticed. Run it also on every function the change touches, giving `--re` a regex that matches each function's name, since in #178 that found a test missing from before the change, which no review of the diff could see; give the PR the missed list, saying of each miss why it is harmless or which test now catches it.
- The reference implementation lives outside this repository, in the directory named by `XLSPLICE_REFERENCE`. Parts of it are licence-sensitive: open nothing there that is not plainly its own source, and never run anything against a production system.
- To see where a run spends its time, `python3 -I scripts/hot.py -- <xlsplice arguments>` profiles it on this Mac and prints xlsplice's hot functions by name; its header says what it cannot see.
- This repository is public, so Actions minutes are free. CI is still one Linux `cargo test` job on push and pull request, because that is what the suite needs, not because of a billing limit; `release.yml` builds only when someone starts it by hand; the Excel oracle suite never runs in CI, because it drives a real Excel.
- Read `CONTEXT.md` for vocabulary, and check a design against `docs/adr/README.md` before building it: each line there says what an ADR decides and what it turns down. The design record of 2026-09-11 is in `docs/research/`.
