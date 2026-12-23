//! The `code.*` and `terminal.*` actions that write, open and close files
//! and terminals.
use quasar_editor::code::lsp::goto;
use quasar_editor::code::{CodeWorkspace, Pos};
use quasar_editor::{ActionRequest, DataSchema, Editor};
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::sync::Arc;

const LIB: &str = "use quasar::prelude::*;\n\nimpl Plugin for Game {\n    fn build(&self, app: &mut App) {\n    }\n}\n";

struct Project {
    dir: tempfile::TempDir,
    editor: Editor,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let schema = Arc::new(DataSchema::default());
        let mut editor = Editor::new(Scene::new("level"), schema, dir.path()).unwrap();
        editor.set_project_root(Some(dir.path().to_path_buf()));
        quasar_editor::code::install(&mut editor).unwrap();
        Self { dir, editor }
    }

    fn act(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.editor.perform(ActionRequest::new(name, args))
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap()
    }

    fn workspace(&mut self) -> &mut CodeWorkspace {
        self.editor.extension_mut::<CodeWorkspace>().unwrap()
    }
}

#[test]
fn new_components_and_systems_are_listed() {
    let mut p = Project::new(&[("src/lib.rs", LIB)]);
    for name in ["Health", "Spin"] {
        p.act("code.component.new", json!({"name": name})).unwrap();
    }
    p.act("code.system.new", json!({"name": "heal"})).unwrap();
    assert!(p.read("src/components/health.rs").contains("struct Health"));
    let list = p.read("src/components/mod.rs");
    assert!(list.contains("health::register(app);") && list.contains("spin::register(app);"));
    assert!(
        p.read("src/systems/mod.rs")
            .contains("heal::register(app);")
    );
    let lib = p.read("src/lib.rs");
    assert!(lib.contains("components::register(app);") && lib.contains("systems::register(app);"));
}

#[test]
fn new_components_and_systems_replace_nothing() {
    let health = "#[derive(Component)]\npub enum Health {}\n";
    let mut p = Project::new(&[
        ("src/lib.rs", LIB),
        ("src/components/health.rs", health),
        ("src/systems/heal.rs", "pub fn heal() {}\n"),
    ]);
    let refused = p.act("code.component.new", json!({"name": "Health"}));
    assert!(refused.unwrap_err().contains("already exists"));
    assert_eq!(p.read("src/components/health.rs"), health);
    assert!(p.act("code.system.new", json!({"name": "heal"})).is_err());

    // A list written by hand has more in it than the editor knows.
    let own = "#[derive(Component)]\npub struct Speed;\npub fn register(app: &mut App) {}\n";
    for (kind, action) in [("components", "component"), ("systems", "system")] {
        let list = format!("src/{kind}/mod.rs");
        let mut p = Project::new(&[("src/lib.rs", LIB), (&list, own)]);
        let action = format!("code.{action}.new");
        let refused = p.act(&action, json!({"name": "spin"})).unwrap_err();
        assert!(refused.contains("pub mod spin;"), "{refused}");
        assert_eq!(p.read(&list), own);
        assert!(!p.dir.path().join(format!("src/{kind}/spin.rs")).exists());
        assert_eq!(p.read("src/lib.rs"), LIB);
    }
}

#[test]
fn the_file_worked_on_stays_active_when_another_closes() {
    let all = ["a.rs", "b.rs", "c.rs"];
    let files = all.map(|name| (name, name));
    let left = |active: usize, close: usize| {
        let mut p = Project::new(&files);
        for name in all {
            p.act("code.open", json!({"path": name})).unwrap();
        }
        p.act("code.panel", json!({"activate": active})).unwrap();
        p.workspace().close(close, false).unwrap();
        p.workspace().active_file().unwrap().text()
    };
    assert_eq!(left(2, 0), "c.rs");
    assert_eq!(left(1, 0), "b.rs");
    assert_eq!(left(1, 2), "b.rs");
    assert_eq!(left(1, 1), "c.rs");
    assert_eq!(left(2, 2), "b.rs");
}

/// Going to a definition leads into the standard library.
#[test]
fn files_outside_the_project_are_only_read() {
    let outside = tempfile::tempdir().unwrap();
    let library = outside.path().join("vec.rs");
    std::fs::write(&library, "pub struct Vec;\n").unwrap();
    let path = json!({"path": library});
    let mut p = Project::new(&[("src/lib.rs", LIB)]);
    p.act("code.state", json!({})).unwrap();
    assert!(p.act("code.open", path.clone()).is_err());
    goto(p.workspace(), &library, Pos::new(0, 4));
    p.act("code.open", path.clone()).unwrap();

    let typed = json!({"path": library, "commands": [{"op": "type", "text": "x"}]});
    assert!(p.act("code.edit", typed).is_err());
    let replace = json!({"path": library, "query": "Vec", "replace": "x", "all": true});
    assert!(p.act("code.find", replace).is_err());
    let written = json!({"path": library, "text": "x", "save": false});
    assert!(p.act("code.write", written).is_err());
    let i = p.workspace().active.unwrap();
    let file = &mut p.workspace().files[i];
    file.paste("x");
    file.cut();
    file.replace_all();
    file.replace_one();
    assert_eq!(file.text(), "pub struct Vec;\n");
    assert_eq!(
        p.act("code.save", json!({"all": true})),
        Ok(json!({"saved": 0}))
    );

    // It is still followed when it changes on disk.
    std::fs::write(&library, "pub struct Vector;\n").unwrap();
    p.workspace().reload_changed();
    let text = p.act("code.read", path.clone());
    assert_eq!(text, Ok(json!("pub struct Vector;\n")));
    p.act("code.close", path).unwrap();
    assert!(p.workspace().files.is_empty());
}

#[cfg(all(feature = "terminal", unix))]
#[test]
fn the_terminal_worked_in_stays_active_when_another_closes() {
    let mut terminals = quasar_editor::terminal::Terminals::default();
    let command = |i: usize| vec!["sh".to_owned(), "-c".to_owned(), format!("exec cat {i}")];
    for i in 0..3 {
        terminals
            .open(std::path::Path::new("/"), command(i))
            .unwrap();
    }
    terminals.active = 1;
    terminals.close(0).unwrap();
    assert_eq!(terminals.active, 0);
    terminals.close(1).unwrap();
    assert_eq!(terminals.active, 0);
    terminals.close(0).unwrap();
    assert!(terminals.active().is_none());
}
