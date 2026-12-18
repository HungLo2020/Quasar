//! Every crate is documented in the README and exercised by
//! `tools/full_checks.py`, so a new crate cannot silently miss either.

use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Package names of every crate under `crates/`.
fn crate_names() -> Vec<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(root().join("crates")).expect("crates directory") {
        let manifest = entry.expect("entry").path().join("Cargo.toml");
        let Ok(text) = fs::read_to_string(&manifest) else {
            continue;
        };
        let name = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("name = \""))
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or_else(|| panic!("{} has no package name", manifest.display()));
        names.push(name.to_owned());
    }
    names.sort();
    names
}

#[test]
fn readme_lists_every_crate() {
    let readme = fs::read_to_string(root().join("README.md")).expect("README.md");
    let missing: Vec<_> = crate_names()
        .into_iter()
        .filter(|name| !readme.contains(&format!("`{name}`")))
        .collect();
    assert!(missing.is_empty(), "README.md does not list: {missing:?}");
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
