//! Rebuilding and reopening the editor when the game's code changes.
//!
//! The editor is a binary of the game's own workspace, so it only knows
//! the game's components after it is built again. `editor.reload` (Code >
//! Rebuild and reopen editor, Ctrl+Shift+R, and the `code.component.new`
//! family) saves the open code, builds the editor with Cargo in the
//! background while the window keeps working, then writes the session (the
//! scene, unsaved edits included, the selection, camera, layout and open
//! code files) to `.quasar/reload-session.json` and starts the new build
//! on it (`--restore`). A failed build leaves the window open and lists the
//! errors under Code > Problems.
//!
//! The window also notices game code that is newer than the running
//! editor (saved by any program) and says so on the status line.
use crate::Editor;
use crate::newproject::{BuildEvent, EditorBuild};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

/// Everything the editor reopens with after a reload.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Editor state: scene path, selection, camera, layout, panels.
    pub state: crate::EditorState,
    /// The scene's text when it had unsaved changes.
    pub unsaved_scene: Option<String>,
    /// Open code files, relative to the project, with their cursors.
    pub code: Vec<OpenFile>,
    /// The code file shown, relative to the project.
    pub active: Option<String>,
}

/// An open code file and its cursor (1-based).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OpenFile {
    pub path: String,
    pub line: usize,
    pub col: usize,
}

/// The reload's progress, kept on the editor.
#[derive(Default)]
struct Reload {
    requested: bool,
    build: Option<EditorBuild>,
    /// The new editor and its session, once the window has closed.
    pending: Option<(PathBuf, PathBuf)>,
    last_scan: Option<Instant>,
    stale: bool,
}

fn reload(editor: &mut Editor) -> &mut Reload {
    if editor.extension::<Reload>().is_none() {
        editor.set_extension(Reload::default());
    }
    editor.extension_mut::<Reload>().expect("just set")
}

/// Asks the window to rebuild and reopen the editor. Without a window
/// (the command line, an agent over MCP) nothing reopens: the next start
/// of the editor uses the new code.
pub fn request(editor: &mut Editor) {
    reload(editor).requested = true;
}

/// Registers `editor.reload`.
pub fn install(editor: &mut Editor) -> Result<(), String> {
    editor.register_action(
        crate::ActionInfo {
            name: "editor.reload".into(),
            description: "Rebuilds the editor with the game's current code and reopens the window with the same scene, selection, camera, layout and open files".into(),
            args: json!({"type": "object", "properties": {}}),
            edits_scene: false,
        },
        |editor, _| {
            if editor.project_root().is_none() {
                return Err("the editor is not in a project".into());
            }
            request(editor);
            Ok(json!({"requested": true}))
        },
    )
}

/// What [`poll`] found.
#[derive(Debug, Default)]
pub struct Polled {
    /// A new status line.
    pub status: Option<String>,
    /// The new editor is built: close the window and call [`relaunch`].
    pub reopen: bool,
}

/// Drives a requested reload; call once per window frame (cheap when idle).
pub fn poll(editor: &mut Editor) -> Polled {
    let mut out = Polled::default();
    let Some(root) = editor.project_root().map(Path::to_path_buf) else {
        return out;
    };
    let r = reload(editor);
    if r.requested && r.build.is_none() && r.pending.is_none() {
        r.requested = false;
        if let Err(e) = crate::code::workspace(editor).save_all() {
            out.status = Some(format!("reload: {e}"));
            return out;
        }
        match start_build(&root) {
            Ok(b) => {
                reload(editor).build = Some(b);
                out.status = Some("rebuilding the editor with your code...".into());
            }
            Err(e) => out.status = Some(format!("reload: {e}")),
        }
        return out;
    }
    if let Some(build) = &mut r.build {
        for event in build.poll() {
            match event {
                BuildEvent::Line(line) => {
                    let line = line.trim();
                    if line.starts_with("Compiling") || line.starts_with("Building") {
                        out.status = Some(format!("rebuilding the editor: {line}"));
                    }
                }
                BuildEvent::Built(exe) => {
                    r.build = None;
                    r.stale = false;
                    match save_session(editor, &root) {
                        Ok(session) => {
                            reload(editor).pending = Some((exe, session));
                            out.status = Some("reopening the editor...".into());
                            out.reopen = true;
                        }
                        Err(e) => out.status = Some(format!("reload: {e}")),
                    }
                    return out;
                }
                BuildEvent::Failed(e) => {
                    r.build = None;
                    // `cargo check` fills Code > Problems with the errors.
                    let _ = editor.perform(crate::ActionRequest::new("build.check", json!({})));
                    out.status = Some(format!(
                        "the editor did not rebuild ({e}); see Code > Problems"
                    ));
                    return out;
                }
            }
        }
        return out;
    }
    // About every two seconds: is the game's code newer than this editor?
    if r.last_scan.is_none_or(|t| t.elapsed().as_secs_f32() >= 2.0) {
        r.last_scan = Some(Instant::now());
        let stale = code_newer_than_editor(&root);
        if stale && !r.stale {
            out.status = Some(
                "the game's code changed: Code > Rebuild and reopen editor (Ctrl+Shift+R) to use it here".into(),
            );
        }
        r.stale = stale;
    }
    out
}

/// Whether a reload is building.
pub fn building(editor: &Editor) -> bool {
    editor
        .extension::<Reload>()
        .is_some_and(|r| r.build.is_some())
}

fn start_build(root: &Path) -> Result<EditorBuild, String> {
    // Windows can't replace a running program, but it can rename one.
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        let old = exe.with_extension("old.exe");
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&exe, &old);
    }
    EditorBuild::start(root)
}

/// Whether a source file of the game (`*.rs`, `Cargo.toml` outside
/// `target`) is newer than the running editor's executable.
fn code_newer_than_editor(root: &Path) -> bool {
    let Some(built) = std::env::current_exe()
        .ok()
        .and_then(|e| e.metadata().ok())
        .and_then(|m| m.modified().ok())
    else {
        return false;
    };
    newest_source(root).is_some_and(|t| t > built)
}

fn newest_source(root: &Path) -> Option<SystemTime> {
    let mut newest = None;
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0;
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            seen += 1;
            if seen > 20_000 {
                return newest;
            }
            let p = e.path();
            let name = e.file_name();
            let name = name.to_string_lossy();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if !name.starts_with('.') && name != "target" && name != "assets" {
                    stack.push(p);
                }
            } else if (name.ends_with(".rs") || name == "Cargo.toml")
                && let Ok(t) = e.metadata().and_then(|m| m.modified())
            {
                newest = newest.max(Some(t));
            }
        }
    }
    newest
}

/// The session of `editor` as data.
pub fn session(editor: &mut Editor) -> Session {
    let unsaved_scene = editor
        .session()
        .is_dirty()
        .then(|| editor.scene().to_text());
    let state = editor.state().clone();
    let ws = crate::code::workspace(editor);
    let code = ws
        .files
        .iter()
        .map(|f| {
            let p = f.cursor();
            OpenFile {
                path: ws.relative(&f.path),
                line: p.line + 1,
                col: p.col + 1,
            }
        })
        .collect();
    let active = ws.active.map(|i| ws.relative(&ws.files[i].path));
    Session {
        state,
        unsaved_scene,
        code,
        active,
    }
}

/// Writes the session to `.quasar/reload-session.json` in the project.
pub fn save_session(editor: &mut Editor, root: &Path) -> Result<PathBuf, String> {
    let dir = root.join(".quasar");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join("reload-session.json");
    let text = serde_json::to_string_pretty(&session(editor)).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Reads a session file (and removes it: it is used once).
pub fn load_session(path: &Path) -> Result<Session, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let _ = std::fs::remove_file(path);
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Puts `session` back on a freshly opened `editor` (the scene is already
/// loaded). Selection of nodes that no longer exist is dropped. Returns
/// the problems found (files that could not be opened).
pub fn restore(editor: &mut Editor, session: &Session) -> Vec<String> {
    let mut problems = Vec::new();
    let scene_path = editor.state().scene_path.clone();
    *editor.state_mut() = session.state.clone();
    editor.state_mut().scene_path = scene_path;
    let ids: std::collections::BTreeSet<String> =
        editor.scene().nodes.iter().map(|n| n.id.clone()).collect();
    editor.state_mut().retain_nodes(|id| ids.contains(id));
    // Play mode does not survive a reload.
    let play = editor.state().play.stopped();
    editor.state_mut().play = play;
    let mut open = |path: &str, line: usize, col: usize| {
        let request =
            crate::ActionRequest::new("code.open", json!({"path": path, "line": line, "col": col}));
        if let Err(e) = editor.perform(request) {
            problems.push(format!("{path}: {e}"));
        }
    };
    for f in &session.code {
        open(&f.path, f.line.max(1), f.col.max(1));
    }
    if let Some(active) = &session.active
        && let Some(f) = session.code.iter().find(|f| &f.path == active)
    {
        open(&f.path, f.line.max(1), f.col.max(1));
    }
    problems
}

/// The new editor and its session, after [`poll`] said `reopen`.
pub fn take_pending(editor: &mut Editor) -> Option<(PathBuf, PathBuf)> {
    reload(editor).pending.take()
}

/// The command line for the new editor: this one's arguments, without an
/// earlier `--restore`, plus `--restore SESSION`.
pub fn relaunch_args(current: &[String], session: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = current.iter();
    while let Some(a) = it.next() {
        if a == "--restore" {
            it.next();
        } else {
            out.push(a.clone());
        }
    }
    out.push("--restore".into());
    out.push(session.display().to_string());
    out
}

/// Starts `exe` on `session` in this process's place: on Unix the process
/// becomes the new editor (a terminal or `cargo editor` keeps waiting on
/// it); elsewhere the new editor starts and this one exits.
pub fn relaunch(exe: &Path, session: &Path) -> Result<std::convert::Infallible, String> {
    let current: Vec<String> = std::env::args().skip(1).collect();
    let mut command = std::process::Command::new(exe);
    command.args(relaunch_args(&current, session));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(format!("{}: {}", exe.display(), command.exec()))
    }
    #[cfg(not(unix))]
    {
        let status = command
            .status()
            .map_err(|e| format!("{}: {e}", exe.display()))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relaunch_replaces_restore() {
        let args: Vec<String> = ["gui", "--restore", "old.json", "--remote", "127.0.0.1:1"]
            .map(String::from)
            .into();
        assert_eq!(
            relaunch_args(&args, Path::new("new.json")),
            ["gui", "--remote", "127.0.0.1:1", "--restore", "new.json"]
        );
    }

    #[test]
    fn sessions_round_trip() {
        let s = Session {
            unsaved_scene: Some("{}".into()),
            code: vec![OpenFile {
                path: "game/src/lib.rs".into(),
                line: 3,
                col: 1,
            }],
            active: Some("game/src/lib.rs".into()),
            ..Default::default()
        };
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Session>(&text).unwrap(), s);
    }
}
