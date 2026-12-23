//! The `quasar-tilemap` program, on the map of the Island Chase example.
#![cfg(all(feature = "png", feature = "render-2d"))]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_quasar-tilemap"))
        .args(args)
        .output()
        .unwrap()
}

fn works(args: &[&str]) -> Vec<u8> {
    let output = run(args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    output.stdout
}

fn island() -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let map = root.join("../../examples/island-chase/assets/island.tmj");
    map.to_str().unwrap().into()
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// The island in Quasar's own format, in a folder with its picture.
fn built(folder: &Path) -> PathBuf {
    let map = folder.join("built/map.json");
    works(&["build", &island(), "--output", text(&map)]);
    map
}

#[test]
fn a_map_goes_to_tiled_and_back_unchanged() {
    let folder = tempfile::tempdir().unwrap();
    let map = built(folder.path());
    let tiled = folder.path().join("tiled/map.tmj");
    let back = folder.path().join("back/map.json");
    works(&["convert", text(&map), "--tiled", "--output", text(&tiled)]);
    works(&["build", text(&tiled), "--output", text(&back)]);
    assert_eq!(std::fs::read(&map).unwrap(), std::fs::read(&back).unwrap());
}

#[test]
fn previews_show_what_the_camera_sees() {
    let folder = tempfile::tempdir().unwrap();
    let map = built(folder.path());
    let preview = |name: &str, x: &str, y: &str| {
        let picture = folder.path().join(name);
        works(&[
            "preview",
            text(&map),
            "--camera",
            x,
            y,
            "--time",
            "800",
            "--output",
            text(&picture),
        ]);
        std::fs::read(picture).unwrap()
    };
    let camp = preview("camp.png", "100", "100");
    assert_eq!(camp, preview("again.png", "100", "100"));
    assert_ne!(camp, preview("away.png", "700", "500"));
}

#[test]
fn a_changed_tile_is_written() {
    let folder = tempfile::tempdir().unwrap();
    let map = built(folder.path());
    let changed = folder.path().join("changed/map.json");
    works(&[
        "set",
        text(&map),
        "--layer",
        "1",
        "--cell",
        "10",
        "10",
        "--gid",
        "7",
        "--output",
        text(&changed),
    ]);
    works(&["validate", text(&changed), "--assets"]);
    let (map, _) = quasar_tilemap::load(&changed).unwrap();
    assert_eq!(map.tile(1, 10, 10), 7);
}

#[test]
fn bad_input_is_refused_with_a_reason() {
    let folder = tempfile::tempdir().unwrap();
    let map = built(folder.path());
    let mut newer: Value = serde_json::from_slice(&std::fs::read(&map).unwrap()).unwrap();
    newer["quasar_version"] = 99.into();
    let bad = folder.path().join("bad.json");
    std::fs::write(&bad, newer.to_string()).unwrap();
    let refused = run(&["validate", text(&bad)]);
    assert_eq!(refused.status.code(), Some(1));
    let reason: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(reason["error"]["code"], "version");

    assert_eq!(
        run(&["preview", text(&map), "--unknown"]).status.code(),
        Some(2)
    );
    let huge = folder.path().join("huge.png");
    let size = u32::MAX.to_string();
    let huge = run(&[
        "preview",
        text(&map),
        "--size",
        &size,
        &size,
        "--output",
        text(&huge),
    ]);
    assert_eq!(huge.status.code(), Some(1));
}

#[test]
fn broken_and_missing_pictures_are_found() {
    let folder = tempfile::tempdir().unwrap();
    let map = built(folder.path());
    let atlas = map.with_file_name("atlas.png");
    let bytes = std::fs::read(&atlas).unwrap();
    works(&["validate", text(&map), "--assets"]);
    std::fs::write(&atlas, &bytes[..30]).unwrap();
    assert!(!run(&["validate", text(&map), "--assets"]).status.success());
    std::fs::remove_file(&atlas).unwrap();
    assert!(!run(&["validate", text(&map), "--assets"]).status.success());
}

#[test]
fn any_time_can_be_previewed() {
    let folder = tempfile::tempdir().unwrap();
    let picture = folder.path().join("end.png");
    let time = u64::MAX.to_string();
    works(&[
        "preview",
        &island(),
        "--time",
        &time,
        "--output",
        text(&picture),
    ]);
}
