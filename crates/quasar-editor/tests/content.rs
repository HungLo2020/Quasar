//! The game's content in the editor: lists, dropdowns and placing.
use quasar_components::{AssetRoot, ComponentsPlugin, Kind, Mesh};
use quasar_config::content::ContentRecord;
use quasar_editor::plugin::PanelItem;
use quasar_editor::tools::GameApp;
use quasar_editor::tools::content::with_kinds;
use quasar_editor::workbench::{property_request, property_rows};
use quasar_editor::{ActionRequest, Editor, choices};
use quasar_reflect::TypeRegistry;
use quasar_runtime::App;
use quasar_scene::Scene;
use quasar_systems::content::ContentPlugin;
use quasar_ui::property::PropertyValue;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

#[derive(serde::Deserialize)]
struct Item {
    id: String,
}

impl ContentRecord for Item {
    fn id(&self) -> &str {
        &self.id
    }
}

fn game(root: &Path) -> App {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(root.join("assets")))
        .add_plugins((
            ComponentsPlugin,
            ContentPlugin::new()
                .with_table::<Item>("items")
                .with_folder("content")
                .with_folders_in("packs"),
        ));
    app
}

fn write(root: &TempDir, path: &str, text: &str) {
    let path = root.path().join("assets").join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn open(root: &TempDir) -> Editor {
    let mut app = game(root.path());
    let types = app.world_mut().remove_resource::<TypeRegistry>().unwrap();
    let (schema, kinds) = with_kinds(Arc::new(types));
    let mut editor = Editor::new(Scene::new("farm"), schema, root.path().join("assets")).unwrap();
    editor.set_project_root(Some(root.path().to_owned()));
    let path = root.path().to_owned();
    editor.set_extension(GameApp(Arc::new(move || game(&path))));
    editor.set_extension(kinds);
    quasar_editor::tools::install(&mut editor).unwrap();
    editor
}

fn act(editor: &mut Editor, name: &str, args: Value) -> Result<Value, String> {
    editor.perform(ActionRequest::new(name, args))
}

fn farm() -> TempDir {
    let root = TempDir::new().unwrap();
    write(
        &root,
        "content/data/kinds/sheep.json",
        r#"{"components": {"Transform": {"scale": [1, 0.8, 1.2]}, "Mesh": {"color": [1, 1, 1, 1]}}}"#,
    );
    write(&root, "content/data/kinds/ram.json", r#"{"like": "sheep"}"#);
    write(
        &root,
        "packs/night/data/kinds/sheep.json",
        r#"{"like": "sheep", "components": {"Mesh": {"color": [0, 0, 0, 1]}}}"#,
    );
    root
}

#[test]
fn kinds_are_listed_and_placed() {
    let root = farm();
    let mut editor = open(&root);
    let all = act(&mut editor, "content.list", json!({})).unwrap();
    assert_eq!(all["packs"], json!(["content", "night"]));
    let sheep = &all["tables"]["kinds"][1];
    assert_eq!(sheep["id"], "sheep");
    assert_eq!(sheep["pack"], "night");
    let files = [
        "assets/content/data/kinds/sheep.json",
        "assets/packs/night/data/kinds/sheep.json",
    ];
    assert_eq!(sheep["files"], json!(files));
    // With what the pack says about sheep.
    let args = json!({"table": "kinds", "id": "ram"});
    let ram = act(&mut editor, "content.get", args).unwrap();
    assert_eq!(ram["components"]["Mesh"]["color"], json!([0, 0, 0, 1]));

    let args = json!({"kind": "ram", "at": [3, 0, 1]});
    let id = act(&mut editor, "content.place", args).unwrap()["id"].clone();
    assert_eq!(id, "ram");
    let node = editor.scene().node("ram").unwrap();
    // Only what it is and where: the rest stays in the file.
    assert_eq!(node.components["Kind"], json!("ram"));
    assert_eq!(node.components.len(), 2);
    assert_eq!(node.components["Transform"]["scale"], json!([1, 0.8, 1.2]));
    let mut app = game(root.path());
    let assets = quasar_scene::AssetFiles::folder(root.path().join("assets"));
    quasar_scene::ecs::instantiate(app.world_mut(), editor.scene(), &assets).unwrap();
    let world = app.world_mut();
    let (kind, mesh) = world.query::<(&Kind, &Mesh)>().single(world).unwrap();
    assert!(kind.name == "ram" && mesh.color == [0.0, 0.0, 0.0, 1.0]);

    // The inspector has a dropdown for it.
    let rows = property_rows(editor.schema(), "ram", "Kind", &json!("ram"));
    let PropertyValue::Choice { options, selected } = &rows[0].value else {
        panic!("{rows:?}");
    };
    assert_eq!((rows.len(), *selected), (1, 0));
    let options = options.clone();
    let sheep = PropertyValue::Choice {
        options,
        selected: 1,
    };
    let edit = property_request(&editor, &rows[0].path, &sheep).unwrap();
    editor.perform(edit).unwrap();
    let node = editor.scene().node("ram").unwrap();
    assert_eq!(node.components["Kind"], json!("sheep"));
    act(&mut editor, "undo", json!({})).unwrap();

    act(&mut editor, "undo", json!({})).unwrap();
    assert!(editor.scene().nodes.is_empty());
    let e = act(&mut editor, "content.place", json!({"kind": "cow"})).unwrap_err();
    assert!(e.contains("cow") && e.contains("ram, sheep"), "{e}");
}

#[test]
fn a_new_file_is_in_the_list_and_the_dropdown_at_once() {
    let root = farm();
    let mut editor = open(&root);
    act(&mut editor, "content.list", json!({})).unwrap();
    let options = |editor: &Editor, now: &str| choices::all(editor.schema(), "Kind", &json!(now));
    assert_eq!(options(&editor, "ram")[0].1, ["ram", "sheep"]);
    // One that isn't there is still shown.
    assert_eq!(options(&editor, "goat")[0].1, ["goat", "ram", "sheep"]);

    write(&root, "content/data/kinds/goat.json", r#"{"like": "ram"}"#);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    act(&mut editor, "content.place", json!({"kind": "goat"})).unwrap();
    assert_eq!(options(&editor, "ram")[0].1, ["goat", "ram", "sheep"]);
    // A mistake is told, and what was there stays.
    write(&root, "content/data/kinds/goat.json", r#"{"like": "ran"}"#);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let all = act(&mut editor, "content.list", json!({"table": "kinds"})).unwrap();
    assert!(all["problem"].as_str().unwrap().contains("goat"), "{all}");
    assert_eq!(all["tables"]["kinds"].as_array().unwrap().len(), 3);
}

const ITEMS: &str = "# All there is.\n[[items]]\nid = \"rope\"\nprice = 5 # cheap\nlong = 2.5\n\n[[items]]\nid = \"axe\"\nprice = 9\ntags = [\"tool\"]\nmakes = { chips = 2 }\n";

#[test]
fn records_are_changed_in_their_files() {
    let root = farm();
    write(&root, "content/data/items.toml", ITEMS);
    let mut editor = open(&root);
    let read = |path: &str| std::fs::read_to_string(root.path().join("assets").join(path)).unwrap();
    let set = |editor: &mut Editor, table: &str, id: &str, field: &str, value: Value| {
        let args = json!({"table": table, "id": id, "field": field, "value": value});
        act(editor, "content.set", args)
    };
    let get = |editor: &mut Editor, table: &str, id: &str| {
        act(editor, "content.get", json!({"table": table, "id": id})).unwrap()
    };
    set(&mut editor, "items", "rope", "price", json!(7)).unwrap();
    assert_eq!(get(&mut editor, "items", "rope")["price"], json!(7));
    // What a form sends is text.
    set(&mut editor, "items", "axe", "makes.chips", json!("3")).unwrap();
    set(
        &mut editor,
        "items",
        "axe",
        "tags",
        json!("[\"tool\", \"old\"]"),
    )
    .unwrap();
    set(&mut editor, "items", "axe", "id", json!("saw")).unwrap_err();
    // Not on the disk yet, and undone one by one.
    assert_eq!(read("content/data/items.toml"), ITEMS);
    act(&mut editor, "undo", json!({})).unwrap();
    act(&mut editor, "doc.save", json!({})).unwrap();
    let new = ITEMS
        .replace("5 #", "7 #")
        .replace("chips = 2", "chips = 3");
    assert_eq!(read("content/data/items.toml"), new);

    // The highest pack has the last word, and the lamb follows.
    set(
        &mut editor,
        "kinds",
        "sheep",
        "components.Mesh.color",
        json!([1, 0, 0, 1]),
    )
    .unwrap();
    let ram = get(&mut editor, "kinds", "ram");
    assert_eq!(ram["components"]["Mesh"]["color"], json!([1, 0, 0, 1]));
    // What the game can't read changes nothing.
    let e = set(
        &mut editor,
        "kinds",
        "sheep",
        "components.Mesh.color",
        json!("red"),
    );
    assert!(e.unwrap_err().contains("sheep"));
    let sheep = get(&mut editor, "kinds", "sheep");
    assert_eq!(sheep["components"]["Mesh"]["color"], json!([1, 0, 0, 1]));
    act(&mut editor, "doc.save", json!({})).unwrap();
    let night = r#"{"like": "sheep", "components": {"Mesh": {"color": [1, 0, 0, 1]}}}"#;
    assert_eq!(read("packs/night/data/kinds/sheep.json"), night);
}

#[test]
fn the_panel_shows_the_fields_of_a_record() {
    let root = farm();
    write(&root, "content/data/items.toml", ITEMS);
    let mut editor = open(&root);
    let page = |editor: &Editor| (editor.plugins().panel("Content").unwrap().build)(editor);
    let shown = json!({"tool": "content", "settings": {"table": "items", "id": "axe"}});
    act(&mut editor, "tool.set", shown).unwrap();
    let inside = |item| match item {
        PanelItem::Grid { items, .. } => items,
        item => vec![item],
    };
    let fields: Vec<_> = (page(&editor).into_iter().flat_map(inside))
        .filter_map(|item| match item {
            PanelItem::Field { value, request, .. } => Some((request, value)),
            _ => None,
        })
        .collect();
    let names: Vec<_> = fields
        .iter()
        .map(|(r, _)| r.args["field"].clone())
        .collect();
    assert_eq!(names, ["price", "tags", "makes.chips"]);
    let whole = PropertyValue::Number {
        value: 9.0,
        speed: 0.2,
        integer: true,
    };
    assert_eq!(fields[0].1, whole);
    assert_eq!(fields[1].1, PropertyValue::Text("[\"tool\"]".into()));
    let mut change = fields[0].0.clone();
    change.args["value"] = json!(10);
    editor.perform(change).unwrap();
    let has = |editor: &Editor, wanted: &str| {
        let text = format!("{:?}", page(editor));
        text.contains(wanted)
    };
    assert!(has(&editor, "axe (items) *") && has(&editor, "also have: long"));
    // One that is gone leaves the list.
    let gone = json!({"tool": "content", "settings": {"table": "items", "id": "saw"}});
    act(&mut editor, "tool.set", gone).unwrap();
    assert!(has(&editor, "rope (content)"));
}
