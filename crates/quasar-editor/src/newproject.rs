//! Making a new game project from one of Quasar's project templates
//! (`templates/game` for 3D and `templates/game2d`, embedded in the editor),
//! so a game starts from an empty folder with one command:
//!
//! ```text
//! quasar-editor new spacegame                 # ./spacegame, Quasar pinned to this editor's release
//! quasar-editor new cavegame --kind 2d        # a 2D platform game to start from
//! quasar-editor new games/spacegame --name space_game --quasar-path ~/src/Quasar
//! ```
//!
//! The template's `mygame` becomes the project's name (`mygame-editor`
//! becomes `<name>-editor`, Rust paths use the name with `-` as `_`), the
//! Quasar dependency is pinned to a release tag (or a branch, or a local
//! checkout) and a git repository is started unless `git` is missing or
//! `no_git` is set. The same function backs the `project.new` action.
use crate::code::{Severity, workspace::Problem};
use quasar_process::{Run, Running, Stream};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The template's files: path in the project, contents.
pub const TEMPLATE: &[(&str, &str)] = &[
    (
        ".cargo/config.toml",
        include_str!("../../../templates/game/.cargo/config.toml"),
    ),
    (
        "Cargo.toml",
        include_str!("../../../templates/game/Cargo.toml"),
    ),
    (
        "README.md",
        include_str!("../../../templates/game/README.md"),
    ),
    (
        "quasar.toml",
        include_str!("../../../templates/game/quasar.toml"),
    ),
    (
        ".gitignore",
        include_str!("../../../templates/game/.gitignore"),
    ),
    ("assets/.gitkeep", ""),
    (
        "editor/Cargo.toml",
        include_str!("../../../templates/game/editor/Cargo.toml"),
    ),
    (
        "editor/src/main.rs",
        include_str!("../../../templates/game/editor/src/main.rs"),
    ),
    (
        "game/Cargo.toml",
        include_str!("../../../templates/game/game/Cargo.toml"),
    ),
    (
        "game/src/lib.rs",
        include_str!("../../../templates/game/game/src/lib.rs"),
    ),
    (
        "game/src/render.rs",
        include_str!("../../../templates/game/game/src/render.rs"),
    ),
    (
        "game/src/components/mod.rs",
        include_str!("../../../templates/game/game/src/components/mod.rs"),
    ),
    (
        "game/src/components/pickup.rs",
        include_str!("../../../templates/game/game/src/components/pickup.rs"),
    ),
    (
        "game/src/components/spin.rs",
        include_str!("../../../templates/game/game/src/components/spin.rs"),
    ),
    (
        "game/src/systems/mod.rs",
        include_str!("../../../templates/game/game/src/systems/mod.rs"),
    ),
    (
        "game/src/systems/spin.rs",
        include_str!("../../../templates/game/game/src/systems/spin.rs"),
    ),
    (
        "game/src/main.rs",
        include_str!("../../../templates/game/game/src/main.rs"),
    ),
    (
        "scenes/main.scene.json",
        include_str!("../../../templates/game/scenes/main.scene.json"),
    ),
];

/// What `templates/game2d` has of its own; the rest is from [`TEMPLATE`].
const TEMPLATE_2D: &[(&str, &[u8])] = &[
    (
        "quasar.toml",
        include_bytes!("../../../templates/game2d/quasar.toml"),
    ),
    (
        "assets/maps/cave.tilemap.json",
        include_bytes!("../../../templates/game2d/assets/maps/cave.tilemap.json"),
    ),
    (
        "assets/maps/main.tilemap.json",
        include_bytes!("../../../templates/game2d/assets/maps/main.tilemap.json"),
    ),
    (
        "assets/maps/tiles.png",
        include_bytes!("../../../templates/game2d/assets/maps/tiles.png"),
    ),
    (
        "assets/sounds/coin.wav",
        include_bytes!("../../../templates/game2d/assets/sounds/coin.wav"),
    ),
    (
        "assets/sounds/jump.wav",
        include_bytes!("../../../templates/game2d/assets/sounds/jump.wav"),
    ),
    (
        "assets/sprites/coin.png",
        include_bytes!("../../../templates/game2d/assets/sprites/coin.png"),
    ),
    (
        "assets/sprites/coin.sprites.json",
        include_bytes!("../../../templates/game2d/assets/sprites/coin.sprites.json"),
    ),
    (
        "assets/sprites/door.png",
        include_bytes!("../../../templates/game2d/assets/sprites/door.png"),
    ),
    (
        "assets/sprites/hero.png",
        include_bytes!("../../../templates/game2d/assets/sprites/hero.png"),
    ),
    (
        "assets/sprites/hero.sprites.json",
        include_bytes!("../../../templates/game2d/assets/sprites/hero.sprites.json"),
    ),
    (
        "game/Cargo.toml",
        include_bytes!("../../../templates/game2d/game/Cargo.toml"),
    ),
    (
        "game/src/components/coin.rs",
        include_bytes!("../../../templates/game2d/game/src/components/coin.rs"),
    ),
    (
        "game/src/components/door.rs",
        include_bytes!("../../../templates/game2d/game/src/components/door.rs"),
    ),
    (
        "game/src/components/mod.rs",
        include_bytes!("../../../templates/game2d/game/src/components/mod.rs"),
    ),
    (
        "game/src/components/player.rs",
        include_bytes!("../../../templates/game2d/game/src/components/player.rs"),
    ),
    (
        "game/src/lib.rs",
        include_bytes!("../../../templates/game2d/game/src/lib.rs"),
    ),
    (
        "game/src/main.rs",
        include_bytes!("../../../templates/game2d/game/src/main.rs"),
    ),
    (
        "game/src/render.rs",
        include_bytes!("../../../templates/game2d/game/src/render.rs"),
    ),
    (
        "game/src/systems/collect.rs",
        include_bytes!("../../../templates/game2d/game/src/systems/collect.rs"),
    ),
    (
        "game/src/systems/go_through.rs",
        include_bytes!("../../../templates/game2d/game/src/systems/go_through.rs"),
    ),
    (
        "game/src/systems/menu.rs",
        include_bytes!("../../../templates/game2d/game/src/systems/menu.rs"),
    ),
    (
        "game/src/systems/mod.rs",
        include_bytes!("../../../templates/game2d/game/src/systems/mod.rs"),
    ),
    (
        "game/src/systems/walk.rs",
        include_bytes!("../../../templates/game2d/game/src/systems/walk.rs"),
    ),
    (
        "game/tests/play.rs",
        include_bytes!("../../../templates/game2d/game/tests/play.rs"),
    ),
    (
        "scenes/cave.scene.json",
        include_bytes!("../../../templates/game2d/scenes/cave.scene.json"),
    ),
    (
        "scenes/main.scene.json",
        include_bytes!("../../../templates/game2d/scenes/main.scene.json"),
    ),
];

/// What a new project starts as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Starter {
    #[default]
    #[serde(rename = "3d")]
    ThreeD,
    #[serde(rename = "2d")]
    TwoD,
}

impl Starter {
    /// Every kind of project there is, for a list to choose from.
    pub const ALL: [Self; 2] = [Self::ThreeD, Self::TwoD];

    /// What the command line and scripts call it.
    pub fn id(self) -> &'static str {
        match self {
            Self::ThreeD => "3d",
            Self::TwoD => "2d",
        }
    }

    /// What it starts with, in a few words.
    pub fn about(self) -> &'static str {
        match self {
            Self::ThreeD => "A small 3D scene with a light and a coin, and 3D physics",
            Self::TwoD => "A small platform game: a player, tile maps, coins and two scenes",
        }
    }

    /// The one with this [`id`](Self::id).
    pub fn from_id(id: &str) -> Result<Self, String> {
        let found = Self::ALL.into_iter().find(|s| s.id() == id);
        found.ok_or_else(|| {
            let all = Self::ALL.map(Self::id).join(" or ");
            format!("'{id}' is no kind of project: it is {all}")
        })
    }

    /// The files of its template: path in the project, contents.
    pub fn files(self) -> Vec<(&'static str, &'static [u8])> {
        let base = TEMPLATE.iter().map(|(path, text)| (*path, text.as_bytes()));
        match self {
            Self::ThreeD => base.collect(),
            Self::TwoD => {
                let shared = |path: &str| {
                    let own = ["game/", "scenes/", "assets/", "quasar.toml"];
                    !own.iter().any(|o| path.starts_with(o))
                };
                let own = TEMPLATE_2D.iter().copied();
                base.filter(|(path, _)| shared(path)).chain(own).collect()
            }
        }
    }
}

/// Where the new project gets Quasar from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuasarSource {
    /// A release tag of the Quasar repository (`v0.2.31`).
    Tag(String),
    /// A branch of the Quasar repository.
    Branch(String),
    /// A local checkout of the Quasar repository.
    Path(PathBuf),
}

impl QuasarSource {
    /// The release this editor was built from.
    pub fn this_release() -> Self {
        Self::Tag(format!("v{}", env!("CARGO_PKG_VERSION")))
    }

    fn dependency(&self) -> String {
        const GIT: &str = "https://github.com/HungLo2020/Quasar";
        match self {
            Self::Tag(tag) => format!("git = \"{GIT}\", tag = \"{}\"", escape(tag)),
            Self::Branch(branch) => format!("git = \"{GIT}\", branch = \"{}\"", escape(branch)),
            Self::Path(path) => {
                let crate_dir = path.join("crates/quasar");
                format!(
                    "path = \"{}\"",
                    escape(&crate_dir.to_string_lossy().replace('\\', "/"))
                )
            }
        }
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// What to make.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewProject {
    /// The folder to make. It may exist if it is empty.
    pub path: PathBuf,
    /// The game's package name; the folder's name when left out.
    #[serde(default)]
    pub name: Option<String>,
    /// Where Quasar comes from; this editor's release when left out.
    #[serde(default)]
    pub quasar: Option<QuasarSource>,
    /// Skip `git init`.
    #[serde(default)]
    pub no_git: bool,
    /// What it starts as; 3D when left out.
    #[serde(default)]
    pub kind: Starter,
}

/// What [`create`] made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Created {
    pub root: PathBuf,
    pub name: String,
    pub files: Vec<String>,
    /// Whether a git repository was started.
    pub git: bool,
}

/// A Cargo package name for a project called `name`: `Space Game` is
/// `space-game`. Lowercase ASCII letters and digits are kept, `_` too, and
/// anything else separates words with `-`. A name that starts with a digit
/// gets `game-` in front. Empty when `name` has no letters or digits.
pub fn package_name(name: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            if gap && !out.is_empty() {
                out.push('-');
            }
            gap = false;
            out.push(c.to_ascii_lowercase());
        } else {
            gap = true;
        }
    }
    let out = out.trim_matches(['-', '_']).to_owned();
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        format!("game-{out}")
    } else {
        out
    }
}

/// Checks a package name: lowercase ASCII letters, digits, `-` and `_`,
/// starting with a letter, and not a Rust keyword once `-` is `_`.
pub fn check_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let first = chars.next().ok_or("the name is empty")?;
    if !first.is_ascii_lowercase() {
        return Err(format!(
            "'{name}': a project name starts with a lowercase letter"
        ));
    }
    if let Some(bad) = name
        .chars()
        .find(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-' || *c == '_'))
    {
        return Err(format!(
            "'{name}': use lowercase letters, digits, '-' and '_' only (found '{bad}')"
        ));
    }
    const KEYWORDS: &[&str] = &[
        "as",
        "async",
        "await",
        "break",
        "const",
        "continue",
        "crate",
        "dyn",
        "else",
        "enum",
        "extern",
        "false",
        "fn",
        "for",
        "gen",
        "if",
        "impl",
        "in",
        "let",
        "loop",
        "match",
        "mod",
        "move",
        "mut",
        "pub",
        "ref",
        "return",
        "self",
        "static",
        "struct",
        "super",
        "trait",
        "true",
        "type",
        "unsafe",
        "use",
        "where",
        "while",
        "abstract",
        "become",
        "box",
        "do",
        "final",
        "macro",
        "override",
        "priv",
        "try",
        "typeof",
        "unsized",
        "virtual",
        "yield",
        "test",
        "core",
        "std",
        "alloc",
        "proc_macro",
        "quasar",
    ];
    if KEYWORDS.contains(&name.replace('-', "_").as_str()) {
        return Err(format!("'{name}' is reserved; pick another name"));
    }
    Ok(())
}

/// The template's text with `mygame` renamed to `name`.
pub fn rename(text: &str, name: &str) -> String {
    let ident = name.replace('-', "_");
    let mut pieces = text.split("mygame");
    let mut out = pieces.next().unwrap_or_default().to_owned();
    for piece in pieces {
        // A path in code; everywhere else the package's name.
        out.push_str(if piece.starts_with("::") {
            &ident
        } else {
            name
        });
        out.push_str(piece);
    }
    out
}

/// Makes the project. Refuses a folder that has files in it.
pub fn create(new: &NewProject) -> Result<Created, String> {
    let root = &new.path;
    // The name as typed is the game's title; the package name is made from
    // it (`Space Game` -> `space-game`).
    let title = match &new.name {
        Some(n) => n.trim().to_owned(),
        None => root
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("{}: give the project a name", root.display()))?
            .to_owned(),
    };
    let name = package_name(&title);
    if name.is_empty() {
        return Err(format!(
            "'{title}': a project name needs at least one letter or digit"
        ));
    }
    check_name(&name)?;
    if root.exists() {
        let mut entries =
            std::fs::read_dir(root).map_err(|e| format!("{}: {e}", root.display()))?;
        if entries.next().is_some() {
            return Err(format!(
                "{} is not empty; a new project needs an empty or new folder",
                root.display()
            ));
        }
    }
    let source = new
        .quasar
        .clone()
        .unwrap_or_else(QuasarSource::this_release);
    if let QuasarSource::Path(path) = &source
        && !path.join("crates/quasar").is_dir()
    {
        return Err(format!(
            "{}: there is no Quasar in that folder",
            path.display()
        ));
    }
    let mut files = Vec::new();
    for (path, bytes) in new.kind.files() {
        let Ok(text) = std::str::from_utf8(bytes) else {
            // A picture or a sound.
            write(root, path, bytes)?;
            files.push(path.to_owned());
            continue;
        };
        let mut text = rename(text, &name);
        if path == "Cargo.toml" {
            text = pin(&text, &source)?;
            if new.kind == Starter::TwoD {
                // Its profile names the physics crates.
                text = text
                    .replace("rapier3d", "rapier2d")
                    .replace("parry3d", "parry2d");
            }
        }
        if path == "README.md" && title != name {
            text = text.replacen(&format!("# {name}"), &format!("# {title}"), 1);
        }
        if path == "game/src/main.rs" && title != name {
            text = text.replacen(
                &format!("title: \"{name}\".into()"),
                &format!("title: \"{}\".into()", escape(&title)),
                1,
            );
        }
        write(root, path, text.as_bytes())?;
        files.push(path.to_owned());
    }
    let git = !new.no_git && git_init(root);
    if git {
        git_first_commit(root);
    }
    Ok(Created {
        root: root.clone(),
        name,
        files,
        git,
    })
}

/// Points the workspace's `quasar` dependency at `source`.
fn pin(cargo_toml: &str, source: &QuasarSource) -> Result<String, String> {
    let mut out = String::with_capacity(cargo_toml.len() + 64);
    let mut done = false;
    for line in cargo_toml.lines() {
        if !done && line.starts_with("quasar = {") {
            let rest = line
                .split_once("default-features")
                .map(|(_, r)| format!("default-features{r}"))
                .ok_or("the template's quasar dependency has no default-features")?;
            out.push_str(&format!("quasar = {{ {}, {rest}", source.dependency()));
            done = true;
        } else if line.starts_with("# Pin a release") {
            out.push_str("# Where Quasar comes from: a release tag, a branch or a local checkout.");
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    if !done {
        return Err("the template's Cargo.toml has no quasar dependency".into());
    }
    Ok(out)
}

fn write(root: &Path, rel: &str, contents: &[u8]) -> Result<(), String> {
    let path = root.join(rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, contents).map_err(|e| format!("{}: {e}", path.display()))
}

/// Runs git in the project; whether it did what it was told.
fn git(root: &Path, args: &[&str]) -> bool {
    let mut command = Command::new("git");
    command.args(args).current_dir(root);
    // The user's own hooks and signing can ask a question nobody sees.
    Run::new(command)
        .time_limit(std::time::Duration::from_secs(60))
        .run()
        .is_ok_and(|done| done.success())
}

fn git_init(root: &Path) -> bool {
    git(root, &["init", "-q"])
}

/// Commits the new project, so the first change shows as a diff. Skipped
/// quietly when git has no user name and email set up.
fn git_first_commit(root: &Path) -> bool {
    git(root, &["add", "-A"]) && git(root, &["commit", "-q", "-m", "New Quasar project"])
}

/// The person's own configuration folder for Quasar's tools
/// (`$XDG_CONFIG_HOME/quasar`, `~/.config/quasar` or `%APPDATA%\quasar`;
/// `QUASAR_CONFIG_DIR` is one to use instead).
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("QUASAR_CONFIG_DIR") {
        return Some(dir.into());
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("quasar"))
}

/// The project list the launcher shows, kept in the user's config folder
/// (`projects.json` in [`config_dir`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentProjects {
    /// Most recently opened first.
    pub projects: Vec<PathBuf>,
}

impl RecentProjects {
    /// The default file.
    pub fn default_path() -> Option<PathBuf> {
        Some(config_dir()?.join("projects.json"))
    }

    /// Reads the list; a missing or unreadable file is an empty list.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::docs::save(path, (text + "\n").as_bytes())
    }

    /// Puts `root` first (once).
    pub fn touch(&mut self, root: &Path) {
        self.projects.retain(|p| p != root);
        self.projects.insert(0, root.to_path_buf());
        self.projects.truncate(32);
    }

    pub fn remove(&mut self, root: &Path) -> bool {
        let before = self.projects.len();
        self.projects.retain(|p| p != root);
        before != self.projects.len()
    }
}

/// Whether `root` holds a Quasar game project (a `quasar.toml` and an
/// `editor` package).
pub fn is_project(root: &Path) -> bool {
    root.join("quasar.toml").is_file() && root.join("editor/Cargo.toml").is_file()
}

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

/// Records `root` in the launcher's project list.
pub fn remember(root: &Path) {
    if let Some(path) = RecentProjects::default_path() {
        let mut list = RecentProjects::load(&path);
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        list.touch(&root);
        let _ = list.save(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(check_name("spacegame").is_ok());
        assert!(check_name("space-game_2").is_ok());
        assert!(check_name("").is_err());
        assert!(check_name("2fast").is_err());
        assert!(check_name("Space").is_err());
        assert!(check_name("space game").is_err());
        assert!(check_name("crate").is_err());
        assert!(check_name("quasar").is_err());
    }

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
        let mut editor = StartedEditor::start(&exe, dir.path()).unwrap();
        assert_eq!(end(&mut editor), Err("no such scene".into()));
        std::fs::write(&exe, "#!/bin/sh\ntouch $QUASAR_EDITOR_READY\nsleep 1\n").unwrap();
        let mut editor = StartedEditor::start(&exe, dir.path()).unwrap();
        assert_eq!(end(&mut editor), Ok(true));
    }

    #[test]
    fn renames_packages_and_paths() {
        let main = rename("fn main() { mygame::HelloGame }", "space-game");
        assert_eq!(main, "fn main() { space_game::HelloGame }");
        assert_eq!(
            rename("run -p mygame-editor --", "space-game"),
            "run -p space-game-editor --"
        );
    }

    #[test]
    fn a_name_may_hold_the_templates_own() {
        let text = "mygame = 1; mygame-editor; mygame::root()";
        for name in ["mygame2", "my-mygame", "mygame-demo"] {
            let code = name.replace('-', "_");
            let expected = format!("{name} = 1; {name}-editor; {code}::root()");
            assert_eq!(rename(text, name), expected);
        }
    }

    #[test]
    fn pins_quasar() {
        let toml = "[workspace.dependencies]\n# Pin a release for reproducible builds: add `tag = \"vX.Y.Z\"`.\nquasar = { git = \"https://github.com/HungLo2020/Quasar\", default-features = false }\n";
        let pinned = pin(toml, &QuasarSource::Tag("v1.2.3".into())).unwrap();
        assert!(pinned.contains(
            "quasar = { git = \"https://github.com/HungLo2020/Quasar\", tag = \"v1.2.3\", default-features = false }"
        ));
        let local = pin(toml, &QuasarSource::Path("/src/Quasar".into())).unwrap();
        assert!(local.contains(
            "quasar = { path = \"/src/Quasar/crates/quasar\", default-features = false }"
        ));
    }

    #[test]
    fn template_lists_match_the_folders() {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else {
                    out.push(
                        p.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        let three = TEMPLATE.iter().map(|(p, _)| (*p).to_owned()).collect();
        let two = TEMPLATE_2D.iter().map(|(p, _)| (*p).to_owned()).collect();
        let lists: [(&str, Vec<String>); 2] = [("game", three), ("game2d", two)];
        for (folder, mut listed) in lists {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
            let dir = dir.join(folder);
            let mut on_disk = Vec::new();
            walk(&dir, &dir, &mut on_disk);
            on_disk.sort();
            listed.sort();
            assert_eq!(
                listed, on_disk,
                "templates/{folder} changed: update its list in newproject"
            );
        }
    }

    #[test]
    fn creates_a_project_in_an_empty_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("spacegame");
        let made = create(&NewProject {
            path: root.clone(),
            name: None,
            quasar: Some(QuasarSource::Tag("v9.9.9".into())),
            no_git: true,
            kind: Starter::ThreeD,
        })
        .unwrap();
        assert_eq!(made.name, "spacegame");
        let editor = std::fs::read_to_string(root.join("editor/src/main.rs")).unwrap();
        assert!(editor.contains("spacegame::HelloGame"));
        let alias = std::fs::read_to_string(root.join(".cargo/config.toml")).unwrap();
        assert!(alias.contains("run -p spacegame-editor --"));
        let ws = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        assert!(ws.contains("tag = \"v9.9.9\""));
        assert!(!ws.contains("mygame"));
        let project = crate::Project::load(&root).unwrap();
        assert_eq!(project.name, "spacegame");
        // A folder with files is refused.
        assert!(
            create(&NewProject {
                path: root,
                name: None,
                quasar: None,
                no_git: true,
                kind: Starter::ThreeD,
            })
            .is_err()
        );
    }

    #[test]
    fn a_2d_project_has_its_own_game_and_the_same_editor() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cave");
        create(&NewProject {
            path: root.clone(),
            name: Some("Cave Run".into()),
            quasar: Some(QuasarSource::Tag("v9.9.9".into())),
            no_git: true,
            kind: Starter::from_id("2d").unwrap(),
        })
        .unwrap();
        let read = |file: &str| std::fs::read_to_string(root.join(file)).unwrap();
        assert!(read("editor/src/main.rs").contains("cave_run::HelloGame"));
        assert!(read("game/Cargo.toml").contains("physics-2d"));
        assert!(!read("game/src/lib.rs").contains("mygame"));
        assert!(!root.join("game/src/components/spin.rs").exists());
        let picture = crate::assets::picture_size(&root.join("assets/sprites/coin.png"));
        assert_eq!(picture, Some((48, 12)));
        assert!(crate::Project::load(&root).is_ok());
        assert!(Starter::from_id("4d").unwrap_err().contains("3d or 2d"));
    }

    #[test]
    fn package_names_come_from_any_title() {
        assert_eq!(package_name("Space Game"), "space-game");
        assert_eq!(package_name("  My  Cool_Game! 2 "), "my-cool_game-2");
        assert_eq!(package_name("2048"), "game-2048");
        assert_eq!(package_name("spacegame"), "spacegame");
        assert_eq!(package_name("!!!"), "");
    }

    #[test]
    fn a_folder_without_quasar_is_refused_before_anything_is_made() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sg");
        let refused = create(&NewProject {
            path: root.clone(),
            name: None,
            quasar: Some(QuasarSource::Path(dir.path().join("nowhere"))),
            no_git: true,
            kind: Starter::ThreeD,
        });
        assert!(refused.unwrap_err().contains("no Quasar"));
        assert!(!root.exists());
    }

    #[test]
    fn a_titled_project_keeps_its_title_and_gets_a_first_commit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sg");
        let made = create(&NewProject {
            path: root.clone(),
            name: Some("Space Game".into()),
            quasar: Some(QuasarSource::Tag("v9.9.9".into())),
            no_git: false,
            kind: Starter::ThreeD,
        })
        .unwrap();
        assert_eq!(made.name, "space-game");
        let main = std::fs::read_to_string(root.join("game/src/main.rs")).unwrap();
        assert!(main.contains("title: \"Space Game\".into()"), "{main}");
        let readme = std::fs::read_to_string(root.join("README.md")).unwrap();
        assert!(readme.starts_with("# Space Game"));
        assert!(
            create(&NewProject {
                path: dir.path().join("x"),
                name: Some("???".into()),
                quasar: None,
                no_git: true,
                kind: Starter::ThreeD,
            })
            .unwrap_err()
            .contains("letter or digit")
        );
        // The first commit, where git can commit here.
        if made.git {
            let log = std::process::Command::new("git")
                .args(["log", "--oneline"])
                .current_dir(&root)
                .output()
                .unwrap();
            let committed = std::process::Command::new("git")
                .args(["config", "user.email"])
                .current_dir(&root)
                .output()
                .is_ok_and(|o| o.status.success());
            if committed {
                assert!(String::from_utf8_lossy(&log.stdout).contains("New Quasar project"));
            }
        }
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

    #[test]
    fn recent_projects() {
        let mut r = RecentProjects::default();
        r.touch(Path::new("/a"));
        r.touch(Path::new("/b"));
        r.touch(Path::new("/a"));
        assert_eq!(r.projects, vec![PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(r.remove(Path::new("/b")));
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("p.json");
        r.save(&f).unwrap();
        assert_eq!(RecentProjects::load(&f), r);
    }
}
