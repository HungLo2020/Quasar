//! A game project: the folder with `quasar.toml`.
//!
//! ```toml
//! name = "editor-hello"
//! main_scene = "scenes/main.scene.json"   # default
//! assets = "assets"                       # default
//! # Separate-process play: `{scene}` and `{addr}` are filled in.
//! play_command = ["cargo", "run", "-p", "editor-hello", "--", "--scene", "{scene}", "--remote", "{addr}"]
//! # Restart separate-process play (rebuilding the game) when these change.
//! play_watch = ["game/src"]
//! theme = "dark"                          # dark, light or midnight
//! format_on_save = true                   # rustfmt Rust files the code editor saves
//!
//! [shortcuts]                             # chord = action line
//! "ctrl+shift+b" = "brush.delete"
//! "f9" = "camera.zoom factor=0.5"
//! ```
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The project file's name.
pub const PROJECT_FILE: &str = "quasar.toml";

/// A project found from `quasar.toml`. Paths in the file are relative to
/// the folder that holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// The folder that holds `quasar.toml`.
    pub root: PathBuf,
    /// The game's name.
    pub name: String,
    /// The scene opened by default, relative to `root`.
    pub main_scene: PathBuf,
    /// The asset root, relative to `root`.
    pub assets: PathBuf,
    /// The command that runs the game for separate-process play.
    pub play_command: Option<Vec<String>>,
    /// Folders or files (relative to `root`) whose changes restart
    /// separate-process play with the rebuilt game.
    pub play_watch: Vec<PathBuf>,
    /// The editor's theme.
    pub theme: Option<String>,
    /// Keyboard shortcuts: chord to action line.
    pub shortcuts: std::collections::BTreeMap<String, String>,
    /// Format Rust files with rustfmt when the code editor saves them.
    pub format_on_save: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: Option<String>,
    main_scene: Option<PathBuf>,
    assets: Option<PathBuf>,
    play_command: Option<Vec<String>>,
    #[serde(default)]
    play_watch: Vec<PathBuf>,
    theme: Option<String>,
    #[serde(default)]
    shortcuts: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    format_on_save: bool,
}

impl Project {
    /// Reads the project file in `root`.
    pub fn load(root: &Path) -> Result<Self, String> {
        let path = root.join(PROJECT_FILE);
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_toml(root, &text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Parses a project file's text for a project in `root`.
    pub fn from_toml(root: &Path, text: &str) -> Result<Self, String> {
        let file: File = quasar_config::load_toml_typed(text).map_err(|e| e.to_string())?;
        let name = file.name.unwrap_or_else(|| {
            root.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("game")
                .to_owned()
        });
        Ok(Self {
            root: root.to_path_buf(),
            name,
            main_scene: file
                .main_scene
                .unwrap_or_else(|| PathBuf::from("scenes/main.scene.json")),
            assets: file.assets.unwrap_or_else(|| PathBuf::from("assets")),
            play_command: file.play_command,
            play_watch: file.play_watch,
            theme: file.theme,
            shortcuts: file.shortcuts,
            format_on_save: file.format_on_save,
        })
    }

    /// The nearest project at `start` or above it.
    pub fn find(start: &Path) -> Option<Result<Self, String>> {
        start
            .ancestors()
            .find(|dir| dir.join(PROJECT_FILE).is_file())
            .map(Self::load)
    }

    /// The project for this process: `QUASAR_PROJECT` if set, else the
    /// nearest one at or above the working directory, else the one that the
    /// program belongs to which `cargo run` started. So `cargo run -p
    /// mygame-editor` finds its game from anywhere in the workspace.
    pub fn discover() -> Option<Result<Self, String>> {
        if let Some(dir) = std::env::var_os("QUASAR_PROJECT") {
            return Some(Self::load(Path::new(&dir)));
        }
        let near = Self::find(&std::env::current_dir().ok()?);
        near.or_else(|| {
            let package = std::env::var_os("CARGO_MANIFEST_DIR")?;
            Self::find(Path::new(&package))
        })
    }

    /// The main scene's path.
    pub fn main_scene_path(&self) -> PathBuf {
        self.root.join(&self.main_scene)
    }

    /// The asset root's path.
    pub fn assets_path(&self) -> PathBuf {
        self.root.join(&self.assets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_overrides() {
        let p = Project::from_toml(Path::new("/g/hello"), "").unwrap();
        assert_eq!(p.name, "hello");
        assert_eq!(
            p.main_scene_path(),
            Path::new("/g/hello/scenes/main.scene.json")
        );
        assert_eq!(p.assets_path(), Path::new("/g/hello/assets"));
        let p = Project::from_toml(
            Path::new("/g"),
            "name = \"x\"\nmain_scene = \"a.scene.json\"\nassets = \"data\"\n",
        )
        .unwrap();
        assert_eq!(
            (p.name.as_str(), p.main_scene_path()),
            ("x", PathBuf::from("/g/a.scene.json"))
        );
        assert!(Project::from_toml(Path::new("/g"), "colour = 1").is_err());
    }
}
