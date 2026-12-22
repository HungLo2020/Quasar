//! Playing the game inside the editor: it takes the keyboard and mouse like
//! in a window of its own, agents play it with `play.input`, and a game that
//! crashes or quits leaves the editor running.
use quasar_components::{ComponentsPlugin, Transform};
use quasar_ecs::prelude::*;
use quasar_editor::gui::play_commands;
use quasar_editor::play::{AppFactory, GamePlay};
use quasar_editor::workbench::Workbench;
use quasar_editor::{ActionRequest, Editor, OpenSchema, PlayMode, PlayView};
use quasar_input::{InputState, Key, MouseButton};
use quasar_runtime::prelude::*;
use quasar_scene::Scene;
use quasar_ui::{ButtonState, MonospaceMeasure, PointerButton, Rect, UiInput, Vec2};
use serde_json::{Value, json};
use std::sync::Arc;

/// D walks right (one unit a tick), Space jumps one up, K crashes, Escape
/// quits, C asks for the mouse, and mouse motion turns the node's X scale.
fn player(
    input: Res<Input>,
    size: Res<WindowSize>,
    mut exit: ResMut<AppExit>,
    mut window: ResMut<WindowRequests>,
    mut q: Query<&mut Transform>,
) {
    assert!(size.width > 0);
    for mut t in &mut q {
        if input.0.held(Key::KeyD) {
            t.translation.x += 1.0;
        }
        if input.0.pressed(Key::Space) {
            t.translation.y += 1.0;
        }
    }
    if input.0.pressed(Key::KeyC) {
        window.capture_cursor(true);
    }
    if input.0.pressed(Key::Escape) {
        exit.request(0);
    }
    assert!(!input.0.pressed(Key::KeyK), "the test game fell over");
}

fn look(motion: Res<DeviceEvents>, mut q: Query<&mut Transform>) {
    use quasar_window::winit::event::DeviceEvent;
    for event in &motion.0 {
        if let DeviceEvent::MouseMotion { delta } = event {
            for mut t in &mut q {
                t.scale.x += delta.0 as f32;
            }
        }
    }
}

fn editor() -> Editor {
    let make: AppFactory = Arc::new(|| {
        let mut app = App::new();
        app.add_plugins(ComponentsPlugin::default())
            .add_systems(FixedTick, player)
            .add_systems(Frame, look);
        app
    });
    let scene = Scene::from_text(
        &json!({"format": 1, "name": "level", "nodes": [
            {"id": "hero", "components": {"Transform": {}}}
        ]})
        .to_string(),
    )
    .unwrap();
    let mut editor = Editor::new(scene, Arc::new(OpenSchema), ".").unwrap();
    editor.set_play_host(Some(Box::new(GamePlay::new(make, "."))));
    editor
}

fn act(e: &mut Editor, action: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(action, args)).unwrap()
}

fn hero(e: &Editor) -> [f64; 2] {
    let t = e
        .live_scene()
        .expect("playing")
        .get("hero:Transform.translation")
        .unwrap()
        .clone();
    [t[0].as_f64().unwrap(), t[1].as_f64().unwrap()]
}

#[test]
fn an_agent_plays_the_game_with_actions() {
    let mut e = editor();
    let before = e.scene().to_text();
    act(&mut e, "play", json!({}));
    act(
        &mut e,
        "play.input",
        json!({"events": ["press D", "tap Space"]}),
    );
    for _ in 0..30 {
        e.advance(1.0 / 60.0).unwrap();
    }
    let ticks = e.state().play.tick as f64;
    assert!(ticks >= 9.0);
    assert_eq!(hero(&e), [ticks, 1.0]);

    // Exact play, tick by tick; the typed form takes a single line.
    act(&mut e, "pause", json!({}));
    let release = ActionRequest::parse_command("play.input events=\"release D\"").unwrap();
    e.perform(release).unwrap();
    act(&mut e, "step", json!({"ticks": 3}));
    assert_eq!(hero(&e), [ticks, 1.0]);

    act(&mut e, "stop", json!({}));
    assert_eq!(e.scene().to_text(), before);
    assert!(
        e.perform(ActionRequest::new(
            "play.input",
            json!({"events": ["tap D"]})
        ))
        .unwrap_err()
        .contains("not playing")
    );
    assert!(
        e.perform(ActionRequest::new(
            "play.input",
            json!({"events": ["jump"]})
        ))
        .unwrap_err()
        .contains("jump")
    );
}

#[test]
fn a_crashing_game_stops_play_and_nothing_else() {
    let mut e = editor();
    let before = e.scene().to_text();
    act(&mut e, "play", json!({}));
    act(&mut e, "play.input", json!({"events": ["tap K"]}));
    let error = (0..10)
        .find_map(|_| e.advance(1.0 / 30.0).err())
        .expect("the game crashed");
    assert!(error.contains("the test game fell over"), "{error}");
    assert_eq!(e.state().play.mode, PlayMode::Stopped);
    assert_eq!(e.play_error(), Some(error.as_str()));
    assert_eq!(e.state_json()["play_error"], json!(error));
    assert!(e.log().last().is_some_and(|l| !l.ok));
    assert!(e.live_scene().is_none());
    assert_eq!(e.scene().to_text(), before);
    // While stepping, too.
    act(&mut e, "play", json!({}));
    assert_eq!(e.play_error(), None);
    act(&mut e, "pause", json!({}));
    act(&mut e, "play.input", json!({"events": ["tap K"]}));
    let error = e
        .perform(ActionRequest::new("step", json!({})))
        .unwrap_err();
    assert!(error.contains("fell over"), "{error}");
    assert_eq!(e.state().play.mode, PlayMode::Stopped);
    // And it plays again.
    act(&mut e, "play", json!({}));
    e.advance(0.1).unwrap();
    // Quitting ends play as well.
    act(&mut e, "play.input", json!({"events": ["tap Escape"]}));
    let error = (0..10).find_map(|_| e.advance(1.0 / 30.0).err()).unwrap();
    assert_eq!(error, "the game quit");
    assert_eq!(e.state().play.mode, PlayMode::Stopped);
}

#[test]
fn a_game_that_cannot_start_is_refused() {
    let make: AppFactory = Arc::new(|| {
        let mut app = App::new();
        app.add_plugins(ComponentsPlugin::default())
            .add_systems(Startup, || panic!("no such level"));
        app
    });
    let mut e = editor();
    e.set_play_host(Some(Box::new(GamePlay::new(make, "."))));
    let error = e
        .perform(ActionRequest::new("play", json!({})))
        .unwrap_err();
    assert!(error.contains("no such level"), "{error}");
    assert_eq!(e.state().play.mode, PlayMode::Stopped);
}

#[test]
fn the_game_gets_mouse_look_and_asks_for_the_mouse() {
    let mut e = editor();
    act(&mut e, "play", json!({}));
    assert!(!e.play_host().unwrap().wants_mouse());
    act(
        &mut e,
        "play.input",
        json!({"events": ["tap C", "motion 2 0"]}),
    );
    e.advance(0.05).unwrap();
    assert!(e.play_host().unwrap().wants_mouse());
    let scale = e
        .live_scene()
        .unwrap()
        .get("hero:Transform.scale")
        .unwrap()
        .clone();
    assert_eq!(scale[0], json!(3.0));
}

struct Person {
    bench: Workbench,
    editor: Editor,
    screen: Rect,
}

impl Person {
    fn frame(&mut self, input: UiInput) {
        self.bench.update(
            &mut self.editor,
            &input,
            self.screen,
            1.0,
            &MonospaceMeasure,
            1.0 / 60.0,
        );
    }

    fn click(&mut self, part: &str) {
        let r = self
            .bench
            .part(part)
            .unwrap_or_else(|| panic!("no {part} on screen"));
        let at = UiInput {
            pointer: Some(Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0)),
            ..UiInput::default()
        };
        self.frame(at.clone());
        for (down, pressed, released) in [(true, true, false), (false, false, true)] {
            let button = ButtonState {
                down,
                pressed,
                released,
            };
            self.frame(at.clone().with_button(PointerButton::Primary, button));
        }
        self.frame(at);
    }
}

#[test]
fn the_keyboard_goes_to_the_game_until_a_click_elsewhere() {
    let mut p = Person {
        bench: Workbench::default(),
        editor: editor(),
        screen: Rect::new(0.0, 0.0, 1600.0, 960.0),
    };
    p.frame(UiInput::default());
    assert!(!p.bench.game_takes_input(&p.editor));
    p.click("button:Play");
    assert_eq!(p.editor.state().play.mode, PlayMode::Playing);
    assert!(p.bench.game_takes_input(&p.editor));
    // The workbench leaves the keys alone.
    assert!(p.bench.keys(&mut p.editor, &[]));

    p.click("tab:Scene");
    assert_eq!(p.editor.state().play.mode, PlayMode::Playing);
    // A click into the view plays on, and selects nothing.
    p.click("viewport");
    assert!(p.bench.game_takes_input(&p.editor));
    assert!(p.editor.state().selection.is_empty());

    // The scene view is the editor's: clicks pick nodes there.
    p.click("button:Scene view");
    assert_eq!(p.editor.state().play.view, PlayView::Scene);
    assert!(!p.bench.game_takes_input(&p.editor));
    p.click("button:Stop");
    assert_eq!(p.editor.state().play.mode, PlayMode::Stopped);
    assert_eq!(p.editor.state().play.view, PlayView::Scene);
}

#[test]
fn the_window_input_is_translated_to_the_viewport() {
    let view = Rect::new(300.0, 100.0, 800.0, 600.0);
    let lines = |state: &InputState| -> Vec<String> {
        play_commands(&state.frame(1), view)
            .into_iter()
            .map(String::from)
            .collect()
    };
    let mut state = InputState::default();
    state.cursor_moved(310.0, 120.0);
    state.mouse_button(MouseButton::Left, true);
    state.key_event(Some(Key::KeyA), quasar_input::KeyState::Pressed, Some("a"));
    state.key(Key::F8, true);
    state.scroll((0.0, 1.0), (0.0, 0.0));
    state.relative_motion = (3.0, 0.0);
    assert_eq!(
        lines(&state),
        [
            "cursor 10 20",
            "mousedown Left",
            "press KeyA",
            "text a",
            "scroll 0 1",
            "cursor 10 20",
            "motion 3 0"
        ]
    );
    // A drag may leave the view; a click outside is the editor's.
    state.consume_edges();
    state.cursor_moved(100.0, 120.0);
    assert_eq!(lines(&state), ["cursor -200 20"]);
    state.consume_edges();
    state.mouse_button(MouseButton::Left, false);
    assert_eq!(lines(&state), ["mouseup Left"]);
    state.consume_edges();
    state.mouse_button(MouseButton::Right, true);
    assert_eq!(lines(&state), Vec::<String>::new());
    state.consume_edges();
    state.mouse_button(MouseButton::Right, false);
    state.consume_edges();
    state.cursor_moved(90.0, 120.0);
    assert_eq!(lines(&state), ["cursorleave"]);
}

#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen {
    Menu,
    Playing,
    Paused,
}

fn game_with_states() -> Editor {
    let mut editor = editor();
    let make: AppFactory = Arc::new(|| {
        let mut app = App::new();
        app.add_plugins(ComponentsPlugin::default())
            .init_state(Screen::Menu)
            .pause_in(Screen::Paused)
            .add_systems(FixedTick, player.run_if(in_state(Screen::Playing)));
        app
    });
    editor.set_play_host(Some(Box::new(GamePlay::new(make, "."))));
    editor
}

#[test]
fn states_are_seen_and_changed_by_name() {
    let mut e = game_with_states();
    let ask = |e: &mut Editor, args: Value| e.perform(ActionRequest::new("play.state", args));
    assert!(ask(&mut e, json!({})).is_err());
    act(&mut e, "play", json!({}));
    let all = json!(["Menu", "Playing", "Paused"]);
    assert_eq!(
        e.state_json()["play_states"],
        json!([{"kind": "Screen", "now": ["Menu"], "all": all}])
    );
    let now = |v: Result<Value, String>| v.unwrap()[0]["now"].clone();
    assert_eq!(
        now(ask(&mut e, json!({"set": "Playing"}))),
        json!(["Playing"])
    );
    act(&mut e, "play.input", json!({"events": ["press D"]}));
    e.advance(0.2).unwrap();
    assert!(hero(&e)[0] > 0.0);
    // Also while the editor holds the game.
    act(&mut e, "pause", json!({}));
    let pushed = ask(&mut e, json!({"push": "Screen::Paused"}));
    assert_eq!(now(pushed), json!(["Playing", "Paused"]));
    assert_eq!(
        now(ask(&mut e, json!({"leave": "Paused"}))),
        json!(["Playing"])
    );
    let wrong = ask(&mut e, json!({"set": "Sleeping"})).unwrap_err();
    assert!(wrong.contains("Screen::Menu"), "{wrong}");
    assert!(ask(&mut e, json!({"set": "Menu", "leave": "Playing"})).is_err());
    act(&mut e, "stop", json!({}));
    assert!(e.play_states().is_empty());
}

#[test]
fn the_toolbar_has_a_menu_of_the_states() {
    let mut p = Person {
        bench: Workbench::default(),
        editor: game_with_states(),
        screen: Rect::new(0.0, 0.0, 1600.0, 960.0),
    };
    p.frame(UiInput::default());
    assert!(p.bench.part("button:State").is_none());
    p.click("button:Play");
    let choose = |p: &mut Person, item: &str| {
        p.click("button:State");
        let at = p.bench.menu_item_point(item).unwrap();
        let at = UiInput {
            pointer: Some(at),
            ..UiInput::default()
        };
        p.frame(at.clone());
        for (down, pressed, released) in [(true, true, false), (false, false, true)] {
            let button = ButtonState {
                down,
                pressed,
                released,
            };
            p.frame(at.clone().with_button(PointerButton::Primary, button));
        }
        p.frame(at);
        p.editor.play_states()[0].now.clone()
    };
    assert_eq!(choose(&mut p, "Playing"), ["Playing"]);
    assert_eq!(choose(&mut p, "On top: Paused"), ["Playing", "Paused"]);
    assert_eq!(choose(&mut p, "On top: Paused"), ["Playing"]);
    p.click("button:Stop");
    p.frame(UiInput::default());
    assert!(p.bench.part("button:State").is_none());
}
