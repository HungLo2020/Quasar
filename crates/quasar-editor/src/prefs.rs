//! What the person wants of every project's editor: the theme, how large the
//! interface is, shortcuts.
//!
//! They are in `quasar/editor.toml` in the person's configuration folder
//! (`~/.config` on Linux, `%APPDATA%` on Windows, or `QUASAR_CONFIG_DIR`), a
//! file to edit by hand as well:
//!
//! ```toml
//! theme = "light"          # dark, light or midnight
//! ui_scale = 1.25          # 1 is normal size; without it, the screen's
//! format_on_save = true    # rustfmt Rust files the code editor saves
//! reopen = false           # start with the main scene, not where you were
//!
//! [shortcuts]              # chord = action line
//! "ctrl+shift+b" = "build.check"
//! ```
//!
//! The window reads them when it opens. Where a project's `quasar.toml` sets
//! the same thing, the person's own setting wins. `preferences.get` and
//! `preferences.set` (Edit > Preferences) read and change them; a change
//! keeps the comments and everything else in the file. Editors without a
//! window (the command line, tests, agents over MCP) do as the project says.
use crate::{ActionInfo, Editor, EditorAction};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Smallest and largest [`Preferences::ui_scale`].
pub const UI_SCALE: (f32, f32) = (0.5, 4.0);

/// The sizes Edit > Preferences offers.
const SIZES: [&str; 9] = [
    AUTOMATIC, "75%", "100%", "125%", "150%", "175%", "200%", "250%", "300%",
];
/// As large as the screen asks for.
const AUTOMATIC: &str = "automatic";

/// The person's settings. What is not set follows the project, or the
/// default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// How large the interface is: 1 is normal, none as the screen asks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_scale: Option<f32>,
    /// Format Rust files with rustfmt when the code editor saves them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_on_save: Option<bool>,
    /// Open with the scene, layout and files of the last time (the default).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reopen: Option<bool>,
    /// Chord to action line.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub shortcuts: BTreeMap<String, String>,
}

impl Preferences {
    /// The person's file.
    pub fn default_path() -> Option<PathBuf> {
        Some(crate::newproject::config_dir()?.join("editor.toml"))
    }

    /// Reads a file; one that is not there sets nothing.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        quasar_config::load_toml_typed(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn reopens(&self) -> bool {
        self.reopen.unwrap_or(true)
    }

    /// How many pixels a unit of the interface is on a screen that asks for
    /// `screen`.
    pub fn zoom(&self, screen: f64) -> f32 {
        let zoom = self.ui_scale.unwrap_or(screen as f32);
        if zoom.is_finite() {
            zoom.clamp(UI_SCALE.0, UI_SCALE.1)
        } else {
            1.0
        }
    }
}

/// The preferences on the editor.
#[derive(Default)]
struct Open {
    values: Preferences,
    /// The file changes go to, once the window has read it.
    path: Option<PathBuf>,
}

/// The preferences in use (all unset without a window).
pub fn of(editor: &Editor) -> Preferences {
    editor
        .extension::<Open>()
        .map(|o| o.values.clone())
        .unwrap_or_default()
}

/// Reads the preferences in `path` and uses them. Returns what is wrong with
/// them; the rest holds.
pub fn open(editor: &mut Editor, path: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let values = Preferences::load(path).unwrap_or_else(|e| {
        problems.push(e);
        Preferences::default()
    });
    if let Some(name) = &values.theme
        && let Err(e) = editor.act(EditorAction::ThemeSet { name: name.clone() })
    {
        problems.push(e);
    }
    for (chord, line) in &values.shortcuts {
        let set = editor.act(EditorAction::ShortcutSet {
            chord: chord.clone(),
            action: Some(line.clone()),
        });
        if let Err(e) = set {
            problems.push(format!("shortcut {chord}: {e}"));
        }
    }
    if let Some(on) = values.format_on_save {
        crate::code::workspace(editor).format_on_save = on;
    }
    editor.set_extension(Open {
        values,
        path: Some(path.to_path_buf()),
    });
    problems
}

/// `file` with `changes` made to it: each key's value, or null to take it
/// out. The rest of the text stays as the person wrote it.
fn change_text(text: &str, changes: &Map<String, Value>) -> Result<String, String> {
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    let set = |table: &mut toml_edit::Table, key: &str, value: &Value| {
        let value = match value {
            Value::Bool(b) => toml_edit::value(*b),
            Value::String(s) => toml_edit::value(s.as_str()),
            Value::Number(n) => toml_edit::value(n.as_f64().unwrap_or(1.0)),
            _ => {
                table.remove(key);
                return;
            }
        };
        match table.get_mut(key).and_then(toml_edit::Item::as_value_mut) {
            // The comment after a value stays.
            Some(old) => {
                let decor = old.decor().clone();
                let mut new = value.into_value().expect("made from a value");
                *new.decor_mut() = decor;
                *old = new;
            }
            None => {
                table.insert(key, value);
            }
        }
    };
    for (key, value) in changes {
        if let Value::Object(entries) = value {
            let table = doc
                .entry(key)
                .or_insert_with(toml_edit::table)
                .as_table_mut()
                .ok_or_else(|| format!("{key} is not a table"))?;
            for (key, value) in entries {
                set(table, key, value);
            }
        } else {
            set(doc.as_table_mut(), key, value);
        }
    }
    Ok(doc.to_string())
}

/// A size as `preferences.set` takes it: `automatic`, `125%` or `1.25`.
fn parse_scale(value: &Value) -> Result<Option<f32>, String> {
    let scale = match value {
        Value::Null => return Ok(None),
        Value::Number(n) => n.as_f64(),
        Value::String(s) if s == AUTOMATIC => return Ok(None),
        Value::String(s) => match s.strip_suffix('%') {
            Some(percent) => percent.trim().parse::<f64>().ok().map(|p| p / 100.0),
            None => s.parse().ok(),
        },
        _ => None,
    };
    let (min, max) = UI_SCALE;
    scale
        .map(|s| s as f32)
        .filter(|s| (min..=max).contains(s))
        .map(Some)
        .ok_or_else(|| {
            format!(
                "ui_scale is {AUTOMATIC} or a size from {}% to {}%",
                min * 100.0,
                max * 100.0
            )
        })
}

fn set(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let args = args.as_object().ok_or("the preferences to change")?;
    let mut values = of(editor);
    let mut changes = Map::new();
    let now = shown(editor);
    let unset = |values: &Preferences, key: &str| match key {
        "theme" => values.theme.is_none(),
        "ui_scale" => values.ui_scale.is_none(),
        "format_on_save" => values.format_on_save.is_none(),
        "reopen" => values.reopen.is_none(),
        _ => false,
    };
    for (key, value) in args {
        // The form sends everything: what is already so stays up to the
        // project or the default.
        let as_is = |(k, v): &(&str, String)| {
            k == key
                && (value.as_str() == Some(v)
                    || value
                        .as_bool()
                        .is_some_and(|b| v == if b { "true" } else { "false" }))
        };
        if unset(&values, key) && now.iter().any(as_is) {
            continue;
        }
        let value = match key.as_str() {
            "theme" => {
                values.theme = match value {
                    Value::Null => None,
                    Value::String(name) => {
                        editor.act(EditorAction::ThemeSet { name: name.clone() })?;
                        Some(name.clone())
                    }
                    _ => return Err("theme is a name".into()),
                };
                value.clone()
            }
            "ui_scale" => {
                values.ui_scale = parse_scale(value)?;
                // Through text, or 1.1 is written as 1.100000023841858.
                let written = values.ui_scale.map(|s| s.to_string().parse::<f64>());
                json!(written.and_then(Result::ok))
            }
            "format_on_save" | "reopen" => {
                let on = match value {
                    Value::Null => None,
                    Value::Bool(on) => Some(*on),
                    _ => return Err(format!("{key} is true or false")),
                };
                if key == "reopen" {
                    values.reopen = on;
                } else {
                    values.format_on_save = on;
                    if let Some(on) = on {
                        crate::code::workspace(editor).format_on_save = on;
                    }
                }
                value.clone()
            }
            "shortcuts" => {
                let entries = value.as_object().ok_or("shortcuts are chord = action")?;
                for (chord, line) in entries {
                    let action = line.as_str().map(str::to_owned);
                    editor.act(EditorAction::ShortcutSet {
                        chord: chord.clone(),
                        action: action.clone(),
                    })?;
                    match action {
                        Some(line) => values.shortcuts.insert(chord.clone(), line),
                        None => values.shortcuts.remove(chord),
                    };
                }
                value.clone()
            }
            _ => return Err(format!("no preference '{key}'")),
        };
        changes.insert(key.clone(), value);
    }
    let path = editor.extension::<Open>().and_then(|o| o.path.clone());
    let path = path
        .or_else(Preferences::default_path)
        .ok_or("no configuration folder for the preferences")?;
    let text = match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        read => read.map_err(|e| format!("{}: {e}", path.display()))?,
    };
    let text = change_text(&text, &changes).map_err(|e| format!("{}: {e}", path.display()))?;
    crate::docs::save(&path, text.as_bytes())?;
    editor.set_extension(Open {
        values,
        path: Some(path),
    });
    Ok(get(editor))
}

fn get(editor: &Editor) -> Value {
    let path = editor.extension::<Open>().and_then(|o| o.path.clone());
    let path = path.or_else(Preferences::default_path);
    json!({"file": path, "preferences": of(editor)})
}

/// The sizes to choose from, with the person's own if it is another.
pub(crate) fn sizes(editor: &Editor) -> Vec<String> {
    let mut sizes: Vec<String> = SIZES.map(str::to_owned).into();
    let [_, (_, own), ..] = shown(editor);
    if !sizes.contains(&own) {
        sizes.push(own);
    }
    sizes
}

/// The form's answers for the preferences as they are.
pub(crate) fn shown(editor: &Editor) -> [(&'static str, String); 4] {
    let values = of(editor);
    let theme = match editor.state().theme.as_str() {
        "" => "dark".to_owned(),
        name => name.to_owned(),
    };
    let scale = values.ui_scale.map_or(AUTOMATIC.to_owned(), |s| {
        format!("{}%", (s * 100.0).round())
    });
    let code = editor.extension::<crate::code::CodeWorkspace>();
    let format = values.format_on_save.unwrap_or_else(|| match code {
        Some(code) => code.format_on_save,
        None => editor
            .project_root()
            .and_then(|root| crate::Project::load(root).ok())
            .is_some_and(|p| p.format_on_save),
    });
    [
        ("theme", theme),
        ("ui_scale", scale),
        ("format_on_save", format.to_string()),
        ("reopen", values.reopens().to_string()),
    ]
}

/// Registers `preferences.get` and `preferences.set`.
pub fn install(editor: &mut Editor) -> Result<(), String> {
    let info = |name: &str, description: &str, properties: Value| ActionInfo {
        name: name.into(),
        description: description.into(),
        args: json!({"type": "object", "properties": properties}),
        edits_scene: false,
        trial: false,
    };
    editor.register_action(
        info(
            "preferences.get",
            "The person's own settings for the editor in every project, and the file they are in",
            json!({}),
        ),
        |editor, _| Ok(get(editor)),
    )?;
    editor.register_action(
        info(
            "preferences.set",
            "Your own settings for the editor, in every project",
            json!({
                "theme": {"title": "Theme", "type": "string", "enum": crate::workbench::THEMES,
                    "description": "Colours"},
                "ui_scale": {"title": "Interface size", "type": "string", "enum": SIZES,
                    "description": "Size of the interface"},
                "format_on_save": {"title": "Format on save", "type": "boolean",
                    "description": "Format Rust code when saving"},
                "reopen": {"title": "Reopen last scene", "type": "boolean",
                    "description": "Start where you left off"},
                "shortcuts": {"type": "object",
                    "description": "Chord to action line, or null to take it out",
                    "additionalProperties": {"type": ["string", "null"]}},
            }),
        ),
        set,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ActionRequest;

    fn editor() -> Editor {
        let scene = quasar_scene::Scene::new("s");
        Editor::new(scene, std::sync::Arc::new(crate::OpenSchema), ".").unwrap()
    }

    #[test]
    fn a_change_keeps_the_rest_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("editor.toml");
        let text = "# Mine.\ntheme = \"light\" # by day\n\n[shortcuts]\n\"ctrl+b\" = \"stats\"\n";
        std::fs::write(&path, text).unwrap();
        let mut editor = editor();
        install(&mut editor).unwrap();
        assert!(open(&mut editor, &path).is_empty());
        assert_eq!(editor.state().theme, "light");
        assert_eq!(editor.state().shortcuts["ctrl+b"], "stats");
        let mut set = |args| editor.perform(ActionRequest::new("preferences.set", args));
        set(json!({"theme": "midnight", "ui_scale": "110%", "shortcuts": {"ctrl+b": null, "ctrl+k": "undo"}}))
            .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            "# Mine.\ntheme = \"midnight\" # by day\nui_scale = 1.1\n\n[shortcuts]\n\"ctrl+k\" = \"undo\"\n"
        );
        assert!(set(json!({"ui_scale": "9%"})).is_err());
        assert!(set(json!({"colour": 1})).is_err());
        set(json!({"ui_scale": "automatic", "reopen": false})).unwrap();
        let values = Preferences::load(&path).unwrap();
        assert_eq!((values.ui_scale, values.reopen), (None, Some(false)));
        assert_eq!(values.zoom(1.5), 1.5);
        assert_eq!(editor.state().theme, "midnight");
        assert_eq!(of(&editor), values);
    }

    #[test]
    fn a_broken_file_is_reported_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("editor.toml");
        std::fs::write(&path, "theme = ").unwrap();
        let mut editor = editor();
        assert_eq!(open(&mut editor, &path).len(), 1);
        assert!(set(&mut editor, &json!({"theme": "light"})).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theme = ");
        // An é in an older encoding.
        let latin = b"# caf\xe9\nreopen = false\n";
        std::fs::write(&path, latin).unwrap();
        assert!(set(&mut editor, &json!({"theme": "light"})).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), latin);
        std::fs::write(&path, "theme = \"pink\"\nreopen = false\n").unwrap();
        assert_eq!(open(&mut editor, &path).len(), 1);
        assert!(!of(&editor).reopens());
    }
}
