//! Building a project's own editor and starting it.
use crate::code::{Severity, workspace::Problem};
use quasar_process::{Run, Running, Stream};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The package name of the project's editor (`editor/Cargo.toml`).
pub fn editor_package(root: &Path) -> Result<String, String> {
    let path = root.join("editor/Cargo.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    // The `name` of the `[package]` table.
    let mut in_package = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "name"
        {
            return Ok(value.trim().trim_matches('"').to_owned());
        }
    }
    Err(format!("{}: no package name", path.display()))
}

/// What a running [`EditorBuild`] reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildEvent {
    /// A line of Cargo's progress (`Compiling quasar-ui v0.2.31`).
    Line(String),
    /// How many of all the crates are done.
    Progress { done: usize, total: usize },
    /// The editor built: its executable.
    Built(PathBuf),
    /// It did not build. `problems` are the mistakes in the project's code.
    Failed {
        message: String,
        problems: Vec<Problem>,
    },
}

/// `cargo build` of a project's editor in the background. Dropping it stops
/// cargo and the compilers it started.
pub struct EditorBuild {
    pub root: PathBuf,
    lines: std::sync::mpsc::Receiver<String>,
    run: Option<Running>,
}

impl EditorBuild {
    /// Starts building the editor of the project at `root`.
    pub fn start(root: &Path) -> Result<Self, String> {
        let package = editor_package(root)?;
        let mut cargo = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        cargo
            .args(["build", "-p", &package, "--message-format=json"])
            // The lines are shown as they are, and the bar is read.
            .env("CARGO_TERM_COLOR", "never")
            .env("CARGO_TERM_PROGRESS_WHEN", "always")
            .env("CARGO_TERM_PROGRESS_WIDTH", "80")
            .current_dir(root);
        let (tx, lines) = std::sync::mpsc::channel();
        let run = Run::new(cargo)
            .on_line(move |stream, line| {
                if stream == Stream::Err {
                    if !line.trim().is_empty() {
                        let _ = tx.send(line.trim_end().to_owned());
                    }
                } else if let Some(text) = diagnostic_text(line) {
                    for line in text.lines() {
                        let _ = tx.send(line.to_owned());
                    }
                }
            })
            .start()
            .map_err(|e| format!("cargo: {e}"))?;
        Ok(Self {
            root: root.to_path_buf(),
            lines,
            run: Some(run),
        })
    }

    /// Events since the last call. A failed build ends with `Failed`.
    pub fn poll(&mut self) -> Vec<BuildEvent> {
        // Looked at first: every line is there once the build has ended.
        let done = self.run.as_ref().and_then(Running::finished).map(|done| {
            if !done.success() {
                let mut problems = crate::code::build::parse_messages(&self.root, &done.out_text());
                problems.retain(|p| p.diagnostic.severity == Severity::Error);
                return BuildEvent::Failed {
                    message: format!("cargo build {done}; see the output above"),
                    problems,
                };
            }
            match built_editor(&self.root, &done.out_text()) {
                Some(exe) => BuildEvent::Built(exe),
                None => BuildEvent::Failed {
                    message: "the project's editor package has no program".into(),
                    problems: Vec::new(),
                },
            }
        });
        let mut out: Vec<BuildEvent> = self.lines.try_iter().filter_map(progress_line).collect();
        if let Some(done) = done {
            self.run = None;
            out.push(done);
        }
        out
    }

    /// Waits for the build, passing each event to `on_event`; the executable.
    pub fn wait(mut self, mut on_event: impl FnMut(&BuildEvent)) -> Result<PathBuf, String> {
        loop {
            for event in self.poll() {
                on_event(&event);
                match event {
                    BuildEvent::Built(exe) => return Ok(exe),
                    BuildEvent::Failed { message, .. } => return Err(message),
                    BuildEvent::Line(_) | BuildEvent::Progress { .. } => {}
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }

    /// Stops the build.
    pub fn cancel(&mut self) {
        self.run = None;
    }
}

/// A mistake or a warning as people read it, from one of cargo's messages.
fn diagnostic_text(line: &str) -> Option<String> {
    if !line.contains("\"compiler-message\"") {
        return None;
    }
    let message: serde_json::Value = serde_json::from_str(line).ok()?;
    Some(message["message"]["rendered"].as_str()?.to_owned())
}

/// What a line of Cargo's says; none for a bar without numbers.
fn progress_line(line: String) -> Option<BuildEvent> {
    let text = line.trim_start();
    // Said again for every few bytes.
    if text.starts_with("Downloading ") && text.contains("remaining bytes") {
        return None;
    }
    if !["Building [", "Fetch [", "Updating ["]
        .iter()
        .any(|bar| text.starts_with(bar))
    {
        return Some(BuildEvent::Line(line));
    }
    // `Building [==>    ] 12/340: serde, syn`
    let (_, rest) = text.strip_prefix("Building [")?.split_once("] ")?;
    let (done, rest) = rest.split_once('/')?;
    let total = rest.split(':').next()?;
    Some(BuildEvent::Progress {
        done: done.trim().parse().ok()?,
        total: total.trim().parse().ok()?,
    })
}

/// The editor's program, from cargo's messages.
fn built_editor(root: &Path, messages: &str) -> Option<PathBuf> {
    let editor = std::fs::canonicalize(root.join("editor/Cargo.toml")).ok()?;
    messages
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact")
        .filter(|m| {
            let manifest = m["manifest_path"].as_str();
            manifest
                .and_then(|m| std::fs::canonicalize(m).ok())
                .as_ref()
                == Some(&editor)
        })
        .filter_map(|m| m["executable"].as_str().map(PathBuf::from))
        .next_back()
}

/// The environment variable that names a file the editor makes when its
/// window shows the project.
pub const READY_FILE: &str = "QUASAR_EDITOR_READY";

/// An editor that was started in a process of its own (it outlives the
/// launcher).
pub struct StartedEditor {
    child: std::process::Child,
    ready: PathBuf,
    since: std::time::Instant,
    /// What it says on standard error: `.quasar/editor.log` in the project.
    pub log: PathBuf,
}

/// How long a started editor may take to show its window. Editors of older
/// releases don't say when they do.
const STARTING: std::time::Duration = std::time::Duration::from_secs(8);

impl StartedEditor {
    /// Starts the built editor `exe` in the project at `root`.
    pub fn start(exe: &Path, root: &Path) -> Result<Self, String> {
        let dir = root.join(".quasar");
        let (log, ready) = (dir.join("editor.log"), dir.join("editor.ready"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let _ = std::fs::remove_file(&ready);
        let errors = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        let child = Command::new(exe)
            .current_dir(root)
            .env(READY_FILE, &ready)
            .stderr(errors)
            .spawn()
            .map_err(|e| format!("{}: {e}", exe.display()))?;
        Ok(Self {
            child,
            ready,
            since: std::time::Instant::now(),
            log,
        })
    }

    /// Whether its window is open. An error when it stopped before that,
    /// with the last of what it said.
    pub fn poll(&mut self) -> Result<bool, String> {
        if self.ready.is_file() {
            let _ = std::fs::remove_file(&self.ready);
            return Ok(true);
        }
        match self.child.try_wait() {
            // Closed again at once.
            Ok(Some(status)) if status.success() => Ok(true),
            Ok(Some(_)) => {
                let text = std::fs::read_to_string(&self.log).unwrap_or_default();
                let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
                let from = lines.len().saturating_sub(12);
                Err(lines[from..].join("\n"))
            }
            _ => Ok(self.since.elapsed() > STARTING),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cargos_bar() {
        let read = |line: &str| progress_line(line.to_owned());
        assert_eq!(
            read("    Building [=====>     ] 12/340: serde, syn(build)"),
            Some(BuildEvent::Progress {
                done: 12,
                total: 340
            })
        );
        assert_eq!(read("    Building [      ] "), None);
        let line = "   Compiling serde v1.0.0";
        assert_eq!(read(line), Some(BuildEvent::Line(line.into())));
    }

    #[cfg(unix)]
    #[test]
    fn an_editor_that_stops_at_once_says_why() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("editor");
        std::fs::write(&exe, "#!/bin/sh\necho no such scene >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let end = |editor: &mut StartedEditor| loop {
            match editor.poll() {
                Ok(false) => std::thread::sleep(std::time::Duration::from_millis(10)),
                end => return end,
            }
        };
        // While another test starts a program, that one may still hold the
        // file that was just written, and Linux runs no file that is open.
        let start = || loop {
            match StartedEditor::start(&exe, dir.path()) {
                Err(e) if e.contains("Text file busy") => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                started => return started.unwrap(),
            }
        };
        let mut editor = start();
        assert_eq!(end(&mut editor), Err("no such scene".into()));
        std::fs::write(&exe, "#!/bin/sh\ntouch $QUASAR_EDITOR_READY\nsleep 1\n").unwrap();
        let mut editor = start();
        assert_eq!(end(&mut editor), Ok(true));
    }

    /// The real cargo on a stand-in editor.
    #[test]
    fn building_a_projects_editor() {
        let dir = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("Cargo.toml", "[workspace]\nmembers = [\"editor\"]\n");
        write(
            "editor/Cargo.toml",
            "[package]\nname = \"toy-editor\"\nedition = \"2024\"\n[[bin]]\nname = \"toy\"\npath = \"main.rs\"\n",
        );
        write("editor/main.rs", "fn main() {}");
        let build = || {
            let mut lines = String::new();
            let built = EditorBuild::start(dir.path()).unwrap().wait(|e| {
                if let BuildEvent::Line(line) = e {
                    lines += &format!("{line}\n");
                }
            });
            (built, lines)
        };
        let (built, lines) = build();
        assert!(built.unwrap().is_file());
        assert!(lines.contains("Compiling toy-editor"), "{lines}");
        write("editor/main.rs", "fn main() { oops() }");
        let mut failing = EditorBuild::start(dir.path()).unwrap();
        let problems = loop {
            let end = failing.poll().into_iter().find_map(|e| match e {
                BuildEvent::Failed { problems, .. } => Some(problems),
                BuildEvent::Built(_) => panic!("it has a mistake"),
                _ => None,
            });
            match end {
                Some(problems) => break problems,
                None => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        };
        assert!(problems[0].path.ends_with("editor/main.rs"), "{problems:?}");
        let (built, lines) = build();
        assert!(built.unwrap_err().contains("ended with"), "no old program");
        assert!(lines.contains("cannot find function `oops`"), "{lines}");
    }
}
