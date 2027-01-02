//! The whole program without a window.
use desktop_notes::app::{App, Look, Settings};
use quasar_desktop::{Appearance, ColorScheme, Opener, Picker};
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

fn press_key(app: &mut App, key: &str) {
    let ui = app.ui_mut();
    let button = ui.node_with_key(key).unwrap_or_else(|| panic!("no {key}"));
    ui.focus(Some(button));
    let input = UiInput {
        activate: true,
        ..UiInput::default()
    };
    frame(app, input);
}

/// Puts a folder where a note's file will go, which fails for every user.
fn block(folder: &Path, file: &str) {
    let _ = std::fs::remove_file(folder.join(file));
    std::fs::create_dir(folder.join(file)).unwrap();
}

#[test]
fn quitting_asks_about_notes_that_could_not_be_saved() {
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| folder.path().join(name);
    let mut app = app(folder.path());
    for text in ["One", "Two", "Three"] {
        app.act("new");
        app.act(&format!("write {text}"));
    }
    app.act("save");
    assert_eq!(app.take_failure(), None);
    for (index, text) in ["select 0", "select 1", "select 2"].iter().enumerate() {
        app.act(text);
        app.act(&format!("write  {index}"));
    }
    // The one in the middle fails, the others are saved all the same.
    block(folder.path(), "note-002.txt");
    app.act("select 1");
    app.act("quit");
    assert!(!app.quit);
    assert!(app.take_failure().is_some());
    assert_eq!(
        std::fs::read_to_string(file("note-003.txt")).unwrap(),
        "Three 2"
    );
    assert_eq!(app.notes.list[1].text, "Two 1");
    let changed: Vec<_> = app.notes.list.iter().map(|note| note.changed).collect();
    assert_eq!(changed, [false, true, false]);
    frame(&mut app, UiInput::default());
    assert!(find(&app, "1 note is not saved. Quit anyway?").is_some());

    // Cancel, by button or with Escape, goes on with the text.
    press_key(&mut app, "ask stay");
    assert!(app.ui().modal().is_none() && !app.quit);
    app.act("quit");
    frame(&mut app, UiInput::default());
    let escape = UiInput {
        cancel: true,
        ..UiInput::default()
    };
    frame(&mut app, escape);
    assert!(app.ui().modal().is_none() && !app.quit);

    // Try again fails again, and works once the trouble is gone.
    app.act("quit");
    frame(&mut app, UiInput::default());
    press_key(&mut app, "ask quit");
    assert!(!app.quit && app.ui().modal().is_some());
    std::fs::remove_dir(file("note-002.txt")).unwrap();
    std::fs::write(file("note-002.txt"), "Two").unwrap();
    press_key(&mut app, "ask quit");
    assert!(app.quit);
    assert_eq!(
        std::fs::read_to_string(file("note-002.txt")).unwrap(),
        "Two 1"
    );

    // Or the text is given up.
    let mut app = self::app(folder.path());
    app.act("write !");
    block(folder.path(), "note-001.txt");
    app.act("quit");
    frame(&mut app, UiInput::default());
    press_key(&mut app, "ask leave");
    assert!(app.quit);
}

#[test]
fn a_file_that_someone_else_changed_is_not_written_over() {
    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| folder.path().join(name);
    let read = |name: &str| std::fs::read_to_string(file(name)).unwrap();
    let mut app = app(folder.path());
    app.act("new");
    app.act("write Mine");
    // Somebody takes the name first.
    std::fs::write(file("note-001.txt"), "Theirs").unwrap();
    app.act("save");
    assert_eq!(app.take_failure(), None);
    assert_eq!(
        (&*read("note-001.txt"), &*read("note-002.txt")),
        ("Theirs", "Mine")
    );

    // Somebody changes the file: both texts stay until the person chooses.
    for keep in [true, false] {
        std::fs::write(file("note-002.txt"), "Other").unwrap();
        app.act("write !");
        app.act("save");
        assert!(app.take_failure().is_some());
        assert_eq!(read("note-002.txt"), "Other");
        assert!(app.notes.list[0].text.ends_with('!'));
        frame(&mut app, UiInput::default());
        press_key(
            &mut app,
            if keep {
                "conflict mine"
            } else {
                "conflict theirs"
            },
        );
        let kept = if keep { "Mine!" } else { "Other" };
        assert_eq!(
            (&*read("note-002.txt"), &*app.notes.list[0].text),
            (kept, kept)
        );
        assert!(!app.notes.list[0].changed && app.notes.list[0].problem.is_none());
    }

    // It is not deleted either, and one that is gone can come back.
    std::fs::write(file("note-002.txt"), "New").unwrap();
    app.act("delete");
    assert!(app.take_failure().is_some());
    assert_eq!(read("note-002.txt"), "New");
    std::fs::remove_file(file("note-002.txt")).unwrap();
    app.act("write ?");
    app.act("save");
    assert!(app.take_failure().is_some() && !file("note-002.txt").exists());
    app.act("mine");
    assert_eq!(read("note-002.txt"), "Other?");
    std::fs::remove_file(file("note-002.txt")).unwrap();
    app.act("theirs");
    assert!(app.notes.list.is_empty() && app.selected.is_none());
}

#[test]
#[cfg(unix)]
fn a_read_only_file_is_replaced_only_when_asked() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("note-001.txt");
    std::fs::write(&file, "Keep").unwrap();
    std::fs::set_permissions(&file, PermissionsExt::from_mode(0o444)).unwrap();
    let mut app = app(folder.path());
    app.act("write  this");
    app.act("save");
    // Nothing is read-only for root.
    if app.take_failure().is_some() {
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "Keep");
        app.act("mine");
    }
    assert_eq!(app.take_failure(), None);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Keep this");
}

#[test]
#[cfg(unix)]
fn a_script_that_cannot_save_fails() {
    let folder = tempfile::tempdir().unwrap();
    let run = |commands: &[&str]| {
        let mut program = std::process::Command::new(env!("CARGO_BIN_EXE_desktop-notes"));
        program.args(["--headless", "--folder"]).arg(folder.path());
        for command in commands {
            program.args(["--do", command]);
        }
        program.output().unwrap()
    };
    let notes = folder.path().join("notes");
    assert!(run(&["new", "write One", "quit"]).status.success());
    assert!(notes.join("note-001.txt").exists());
    std::fs::remove_dir_all(&notes).unwrap();
    // A link that leads nowhere: nothing to read there, and no folder to make.
    std::os::unix::fs::symlink(folder.path().join("gone"), &notes).unwrap();
    for command in ["save", "quit"] {
        let output = run(&["new", "write Two", command]);
        assert!(!output.status.success());
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            said.contains(&format!("{command}: Could not save")),
            "{said}"
        );
    }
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

    // It can't be saved: the program goes on, and the window keeps its text.
    let mut app = self::app(folder.path());
    app.act("window");
    apart(&mut app, typed("?"));
    std::fs::write(folder.path().join("note-001.txt"), "Coffee").unwrap();
    app.act("quit");
    assert!(!app.quit);
    assert_eq!(app.apart[0].text, "Tea!! Yes?");
    assert_eq!(app.notes.list[0].text, "Tea!! Yes");
    app.act("stay");
    // Saving once more in the window is a choice.
    app.apart[0].act("save");
    apart(&mut app, UiInput::default());
    assert_eq!(on_disk(), "Tea!! Yes?");
    app.act("quit");
    assert!(app.quit);
}

#[test]
fn save_all_saves_the_notes_in_their_own_windows_too() {
    let folder = tempfile::tempdir().unwrap();
    let read = |name: &str| std::fs::read_to_string(folder.path().join(name)).unwrap();
    let mut app = app(folder.path());
    for text in ["One", "Two", "Three"] {
        app.act("new");
        app.act(&format!("write {text}"));
    }
    // The last one was never saved before it got its window.
    app.act("window");
    app.act("save");
    assert_eq!(app.status, "Saved 3 notes");
    assert_eq!(read("note-003.txt"), "Three");

    let typed = |text: &str| UiInput {
        text: text.into(),
        ..UiInput::default()
    };
    apart(&mut app, typed(" apart"));
    app.act("select 0");
    app.act("write  here");
    app.act("select 1");
    frame(&mut app, UiInput::default());
    assert!(find(&app, "2 notes are not saved").is_some());
    app.act("save");
    assert_eq!(app.status, "Saved 2 notes");
    assert_eq!(read("note-001.txt"), "One here");
    assert_eq!(read("note-003.txt"), "Three apart");
    assert!(!app.apart[0].changed);

    // The main window says so when there is something new to save.
    frame(&mut app, UiInput::default());
    apart(&mut app, typed("!"));
    frame(&mut app, UiInput::default());
    assert!(find(&app, "1 note is not saved").is_some());
    // Another program was faster: both texts stay until the person chooses.
    std::fs::write(folder.path().join("note-003.txt"), "Theirs").unwrap();
    app.act("select 0");
    app.act("write !");
    app.act("save");
    assert!(app.take_failure().is_some());
    assert_eq!(read("note-001.txt"), "One here!");
    assert_eq!(read("note-003.txt"), "Theirs");
    assert_eq!(app.apart[0].text, "Three apart!");
    assert!(app.apart[0].changed && app.apart[0].saves_over());
    app.act("save");
    assert!(app.take_failure().is_some());
    assert_eq!(read("note-003.txt"), "Theirs");
    app.apart[0].act("save");
    apart(&mut app, UiInput::default());
    assert_eq!(read("note-003.txt"), "Three apart!");
    app.act("save");
    assert_eq!(app.status, "Nothing to save");
    let again = self::app(folder.path());
    let texts: Vec<_> = again.notes.list.iter().map(|note| &*note.text).collect();
    assert_eq!(texts, ["One here!", "Two", "Three apart!"]);
}

#[test]
fn the_folder_opens_in_the_file_manager() {
    let folder = tempfile::tempdir().unwrap();
    let notes = folder.path().join("notes");
    let mut app = app(&notes);
    app.opener = Opener::recorded();
    // There is none before the first note is saved.
    app.act("folder");
    assert!(app.take_failure().is_some());
    app.act("new");
    app.act("save");
    frame(&mut app, UiInput::default());
    click(&mut app, "File");
    click(&mut app, "Show the folder");
    assert_eq!(app.opener.opened(), [notes.display().to_string()]);
}
