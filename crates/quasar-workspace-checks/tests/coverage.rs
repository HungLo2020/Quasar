//! Every crate is listed in `docs/crates.md` and exercised by
//! `tools/full_checks.py`, and every library and component has its place in
//! the table of `docs/architecture.md`, so a new one cannot silently miss them.

use quasar_workspace_checks::{LIBRARIES, crate_names, root};
use std::fs;

#[test]
fn crate_list_has_every_crate() {
    let list = fs::read_to_string(root().join("docs/crates.md")).expect("crates.md");
    let missing: Vec<_> = crate_names()
        .into_iter()
        .filter(|name| !list.contains(&format!("`{name}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "docs/crates.md does not list: {missing:?}"
    );
}

#[test]
fn full_checks_covers_every_crate() {
    let checks = fs::read_to_string(root().join("tools/full_checks.py")).expect("full_checks.py");
    let missing: Vec<_> = crate_names()
        .into_iter()
        .filter(|name| {
            // `-p name` followed by a space, quote or line end, so
            // `quasar-voxel` is not satisfied by `quasar-voxel-mesh`.
            !checks
                .match_indices(&format!("-p {name}"))
                .any(|(at, found)| {
                    checks[at + found.len()..]
                        .chars()
                        .next()
                        .is_none_or(|next| !(next.is_alphanumeric() || next == '-' || next == '_'))
                })
        })
        .collect();
    assert!(
        missing.is_empty(),
        "tools/full_checks.py never runs: {missing:?}"
    );
}

/// The part of the architecture guide that joins libraries and components.
fn libraries_and_components() -> String {
    let guide = root().join("docs/architecture.md");
    let guide = fs::read_to_string(guide).expect("architecture.md");
    let from = guide.split("### Libraries and their components").nth(1);
    let table = from.and_then(|text| text.split("\n## ").next());
    table.expect("the table").to_owned()
}

#[test]
fn every_library_says_which_component_uses_it() {
    let table = libraries_and_components();
    let mut missing = LIBRARIES.to_vec();
    missing.retain(|name| !table.contains(&format!("`{name}`")));
    assert!(missing.is_empty(), "docs/architecture.md: {missing:?}");
}

#[test]
fn every_component_says_which_library_does_its_work() {
    let table = libraries_and_components();
    let mut missing = Vec::new();
    let files = fs::read_dir(root().join("crates/quasar-components/src")).expect("components");
    for file in files {
        let text = fs::read_to_string(file.expect("entry").path()).expect("a source file");
        let mut derived = false;
        for line in text.lines() {
            if line.starts_with("#[derive(") {
                derived = line.contains("Component");
            }
            let name = ["pub struct ", "pub enum "]
                .iter()
                .find_map(|start| line.strip_prefix(start));
            if let Some(name) = name {
                let end = name.find(|c: char| !c.is_alphanumeric());
                let name = &name[..end.unwrap_or(name.len())];
                if derived && !table.contains(&format!("`{name}`")) {
                    missing.push(name.to_owned());
                }
                derived = false;
            }
        }
    }
    assert!(missing.is_empty(), "docs/architecture.md: {missing:?}");
}
