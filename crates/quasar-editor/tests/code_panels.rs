//! The Code and Terminal panels driven like a person: open a file from the
//! file list, click into the text, type with the keyboard, save; run a
//! command in the terminal and read its output.
use quasar_editor::code::CodeWorkspace;
use quasar_editor::keys::KeyPress;
use quasar_editor::workbench::{CODE, Workbench};
use quasar_editor::{ActionRequest, DataSchema, Editor};
use quasar_scene::Scene;
use quasar_ui::{ButtonState, MonospaceMeasure, PointerButton, Rect, UiInput, Vec2};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;

struct Person {
    bench: Workbench,
    editor: Editor,
    screen: Rect,
}

impl Person {
    fn new(root: &Path) -> Self {
        let mut editor =
            Editor::new(Scene::new("level"), Arc::new(DataSchema::default()), root).unwrap();
        editor.set_project_root(Some(root.to_path_buf()));
        quasar_editor::code::install(&mut editor).unwrap();
        #[cfg(feature = "terminal")]
        quasar_editor::terminal::install(&mut editor).unwrap();
        let mut p = Self {
            bench: Workbench::default(),
            editor,
            screen: Rect::new(0.0, 0.0, 1600.0, 960.0),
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
        }
    }

    fn click_at(&mut self, at: Vec2) {
        let input = |pressed: bool, released: bool| {
            UiInput {
                pointer: Some(at),
                ..UiInput::default()
            }
            .with_button(
                PointerButton::Primary,
                ButtonState {
                    down: pressed,
                    pressed,
                    released,
                },
            )
        };
        self.frame(UiInput {
            pointer: Some(at),
            ..UiInput::default()
        });
        self.frame(input(true, false));
        self.frame(input(false, true));
    }

    fn click(&mut self, part: &str) {
        let r = self
            .bench
            .part(part)
            .unwrap_or_else(|| panic!("{part} is not on screen"));
        self.click_at(Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0));
    }

    /// Clicks the first button with this text.
    fn click_button(&mut self, label: &str) {
        let ui = self.bench.ui();
        let mut ids = ui.layout_entries().iter().map(|e| e.id);
        let button = ids.find(|id| {
            matches!(&ui.node(*id).unwrap().widget, quasar_ui::Widget::Button { text, .. }
                if ui.resolve_text(text) == label)
        });
        let r = self.node_rect(button.unwrap_or_else(|| panic!("no button {label}")));
        self.click_at(Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0));
    }

    fn node_rect(&self, node: quasar_ui::NodeId) -> Rect {
        self.bench
            .ui()
            .layout_entries()
            .iter()
            .find(|e| e.id == node)
            .map(|e| e.rect)
            .expect("node laid out")
    }

    fn keys(&mut self, keys: &[KeyPress]) -> bool {
        let taken = self.bench.keys(&mut self.editor, keys);
        self.frame(UiInput::default());
        taken
    }

    fn typed(&mut self, text: &str) -> bool {
        let keys: Vec<KeyPress> = text
            .chars()
            .map(|c| match c {
                '\n' => KeyPress::new("enter"),
                c => KeyPress {
                    key: c.to_string(),
                    text: Some(c.to_string()),
                    ..KeyPress::default()
                },
            })
            .collect();
        self.keys(&keys)
    }

    fn ctrl(&mut self, key: &str) -> bool {
        self.keys(&[KeyPress {
            key: key.into(),
            ctrl: true,
            ..KeyPress::default()
        }])
    }

    fn file_text(&self) -> String {
        let ws = self.editor.extension::<CodeWorkspace>().unwrap();
        ws.active_file().unwrap().text()
    }
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("src/lib.rs"),
        "pub fn speed() -> f32 {\n    1.0\n}\n",
    )
    .unwrap();
    dir
}

#[test]
fn typing_in_the_code_panel_edits_and_saves_the_file() {
    let dir = project();
    let mut p = Person::new(dir.path());
    p.click(&format!("tab:{CODE}"));
    assert!(p.bench.code().code_node().is_some(), "the Code panel shows");
    // Open the file the way the file list does.
    p.editor
        .perform(ActionRequest::new(
            "code.open",
            json!({"path": "src/lib.rs"}),
        ))
        .unwrap();
    p.frame(UiInput::default());
    // Keys do nothing to the code until it is clicked.
    assert!(!p.typed("x"));
    let area = p.node_rect(p.bench.code().code_node().unwrap());
    let (cw, ch) = p.bench.code().cell;
    let ws = p.editor.extension::<CodeWorkspace>().unwrap();
    let gutter = ws.active_file().unwrap().view().gutter_width();
    // Click after `1.0` on line 2.
    p.click_at(Vec2::new(
        area.x + gutter + 7.0 * cw + 1.0,
        area.y + 1.5 * ch,
    ));
    assert!(p.typed(" * 2.0"));
    assert_eq!(p.file_text(), "pub fn speed() -> f32 {\n    1.0 * 2.0\n}\n");
    // Ctrl+Z undoes the typing; Ctrl+S saves.
    assert!(p.ctrl("z"));
    assert_eq!(p.file_text(), "pub fn speed() -> f32 {\n    1.0\n}\n");
    assert!(p.typed(" + 1.0"));
    // Workbench shortcuts that would act on the scene do not run while
    // the code has the keyboard.
    let selected = p.editor.state().selection.clone();
    let out = p.bench.shortcut(&mut p.editor, "ctrl+a");
    assert!(out.performed.is_empty());
    assert_eq!(p.editor.state().selection, selected);
    assert!(p.ctrl("s"));
    let saved = std::fs::read_to_string(dir.path().join("src/lib.rs")).unwrap();
    assert_eq!(saved, "pub fn speed() -> f32 {\n    1.0 + 1.0\n}\n");
    // Ctrl+F opens the find bar.
    assert!(p.ctrl("f"));
    let ws = p.editor.extension::<CodeWorkspace>().unwrap();
    assert!(ws.find_open);
}

#[test]
fn the_file_list_opens_files() {
    let dir = project();
    let mut p = Person::new(dir.path());
    p.click(&format!("tab:{CODE}"));
    let files = p
        .editor
        .perform(ActionRequest::new("code.files", json!({})))
        .unwrap();
    assert!(files.to_string().contains("src/lib.rs"), "{files}");
    let state = p
        .editor
        .perform(ActionRequest::new("code.state", json!({})))
        .unwrap();
    assert_eq!(state["open"], json!([]));
}

/// The typed text, as the window sends it to a focused field.
fn text(t: &str) -> UiInput {
    UiInput {
        text: t.to_owned(),
        ..UiInput::default()
    }
}

#[test]
fn find_file_works_from_anywhere_and_keeps_the_keyboard() {
    let dir = project();
    let mut p = Person::new(dir.path());
    // The viewport is in front and nothing has been clicked.
    p.bench.shortcut(&mut p.editor, "ctrl+p");
    p.frame(UiInput::default());
    // A letter at a time: each one narrows the list, which rebuilds it.
    for letter in ["l", "i", "b"] {
        p.frame(text(letter));
        p.frame(UiInput::default());
    }
    p.frame(UiInput {
        activate: true,
        ..UiInput::default()
    });
    let open = |p: &mut Person| {
        let state = p
            .editor
            .perform(ActionRequest::new("code.state", json!({})))
            .unwrap();
        state["open"].to_string()
    };
    assert!(open(&mut p).contains("src/lib.rs"), "{}", open(&mut p));
}

#[test]
fn a_click_in_find_file_gives_it_the_keyboard() {
    let dir = project();
    let mut p = Person::new(dir.path());
    p.click(&format!("tab:{CODE}"));
    let field = p.bench.ui().node_with_key("code:Filter").unwrap();
    let r = p.node_rect(field);
    p.click_at(Vec2::new(r.x + 20.0, r.y + r.height / 2.0));
    p.frame(UiInput::default());
    let field = p.bench.ui().node_with_key("code:Filter").unwrap();
    assert_eq!(p.bench.ui().focused(), Some(field));
}

/// The buttons and Enter do what is typed in the bar, with the options that
/// the file was searched with.
#[test]
fn the_find_bar_replaces_what_is_typed_in_it() {
    let dir = project();
    std::fs::write(dir.path().join("a.rs"), "speed speedy speed speed\n").unwrap();
    let mut p = Person::new(dir.path());
    p.click(&format!("tab:{CODE}"));
    let find = json!({"path": "a.rs", "query": "speed", "whole_word": true});
    for (action, args) in [
        ("code.open", json!({"path": "a.rs"})),
        ("code.find", find),
        ("code.panel", json!({"find": true, "replace": true})),
    ] {
        p.editor.perform(ActionRequest::new(action, args)).unwrap();
    }
    p.frame(UiInput::default());
    let field = |p: &mut Person, name: &str| {
        let node = p.bench.ui().node_with_key(name).unwrap();
        let r = p.node_rect(node);
        p.click_at(Vec2::new(r.x + 20.0, r.y + r.height / 2.0));
    };
    let enter = UiInput {
        activate: true,
        ..UiInput::default()
    };
    field(&mut p, "code:Replace");
    p.frame(text("pace"));
    p.frame(enter);
    p.frame(UiInput::default());
    assert_eq!(p.file_text(), "pace speedy speed speed\n");
    p.frame(text("r"));
    p.frame(UiInput::default());
    p.click_button("All");
    assert_eq!(p.file_text(), "pace speedy pacer pacer\n");

    // A pattern stays one.
    let find = json!({"path": "a.rs", "query": "pace.", "regex": true});
    p.editor
        .perform(ActionRequest::new("code.find", find))
        .unwrap();
    p.frame(UiInput::default());
    p.click_button("All");
    assert_eq!(p.file_text(), "pacerspeedy pacer pacer\n");
}

#[cfg(all(feature = "terminal", unix))]
#[test]
fn the_terminal_panel_runs_a_shell() {
    let dir = project();
    let mut p = Person::new(dir.path());
    p.click(&format!("tab:{}", quasar_editor::workbench::TERMINAL));
    // Showing the panel starts a shell in the project.
    let node = p.bench.code().term_node().expect("terminal area");
    let r = p.node_rect(node);
    p.click_at(Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0));
    assert!(p.typed("echo panel-$((6*7))\n"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        p.frame(UiInput::default());
        let text = p
            .editor
            .perform(ActionRequest::new("terminal.read", json!({})))
            .unwrap();
        if text.to_string().contains("panel-42") {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "no output: {text}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The `code.*` language actions against the real rust-analyzer
/// (`rustup component add rust-analyzer`).
#[test]
#[ignore = "requires rust-analyzer"]
fn rust_analyzer_answers_agents() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"ra\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("src/lib.rs"),
        "pub struct Player {\n    pub speed: f32,\n}\n\npub fn run(p: &Player) -> f32 {\n    p.speed * 2.0\n}\n\npub fn bad() -> u32 {\n    \"no\"\n}\n",
    )
    .unwrap();
    let mut p = Person::new(dir.path());
    let mut go = |action: &str, args: serde_json::Value| {
        p.editor
            .perform(ActionRequest::new(action, args))
            .unwrap_or_else(|e| panic!("{action}: {e}"))
    };
    let at = |line: u32, col: u32| json!({"path": "src/lib.rs", "line": line, "col": col});
    go("code.open", json!({"path": "src/lib.rs"}));
    let hover = go("code.hover", at(6, 8));
    assert!(hover.as_str().unwrap().contains("speed: f32"), "{hover}");
    assert_eq!(
        go("code.definition", at(6, 8)),
        json!({"path": "src/lib.rs", "line": 2, "col": 9})
    );
    let completions = go("code.complete", at(6, 7));
    assert_eq!(completions[0]["label"], "speed", "{completions}");
    let refs = go("code.references", at(2, 9));
    assert_eq!(refs.as_array().unwrap().len(), 2, "{refs}");
    let mut renamed = json!({"name": "pace"});
    renamed
        .as_object_mut()
        .unwrap()
        .extend(at(2, 9).as_object().unwrap().clone());
    go("code.rename", renamed);
    let text = go("code.read", json!({"path": "src/lib.rs"}));
    assert!(text.as_str().unwrap().contains("p.pace * 2.0"), "{text}");
    let check = go("build.check", json!({"wait": true}));
    assert_eq!(check["errors"], 1, "{check}");
    let problems = go("code.problems", json!({}));
    let errors: Vec<_> = problems
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["severity"] == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{problems}");
    assert_eq!(errors[0]["line"], 10);
}

#[test]
fn saving_a_scene_without_a_file_asks_for_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Person::new(dir.path());
    p.editor.state_mut().scene_path = None;
    p.frame(UiInput::default());
    p.bench.shortcut(&mut p.editor, "ctrl+s");
    p.frame(UiInput::default());
    let form = p.bench.form().expect("the Save as dialog");
    assert_eq!(form.action, "scene.save");
}

#[test]
fn closing_asks_before_it_loses_work() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.rs");
    std::fs::write(&file, "fn a() {}\n").unwrap();
    let mut p = Person::new(dir.path());
    p.click(&format!("tab:{CODE}"));
    let write = |p: &mut Person, text: &str| {
        let open = ActionRequest::new("code.open", json!({"path": "a.rs"}));
        p.editor.perform(open).unwrap();
        let args = json!({"path": "a.rs", "text": text, "save": false});
        p.editor
            .perform(ActionRequest::new("code.write", args))
            .unwrap();
        p.frame(UiInput::default());
    };
    let open = |p: &Person| p.editor.extension::<CodeWorkspace>().unwrap().files.len();
    let read = || std::fs::read_to_string(&file).unwrap();
    // Nothing to lose, nothing to ask.
    assert!(p.bench.request_quit(&mut p.editor));

    // The window stays open until it is answered; Escape is no.
    write(&mut p, "fn b() {}\n");
    assert!(!p.bench.request_quit(&mut p.editor));
    p.frame(UiInput::default());
    assert!(p.bench.asks_to_save());
    p.bench.shortcut(&mut p.editor, "escape");
    p.frame(UiInput::default());
    assert!(!p.bench.asks_to_save());
    assert_eq!((open(&p), read()), (1, "fn a() {}\n".into()));

    // A file's own cross and Ctrl+W ask too. Enter saves.
    p.click_button("×");
    p.frame(UiInput::default());
    assert!(p.bench.asks_to_save());
    p.frame(UiInput {
        activate: true,
        ..UiInput::default()
    });
    p.frame(UiInput::default());
    assert_eq!((open(&p), read()), (0, "fn b() {}\n".into()));

    write(&mut p, "fn c() {}\n");
    let shot = p.bench.request_quit(&mut p.editor);
    p.frame(UiInput::default());
    assert!(!shot);
    p.click("button:unsaved discard");
    assert_eq!(read(), "fn b() {}\n");
}

/// A script begins the build; the person sees how it goes all the same.
#[test]
fn the_status_line_follows_a_build_of_the_finished_game() {
    let dir = tempfile::tempdir().unwrap();
    let write = |file: &str, text: &str| {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("quasar.toml", "name = \"tiny\"\n");
    write(
        "Cargo.toml",
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n",
    );
    write("src/main.rs", "fn main() {}\n");
    write("scenes/main.scene.json", "{}");
    let mut p = Person::new(dir.path());
    let build = ActionRequest::new("build.game", json!({}));
    p.editor.perform(build).unwrap();
    p.frame(UiInput::default());
    let status = p.bench.status();
    assert!(status.starts_with("building the finished game"), "{status}");
    let begun = std::time::Instant::now();
    while !p.bench.status().starts_with("built the game in") {
        assert!(begun.elapsed().as_secs() < 100, "{}", p.bench.status());
        std::thread::sleep(std::time::Duration::from_millis(20));
        p.frame(UiInput::default());
    }
    let status = p.bench.status();
    assert!(
        status.contains("dist (") && status.contains(" MB)"),
        "{status}"
    );
    assert!(dir.path().join("dist/scenes/main.scene.json").is_file());
}
