//! Games and other crates use the ECS only through `quasar-ecs`, the same
//! way they use wgpu only through `vulkanic-gal`.

use quasar_workspace_checks::{LIBRARIES, crate_names, root, sources};
use std::fs;

// The facade, its macros, and this checker (which names the paths it bans).
const OWNERS: &[&str] = &["quasar-ecs", "quasar-ecs-macros", "quasar-workspace-checks"];

#[test]
fn only_quasar_ecs_names_bevy() {
    let mut violations = Vec::new();
    for file in sources(OWNERS) {
        let text = fs::read_to_string(&file).unwrap_or_default();
        if file.ends_with("Cargo.toml") {
            for line in text.lines().map(str::trim_start) {
                if line.starts_with("bevy") && line.contains('=') {
                    violations.push(format!("{}: {line}", file.display()));
                }
            }
        } else if text.contains("bevy_ecs::") || text.contains("bevy_tasks::") {
            violations.push(file.display().to_string());
        }
    }
    assert!(
        violations.is_empty(),
        "use quasar-ecs instead of Bevy:\n  {}",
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

/// The integrated layer sits on top of the libraries and is optional.
#[test]
fn libraries_do_not_depend_on_the_engine_layer() {
    let crates = crate_names();
    let mut violations = Vec::new();
    for name in LIBRARIES {
        let manifest = root().join("crates").join(name).join("Cargo.toml");
        let manifest = fs::read_to_string(manifest).expect("every library in the list exists");
        for line in manifest.lines() {
            let key = line.split(['=', '.']).next().unwrap_or("").trim();
            if crates.iter().any(|it| it == key) && !LIBRARIES.contains(&key) {
                violations.push(format!("{name}: {line}"));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "libraries must not depend on the engine layer (is a new library missing in \
         LIBRARIES of quasar-workspace-checks?):\n  {}",
        violations.join("\n  ")
    );
}
