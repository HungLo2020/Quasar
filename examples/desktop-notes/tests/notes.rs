//! The whole program without a window.
use desktop_notes::app::{App, Look, Settings};
use quasar_desktop::{Appearance, ColorScheme, Picker};
use quasar_input::{InputState, Key, KeyState};
use quasar_ui::{
    MonospaceMeasure, PaintCommand, Rect, UiBindings, UiInput, Vec2, from_frame_input,
};
use std::path::Path;

const SIZE: Rect = Rect::new(0.0, 0.0, 900.0, 600.0);

fn app(folder: &Path) -> App {
    App::new(folder, Settings::default()).unwrap()
}

fn frame(app: &mut App, input: UiInput) {
    app.update(&input, SIZE, 1.0, &MonospaceMeasure, 0.05);
}

/// Where a text is on screen, if it is there.
fn find(app: &App, wanted: &str) -> Option<Vec2> {
    let mut commands = app.ui().paint_list(&MonospaceMeasure).into_iter();
    commands.find_map(|command| match command {
        PaintCommand::Text { text, position, .. } if text == wanted => Some(position),
        _ => None,
    })
}

fn click(app: &mut App, wanted: &str) {
    let at = find(app, wanted).unwrap_or_else(|| panic!("no \"{wanted}\" on screen"));
    let pointer = Some(Vec2::new(at.x + 4.0, at.y + 4.0));
    for (primary_down, primary_pressed, primary_released) in [
        (false, false, false),
        (true, true, false),
        (false, false, true),
    ] {
        let input = UiInput {
            pointer,
            primary_down,
            primary_pressed,
            primary_released,
            ..UiInput::default()
        };
        frame(app, input);
    }
}

fn write(app: &mut App, text: &str) {
    let input = UiInput {
        text: text.into(),
        ..UiInput::default()
    };
    frame(app, input);
}

#[test]
fn a_person_writes_and_saves_a_note() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = app(folder.path());
    frame(&mut app, UiInput::default());
    click(&mut app, "Shopping list");
    assert_eq!(app.notes.list[0].title(), "Shopping");
    // The new note has the keyboard, with the caret at its end.
    write(&mut app, "m");
    write(&mut app, "ilk");
    assert!(app.notes.list[0].text.ends_with("- milk"));
    assert!(find(&app, "1 note is not saved").is_some());
    click(&mut app, "File");
    click(&mut app, "Save all");
    assert!(find(&app, "Saved 1 note").is_some());
    // Typing goes on after the menu closed.
    write(&mut app, "!");
    assert!(app.notes.list[0].text.ends_with("milk!"));
    assert!(app.act("save"));

    let again = self::app(folder.path());
    assert_eq!(again.notes.list.len(), 1);
    assert!(again.notes.list[0].text.ends_with("milk!"));
}

#[test]
fn files_come_and_go_through_the_picker() {
    let folder = tempfile::tempdir().unwrap();
    let there = folder.path().join("letter.txt");
    let copy = folder.path().join("copy.txt");
    std::fs::write(&there, "Dear reader").unwrap();
    let mut app = app(&folder.path().join("notes"));
    app.picker = Picker::scripted([
        vec![there.clone()],
        vec![copy.clone()],
        vec![],
        vec![folder.path().join("missing.txt")],
    ]);
    frame(&mut app, UiInput::default());
    click(&mut app, "Open");
    frame(&mut app, UiInput::default());
    assert!(find(&app, "Opened letter.txt").is_some());
    assert!(find(&app, "Dear reader").is_some());
    for (command, status) in [
        ("export", "Saved a copy as copy.txt"),
        ("open", ""),
        ("open", "missing.txt: "),
    ] {
        assert!(app.act(command));
        frame(&mut app, UiInput::default());
        assert!(app.status.starts_with(status), "{}", app.status);
    }
    assert_eq!(std::fs::read_to_string(copy).unwrap(), "Dear reader");
    assert_eq!(app.notes.list.len(), 1);
}

#[test]
fn the_look_follows_the_desktop_unless_chosen() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = app(folder.path());
    let dark = app.theme();
    app.set_appearance(Appearance {
        scheme: Some(ColorScheme::Light),
        accent: Some([200, 0, 80]),
        ..Appearance::default()
    });
    let light = app.theme();
    assert_ne!(dark.background, light.background);
    assert_eq!((light.accent.r, light.accent.b), (200, 80));
    assert!(app.act("look dark"));
    assert_eq!(app.theme().background, dark.background);
    assert_eq!(app.settings.look, Look::Dark);
    assert!(app.act("look desktop"));
    frame(&mut app, UiInput::default());
    assert_eq!(app.ui().theme().background, light.background);
}

#[test]
fn an_untouched_window_has_nothing_to_draw() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = app(folder.path());
    frame(&mut app, UiInput::default());
    let first = app.ui().paint_list(&MonospaceMeasure);
    // The start page has no caret, so nothing is due.
    for _ in 0..3 {
        frame(&mut app, UiInput::default());
    }
    assert_eq!(app.ui().next_change(), None);
    assert_eq!(app.ui().paint_list(&MonospaceMeasure), first);
    // An open note only blinks.
    app.act("new");
    for _ in 0..20 {
        frame(&mut app, UiInput::default());
    }
    let next = app.ui().next_change().unwrap();
    assert!(next > 0.0 && next <= 0.5, "{next}");
}

#[test]
fn unknown_commands_say_so() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = app(folder.path());
    for command in ["", "fly", "select 9", "look pink", "write x"] {
        assert!(!app.act(command), "{command}");
    }
}

#[test]
fn dropped_files_become_notes() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("list of things.md");
    std::fs::write(&file, "Things\n").unwrap();
    let mut app = app(&folder.path().join("notes"));
    app.hover_files(2);
    frame(&mut app, UiInput::default());
    assert!(find(&app, "Let go to open 2 files as notes").is_some());
    app.hover_files(0);
    app.import(&[file.clone(), folder.path().join("missing.txt")]);
    assert!(app.status.starts_with("missing.txt: "), "{}", app.status);
    assert_eq!(app.notes.list.len(), 1);
    assert_eq!(app.notes.list[0].title(), "Things");
    assert!(app.act(&format!("import {}", file.display())));
    assert_eq!(app.status, "Opened list of things.md");
    assert_eq!(app.notes.list.len(), 2);
}

/// Presses `keys`, the last one with the others held, as the window does it.
fn press(app: &mut App, keys: &[(Key, &str)]) {
    let mut state = InputState::default();
    for (key, text) in keys {
        let text = (!text.is_empty()).then_some(*text);
        state.key_event(Some(*key), KeyState::Pressed, text);
    }
    let keyboard = state.frame(0);
    let input = from_frame_input(&keyboard, &UiBindings::default());
    let frame = app.update(&input, SIZE, 1.0, &MonospaceMeasure, 0.05);
    for command in app.keys().pressed(&keyboard, &frame, &[]) {
        app.act(&command);
    }
    app.refresh(SIZE, 1.0, &MonospaceMeasure);
}

const CTRL: (Key, &str) = (Key::ControlLeft, "");

#[test]
fn keys_and_the_menu_do_the_same() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = app(folder.path());
    frame(&mut app, UiInput::default());
    press(&mut app, &[CTRL, (Key::KeyN, "n")]);
    assert_eq!(app.notes.list.len(), 1);
    write(&mut app, "tea");
    // With and without the menu, and the field takes Ctrl+Z only once.
    click(&mut app, "Edit");
    assert!(find(&app, "Ctrl+Z").is_some());
    click(&mut app, "Undo");
    assert_eq!(app.notes.list[0].text, "");
    press(&mut app, &[CTRL, (Key::KeyY, "y")]);
    assert_eq!(app.notes.list[0].text, "tea");
    write(&mut app, " and");
    write(&mut app, " cake");
    press(&mut app, &[CTRL, (Key::KeyZ, "z")]);
    let text = &app.notes.list[0].text;
    assert!(text.starts_with("tea") && !text.ends_with("cake"), "{text}");
    press(&mut app, &[CTRL, (Key::KeyS, "s")]);
    assert_eq!(app.status, "Saved 1 note");
    // Behind an open menu the keys do nothing.
    click(&mut app, "File");
    press(&mut app, &[CTRL, (Key::KeyN, "n")]);
    assert_eq!(app.notes.list.len(), 1);
}

/// One frame of a note's own window. Returns whether it closes.
fn apart(app: &mut App, input: UiInput) -> bool {
    let theme = app.theme();
    let window = &mut app.apart[0];
    let room = Rect::new(0.0, 0.0, 520.0, 420.0);
    window.update(&input, (&theme, 15.0), room, 1.0, &MonospaceMeasure, 0.05);
    let note = window.note;
    app.answer_window(note)
}

fn press_apart(app: &mut App, key: &str) -> bool {
    let ui = app.apart[0].ui_mut();
    let button = ui.node_with_key(key).unwrap_or_else(|| panic!("no {key}"));
    ui.focus(Some(button));
    let input = UiInput {
        activate: true,
        ..UiInput::default()
    };
    apart(app, input)
}

#[test]
fn a_note_in_its_own_window_asks_before_its_text_is_lost() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = app(folder.path());
    app.act("new");
    app.act("write Tea");
    app.act("save");
    let typed = |text: &str| UiInput {
        text: text.into(),
        ..UiInput::default()
    };
    let on_disk = || std::fs::read_to_string(folder.path().join("note-001.txt")).unwrap();

    // Nothing changed: it closes at once.
    app.act("window");
    apart(&mut app, UiInput::default());
    assert!(app.apart[0].close());
    // The main window leaves the note alone meanwhile.
    frame(&mut app, UiInput::default());
    assert!(find(&app, "This note is open in its own window.").is_some());
    assert!(!app.act("write !"));

    // Cancel, by button or with Escape, goes on writing.
    apart(&mut app, typed("!"));
    for escape in [false, true] {
        assert!(!app.apart[0].close());
        assert!(!apart(&mut app, UiInput::default()));
        assert!(app.apart[0].ui().modal().is_some());
        let input = UiInput {
            cancel: true,
            ..UiInput::default()
        };
        let closes = match escape {
            true => apart(&mut app, input),
            false => press_apart(&mut app, "cancel"),
        };
        assert!(!closes);
        assert!(app.apart[0].ui().modal().is_none());
    }
    apart(&mut app, typed("!"));
    assert_eq!((app.apart[0].text.as_str(), &*on_disk()), ("Tea!!", "Tea"));

    // Save, then close.
    let note = app.apart[0].note;
    app.apart[0].close();
    apart(&mut app, UiInput::default());
    assert!(press_apart(&mut app, "save and close"));
    app.window_closed(note);
    assert_eq!(on_disk(), "Tea!!");
    assert_eq!(app.notes.list[0].text, "Tea!!");
    assert!(app.apart.is_empty());

    // Don't save.
    app.act("window");
    apart(&mut app, typed(" No"));
    app.apart[0].close();
    apart(&mut app, UiInput::default());
    assert!(press_apart(&mut app, "discard"));
    app.window_closed(note);
    assert_eq!(app.notes.list[0].text, "Tea!!");
    assert!(!app.notes.list[0].changed);

    // The program ends: nothing is asked and nothing is lost.
    app.act("window");
    apart(&mut app, typed(" Yes"));
    app.act("quit");
    assert_eq!(on_disk(), "Tea!! Yes");
}
