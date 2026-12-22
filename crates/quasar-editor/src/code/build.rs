//! Building from the code editor: `cargo check` in the background with
//! its errors as problems (`build.check`), the finished game in a folder
//! of its own (`build.game`), and rustfmt (`code.format`).
use super::buffer::Pos;
use super::view::{CodeCommand, CodeEditor, Diagnostic, ReplaceEdit, Severity};
use super::workspace::{CodeWorkspace, Problem, workspace};
use crate::{ActionInfo, Editor};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// A running `cargo check` or finished-game build.
pub struct CargoCheck {
    rx: mpsc::Receiver<(Vec<Problem>, String)>,
}

impl CargoCheck {
    /// Starts `cargo check --workspace --all-targets` in `root`.
    pub fn start(root: &Path) -> Self {
        let (tx, rx) = mpsc::channel();
        let root = root.to_path_buf();
        std::thread::Builder::new()
            .name("cargo-check".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                let out = std::process::Command::new(cargo())
                    .args([
                        "check",
                        "--workspace",
                        "--all-targets",
                        "--message-format=json",
                    ])
                    .current_dir(&root)
                    .stdin(std::process::Stdio::null())
                    .output();
                let result = match out {
                    Ok(out) => {
                        let text = String::from_utf8_lossy(&out.stdout);
                        let problems = parse_messages(&root, &text);
                        let errors = problems
                            .iter()
                            .filter(|p| p.diagnostic.severity == Severity::Error)
                            .count();
                        let warnings = problems
                            .iter()
                            .filter(|p| p.diagnostic.severity == Severity::Warning)
                            .count();
                        let mut summary = format!(
                            "cargo check: {errors} error{}, {warnings} warning{} ({:.1} s)",
                            if errors == 1 { "" } else { "s" },
                            if warnings == 1 { "" } else { "s" },
                            started.elapsed().as_secs_f32()
                        );
                        if !out.status.success() && errors == 0 {
                            // Cargo itself failed (a bad manifest): show its message.
                            let err = String::from_utf8_lossy(&out.stderr);
                            let line = err
                                .lines()
                                .find(|l| l.starts_with("error"))
                                .unwrap_or("failed");
                            summary = format!("cargo check: {line}");
                        }
                        (problems, summary)
                    }
                    Err(e) => (Vec::new(), format!("cargo check could not start: {e}")),
                };
                let _ = tx.send(result);
            })
            .expect("spawn a thread");
        Self { rx }
    }

    /// Starts [`build_game`] in the background.
    pub fn start_game(project: crate::Project, out: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("build-game".into())
            .spawn(move || {
                let _ = tx.send(match build_game(&project, &out) {
                    Ok(built) => (Vec::new(), built.summary()),
                    Err(BuildError { message, problems }) => {
                        (problems, format!("build game: {message}"))
                    }
                });
            })
            .expect("spawn a thread");
        Self { rx }
    }

    /// The result once finished.
    pub fn poll(&mut self) -> Option<(Vec<Problem>, String)> {
        self.rx.try_recv().ok()
    }

    /// Waits for the result (scripts and tests).
    pub fn wait(self) -> (Vec<Problem>, String) {
        self.rx
            .recv()
            .unwrap_or_else(|_| (Vec::new(), "cargo check stopped".into()))
    }
}

/// The `cargo` to run: `$CARGO` (set when the editor runs under cargo).
pub fn cargo() -> PathBuf {
    std::env::var_os("CARGO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("cargo"))
}

/// A finished game made by [`build_game`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltGame {
    /// The folder to ship.
    pub dir: PathBuf,
    /// The programs in it.
    pub programs: Vec<PathBuf>,
    /// How many asset and scene files were copied.
    pub files: usize,
}

impl BuiltGame {
    /// One line for people.
    pub fn summary(&self) -> String {
        let programs: Vec<_> = self
            .programs
            .iter()
            .filter_map(|p| p.file_name()?.to_str())
            .collect();
        format!(
            "built the game in {}: {} with {} asset and scene files",
            self.dir.display(),
            programs.join(", "),
            self.files
        )
    }
}

/// Why [`build_game`] failed, with the compiler's errors if there were any.
#[derive(Clone, Debug, Default)]
pub struct BuildError {
    pub message: String,
    pub problems: Vec<Problem>,
}

impl From<String> for BuildError {
    fn from(message: String) -> Self {
        Self {
            message,
            problems: Vec::new(),
        }
    }
}

/// Builds the game in release mode and puts it in `out` with the files it
/// needs: the program, the asset folder and the main scene's folder, laid
/// out as in the project. The folder can be moved or copied anywhere.
///
/// It is `cargo build --release` plus a copy, so a project can do the same
/// without the editor. Files already in `out` are replaced, never deleted.
pub fn build_game(project: &crate::Project, out: &Path) -> Result<BuiltGame, BuildError> {
    let root = project.root.as_path();
    let scenes = project.main_scene.parent().unwrap_or(Path::new(""));
    let folders: Vec<&Path> = [project.assets.as_path(), scenes]
        .into_iter()
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    let target = super::workspace::normalize(&std::path::absolute(out).unwrap_or(out.into()));
    for dir in folders.iter().map(|f| root.join(f)).chain([root.into()]) {
        let dir = super::workspace::normalize(&std::path::absolute(&dir).unwrap_or(dir));
        if target == dir || (dir != root && target.starts_with(&dir)) {
            return Err(format!("build into a new folder, not {}", target.display()).into());
        }
    }
    let output = std::process::Command::new(cargo())
        .args(["build", "--release", "--message-format=json"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cargo could not start: {e}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        let problems: Vec<_> = parse_messages(root, &text)
            .into_iter()
            .filter(|p| p.diagnostic.severity == Severity::Error)
            .collect();
        let error = String::from_utf8_lossy(&output.stderr)
            .lines()
            .find(|l| l.starts_with("error"))
            .unwrap_or("cargo build --release failed")
            .to_owned();
        return Err(BuildError {
            message: problems.first().map_or(error, |p| {
                format!(
                    "{}:{}: {}",
                    p.path.display(),
                    p.diagnostic.start.line + 1,
                    p.diagnostic.message
                )
            }),
            problems,
        });
    }
    let editor = std::fs::canonicalize(root.join("editor/Cargo.toml")).ok();
    let programs: Vec<PathBuf> = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|m| {
            let manifest = m["manifest_path"].as_str().map(std::fs::canonicalize);
            m["reason"] == "compiler-artifact"
                && (editor.is_none() || manifest.and_then(Result::ok) != editor)
        })
        .filter_map(|m| m["executable"].as_str().map(PathBuf::from))
        .collect();
    if programs.is_empty() {
        return Err("the project has no program to build".to_owned().into());
    }
    let failed = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    std::fs::create_dir_all(&target).map_err(|e| failed(&target, e))?;
    let mut built = BuiltGame {
        dir: target.clone(),
        programs: Vec::new(),
        files: 0,
    };
    for program in programs {
        let to = target.join(program.file_name().unwrap_or_default());
        std::fs::copy(&program, &to).map_err(|e| failed(&to, e))?;
        built.programs.push(to);
    }
    for folder in folders {
        built.files += copy_folder(&root.join(folder), &target.join(folder))?;
    }
    if scenes.as_os_str().is_empty() {
        let to = target.join(&project.main_scene);
        std::fs::copy(project.main_scene_path(), &to).map_err(|e| failed(&to, e))?;
        built.files += 1;
    }
    Ok(built)
}

/// Copies a folder's files (hidden ones skipped); how many.
fn copy_folder(from: &Path, to: &Path) -> Result<usize, String> {
    let failed = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    std::fs::create_dir_all(to).map_err(|e| failed(to, e))?;
    let mut n = 0;
    let Ok(entries) = std::fs::read_dir(from) else {
        return Ok(0); // a project without this folder
    };
    for entry in entries {
        let entry = entry.map_err(|e| failed(from, e))?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() {
            n += copy_folder(&path, &to)?;
        } else {
            std::fs::copy(&path, &to).map_err(|e| failed(&to, e))?;
            n += 1;
        }
    }
    Ok(n)
}

/// Problems from cargo's JSON messages (files inside `root` only).
pub fn parse_messages(root: &Path, text: &str) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v["reason"] != "compiler-message" {
            continue;
        }
        let m = &v["message"];
        let severity = match m["level"].as_str().unwrap_or("") {
            "error" | "error: internal compiler error" => Severity::Error,
            "warning" => Severity::Warning,
            "note" | "help" => Severity::Info,
            _ => continue,
        };
        let Some(span) = m["spans"]
            .as_array()
            .and_then(|s| s.iter().find(|s| s["is_primary"] == true))
        else {
            continue;
        };
        let file = span["file_name"].as_str().unwrap_or("");
        let path = super::workspace::normalize(&root.join(file));
        if !path.starts_with(super::workspace::normalize(root)) {
            continue;
        }
        let pos = |l: &str, c: &str| {
            Pos::new(
                span[l].as_u64().unwrap_or(1).max(1) as usize - 1,
                span[c].as_u64().unwrap_or(1).max(1) as usize - 1,
            )
        };
        let mut message = m["message"].as_str().unwrap_or("").to_owned();
        if let Some(label) = span["label"].as_str()
            && !label.is_empty()
        {
            message.push_str(": ");
            message.push_str(label);
        }
        let d = Diagnostic {
            start: pos("line_start", "column_start"),
            end: pos("line_end", "column_end"),
            severity,
            message,
            source: "cargo".into(),
        };
        // `--all-targets` reports a lib's warnings once per target.
        if seen.insert((path.clone(), d.start, d.message.clone())) {
            out.push(Problem {
                path,
                diagnostic: d,
            });
        }
    }
    out
}

/// Formats a Rust file's buffer with rustfmt (edition 2024), as one
/// undoable edit that only touches the changed lines.
pub fn format_file(file: &mut CodeEditor) -> Result<bool, String> {
    use std::io::Write;
    let mut child = std::process::Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout", "--quiet"])
        .current_dir(file.path.parent().unwrap_or(Path::new(".")))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| {
            format!("rustfmt could not start ({e}); install it with `rustup component add rustfmt`")
        })?;
    let text = file.buffer.text().replace("\r\n", "\n");
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(text.as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "rustfmt: {}",
            err.lines()
                .find(|l| l.starts_with("error"))
                .unwrap_or("the file does not parse")
        ));
    }
    let formatted = String::from_utf8_lossy(&out.stdout).into_owned();
    let Some(edit) = minimal_edit(&text, &formatted) else {
        return Ok(false);
    };
    file.run(CodeCommand::Replace { edits: vec![edit] });
    Ok(true)
}

/// One edit turning `old` into `new`, replacing only the lines between
/// their common first and last lines.
pub fn minimal_edit(old: &str, new: &str) -> Option<ReplaceEdit> {
    if old == new {
        return None;
    }
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    let mut head = 0;
    while head < a.len() && head < b.len() && a[head] == b[head] {
        head += 1;
    }
    let mut tail = 0;
    while tail < a.len() - head
        && tail < b.len() - head
        && a[a.len() - 1 - tail] == b[b.len() - 1 - tail]
    {
        tail += 1;
    }
    let old_end = a.len() - tail;
    let new_mid = &b[head..b.len() - tail];
    if old_end < a.len() {
        // Replace whole lines head..old_end, up to the next kept line.
        return Some(ReplaceEdit {
            start: Pos::new(head, 0),
            end: Pos::new(old_end, 0),
            text: new_mid.iter().map(|l| format!("{l}\n")).collect(),
        });
    }
    // The change runs to the end of the text.
    let last = a.len() - 1;
    let end = Pos::new(last, a[last].chars().count());
    if head == 0 {
        return Some(ReplaceEdit {
            start: Pos::new(0, 0),
            end,
            text: new_mid.join("\n"),
        });
    }
    let (start, text) = (
        Pos::new(head - 1, a[head - 1].chars().count()),
        new_mid.iter().map(|l| format!("\n{l}")).collect::<String>(),
    );
    Some(ReplaceEdit { start, end, text })
}

fn info(name: &str, description: &str, args: Value) -> ActionInfo {
    ActionInfo {
        name: name.into(),
        description: description.into(),
        args,
        edits_scene: false,
    }
}

pub(super) fn install(editor: &mut Editor) -> Result<(), String> {
    editor.register_action(
        info(
            "build.check",
            "Runs cargo check on the project in the background (saving changed files first); errors appear as problems. wait=true waits and returns them",
            json!({"type": "object", "properties": {"wait": {"type": "boolean"}}}),
        ),
        |editor, args| {
            let ws: &mut CodeWorkspace = workspace(editor);
            ws.save_all()?;
            let check = CargoCheck::start(&ws.root);
            if args["wait"].as_bool().unwrap_or(false) {
                let (problems, summary) = check.wait();
                ws.build_status = summary.clone();
                ws.set_problems(problems, "cargo");
                let (errors, warnings) = ws.error_count();
                return Ok(json!({"summary": summary, "errors": errors, "warnings": warnings}));
            }
            ws.build = Some(check);
            ws.build_status = "cargo check: running...".into();
            ws.touch();
            Ok(Value::Null)
        },
    )?;
    editor.register_action(
        info(
            "build.game",
            "Builds the finished game (cargo build --release) into a folder that runs anywhere: the program with its assets and scenes. Runs in the background; wait=true waits and returns the folder and programs",
            json!({"type": "object", "properties": {
                "out": {"type": "string", "description": "the folder, from the project root (default dist)"},
                "wait": {"type": "boolean"}
            }}),
        ),
        |editor, args| {
            let root = editor.project_root().ok_or("the editor is not in a project")?;
            let project = crate::Project::load(root)?;
            let out = root.join(args["out"].as_str().unwrap_or("dist"));
            let ws: &mut CodeWorkspace = workspace(editor);
            ws.save_all()?;
            if args["wait"].as_bool().unwrap_or(false) {
                let built = build_game(&project, &out).map_err(|e| e.message)?;
                ws.build_status = built.summary();
                return Ok(json!({"dir": built.dir, "programs": built.programs, "files": built.files}));
            }
            ws.build = Some(CargoCheck::start_game(project, out));
            ws.build_status = "building the finished game...".into();
            ws.touch();
            Ok(Value::Null)
        },
    )?;
    editor.register_action(
        info(
            "code.format",
            "Formats a Rust file with rustfmt (one undoable edit)",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = match args.get("path").and_then(Value::as_str) {
                Some(p) => ws.open(p)?,
                None => ws.active.ok_or("no file is open")?,
            };
            let changed = format_file(&mut ws.files[i])?;
            ws.sync_lsp(i);
            ws.touch();
            Ok(json!({"changed": changed}))
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_messages() {
        let root = Path::new("/p");
        let msg = r#"{"reason":"compiler-message","message":{"level":"error","message":"cannot find value `x`","spans":[{"file_name":"game/src/lib.rs","line_start":3,"column_start":5,"line_end":3,"column_end":6,"is_primary":true,"label":"not found"}]}}
{"reason":"compiler-message","message":{"level":"warning","message":"unused","spans":[{"file_name":"/home/.cargo/registry/x.rs","line_start":1,"column_start":1,"line_end":1,"column_end":2,"is_primary":true}]}}
{"reason":"build-finished","success":false}"#;
        let p = parse_messages(root, msg);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].path, PathBuf::from("/p/game/src/lib.rs"));
        assert_eq!(p[0].diagnostic.start, Pos::new(2, 4));
        assert_eq!(p[0].diagnostic.message, "cannot find value `x`: not found");
    }

    #[test]
    fn minimal_edits() {
        let e = minimal_edit("a\nb  \nc\n", "a\nb\nc\n").unwrap();
        assert_eq!(
            (e.start, e.end, e.text.as_str()),
            (Pos::new(1, 0), Pos::new(2, 0), "b\n")
        );
        let mut f = CodeEditor::new("x.rs", "a\nb  \nc\n");
        f.run(CodeCommand::Replace { edits: vec![e] });
        assert_eq!(f.text(), "a\nb\nc\n");
        let e = minimal_edit("x", "x\n").unwrap();
        let mut f = CodeEditor::new("x.rs", "x");
        f.run(CodeCommand::Replace { edits: vec![e] });
        assert_eq!(f.text(), "x\n");
        let mut f = CodeEditor::new("x.rs", "x\ny");
        f.run(CodeCommand::Replace {
            edits: vec![minimal_edit("x\ny", "x").unwrap()],
        });
        assert_eq!(f.text(), "x");
        assert!(minimal_edit("same", "same").is_none());
    }
}
