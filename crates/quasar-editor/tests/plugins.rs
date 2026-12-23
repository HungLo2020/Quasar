//! E6: editor plugins. Plugin documents share the scene's undo history,
//! domain tools edit their files only through actions, and in the window a
//! tool gesture or a panel button is one action that replays the same.
use quasar_editor::docs::{Document, DocumentKind};
use quasar_editor::plugin::{EditorPlugin, Panel, PanelItem, ToolInput, ViewportTool};
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionInfo, ActionRequest, DataSchema, Editor, SharedSchema};
use quasar_scene::Scene;
use quasar_ui::{ButtonState, MonospaceMeasure, PointerButton, Rect, UiInput, Vec2};
use serde_json::{Value, json};
use std::any::Any;
use std::path::Path;
use std::sync::Arc;

fn schema() -> SharedSchema {
    let mut s = DataSchema::default();
    s.components.insert(
        "Transform".into(),
        json!({"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]}),
    );
    s.components.insert("Counter".into(), json!({"n": 0}));
    Arc::new(s)
}

fn editor(root: &Path) -> Editor {
    Editor::new(Scene::new("level"), schema(), root).unwrap()
}

fn act(e: &mut Editor, name: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(name, args.clone()))
        .unwrap_or_else(|err| panic!("{name} {args}: {err}"))
}

/// A list of numbers in a `.numbers.json` file.
#[derive(Debug)]
struct Numbers(Vec<i64>);

impl Document for Numbers {
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        if let Some(n) = op.get("push").and_then(Value::as_i64) {
            self.0.push(n);
            Ok(json!({"pop": true}))
        } else if op.get("pop").is_some() {
            let n = self.0.pop().ok_or("empty")?;
            Ok(json!({"push": n}))
        } else {
            Err("push or pop".into())
        }
    }
    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(serde_json::to_vec(&self.0).unwrap())
    }
    fn summary(&self) -> Value {
        json!(self.0.len())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct NumbersPlugin;

impl EditorPlugin for NumbersPlugin {
    fn name(&self) -> &str {
        "numbers"
    }
    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.register_document(DocumentKind::new("numbers", ".numbers.json", |_, bytes| {
            Ok(Box::new(Numbers(
                serde_json::from_slice(bytes).map_err(|e| e.to_string())?,
            )) as Box<dyn Document>)
        }))?;
        editor.register_action(
            ActionInfo::new(
                "numbers.push",
                "Pushes a number.",
                json!({"type": "object", "properties": {"n": {"type": "integer"}}, "required": ["n"]}),
                false,
            ),
            |editor, args| editor.edit_document(None, &json!({"push": args["n"]})),
        )?;
        editor.add_panel(Panel::new("Numbers", |editor| {
            let n = editor.active_as::<Numbers>().map_or(0, |(_, d)| d.0.len());
            vec![
                PanelItem::text(format!("{n} numbers")),
                PanelItem::button(
                    "Push 7",
                    ActionRequest::new("numbers.push", json!({"n": 7})),
                ),
            ]
        }));
        editor.add_tool(ViewportTool::new(
            "numbers.click",
            "Number",
            |_, input: &ToolInput| {
                let n = if input.dragged { 2 } else { 1 };
                Some(ActionRequest::new("numbers.push", json!({"n": n})))
            },
        ));
        editor.add_inspector("Counter", |_, id, value| {
            vec![PanelItem::button(
                format!("Bump {id}"),
                ActionRequest::new(
                    "edit",
                    json!({"op": "set_field", "address": format!("{id}:Counter.n"), "value": value["n"].as_i64().unwrap_or(0) + 1}),
                ),
            )]
        });
        Ok(())
    }
}

#[test]
fn plugin_documents_share_the_undo_history_with_the_scene() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.numbers.json"), "[1]").unwrap();
    let mut e = editor(dir.path());
    e.add_plugin(NumbersPlugin).unwrap();
    assert!(e.add_plugin(NumbersPlugin).is_err());
    assert!(e.actions().iter().any(|a| a.name == "numbers.push"));
    act(&mut e, "doc.open", json!({"path": "a.numbers.json"}));
    act(&mut e, "node.create", json!({"id": "one"}));
    act(&mut e, "numbers.push", json!({"n": 2}));
    act(&mut e, "node.create", json!({"id": "two"}));
    act(&mut e, "numbers.push", json!({"n": 3}));
    let nums = |e: &Editor| {
        e.documents()
            .get_as::<Numbers>("a.numbers.json")
            .unwrap()
            .0
            .clone()
    };
    assert_eq!(nums(&e), vec![1, 2, 3]);
    assert_eq!(e.state_json()["documents_dirty"], true);
    // Undo walks back through both kinds of edit in order.
    act(&mut e, "undo", json!({}));
    assert_eq!(nums(&e), vec![1, 2]);
    assert!(e.scene().node("two").is_some());
    act(&mut e, "undo", json!({}));
    assert!(e.scene().node("two").is_none());
    act(&mut e, "undo", json!({}));
    assert_eq!(nums(&e), vec![1]);
    assert!(e.scene().node("one").is_some());
    act(&mut e, "redo", json!({}));
    assert_eq!(nums(&e), vec![1, 2]);
    act(&mut e, "redo", json!({}));
    assert!(e.scene().node("two").is_some());
    // A new edit drops what was left to redo.
    act(&mut e, "numbers.push", json!({"n": 9}));
    assert!(e.perform(ActionRequest::new("redo", json!({}))).is_err());
    // Saving writes the file; closing with changes needs discard.
    act(&mut e, "doc.save", json!({}));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.numbers.json")).unwrap(),
        "[1,2,9]"
    );
    assert_eq!(e.state_json()["documents_dirty"], false);
    act(&mut e, "numbers.push", json!({"n": 4}));
    assert!(
        e.perform(ActionRequest::new(
            "doc.close",
            json!({"path": "a.numbers.json"})
        ))
        .is_err()
    );
    act(
        &mut e,
        "doc.close",
        json!({"path": "a.numbers.json", "discard": true}),
    );
    assert_eq!(e.state().document, None);
    // Unknown kinds, paths that leave the folder and unknown tools are refused.
    assert!(
        e.perform(ActionRequest::new("doc.open", json!({"path": "x.txt"})))
            .is_err()
    );
    assert!(
        e.perform(ActionRequest::new(
            "doc.open",
            json!({"path": "../a.numbers.json"})
        ))
        .is_err()
    );
    assert!(
        e.perform(ActionRequest::new("tool.select", json!({"tool": "nope"})))
            .is_err()
    );
}

struct Person {
    bench: Workbench,
    editor: Editor,
    screen: Rect,
    performed: Vec<ActionRequest>,
}

impl Person {
    fn new(editor: Editor) -> Self {
        let mut p = Self {
            bench: Workbench::default(),
            editor,
            screen: Rect::new(0.0, 0.0, 1600.0, 960.0),
            performed: Vec::new(),
        };
        p.frame(UiInput::default());
        p
    }

    fn frame(&mut self, input: UiInput) {
        let out = self.bench.update(
            &mut self.editor,
            &input,
            self.screen,
            1.0,
            &MonospaceMeasure,
            1.0 / 60.0,
        );
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
            self.performed.push(request);
        }
    }

    fn at(&self, part: &str) -> Vec2 {
        let r = self
            .bench
            .part(part)
            .unwrap_or_else(|| panic!("{part} is not on screen"));
        Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    fn button(&mut self, at: Vec2, down: bool, pressed: bool, released: bool) {
        self.frame(
            UiInput {
                pointer: Some(at),
                ..UiInput::default()
            }
            .with_button(
                PointerButton::Primary,
                ButtonState {
                    down,
                    pressed,
                    released,
                },
            ),
        );
    }

    fn drag(&mut self, from: Vec2, to: Vec2) {
        self.frame(UiInput {
            pointer: Some(from),
            ..UiInput::default()
        });
        self.button(from, true, true, false);
        for k in 1..=4 {
            let t = k as f32 / 4.0;
            self.button(
                Vec2::new(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t),
                true,
                false,
                false,
            );
        }
        self.button(to, false, false, true);
        self.frame(UiInput {
            pointer: Some(to),
            ..UiInput::default()
        });
    }

    fn click(&mut self, part: &str) {
        let at = self.at(part);
        self.drag(at, at);
    }
}

#[test]
fn tools_panels_and_inspectors_act_through_actions() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.numbers.json"), "[]").unwrap();
    let setup = |e: &mut Editor| {
        e.add_plugin(NumbersPlugin).unwrap();
        act(e, "doc.open", json!({"path": "a.numbers.json"}));
        act(e, "node.create", json!({"id": "c"}));
        act(
            e,
            "edit",
            json!({"op": "set_component", "id": "c", "component": "Counter", "value": {"n": 0}}),
        );
    };
    let mut e = editor(dir.path());
    setup(&mut e);
    let mut p = Person::new(e);
    // The plugin's panel is a tab beside the Inspector; its button acts.
    p.click("tab:Numbers");
    p.click("button:Push 7");
    // The tool is on the toolbar; a click and a drag are one action each.
    p.click("button:Number");
    assert_eq!(p.editor.state().tool.as_deref(), Some("numbers.click"));
    let v = p.at("viewport");
    p.drag(v, v);
    p.drag(v, Vec2::new(v.x + 80.0, v.y + 30.0));
    p.click("button:Select");
    assert_eq!(p.editor.state().tool, None);
    // The inspector row under Counter.
    p.click("tab:Inspector");
    p.click("button:Bump c");
    let nums = |e: &Editor| {
        e.documents()
            .get_as::<Numbers>("a.numbers.json")
            .unwrap()
            .0
            .clone()
    };
    assert_eq!(nums(&p.editor), vec![7, 1, 2]);
    assert_eq!(p.editor.scene().get("c:Counter.n"), Some(&json!(1)));
    // The same requests as a script give the same result.
    let mut replay = editor(dir.path());
    setup(&mut replay);
    for r in &p.performed {
        replay.perform(r.clone()).unwrap();
    }
    assert_eq!(nums(&replay), nums(&p.editor));
    assert_eq!(replay.scene(), p.editor.scene());
    assert_eq!(replay.state().tool, p.editor.state().tool);
}

#[cfg(feature = "voxel")]
#[test]
fn voxel_structures_are_edited_with_place_fill_and_remove() {
    use quasar_editor::tools::voxel::VoxelPlugin;
    use quasar_voxel_world::structure::Structure;
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    e.add_plugin(VoxelPlugin::with_blocks(["stone", "planks"]))
        .unwrap();
    act(
        &mut e,
        "voxel.create",
        json!({"path": "huts/hut.structure.json"}),
    );
    act(
        &mut e,
        "voxel.fill",
        json!({"from": [0, 0, 0], "to": [2, 0, 2]}),
    );
    act(
        &mut e,
        "tool.set",
        json!({"tool": "voxel.place", "settings": {"block": "planks"}}),
    );
    act(
        &mut e,
        "voxel.place",
        json!({"cells": [[1, 1, 1], [1, 2, 1]]}),
    );
    act(&mut e, "voxel.remove", json!({"cell": [0, 0, 0]}));
    act(
        &mut e,
        "voxel.fill",
        json!({"from": [2, 0, 0], "to": [2, 0, 2], "air": true}),
    );
    let get = |e: &Editor| {
        e.documents()
            .get_as::<quasar_editor::tools::voxel::StructureDoc>("huts/hut.structure.json")
            .unwrap()
            .structure
            .clone()
    };
    let s = get(&e);
    assert_eq!(s.len(), 9 - 1 - 3 + 2);
    assert_eq!(s.get([1, 2, 1]), Some("planks"));
    assert_eq!(s.get([1, 0, 1]), Some("stone"));
    act(&mut e, "undo", json!({}));
    assert_eq!(get(&e).get([2, 0, 2]), Some("stone"));
    act(&mut e, "doc.save", json!({}));
    let text = std::fs::read_to_string(dir.path().join("huts/hut.structure.json")).unwrap();
    assert_eq!(Structure::from_json(&text).unwrap(), get(&e));
    // Bad requests change nothing.
    assert!(
        e.perform(ActionRequest::new(
            "voxel.fill",
            json!({"from": [0, 0, 0], "to": [5000, 5000, 0]})
        ))
        .is_err()
    );
    assert!(
        e.perform(ActionRequest::new(
            "voxel.create",
            json!({"path": "huts/hut.structure.json"})
        ))
        .is_err()
    );
}

#[cfg(feature = "voxel")]
#[test]
fn the_voxel_tool_turns_a_click_into_one_place_action() {
    use quasar_editor::tools::voxel::{StructureDoc, VoxelPlugin};
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    e.add_plugin(VoxelPlugin::with_blocks(["stone"])).unwrap();
    act(&mut e, "voxel.create", json!({"path": "t.structure.json"}));
    act(&mut e, "tool.select", json!({"tool": "voxel.place"}));
    let mut p = Person::new(e);
    let v = p.at("viewport");
    // Pointing at a place shows where the block will go.
    let view = p.bench.view(&p.editor).unwrap();
    let before = p.bench.tool_paint(&p.editor, &view).len();
    p.frame(UiInput {
        pointer: Some(v),
        ..UiInput::default()
    });
    let edges = p.bench.tool_paint(&p.editor, &view).len() - before;
    assert_eq!(edges, 24, "a box, each line with a rim");
    p.drag(v, v);
    let placed = p.performed.last().unwrap().clone();
    assert_eq!(placed.action, "voxel.place");
    let doc = p
        .editor
        .documents()
        .get_as::<StructureDoc>("t.structure.json")
        .unwrap();
    assert_eq!(doc.structure.len(), 1);
    // Clicking the same spot again stacks on top of the first block.
    p.drag(v, v);
    let doc = p
        .editor
        .documents()
        .get_as::<StructureDoc>("t.structure.json")
        .unwrap();
    assert_eq!(doc.structure.len(), 2);
    // The panel offers the blocks.
    p.click("tab:Voxels");
    assert!(p.bench.part("button:stone").is_some());
}

#[cfg(feature = "voxel")]
#[test]
fn the_sculpt_brush_adds_removes_paints_and_smooths() {
    use quasar_editor::tools::voxel::{StructureDoc, VoxelPlugin};
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    e.add_plugin(VoxelPlugin::with_blocks(["stone", "dirt"]))
        .unwrap();
    act(
        &mut e,
        "voxel.create",
        json!({"path": "hill.structure.json"}),
    );
    let len = |e: &Editor| {
        e.documents()
            .get_as::<StructureDoc>("hill.structure.json")
            .unwrap()
            .structure
            .len()
    };
    // A sphere of radius 3 around a cell centre holds 123 cells.
    act(
        &mut e,
        "voxel.sculpt",
        json!({"center": [0.5, 0.5, 0.5], "radius": 3}),
    );
    assert_eq!(len(&e), 123);
    // A stroke of overlapping cube stamps, one undo step.
    act(
        &mut e,
        "voxel.sculpt",
        json!({"centers": [[10.5, 0.5, 0.5], [11.5, 0.5, 0.5]], "radius": 1, "shape": "cube"}),
    );
    assert_eq!(len(&e), 123 + 3 * 3 * 4);
    act(&mut e, "undo", json!({}));
    assert_eq!(len(&e), 123);
    // Paint changes blocks only where solid.
    act(
        &mut e,
        "voxel.sculpt",
        json!({"center": [0.5, 3.5, 0.5], "radius": 1.5, "mode": "paint", "block": "dirt"}),
    );
    let s = e
        .documents()
        .get_as::<StructureDoc>("hill.structure.json")
        .unwrap()
        .structure
        .clone();
    assert_eq!(s.get([0, 3, 0]), Some("dirt"));
    assert_eq!(s.get([0, 0, 0]), Some("stone"));
    assert_eq!(s.len(), 123);
    // Smoothing a lone block removes it and fills a pit.
    act(&mut e, "voxel.place", json!({"cell": [0, 8, 0]}));
    act(&mut e, "voxel.remove", json!({"cell": [0, 0, 0]}));
    act(
        &mut e,
        "voxel.sculpt",
        json!({"centers": [[0.5, 8.5, 0.5], [0.5, 0.5, 0.5]], "radius": 0.5, "mode": "smooth"}),
    );
    let s = e
        .documents()
        .get_as::<StructureDoc>("hill.structure.json")
        .unwrap()
        .structure
        .clone();
    assert_eq!(s.get([0, 8, 0]), None, "the lone block is smoothed away");
    assert_eq!(s.get([0, 0, 0]), Some("stone"), "the pit is filled");
    // Remove carves, and bad radii are refused.
    act(
        &mut e,
        "voxel.sculpt",
        json!({"center": [0.5, 0.5, 0.5], "radius": 3, "mode": "remove"}),
    );
    assert_eq!(len(&e), 0);
    assert!(
        e.perform(ActionRequest::new(
            "voxel.sculpt",
            json!({"center": [0, 0, 0], "radius": 100})
        ))
        .is_err()
    );
    // The tool turns a drag into one sculpt stroke.
    act(&mut e, "tool.select", json!({"tool": "voxel.sculpt"}));
    let mut p = Person::new(e);
    let v = p.at("viewport");
    p.drag(v, v);
    assert_eq!(p.performed.last().unwrap().action, "voxel.sculpt");
    assert!(len(&p.editor) > 0);
    p.click("tab:Voxels");
    assert!(p.bench.part("button:smooth").is_some());
}

#[cfg(feature = "tilemap")]
#[test]
fn tile_maps_are_painted_erased_and_filled() {
    use quasar_editor::tools::tilemap::{TileMapDoc, TilemapPlugin, gid_at};
    let dir = tempfile::tempdir().unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/island-chase/assets");
    std::fs::create_dir_all(dir.path().join("tilesets")).unwrap();
    for f in ["island.tmj", "atlas.png", "tilesets/island.tsj"] {
        std::fs::copy(src.join(f), dir.path().join(f)).unwrap();
    }
    let mut e = editor(dir.path());
    e.add_plugin(TilemapPlugin).unwrap();
    act(&mut e, "doc.open", json!({"path": "island.tmj"}));
    let map = |e: &Editor| {
        e.documents()
            .get_as::<TileMapDoc>("island.tmj")
            .unwrap()
            .map
            .clone()
    };
    let before = gid_at(&map(&e), 1, 3, 4);
    act(
        &mut e,
        "tool.set",
        json!({"tool": "tilemap.paint", "settings": {"gid": 5, "layer": 1}}),
    );
    act(&mut e, "tilemap.paint", json!({"cells": [[3, 4], [4, 4]]}));
    assert_eq!(gid_at(&map(&e), 1, 3, 4), 5);
    act(
        &mut e,
        "tilemap.fill",
        json!({"from": [10, 10], "to": [12, 11], "gid": 7}),
    );
    assert_eq!(gid_at(&map(&e), 1, 12, 11), 7);
    act(&mut e, "tilemap.erase", json!({"cells": [[12, 11]]}));
    assert_eq!(gid_at(&map(&e), 1, 12, 11), 0);
    act(&mut e, "undo", json!({}));
    act(&mut e, "undo", json!({}));
    act(&mut e, "undo", json!({}));
    assert_eq!(gid_at(&map(&e), 1, 3, 4), before);
    act(&mut e, "redo", json!({}));
    act(&mut e, "doc.save", json!({}));
    // The saved file loads with quasar-tilemap, the way the game loads it.
    let (saved, _) = quasar_tilemap::load(dir.path().join("island.tmj")).unwrap();
    assert_eq!(gid_at(&saved, 1, 4, 4), 5);
    assert_eq!(saved, map(&e));
    // Out-of-bounds cells on a finite map are refused.
    assert!(
        e.perform(ActionRequest::new(
            "tilemap.paint",
            json!({"cells": [[-1, 0]]})
        ))
        .is_err()
    );
}

#[cfg(feature = "tilemap")]
#[test]
fn painted_terrain_joins_as_it_does_in_the_game() {
    use quasar_editor::tools::tilemap::{TileMapDoc, TilemapPlugin, gid_at};
    use quasar_tilemap::{Autotile, Grid};
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("t.png"), []).unwrap();
    std::fs::write(
        dir.path().join("rules.json"),
        r#"{"terrains": {"dirt": {"tileset": "t", "tiles": {"layout": "edges", "first": 4}}}}"#,
    )
    .unwrap();
    let map = json!({
        "quasar_version": 1, "tile_width": 8, "tile_height": 8, "width": 12, "height": 9,
        "properties": [{"name": "autotile", "type": "file", "value": "rules.json"}],
        "tilesets": [{"first_gid": 1, "name": "t", "image": "t.png", "image_width": 160,
            "image_height": 8, "tile_width": 8, "tile_height": 8, "columns": 20,
            "tile_count": 20}],
        "layers": [{"id": 1, "name": "l", "content": {"kind": "tiles", "chunks":
            [{"x": 0, "y": 0, "width": 12, "height": 9, "cells": vec![0; 108]}]}}]
    });
    std::fs::write(dir.path().join("a.tilemap.json"), map.to_string()).unwrap();
    let (blank, root) = quasar_tilemap::load(dir.path().join("a.tilemap.json")).unwrap();
    let mut e = editor(dir.path());
    e.add_plugin(TilemapPlugin).unwrap();
    act(&mut e, "doc.open", json!({"path": "a.tilemap.json"}));
    act(
        &mut e,
        "tilemap.fill",
        json!({"from": [2, 2], "to": [8, 6], "terrain": "dirt"}),
    );
    act(&mut e, "tilemap.erase", json!({"cells": [[5, 4], [2, 2]]}));
    act(
        &mut e,
        "tilemap.paint",
        json!({"cells": [[0, 0], [1, 0]], "terrain": "dirt"}),
    );
    let rules = Autotile::of(&blank, &root);
    let rules = rules.unwrap().unwrap();
    let dirt = rules.terrain("dirt").unwrap();
    let mut grid = Grid::new(&blank, "solid").unwrap().with_rules(rules);
    for (x, y) in (2..=6).flat_map(|y| (2..=8).map(move |x| (x, y))) {
        grid.set_tile(0, x, y, dirt).unwrap();
    }
    for (x, y, gid) in [(5, 4, 0), (2, 2, 0), (0, 0, dirt), (1, 0, dirt)] {
        grid.set_tile(0, x, y, gid).unwrap();
    }
    let now = |e: &Editor| {
        let docs = e.documents();
        docs.get_as::<TileMapDoc>("a.tilemap.json")
            .unwrap()
            .map
            .clone()
    };
    for (x, y) in (0..108).map(|i| (i % 12, i / 12)) {
        assert_eq!(gid_at(&now(&e), 1, x, y), grid.tile(0, x, y), "{x} {y}");
    }
    // One stroke is undone at once, with what it changed beside it.
    for _ in 0..3 {
        act(&mut e, "undo", json!({}));
    }
    assert!((0..108).all(|i| gid_at(&now(&e), 1, i % 12, i / 12) == 0));
    let wrong = json!({"cells": [[0, 0]], "terrain": "mud"});
    let wrong = e.perform(ActionRequest::new("tilemap.paint", wrong));
    assert!(wrong.unwrap_err().to_string().contains("dirt"));
}

#[cfg(feature = "animation")]
#[test]
fn timeline_keys_are_added_moved_and_sampled() {
    use quasar_editor::tools::timeline::{ClipDoc, TimelinePlugin};
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("bob.clip.json"),
        r#"{"name":"bob","duration":1.0,"tracks":[{"property":"y","interpolation":"Linear","keyframes":[{"time":0.0,"value":{"Float":0.0}},{"time":1.0,"value":{"Float":1.0}}]}],"markers":[]}"#,
    )
    .unwrap();
    let mut e = editor(dir.path());
    e.add_plugin(TimelinePlugin).unwrap();
    act(&mut e, "doc.open", json!({"path": "bob.clip.json"}));
    act(
        &mut e,
        "timeline.key",
        json!({"track": "y", "time": 0.5, "value": 4.0}),
    );
    act(
        &mut e,
        "timeline.key",
        json!({"track": "visible", "time": 0.0, "value": true}),
    );
    let s = act(&mut e, "timeline.sample", json!({"time": 0.25}));
    assert_eq!(s["y"], json!({"Float": 2.0}));
    assert_eq!(s["visible"], json!({"Bool": true}));
    act(
        &mut e,
        "timeline.key.move",
        json!({"track": "y", "from": 0.5, "to": 2.0}),
    );
    let clip = |e: &Editor| {
        e.documents()
            .get_as::<ClipDoc>("bob.clip.json")
            .unwrap()
            .clip
            .clone()
    };
    assert_eq!(clip(&e).duration(), 2.0);
    act(
        &mut e,
        "timeline.key.delete",
        json!({"track": "visible", "time": 0.0}),
    );
    assert_eq!(clip(&e).tracks().len(), 1);
    // A float key on a bool track is refused.
    act(&mut e, "undo", json!({}));
    assert!(
        e.perform(ActionRequest::new(
            "timeline.key",
            json!({"track": "visible", "time": 0.5, "value": 1.0})
        ))
        .is_err()
    );
    act(&mut e, "timeline.seek", json!({"time": 9.0}));
    assert_eq!(e.state().tools["timeline"]["time"], 2.0);
    act(&mut e, "doc.save", json!({}));
    let saved: quasar_animation::Clip =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("bob.clip.json")).unwrap())
            .unwrap();
    assert_eq!(saved, clip(&e));
}

#[cfg(feature = "tilemap")]
fn island_editor() -> (tempfile::TempDir, Editor) {
    use quasar_editor::tools::tilemap::TilemapPlugin;
    let dir = tempfile::tempdir().unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/island-chase/assets");
    std::fs::create_dir_all(dir.path().join("tilesets")).unwrap();
    for f in ["island.tmj", "atlas.png", "tilesets/island.tsj"] {
        std::fs::copy(src.join(f), dir.path().join(f)).unwrap();
    }
    let mut e = editor(dir.path());
    e.add_plugin(TilemapPlugin).unwrap();
    act(&mut e, "doc.open", json!({"path": "island.tmj"}));
    (dir, e)
}

#[cfg(feature = "tilemap")]
fn tile_map(e: &Editor) -> quasar_tilemap::Map {
    use quasar_editor::tools::tilemap::TileMapDoc;
    e.documents()
        .get_as::<TileMapDoc>("island.tmj")
        .unwrap()
        .map
        .clone()
}

#[cfg(feature = "tilemap")]
#[test]
fn tile_map_brush_flood_pick_select_and_stamp() {
    use quasar_editor::tools::tilemap::gid_at;
    let (_dir, mut e) = island_editor();
    let set = |e: &mut Editor, s: Value| {
        act(
            e,
            "tool.set",
            json!({"tool": "tilemap.paint", "settings": s}),
        );
    };
    // A fresh layer to work on, so the island's tiles don't interfere.
    let layer = act(&mut e, "tilemap.layer.add", json!({"name": "work"}))["layer"]
        .as_u64()
        .unwrap();
    set(&mut e, json!({"layer": layer, "gid": 3, "flip_x": true}));
    act(&mut e, "tilemap.paint", json!({"cells": [[2, 2]]}));
    let l = layer as u32;
    assert_eq!(gid_at(&tile_map(&e), l, 2, 2), 3 | quasar_tilemap::FLIP_X);
    // Bucket fill: a closed 5x5 box of tile 3 filled with 9 inside.
    set(&mut e, json!({"gid": 3, "flip_x": false}));
    act(
        &mut e,
        "tilemap.fill",
        json!({"from": [10, 10], "to": [14, 14]}),
    );
    act(
        &mut e,
        "tilemap.fill",
        json!({"from": [11, 11], "to": [13, 13], "gid": 0}),
    );
    let r = act(&mut e, "tilemap.flood", json!({"at": [12, 12], "gid": 9}));
    assert_eq!(r["cells"], 9);
    assert_eq!(gid_at(&tile_map(&e), l, 12, 12), 9);
    assert_eq!(gid_at(&tile_map(&e), l, 10, 10), 3);
    assert_eq!(gid_at(&tile_map(&e), l, 15, 15), 0);
    // Pick takes the tile and its flips as the brush.
    act(&mut e, "tilemap.pick", json!({"at": [2, 2]}));
    let s = e.tool_settings("tilemap.paint").clone();
    assert_eq!(
        (s["gid"].clone(), s["flip_x"].clone()),
        (json!(3), json!(true))
    );
    // Select, copy as a stamp, paint the stamp elsewhere, delete.
    act(
        &mut e,
        "tilemap.select",
        json!({"from": [10, 10], "to": [11, 11]}),
    );
    assert_eq!(
        act(&mut e, "tilemap.copy", json!({})),
        json!({"width": 2, "height": 2})
    );
    act(&mut e, "tilemap.paint", json!({"cells": [[30, 30]]}));
    let m = tile_map(&e);
    assert_eq!(
        [
            gid_at(&m, l, 30, 30),
            gid_at(&m, l, 31, 30),
            gid_at(&m, l, 30, 31),
            gid_at(&m, l, 31, 31)
        ],
        [3, 3, 3, 9]
    );
    act(&mut e, "tilemap.delete", json!({}));
    assert_eq!(gid_at(&tile_map(&e), l, 11, 11), 0);
    act(&mut e, "tilemap.select", json!({}));
    assert!(e.tool_settings("tilemap.paint").get("selection").is_none());
    // Every edit undoes back to the opened map, layer included.
    let before = {
        let (_d, fresh) = island_editor();
        tile_map(&fresh)
    };
    while tile_map(&e) != before {
        act(&mut e, "undo", json!({}));
    }
    assert!(e.perform(ActionRequest::new("undo", json!({}))).is_err() || tile_map(&e) == before);
}

/// A drag that leaves a map with a fixed size paints what is in it.
#[cfg(feature = "tilemap")]
#[test]
fn a_tile_map_is_painted_up_to_its_edge() {
    use quasar_editor::ViewMode;
    use quasar_editor::plugin::ToolInput;
    use quasar_editor::tools::tilemap::{Stamp, gid_at};
    let (_dir, mut e) = island_editor();
    let set = |e: &mut Editor, s: Value| {
        let args = json!({"tool": "tilemap.paint", "settings": s});
        act(e, "tool.set", args);
    };
    let layer = act(&mut e, "tilemap.layer.add", json!({"name": "work"}))["layer"].clone();
    let l = layer.as_u64().unwrap() as u32;
    set(&mut e, json!({"layer": layer, "gid": 3}));
    let drag = |e: &mut Editor, from: [f32; 2], to: [f32; 2], control: bool| {
        let input = ToolInput {
            mode: ViewMode::TwoD,
            rays: Vec::new(),
            ground: [from, to].map(|[x, y]| Some([x, y, 0.0])).to_vec(),
            shift: false,
            control,
            dragged: true,
        };
        let tool = e.plugins().tool("tilemap.paint").unwrap().clone();
        (tool.gesture)(e, &input).map(|request| e.perform(request).unwrap())
    };
    // Rows go down, places in the scene go up.
    let done = drag(&mut e, [2.5, -0.5], [-2.5, -0.5], false).unwrap();
    assert_eq!(done["cells"], 3);
    assert_eq!(gid_at(&tile_map(&e), l, 0, 0), 3);
    let done = drag(&mut e, [1.5, -1.5], [-9.5, 9.5], true).unwrap();
    assert_eq!(done["cells"], 4);
    assert!(drag(&mut e, [-5.5, 5.5], [-1.5, 1.5], true).is_none());
    assert!(drag(&mut e, [-5.5, 5.5], [-1.5, 1.5], false).is_none());

    let width = tile_map(&e).width as i32;
    let stamp = Stamp {
        width: 3,
        height: 2,
        gids: vec![5; 6],
    };
    set(&mut e, json!({ "stamp": stamp }));
    let x = width as f32 - 1.5;
    let done = drag(&mut e, [x, -3.5], [x, -3.5], false).unwrap();
    assert_eq!(done["cells"], 4);
    assert_eq!(gid_at(&tile_map(&e), l, width - 1, 4), 5);

    // Where nobody drags, a tile outside is a mistake.
    let outside = json!({"cells": [[0, 0], [-1, 0]], "gid": 3});
    let refused = e.perform(ActionRequest::new("tilemap.paint", outside));
    assert!(refused.is_err());
}

#[cfg(feature = "tilemap")]
#[test]
fn tile_map_actions_refuse_a_layer_that_is_not_there() {
    let (_dir, mut e) = island_editor();
    let map = tile_map(&e);
    for layer in [json!(99), json!(4294967297u64), json!("ground")] {
        for (action, args) in [
            ("tilemap.erase", json!({"cells": [[3, 3]], "layer": layer})),
            ("tilemap.layer.remove", json!({ "layer": layer })),
            ("tilemap.object.add", json!({ "layer": layer })),
        ] {
            let refused = e.perform(ActionRequest::new(action, args));
            assert!(refused.is_err(), "{action} {layer}");
        }
    }
    assert_eq!(tile_map(&e), map);
}

/// Every pointer move works out what a stamp would paint.
#[cfg(feature = "tilemap")]
#[test]
fn a_large_stamp_does_not_hold_up_the_view() {
    use quasar_editor::ViewMode;
    use quasar_editor::plugin::ToolInput;
    use quasar_editor::tools::tilemap::Stamp;
    use quasar_editor::view::ViewCamera;
    let (dir, mut e) = island_editor();
    let map = json!({"path": "wide.tilemap.json", "image": "atlas.png", "tile_width": 16, "tile_height": 16});
    act(&mut e, "tilemap.new", map);
    act(&mut e, "doc.open", json!({"path": "wide.tilemap.json"}));
    act(&mut e, "tool.select", json!({"tool": "tilemap.paint"}));
    let stamp = Stamp {
        width: 256,
        height: 256,
        gids: vec![1; 256 * 256],
    };
    let args = json!({"tool": "tilemap.paint", "settings": {"stamp": stamp}});
    act(&mut e, "tool.set", args);
    let view = ViewCamera::new(&e.state().camera, Rect::new(0.0, 0.0, 320.0, 320.0));
    let input = ToolInput {
        mode: ViewMode::ThreeD,
        rays: Vec::new(),
        ground: vec![Some([0.5, 0.0, 0.5]); 2],
        shift: false,
        control: false,
        dragged: false,
    };
    let tool = e.plugins().tool("tilemap.paint").unwrap().clone();
    let begun = std::time::Instant::now();
    tool.paint.unwrap()(&e, &view, Some(&input));
    let took = begun.elapsed();
    assert!(took.as_secs_f32() < 2.0, "{took:?}");
    drop(dir);
}

#[cfg(feature = "tilemap")]
#[test]
fn a_very_large_tile_map_has_no_tiles_at_first() {
    use quasar_editor::tools::tilemap::{TileMapDoc, gid_at};
    let (_dir, mut e) = island_editor();
    let path = "large.tilemap.json";
    let new = json!({"path": path, "image": "atlas.png", "tile_width": 16, "tile_height": 16,
        "width": 100_000, "height": 100_000});
    act(&mut e, "tilemap.new", new);
    act(&mut e, "doc.open", json!({ "path": path }));
    act(&mut e, "tilemap.layer.add", json!({"name": "more"}));
    let paint = json!({"cells": [[99_999, 99_999]], "gid": 2, "layer": 2});
    act(&mut e, "tilemap.paint", paint);
    let doc = e.documents().get_as::<TileMapDoc>(path).unwrap();
    assert_eq!(gid_at(&doc.map, 2, 99_999, 99_999), 2);
}

#[cfg(feature = "tilemap")]
#[test]
fn tile_map_layers_objects_and_properties_round_trip() {
    use quasar_tilemap::LayerContent;
    let (dir, mut e) = island_editor();
    act(
        &mut e,
        "tilemap.layer",
        json!({"layer": 5, "visible": false, "parallax": [0.5, 0.5], "opacity": 0.5}),
    );
    act(
        &mut e,
        "tilemap.layer.move",
        json!({"layer": 5, "index": 0}),
    );
    let objects = act(
        &mut e,
        "tilemap.layer.add",
        json!({"name": "triggers", "kind": "objects"}),
    )["layer"]
        .as_u64()
        .unwrap();
    let id = act(
        &mut e,
        "tilemap.object.add",
        json!({"layer": objects, "name": "exit", "class": "trigger", "x": 32.0, "y": 48.0, "width": 16.0, "height": 16.0}),
    )["id"]
        .as_u64()
        .unwrap();
    act(
        &mut e,
        "tilemap.object.set",
        json!({"layer": objects, "id": id, "x": 64.0,
               "properties": [{"name": "locked", "type": "bool", "value": true}]}),
    );
    act(
        &mut e,
        "tilemap.property",
        json!({"target": format!("object:{objects}:{id}"), "name": "to", "value": "cave"}),
    );
    act(
        &mut e,
        "tilemap.property",
        json!({"target": "tile:2", "name": "solid", "value": true}),
    );
    act(
        &mut e,
        "tilemap.property",
        json!({"target": "map", "name": "title", "value": "Renamed"}),
    );
    act(
        &mut e,
        "tilemap.property",
        json!({"target": "map", "name": "author", "value": null}),
    );
    // What is at the trigger's cell (x 64 / 16 = 4, y 48 / 16 = 3).
    let info = act(&mut e, "tilemap.info", json!({"at": [4, 3]}));
    assert_eq!(info["objects"][0]["name"], "exit");
    assert_eq!(info["objects"][0]["trigger"], true);
    assert_eq!(
        act(&mut e, "tilemap.info", json!({"gid": 2}))["properties"][0]["name"],
        "solid"
    );
    // A bad edit is refused and changes nothing.
    let map = tile_map(&e);
    assert!(
        e.perform(ActionRequest::new(
            "tilemap.layer",
            json!({"layer": 1, "opacity": "x"})
        ))
        .is_err()
    );
    assert!(
        e.perform(ActionRequest::new(
            "doc.edit",
            json!({"op": {"set": [{"pointer": "/tile_width", "value": 0}]}})
        ))
        .is_err()
    );
    assert_eq!(tile_map(&e), map);
    act(&mut e, "doc.save", json!({}));
    let (saved, _) = quasar_tilemap::load(dir.path().join("island.tmj")).unwrap();
    assert_eq!(saved.layers[0].id, 5);
    assert!(!saved.layers[0].visible);
    assert_eq!(saved.layers[0].parallax, [0.5, 0.5]);
    let LayerContent::Objects { objects: list } = &saved.layer(objects as u32).unwrap().content
    else {
        panic!("an object layer");
    };
    assert_eq!((list[0].x, list[0].class.as_str()), (64.0, "trigger"));
    assert_eq!(
        quasar_tilemap::property(&list[0].properties, "locked"),
        Some(&json!(true))
    );
    assert_eq!(
        quasar_tilemap::property(&list[0].properties, "to"),
        Some(&json!("cave"))
    );
    assert_eq!(
        quasar_tilemap::property(&saved.properties, "title"),
        Some(&json!("Renamed"))
    );
    assert!(quasar_tilemap::property(&saved.properties, "author").is_none());
    assert_eq!(saved, tile_map(&e));
    act(&mut e, "tilemap.layer.remove", json!({"layer": objects}));
    act(&mut e, "undo", json!({}));
    assert_eq!(tile_map(&e), saved);
}

#[cfg(feature = "tilemap")]
#[test]
fn tile_map_view_draws_tiles_overlays_and_animation() {
    use quasar_editor::state::{CameraState, ViewMode};
    use quasar_editor::view::{ViewCamera, ViewPaint};
    let (_dir, mut e) = island_editor();
    let camera = CameraState {
        mode: ViewMode::TwoD,
        target: [8.0, -8.0, 0.0],
        height: 16.0,
        ..CameraState::default()
    };
    act(&mut e, "camera.set", json!({"camera": camera}));
    let view = ViewCamera::new(&e.state().camera, Rect::new(0.0, 0.0, 320.0, 320.0));
    act(
        &mut e,
        "tool.set",
        json!({"tool": "tilemap.paint", "settings": {"collision": true}}),
    );
    // No node of the scene has this map.
    act(&mut e, "tool.select", json!({"tool": "tilemap.paint"}));
    let paint = e
        .plugins()
        .tool("tilemap.paint")
        .unwrap()
        .paint
        .clone()
        .unwrap();
    let drawn = paint(&e, &view, None);
    let images: Vec<_> = drawn
        .iter()
        .filter_map(|p| match p {
            ViewPaint::Image { file, source, .. } => Some((file.clone(), *source)),
            _ => None,
        })
        .collect();
    assert!(images.len() > 200, "{} tiles drawn", images.len());
    assert!(images.iter().all(|(f, _)| f.ends_with("atlas.png")));
    // Only the visible part of the 128 x 96 map is drawn.
    assert!(images.len() < 2000);
    // Solid tiles get the collision overlay; markers are drawn as objects.
    let overlay = |d: &[ViewPaint]| {
        d.iter()
            .filter(
                |p| matches!(p, ViewPaint::Rect { color, .. } if color[0] > 200 && color[3] < 128),
            )
            .count()
    };
    let texts = drawn
        .iter()
        .filter(|p| matches!(p, ViewPaint::Text { .. }))
        .count();
    assert!(overlay(&drawn) > 0);
    act(
        &mut e,
        "tool.set",
        json!({"tool": "tilemap.paint", "settings": {"collision": false, "objects": false}}),
    );
    let plain = paint(&e, &view, None);
    assert_eq!(overlay(&plain), 0);
    assert!(
        plain
            .iter()
            .filter(|p| matches!(p, ViewPaint::Text { .. }))
            .count()
            < texts.max(1)
    );
    // Animated tiles make the window redraw; turning animation off stops it.
    let animation = e
        .plugins()
        .tool("tilemap.paint")
        .unwrap()
        .animation
        .clone()
        .unwrap();
    assert_eq!(animation(&e), Some(110));
    act(
        &mut e,
        "tool.set",
        json!({"tool": "tilemap.paint", "settings": {"animate": false}}),
    );
    assert_eq!(animation(&e), None);
    // Parallax preview moves a 0.5-parallax layer against the camera.
    act(
        &mut e,
        "tool.set",
        json!({"tool": "tilemap.paint", "settings": {"all_layers": false, "layer": 1}}),
    );
    act(
        &mut e,
        "tilemap.layer",
        json!({"layer": 1, "parallax": [0.5, 0.5]}),
    );
    let first = |d: Vec<ViewPaint>| {
        d.into_iter()
            .find_map(|p| match p {
                ViewPaint::Image { min, .. } => Some(min),
                _ => None,
            })
            .unwrap()
    };
    let still = first(paint(&e, &view, None));
    act(
        &mut e,
        "tool.set",
        json!({"tool": "tilemap.paint", "settings": {"parallax": true}}),
    );
    let moved = first(paint(&e, &view, None));
    assert_ne!(still, moved);
    // The palette shows the tileset's tiles as pictures.
    let panel = e.plugins().panel("Tiles").unwrap().build.clone();
    let items = panel(&e);
    fn pictures_in(items: &[PanelItem]) -> usize {
        let count = |i: &PanelItem| match i {
            PanelItem::Image { .. } => 1,
            PanelItem::Row(i) | PanelItem::Column(i) => pictures_in(i),
            PanelItem::Grid { items, .. } => pictures_in(items),
            _ => 0,
        };
        items.iter().map(count).sum()
    }
    let pictures = pictures_in(&items);
    assert_eq!(pictures, 32);
}

#[cfg(feature = "tilemap")]
#[test]
fn documents_autosave_recover_and_notice_disk_changes() {
    use quasar_editor::tools::tilemap::gid_at;
    let (dir, mut e) = island_editor();
    let file = dir.path().join("island.tmj");
    let original = std::fs::read(&file).unwrap();
    act(
        &mut e,
        "tilemap.paint",
        json!({"cells": [[3, 4]], "gid": 7, "layer": 1}),
    );
    // Autosave writes a recovery copy, never the file.
    assert_eq!(
        act(&mut e, "doc.autosave", json!({})),
        json!(["island.tmj"])
    );
    assert_eq!(act(&mut e, "doc.autosave", json!({})), json!([]));
    assert_eq!(std::fs::read(&file).unwrap(), original);
    let recovery = dir.path().join(".quasar-recovery");
    assert_eq!(std::fs::read_dir(&recovery).unwrap().count(), 2);
    // The editor "crashes"; a new one offers the unsaved edits back.
    drop(e);
    let (_unused, mut e) = {
        let mut e = editor(dir.path());
        e.add_plugin(quasar_editor::tools::tilemap::TilemapPlugin)
            .unwrap();
        act(&mut e, "doc.open", json!({"path": "island.tmj"}));
        (0, e)
    };
    assert!(e.documents().recovery("island.tmj").is_some());
    assert_eq!(
        gid_at(&tile_map(&e), 1, 3, 4),
        gid_at(&quasar_tilemap::load(&file).unwrap().0, 1, 3, 4)
    );
    act(&mut e, "doc.recover", json!({"path": "island.tmj"}));
    assert_eq!(gid_at(&tile_map(&e), 1, 3, 4), 7);
    assert!(e.documents().is_dirty("island.tmj"));
    act(&mut e, "doc.save", json!({}));
    assert_eq!(std::fs::read_dir(&recovery).unwrap().count(), 0);
    // Another program changes the file: a clean document reloads.
    let mut other = quasar_tilemap::load(&file).unwrap().0;
    other.set_tile(1, 5, 5, 9).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&file, quasar_tilemap::to_tiled_json(&other).unwrap()).unwrap();
    assert_eq!(
        act(&mut e, "doc.check", json!({})),
        json!([{"path": "island.tmj", "change": "reloaded"}])
    );
    assert_eq!(gid_at(&tile_map(&e), 1, 5, 5), 9);
    assert_eq!(act(&mut e, "doc.check", json!({})), json!([]));
    // With unsaved edits, it's a conflict: saving is refused until forced.
    act(
        &mut e,
        "tilemap.paint",
        json!({"cells": [[6, 6]], "gid": 2, "layer": 1}),
    );
    other.set_tile(1, 5, 5, 10).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&file, quasar_tilemap::to_tiled_json(&other).unwrap()).unwrap();
    assert_eq!(
        act(&mut e, "doc.check", json!({})),
        json!([{"path": "island.tmj", "change": "conflict"}])
    );
    assert!(
        e.perform(ActionRequest::new("doc.save", json!({})))
            .is_err()
    );
    assert_eq!(gid_at(&tile_map(&e), 1, 6, 6), 2);
    act(&mut e, "doc.reload", json!({"path": "island.tmj"}));
    assert_eq!(
        (
            gid_at(&tile_map(&e), 1, 5, 5),
            gid_at(&tile_map(&e), 1, 6, 6) == 2
        ),
        (10, false)
    );
    act(
        &mut e,
        "tilemap.paint",
        json!({"cells": [[6, 6]], "gid": 2, "layer": 1}),
    );
    act(&mut e, "doc.save", json!({"force": true}));
    assert_eq!(gid_at(&quasar_tilemap::load(&file).unwrap().0, 1, 6, 6), 2);
}
