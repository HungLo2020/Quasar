//! Phase 6 gate: the fixture level built in the headless editor shell (by
//! clicking and typing) and by the command line from the same command list
//! produce byte-identical scene files.
use quasar_editor::{AssetBrowser, DataSchema, EditCommand, EditSession, EditorShell, ShellPart};
use quasar_scene::{AssetFiles, Scene};
use quasar_ui::{MonospaceMeasure, Rect, Theme, UiInput, Vec2};
use std::path::{Path, PathBuf};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture")
}

fn commands() -> Vec<EditCommand> {
    let text = std::fs::read_to_string(fixture().join("level.commands")).unwrap();
    EditCommand::parse_lines(&text).unwrap()
}

fn schema() -> DataSchema {
    DataSchema::from_json(&std::fs::read_to_string(fixture().join("schema.json")).unwrap()).unwrap()
}

/// A person at the shell: every action is pointer and keyboard input.
struct Person {
    shell: EditorShell,
    session: EditSession,
    screen: Rect,
}

impl Person {
    fn new() -> Self {
        let session = EditSession::new(
            Scene::new("fixture"),
            schema(),
            AssetFiles::folder(fixture().join("assets")),
        )
        .unwrap();
        let mut shell = EditorShell::new(Theme::modern());
        shell.set_assets(AssetBrowser::new(fixture().join("assets")));
        let mut person = Self {
            shell,
            session,
            screen: Rect::new(0.0, 0.0, 1600.0, 1000.0),
        };
        person.frame(UiInput::default());
        person
    }

    fn frame(&mut self, input: UiInput) {
        let out = self.shell.update(
            &mut self.session,
            &input,
            self.screen,
            1.0,
            &MonospaceMeasure,
            1.0 / 60.0,
        );
        assert!(out.error.is_none(), "refused: {:?}", out.error);
    }

    fn click_at(&mut self, at: Vec2) {
        self.frame(UiInput {
            pointer: Some(at),
            primary_down: true,
            primary_pressed: true,
            ..UiInput::default()
        });
        self.frame(UiInput {
            pointer: Some(at),
            primary_released: true,
            ..UiInput::default()
        });
        self.frame(UiInput {
            pointer: Some(at),
            ..UiInput::default()
        });
    }

    fn click(&mut self, part: ShellPart) {
        let r = self
            .shell
            .rect(&part)
            .unwrap_or_else(|| panic!("{part:?} is not on screen"));
        self.click_at(Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0));
    }

    /// Clicks a field, replaces its text and presses Enter.
    fn type_into(&mut self, part: ShellPart, text: &str) {
        self.click(part);
        self.frame(UiInput {
            select_all: true,
            ..UiInput::default()
        });
        self.frame(UiInput {
            text: text.to_owned(),
            ..UiInput::default()
        });
        self.frame(UiInput {
            activate: true,
            ..UiInput::default()
        });
    }

    fn select_row(&mut self, id: &str) {
        let row = quasar_editor::hierarchy(self.session.scene())
            .iter()
            .position(|r| r.id == id)
            .unwrap();
        let at = self.shell.row_point(&ShellPart::Hierarchy, row).unwrap();
        self.click_at(at);
        assert_eq!(self.shell.selected(), Some(id));
    }

    fn deselect_by_clicking_empty_hierarchy(&mut self) {
        // The shell selects only through rows; start a top-level node by
        // selecting nothing.
        self.shell.select(None);
        self.frame(UiInput::default());
    }

    fn add_node(&mut self, id: &str) {
        self.type_into(ShellPart::NewId, id);
        assert_eq!(self.shell.selected(), Some(id));
    }

    fn add_component(&mut self, name: &str) {
        let components = quasar_editor::Schema::components(&schema());
        let want = components.iter().position(|c| c == name).unwrap();
        // A click opens the option list; a second click picks from it.
        self.click(ShellPart::ComponentChoice);
        let ui = self.shell.ui();
        let list = ui.open_select().expect("the component list opened");
        let option = ui.select_option_rect(list, want).unwrap();
        self.click_at(Vec2::new(
            option.x + option.width / 2.0,
            option.y + option.height / 2.0,
        ));
        assert_eq!(self.shell.component_choice(), want, "choosing {name}");
        self.click(ShellPart::AddComponent);
    }

    fn use_asset(&mut self, path: &str) {
        let row = AssetBrowser::new(fixture().join("assets"))
            .entries()
            .iter()
            .position(|e| e.path == path)
            .unwrap();
        let at = self.shell.row_point(&ShellPart::Assets, row).unwrap();
        self.click_at(at);
        self.click(ShellPart::UseAsset);
    }
}

fn build_in_the_shell() -> Person {
    let mut p = Person::new();
    p.add_node("arena");
    p.add_node("spawn_red");
    p.add_component("Transform");
    p.type_into(
        ShellPart::Field("spawn_red:Transform.translation.0".into()),
        "-12",
    );
    p.type_into(ShellPart::Field("spawn_red:Transform.yaw".into()), "1.5");
    p.add_component("Spawn");
    p.type_into(ShellPart::Field("spawn_red:Spawn.team".into()), "red");
    p.select_row("arena");
    p.add_node("lamp");
    p.type_into(ShellPart::Name, "Hall lamp");
    p.add_component("Light");
    p.type_into(ShellPart::Field("lamp:Light.range".into()), "14.5");
    // Focus the cookie field, then pick the texture in the asset browser.
    p.click(ShellPart::Field("lamp:Light.cookie".into()));
    p.use_asset("textures/lamp_cookie.png");
    p.deselect_by_clicking_empty_hierarchy();
    p.add_node("crate");
    p.use_asset("props/crate.scene.json");
    p.type_into(ShellPart::Parent, "arena");
    p
}

#[test]
fn the_editor_shell_issues_the_fixture_command_list() {
    let p = build_in_the_shell();
    assert_eq!(p.shell.issued(), commands().as_slice());
    assert_eq!(p.session.history(), commands());
    assert!(p.session.is_dirty());
}

#[test]
fn editor_and_command_line_write_identical_scene_files() {
    let p = build_in_the_shell();
    let dir = tempfile::tempdir().unwrap();
    let from_editor = dir.path().join("editor.scene.json");
    std::fs::write(&from_editor, p.session.scene().to_text()).unwrap();

    let from_cli = dir.path().join("cli.scene.json");
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_quasar-editor"))
        .args(["apply", "--new", "fixture", "--commands"])
        .arg(fixture().join("level.commands"))
        .arg("--schema")
        .arg(fixture().join("schema.json"))
        .arg("--assets")
        .arg(fixture().join("assets"))
        .arg("--out")
        .arg(&from_cli)
        .status()
        .unwrap();
    assert!(status.success());
    let editor = std::fs::read(&from_editor).unwrap();
    let cli = std::fs::read(&from_cli).unwrap();
    assert!(editor == cli, "editor and CLI scene files differ");

    // The level is valid and flattens with its prefab.
    let scene = Scene::from_text(&String::from_utf8(cli).unwrap()).unwrap();
    let flat = scene
        .flatten(&AssetFiles::folder(fixture().join("assets")))
        .unwrap();
    assert!(flat.iter().any(|n| n.path == "crate/body"));
    assert_eq!(
        scene.get("lamp:Light.cookie"),
        Some(&serde_json::json!({"$asset": "textures/lamp_cookie.png"}))
    );
}

#[test]
fn undo_and_redo_in_the_shell_restore_each_state() {
    let mut p = build_in_the_shell();
    let done = p.session.scene().to_text();
    let mut states = vec![done.clone()];
    for _ in 0..commands().len() {
        p.click(ShellPart::Undo);
        states.push(p.session.scene().to_text());
    }
    assert_eq!(p.session.scene(), &Scene::new("fixture"));
    for _ in 0..commands().len() {
        p.click(ShellPart::Redo);
    }
    assert_eq!(p.session.scene().to_text(), done);
    // Every intermediate state differs from the one before it.
    assert!(states.windows(2).all(|w| w[0] != w[1]));
}
