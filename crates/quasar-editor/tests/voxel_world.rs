//! Block worlds in the editor: a scene's `VoxelWorld` is edited with
//! actions and tools, saved as text, and there when the game runs without
//! the editor.
use quasar_components::voxel::VoxelViewer;
use quasar_components::{AssetRoot, ComponentsPlugin};
use quasar_editor::plugin::ToolInput;
use quasar_editor::tools::voxel::VoxelPlugin as VoxelTools;
use quasar_editor::tools::voxel::world::GameApp;
use quasar_editor::{ActionRequest, Editor, ViewMode};
use quasar_math::IVec3;
use quasar_reflect::TypeRegistry;
use quasar_runtime::App;
use quasar_scene::{AssetFiles, Scene};
use quasar_systems::voxel::{VoxelPlugin, VoxelTerrains, Voxels};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

const BLOCKS: &str = r##"
[[block]]
name = "grass"
color = "#50a040"
[[block]]
name = "stone"
color = "#808080"
[[block]]
name = "lamp"
color = "#ffe0a0"
light = 12
"##;

/// A game with a kind of terrain of its own: a floor of stone.
fn game(root: &Path) -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, VoxelPlugin));
    app.insert_resource(AssetRoot::folder(root));
    let mut terrains = app.world_mut().resource_mut::<VoxelTerrains>();
    terrains.add("floor", |_, setup| {
        use quasar_voxel::{ChannelId, Chunk, Cube16, Schema, VoxelSource};
        struct Floor(ChannelId<u16>, u16);
        impl VoxelSource<Cube16> for Floor {
            fn generate(&self, _: &Schema, at: IVec3, _: u32, chunk: &mut Chunk<Cube16>) {
                if at.y < 0 {
                    chunk.fill(self.0, self.1);
                }
            }
        }
        let stone = setup.blocks.find("stone").ok_or("no stone")?;
        let block = setup.channels.block;
        Ok(setup.with_source(Floor(block, stone)))
    });
    app
}

fn scene(terrain: &str) -> Scene {
    let world = json!({"blocks": "blocks.toml", "terrain": terrain, "bottom": -32, "height": 96, "distance": 2});
    Scene::from_text(
        &json!({
            "format": 1,
            "name": "level",
            "nodes": [
                {"id": "land", "components": {"Transform": {}, "VoxelWorld": world}},
                {"id": "tree", "components": {"Transform": {"translation": [5.0, 0.0, 5.0]}}}
            ]
        })
        .to_string(),
    )
    .unwrap()
}

/// A project with a block file, and the editor on its scene.
struct Project {
    dir: tempfile::TempDir,
    editor: Editor,
}

impl Project {
    fn new(terrain: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("blocks.toml"), BLOCKS).unwrap();
        let editor = Self::editor(dir.path(), scene(terrain));
        Self { dir, editor }
    }

    fn editor(root: &Path, scene: Scene) -> Editor {
        let registry = game(root)
            .world_mut()
            .remove_resource::<TypeRegistry>()
            .unwrap();
        let mut editor = Editor::new(scene, Arc::new(registry), root).unwrap();
        let path = root.to_owned();
        editor.set_extension(GameApp(Arc::new(move || game(&path))));
        editor.add_plugin(VoxelTools::default()).unwrap();
        editor
    }

    fn act(&mut self, name: &str, args: Value) -> Value {
        self.try_act(name, args.clone())
            .unwrap_or_else(|e| panic!("{name} {args}: {e}"))
    }

    fn try_act(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.editor.perform(ActionRequest::new(name, args))
    }

    /// The block at a cell, as the editor sees it.
    fn block(&mut self, cell: [i32; 3]) -> String {
        let found = self.act("voxel.inspect", json!({ "cell": cell }));
        found["block"].as_str().unwrap().to_owned()
    }

    /// Lets the running game go on until the chunk of a cell is loaded,
    /// which happens in the background.
    fn wait_for(&mut self, cell: [i32; 3]) -> Value {
        for _ in 0..1000 {
            self.act("step", json!({"ticks": 1}));
            let seen = self.act("voxel.inspect", json!({"cell": cell, "node": "land"}));
            if seen["chunk"]["state"] == "loaded" {
                return seen;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("{cell:?} is not loaded");
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("worlds/land.world.json")).unwrap()
    }

    /// The blocks when the saved scene runs without the editor.
    fn played(&self) -> App {
        let mut app = game(self.dir.path());
        let assets = AssetFiles::folder(self.dir.path());
        quasar_scene::ecs::instantiate(app.world_mut(), self.editor.scene(), &assets).unwrap();
        app.world_mut().spawn(VoxelViewer::default());
        app.startup();
        app.run_ticks(2);
        app
    }
}

fn voxels(app: &mut App) -> &Voxels {
    let mut found = app.world_mut().query::<&Voxels>();
    found.single(app.world()).unwrap()
}

#[test]
fn what_the_editor_builds_is_in_the_game() {
    let mut p = Project::new("floor");
    let opened = p.act("voxel.open", json!({}));
    assert_eq!(opened["node"], "land");
    assert_eq!(opened["blocks"], json!(["grass", "stone", "lamp"]));
    // It got a file for what is built in it.
    assert_eq!(opened["path"], "worlds/land.world.json");
    let world = &p.editor.scene().node("land").unwrap().components["VoxelWorld"];
    assert_eq!(world["changes"], "worlds/land.world.json");

    assert_eq!(p.block([3, -1, 3]), "stone");
    let placed = p.act("voxel.place", json!({"cell": [3, 0, 3], "block": "lamp"}));
    assert_eq!(placed["changed"], 1);
    p.act(
        "voxel.fill",
        json!({"from": [40, -3, 0], "to": [44, -1, 9], "air": true}),
    );
    let hill = json!({"center": [-20.0, 0.0, 4.0], "radius": 6, "mode": "add", "block": "grass"});
    assert!(p.act("voxel.sculpt", hill)["changed"].as_u64().unwrap() > 300);
    p.act("voxel.remove", json!({"cells": [[-20, 1, 4]]}));
    let paint = json!({"center": [0.5, -0.5, 30.5], "radius": 3, "shape": "cube", "mode": "paint", "block": "grass"});
    p.act("voxel.sculpt", paint);

    // Each is one step back and forth.
    assert_eq!(p.block([0, -1, 30]), "grass");
    p.act("undo", json!({}));
    assert_eq!(p.block([0, -1, 30]), "stone");
    p.act("undo", json!({}));
    assert_eq!(p.block([-20, 1, 4]), "grass");
    p.act("redo", json!({}));
    p.act("redo", json!({}));
    assert_eq!(p.block([-20, 1, 4]), "air");
    assert_eq!(p.block([0, -1, 30]), "grass");

    // One that changes nothing is no step.
    let steps = |p: &Project| p.editor.documents().is_dirty("worlds/land.world.json");
    p.act("doc.save", json!({}));
    let again = p.act("voxel.place", json!({"cell": [3, 0, 3], "block": "lamp"}));
    assert_eq!(again["changed"], 0);
    assert!(!steps(&p));

    let mut app = p.played();
    let world = voxels(&mut app);
    let name = |x, y, z| world.name(IVec3::new(x, y, z)).to_owned();
    assert_eq!(name(3, 0, 3), "lamp");
    assert_eq!(name(-20, 2, 4), "grass");
    assert_eq!(name(-20, 1, 4), "air");
    assert_eq!(name(42, -2, 5), "air");
    assert_eq!(name(0, -1, 30), "grass");
    assert_eq!(world.light(IVec3::new(4, 0, 3)).block, 11);
    let text = p.file();
    assert!(text.lines().count() < 200, "readable:\n{text}");
}

/// What was built stays when the node gets another name, when a copy of it
/// has the same file, and when it gets another file.
#[test]
fn what_was_built_outlives_its_node() {
    const LAMP: [i32; 3] = [3, 0, 3];
    let lamp = json!({"cell": LAMP, "block": "lamp"});
    let mut p = Project::new("floor");
    p.act("voxel.place", lamp.clone());
    p.act("node.rename", json!({"id": "land", "to": "earth"}));
    assert_eq!(p.block(LAMP), "lamp");
    p.act("undo", json!({}));
    assert_eq!(p.block(LAMP), "lamp");
    p.act("doc.save", json!({}));
    assert!(p.file().contains("lamp"));

    let mut p = Project::new("floor");
    p.act("voxel.place", lamp.clone());
    let copy = p.act("node.duplicate", json!({"ids": ["land"]}));
    let copy = copy["ids"][0].as_str().expect("an id").to_owned();
    let look = |p: &mut Project, node: &str, cell: [i32; 3]| {
        let seen = p.act("voxel.inspect", json!({"cell": cell, "node": node}));
        seen["block"].as_str().unwrap().to_owned()
    };
    assert_eq!(look(&mut p, &copy, LAMP), "lamp");
    // Both show what is built in either.
    for (node, x) in [("land", 5), (&copy, 6)] {
        let cell = [x, 0, 3];
        p.act(
            "voxel.place",
            json!({"node": node, "cell": cell, "block": "grass"}),
        );
        assert_eq!(look(&mut p, "land", cell), "grass");
        assert_eq!(look(&mut p, &copy, cell), "grass");
    }
    p.act("undo", json!({}));
    assert_eq!(look(&mut p, &copy, [6, 0, 3]), "air");
    assert_eq!(look(&mut p, "land", [6, 0, 3]), "air");
    p.act("node.delete", json!({"ids": ["land"]}));
    assert_eq!(look(&mut p, &copy, LAMP), "lamp");
    p.act("doc.save", json!({}));
    assert!(p.file().contains("lamp"));

    let mut p = Project::new("floor");
    p.act("voxel.place", lamp);
    let other = json!({"op": "set_field", "address": "land:VoxelWorld.changes", "value": "worlds/other.world.json"});
    p.act("edit", other);
    assert_eq!(look(&mut p, "land", LAMP), "air");
    p.act("doc.save", json!({}));
    assert!(p.file().contains("lamp"));
}

/// A script makes the same file every time, whatever was looked at before.
#[test]
fn the_same_script_makes_the_same_world() {
    let script = |p: &mut Project| {
        p.act(
            "voxel.sculpt",
            json!({"centers": [[0, 2, 0], [3, 3, 1], [6, 5, 2]], "radius": 4, "block": "stone"}),
        );
        p.act(
            "voxel.sculpt",
            json!({"center": [3, 4, 1], "radius": 6, "mode": "smooth"}),
        );
        p.act(
            "voxel.copy",
            json!({"from": [-4, 0, -4], "to": [10, 12, 6]}),
        );
        p.act("voxel.stamp", json!({"at": [30, 4, -20], "turn": 3}));
        p.act(
            "voxel.restore",
            json!({"from": [0, -9, 0], "to": [4, 9, 4]}),
        );
        p.act("doc.save", json!({}));
        p.file()
    };
    let mut one = Project::new("hills");
    let mut two = Project::new("hills");
    two.act(
        "voxel.inspect",
        json!({"origin": [90, 60, 5], "direction": [0.3, -1, 0]}),
    );
    two.act(
        "voxel.fill",
        json!({"from": [0, 0, 0], "to": [9, 9, 9], "block": "lamp"}),
    );
    two.act("undo", json!({}));
    let text = script(&mut one);
    assert!(text.len() > 1000);
    assert_eq!(text, script(&mut two));
}

#[test]
fn areas_are_copied_turned_and_kept_as_files() {
    let mut p = Project::new("floor");
    p.act(
        "voxel.fill",
        json!({"from": [0, 0, 0], "to": [3, 0, 1], "block": "grass"}),
    );
    p.act(
        "voxel.place",
        json!({"cell": [0, 1, 0], "block": "lamp", "turn": 5}),
    );
    let copied = p.act(
        "voxel.copy",
        json!({"from": [3, 2, 1], "to": [0, 0, 0], "path": "parts/hut.structure.json"}),
    );
    assert_eq!(copied["blocks"], 9);
    // Not even looked at: that alone would take all the memory there is.
    let all = json!({"from": [0, 0, 0], "to": [1_000_000, 0, 1_000_000]});
    assert!(p.try_act("voxel.copy", all).unwrap_err().contains("over"));
    let refused = p.try_act(
        "voxel.copy",
        json!({"from": [0, 0, 0], "to": [1, 1, 1], "path": "parts/hut.structure.json"}),
    );
    assert!(refused.unwrap_err().contains("exists"));

    p.act(
        "voxel.stamp",
        json!({"at": [20, 0, 20], "turn": 1, "path": "parts/hut.structure.json"}),
    );
    let cells = |p: &mut Project, name: &str| {
        let box_ = (0..64).map(|i| [20 + i % 4, i / 16, 20 + i / 4 % 4]);
        box_.filter(|c| p.block(*c) == name).collect::<Vec<_>>()
    };
    let grass = cells(&mut p, "grass");
    assert_eq!(grass.len(), 8);
    assert!(
        grass.iter().all(|c| c[0] < 22 && c[2] < 24),
        "two wide and four long now"
    );
    let lamp = cells(&mut p, "lamp")[0];
    let turned = p.act("voxel.inspect", json!({ "cell": lamp }));
    assert_ne!(turned["turn"], json!(5));

    // The same tools work on the structure itself.
    p.act("doc.open", json!({"path": "parts/hut.structure.json"}));
    p.act("voxel.place", json!({"cell": [9, 0, 0], "block": "stone"}));
    let found = p.act("voxel.inspect", json!({"cell": [0, 1, 0]}));
    assert_eq!(
        (&found["block"], &found["turn"]),
        (&json!("lamp"), &json!(5))
    );
    p.act(
        "voxel.fill",
        json!({"from": [0, 0, 0], "to": [9, 3, 3], "air": true}),
    );
    p.act("undo", json!({}));
    let found = p.act("voxel.inspect", json!({"cell": [0, 1, 0]}));
    assert_eq!(found["turn"], json!(5), "undo turns it as it was");
    // Until the world is opened again.
    p.act("voxel.open", json!({}));
    assert_eq!(p.block([0, 1, 0]), "lamp");
    assert!(
        p.try_act(
            "voxel.stamp",
            json!({"at": [0, 0, 0], "path": "none.structure.json"})
        )
        .is_err()
    );
}

#[test]
fn what_was_built_outlives_changes_to_the_scene_and_the_files() {
    let mut p = Project::new("floor");
    p.act("voxel.place", json!({"cell": [1, 5, 1], "block": "lamp"}));
    let set = |p: &mut Project, field: &str, value: Value| {
        p.act("edit", json!({"op": "set_field", "address": format!("land:VoxelWorld.{field}"), "value": value}));
    };
    // Other ground, not saved yet.
    set(&mut p, "terrain", json!("flat"));
    assert_eq!(p.block([1, 5, 1]), "lamp");
    assert_eq!(p.block([1, -1, 1]), "grass");
    p.act("undo", json!({}));
    assert_eq!(p.block([1, -1, 1]), "stone");
    p.act("undo", json!({}));
    assert_eq!(p.block([1, 5, 1]), "air");
    p.act("redo", json!({}));

    // A mistake is told, and nothing is lost.
    set(&mut p, "terrain", json!("moon"));
    let wrong = p
        .try_act("voxel.inspect", json!({"cell": [0, 0, 0]}))
        .unwrap_err();
    assert!(wrong.contains("moon"), "{wrong}");
    assert!(
        p.try_act("voxel.place", json!({"cell": [0, 0, 0], "block": "lamp"}))
            .is_err()
    );
    p.act("doc.save", json!({}));
    set(&mut p, "terrain", json!("floor"));
    assert_eq!(p.block([1, 5, 1]), "lamp");
    let wrong = p.try_act("voxel.place", json!({"cell": [0, 0, 0], "block": "cheese"}));
    assert!(wrong.unwrap_err().contains("cheese"));
    let wrong = p.try_act("voxel.fill", json!({"from": [0, 0, 0], "to": [0, 99, 0]}));
    assert!(wrong.unwrap_err().contains("outside the world"));

    // Someone else, a script perhaps, changes the file.
    let file = p.dir.path().join("worlds/land.world.json");
    let text = p
        .file()
        .replace("[1, 5, 1, 1, 5, 1, 0]", "[2, 5, 1, 9, 5, 1, 0]");
    assert_ne!(text, p.file());
    std::fs::write(&file, &text).unwrap();
    p.act("doc.check", json!({}));
    assert_eq!(
        (p.block([1, 5, 1]), p.block([9, 5, 1])),
        ("air".into(), "lamp".into())
    );

    // Closed without saving, it is as in the file.
    p.act("voxel.remove", json!({"cell": [9, 5, 1]}));
    assert_eq!(p.block([9, 5, 1]), "air");
    p.act(
        "doc.close",
        json!({"path": "worlds/land.world.json", "discard": true}),
    );
    assert_eq!(p.block([9, 5, 1]), "lamp");
}

/// A pointer that points straight down at a place.
fn over(points: &[[f32; 2]], shift: bool, control: bool) -> ToolInput {
    ToolInput {
        mode: ViewMode::ThreeD,
        rays: points
            .iter()
            .map(|p| ([p[0], 50.0, p[1]], [0.0, -1.0, 0.0]))
            .collect(),
        ground: points.iter().map(|p| Some([p[0], 0.0, p[1]])).collect(),
        shift,
        control,
        dragged: points.len() > 1,
    }
}

#[test]
fn tools_turn_gestures_into_those_actions() {
    let mut p = Project::new("floor");
    // Placed elsewhere, turned and with blocks half as large.
    p.act("edit", json!({"op": "set_component", "id": "land", "component": "Transform", "value": {
        "translation": [100.0, 3.0, 0.0], "rotation": [0.0, 1.0, 0.0, 0.0], "scale": [0.5, 0.5, 0.5]}}));
    let gesture = |p: &mut Project, tool: &str, input: ToolInput| {
        let gesture = p.editor.plugins().tool(tool).unwrap().gesture.clone();
        let request = gesture(&p.editor, &input).expect("an action");
        p.editor.perform(request.clone()).unwrap();
        request
    };
    // Turned half around: to the right in the scene is to the left in it.
    let placed = gesture(&mut p, "voxel.place", over(&[[98.8, -1.3]], false, false));
    assert_eq!(
        (placed.action.as_str(), &placed.args),
        ("voxel.place", &json!({"cells": [[2, 0, 2]]}))
    );
    assert_eq!(
        p.block([2, 0, 2]),
        "grass",
        "the first one, as none is chosen"
    );
    p.act(
        "tool.set",
        json!({"tool": "voxel.place", "settings": {"block": "lamp"}}),
    );
    gesture(&mut p, "voxel.place", over(&[[98.8, -1.3]], false, false));
    assert_eq!(p.block([2, 1, 2]), "lamp", "on top of it");
    gesture(&mut p, "voxel.place", over(&[[98.8, -1.3]], true, false));
    assert_eq!(p.block([2, 1, 2]), "air");
    gesture(
        &mut p,
        "voxel.place",
        over(&[[98.0, -5.2], [97.0, -6.3]], false, false),
    );
    assert_eq!(
        (p.block([4, 0, 10]), p.block([5, 0, 12])),
        ("lamp".into(), "lamp".into())
    );

    let stroke = gesture(
        &mut p,
        "voxel.sculpt",
        over(&[[90.0, 0.0], [89.0, 0.0]], true, false),
    );
    assert_eq!(
        (stroke.action.as_str(), &stroke.args["mode"]),
        ("voxel.sculpt", &json!("remove"))
    );
    assert_eq!(p.block([20, -2, 0]), "air");

    let copied = gesture(
        &mut p,
        "voxel.copy",
        over(&[[98.0, -5.2], [97.0, -6.3]], false, false),
    );
    assert_eq!(copied.action, "voxel.copy");
    gesture(&mut p, "voxel.stamp", over(&[[98.8, -20.2]], false, false));
    assert_eq!(p.block([2, 0, 40]), "lamp");

    // Looking for a block in the scene.
    let hit = p.act(
        "voxel.inspect",
        json!({"origin": [98.8, 9.0, -1.3], "direction": [0, -1, 0]}),
    );
    assert_eq!(
        (&hit["cell"], &hit["block"]),
        (&json!([2, 0, 2]), &json!("grass"))
    );
    // Nothing to do without a world.
    p.act("edit", json!({"op": "remove_node", "id": "land"}));
    p.act(
        "doc.close",
        json!({"path": "worlds/land.world.json", "discard": true}),
    );
    let tool = p.editor.plugins().tool("voxel.stamp").unwrap().clone();
    let _ = (tool.gesture)(&p.editor, &over(&[[0.0, 0.0]], false, false));
    assert!(p.try_act("voxel.open", json!({})).is_err());
}

#[test]
fn a_running_game_has_unsaved_changes_and_can_be_asked() {
    use quasar_editor::play::GamePlay;
    let mut p = Project::new("floor");
    let root = p.dir.path().to_owned();
    let make = {
        let root = root.clone();
        Arc::new(move || game(&root)) as quasar_editor::play::AppFactory
    };
    p.editor
        .set_play_host(Some(Box::new(GamePlay::new(make, root))));
    p.act("edit", json!({"op": "add_node", "id": "eye"}));
    for (component, value) in [("Transform", json!({})), ("VoxelViewer", json!({}))] {
        let set =
            json!({"op": "set_component", "id": "eye", "component": component, "value": value});
        p.act("edit", set);
    }
    p.act("voxel.place", json!({"cell": [2, 7, 2], "block": "lamp"}));
    let before = p.file();

    p.act("play", json!({}));
    let seen = p.wait_for([2, 7, 3]);
    assert_eq!(
        (&seen["light"]["block"], &seen["chunk"]["state"]),
        (&json!(11), &json!("loaded"))
    );
    assert_eq!(p.block([2, 7, 2]), "lamp");
    let live = p.editor.live_scene().unwrap().node("land").unwrap();
    assert_eq!(
        live.components["VoxelWorld"]["changes"],
        "worlds/land.world.json"
    );
    p.act("stop", json!({"keep": true}));

    let kept = &p.editor.scene().node("land").unwrap().components["VoxelWorld"];
    assert_eq!(kept["changes"], "worlds/land.world.json");
    assert_eq!(p.file(), before, "still not saved");
    assert_eq!(p.block([2, 7, 2]), "lamp");
}
