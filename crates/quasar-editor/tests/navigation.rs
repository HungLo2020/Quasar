//! Seeing where agents can walk, their ways, and saving navigation meshes.
use quasar_components::ComponentsPlugin;
use quasar_editor::plugin::ToolInput;
use quasar_editor::tools::GameApp;
use quasar_editor::tools::navigation::NavigationPlugin as NavigationTools;
use quasar_editor::view::{ViewCamera, ViewPaint};
use quasar_editor::{ActionRequest, Editor, ViewMode};
use quasar_reflect::TypeRegistry;
use quasar_runtime::App;
use quasar_scene::Scene;
use quasar_systems::navigation::{NavMesh, NavigationPlugin};
use quasar_systems::physics::PhysicsPlugin;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn game() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d(), NavigationPlugin));
    app
}

fn block(id: &str, at: [f32; 3], size: [f32; 3]) -> Value {
    json!({"id": id, "components": {
        "Transform": {"translation": at},
        "Collider": {"shape": {"kind": "box", "size": size}}
    }})
}

fn editor(root: &Path) -> Editor {
    let scene = json!({"format": 1, "name": "level", "nodes": [
        block("floor", [0.0, -0.5, 0.0], [20.0, 1.0, 20.0]),
        block("wall", [0.0, 1.5, 0.0], [1.0, 3.0, 8.0]),
        {"id": "guard", "components": {"Transform": {"translation": [-5.0, 0.0, 0.0]}, "Agent": {}}},
    ]});
    let scene = Scene::from_text(&scene.to_string()).unwrap();
    let registry = game().world_mut().remove_resource::<TypeRegistry>();
    let mut editor = Editor::new(scene, Arc::new(registry.unwrap()), root).unwrap();
    editor.set_extension(GameApp(Arc::new(game)));
    editor.add_plugin(NavigationTools).unwrap();
    editor
}

fn act(editor: &mut Editor, name: &str, args: Value) -> Result<Value, String> {
    editor.perform(ActionRequest::new(name, args))
}

#[test]
fn tells_the_way_of_an_agent_after_every_edit() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    let there = json!({"to": [5.0, 0.0, 0.0]});
    let way = act(&mut e, "navigation.path", there.clone()).unwrap();
    assert_eq!(
        (&way["node"], &way["arrives"]),
        (&json!("guard"), &json!(true))
    );
    assert!(way["corners"].as_array().unwrap().len() > 2);
    assert!(way["length"].as_f64().unwrap() > 12.0);
    let away = json!({"op": "set_field", "address": "wall:Transform.translation", "value": [0.0, 1.5, 30.0]});
    act(&mut e, "edit", away).unwrap();
    let way = act(&mut e, "navigation.path", there).unwrap();
    assert_eq!(way["corners"].as_array().unwrap().len(), 2);
    let wrong = act(
        &mut e,
        "navigation.path",
        json!({"node": "floor", "to": [0, 0, 0]}),
    );
    assert!(wrong.unwrap_err().contains("no Agent"));
}

#[test]
fn saves_a_mesh_that_a_program_can_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    let file = "levels/guard.navmesh.json";
    let made = act(&mut e, "navigation.mesh", json!({"file": file})).unwrap();
    let text = std::fs::read_to_string(dir.path().join(file)).unwrap();
    let mesh: NavMesh = serde_json::from_str(&text).unwrap();
    assert_eq!(made["triangles"], mesh.triangles().len());
    assert!(mesh.nearest([5.0, 0.0, 0.0], 0.3).is_some());
    assert!(mesh.nearest([0.0, 0.0, 0.0], 0.3).is_none());
    let part = json!({"least": [2, -1, -9], "most": [9, 1, 9]});
    let part = act(&mut e, "navigation.mesh", part).unwrap();
    assert!(part["file"].is_null() && part["triangles"].as_u64() < made["triangles"].as_u64());
    let nowhere = json!({"least": [2, 5, -9], "most": [9, 9, 9]});
    assert!(act(&mut e, "navigation.mesh", nowhere).is_err());
}

#[test]
fn the_tool_shows_where_an_agent_can_be() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    let rect = quasar_editor::view::ViewCamera::new(
        &e.state().camera,
        quasar_ui::Rect::new(0.0, 0.0, 800.0, 600.0),
    );
    let shown = |e: &Editor, view: &ViewCamera| {
        let tool = &e.plugins().tool("navigation").unwrap();
        let (paint, moves) = (tool.paint.clone().unwrap(), tool.animation.clone().unwrap());
        loop {
            let found = paint(e, view, None);
            if moves(e).is_none() {
                return found;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let surface = |paint: &[ViewPaint]| {
        paint.iter().find_map(|p| match p {
            ViewPaint::Surface(s) => Some(s.clone()),
            _ => None,
        })
    };
    assert!(shown(&e, &rect).is_empty());
    act(&mut e, "tool.select", json!({"tool": "navigation"})).unwrap();
    let before = surface(&shown(&e, &rect)).unwrap();
    // The same one, until something changes.
    assert!(Arc::ptr_eq(&before, &surface(&shown(&e, &rect)).unwrap()));
    act(&mut e, "edit", json!({"op": "remove_node", "id": "wall"})).unwrap();
    let after = surface(&shown(&e, &rect)).unwrap();
    assert!(after.corners.len() < before.corners.len());
}

#[test]
fn a_click_puts_the_end_of_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    let add = json!({"op": "add_node", "id": "gap"});
    act(&mut e, "edit", add).unwrap();
    for (component, value) in [
        ("Transform", json!({"translation": [2.0, 0.0, 0.0]})),
        ("NavLink", json!({"kind": "jump"})),
    ] {
        let set =
            json!({"op": "set_component", "id": "gap", "component": component, "value": value});
        act(&mut e, "edit", set).unwrap();
    }
    act(&mut e, "select", json!({"ids": ["gap"]})).unwrap();
    let tool = e.plugins().tool("navlink").unwrap();
    let from_above = ToolInput {
        mode: ViewMode::ThreeD,
        rays: vec![([5.0, 9.0, 3.0], [0.0, -1.0, 0.0])],
        ground: vec![Some([5.0, 0.0, 3.0])],
        shift: false,
        control: false,
        dragged: false,
    };
    let edit = (tool.gesture)(&e, &from_above).unwrap();
    e.perform(edit).unwrap();
    let node = e.scene().nodes.iter().find(|n| n.id == "gap").unwrap();
    assert_eq!(node.components["NavLink"]["to"], json!([3.0, 0.0, 3.0]));
    assert_eq!(node.components["NavLink"]["kind"], "jump");
}
