//! `docs/adr/README.md` has a line for every ADR, so that checking a design
//! against the decisions already made is one read of one file. An ADR left
//! out of it is a decision a design is never checked against: #168 built the
//! shared parse ADR-0005 turned down, and only the review found it.

use std::fs;
use std::path::Path;

#[test]
fn every_adr_has_a_line_in_the_index() {
    let adr = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/adr");
    let index = fs::read_to_string(adr.join("README.md")).expect("the index is there");
    let mut missing: Vec<String> = fs::read_dir(&adr)
        .expect("the ADR folder is there")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.ends_with(".md") && name != "README.md")
        .filter(|name| !index.contains(&format!("]({name})")))
        .collect();
    missing.sort();
    assert!(
        missing.is_empty(),
        "docs/adr/README.md has no line linking {missing:?}; give each one what it decides and \
         what it turns down"
    );
}
