# The oracle hands Excel the file through LaunchServices and reads its answer off the screen

This decision moved, with the oracle it explains, to the `office-oracle` crate,
where it is ADR-0001:
[`docs/adr/0001-the-oracle-hands-excel-the-file-and-reads-the-screen.md`](https://github.com/niko86/office-oracle/blob/master/docs/adr/0001-the-oracle-hands-excel-the-file-and-reads-the-screen.md).

The oracle left this repository so that another tool could ask Excel the same
questions without a second copy of how to ask. xlsplice takes it as a git
dev-dependency pinned by `rev`, and its oracle cases stay here, in
`tests/oracle.rs`, beside the writer they judge.
