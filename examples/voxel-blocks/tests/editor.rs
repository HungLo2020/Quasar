//! Editor gate (E6): the hut structure in `assets/structures` is made only
//! by the editor's voxel plugin actions, from the script in
//! `tests/editor/hut.actions`, and the game stamps it into its world.
//!
//! Run with `QUASAR_BLESS=1` after changing the script to rewrite the
//! committed structure.
use quasar_editor::tools::voxel::VoxelPlugin;
use quasar_editor::{ActionRequest, Editor, OpenSchema};
use quasar_math::IVec3;
use quasar_scene::Scene;
use quasar_voxel_world::structure::Structure;
use std::path::Path;
use std::sync::Arc;
use voxel_blocks::world::BlockWorld;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Runs the action script in an empty asset folder; returns the file it
/// wrote.
fn build_hut() -> String {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = Editor::new(Scene::new("tools"), Arc::new(OpenSchema), dir.path()).unwrap();
    let content = voxel_blocks::content::Content::new();
    let blocks: Vec<String> = content.catalog.defs()[1..]
        .iter()
        .map(|d| d.name.clone())
        .collect();
    editor.add_plugin(VoxelPlugin::with_blocks(blocks)).unwrap();
    let script = std::fs::read_to_string(root().join("tests/editor/hut.actions")).unwrap();
    for (n, line) in script
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let request = ActionRequest::from_value(serde_json::from_str(line).unwrap()).unwrap();
        // Only plugin actions and the editor's own document actions.
        assert!(
            ["voxel.", "doc.", "tool.", "undo", "redo"]
                .iter()
                .any(|p| request.action.starts_with(p)),
            "line {}: {} is not an editor action for documents",
            n + 1,
            request.action
        );
        editor
            .perform(request)
            .unwrap_or_else(|e| panic!("line {}: {e}", n + 1));
    }
    std::fs::read_to_string(dir.path().join("structures/hut.structure.json")).unwrap()
}

#[test]
fn the_hut_is_made_by_editor_actions_and_stamps_into_the_world() {
    let made = build_hut();
    let committed = root().join("assets/structures/hut.structure.json");
    if std::env::var_os("QUASAR_BLESS").is_some() {
        std::fs::write(&committed, &made).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&committed).unwrap(),
        made,
        "assets/structures/hut.structure.json differs from what the editor script makes (QUASAR_BLESS=1 rewrites it)"
    );
    let hut = Structure::from_json(&made).unwrap();
    // Walls, roof, a door, two windows and a lamp; the undone stone is gone.
    assert_eq!(hut.get([2, 1, 0]), None);
    assert_eq!(hut.get([0, 2, 2]), Some("glass"));
    assert_eq!(hut.get([2, 3, 2]), Some("lamp"));
    assert_eq!(hut.get([2, 1, 2]), None);
    assert_eq!(hut.get([-1, 5, -1]), Some("log"));

    let mut world = BlockWorld::new(11, 2, 2);
    world.sync_meshing = true;
    world.settle();
    let origin = IVec3::new(4, 40, 4);
    assert_eq!(world.stamp(&hut, origin).unwrap(), hut.len());
    world.settle();
    let catalog = &world.content.catalog;
    for (cell, name) in hut.cells() {
        let at = origin + IVec3::from(cell);
        assert_eq!(
            catalog
                .get(world.volume.get(world.ch.block, at))
                .unwrap()
                .name,
            name,
            "{at:?}"
        );
    }
    assert!(world.is_solid(origin + IVec3::new(0, 1, 0)));
    assert!(
        !world.is_solid(origin + IVec3::new(2, 1, 0)),
        "the door is open"
    );
    // The lamp lights the inside.
    assert!(
        world
            .volume
            .get(world.ch.block_light, origin + IVec3::new(2, 2, 2))
            > 10
    );

    let mut bad = Structure::new("bad");
    bad.set([0, 0, 0], Some("no such block")).unwrap();
    assert!(world.stamp(&bad, origin).is_err());
}
