//! The whole program without a window.
use desktop_notes::app::{App, Look, Settings};
use quasar_desktop::{Appearance, ColorScheme, Picker};
use quasar_ui::{MonospaceMeasure, PaintCommand, Rect, UiInput, Vec2};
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
