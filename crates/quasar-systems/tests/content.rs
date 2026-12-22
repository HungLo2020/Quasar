//! A game's content from files: kinds, blocks, packs that change them, saves
//! that outlive them, and files that change while the game runs.
use quasar_components::voxel::VoxelViewer;
use quasar_components::{
    AssetRoot, ComponentsPlugin, Kind, Persistent, Resting, Transform, VoxelWorld,
};
use quasar_config::content::{ContentRecord, Validator};
use quasar_config::packs::Pack;
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Vec3};
use quasar_reflect::ReflectExt;
use quasar_runtime::App;
use quasar_systems::content::{Content, ContentPlugin, reload};
use quasar_systems::saves::{Saves, SavesPlugin, load_now as load_game, save_now};
use quasar_systems::voxel::{self, VoxelPlugin, VoxelProblem, Voxels};
use serde::{Deserialize, Serialize};
use std::path::Path;
use tempfile::TempDir;

#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Walk {
    speed: f32,
    tired: f32,
}
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Wool;
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Horns(u8);

fn write(root: &TempDir, path: &str, text: &str) {
    let path = root.path().join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A folder of assets with a pack in it.
fn farm() -> TempDir {
    let root = TempDir::new().unwrap();
    write(
        &root,
        "content/base/data/kinds/sheep.json",
        r#"{
            "components": {"Walk": {"speed": 1.5}, "Wool": null, "Persistent": null, "Transform": {}},
            "children": {"head": {"components": {"Horns": 0, "Transform": {"translation": [0, 1, 0]}}}}
        }"#,
    );
    write(
        &root,
        "content/base/data/kinds/ram.json",
        r#"{"like": "sheep", "children": {"head": {"components": {"Horns": 2}}}}"#,
    );
    write(
        &root,
        "content/base/data/blocks.toml",
        "[[blocks]]\nid = \"stone\"\ncolor = \"#808080\"\n[[blocks]]\nid = \"grass\"\ncolor = \"#40a040\"\n",
    );
    root
}

fn game(root: &Path) -> App {
    let mut app = App::new();
    app.insert_resource(AssetRoot(root.to_path_buf()))
        .add_plugins((
            ComponentsPlugin::default(),
            VoxelPlugin,
            SavesPlugin::new(root.join("saves")),
            ContentPlugin::new()
                .with_folder("content/base")
                .with_folders_in("packs"),
        ))
        .register_component::<Walk>()
        .register_component::<Wool>()
        .register_component::<Horns>();
    app
}

fn head(app: &App, of: Entity) -> Entity {
    let children = app.world().get::<Children>(of).unwrap();
    assert_eq!(children.len(), 1);
    children[0]
}

#[test]
fn an_entity_gets_what_its_kind_has() {
    let root = farm();
    let mut app = game(root.path());
    let at = Transform::from_translation(Vec3::X);
    let ram = app.world_mut().spawn((Kind::new("ram"), at)).id();
    let world = app.world();
    assert_eq!(world.get::<Walk>(ram).unwrap().speed, 1.5);
    assert!(world.get::<Wool>(ram).is_some() && world.get::<Persistent>(ram).is_some());
    // What it had is not replaced.
    assert_eq!(world.get::<Transform>(ram).unwrap().translation, Vec3::X);
    let head = head(&app, ram);
    assert_eq!(app.world().get::<Horns>(head), Some(&Horns(2)));
    assert_eq!(app.world().get::<Name>(head).unwrap().as_str(), "head");
    // In the middle of a system too, and one that isn't known does no harm.
    let odd = app.world_mut().spawn(Kind::new("unicorn")).id();
    assert!(app.world().get::<Walk>(odd).is_none());
    let content = app.world().resource::<Content>();
    assert_eq!(content.ids("kinds"), ["ram", "sheep"]);
    assert_eq!(content.origin("kinds", "ram"), Some("base"));
}

#[test]
fn a_pack_changes_and_adds_without_copying() {
    let root = farm();
    write(
        &root,
        "packs/quick/data/kinds/sheep.json",
        r#"{"like": "sheep", "components": {"Walk": {"speed": 9.0}}, "without": ["components.Wool"]}"#,
    );
    write(
        &root,
        "packs/quick/data/blocks/moss.toml",
        "like = \"stone\"\ncolor = \"#205020\"\nlight = 3\n",
    );
    let mut app = game(root.path());
    let ram = app.world_mut().spawn(Kind::new("ram")).id();
    assert_eq!(app.world().get::<Walk>(ram).unwrap().speed, 9.0);
    assert!(app.world().get::<Wool>(ram).is_none());
    let content = app.world().resource::<Content>();
    assert_eq!(content.packs(), ["base", "quick"]);
    assert_eq!(content.origin("kinds", "sheep"), Some("quick"));
    let blocks = content.blocks().unwrap();
    assert_eq!(blocks.find("moss"), Some(3));
    assert_eq!(blocks.light_of(3), [3; 3]);
}

#[test]
fn mistakes_name_the_pack_the_record_and_what_is_wrong() {
    let wrong = |path: &str, text: &str, says: &[&str]| {
        let root = farm();
        write(&root, path, text);
        let app = game(root.path());
        let mut app = app;
        app.update();
        let problem = app.world().resource::<Content>().problem().unwrap();
        for part in says {
            assert!(problem.contains(part), "{problem}");
        }
    };
    let kind = "packs/mine/data/kinds/cow.json";
    let of = "kinds[cow]";
    wrong(
        kind,
        r#"{"components": {"Wlak": {}}}"#,
        &[of, "Wlak", "mine"],
    );
    wrong(
        kind,
        r#"{"components": {"Walk": {"speed": "fast"}}}"#,
        &[of, "Walk", "fast", "mine"],
    );
    wrong(kind, r#"{"component": {}}"#, &[of, "`component`", "mine"]);
    wrong(kind, r#"{"like": "bull"}"#, &[of, "bull", "mine"]);
    wrong(kind, r#"{"components": {"Kind": "sheep"}}"#, &[of, "like"]);
    wrong(kind, "{", &["mine/data/kinds/cow.json"]);
    wrong(
        "packs/mine/data/blocks/mud.toml",
        "color = \"brown\"",
        &["blocks[mud]", "not a color", "mine"],
    );
    wrong("packs/mine/data/cars.toml", "", &["cars", "not registered"]);
}

#[test]
fn a_block_world_is_made_of_the_content() {
    let root = farm();
    let mut app = game(root.path());
    app.world_mut().spawn(VoxelViewer::default());
    let world = VoxelWorld {
        distance: 1,
        ..VoxelWorld::default()
    };
    let world = app.world_mut().spawn(world).id();
    voxel::load_now(app.world_mut());
    let voxels = |app: &App| {
        app.world()
            .get::<Voxels>(world)
            .map(|v| v.name(at()).to_owned())
    };
    fn at() -> IVec3 {
        IVec3::new(1, 70, 1)
    }
    assert!(app.world().get::<VoxelProblem>(world).is_none());
    let mut it = app.world_mut().get_mut::<Voxels>(world).unwrap();
    let grass = it.blocks().find("grass").unwrap();
    assert_eq!(grass, 2);
    it.set(at(), "grass").unwrap();
    // The numbers move, and what was built stays.
    write(
        &root,
        "content/base/data/blocks.toml",
        "[[blocks]]\nid = \"new\"\ncolor = \"#ffffff\"\n[[blocks]]\nid = \"grass\"\ncolor = \"#40a040\"\n[[blocks]]\nid = \"stone\"\ncolor = \"#808080\"\n[[blocks]]\nid = \"dirt\"\ncolor = \"#804020\"\n",
    );
    reload(app.world_mut()).unwrap();
    voxel::load_now(app.world_mut());
    assert_eq!(voxels(&app).as_deref(), Some("grass"));
    let blocks = app.world().get::<Voxels>(world).unwrap().blocks();
    assert_eq!(blocks.find("new"), Some(1));
}

#[test]
fn an_old_save_loads_with_todays_content() {
    let root = farm();
    let mut app = game(root.path());
    let world = app.world_mut();
    let tired = world.spawn((Kind::new("sheep"), Name::new("tired"))).id();
    world.get_mut::<Walk>(tired).unwrap().tired = 5.0;
    let shorn = world.spawn((Kind::new("sheep"), Name::new("shorn"))).id();
    world.entity_mut(shorn).remove::<Wool>();
    world.spawn((Kind::new("sheep"), Name::new("plain")));
    app.world_mut()
        .resource_mut::<Saves>()
        .start("first", "First");
    save_now(app.world_mut()).unwrap();
    // It says only what is special about them.
    let mut files = vec![root.path().join("saves")];
    let mut text = String::new();
    while let Some(path) = files.pop() {
        if path.is_dir() {
            files.extend(std::fs::read_dir(path).unwrap().map(|e| e.unwrap().path()));
        } else if path.ends_with("world.json") {
            text = std::fs::read_to_string(path).unwrap();
        }
    }
    assert_eq!(text.matches("\"Kind\"").count(), 3, "{text}");
    assert_eq!(text.matches("\"Walk\"").count(), 1, "{text}");

    // Next year's sheep.
    write(
        &root,
        "content/base/data/kinds/sheep.json",
        r#"{"components": {"Walk": {"speed": 2.5}, "Wool": null, "Horns": 1, "Persistent": null, "Transform": {}}}"#,
    );
    write(&root, "content/base/data/kinds/ant.json", "{}");
    write(&root, "content/base/data/kinds/ram.json", "{}");
    let mut app = game(root.path());
    load_game(app.world_mut(), "first").unwrap();
    let mut all = app
        .world_mut()
        .query::<(&Name, &Walk, Has<Wool>, Option<&Horns>)>();
    let mut all: Vec<_> = all
        .iter(app.world())
        .map(|(n, w, wool, horns)| (n.to_string(), w.speed, w.tired, wool, horns.map(|h| h.0)))
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        all,
        [
            ("plain".to_owned(), 2.5, 0.0, true, Some(1)),
            ("shorn".to_owned(), 2.5, 0.0, false, Some(1)),
            // It had a walk of its own.
            ("tired".to_owned(), 1.5, 5.0, true, Some(1)),
        ]
    );
}

#[test]
fn creatures_change_with_their_file() {
    let root = farm();
    let mut app = game(root.path());
    let world = app.world_mut();
    let sheep = world.spawn((Kind::new("sheep"), Resting)).id();
    world.get_mut::<Walk>(sheep).unwrap().tired = 5.0;
    let later = world.spawn(Kind::new("goat")).id();
    let special = world.spawn(Kind::new("sheep")).id();
    world.entity_mut(special).remove::<Walk>();
    write(
        &root,
        "content/base/data/kinds/sheep.json",
        r#"{
            "components": {"Walk": {"speed": 4.0}, "Horns": 7, "Persistent": null, "Transform": {}},
            "children": {
                "head": {"components": {"Horns": 5, "Transform": {"translation": [0, 1, 0]}}},
                "tail": {}
            }
        }"#,
    );
    write(
        &root,
        "content/base/data/kinds/goat.json",
        r#"{"components": {"Horns": 1}}"#,
    );
    reload(app.world_mut()).unwrap();
    let world = app.world();
    // The speed is new, and it is as tired as it was.
    let walk = Walk {
        speed: 4.0,
        tired: 5.0,
    };
    assert_eq!(world.get::<Walk>(sheep), Some(&walk));
    assert_eq!(world.get::<Horns>(sheep), Some(&Horns(7)));
    assert!(world.get::<Wool>(sheep).is_none());
    let below: Vec<_> = world.get::<Children>(sheep).unwrap().iter().collect();
    assert_eq!(world.get::<Horns>(below[0]), Some(&Horns(5)));
    assert_eq!(world.get::<Name>(below[1]).unwrap().as_str(), "tail");
    assert_eq!(world.get::<Horns>(later), Some(&Horns(1)));
    assert!(world.get::<Walk>(special).is_none());

    // A mistake changes nothing.
    write(
        &root,
        "content/base/data/kinds/goat.json",
        r#"{"components": {"Horn": 2}}"#,
    );
    let error = reload(app.world_mut()).unwrap_err();
    assert!(error.contains("no component is called Horn"), "{error}");
    let content = app.world().resource::<Content>();
    assert!(content.problem().is_some() && content.ids("kinds").len() == 3);
    let goat = app.world_mut().spawn(Kind::new("goat")).id();
    assert_eq!(app.world().get::<Horns>(goat), Some(&Horns(1)));
}

#[derive(Deserialize)]
struct Item {
    id: String,
    price: u32,
    #[serde(default)]
    made_of: Option<String>,
}
impl ContentRecord for Item {
    fn id(&self) -> &str {
        &self.id
    }
    fn validate(&self, all: &mut Validator) {
        all.optional_reference("made_of", "blocks", self.made_of.as_deref());
    }
}

#[test]
fn a_game_has_tables_of_its_own() {
    let items = "[[items]]\nid = \"pebble\"\nprice = 1\nmade_of = \"stone\"\n[[items]]\nid = \"boulder\"\nlike = \"pebble\"\nprice = 9\n";
    let base = Pack::new("base")
        .with_file(
            "data/blocks.toml",
            "[[blocks]]\nid = \"stone\"\ncolor = \"#808080\"\n",
        )
        .with_file("data/items.toml", items)
        .with_file("tags/items/heavy.toml", "values = [\"boulder\"]");
    let mut app = App::new();
    app.add_plugins(
        ContentPlugin::new()
            .with_table::<Item>("items")
            .with_pack(base),
    );
    app.update();
    let content = app.world().resource::<Content>();
    assert_eq!(content.problem(), None);
    let boulder = content.get::<Item>("items", "boulder").unwrap();
    assert_eq!(
        (boulder.price, boulder.made_of.as_deref()),
        (9, Some("stone"))
    );
    assert_eq!(content.tag("items", "heavy"), ["boulder"]);
    assert_eq!(content.number("items", "boulder"), Some(1));
    assert_eq!(content.tables().collect::<Vec<_>>(), ["blocks", "items"]);
}
