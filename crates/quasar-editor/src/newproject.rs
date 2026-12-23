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
mod build;
mod recent;
mod template;

pub use build::{BuildEvent, EditorBuild, READY_FILE, StartedEditor, editor_package};
pub use recent::{RecentProjects, config_dir, remember};
pub use template::{Starter, TEMPLATE};

use quasar_process::Run;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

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

/// Whether `root` holds a Quasar game project (a `quasar.toml` and an
/// `editor` package).
pub fn is_project(root: &Path) -> bool {
    root.join("quasar.toml").is_file() && root.join("editor/Cargo.toml").is_file()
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
}
