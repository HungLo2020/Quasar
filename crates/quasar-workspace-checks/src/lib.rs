//! Workspace-wide architecture checks, run by `cargo test`.
//!
//! The checks live in `tests/` and read the workspace `Cargo.lock`, manifests
//! and sources; here is what they share.

use std::fs;
use std::path::{Path, PathBuf};

/// The libraries that work without the engine layer (`quasar-ecs`,
/// `quasar-runtime` and what is built on them). Every other crate counts as
/// part of the layer, which these may not depend on.
pub const LIBRARIES: &[&str] = &[
    "quasar-animation",
    "quasar-app",
    "quasar-assets",
    "quasar-audio",
    "quasar-config",
    "quasar-core",
    "quasar-desktop",
    "quasar-diagnostics",
    "quasar-document",
    "quasar-frame",
    "quasar-http",
    "quasar-icons",
    "quasar-input",
    "quasar-jobs",
    "quasar-liquid",
    "quasar-lsp",
    "quasar-math",
    "quasar-memory",
    "quasar-nav",
    "quasar-net",
    "quasar-outdoors",
    "quasar-particles",
    "quasar-physics",
    "quasar-pictures",
    "quasar-process",
    "quasar-profile",
    "quasar-render-2d",
    "quasar-render-3d",
    "quasar-render-voxel",
    "quasar-sim",
    "quasar-spatial",
    "quasar-storage",
    "quasar-syntax",
    "quasar-terminal",
    "quasar-terrain",
    "quasar-text",
    "quasar-text-view",
    "quasar-tilemap",
    "quasar-tls",
    "quasar-ui",
    "quasar-voxel",
    "quasar-voxel-mesh",
    "quasar-voxel-view",
    "quasar-window",
    "quasar-world",
    "vulkanic-gal",
];

/// The workspace folder.
pub fn root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.ancestors().nth(2).expect("crates/<name>").to_owned()
}

/// The names of the crates under `crates/`, sorted.
pub fn crate_names() -> Vec<String> {
    let folders = fs::read_dir(root().join("crates")).expect("crates directory");
    let mut names: Vec<String> = folders
        .map(|entry| entry.expect("entry").path())
        .filter(|path| path.join("Cargo.toml").is_file())
        .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

/// Every Rust source and `Cargo.toml` of the crates, the examples and the
/// templates, but not those of the crates in `except`.
pub fn sources(except: &[&str]) -> Vec<PathBuf> {
    let except: Vec<_> = except
        .iter()
        .map(|name| root().join("crates").join(name))
        .collect();
    let mut found = Vec::new();
    let mut folders: Vec<_> = ["crates", "examples", "templates"]
        .map(|folder| root().join(folder))
        .into();
    while let Some(folder) = folders.pop() {
        if except.contains(&folder) || folder.ends_with("target") {
            continue;
        }
        for entry in fs::read_dir(folder).expect("folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") || path.ends_with("Cargo.toml") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}
