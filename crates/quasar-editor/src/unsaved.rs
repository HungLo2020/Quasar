//! Asking before unsaved work is lost.
//!
//! Closing the window, opening another scene and closing a changed code
//! file all go through one dialog with three answers: save, don't save, or
//! cancel. [`Editor::unsaved`] is the list it shows; `editor.unsaved` and
//! `editor.save` are the same for scripts and agents.
use crate::{ActionInfo, ActionRequest, Editor};
use serde::Serialize;
use serde_json::{Value, json};

/// What kind of file has unsaved changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnsavedKind {
    Scene,
    /// A tile map, structure, landscape or other plugin document.
    Document,
    Code,
}

/// Something with unsaved changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Unsaved {
    pub kind: UnsavedKind,
    /// The file, relative to the project (documents: to the asset folder).
    /// Empty for a scene that has no file yet.
    pub path: String,
}

impl Unsaved {
    /// How the dialog names it.
    pub fn title(&self) -> String {
        if self.path.is_empty() {
            "the new scene (it has no file yet)".into()
        } else {
            self.path.clone()
        }
    }
}

impl Editor {
    /// Everything with unsaved changes: the scene, documents, code files.
    pub fn unsaved(&self) -> Vec<Unsaved> {
        let mut out = Vec::new();
        if self.session().is_dirty() {
            let path = self.state().scene_path.as_deref().map(|p| {
                self.project_root()
                    .and_then(|root| p.strip_prefix(root).ok())
                    .unwrap_or(p)
                    .display()
                    .to_string()
            });
            out.push(Unsaved {
                kind: UnsavedKind::Scene,
                path: path.unwrap_or_default(),
            });
        }
        let docs = self.documents();
        out.extend(
            docs.paths()
                .into_iter()
                .filter(|p| docs.is_dirty(p))
                .map(|path| Unsaved {
                    kind: UnsavedKind::Document,
                    path,
                }),
        );
        if let Some(ws) = self.extension::<crate::code::CodeWorkspace>() {
            out.extend(ws.files.iter().filter(|f| f.is_dirty()).map(|f| Unsaved {
                kind: UnsavedKind::Code,
                path: ws.relative(&f.path),
            }));
        }
        out
    }

    /// Saves everything in [`Self::unsaved`]. What could not be saved is
    /// in the error; the rest is saved all the same.
    pub fn save_everything(&mut self) -> Result<Vec<Unsaved>, String> {
        let unsaved = self.unsaved();
        let mut failed = Vec::new();
        for item in &unsaved {
            let request = match item.kind {
                UnsavedKind::Scene => ActionRequest::new("scene.save", json!({})),
                UnsavedKind::Document => ActionRequest::new("doc.save", json!({"path": item.path})),
                UnsavedKind::Code => ActionRequest::new("code.save", json!({"path": item.path})),
            };
            if let Err(e) = self.perform(request) {
                failed.push(format!("{}: {e}", item.title()));
            }
        }
        if failed.is_empty() {
            Ok(unsaved)
        } else {
            Err(failed.join("; "))
        }
    }
}

/// Registers `editor.unsaved` and `editor.save`.
pub fn install(editor: &mut Editor) -> Result<(), String> {
    let info = |name: &str, description: &str| ActionInfo {
        name: name.into(),
        description: description.into(),
        args: json!({"type": "object", "properties": {}}),
        edits_scene: false,
        trial: false,
    };
    let list = |items: Vec<Unsaved>| serde_json::to_value(items).map_err(|e| e.to_string());
    editor.register_action(
        info(
            "editor.unsaved",
            "Lists everything with unsaved changes: the scene, documents and code files",
        ),
        move |editor, _| list(editor.unsaved()),
    )?;
    editor.register_action(
        info(
            "editor.save",
            "Saves everything with unsaved changes: the scene, documents and code files",
        ),
        move |editor, _| list(editor.save_everything()?),
    )
}

/// What the person is about to do that would lose unsaved work.
#[derive(Clone, Debug, PartialEq)]
pub enum Leaving {
    /// Close the window.
    Quit,
    /// Open or start another scene, or close a code file.
    Perform(ActionRequest),
}

impl Leaving {
    /// The unsaved work that would be lost.
    pub fn loses(&self, editor: &Editor) -> Vec<Unsaved> {
        let all = editor.unsaved();
        match self {
            Self::Quit => all,
            Self::Perform(r) => match r.action.as_str() {
                "scene.new" | "scene.open" if r.args["discard"] != Value::Bool(true) => all
                    .into_iter()
                    .filter(|u| u.kind == UnsavedKind::Scene)
                    .collect(),
                "code.close" if r.args["force"] != Value::Bool(true) => {
                    let path = r.args["path"].as_str().unwrap_or_default();
                    all.into_iter()
                        .filter(|u| u.kind == UnsavedKind::Code && u.path == path)
                        .collect()
                }
                _ => Vec::new(),
            },
        }
    }

    /// The question the dialog asks.
    pub fn question(&self) -> &'static str {
        match self {
            Self::Quit => "Save changes before closing?",
            Self::Perform(r) if r.action == "code.close" => "Save this file before closing it?",
            Self::Perform(_) => "Save the scene first?",
        }
    }

    /// The request that goes on without saving.
    pub fn without_saving(&self) -> Option<ActionRequest> {
        match self {
            Self::Quit => None,
            Self::Perform(r) => {
                let mut r = r.clone();
                let key = match r.action.as_str() {
                    "code.close" => "force",
                    _ => "discard",
                };
                r.args[key] = Value::Bool(true);
                Some(r)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OpenSchema;
    use quasar_scene::Scene;

    fn editor(root: &std::path::Path) -> Editor {
        let mut e = Editor::new(Scene::new("s"), std::sync::Arc::new(OpenSchema), root).unwrap();
        e.set_project_root(Some(root.to_path_buf()));
        crate::code::install(&mut e).unwrap();
        install(&mut e).unwrap();
        e
    }

    #[test]
    fn lists_and_saves_everything() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn a() {}\n").unwrap();
        let mut e = editor(dir.path());
        assert_eq!(e.unsaved(), []);
        let mut act = |name: &str, args| e.perform(ActionRequest::new(name, args));
        act("node.create", json!({"id": "n", "components": {}})).unwrap();
        act("code.open", json!({"path": "a.rs"})).unwrap();
        act(
            "code.write",
            json!({"path": "a.rs", "text": "fn b() {}\n", "save": false}),
        )
        .unwrap();
        let names = |e: &Editor| e.unsaved().iter().map(Unsaved::title).collect::<Vec<_>>();
        assert_eq!(names(&e), ["the new scene (it has no file yet)", "a.rs"]);
        // The scene has no file: that is an error, the code is saved.
        let error = e.save_everything().unwrap_err();
        assert!(error.contains("no file yet"), "{error}");
        assert_eq!(e.unsaved().len(), 1);
        e.perform(ActionRequest::new(
            "scene.save",
            json!({"path": "s.scene.json"}),
        ))
        .unwrap();
        assert_eq!(e.unsaved(), []);
        let text = std::fs::read_to_string(dir.path().join("a.rs")).unwrap();
        assert_eq!(text, "fn b() {}\n");
    }

    #[test]
    fn each_step_asks_only_for_what_it_loses() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "").unwrap();
        let mut e = editor(dir.path());
        e.perform(ActionRequest::new("code.open", json!({"path": "a.rs"})))
            .unwrap();
        e.perform(ActionRequest::new(
            "code.write",
            json!({"path": "a.rs", "text": "//", "save": false}),
        ))
        .unwrap();
        let ask = |name: &str, args| Leaving::Perform(ActionRequest::new(name, args));
        assert_eq!(Leaving::Quit.loses(&e).len(), 1);
        // The code files stay open when another scene opens.
        assert_eq!(ask("scene.new", json!({})).loses(&e), []);
        let close = ask("code.close", json!({"path": "a.rs"}));
        assert_eq!(close.loses(&e).len(), 1);
        e.perform(close.without_saving().unwrap()).unwrap();
        assert_eq!(e.unsaved(), []);
    }
}
