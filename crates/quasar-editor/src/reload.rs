//! Rebuilding and reopening the editor when the game's code changes.
//!
//! The editor is a binary of the game's own workspace, so it only knows
//! the game's components after it is built again. `editor.reload` (Code >
//! Rebuild and reopen editor, Ctrl+Shift+R, and the `code.component.new`
//! family) saves the open code, builds the editor with Cargo in the
//! background while the window keeps working, then writes the session
//! ([`crate::session`], unsaved edits included) to
//! `.quasar/reload-session.json` and starts the new build on it
//! (`--restore`). A failed build leaves the window open and lists the errors
//! under Code > Problems.
//!
//! The window also notices game code that is newer than the running
//! editor, saved by any program: Play then does the same first and starts
//! the game when the new editor is open (`editor.reload play=true`). A build
//! that comes out the same (only a comment changed, say) opens nothing new.
use crate::Editor;
use crate::newproject::{BuildEvent, EditorBuild};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

/// The reload's progress, kept on the editor.
struct Reload {
    requested: bool,
    /// Start the game once the new code is there.
    play: bool,
    build: Option<EditorBuild>,
    /// The hash of the running editor's file, when the build began.
    running: Option<u64>,
    /// When the build began.
    began: SystemTime,
    /// When the last build that worked began: older code is in this editor.
    fresh: Option<SystemTime>,
    /// The new editor and its session, once the window has closed.
    pending: Option<(PathBuf, PathBuf)>,
    last_scan: Option<Instant>,
    stale: bool,
}

impl Default for Reload {
    fn default() -> Self {
        Self {
            requested: false,
            play: false,
            build: None,
            running: None,
            began: SystemTime::UNIX_EPOCH,
            fresh: None,
            pending: None,
            last_scan: None,
            stale: false,
        }
    }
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
            args: json!({"type": "object", "properties": {
                "play": {"type": "boolean", "description": "start the game with the new code"},
            }}),
            edits_scene: false,
            trial: false,
        },
        |editor, args| {
            if editor.project_root().is_none() {
                return Err("the editor is not in a project".into());
            }
            request(editor);
            reload(editor).play = args["play"] == true;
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
    /// Start the game: its newest code is in this editor already.
    pub play: bool,
    /// The code does not build: the action that opens its first mistake.
    pub mistake: Option<crate::ActionRequest>,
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
        let running = std::env::current_exe().ok().and_then(|e| hash_file(&e));
        match start_build(&root) {
            Ok(b) => {
                let r = reload(editor);
                r.build = Some(b);
                r.running = running;
                r.began = SystemTime::now();
                out.status = Some(if r.play {
                    "building your new code, then playing...".into()
                } else {
                    "rebuilding the editor with your code...".into()
                });
            }
            Err(e) => out.status = Some(format!("reload: {e}")),
        }
        return out;
    }
    if let Some(build) = &mut r.build {
        for event in build.poll() {
            match event {
                BuildEvent::Line(line) => {
                    if line.contains("Blocking waiting") {
                        out.status = Some("waiting for another build to end...".into());
                    }
                }
                BuildEvent::Progress { done, total } => {
                    let then = if r.play { ", then playing" } else { "" };
                    out.status = Some(format!("building your code{then}: {done} of {total}"));
                }
                BuildEvent::Built(exe) => {
                    r.build = None;
                    r.stale = false;
                    r.fresh = Some(r.began);
                    let play = std::mem::take(&mut r.play);
                    if r.running.is_some() && r.running == hash_file(&exe) {
                        crate::code::workspace(editor).set_problems(Vec::new(), "cargo");
                        out.play = play;
                        out.status = Some("the editor is up to date with your code".into());
                        return out;
                    }
                    match save_session(editor, &root, play) {
                        Ok(session) => {
                            reload(editor).pending = Some((exe, session));
                            out.status = Some("reopening the editor...".into());
                            out.reopen = true;
                        }
                        Err(e) => out.status = Some(format!("reload: {e}")),
                    }
                    return out;
                }
                BuildEvent::Failed { message, problems } => {
                    r.build = None;
                    r.play = false;
                    let ws = crate::code::workspace(editor);
                    ws.set_problems(problems, "cargo");
                    let count = ws.error_count().0;
                    let Some(first) = ws.problems.first().cloned() else {
                        out.status = Some(format!("the editor did not rebuild: {message}"));
                        return out;
                    };
                    let path = ws.relative(&first.path);
                    let at = first.diagnostic.start;
                    let more = match count {
                        0 | 1 => String::new(),
                        n => format!(" ({n} mistakes in all)"),
                    };
                    let text = first.diagnostic.message.lines().next().unwrap_or("");
                    out.status = Some(format!(
                        "your code does not build{more}: {path}:{}: {text}",
                        at.line + 1
                    ));
                    out.mistake = Some(crate::ActionRequest::new(
                        "code.open",
                        json!({"path": path, "line": at.line + 1, "col": at.col + 1}),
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
        let stale = code_newer_than_editor(&root, r.fresh);
        if stale && !r.stale {
            out.status =
                Some("the game's code changed: Play (F5) or Ctrl+Shift+R builds it".into());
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

/// Whether playing now would run code that is older than what the person
/// sees: the game's files, saved or not, changed since this editor was
/// built.
pub fn outdated(editor: &mut Editor) -> bool {
    let Some(root) = editor.project_root().map(Path::to_path_buf) else {
        return false;
    };
    let fresh = reload(editor).fresh;
    let code = |u: &crate::unsaved::Unsaved| {
        u.kind == crate::unsaved::UnsavedKind::Code && is_code(&u.path)
    };
    editor.unsaved().iter().any(code) || code_newer_than_editor(&root, fresh)
}

fn is_code(name: &str) -> bool {
    name.ends_with(".rs") || name.ends_with("Cargo.toml")
}

fn hash_file(path: &Path) -> Option<u64> {
    std::fs::read(path)
        .ok()
        .map(|b| crate::docs::hash_bytes(&b))
}

/// Writes the session to `.quasar/reload-session.json` in the project.
fn save_session(editor: &mut Editor, root: &Path, play: bool) -> Result<PathBuf, String> {
    // Changed documents travel as recovery copies.
    editor.act(crate::EditorAction::DocAutosave {})?;
    if let Some(path) = editor.documents().without_copy() {
        return Err(format!(
            "'{path}' has unsaved changes and an earlier recovery copy: save it, or recover or discard the copy"
        ));
    }
    let path = root.join(".quasar").join("reload-session.json");
    let session = crate::session::Session {
        play,
        ..crate::session::of(editor)
    };
    session.save(&path)?;
    Ok(path)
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
/// `target`) is newer than the running editor's executable, and than the
/// start of a build that gave the same editor (`fresh`).
fn code_newer_than_editor(root: &Path, fresh: Option<SystemTime>) -> bool {
    let Some(built) = std::env::current_exe()
        .ok()
        .and_then(|e| e.metadata().ok())
        .and_then(|m| m.modified().ok())
    else {
        return false;
    };
    newest_source(root).is_some_and(|t| t > built.max(fresh.unwrap_or(built)))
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
            } else if is_code(&name)
                && let Ok(t) = e.metadata().and_then(|m| m.modified())
            {
                newest = newest.max(Some(t));
            }
        }
    }
    newest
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
}
