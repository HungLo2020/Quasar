//! Finding, framing and placing things in the viewport by hand, and the
//! same by action.
use quasar_editor::view::{self, ViewCamera};
use quasar_editor::workbench::{FlyKeys, Workbench};
use quasar_editor::xform::{self, Xform};
use quasar_editor::{ActionRequest, Editor, OpenSchema};
use quasar_scene::{Node, Scene};
use quasar_ui::{ButtonState, Modifiers, MonospaceMeasure, PointerButton, Rect, UiInput, Vec2};
use serde_json::{Value, json};
use std::sync::Arc;

struct Hand {
    bench: Workbench,
    editor: Editor,
    keys: FlyKeys,
    modifiers: Modifiers,
}

fn scene(nodes: &[(&str, Option<&str>, Value)]) -> Scene {
    let mut scene = Scene::new("level");
    for (id, parent, components) in nodes {
        let components = components.as_object().unwrap().clone();
        scene.nodes.push(Node {
            id: (*id).into(),
            parent: parent.map(str::to_owned),
            components: components.into_iter().collect(),
            ..Node::default()
        });
    }
    scene
}

fn at(x: f32, y: f32, z: f32) -> Value {
    json!({"translation": [x, y, z]})
}

impl Hand {
    fn new(nodes: &[(&str, Option<&str>, Value)]) -> Self {
        let editor = Editor::new(scene(nodes), Arc::new(OpenSchema), ".").unwrap();
        let mut hand = Self {
            bench: Workbench::default(),
            editor,
            keys: FlyKeys::default(),
            modifiers: Modifiers::default(),
        };
        hand.frame(UiInput::default());
        // As if the game drew the scene.
        hand.bench.set_drawn(true);
        hand
    }

    fn frame(&mut self, input: UiInput) {
        self.bench.set_fly_keys(self.keys);
        let screen = Rect::new(0.0, 0.0, 1600.0, 960.0);
        let input = input.with_modifiers(self.modifiers);
        let out = self.bench.update(
            &mut self.editor,
            &input,
            screen,
            1.0,
            &MonospaceMeasure,
            0.05,
        );
        for (request, result) in out.performed {
            assert!(result.is_ok(), "{request:?} refused: {result:?}");
        }
    }

    fn pointer(&mut self, at: Vec2, button: PointerButton, state: (bool, bool, bool)) {
        let (down, pressed, released) = state;
        let state = ButtonState {
            down,
            pressed,
            released,
        };
        let input = UiInput {
            pointer: Some(at),
            ..UiInput::default()
        };
        self.frame(input.with_button(button, state));
    }

    fn drag(&mut self, path: &[Vec2], button: PointerButton) {
        self.pointer(path[0], button, (false, false, false));
        self.pointer(path[0], button, (true, true, false));
        for at in path {
            self.pointer(*at, button, (true, false, false));
        }
        let end = path[path.len() - 1];
        self.pointer(end, button, (false, false, true));
    }

    fn click(&mut self, at: Vec2) {
        self.drag(&[at], PointerButton::Primary);
    }

    fn view(&self) -> ViewCamera {
        self.bench.view(&self.editor).unwrap()
    }

    fn on_screen(&self, p: [f32; 3]) -> Vec2 {
        let [x, y] = self.view().project(p).unwrap();
        Vec2::new(x, y)
    }

    fn act(&mut self, name: &str, args: Value) {
        let request = ActionRequest::new(name, args);
        self.editor.perform(request).unwrap();
    }

    fn selected(&self) -> Vec<&str> {
        let selection = self.editor.state().selection.iter();
        selection.map(String::as_str).collect()
    }

    fn world(&self, id: &str) -> Xform {
        xform::world_transforms(self.editor.scene())[id]
    }
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    xform::length(xform::sub(a, b)) < 0.01
}

#[test]
fn a_click_selects_the_thing_that_is_there() {
    let mut hand = Hand::new(&[
        (
            "floor",
            None,
            json!({"Transform": {"scale": [20, 1, 20]}, "Mesh": {"shape": "plane"}}),
        ),
        (
            "crate",
            None,
            json!({"Transform": at(0.0, 1.0, 0.0), "Mesh": {}}),
        ),
        (
            "lamp",
            None,
            json!({"Transform": at(3.0, 2.0, 0.0), "Light": {"kind": "point"}}),
        ),
    ]);
    // Near a corner of its top, far from its middle.
    let corner = hand.on_screen([0.4, 1.5, 0.4]);
    hand.click(corner);
    assert_eq!(hand.selected(), ["crate"]);
    // A light has no shape, but an icon.
    hand.click(hand.on_screen([3.0, 2.0, 0.0]));
    assert_eq!(hand.selected(), ["lamp"]);
    // Shift adds, and what is behind the crate stays behind it.
    hand.modifiers.shift = true;
    hand.click(corner);
    hand.modifiers.shift = false;
    assert_eq!(hand.selected(), ["lamp", "crate"]);
    let spot = hand.on_screen([-4.0, 0.0, 2.0]);
    hand.click(spot);
    assert_eq!(hand.selected(), ["floor"]);
    // Clicks go through a locked thing, here to nothing.
    hand.act("node.lock", json!({"ids": ["floor"], "locked": true}));
    hand.click(spot);
    assert!(hand.selected().is_empty());
}

#[test]
fn a_rectangle_selects_what_is_in_it() {
    let mut hand = Hand::new(&[
        (
            "one",
            None,
            json!({"Transform": at(-1.0, 0.0, 0.0), "Mesh": {}}),
        ),
        (
            "two",
            None,
            json!({"Transform": at(1.0, 0.0, 0.0), "Mesh": {}}),
        ),
        (
            "far",
            None,
            json!({"Transform": at(6.0, 0.0, -6.0), "Mesh": {}}),
        ),
    ]);
    let (a, b) = (
        hand.on_screen([-1.0, 0.0, 0.0]),
        hand.on_screen([1.0, 0.0, 0.0]),
    );
    let from = Vec2::new(a.x.min(b.x) - 90.0, a.y.min(b.y) - 110.0);
    let to = Vec2::new(a.x.max(b.x) + 60.0, a.y.max(b.y) + 90.0);
    hand.drag(&[from, to], PointerButton::Primary);
    assert_eq!(hand.selected(), ["one", "two"]);
}

#[test]
fn the_right_button_looks_around_and_keys_fly() {
    let mut hand = Hand::new(&[("crate", None, json!({"Transform": {}, "Mesh": {}}))]);
    let before = hand.editor.state().camera;
    let middle = hand.on_screen(before.target);
    let to = Vec2::new(middle.x + 100.0, middle.y);
    hand.drag(&[middle, to], PointerButton::Secondary);
    let looked = hand.editor.state().camera;
    // Looked to the right, from the same place.
    assert!(near(looked.eye(), before.eye()));
    assert!((before.yaw - looked.yaw - 0.4).abs() < 1e-3, "{looked:?}");
    // Forward, while the button is down; W is no shortcut then.
    hand.pointer(middle, PointerButton::Secondary, (true, true, false));
    assert!(hand.bench.flying());
    let mode = hand.editor.state().gizmo.mode;
    hand.bench.shortcut(&mut hand.editor, "e");
    assert_eq!(hand.editor.state().gizmo.mode, mode);
    hand.keys.forward = 1.0;
    for _ in 0..10 {
        hand.pointer(middle, PointerButton::Secondary, (true, false, false));
    }
    hand.keys = FlyKeys::default();
    hand.pointer(middle, PointerButton::Secondary, (false, false, true));
    let flown = hand.editor.state().camera;
    let way = xform::sub(flown.eye(), looked.eye());
    assert!((xform::length(way) - 2.5).abs() < 0.01, "{way:?}");
    assert!(xform::dot(xform::normalize(way), hand.view().forward) > 0.999);
    // The middle button goes around, as Alt and the left one do.
    for (button, alt) in [
        (PointerButton::Middle, false),
        (PointerButton::Primary, true),
    ] {
        let before = hand.editor.state().camera;
        hand.modifiers.alt = alt;
        hand.drag(&[middle, to], button);
        let after = hand.editor.state().camera;
        assert_eq!(after.target, before.target);
        assert!(!near(after.eye(), before.eye()));
    }
}

#[test]
fn focus_and_sides_frame_what_is_selected() {
    let mut hand = Hand::new(&[
        (
            "tower",
            None,
            json!({"Transform": {"translation": [30, 10, 0], "scale": [2, 20, 2]}, "Mesh": {}}),
        ),
        ("folder", None, json!({"Transform": {}})),
        (
            "coin",
            Some("folder"),
            json!({"Transform": {"translation": [0, 0, 5], "scale": [0.1, 0.1, 0.1]}, "Mesh": {}}),
        ),
    ]);
    let whole = |hand: &Hand, low: [f32; 3], high: [f32; 3]| {
        let (view, r) = (hand.view(), hand.view().rect);
        [low, high].iter().all(|p| {
            let s = view.project(*p).unwrap();
            r.contains(Vec2::new(s[0], s[1]))
        })
    };
    hand.act("camera.focus", json!({"ids": ["tower"]}));
    assert_eq!(hand.editor.state().camera.target, [30.0, 10.0, 0.0]);
    assert!(whole(&hand, [29.0, 0.0, -1.0], [31.0, 20.0, 1.0]));
    // A small thing is seen from near, also by what holds it.
    hand.act("camera.focus", json!({"ids": ["folder"]}));
    let camera = hand.editor.state().camera;
    assert_eq!(camera.target, [0.0, 0.0, 5.0]);
    assert!(camera.distance < 0.5, "{camera:?}");
    hand.act("camera.side", json!({"side": "right"}));
    let eye = hand.editor.state().camera.eye();
    assert!(eye[0] > 0.1 && eye[1].abs() < 1e-3 && (eye[2] - 5.0).abs() < 1e-3);
    hand.act("camera.side", json!({"side": "top"}));
    assert!(hand.view().forward[1] < -0.99);
}

#[test]
fn a_camera_and_the_view_take_each_others_place() {
    let turned = xform::quat_from_euler_degrees([0.0, 90.0, 0.0]);
    let mut hand = Hand::new(&[
        (
            "rig",
            None,
            json!({"Transform": {"translation": [5, 0, 0], "rotation": turned}}),
        ),
        ("eye", Some("rig"), json!({"Transform": {}, "Camera": {}})),
    ]);
    hand.act(
        "camera.set",
        json!({"camera": {"mode": "three_d", "target": [1, 2, 3], "yaw": 1.0, "pitch": 0.7}}),
    );
    let (eye, forward) = (hand.editor.state().camera.eye(), hand.view().forward);
    hand.act("node.to_camera", json!({"ids": ["eye"]}));
    let there = hand.world("eye");
    assert!(near(there.translation, eye), "{there:?}");
    assert!(near(
        xform::quat_rotate(there.rotation, [0.0, 0.0, -1.0]),
        forward
    ));
    // Upright.
    assert!(xform::quat_rotate(there.rotation, [1.0, 0.0, 0.0])[1].abs() < 1e-3);
    // And back again from somewhere else.
    hand.act("camera.orbit", json!({"yaw": 2.0, "pitch": -0.3}));
    hand.act("camera.to_node", json!({"id": "eye"}));
    assert!(near(hand.editor.state().camera.eye(), eye));
    assert!(near(hand.view().forward, forward));
}

#[test]
fn things_drop_onto_what_is_below_them() {
    let mut hand = Hand::new(&[
        (
            "table",
            None,
            json!({"Transform": {"translation": [0, 0.5, 0], "scale": [4, 1, 4]}, "Mesh": {}}),
        ),
        (
            "cup",
            None,
            json!({"Transform": at(1.0, 7.0, 1.0), "Mesh": {"shape": "cylinder"}}),
        ),
        (
            "handle",
            Some("cup"),
            json!({"Transform": at(0.6, -0.1, 0.0), "Mesh": {"shape": "sphere"}}),
        ),
        (
            "ball",
            None,
            json!({"Transform": at(9.0, -3.0, 0.0), "Mesh": {"shape": "sphere"}}),
        ),
    ]);
    hand.act("node.drop", json!({"ids": ["cup", "ball"]}));
    // The handle hangs lower than the cup.
    let cup = hand.world("cup").translation;
    assert!(near(cup, [1.0, 1.6, 1.0]), "{cup:?}");
    assert!(near(hand.world("ball").translation, [9.0, 0.5, 0.0]));
    // Something stuck in the table comes out of it.
    hand.act(
        "transform.translate",
        json!({"ids": ["cup"], "delta": [0, -0.4, 0]}),
    );
    hand.act("node.drop", json!({"ids": ["cup"]}));
    assert!(near(hand.world("cup").translation, [1.0, 1.6, 1.0]));
}

#[test]
fn a_drag_shows_what_it_will_do() {
    let turned = xform::quat_from_euler_degrees([0.0, 90.0, 0.0]);
    let hand = Hand::new(&[
        (
            "arm",
            None,
            json!({"Transform": {"translation": [1, 0, 0], "rotation": turned, "scale": [2, 2, 2]}}),
        ),
        ("hand", Some("arm"), json!({"Transform": at(1.0, 0.0, 0.0)})),
        (
            "ring",
            Some("hand"),
            json!({"Transform": at(0.0, 0.0, 1.0)}),
        ),
    ]);
    for (name, args) in [
        (
            "transform.translate",
            json!({"ids": ["hand"], "delta": [1, 2, 3]}),
        ),
        (
            "transform.rotate",
            json!({"ids": ["hand", "ring"], "axis": [1, 0, 0], "degrees": 30}),
        ),
        (
            "transform.scale",
            json!({"ids": ["arm"], "factor": [2, 2, 2]}),
        ),
    ] {
        let scene = hand.editor.scene();
        let request = ActionRequest::new(name, args);
        let action = request.builtin().unwrap().unwrap();
        let shown = view::preview(
            scene,
            &Default::default(),
            &xform::world_transforms(scene),
            &action,
        );
        let mut after = Editor::new(scene.clone(), Arc::new(OpenSchema), ".").unwrap();
        after.perform(request).unwrap();
        for (id, x) in xform::world_transforms(after.scene()) {
            let s = shown[&id];
            assert!(
                near(x.translation, s.translation),
                "{name} {id}: {x:?} {s:?}"
            );
            assert!(near(x.scale, s.scale), "{name} {id}: {x:?} {s:?}");
            let way = |x: &Xform| xform::quat_rotate(x.rotation, [0.0, 0.6, 0.8]);
            assert!(near(way(&x), way(&s)), "{name} {id}: {x:?} {s:?}");
        }
    }
    // An axis is one of the world, however the parent is turned.
    let mut hand = hand;
    let before = hand.world("hand");
    hand.act(
        "transform.rotate",
        json!({"ids": ["hand"], "axis": [1, 0, 0], "degrees": 90}),
    );
    let after = hand.world("hand");
    let expected = xform::quat_mul(
        xform::quat_axis_angle([1.0, 0.0, 0.0], std::f32::consts::FRAC_PI_2),
        before.rotation,
    );
    let way = |q| xform::quat_rotate(q, [0.0, 0.6, 0.8]);
    assert!(near(way(after.rotation), way(expected)));
}
