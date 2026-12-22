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
//! pixels_per_unit = 16                    # pictures added to a scene get this size, and tile maps
//! pixel_art = true                        # added sprites keep their pixels sharp
//!
//! [shortcuts]                             # chord = action line
//! "ctrl+shift+b" = "brush.delete"
//! "f9" = "camera.zoom factor=0.5"
//! ```
use crate::{ActionInfo, Editor};
use serde::Deserialize;
use serde_json::{Value, json};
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
    /// How pictures are added to scenes.
    pub pictures: Pictures,
}

/// How big and how sharp pictures are when the editor adds them to a scene.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pictures {
    /// How many pixels are one unit in the world. Without it a picture is
    /// one unit tall, whatever its size.
    pub pixels_per_unit: Option<std::num::NonZeroU32>,
    /// Keep pixels sharp instead of blending between them.
    pub pixel_art: bool,
}

impl Pictures {
    /// The size in the world of a picture of `width` by `height` pixels.
    pub fn size(&self, width: u32, height: u32) -> [f64; 2] {
        let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
        let unit = self.pixels_per_unit.map_or(h, |p| f64::from(p.get()));
        [w, h].map(|side| (side / unit * 1000.0).round() / 1000.0)
    }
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
    pixels_per_unit: Option<std::num::NonZeroU32>,
    #[serde(default)]
    pixel_art: bool,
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
            pictures: Pictures {
                pixels_per_unit: file.pixels_per_unit,
                pixel_art: file.pixel_art,
            },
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

/// Registers `project.main_scene`.
pub fn install(editor: &mut Editor) -> Result<(), String> {
    let info = ActionInfo {
        name: "project.main_scene".into(),
        description: "Makes a scene the one that the game starts with, in quasar.toml. \
                      Without `scene`, the open one"
            .into(),
        args: json!({"type": "object", "properties": {
            "scene": {"type": ["string", "null"], "description": "file in the project"}}}),
        edits_scene: false,
        trial: false,
    };
    editor.register_action(info, |editor, args| {
        let root = editor.project_root().ok_or("no project is open")?;
        let file = match args["scene"].as_str() {
            Some(file) => root.join(file),
            None => match &editor.state().scene_path {
                Some(file) => file.clone(),
                None => return Err("save the scene first: it has no file yet".into()),
            },
        };
        set_main_scene(root, &file).map(Value::from)
    })
}

/// Writes `scene` as `main_scene` in the project file in `root`, and keeps
/// the rest of the file. Returns it as it is written there.
fn set_main_scene(root: &Path, scene: &Path) -> Result<String, String> {
    let full = |p: &Path| {
        p.canonicalize()
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    let (base, scene) = (full(root)?, full(scene)?);
    let inside = scene.strip_prefix(&base).map_err(|_| {
        let (scene, base) = (scene.display(), base.display());
        format!("{scene} is not in the project ({base})")
    })?;
    let parts: Vec<_> = inside.iter().map(|p| p.to_string_lossy()).collect();
    let name = parts.join("/");
    let path = root.join(PROJECT_FILE);
    let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let text = std::fs::read_to_string(&path).map_err(|e| failed(&e))?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| failed(&e))?;
    let mut value = toml_edit::Value::from(name.as_str());
    match doc.get_mut("main_scene").and_then(|v| v.as_value_mut()) {
        Some(old) => {
            // With the comment behind it.
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => doc["main_scene"] = toml_edit::Item::Value(value),
    }
    std::fs::write(&path, doc.to_string()).map_err(|e| failed(&e))?;
    Ok(name)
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

    #[test]
    fn another_scene_can_be_the_first_and_the_file_stays_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join(PROJECT_FILE);
        let title = root.join("scenes/menus/title.scene.json");
        std::fs::create_dir_all(title.parent().unwrap()).unwrap();
        std::fs::write(&title, "{}").unwrap();
        let before =
            "# My game.\nname = \"x\"\nmain_scene = \"a.scene.json\" # first\n[shortcuts]\n";
        std::fs::write(&file, before).unwrap();
        set_main_scene(root, &title).unwrap();
        let now = "scenes/menus/title.scene.json";
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, before.replace("a.scene.json", now));
        // One that names none gets the line above its tables.
        std::fs::write(&file, "name = \"x\"\n\n[shortcuts]\n").unwrap();
        set_main_scene(root, &title).unwrap();
        assert_eq!(Project::load(root).unwrap().main_scene, Path::new(now));
        let outside = tempfile::NamedTempFile::new().unwrap();
        let refused = set_main_scene(root, outside.path()).unwrap_err();
        assert!(refused.contains("not in the project"), "{refused}");
    }

    #[test]
    fn pictures_get_the_size_the_project_asks_for() {
        let load = |text| Project::from_toml(Path::new("/g"), text);
        assert_eq!(load("").unwrap().pictures.size(16, 24), [0.667, 1.0]);
        let p = load("pixels_per_unit = 16\npixel_art = true").unwrap();
        assert!(p.pictures.pixel_art);
        assert_eq!(p.pictures.size(16, 24), [1.0, 1.5]);
        assert!(load("pixels_per_unit = 0").is_err());
    }
}
