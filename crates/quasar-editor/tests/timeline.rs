//! Making clips in the timeline, by action and by hand.
use quasar_animation::{ClipSet, Ease, Interpolation, Value as Anim};
use quasar_components::{Animation, AssetRoot, ComponentsPlugin, Light, PropertyClips, Transform};
use quasar_editor::tools::clips::ClipsPlugin;
use quasar_editor::tools::timeline::{ClipsDoc, TimelinePlugin};
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, DataSchema, Editor};
use quasar_runtime::{App, Clock};
use quasar_scene::ecs::SceneId;
use quasar_scene::{Node, Scene};
use quasar_systems::models::ModelPlugin;
use quasar_systems::property_clips::PropertyClipPlugin;
use quasar_ui::{ButtonState, Modifiers, MonospaceMeasure, PointerButton, Rect, UiInput, Vec2};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

const DOOR: &str = r#"{
  "open": {
    "tracks": {
      "Transform.translation": { "smooth": true, "keys": [[0, [0, 0, 0]], [2, [0, 4, 0]]] },
      "lamp:Light.intensity": { "keys": [[0, 0], [0.5, 3, [0.3, 0, 0.4, 1.6]], [2, 1]] }
    },
    "markers": [{ "time": 0.5, "name": "creak" }]
  }
}
"#;

fn editor(root: &Path) -> Editor {
    let mut schema = DataSchema::default();
    for (name, value) in [
        ("Transform", json!(Transform::default())),
        ("Light", json!(Light::default())),
        ("PropertyClips", json!(PropertyClips::default())),
        ("Animation", json!(Animation::default())),
    ] {
        schema.components.insert(name.into(), value);
    }
    let mut scene = Scene::new("hall");
    let node = |id: &str, parent: Option<&str>, components: Value| Node {
        id: id.into(),
        parent: parent.map(str::to_owned),
        components: components
            .as_object()
            .unwrap()
            .clone()
            .into_iter()
            .collect(),
        ..Node::default()
    };
    scene.nodes = vec![
        node(
            "door",
            None,
            json!({"Transform": {"translation": [5, 0, 0]}, "PropertyClips": {"file": "door.clips.json"}, "Animation": {"clip": "open"}}),
        ),
        node("lamp", Some("door"), json!({"Transform": {}, "Light": {}})),
        node("gate", None, json!({"Transform": {}})),
    ];
    std::fs::write(root.join("door.clips.json"), DOOR).unwrap();
    let mut editor = Editor::new(scene, Arc::new(schema), root).unwrap();
    editor.add_plugin(ClipsPlugin).unwrap();
    editor.add_plugin(TimelinePlugin).unwrap();
    editor
}

#[track_caller]
fn act(e: &mut Editor, name: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(name, args.clone()))
        .unwrap_or_else(|err| panic!("{name} {args}: {err}"))
}

fn refused(e: &mut Editor, name: &str, args: Value) -> String {
    e.perform(ActionRequest::new(name, args)).unwrap_err()
}

fn set(e: &Editor) -> ClipSet {
    let doc = e.documents().get_as::<ClipsDoc>("door.clips.json");
    doc.unwrap().set.clone()
}

fn keys(e: &Editor, track: &str) -> Vec<(f32, Anim)> {
    let set = set(e);
    let mut tracks = set.get("open").unwrap().tracks().iter();
    let track = tracks.find(|t| t.property() == track);
    let keys = track.into_iter().flat_map(|t| t.keyframes());
    keys.map(|k| (k.time, k.value)).collect()
}

fn set_field(e: &mut Editor, address: &str, value: Value) {
    let edit = json!({"op": "set_field", "address": address, "value": value});
    act(e, "edit", edit);
}

fn near(a: &Value, b: f64) -> bool {
    (a.as_f64().unwrap() - b).abs() < 1e-4
}

#[test]
fn a_file_that_is_saved_reads_as_it_was_written() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    act(&mut e, "timeline.select", json!({"node": "door"}));
    // There and back again.
    act(&mut e, "timeline.duration", json!({"seconds": 3}));
    act(&mut e, "timeline.duration", json!({"seconds": 2}));
    act(&mut e, "doc.save", json!({}));
    let text = std::fs::read_to_string(dir.path().join("door.clips.json")).unwrap();
    assert_eq!(text, DOOR);
}

#[test]
fn a_clip_is_made_by_action_and_plays_in_a_game() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    act(
        &mut e,
        "timeline.new",
        json!({"path": "clips/gate", "clip": "rise", "node": "gate"}),
    );
    assert_eq!(e.scene().get("gate:Animation.clip"), Some(&json!("rise")));
    act(
        &mut e,
        "timeline.track.add",
        json!({"track": "Transform.translation"}),
    );
    let key = json!({"track": "Transform.translation", "time": 1, "value": [0, 6, 0], "interpolation": "smooth"});
    act(&mut e, "timeline.key", key);
    act(&mut e, "timeline.marker", json!({"name": "top", "time": 1}));
    let about = act(&mut e, "timeline.describe", json!({}));
    assert_eq!(about["tracks"][0]["changes"], "gate:Transform.translation");
    assert_eq!(about["duration"], 1.0);
    act(&mut e, "doc.save", json!({}));

    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins((ComponentsPlugin, ModelPlugin, PropertyClipPlugin));
    let clips = PropertyClips::new("clips/gate.clips.json");
    let rise = Animation {
        looping: false,
        ..Animation::new("rise")
    };
    let gate = (SceneId("gate".into()), clips, rise, Transform::default());
    let gate = app.world_mut().spawn(gate).id();
    let clock = app.world().resource::<Clock>();
    let (step, rate) = (clock.step_duration(), clock.rate() as u32);
    let height = |app: &App| app.world().get::<Transform>(gate).unwrap().translation.y;
    for _ in 0..rate / 2 {
        app.frame(step);
    }
    assert!((height(&app) - 3.0).abs() < 0.2, "{}", height(&app));
    for _ in 0..rate {
        app.frame(step);
    }
    assert_eq!(height(&app), 6.0);
}

#[test]
fn every_change_can_be_undone() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    act(&mut e, "timeline.select", json!({"node": "door"}));
    let before = set(&e);
    let lamp = "lamp:Light.intensity";
    let steps = [
        ("timeline.clip.add", json!({"name": "shut", "like": "open"})),
        ("timeline.select", json!({"clip": "open"})),
        ("timeline.track.add", json!({"track": "lamp:Light.color"})),
        (
            "timeline.track.set",
            json!({"track": lamp, "interpolation": "cubic"}),
        ),
        (
            "timeline.keys.copy",
            json!({"keys": [[lamp, 0], [lamp, 0.5]], "to": 3}),
        ),
        ("timeline.keys.move", json!({"by": -0.25})),
        ("timeline.keys.ease", json!({"ease": "overshoots"})),
        ("timeline.keys.delete", json!({"keys": [[lamp, 0]]})),
        (
            "timeline.marker",
            json!({"name": "creak", "was": 0.5, "time": 0.75}),
        ),
        (
            "timeline.track.remove",
            json!({"track": "Transform.translation"}),
        ),
        ("timeline.clip.rename", json!({"name": "swing"})),
        ("timeline.clip.remove", json!({"clip": "shut"})),
    ];
    let changes = steps.len() - 1;
    for (name, args) in steps {
        act(&mut e, name, args);
    }
    let after = set(&e);
    let clip = after.get("swing").unwrap();
    assert_eq!(clip.duration(), 3.5);
    assert_eq!(clip.markers()[0].time, 0.75);
    let track = clip.tracks().iter().find(|t| t.property() == lamp).unwrap();
    let times: Vec<f32> = track.keyframes().iter().map(|k| k.time).collect();
    assert_eq!(times, [0.5, 2.0, 2.75, 3.25]);
    assert_eq!(track.interpolation(), Interpolation::Cubic);
    assert_eq!(track.ease(3), Some(Ease::Curve([0.3, 0.0, 0.4, 1.6])));
    for _ in 0..changes {
        act(&mut e, "undo", json!({}));
    }
    assert_eq!(set(&e), before);
    for _ in 0..changes {
        act(&mut e, "redo", json!({}));
    }
    assert_eq!(set(&e), after);
}

#[test]
fn what_cannot_be_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    assert!(refused(&mut e, "timeline.seek", json!({"time": 1})).contains("open a file"));
    act(&mut e, "timeline.select", json!({"node": "door"}));
    let before = set(&e);
    for (name, args) in [
        ("timeline.track.add", json!({"track": "Light.intensity"})),
        (
            "timeline.track.add",
            json!({"track": "lamp:Light.intensity"}),
        ),
        (
            "timeline.key",
            json!({"track": "lamp:Light.intensity", "time": 1, "value": [1, 2]}),
        ),
        (
            "timeline.key",
            json!({"track": "lamp:Light.intensity", "time": 1, "value": "much"}),
        ),
        (
            "timeline.key.delete",
            json!({"track": "lamp:Light.intensity", "time": 1.7}),
        ),
        ("timeline.keys.move", json!({"by": 1})),
        (
            "timeline.keys.ease",
            json!({"keys": [["lamp:Light.intensity", 0]], "ease": "quickly"}),
        ),
        ("timeline.duration", json!({"seconds": 1})),
        ("timeline.clip.add", json!({"name": "open"})),
        ("timeline.select", json!({"clip": "shut"})),
        ("timeline.new", json!({"path": "door.clips.json"})),
    ] {
        refused(&mut e, name, args);
    }
    assert_eq!(set(&e), before);
    // A track for something that isn't there stays, and says so.
    let key = json!({"track": "bell:Light.intensity", "time": 0, "value": 1});
    act(&mut e, "timeline.key", key);
    let about = act(&mut e, "timeline.describe", json!({}));
    let bell = &about["tracks"].as_array().unwrap()[1];
    assert!(bell["problem"].as_str().unwrap().contains("no such field"));
    let free = about["could_have"].as_array().unwrap();
    assert!(
        free.contains(&json!("lamp:Light.color")) && !free.contains(&json!("lamp:Light.intensity"))
    );
}

#[test]
fn changes_become_keys_while_the_clip_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    act(&mut e, "timeline.select", json!({"node": "door"}));
    let scene = e.scene().clone();
    act(&mut e, "timeline.seek", json!({"time": 1}));
    // The clip shows, and the scene stays.
    let shown = |e: &Editor, id: &str, field: &str| e.posed()[id][field].clone();
    assert!(near(&shown(&e, "door", "Transform.translation")[1], 2.0));
    assert_eq!(e.poses().own["door"].translation, [0.0, 2.0, 0.0]);
    // A field with a track.
    set_field(&mut e, "lamp:Light.intensity", json!(7));
    assert_eq!(keys(&e, "lamp:Light.intensity")[2], (1.0, Anim::Float(7.0)));
    // Moving it in the view, from where it is shown.
    act(
        &mut e,
        "transform.translate",
        json!({"ids": ["door"], "delta": [1, 0, 0]}),
    );
    let moved = keys(&e, "Transform.translation");
    assert_eq!(moved[1], (1.0, Anim::Vec3([1.0, 2.0, 0.0])));
    assert_eq!(e.scene(), &scene);
    // One without a track changes the scene, unless it records.
    act(
        &mut e,
        "transform.rotate",
        json!({"ids": ["door"], "axis": [0, 1, 0], "degrees": 30}),
    );
    assert_ne!(e.scene(), &scene);
    assert_eq!(keys(&e, "Transform.rotation"), []);
    let kept = &e.scene().node("door").unwrap().components["Transform"];
    assert_eq!(kept["translation"][0], 5);
    act(&mut e, "undo", json!({}));
    act(&mut e, "timeline.record", json!({}));
    for (time, turn) in [(0.5, 100), (1.0, 100), (1.5, 100)] {
        act(&mut e, "timeline.seek", json!({"time": time}));
        act(
            &mut e,
            "transform.rotate",
            json!({"ids": ["door"], "axis": [0, 1, 0], "degrees": turn}),
        );
    }
    // It goes on round, and not back the short way.
    let turns: Vec<Anim> = keys(&e, "Transform.rotation").iter().map(|k| k.1).collect();
    let round = |v: &Anim| v.as_vec3().unwrap()[1].round();
    assert_eq!(
        turns.iter().map(round).collect::<Vec<_>>(),
        [100.0, 200.0, 300.0]
    );
    set_field(&mut e, "lamp:Light.color", json!([0.5, 0.25, 0]));
    assert_eq!(keys(&e, "lamp:Light.color")[0].0, 1.5);
    assert_eq!(e.scene(), &scene);
    // The scene as it is again.
    act(&mut e, "timeline.show", json!({"on": false}));
    assert!(e.posed().is_empty());
    set_field(&mut e, "lamp:Light.intensity", json!(2));
    assert_ne!(e.scene(), &scene);
}

#[test]
fn undo_shows_in_the_viewport_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = editor(dir.path());
    act(&mut e, "timeline.select", json!({"node": "door"}));
    act(&mut e, "timeline.seek", json!({"time": 2}));
    let light = |e: &Editor| e.posed()["lamp"]["Light.intensity"].as_f64().unwrap();
    assert_eq!(light(&e), 1.0);
    act(
        &mut e,
        "timeline.key",
        json!({"track": "lamp:Light.intensity", "value": 9}),
    );
    assert_eq!(light(&e), 9.0);
    act(&mut e, "undo", json!({}));
    assert_eq!(light(&e), 1.0);
    // It plays with the preview of any node, too.
    act(&mut e, "timeline.show", json!({"on": false}));
    act(&mut e, "animation.preview", json!({"node": "door"}));
    assert!(e.posed().contains_key("door"));
}

struct Hand {
    bench: Workbench,
    editor: Editor,
    modifiers: Modifiers,
}

impl Hand {
    fn new(root: &Path) -> Self {
        let mut hand = Self {
            bench: Workbench::default(),
            editor: editor(root),
            modifiers: Modifiers::default(),
        };
        hand.frame(UiInput::default());
        hand
    }

    fn frame(&mut self, input: UiInput) {
        let screen = Rect::new(0.0, 0.0, 1600.0, 1300.0);
        let input = input.with_modifiers(self.modifiers);
        let measure = &MonospaceMeasure;
        let out = (self.bench).update(&mut self.editor, &input, screen, 1.0, measure, 0.05);
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
        }
    }

    #[track_caller]
    fn at(&self, part: &str) -> Vec2 {
        let r = self.bench.part(part);
        let r = r.unwrap_or_else(|| panic!("{part} is not on screen"));
        Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    fn pointer(&mut self, at: Vec2, down: bool, pressed: bool, released: bool) {
        let input = UiInput {
            pointer: Some(at),
            ..UiInput::default()
        };
        let state = ButtonState {
            down,
            pressed,
            released,
        };
        self.frame(input.with_button(PointerButton::Primary, state));
    }

    fn drag(&mut self, from: Vec2, to: Vec2) {
        self.pointer(from, false, false, false);
        self.pointer(from, true, true, false);
        for part in [0.3, 0.7, 1.0] {
            let at = |a: f32, b: f32| a + (b - a) * part;
            self.pointer(
                Vec2::new(at(from.x, to.x), at(from.y, to.y)),
                true,
                false,
                false,
            );
        }
        self.pointer(to, false, false, true);
        self.wait();
    }

    fn click(&mut self, at: Vec2) {
        self.drag(at, at);
    }

    /// Lets the time for a double-click pass.
    fn wait(&mut self) {
        for _ in 0..12 {
            self.frame(UiInput::default());
        }
    }

    fn state(&self) -> &Value {
        &self.editor.state().tools["timeline"]
    }
}

#[test]
fn keys_are_moved_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Hand::new(dir.path());
    act(&mut p.editor, "select", json!({"ids": ["door"]}));
    p.frame(UiInput::default());
    // The inspector opens the clips in the panel.
    let edit = p.at("button:Edit clips");
    p.click(edit);
    let (first, last) = (
        p.at("key:Transform.translation@0"),
        p.at("key:Transform.translation@2"),
    );
    let second = (last.x - first.x) / 2.0;
    let ruler = p.bench.part("timeline").unwrap();
    // The playhead goes along, with one line in the log.
    let lines = p.editor.log().len();
    let time = |t: f32| Vec2::new(first.x + second * t, ruler.y + 4.0);
    p.drag(time(0.2), time(1.0));
    assert_eq!(p.state()["time"], 1.0);
    assert_eq!(p.editor.log().len(), lines + 1);
    assert!(near(
        &p.editor.posed()["door"]["Transform.translation"][1],
        2.0
    ));
    // A box around both keys at the end, and both go along.
    let lamp = p.at("key:lamp:Light.intensity@2");
    p.drag(
        Vec2::new(last.x - 20.0, last.y - 8.0),
        Vec2::new(lamp.x + 8.0, lamp.y + 8.0),
    );
    assert_eq!(p.state()["keys"].as_array().unwrap().len(), 2);
    p.drag(last, Vec2::new(last.x - second * 0.5, last.y));
    for track in ["Transform.translation", "lamp:Light.intensity"] {
        assert_eq!(keys(&p.editor, track).last().unwrap().0, 1.5, "{track}");
    }
    act(&mut p.editor, "undo", json!({}));
    p.frame(UiInput::default());
    assert_eq!(keys(&p.editor, "Transform.translation")[1].0, 2.0);
    // A click selects one, and with Shift another as well.
    let half = p.at("key:lamp:Light.intensity@0.5");
    p.click(half);
    assert_eq!(p.state()["keys"], json!([["lamp:Light.intensity", 0.5]]));
    p.modifiers.shift = true;
    let last = p.at("key:lamp:Light.intensity@2");
    p.click(last);
    p.modifiers.shift = false;
    assert_eq!(p.state()["keys"].as_array().unwrap().len(), 2);
    // A double-click where there is none adds one.
    let free = Vec2::new(first.x + second, first.y);
    p.pointer(free, false, false, false);
    for _ in 0..2 {
        p.pointer(free, true, true, false);
        p.pointer(free, false, false, true);
    }
    p.wait();
    assert_eq!(keys(&p.editor, "Transform.translation").len(), 3);
    // The marker.
    let marker = p.at("marker:creak@0.5");
    p.drag(marker, Vec2::new(marker.x + second * 0.5, marker.y));
    assert_eq!(set(&p.editor).get("open").unwrap().markers()[0].time, 1.0);
}
