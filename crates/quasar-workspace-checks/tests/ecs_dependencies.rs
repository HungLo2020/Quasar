//! Games and other crates use the ECS only through `quasar-ecs`, the same
//! way they use wgpu only through `vulkanic-gal` (REQUIREMENTS.md item 20).

use std::fs;
use std::path::{Path, PathBuf};

// The facade, its macros, and this checker (which names the paths it bans).
const OWNERS: &[&str] = &["quasar-ecs", "quasar-ecs-macros", "quasar-workspace-checks"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn members() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in ["crates", "examples"] {
        for entry in fs::read_dir(root().join(dir)).expect("workspace directory") {
            let path = entry.expect("entry").path();
            if path.join("Cargo.toml").is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.file_name().is_some_and(|n| n != "target") {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn is_owner(member: &Path) -> bool {
    member
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| OWNERS.contains(&n))
}

#[test]
fn only_quasar_ecs_depends_on_bevy() {
    let mut violations = Vec::new();
    for member in members().iter().filter(|m| !is_owner(m)) {
        let manifest = fs::read_to_string(member.join("Cargo.toml")).expect("manifest");
        for line in manifest.lines() {
            let line = line.trim_start();
            if line.starts_with("bevy") && line.contains('=') {
                violations.push(format!("{}: {line}", member.display()));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "depend on quasar-ecs instead of Bevy:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn only_quasar_ecs_names_bevy_in_source() {
    let mut violations = Vec::new();
    for member in members().iter().filter(|m| !is_owner(m)) {
        let mut files = Vec::new();
        sources(member, &mut files);
        for file in files {
            let text = fs::read_to_string(&file).unwrap_or_default();
            if text.contains("bevy_ecs::") || text.contains("bevy_tasks::") {
                violations.push(file.display().to_string());
            }
        }
    }
    assert!(
        violations.is_empty(),
        "use quasar_ecs paths instead of Bevy's:\n  {}",
        violations.join("\n  ")
    );
}

#[test]
fn the_facade_still_owns_bevy() {
    let manifest =
        fs::read_to_string(root().join("crates/quasar-ecs/Cargo.toml")).expect("manifest");
    assert!(
        manifest.contains("bevy_ecs = { version = \"="),
        "quasar-ecs pins bevy_ecs exactly"
    );
}

/// The integrated layer sits on top of the crates: no lower crate may depend
/// on it (requirement 17, the layer is optional).
#[test]
fn lower_crates_do_not_depend_on_the_engine_layer() {
    // Engine-layer crates, which may depend on each other.
    const LAYER: &[&str] = &[
        "quasar",
        "quasar-components",
        "quasar-ecs",
        "quasar-ecs-macros",
        "quasar-reflect",
        "quasar-runtime",
        "quasar-scene",
        "quasar-test",
        "quasar-tools",
        "quasar-workspace-checks",
        "quasar-world",
        "quasar-voxel-world",
        "quasar-brush",
        "quasar-bridge",
        "quasar-render-graph",
        "quasar-replicate",
        "quasar-script",
        "quasar-systems",
        "quasar-editor",
    ];
    let banned = [
        "quasar-ecs",
        "quasar-runtime",
        "quasar-test",
        "quasar-tools",
        "quasar-reflect",
        "quasar-scene",
        "quasar-components",
        "quasar-world",
        "quasar-voxel-world",
        "quasar-brush",
        "quasar-bridge",
        "quasar-render-graph",
        "quasar-replicate",
        "quasar-script",
        "quasar-systems",
        "quasar-editor",
        "quasar ",
    ];
    let mut violations = Vec::new();
    for member in members() {
        let name = member.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if member.starts_with(root().join("examples")) || LAYER.contains(&name) {
            continue;
        }
        let manifest = fs::read_to_string(member.join("Cargo.toml")).expect("manifest");
        for line in manifest.lines() {
            let line = line.trim_start();
            let key = format!("{} ", line.split(['=', '.']).next().unwrap_or("").trim());
            if banned
                .iter()
                .any(|b| key.starts_with(b) && key.trim() == b.trim())
            {
                violations.push(format!("{name}: {line}"));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "lower crates must not depend on the engine layer:\n  {}",
        violations.join("\n  ")
    );
}
