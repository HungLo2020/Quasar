//! Which key presses give a command.
#![cfg(feature = "input")]
use quasar_input::{InputState, Key, KeyLayout, KeyState, Shortcut};
use quasar_ui::menu::{Menu, MenuItem};
use quasar_ui::*;

const VIEW: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);

/// One frame in which `keys` go down one after the other.
fn press(ui: &mut Ui, keys: &[(Key, &str)]) -> (quasar_input::FrameInput, UiFrame) {
    let mut state = InputState::default();
    for (key, text) in keys {
        let text = (!text.is_empty()).then_some(*text);
        state.key_event(Some(*key), KeyState::Pressed, text);
    }
    frame(ui, &state)
}

fn frame(ui: &mut Ui, state: &InputState) -> (quasar_input::FrameInput, UiFrame) {
    let input = state.frame(0);
    let given = from_frame_input(&input, &UiBindings::default());
    let frame = ui.update(&given, VIEW, 1.0, Edges::ZERO, &MonospaceMeasure, 0.1);
    (input, frame)
}

fn empty() -> Ui {
    Ui::new(Theme::modern())
}

fn with_field(modal: bool) -> Ui {
    let mut ui = empty();
    let field = Widget::TextInput {
        text: "note".into(),
        placeholder: UiText::literal(""),
        cursor: 4,
        anchor: 0,
        max_len: 100,
        password: false,
        action: None,
    };
    let item = LayoutItem::size(Length::fixed(200.0), Length::fixed(30.0));

    let root = ui.add_root(field, item, Layer::Normal, modal);
    if modal {
        ui.set_modal(Some(root));
    }
    ui.focus(Some(root));
    ui
}

fn commands() -> Commands {
    Commands::new([
        Command::new("save").key("Ctrl+S"),
        Command::new("save-as").key("Ctrl+Shift+S"),
        Command::new("copy").key("Ctrl+C"),
        Command::new("undo").key("Ctrl+Z"),
        Command::new("mark").key("M"),
        Command::new("run").key("F5").in_dialogs(),
        Command::new("ok").key("Enter"),
    ])
}

const CTRL: (Key, &str) = (Key::ControlLeft, "");
const SHIFT: (Key, &str) = (Key::ShiftLeft, "");

fn given(ui: &mut Ui, keys: &[(Key, &str)]) -> Vec<String> {
    let (input, frame) = press(ui, keys);
    commands().pressed(&input, &frame, &[])
}

#[test]
fn a_press_gives_the_one_command_with_exactly_its_keys() {
    let ui = &mut empty();
    let s = (Key::KeyS, "s");
    assert_eq!(given(ui, &[CTRL, s]), ["save"]);
    assert_eq!(given(ui, &[CTRL, SHIFT, s]), ["save-as"]);
    assert_eq!(given(ui, &[(Key::SuperLeft, ""), s]), ["save"], "Cmd");
    assert!(given(ui, &[(Key::AltLeft, ""), CTRL, s]).is_empty());
    assert!(given(ui, &[s]).is_empty());
    assert_eq!(given(ui, &[(Key::KeyM, "m")]), ["mark"]);
    // Two presses in one slow frame are two commands.
    assert_eq!(given(ui, &[CTRL, s, (Key::KeyZ, "z")]), ["save", "undo"]);
}

#[test]
fn a_text_field_keeps_what_it_types_and_edits_with() {
    let ui = &mut with_field(false);
    for keys in [
        &[(Key::KeyM, "m")][..],
        &[CTRL, (Key::KeyC, "c")],
        &[CTRL, (Key::KeyZ, "z")],
        &[(Key::Enter, "\r")],
    ] {
        assert!(given(ui, keys).is_empty(), "{keys:?}");
    }
    assert_eq!(given(ui, &[CTRL, (Key::KeyS, "s")]), ["save"]);
    assert_eq!(given(ui, &[(Key::F5, "")]), ["run"]);
    ui.focus(None);
    assert_eq!(given(ui, &[CTRL, (Key::KeyZ, "z")]), ["undo"]);
}

#[test]
fn a_dialog_lets_only_its_own_commands_through() {
    let ui = &mut with_field(true);
    assert!(given(ui, &[CTRL, (Key::KeyS, "s")]).is_empty());
    assert_eq!(given(ui, &[(Key::F5, "")]), ["run"]);
}

#[test]
fn nothing_happens_while_a_word_is_composed_or_a_key_is_chosen() {
    let mut state = InputState::default();
    state.key_event(Some(Key::F5), KeyState::Pressed, None);
    state.set_preedit("か", 1);
    let (input, frame_) = frame(&mut with_field(false), &state);
    assert!(commands().pressed(&input, &frame_, &[]).is_empty());

    let (input, _) = press(&mut empty(), &[(Key::F5, "")]);
    let capturing = UiFrame {
        capturing: true,
        ..UiFrame::default()
    };
    assert!(commands().pressed(&input, &capturing, &[]).is_empty());
}

#[test]
fn a_held_key_repeats_only_commands_that_ask_for_it() {
    let ui = &mut empty();
    let list = Commands::new([
        Command::new("next").key("F3").repeats(),
        Command::new("run").key("F5"),
    ]);
    for (key, wanted) in [(Key::F3, vec!["next"; 3]), (Key::F5, vec!["run"])] {
        let mut state = InputState::default();
        state.key_event(Some(key), KeyState::Pressed, None);
        state.key_event(Some(key), KeyState::Repeat, None);
        state.key_event(Some(key), KeyState::Repeat, None);
        let (input, frame) = frame(ui, &state);
        assert_eq!(list.pressed(&input, &frame, &[]), wanted);
    }
}

#[test]
fn the_innermost_active_place_goes_first() {
    let mut list = Commands::new([
        Command::new("delete").key("Delete"),
        Command::new("delete-note").key("Delete").only_in("notes"),
        Command::new("delete-tag").key("Delete").only_in("tags"),
    ]);
    let (input, frame) = press(&mut empty(), &[(Key::Delete, "")]);
    let given = |list: &Commands, places: &[&str]| list.pressed(&input, &frame, places);
    assert_eq!(given(&list, &[]), ["delete"]);
    assert_eq!(given(&list, &["notes"]), ["delete-note"]);
    assert_eq!(given(&list, &["tags", "notes"]), ["delete-tag"]);
    // A command that can't be used keeps its keys from the others.
    list.enable("delete-note", false);
    assert!(given(&list, &["notes"]).is_empty());
}

#[test]
fn windows_each_have_their_own_presses() {
    let list = commands();
    let (one, two) = (&mut empty(), &mut empty());
    let (first, first_frame) = press(one, &[CTRL, (Key::KeyS, "s")]);
    let (second, second_frame) = press(two, &[]);
    assert_eq!(list.pressed(&first, &first_frame, &[]), ["save"]);
    assert!(list.pressed(&second, &second_frame, &[]).is_empty());
}

#[test]
fn menus_show_the_keys_that_work_and_what_can_be_used() {
    let mut list = commands();
    list.enable("save", false);
    let own = MenuItem::new("Print", "print").shortcut("Ctrl+P");
    let mut menus = [Menu::new("File", vec![MenuItem::new("Save", "save"), own])];
    list.fill(&mut menus, &KeyLayout::new());
    let [save, print] = &menus[0].items[..] else {
        unreachable!()
    };
    let shown = Shortcut::ctrl(Key::KeyS).label(&KeyLayout::new());
    assert_eq!(save.shortcut.as_deref(), Some(&*shown));
    assert!(!save.enabled);
    // Not a command here: it stays as the program made it.
    assert_eq!(print.shortcut.as_deref(), Some("Ctrl+P"));
    assert!(print.enabled);
}

#[test]
fn chosen_keys_go_to_a_file_and_back() {
    let mut list = commands();
    list.get_mut("save").unwrap().shortcuts = vec!["F2".parse().unwrap()];
    list.get_mut("mark").unwrap().shortcuts.clear();
    let file = serde_json::to_string(&list.shortcuts()).unwrap();
    assert!(file.contains(r#""save":["F2"]"#), "{file}");
    let mut again = commands();
    again.set_shortcuts(&serde_json::from_str(&file).unwrap());
    assert_eq!(again, list);
    // A command added in a later version keeps its own keys, and one that is
    // gone does no harm.
    let old = serde_json::from_str(r#"{"gone": ["F9"], "save": ["F4"]}"#).unwrap();
    again.set_shortcuts(&old);
    assert_eq!(again.get("copy"), list.get("copy"));
    assert_eq!(
        again.get("save").unwrap().shortcuts,
        ["F4".parse().unwrap()]
    );
}

#[test]
fn keys_used_twice_in_one_place_are_conflicts() {
    let list = Commands::new([
        Command::new("a").key("F2"),
        Command::new("b").key("F3").key("F2"),
        Command::new("c").key("F2").only_in("notes"),
    ]);
    let conflicts = list.conflicts();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].commands, ["a", "b"]);
    assert!(commands().conflicts().is_empty());
}
