//! Landscapes in the editor: ground and plants are changed with actions and
//! tools, saved as text, and there when the game runs without the editor.
use quasar_components::{AssetRoot, ComponentsPlugin, Terrain};
use quasar_editor::plugin::ToolInput;
use quasar_editor::tools::GameApp;
use quasar_editor::tools::terrain::TerrainPlugin as TerrainTools;
use quasar_editor::{ActionRequest, Editor, ViewMode};
use quasar_math::Vec3;
use quasar_reflect::TypeRegistry;
use quasar_runtime::App;
use quasar_scene::{AssetFiles, Scene};
use quasar_systems::foliage::TerrainPlants;
use quasar_systems::terrain::{TerrainGenerators, TerrainLand, TerrainPlugin};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

/// A game with a kind of land of its own: a slope.
fn game(root: &Path) -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, TerrainPlugin));
    app.insert_resource(AssetRoot::folder(root));
    let mut all = app.world_mut().resource_mut::<TerrainGenerators>();
    all.add("slope", |_: &Terrain| |x: f32, _: f32| x * 0.1);
    app
}

struct Project {
    dir: tempfile::TempDir,
    editor: Editor,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let scene = json!({
            "format": 1,
            "name": "level",
            "nodes": [{"id": "land", "components": {
                "Transform": {"translation": [100.0, 5.0, 0.0]},
                "Terrain": {"generator": "slope"},
                "Foliage": {}
            }}]
        });
        let scene = Scene::from_text(&scene.to_string()).unwrap();
        let mut world = game(dir.path());
        let registry = world.world_mut().remove_resource::<TypeRegistry>();
        let mut editor = Editor::new(scene, Arc::new(registry.unwrap()), dir.path()).unwrap();
        let path = dir.path().to_owned();
        editor.set_extension(GameApp(Arc::new(move || game(&path))));
        editor.add_plugin(TerrainTools).unwrap();
        Self { dir, editor }
    }

    fn act(&mut self, name: &str, args: Value) -> Value {
        let done = self.editor.perform(ActionRequest::new(name, args.clone()));
        done.unwrap_or_else(|e| panic!("{name} {args}: {e}"))
    }

    fn at(&mut self, x: f32, z: f32) -> Value {
        self.act("terrain.inspect", json!({"at": [x, z]}))
    }

    fn height(&mut self, x: f32, z: f32) -> f64 {
        self.at(x, z)["height"].as_f64().unwrap()
    }

    fn plants(&mut self, x: f32, z: f32) -> usize {
        self.at(x, z)["plants"].as_array().unwrap().len()
    }
}

fn is(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02
}

#[test]
fn what_the_brushes_do_is_in_the_game() {
    let mut p = Project::new();
    assert!(is(p.height(100.0, 0.0), 5.0) && is(p.height(120.0, 0.0), 7.0));
    // Each gets a file for its changes.
    p.act("terrain.open", json!({"plants": true}));
    let hill = json!({"center": [120, 0], "radius": 10, "strength": 4});
    let done = p.act("terrain.sculpt", hill);
    assert_eq!(done["path"], "lands/land.terrain.json");
    assert!(is(p.height(120.0, 0.0), 11.0));
    let flat = json!({"centers": [[140, 0], [150, 0]], "mode": "flatten", "height": 20, "radius": 6, "soft": 0.2});
    p.act("terrain.sculpt", flat);
    assert!(p.height(145.0, 0.0) > 19.0);
    p.act(
        "terrain.sculpt",
        json!({"center": [60, 0], "mode": "cut", "radius": 4}),
    );
    assert_eq!(p.at(60.0, 0.0)["hole"], true);
    let rock = json!({"center": [100, 40], "mode": "paint", "ground": "rock", "strength": 2});
    p.act("terrain.sculpt", rock);
    assert_eq!(p.at(100.0, 40.0)["ground"], "rock");
    let bad = json!({"center": [0, 0], "mode": "paint", "ground": "gold"});
    let wrong = p.editor.perform(ActionRequest::new("terrain.sculpt", bad));
    assert!(wrong.unwrap_err().contains("grass"));

    assert!(p.plants(80.0, 80.0) > 5);
    let clear = json!({"center": [80, 80], "mode": "clear", "radius": 12});
    assert!(p.act("terrain.plant", clear)["plants"].as_u64().unwrap() > 100);
    assert_eq!(p.plants(80.0, 80.0), 0);
    let tree = json!({"center": [80, 80], "mode": "add", "kind": "tree", "size": 1.5});
    p.act("terrain.plant", tree);
    assert_eq!(p.at(80.0, 80.0)["plants"][0]["kind"], "tree");
    let row = json!({"centers": [[80, 80], [140, 80], [80, 140]], "mode": "add", "kind": "tree"});
    assert_eq!(p.act("terrain.plant", row)["plants"], 3);
    p.act("undo", json!({}));

    // Each is one step, there and back.
    p.act("undo", json!({}));
    p.act("undo", json!({}));
    assert!(p.plants(80.0, 80.0) > 5);
    p.act("undo", json!({}));
    assert_eq!(p.at(100.0, 40.0)["ground"], "grass");
    for _ in 0..3 {
        p.act("redo", json!({}));
    }
    p.act("doc.save", json!({"path": "lands/land.terrain.json"}));
    p.act("doc.save", json!({"path": "lands/land.plants.json"}));

    let mut app = game(p.dir.path());
    let assets = AssetFiles::folder(p.dir.path());
    quasar_scene::ecs::instantiate(app.world_mut(), p.editor.scene(), &assets).unwrap();
    app.startup();
    app.run_ticks(2);
    let mut found = app.world_mut().query::<(&TerrainLand, &TerrainPlants)>();
    let (land, plants) = found.single(app.world()).unwrap();
    assert!(is(land.height(20.0, 0.0).unwrap().into(), 6.0));
    assert_eq!(land.height(-40.0, 0.0), None);
    assert_eq!(land.ground(0.0, 40.0), Some("rock"));
    let foot = Vec3::new(-20.0, land.height(-20.0, 80.0).unwrap(), 80.0);
    let near = plants.near(land, foot, 3.0, None);
    assert!(near.len() == 1 && near[0].size == 1.5);
}

/// Kinds of ground and plants can be gone for a while: renamed in one file
/// and not yet in the other.
#[test]
fn a_stroke_keeps_what_it_can_not_read() {
    let mut p = Project::new();
    let write = |p: &Project, file: &str, text: Value| {
        std::fs::write(p.dir.path().join(file), text.to_string()).unwrap();
    };
    for (file, names) in [("a", ["grass", "rock"]), ("b", ["grass", "stone"])] {
        let mut grounds = names.map(|n| json!({ "name": n }));
        grounds[1]["slope"] = json!([80, 90]);
        write(
            &p,
            &format!("{file}.grounds.json"),
            json!({"format": 1, "grounds": grounds}),
        );
        let plants = names.map(|n| json!({"name": n, "density": 0}));
        write(
            &p,
            &format!("{file}.kinds.json"),
            json!({"format": 1, "plants": plants}),
        );
    }
    let set = |p: &mut Project, field: &str, value: &str| {
        let address = format!("land:{field}");
        p.act(
            "edit",
            json!({"op": "set_field", "address": address, "value": value}),
        );
    };
    let kinds = |p: &mut Project, file: &str| {
        set(p, "Terrain.grounds", &format!("{file}.grounds.json"));
        set(p, "Foliage.plants", &format!("{file}.kinds.json"));
    };
    kinds(&mut p, "a");
    let rock = json!({"center": [100, 0], "mode": "paint", "ground": "rock", "radius": 4});
    p.act("terrain.sculpt", rock);
    let plant = json!({"center": [100, 0], "mode": "add", "kind": "rock"});
    p.act("terrain.plant", plant);
    kinds(&mut p, "b");
    assert_eq!(p.at(100.0, 0.0)["ground"], "grass");
    p.act("terrain.sculpt", json!({"center": [104, 0], "strength": 2}));
    let plant = json!({"center": [104, 0], "mode": "add", "kind": "stone"});
    p.act("terrain.plant", plant);
    kinds(&mut p, "a");
    let there = p.at(100.0, 0.0);
    assert_eq!(there["ground"], "rock");
    let plants = there["plants"].as_array().unwrap();
    assert!(plants.iter().any(|p| p["kind"] == "rock"), "{there}");

    // A square with a mistake in it stays as it is until that is mended.
    let path = "lands/land.terrain.json";
    p.act("doc.save", json!({}));
    let file = p.dir.path().join(path);
    let text = std::fs::read_to_string(&file).unwrap();
    let mut all: Value = serde_json::from_str(&text).unwrap();
    for (_, square) in all["squares"].as_object_mut().unwrap() {
        square["format"] = json!(2);
    }
    std::fs::write(&file, all.to_string()).unwrap();
    p.act("doc.reload", json!({ "path": path }));
    let hill = ActionRequest::new("terrain.sculpt", json!({"center": [100, 0]}));
    let refused = p.editor.perform(hill.clone()).unwrap_err().to_string();
    assert!(refused.contains("newer"), "{refused}");
    assert!(!p.editor.documents().is_dirty(path));
    std::fs::write(&file, text).unwrap();
    p.act("doc.reload", json!({ "path": path }));
    assert_eq!(p.at(100.0, 0.0)["problems"], json!([]));
    p.editor.perform(hill).unwrap();
}

#[test]
fn the_pointer_draws_on_the_ground() {
    let mut p = Project::new();
    p.act(
        "tool.set",
        json!({"tool": "terrain.sculpt", "settings": {"radius": 5, "strength": 3}}),
    );
    // Two rays from above, onto the slope.
    let ray = |x: f32| ([x, 50.0, 0.0], [0.0, -1.0, 0.0]);
    let mut drag = ToolInput {
        mode: ViewMode::ThreeD,
        rays: vec![ray(100.0), ray(110.0)],
        ground: vec![None, None],
        shift: false,
        control: false,
        dragged: true,
    };
    let tool = p.editor.plugins().tool("terrain.sculpt").unwrap().clone();
    let request = (tool.gesture)(&p.editor, &drag).unwrap();
    assert_eq!(request.args["centers"], json!([[100.0, 0.0], [110.0, 0.0]]));
    p.editor.perform(request).unwrap();
    let up = p.height(105.0, 0.0);
    assert!(up > 7.0, "{up}");
    drag.shift = true;
    let request = (tool.gesture)(&p.editor, &drag).unwrap();
    p.editor.perform(request).unwrap();
    assert!(is(p.height(105.0, 0.0), 5.5));
}

#[test]
fn a_folder_of_changes_comes_along_and_play_sees_what_is_not_saved() {
    let mut p = Project::new();
    p.act("terrain.sculpt", json!({"center": [100, 0], "strength": 9}));
    // As a game writes it with `TerrainLand::write_changes`.
    let folder = p.dir.path().join("old");
    std::fs::create_dir(&folder).unwrap();
    let doc: Value = {
        p.act("doc.save", json!({}));
        let text = std::fs::read_to_string(p.dir.path().join("lands/land.terrain.json"));
        serde_json::from_str(&text.unwrap()).unwrap()
    };
    for (at, square) in doc["squares"].as_object().unwrap() {
        let name = format!("{}.json", at.replace(' ', "_"));
        std::fs::write(folder.join(name), square.to_string()).unwrap();
    }
    p.act(
        "edit",
        json!({"op": "set_field", "address": "land:Terrain.changes", "value": "old"}),
    );
    assert!(is(p.height(100.0, 0.0), 14.0));
    let done = p.act("terrain.sculpt", json!({"center": [100, 0], "strength": 1}));
    assert_eq!(done["path"], "lands/land-2.terrain.json");
    assert!(is(p.height(100.0, 0.0), 15.0));
}

#[test]
fn a_generator_is_picked_from_those_of_the_game() {
    use quasar_editor::workbench::{generator_choices, property_rows};
    use quasar_ui::property::PropertyValue;
    let p = Project::new();
    let value = p.editor.scene().get("land:Terrain").unwrap();
    let mut rows = property_rows(p.editor.schema(), "land", "Terrain", value);
    generator_choices(&p.editor, "land", &mut rows);
    let row = rows.into_iter().find(|r| r.path.contains(".generator"));
    let options = ["(flat)", "hills", "slope"].map(str::to_owned).to_vec();
    let selected = 2;
    let choice = PropertyValue::Choice { options, selected };
    assert_eq!(row.unwrap().value, choice);
}

#[test]
fn the_tools_are_there_for_a_scene_with_a_landscape() {
    let mut p = Project::new();
    let offered = |p: &Project| {
        let tools = p.editor.plugins().tools.iter();
        let tools = tools.filter(|t| t.useful.as_ref().is_none_or(|useful| useful(&p.editor)));
        tools.map(|t| t.label.clone()).collect::<Vec<_>>()
    };
    assert_eq!(offered(&p), ["Landscape", "Plants"]);
    let less = json!({"op": "remove_component", "id": "land", "component": "Foliage"});
    p.act("edit", less);
    assert_eq!(offered(&p), ["Landscape"]);
    p.act("node.delete", json!({"ids": ["land"]}));
    assert!(offered(&p).is_empty());
}
