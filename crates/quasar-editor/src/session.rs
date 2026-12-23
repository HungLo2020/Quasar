//! What the editor comes back with: the scene that was open, the selection,
//! the camera, the layout of the panels, the open code files and where the
//! window was.
//!
//! The window writes it to `.quasar/session.json` in the project while it
//! is open and when it closes, and the next `cargo editor` starts from it
//! (`reopen = false` in the [preferences](crate::prefs) turns that off, and
//! `--scene` opens that scene instead). While the window is open it also has
//! the unsaved text of code files, which a crash would lose; the scene's and
//! the documents' unsaved work is in the recovery copies. [`crate::reload`] uses the same data, with unsaved
//! changes, to continue in a rebuilt editor.
use crate::Editor;
use quasar_storage::FileVersion;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};

/// Everything the editor reopens with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Editor state: scene path, selection, camera, layout, panels.
    pub state: crate::EditorState,
    /// The scene's text when it had unsaved changes (after a reload).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsaved_scene: Option<String>,
    /// What the scene's file held when those changes were made to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_base: Option<FileVersion>,
    /// Documents whose unsaved changes are in their recovery copies (after
    /// a reload).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub documents: Vec<String>,
    /// Start the game when the window is open (after a reload).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub play: bool,
    /// Open code files, relative to the project, with their cursors.
    pub code: Vec<OpenFile>,
    /// The code file shown, relative to the project.
    pub active: Option<String>,
    /// Where the window was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowPlace>,
}

/// An open code file and its cursor (1-based).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OpenFile {
    pub path: String,
    pub line: usize,
    pub col: usize,
    /// Its text when that is not saved, up to [`MAX_UNSAVED`] bytes.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub unsaved: Option<String>,
    /// What the file held when the text was changed; `None` when there was
    /// no file.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub base: Option<FileVersion>,
}

/// The largest unsaved code file the session keeps.
pub const MAX_UNSAVED: usize = 1 << 20;

/// Where the window is on the screen, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// The window's place, kept on the editor by the window.
#[derive(Default)]
struct Place(Option<WindowPlace>);

/// Tells the session where the window is.
pub fn set_window(editor: &mut Editor, place: WindowPlace) {
    editor.set_extension(Place(Some(place)));
}

/// Where the window was when the session was written, for the window to go
/// there.
pub fn window(editor: &Editor) -> Option<WindowPlace> {
    editor.extension::<Place>()?.0
}

/// The project's session file.
pub fn file(root: &Path) -> PathBuf {
    root.join(".quasar").join("session.json")
}

impl Session {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Writes it to `path`; a crash leaves the previous file.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::docs::save(path, text.as_bytes())
    }

    /// Only what a later start of the editor should find again: no play
    /// mode, no unsaved work, and none of what the preferences and the
    /// project decide.
    fn for_later(mut self) -> Self {
        let state = &mut self.state;
        state.play = state.play.stopped();
        state.theme.clear();
        state.shortcuts.clear();
        state.filter.clear();
        state.tool = None;
        state.document = None;
        state.level = None;
        self.unsaved_scene = None;
        self.scene_base = None;
        self.documents.clear();
        self.play = false;
        self
    }
}

/// The session of `editor` as data.
pub fn of(editor: &mut Editor) -> Session {
    let unsaved = editor.session().is_dirty();
    let unsaved_scene = unsaved.then(|| editor.scene().to_text());
    let scene_base = editor.scene_file().and_then(|f| f.base().cloned());
    let state = editor.state().clone();
    let window = window(editor);
    let documents = editor.documents();
    let documents = documents.paths().into_iter();
    let documents = documents
        .filter(|p| editor.documents().is_dirty(p))
        .collect();
    let ws = crate::code::workspace(editor);
    let code = ws
        .files
        .iter()
        // What is outside the project is opened from code, not by its path.
        .filter(|f| !f.read_only)
        .map(|f| {
            let p = f.cursor();
            let unsaved = f.is_dirty().then(|| f.text());
            let unsaved = unsaved.filter(|t| t.len() <= MAX_UNSAVED);
            OpenFile {
                path: ws.relative(&f.path),
                line: p.line + 1,
                col: p.col + 1,
                base: f.base().filter(|_| unsaved.is_some()),
                unsaved,
            }
        })
        .collect();
    let active = ws.active_file().filter(|f| !f.read_only);
    let active = active.map(|f| ws.relative(&f.path));
    Session {
        state,
        scene_base: scene_base.filter(|_| unsaved),
        unsaved_scene,
        documents,
        play: false,
        code,
        active,
        window,
    }
}

/// Writes the project's session file for the next start, if it changed from
/// `last`. Returns what it holds now.
pub fn keep(editor: &mut Editor, last: Option<Session>) -> Option<Session> {
    let root = editor.project_root()?.to_path_buf();
    let session = of(editor).for_later();
    if last.as_ref() != Some(&session) {
        // Nothing is lost without it but the arrangement of the window.
        let _ = session.save(&file(&root));
    }
    Some(session)
}

/// Writes the session file for the last time, as the window closes: unsaved
/// text that is left was given up.
pub fn close(editor: &mut Editor) {
    let Some(root) = editor.project_root().map(Path::to_path_buf) else {
        return;
    };
    let mut session = of(editor).for_later();
    for f in &mut session.code {
        f.unsaved = None;
        f.base = None;
    }
    let _ = session.save(&file(&root));
}

/// Unsaved code that an editor of this project left when it stopped without
/// closing, for a start that does not use the rest of the session.
pub fn unsaved_code(root: &Path) -> Vec<OpenFile> {
    let mut code = Session::load(&file(root)).unwrap_or_default().code;
    code.retain(|f| f.unsaved.is_some());
    code
}

/// Opens a code file as it was, with its unsaved text as unsaved changes.
pub fn restore_file(editor: &mut Editor, f: &OpenFile) -> Result<(), String> {
    let (line, col) = (f.line.max(1), f.col.max(1));
    let request = json!({"path": f.path, "line": line, "col": col});
    editor.perform(crate::ActionRequest::new("code.open", request))?;
    if let Some(text) = &f.unsaved
        && let Some(open) = crate::code::workspace(editor).active_file_mut()
        && open.set_text(text)
    {
        open.go_to(crate::code::Pos::new(line - 1, col - 1));
        open.changes_of(f.base.clone());
    }
    Ok(())
}

/// Keeps the unsaved code of an editor without a window for the next start,
/// beside what the last window left in the session file. Returns the files.
pub fn keep_code(editor: &mut Editor) -> Result<Vec<String>, String> {
    let Some(root) = editor.project_root().map(Path::to_path_buf) else {
        return Ok(Vec::new());
    };
    let mut unsaved = of(editor).code;
    unsaved.retain(|f| f.unsaved.is_some());
    let names: Vec<String> = unsaved.iter().map(|f| f.path.clone()).collect();
    if names.is_empty() {
        return Ok(names);
    }
    let path = file(&root);
    let mut session = Session::load(&path).unwrap_or_default();
    session.code.retain(|f| !names.contains(&f.path));
    session.code.extend(unsaved);
    session.save(&path)?;
    Ok(names)
}

/// The project's session, when its scene is still there.
pub fn last(root: &Path) -> Option<Session> {
    let mut session = Session::load(&file(root)).ok()?.for_later();
    session
        .code
        .retain(|f| f.unsaved.is_some() || root.join(&f.path).is_file());
    let scene = session.state.scene_path.as_ref()?;
    scene.is_file().then_some(session)
}

/// Puts `session` back on a freshly opened `editor` (the scene is already
/// loaded). Selection of nodes that no longer exist is dropped, and the
/// editor's theme and shortcuts stay unless the session has its own. Returns
/// the problems found (files that could not be opened).
pub fn restore(editor: &mut Editor, session: &Session) -> Vec<String> {
    let mut problems = Vec::new();
    let now = editor.state().clone();
    let state = editor.state_mut();
    *state = session.state.clone();
    state.scene_path = now.scene_path;
    if state.theme.is_empty() {
        state.theme = now.theme;
    }
    for (chord, line) in now.shortcuts {
        state.shortcuts.entry(chord).or_insert(line);
    }
    let scene = editor.scene().clone();
    editor
        .state_mut()
        .retain_nodes(&crate::xform::Finder::new(&scene, usize::MAX));
    // Play mode does not survive a reload.
    let play = editor.state().play.stopped();
    editor.state_mut().play = play;
    if let Some(place) = session.window {
        set_window(editor, place);
    }
    let mut perform = |path: &str, action: &str, args| {
        if let Err(e) = editor.perform(crate::ActionRequest::new(action, args)) {
            problems.push(format!("{path}: {e}"));
        }
    };
    for path in &session.documents {
        perform(path, "doc.open", json!({"path": path}));
        perform(path, "doc.recover", json!({"path": path}));
    }
    let active = session.active.as_ref();
    let active = active.and_then(|a| session.code.iter().find(|f| &f.path == a));
    for f in session.code.iter().chain(active) {
        if let Err(e) = restore_file(editor, f) {
            problems.push(format!("{}: {e}", f.path));
        }
    }
    editor.state_mut().document = session.state.document.clone();
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_round_trip_and_forget_what_is_not_for_later() {
        let mut s = Session {
            unsaved_scene: Some("{}".into()),
            play: true,
            code: vec![OpenFile {
                path: "lib.rs".into(),
                line: 3,
                col: 1,
                unsaved: None,
                base: None,
            }],
            active: Some("lib.rs".into()),
            ..Default::default()
        };
        s.state.theme = "light".into();
        s.state.selection = vec!["hero".into()];
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path());
        s.save(&path).unwrap();
        assert_eq!(Session::load(&path).unwrap(), s);
        let later = s.clone().for_later();
        assert!(!later.play && later.unsaved_scene.is_none());
        assert!(later.state.theme.is_empty());
        assert_eq!(later.state.selection, s.state.selection);
        assert_eq!(later.code, s.code);
        // Without a scene that is still there, the editor starts afresh.
        assert!(last(dir.path()).is_none());
        let scene = dir.path().join("main.scene.json");
        std::fs::write(&scene, "{}").unwrap();
        std::fs::write(dir.path().join("lib.rs"), "").unwrap();
        s.state.scene_path = Some(scene);
        s.save(&path).unwrap();
        assert_eq!(last(dir.path()), Some(s.for_later()));
    }

    #[test]
    fn unsaved_code_survives_a_crash_but_not_a_normal_close() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
        write("lib.rs", "fn a() {}\n");
        let open = || {
            let scene = quasar_scene::Scene::new("m");
            let schema = std::sync::Arc::new(crate::OpenSchema);
            let mut editor = Editor::new(scene, schema, dir.path()).unwrap();
            editor.set_project_root(Some(dir.path().to_path_buf()));
            crate::code::install(&mut editor).unwrap();
            editor
        };
        let mut editor = open();
        let file = OpenFile {
            path: "lib.rs".into(),
            line: 1,
            col: 4,
            unsaved: Some("fn b() {}\n".into()),
            base: Some(FileVersion::of(b"fn a() {}\n")),
        };
        restore_file(&mut editor, &file).unwrap();
        keep(&mut editor, None);
        // The editor stops here; the next one has the text, not saved.
        let left = unsaved_code(dir.path());
        assert_eq!(left, std::slice::from_ref(&file));
        let mut editor = open();
        restore_file(&mut editor, &left[0]).unwrap();
        let open_file = &crate::code::workspace(&mut editor).files[0];
        assert!(open_file.is_dirty());
        assert_eq!(open_file.text(), "fn b() {}\n");
        let on_disk = std::fs::read_to_string(dir.path().join("lib.rs")).unwrap();
        assert_eq!(on_disk, "fn a() {}\n");
        close(&mut editor);
        assert!(unsaved_code(dir.path()).is_empty());
    }
}
