//! Building from the code editor: `cargo check` in the background with
//! its errors as problems (`build.check`), the finished game in a folder
//! of its own (`build.game`), and rustfmt (`code.format`).
use super::view::{CodeEditor, Diagnostic};
use super::workspace::{CodeWorkspace, Problem, workspace};
use super::{Pos, Severity};
use crate::{ActionInfo, Editor};
use quasar_process::{Ended, Finished, Run, Stopper, Stream};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};

/// A running `cargo check` or finished-game build. Dropping it stops cargo
/// and the compilers it started.
pub struct CargoCheck {
    rx: mpsc::Receiver<(Vec<Problem>, String)>,
    cargo: Cargo,
    /// What it does, for the status line.
    what: &'static str,
}

/// What the thread of a build shares with the editor.
#[derive(Clone, Default)]
pub struct Cargo(Arc<Mutex<CargoState>>);

#[derive(Default)]
struct CargoState {
    stopper: Option<Stopper>,
    stopped: bool,
    /// The last line cargo wrote for people: "Compiling pong v0.1.0".
    line: Option<String>,
}

impl Cargo {
    fn state(&self) -> std::sync::MutexGuard<'_, CargoState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Shows what is being done now.
    pub fn tell(&self, line: String) {
        self.state().line = Some(line);
    }

    /// Whether it should end.
    pub fn is_stopped(&self) -> bool {
        self.state().stopped
    }

    fn stop(&self) {
        let mut state = self.state();
        state.stopped = true;
        if let Some(stopper) = &state.stopper {
            stopper.stop();
        }
    }

    /// Runs cargo to its end, with messages for programs on its output.
    fn run(&self, root: &Path, args: &[&str]) -> Result<Finished, String> {
        let mut command = Command::new(cargo());
        // The last line is shown as it is.
        command.env("CARGO_TERM_COLOR", "never");
        command.args(args).current_dir(root);
        let shown = self.clone();
        let run = Run::new(command)
            // A large project has many messages, and a cut one is no JSON.
            .output_limit(256 * 1024 * 1024)
            .on_line(move |stream, line| {
                if stream == Stream::Err && !line.trim().is_empty() {
                    shown.state().line = Some(line.trim().to_owned());
                }
            })
            .start()
            .map_err(|e| format!("cargo could not start: {e}"))?;
        {
            let mut state = self.state();
            if state.stopped {
                run.stopper().stop();
            }
            state.stopper = Some(run.stopper());
        }
        let done = run.wait().clone();
        if done.ended == Ended::Exited {
            Ok(done)
        } else {
            Err(format!("cargo {done}"))
        }
    }
}

impl CargoCheck {
    /// Starts `cargo check --workspace --all-targets` in `root`.
    pub fn start(root: &Path) -> Self {
        let root = root.to_path_buf();
        Self::spawn("cargo check", move |cargo| {
            let started = std::time::Instant::now();
            let out = match cargo.run(
                &root,
                &[
                    "check",
                    "--workspace",
                    "--all-targets",
                    "--message-format=json",
                ],
            ) {
                Ok(out) => out,
                Err(e) => return (Vec::new(), format!("cargo check: {e}")),
            };
            let problems = parse_messages(&root, &out.out_text());
            let count = |severity| {
                problems
                    .iter()
                    .filter(|p| p.diagnostic.severity == severity)
                    .count()
            };
            let (errors, warnings) = (count(Severity::Error), count(Severity::Warning));
            let mut summary = format!(
                "cargo check: {errors} error{}, {warnings} warning{} ({:.1} s)",
                if errors == 1 { "" } else { "s" },
                if warnings == 1 { "" } else { "s" },
                started.elapsed().as_secs_f32()
            );
            if !out.success() && errors == 0 {
                // Cargo itself failed (a bad manifest): show its message.
                summary = format!(
                    "cargo check: {}",
                    first_error(&out).unwrap_or("failed".into())
                );
            }
            (problems, summary)
        })
    }

    /// Starts [`build_game`] in the background.
    pub fn start_game(project: crate::Project, out: PathBuf, assets: Option<MakeAssets>) -> Self {
        Self::spawn(
            "building the finished game",
            move |cargo| match build_game_with(&project, &out, assets.as_ref(), cargo) {
                Ok(built) => (Vec::new(), built.summary()),
                Err(BuildError { message, problems }) => {
                    (problems, format!("build game: {message}"))
                }
            },
        )
    }

    pub(crate) fn spawn(
        what: &'static str,
        work: impl FnOnce(&Cargo) -> (Vec<Problem>, String) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let cargo = Cargo::default();
        let shared = cargo.clone();
        std::thread::Builder::new()
            .name("build".into())
            .spawn(move || {
                let _ = tx.send(work(&shared));
            })
            .expect("spawn a thread");
        Self { rx, cargo, what }
    }

    /// The result once finished.
    pub fn poll(&mut self) -> Option<(Vec<Problem>, String)> {
        self.rx.try_recv().ok()
    }

    /// What cargo is doing, when that changed since the last call.
    pub fn progress(&mut self) -> Option<String> {
        let line = self.cargo.state().line.take()?;
        Some(format!("{}: {line}", self.what))
    }

    /// Stops cargo; the result follows and says so.
    pub fn stop(&self) {
        self.cargo.stop();
    }

    /// Waits for the result (scripts and tests).
    pub fn wait(self) -> (Vec<Problem>, String) {
        self.rx
            .recv()
            .unwrap_or_else(|_| (Vec::new(), "cargo check stopped".into()))
    }
}

impl Drop for CargoCheck {
    fn drop(&mut self) {
        self.cargo.stop();
    }
}

/// The first error cargo wrote for people.
fn first_error(out: &Finished) -> Option<String> {
    let text = out.err_text();
    text.lines()
        .find(|l| l.starts_with("error"))
        .map(str::to_owned)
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
    /// How big the programs and those files are together.
    pub bytes: u64,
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
            "built the game in {} ({}): {} with {} asset and scene files",
            self.dir.display(),
            size(self.bytes),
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

/// Makes the assets of a finished game in the folder of the game, if they
/// aren't only copied: how many files, and their bytes.
pub type MakeAssets =
    Arc<dyn Fn(&crate::Project, &Path, &Cargo) -> Result<(usize, u64), BuildError> + Send + Sync>;

/// Builds the game in release mode and puts it in `out` with the files it
/// needs: the program, the asset folder and the main scene's folder, laid
/// out as in the project. The folder can be moved or copied anywhere.
///
/// It is `cargo build --release` plus a copy, so a project can do the same
/// without the editor. Files already in `out` are replaced, never deleted.
/// In a project with a `cook.toml`, `assets` makes the assets.
pub fn build_game(
    project: &crate::Project,
    out: &Path,
    assets: Option<&MakeAssets>,
) -> Result<BuiltGame, BuildError> {
    build_game_with(project, out, assets, &Cargo::default())
}

fn build_game_with(
    project: &crate::Project,
    out: &Path,
    make_assets: Option<&MakeAssets>,
    cargo: &Cargo,
) -> Result<BuiltGame, BuildError> {
    let root = project.root.as_path();
    let make_assets = match (root.join("cook.toml").exists(), make_assets) {
        (false, _) => None,
        (true, Some(make)) => Some(make),
        (true, None) => {
            let why = "the project has a cook.toml, but this editor can't cook: give it Quasar's feature `cook`";
            return Err(why.to_owned().into());
        }
    };
    // The whole folder of scenes, also when the first one is deeper in it,
    // but never a folder of code.
    let above = project.main_scene.ancestors().skip(1);
    let scenes = above
        .take_while(|p| !p.as_os_str().is_empty() && !root.join(p).join("Cargo.toml").exists())
        .last()
        .unwrap_or(Path::new(""));
    let assets = project.assets.as_path();
    let mut folders = vec![assets, scenes];
    folders.retain(|p| !p.as_os_str().is_empty());
    if scenes == assets {
        folders.pop();
    }
    let target = super::workspace::normalize(&std::path::absolute(out).unwrap_or(out.into()));
    let whole =
        |dir: PathBuf| super::workspace::normalize(&std::path::absolute(&dir).unwrap_or(dir));
    let project_dir = whole(root.into());
    for folder in &folders {
        let dir = whole(root.join(folder));
        if project_dir.starts_with(&dir) {
            return Err(format!(
                "'{}' in quasar.toml is the folder with the whole project; the game's files need one of their own, such as 'assets'",
                folder.display()
            )
            .into());
        }
        if target.starts_with(&dir) {
            return Err(format!("build into a new folder, not {}", target.display()).into());
        }
    }
    if target == project_dir {
        return Err(format!("build into a new folder, not {}", target.display()).into());
    }
    let output = cargo.run(root, &["build", "--release", "--message-format=json"])?;
    let text = output.out_text();
    if !output.success() {
        let problems: Vec<_> = parse_messages(root, &text)
            .into_iter()
            .filter(|p| p.diagnostic.severity == Severity::Error)
            .collect();
        let error = first_error(&output).unwrap_or("cargo build --release failed".into());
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
        bytes: 0,
    };
    for program in programs {
        let to = target.join(program.file_name().unwrap_or_default());
        built.bytes += std::fs::copy(&program, &to).map_err(|e| failed(&to, e))?;
        built.programs.push(to);
    }
    for folder in folders {
        let (files, bytes) = match make_assets {
            Some(make) if folder == assets => make(project, &target, cargo)?,
            _ => copy_folder(&root.join(folder), &target.join(folder))?,
        };
        built.files += files;
        built.bytes += bytes;
    }
    if scenes.as_os_str().is_empty() {
        let to = target.join(&project.main_scene);
        built.bytes += std::fs::copy(project.main_scene_path(), &to).map_err(|e| failed(&to, e))?;
        built.files += 1;
    }
    Ok(built)
}

fn size(bytes: u64) -> String {
    let mb = bytes as f64 / 1e6;
    if mb < 10.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{mb:.0} MB")
    }
}

/// Copies a folder's files (hidden ones skipped); how many, and their bytes.
fn copy_folder(from: &Path, to: &Path) -> Result<(usize, u64), String> {
    let failed = |path: &Path, e: std::io::Error| format!("{}: {e}", path.display());
    std::fs::create_dir_all(to).map_err(|e| failed(to, e))?;
    let (mut n, mut bytes) = (0, 0);
    let Ok(entries) = std::fs::read_dir(from) else {
        return Ok((0, 0)); // a project without this folder
    };
    for entry in entries {
        let entry = entry.map_err(|e| failed(from, e))?;
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() {
            let (files, size) = copy_folder(&path, &to)?;
            n += files;
            bytes += size;
        } else {
            bytes += std::fs::copy(&path, &to).map_err(|e| failed(&to, e))?;
            n += 1;
        }
    }
    Ok((n, bytes))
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
    let mut rustfmt = Command::new("rustfmt");
    rustfmt
        .args(["--edition", "2024", "--emit", "stdout", "--quiet"])
        .current_dir(file.path.parent().unwrap_or(Path::new(".")));
    // Saving waits for this, so it may not take for ever.
    let out = Run::new(rustfmt)
        .input(file.text())
        .time_limit(std::time::Duration::from_secs(20))
        .run()
        .map_err(|e| {
            format!("rustfmt could not start ({e}); install it with `rustup component add rustfmt`")
        })?;
    if out.ended != Ended::Exited || out.cut {
        return Err(format!("rustfmt {out}"));
    }
    if !out.success() {
        let err = out.err_text();
        return Err(format!(
            "rustfmt: {}",
            err.lines()
                .find(|l| l.starts_with("error"))
                .unwrap_or("the file does not parse")
        ));
    }
    Ok(file.set_text(&out.out_text()))
}

pub(super) fn install(editor: &mut Editor) -> Result<(), String> {
    editor.register_action(
        ActionInfo::new(
            "build.check",
            "Runs cargo check on the project in the background (saving changed files first); errors appear as problems. wait=true waits and returns them",
            json!({"type": "object", "properties": {"wait": {"type": "boolean"}}}), false),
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
        ActionInfo::new(
            "build.game",
            "Builds the finished game (cargo build --release) into a folder that runs anywhere: the program with its assets and scenes. In a project with a cook.toml the assets are cooked. Runs in the background; wait=true waits and returns the folder and programs",
            json!({"type": "object", "properties": {
                "out": {"type": "string", "description": "the folder, from the project root (default dist)"},
                "wait": {"type": "boolean"}
            }}), false),
        |editor, args| {
            let root = editor.project_root().ok_or("the editor is not in a project")?;
            let project = crate::Project::load(root)?;
            let out = root.join(args["out"].as_str().unwrap_or("dist"));
            let assets = editor.extension::<MakeAssets>().cloned();
            let ws: &mut CodeWorkspace = workspace(editor);
            ws.save_all()?;
            ws.built = Some(out.clone());
            if args["wait"].as_bool().unwrap_or(false) {
                let built = build_game(&project, &out, assets.as_ref());
                let built = built.map_err(|e| e.message)?;
                ws.build_status = built.summary();
                return Ok(json!({"dir": built.dir, "programs": built.programs, "files": built.files}));
            }
            ws.build = Some(CargoCheck::start_game(project, out, assets));
            ws.build_status = "building the finished game...".into();
            ws.touch();
            Ok(Value::Null)
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "build.stop",
            "Stops the cargo check or game build that runs in the background",
            json!({"type": "object"}),
            false,
        ),
        |editor, _| {
            let ws: &mut CodeWorkspace = workspace(editor);
            let build = ws.build.as_ref().ok_or("nothing is being built")?;
            build.stop();
            Ok(Value::Null)
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "code.format",
            "Formats a Rust file with rustfmt (one undoable edit)",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            false,
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = match args.get("path").and_then(Value::as_str) {
                Some(p) => ws.open(p)?,
                None => ws.active.ok_or("no file is open")?,
            };
            let changed = format_file(&mut ws.files[i])?;
            ws.text_changed(i);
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

    /// The folder that is built into would be copied into itself.
    #[test]
    fn the_whole_project_is_no_asset_folder() {
        let dir = tempfile::tempdir().unwrap();
        for assets in [".", "../"] {
            let toml = format!(
                "name = \"x\"\nmain_scene = \"scenes/a.scene.json\"\nassets = \"{assets}\"\n"
            );
            std::fs::write(dir.path().join("quasar.toml"), toml).unwrap();
            let project = crate::Project::load(dir.path()).unwrap();
            let refused = build_game(&project, &dir.path().join("dist"), None).unwrap_err();
            assert!(refused.message.contains("quasar.toml"), "{refused:?}");
        }
    }

    /// Cargo waits for the project's build script, which never ends.
    #[cfg(target_os = "linux")]
    #[test]
    fn stopping_a_check_stops_cargo_and_what_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| std::fs::write(dir.path().join(file), text).unwrap();
        write(
            "Cargo.toml",
            "[package]\nname = \"slow\"\nedition = \"2024\"\n[lib]\npath = \"lib.rs\"\n",
        );
        write("lib.rs", "");
        write(
            "build.rs",
            r#"fn main() {
                std::fs::write("pid.new", std::process::id().to_string()).unwrap();
                std::fs::rename("pid.new", "pid").unwrap();
                std::thread::sleep(std::time::Duration::from_secs(1000));
            }"#,
        );
        let wait_for = |what: &str, done: &dyn Fn() -> bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !done() {
                assert!(std::time::Instant::now() < until, "{what}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        for drop_it in [false, true] {
            let pid = dir.path().join("pid");
            let _ = std::fs::remove_file(&pid);
            let mut check = CargoCheck::start(dir.path());
            wait_for("the build script did not start", &|| pid.exists());
            let running = format!("/proc/{}/stat", std::fs::read_to_string(&pid).unwrap());
            assert!(Path::new(&running).exists());
            assert!(check.progress().unwrap().contains("slow"));
            if drop_it {
                drop(check);
            } else {
                check.stop();
                assert_eq!(check.wait().1, "cargo check: cargo was cancelled");
            }
            wait_for("the build script still runs", &|| {
                // Ended, or a zombie nobody has waited for yet.
                std::fs::read_to_string(&running).map_or(true, |s| s.contains(") Z "))
            });
        }
    }
}
