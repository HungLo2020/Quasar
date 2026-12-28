//! Editor actions: every operation the editor offers, by name.
//!
//! A click in the window, a line of an action script, a remote
//! `editor.do` request and a CLI call all become the same
//! [`EditorAction`], so anything a person can do, an agent can do too.
//! JSON form: `{"action": "select", "args": {"ids": ["lamp"]}}` (`args`
//! may be left out when every argument is optional).
//!
//! [`catalog`] describes every built-in action with a JSON Schema for its
//! arguments; plugin actions add their own entries
//! ([`crate::Editor::register_action`]).
use crate::command::EditCommand;
use crate::state::{CameraState, GizmoMode, GizmoSpace, ViewMode, ViewSide};
use crate::xform::{self, V3, Xform};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// How `select` combines with the current selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectMode {
    #[default]
    Replace,
    Add,
    Toggle,
    Remove,
}

/// Every built-in editor action (see the module docs). Fields named `ids`
/// default to the selection when left out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", content = "args")]
pub enum EditorAction {
    /// One scene edit command (`args` is the command, such as
    /// `{"op": "add_node", "id": "lamp"}`).
    #[serde(rename = "edit")]
    Edit(EditCommand),
    #[serde(rename = "undo")]
    Undo {},
    #[serde(rename = "redo")]
    Redo {},
    #[serde(rename = "scene.new")]
    SceneNew {
        name: String,
        #[serde(default)]
        path: Option<String>,
        /// Also when the open scene has unsaved changes, which are lost.
        #[serde(default)]
        discard: bool,
        /// Saving takes the place of the file that is at `path` already.
        #[serde(default)]
        replace: bool,
    },
    #[serde(rename = "scene.open")]
    SceneOpen {
        path: String,
        /// Also when the open scene has unsaved changes, which are lost.
        #[serde(default)]
        discard: bool,
    },
    #[serde(rename = "scene.save")]
    SceneSave {
        #[serde(default)]
        path: Option<String>,
        /// Also over what another program wrote to the scene's file.
        #[serde(default)]
        force: bool,
        /// Also over another file that is at `path` already.
        #[serde(default)]
        replace: bool,
    },
    #[serde(rename = "scene.autosave")]
    SceneAutosave {},
    #[serde(rename = "scene.recover")]
    SceneRecover {
        #[serde(default)]
        discard: bool,
    },
    #[serde(rename = "select")]
    Select {
        ids: Vec<String>,
        #[serde(default)]
        mode: SelectMode,
    },
    #[serde(rename = "select.all")]
    SelectAll {},
    #[serde(rename = "select.none")]
    SelectNone {},
    #[serde(rename = "node.create")]
    NodeCreate {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        components: serde_json::Map<String, Value>,
    },
    #[serde(rename = "node.add")]
    NodeAdd {
        kind: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        parent: Option<String>,
        #[serde(default)]
        at: Option<[f32; 3]>,
    },
    #[serde(rename = "node.kinds")]
    NodeKinds {},
    #[serde(rename = "node.rename")]
    NodeRename { id: String, to: String },
    #[serde(rename = "node.copy")]
    NodeCopy {
        #[serde(default)]
        ids: Option<Vec<String>>,
    },
    #[serde(rename = "node.paste")]
    NodePaste {
        #[serde(default)]
        nodes: Option<Vec<quasar_scene::Node>>,
        #[serde(default)]
        parent: Option<String>,
    },
    #[serde(rename = "prefab.save")]
    PrefabSave {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        replace: bool,
    },
    #[serde(rename = "prefab.open")]
    PrefabOpen {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        path: Option<String>,
    },
    #[serde(rename = "prefab.close")]
    PrefabClose {},
    #[serde(rename = "prefab.unpack")]
    PrefabUnpack {
        #[serde(default)]
        ids: Option<Vec<String>>,
    },
    #[serde(rename = "prefab.apply")]
    PrefabApply {
        #[serde(default)]
        id: Option<String>,
    },
    #[serde(rename = "node.delete")]
    NodeDelete {
        #[serde(default)]
        ids: Option<Vec<String>>,
    },
    #[serde(rename = "node.duplicate")]
    NodeDuplicate {
        #[serde(default)]
        ids: Option<Vec<String>>,
    },
    #[serde(rename = "node.reparent")]
    NodeReparent {
        #[serde(default)]
        ids: Option<Vec<String>>,
        parent: Option<String>,
        #[serde(default)]
        before: Option<String>,
        #[serde(default)]
        keep_local: bool,
    },
    #[serde(rename = "transform.translate")]
    Translate {
        #[serde(default)]
        ids: Option<Vec<String>>,
        delta: [f32; 3],
    },
    #[serde(rename = "transform.rotate")]
    Rotate {
        #[serde(default)]
        ids: Option<Vec<String>>,
        axis: [f32; 3],
        degrees: f32,
    },
    #[serde(rename = "transform.scale")]
    Scale {
        #[serde(default)]
        ids: Option<Vec<String>>,
        factor: [f32; 3],
    },
    #[serde(rename = "camera.set")]
    CameraSet { camera: CameraState },
    #[serde(rename = "camera.focus")]
    CameraFocus {
        #[serde(default)]
        ids: Option<Vec<String>>,
    },
    #[serde(rename = "camera.orbit")]
    CameraOrbit { yaw: f32, pitch: f32 },
    #[serde(rename = "camera.pan")]
    CameraPan { right: f32, up: f32 },
    #[serde(rename = "camera.zoom")]
    CameraZoom { factor: f32 },
    #[serde(rename = "camera.look")]
    CameraLook { yaw: f32, pitch: f32 },
    #[serde(rename = "camera.fly")]
    CameraFly {
        #[serde(default)]
        right: f32,
        #[serde(default)]
        up: f32,
        #[serde(default)]
        forward: f32,
    },
    /// Looks at the scene from one side.
    #[serde(rename = "camera.side")]
    CameraSide { side: ViewSide },
    /// Looks from where a node is, such as a camera or a spot light.
    #[serde(rename = "camera.to_node")]
    CameraToNode {
        #[serde(default)]
        id: Option<String>,
    },
    /// Puts nodes where the viewport's camera is.
    #[serde(rename = "node.to_camera")]
    NodeToCamera {
        #[serde(default)]
        ids: Option<Vec<String>>,
    },
    /// Puts nodes down on what is below them.
    #[serde(rename = "node.drop")]
    NodeDrop {
        #[serde(default)]
        ids: Option<Vec<String>>,
    },
    #[serde(rename = "view.mode")]
    ViewMode { mode: ViewMode },
    #[serde(rename = "view.ui")]
    ViewUi { shown: bool },
    /// Shows another level of the scene.
    #[serde(rename = "view.level")]
    ViewLevel {
        /// The node with the `Level`; empty for the main one.
        #[serde(default)]
        level: String,
    },
    #[serde(rename = "gizmo.set")]
    GizmoSet {
        #[serde(default)]
        mode: Option<GizmoMode>,
        #[serde(default)]
        space: Option<GizmoSpace>,
        #[serde(default)]
        snap: Option<bool>,
    },
    #[serde(rename = "node.hide")]
    NodeHide {
        #[serde(default)]
        ids: Option<Vec<String>>,
        hidden: bool,
    },
    #[serde(rename = "node.lock")]
    NodeLock {
        #[serde(default)]
        ids: Option<Vec<String>>,
        locked: bool,
    },
    #[serde(rename = "filter.set")]
    FilterSet { text: String },
    #[serde(rename = "assets.folder")]
    AssetsFolder { path: String },
    #[serde(rename = "asset.references")]
    AssetReferences { path: String },
    #[serde(rename = "asset.clips")]
    AssetClips { path: String },
    /// Writes a sprite sheet file beside a picture.
    #[serde(rename = "asset.sheet")]
    AssetSheet {
        path: String,
        width: u32,
        height: u32,
        #[serde(default)]
        margin: u32,
        #[serde(default)]
        spacing: u32,
    },
    #[serde(rename = "asset.rename")]
    AssetRename { from: String, to: String },
    #[serde(rename = "asset.delete")]
    AssetDelete { path: String },
    #[serde(rename = "asset.instance")]
    AssetInstance {
        path: String,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        parent: Option<String>,
        /// World position for the new node's `Transform`.
        #[serde(default)]
        at: Option<[f32; 3]>,
    },
    #[serde(rename = "layout.set")]
    LayoutSet { layout: Value },
    /// Shows a panel: brings its tab to the front, or opens it (beside
    /// `target` on `side`, else as a tab of the first stack).
    #[serde(rename = "panel.open")]
    PanelOpen {
        panel: String,
        #[serde(default)]
        target: Option<String>,
        #[serde(default)]
        side: Option<quasar_ui::dock::DockSide>,
    },
    #[serde(rename = "panel.close")]
    PanelClose { panel: String },
    /// Moves a panel next to (or, with side `center`, into the stack of)
    /// `target`, or along a whole edge of the window without `target`.
    #[serde(rename = "panel.move")]
    PanelMove {
        panel: String,
        #[serde(default)]
        target: Option<String>,
        side: quasar_ui::dock::DockSide,
    },
    /// Moves a panel into a window of its own (`rect`: `[x, y, width,
    /// height]` on the screen).
    #[serde(rename = "panel.float")]
    PanelFloat {
        panel: String,
        #[serde(default)]
        rect: Option<[f32; 4]>,
    },
    /// Puts a floating panel's window (all its panels) back where it was.
    #[serde(rename = "panel.dock")]
    PanelDock { panel: String },
    #[serde(rename = "play")]
    Play {
        /// Run the game as its own process (the project's `play_command`)
        /// instead of inside the editor.
        #[serde(default)]
        process: bool,
    },
    #[serde(rename = "pause")]
    Pause {},
    #[serde(rename = "step")]
    Step {
        #[serde(default = "one")]
        ticks: u64,
    },
    #[serde(rename = "stop")]
    Stop {
        #[serde(default)]
        keep: bool,
    },
    /// What the viewport shows while playing inside the editor.
    #[serde(rename = "play.view")]
    PlayView { view: crate::PlayView },
    /// Gives the window's keyboard and mouse to the game, or takes them
    /// back.
    #[serde(rename = "play.focus")]
    PlayFocus {
        #[serde(default = "yes")]
        focused: bool,
    },
    /// Changes the running game's state, by name: one of the three.
    #[serde(rename = "play.state")]
    PlayState {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        push: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        leave: Option<String>,
    },
    /// Plays the running game: input lines such as `press KeyD`.
    #[serde(rename = "play.input")]
    PlayInput {
        #[serde(deserialize_with = "one_or_many")]
        events: Vec<quasar_input::InputCommand>,
    },
    #[serde(rename = "doc.open")]
    DocOpen {
        path: String,
        /// The document kind, when the file name doesn't say.
        #[serde(default)]
        kind: Option<String>,
        /// Also make it the active document (the one tools edit).
        #[serde(default = "yes")]
        activate: bool,
    },
    #[serde(rename = "doc.edit")]
    DocEdit {
        /// The active document when left out.
        #[serde(default)]
        path: Option<String>,
        op: Value,
    },
    #[serde(rename = "doc.save")]
    DocSave {
        #[serde(default)]
        path: Option<String>,
        /// Overwrite the file even if it changed on disk since it was read.
        #[serde(default)]
        force: bool,
    },
    #[serde(rename = "doc.reload")]
    DocReload { path: String },
    #[serde(rename = "doc.check")]
    DocCheck {},
    #[serde(rename = "doc.autosave")]
    DocAutosave {},
    #[serde(rename = "doc.recover")]
    DocRecover {
        path: String,
        #[serde(default)]
        discard: bool,
    },
    #[serde(rename = "doc.close")]
    DocClose {
        path: String,
        #[serde(default)]
        discard: bool,
    },
    #[serde(rename = "doc.list")]
    DocList {},
    #[serde(rename = "tool.select")]
    ToolSelect {
        #[serde(default)]
        tool: Option<String>,
    },
    #[serde(rename = "tool.set")]
    ToolSet { tool: String, settings: Value },
    #[serde(rename = "stats")]
    Stats {},
    #[serde(rename = "theme.set")]
    ThemeSet { name: String },
    #[serde(rename = "shortcut.set")]
    ShortcutSet {
        chord: String,
        /// An action line (`name key=value ...` or JSON); none removes the
        /// shortcut.
        #[serde(default)]
        action: Option<String>,
    },
    #[serde(rename = "screenshot")]
    Screenshot {
        path: String,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
    },
}

fn one() -> u64 {
    1
}

fn yes() -> bool {
    true
}

/// A list, or one item standing for a list of it (`events="tap Space"`).
fn one_or_many<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let items = match Value::deserialize(deserializer)? {
        Value::Array(items) => items,
        one => vec![one],
    };
    items
        .into_iter()
        .map(|v| serde_json::from_value(v).map_err(serde::de::Error::custom))
        .collect()
}

/// Splits a typed command at spaces, except inside double quotes, `[]` and
/// `{}`.
fn split_words(text: &str) -> Vec<&str> {
    let (mut words, mut start) = (Vec::new(), None);
    let (mut quoted, mut escaped, mut depth) = (false, false, 0_i32);
    for (i, c) in text.char_indices() {
        if c.is_whitespace() && !quoted && depth <= 0 {
            if let Some(s) = start.take() {
                words.push(&text[s..i]);
            }
            continue;
        }
        start.get_or_insert(i);
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '[' | '{' if !quoted => depth += 1,
            ']' | '}' if !quoted => depth -= 1,
            _ => {}
        }
    }
    words.extend(start.map(|s| &text[s..]));
    words
}

impl EditorAction {
    /// The action's name (`"select"`, `"scene.save"`, ...).
    pub fn name(&self) -> String {
        match serde_json::to_value(self) {
            Ok(Value::Object(o)) => o
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            _ => String::new(),
        }
    }

    /// Whether the action changes the scene (and so is undoable).
    pub fn edits_scene(&self) -> bool {
        matches!(
            self,
            Self::Edit(_)
                | Self::NodeCreate { .. }
                | Self::NodeAdd { .. }
                | Self::NodeRename { .. }
                | Self::NodePaste { .. }
                | Self::PrefabSave { .. }
                | Self::PrefabUnpack { .. }
                | Self::PrefabApply { .. }
                | Self::NodeDelete { .. }
                | Self::NodeDuplicate { .. }
                | Self::NodeReparent { .. }
                | Self::Translate { .. }
                | Self::Rotate { .. }
                | Self::Scale { .. }
                | Self::NodeToCamera { .. }
                | Self::NodeDrop { .. }
                | Self::AssetRename { .. }
                | Self::AssetInstance { .. }
        )
    }

    /// What a transform action makes of a node's own transform `x`, below
    /// `parent`. Others leave it.
    pub(crate) fn transform(&self, x: &mut Xform, parent: &Xform) {
        // World directions, in the parent's space.
        let [a, b, c, w] = parent.rotation;
        let turned = |v: V3| xform::quat_rotate([-a, -b, -c, w], v);
        match *self {
            Self::Translate { delta, .. } => {
                let origin = parent.inverse_point(parent.translation);
                let end = parent.inverse_point(xform::add(parent.translation, delta));
                x.translation = xform::add(x.translation, xform::sub(end, origin));
            }
            Self::Rotate { axis, degrees, .. } => {
                let q = xform::quat_axis_angle(turned(axis), degrees.to_radians());
                x.rotation = xform::quat_normalize(xform::quat_mul(q, x.rotation));
            }
            Self::Scale { factor, .. } => x.scale = xform::mul3(x.scale, factor),
            _ => {}
        }
    }

    /// One JSON line (`{"action": .., "args": ..}`).
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).expect("actions serialize")
    }
}

/// An action as it arrives: a name and JSON arguments. Built-in names
/// parse into [`EditorAction`]; other names go to plugin actions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionRequest {
    pub action: String,
    #[serde(default)]
    pub args: Value,
}

impl ActionRequest {
    pub fn new(action: impl Into<String>, args: Value) -> Self {
        Self {
            action: action.into(),
            args,
        }
    }

    /// Parses a request from JSON. A bare edit command
    /// (`{"op": "add_node", ...}`) is accepted as the `edit` action, so
    /// command lists are action scripts too.
    pub fn from_value(value: Value) -> Result<Self, String> {
        if value.get("op").is_some() && value.get("action").is_none() {
            return Ok(Self::new("edit", value));
        }
        serde_json::from_value(value).map_err(|e| e.to_string())
    }

    /// The built-in action, `Ok(None)` for a name that is not built in, or
    /// the error for bad arguments to a built-in.
    pub fn builtin(&self) -> Result<Option<EditorAction>, String> {
        static NAMES: std::sync::OnceLock<std::collections::BTreeSet<String>> =
            std::sync::OnceLock::new();
        let names = NAMES.get_or_init(|| catalog().into_iter().map(|a| a.name).collect());
        if !names.contains(&self.action) {
            return Ok(None);
        }
        let args = if self.args.is_null() {
            json!({})
        } else {
            self.args.clone()
        };
        serde_json::from_value(json!({"action": self.action, "args": args}))
            .map(Some)
            .map_err(|e| format!("{}: {e}", self.action))
    }

    /// A request from words: an action name and `key=value` pairs. Values
    /// that parse as JSON are JSON (`delta=[1,0,0]`); values with commas,
    /// and any value of `ids`, are string lists; anything else is a string.
    pub fn from_words<S: AsRef<str>>(name: &str, pairs: &[S]) -> Result<Self, String> {
        let mut map = serde_json::Map::new();
        for pair in pairs {
            let pair = pair.as_ref();
            let (key, value) = pair
                .split_once('=')
                .ok_or_else(|| format!("'{pair}' is not key=value"))?;
            let value = serde_json::from_str(value).unwrap_or_else(|_| {
                if value.contains(',') || key == "ids" {
                    Value::Array(
                        value
                            .split(',')
                            .filter(|v| !v.is_empty())
                            .map(|v| Value::String(v.to_owned()))
                            .collect(),
                    )
                } else {
                    Value::String(value.to_owned())
                }
            });
            map.insert(key.to_owned(), value);
        }
        Ok(Self::new(name, Value::Object(map)))
    }

    /// Parses a typed command: a JSON request (`{"action": ...}` or a bare
    /// edit command), or `ACTION key=value ...` (see [`Self::from_words`];
    /// spaces inside double quotes and brackets belong to the value).
    pub fn parse_command(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.starts_with('{') {
            let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
            return Self::from_value(value);
        }
        let words = split_words(text);
        let (name, rest) = words.split_first().ok_or("type an action, such as: undo")?;
        Self::from_words(name, rest)
    }

    /// Parses an action script: one JSON request per line, `#` comments
    /// and blank lines ignored.
    pub fn parse_lines(text: &str) -> Result<Vec<Self>, String> {
        let mut out = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let value: Value =
                serde_json::from_str(line).map_err(|e| format!("line {}: {e}", n + 1))?;
            out.push(Self::from_value(value).map_err(|e| format!("line {}: {e}", n + 1))?);
        }
        Ok(out)
    }
}

impl From<EditorAction> for ActionRequest {
    fn from(action: EditorAction) -> Self {
        let mut value = serde_json::to_value(action).expect("actions serialize");
        shorten(&mut value);
        serde_json::from_value(value).expect("an action is a request")
    }
}

/// Writes numbers that are `f32`s as short as those are: 2.2 and not
/// 2.200000047683716, which people read in the console and copy to scripts.
fn shorten(value: &mut Value) {
    match value {
        Value::Array(all) => all.iter_mut().for_each(shorten),
        Value::Object(all) => all.values_mut().for_each(shorten),
        Value::Number(n) if n.is_f64() => {
            let long = n.as_f64().unwrap_or_default();
            let short = long as f32;
            if f64::from(short) == long
                && let Ok(same) = short.to_string().parse::<f64>()
            {
                *value = json!(same);
            }
        }
        _ => {}
    }
}

/// One action's description.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionInfo {
    /// The dotted name.
    pub name: String,
    /// What it does, one sentence.
    pub description: String,
    /// JSON Schema of `args`.
    pub args: Value,
    /// Undoable scene edit.
    pub edits_scene: bool,
    /// While a panel's field for it is dragged or its color is picked, the
    /// open document already shows the change, see [`Self::with_trial`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trial: bool,
}

fn ids() -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": "Node IDs; the selection when left out"})
}
fn vec3(what: &str) -> Value {
    json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3, "description": what})
}
fn object(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}
impl ActionInfo {
    /// A plugin action's description (`args` is a JSON Schema).
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        args: Value,
        edits_scene: bool,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            args,
            edits_scene,
            trial: false,
        }
    }

    /// For an action that only calls [`crate::Editor::edit_document`], and is
    /// quick: it is tried out while a panel's field for it is dragged.
    #[must_use]
    pub fn with_trial(mut self) -> Self {
        self.trial = true;
        self
    }
}

fn info(name: &str, description: &str, args: Value, edits_scene: bool) -> ActionInfo {
    ActionInfo {
        name: name.into(),
        description: description.into(),
        args,
        edits_scene,
        trial: false,
    }
}

fn side_schema() -> Value {
    json!({"type": "string", "enum": ["left", "right", "top", "bottom", "center"]})
}

fn discard() -> Value {
    json!({"type": "boolean", "description": "drop the open scene's unsaved changes"})
}

fn replace() -> Value {
    json!({"type": "boolean", "description": "take the place of a file with this name"})
}

/// Every built-in action.
pub fn catalog() -> Vec<ActionInfo> {
    let none = object(json!({}), &[]);
    let edit_ops = [
        "add_node",
        "remove_node",
        "reparent",
        "order",
        "set_id",
        "rename",
        "set_component",
        "remove_component",
        "set_field",
        "set_instance",
        "set_override",
        "set_metadata",
        "batch",
    ];
    vec![
        info(
            "edit",
            "Applies one scene edit command (the same JSON as command lists).",
            json!({"type": "object", "required": ["op"], "properties": {"op": {"enum": edit_ops}},
                   "description": "An edit command: add_node {id, parent?, name?}, remove_node {id}, reparent {id, parent}, order {id, before?}, set_id {id, to}, rename {id, name}, set_component {id, component, value}, remove_component {id, component}, set_field {address: 'node:Component.path', value}, set_instance {id, scene}, set_override {id, key, value}, set_metadata {key, value}, batch {commands}"}),
            true,
        ),
        info(
            "undo",
            "Undoes the last edit (of the scene or of a plugin document).",
            none.clone(),
            false,
        ),
        info(
            "redo",
            "Redoes the last undone scene edit.",
            none.clone(),
            false,
        ),
        info(
            "scene.new",
            "Starts a new empty scene, optionally with a file to save to. Refuses to drop unsaved changes unless discard, and a file that is there already unless replace.",
            object(
                json!({"name": {"type": "string"}, "path": {"type": "string"}, "discard": discard(), "replace": replace()}),
                &["name"],
            ),
            false,
        ),
        info(
            "scene.open",
            "Opens a scene file (relative paths are from the project root). Refuses to drop unsaved changes unless discard. Answers with the `problems` of a scene that uses missing files.",
            object(
                json!({"path": {"type": "string"}, "discard": discard()}),
                &["path"],
            ),
            false,
        ),
        info(
            "scene.save",
            "Saves the scene to its file, or to `path`. Refuses its file when that changed on disk since the editor read it unless force, and another file that is there already unless replace.",
            object(
                json!({"path": {"type": "string"},
                    "force": {"type": "boolean", "description": "write over what another program changed in the scene's file"},
                    "replace": replace()}),
                &[],
            ),
            false,
        ),
        info(
            "scene.autosave",
            "Writes a recovery copy of the scene now if it has unsaved changes (the window does it every 20 seconds); the scene file is untouched.",
            none.clone(),
            false,
        ),
        info(
            "scene.recover",
            "Loads the recovery copy an editor that stopped without saving left for this scene, as unsaved changes; with discard, deletes it. `editor.state` shows a copy under `recovery`.",
            object(json!({"discard": {"type": "boolean"}}), &[]),
            false,
        ),
        info(
            "select",
            "Changes the selection.",
            object(
                json!({"ids": {"type": "array", "items": {"type": "string"}}, "mode": {"enum": ["replace", "add", "toggle", "remove"]}}),
                &["ids"],
            ),
            false,
        ),
        info("select.all", "Selects every node.", none.clone(), false),
        info("select.none", "Clears the selection.", none.clone(), false),
        info(
            "node.create",
            "Adds a node (under `parent`, with `components`) and selects it; the ID is generated when left out.",
            object(
                json!({"id": {"type": "string"}, "parent": {"type": "string"}, "name": {"type": "string"}, "components": {"type": "object"}}),
                &[],
            ),
            true,
        ),
        info(
            "node.add",
            "Adds a ready-made thing (a `kind` of `node.kinds`: cube, lamp, crate, character...) and selects it. It stands on `at`, in the world.",
            object(
                json!({"kind": {"type": "string", "enum": crate::kinds::KINDS.iter().map(|k| k.id).collect::<Vec<_>>()}, "id": {"type": "string"}, "parent": {"type": "string"}, "at": vec3("x, y, z")}),
                &["kind"],
            ),
            true,
        ),
        info(
            "node.kinds",
            "The ready-made things that `node.add` can add to this project's scenes.",
            none.clone(),
            false,
        ),
        info(
            "node.rename",
            "Gives a node another ID and answers with the components that still have the old one as text (`mentions`). Code that looks it up has to be changed too.",
            object(
                json!({"id": {"type": "string"}, "to": {"type": "string"}}),
                &["id", "to"],
            ),
            true,
        ),
        info(
            "node.copy",
            "Copies nodes with everything under them, for `node.paste`, and answers with them. Their place is the one in the world.",
            object(json!({"ids": ids()}), &[]),
            false,
        ),
        info(
            "node.paste",
            "Adds what `node.copy` copied, or `nodes`, where it was in the world and under `parent` (or beside the selection), and selects it.",
            object(
                json!({"nodes": {"type": "array", "items": {"type": "object"}}, "parent": {"type": "string"}}),
                &[],
            ),
            true,
        ),
        info(
            "prefab.save",
            "Makes a prefab of a node and all under it: writes them to the asset `path` (prefabs/ID.scene.json; a path that ends in / is a folder) and puts an instance of it in their place. Undo brings the nodes back and leaves the file.",
            object(
                json!({"id": {"type": "string"}, "path": {"type": "string"},
                       "replace": {"type": "boolean", "description": "write over a file that is there"}}),
                &[],
            ),
            true,
        ),
        info(
            "prefab.open",
            "Opens the prefab of a node, or the one at the asset `path`, to change it everywhere. Saves the open scene first.",
            object(
                json!({"id": {"type": "string"}, "path": {"type": "string"}}),
                &[],
            ),
            false,
        ),
        info(
            "prefab.close",
            "Saves the prefab that prefab.open opened, and goes back to the scene before.",
            object(json!({}), &[]),
            false,
        ),
        info(
            "prefab.unpack",
            "Makes ordinary nodes of prefabs, with the changes made to them.",
            object(json!({"ids": ids()}), &[]),
            true,
        ),
        info(
            "prefab.apply",
            "Writes the changes that one instance has into its prefab, for all of them.",
            object(json!({"id": {"type": "string"}}), &[]),
            true,
        ),
        info(
            "node.delete",
            "Removes nodes and everything under them.",
            object(json!({"ids": ids()}), &[]),
            true,
        ),
        info(
            "node.duplicate",
            "Copies nodes with everything under them, right after the originals, and selects the copies.",
            object(json!({"ids": ids()}), &[]),
            true,
        ),
        info(
            "node.reparent",
            "Moves nodes under `parent` (null: to the top level), before the node `before` or last. They stay where they are in the world, unless `keep_local` leaves their Transform as it is.",
            object(
                json!({"ids": ids(), "parent": {"type": ["string", "null"]}, "before": {"type": "string"}, "keep_local": {"type": "boolean"}}),
                &["parent"],
            ),
            true,
        ),
        info(
            "transform.translate",
            "Moves nodes by `delta` (their Transform.translation).",
            object(json!({"ids": ids(), "delta": vec3("x, y, z")}), &["delta"]),
            true,
        ),
        info(
            "transform.rotate",
            "Turns nodes about `axis` (in the world) by `degrees` (their Transform.rotation).",
            object(
                json!({"ids": ids(), "axis": vec3("axis"), "degrees": {"type": "number"}}),
                &["axis", "degrees"],
            ),
            true,
        ),
        info(
            "transform.scale",
            "Multiplies nodes' Transform.scale by `factor`.",
            object(
                json!({"ids": ids(), "factor": vec3("x, y, z")}),
                &["factor"],
            ),
            true,
        ),
        info(
            "camera.set",
            "Sets the whole viewport camera.",
            object(
                json!({"camera": {"type": "object", "properties": {"mode": {"enum": ["two_d", "three_d"]}, "target": vec3("point"), "yaw": {"type": "number"}, "pitch": {"type": "number"}, "distance": {"type": "number"}, "fov": {"type": "number"}, "height": {"type": "number"}}}}),
                &["camera"],
            ),
            false,
        ),
        info(
            "camera.focus",
            "Centres the camera on nodes (the selection when left out).",
            object(json!({"ids": ids()}), &[]),
            false,
        ),
        info(
            "camera.orbit",
            "Turns the 3D camera by `yaw` and `pitch` radians.",
            object(
                json!({"yaw": {"type": "number"}, "pitch": {"type": "number"}}),
                &["yaw", "pitch"],
            ),
            false,
        ),
        info(
            "camera.pan",
            "Moves the camera target `right` and `up` in view units (fractions of the view height).",
            object(
                json!({"right": {"type": "number"}, "up": {"type": "number"}}),
                &["right", "up"],
            ),
            false,
        ),
        info(
            "camera.zoom",
            "Multiplies the camera distance (3D) or view height (2D) by `factor`.",
            object(
                json!({"factor": {"type": "number", "exclusiveMinimum": 0}}),
                &["factor"],
            ),
            false,
        ),
        info(
            "camera.look",
            "Turns the 3D camera on the spot by `yaw` and `pitch` radians.",
            object(
                json!({"yaw": {"type": "number"}, "pitch": {"type": "number"}}),
                &["yaw", "pitch"],
            ),
            false,
        ),
        info(
            "camera.fly",
            "Moves the 3D camera by world units along where it looks.",
            object(
                json!({"right": {"type": "number"}, "up": {"type": "number"}, "forward": {"type": "number"}}),
                &[],
            ),
            false,
        ),
        info(
            "camera.side",
            "Looks at the same point from one side.",
            object(
                json!({"side": {"enum": ["front", "back", "left", "right", "top", "bottom"]}}),
                &["side"],
            ),
            false,
        ),
        info(
            "camera.to_node",
            "Puts the viewport camera where a node is, looking the way it looks (the selection when left out): what a `Camera` or a spot `Light` sees.",
            object(json!({"id": {"type": "string"}}), &[]),
            false,
        ),
        info(
            "node.to_camera",
            "Puts nodes where the viewport camera is, looking the way it looks: how to aim a `Camera` or a `Light`.",
            object(json!({"ids": ids()}), &[]),
            true,
        ),
        info(
            "node.drop",
            "Puts nodes down on the mesh, model or prefab below them, or else on the ground at height 0.",
            object(json!({"ids": ids()}), &[]),
            true,
        ),
        info(
            "view.mode",
            "Switches the viewport between 2D and 3D.",
            object(json!({"mode": {"enum": ["two_d", "three_d"]}}), &["mode"]),
            false,
        ),
        info(
            "view.ui",
            "Shows or hides the game's on-screen UI in the viewport while editing.",
            object(json!({"shown": {"type": "boolean"}}), &["shown"]),
            false,
        ),
        info(
            "view.level",
            "Shows another level of the scene in the viewport: the node with the `Level` component, or nothing for the main level. Selecting a node shows the level it is in by itself.",
            object(json!({"level": {"type": "string"}}), &[]),
            false,
        ),
        info(
            "gizmo.set",
            "Changes the gizmo's mode, space or snapping.",
            object(
                json!({"mode": {"enum": ["move", "rotate", "scale"]}, "space": {"enum": ["local", "world"]}, "snap": {"type": "boolean"}}),
                &[],
            ),
            false,
        ),
        info(
            "node.hide",
            "Hides or shows nodes in the viewport (not saved in the scene).",
            object(
                json!({"ids": ids(), "hidden": {"type": "boolean"}}),
                &["hidden"],
            ),
            false,
        ),
        info(
            "node.lock",
            "Stops or allows picking nodes in the viewport.",
            object(
                json!({"ids": ids(), "locked": {"type": "boolean"}}),
                &["locked"],
            ),
            false,
        ),
        info(
            "filter.set",
            "Filters the scene tree by text.",
            object(json!({"text": {"type": "string"}}), &["text"]),
            false,
        ),
        info(
            "assets.folder",
            "Shows a folder of the asset root in the asset browser.",
            object(json!({"path": {"type": "string"}}), &["path"]),
            false,
        ),
        info(
            "asset.references",
            "Lists every reference to an asset (file or folder) in the open scene, in every scene file of the project, and in its sprite sheets, materials and particle effects.",
            object(json!({"path": {"type": "string"}}), &["path"]),
            false,
        ),
        info(
            "asset.clips",
            "Lists the animation clips in a model or sprite sheet: the names `Animation.clip` takes, and how long each is.",
            object(json!({"path": {"type": "string"}}), &["path"]),
            false,
        ),
        info(
            "asset.sheet",
            "Makes a sprite sheet of a picture (.png): writes a .sprites.json beside it with the size of a frame, and one clip of all frames to start from. Add it to the scene as a Sprite.",
            object(
                json!({"path": {"type": "string", "description": "the picture"},
                    "width": {"type": "integer", "description": "of a frame, in pixels"},
                    "height": {"type": "integer", "description": "of a frame, in pixels"},
                    "margin": {"type": "integer", "description": "pixels around all frames"},
                    "spacing": {"type": "integer", "description": "pixels between frames"}}),
                &["path", "width", "height"],
            ),
            false,
        ),
        info(
            "asset.rename",
            "Renames (moves) an asset file or folder under the asset root and fixes every reference in scenes, sprite sheets, materials and particle effects: files on disk are rewritten, the open scene changes by one undoable edit (the move itself is not undone). Tile maps and other files that name it are not changed.",
            object(
                json!({"from": {"type": "string"}, "to": {"type": "string"}}),
                &["from", "to"],
            ),
            true,
        ),
        info(
            "asset.delete",
            "Deletes an asset file: moves it to `.quasar/trash` in the project, and says how many places in scenes, sprite sheets, materials and particle effects still use it.",
            object(json!({"path": {"type": "string"}}), &["path"]),
            false,
        ),
        info(
            "asset.instance",
            "Adds a node for an asset: a model (.glb, .gltf, .model.json) as a Mesh, a picture (.png) or sprite sheet (.sprites.json) as a Sprite, a tile map as a TileMap, an effect as Particles, a material (.material.json) as a ball made of it, a scene as a prefab instance; optionally under `parent` and at world position `at`. Selects it. A model with clips gets an Animation, and the answer has its `size` in the world.",
            object(
                json!({"path": {"type": "string"}, "id": {"type": "string"}, "parent": {"type": "string"}, "at": vec3("world position")}),
                &["path"],
            ),
            true,
        ),
        info(
            "layout.set",
            "Replaces the dock layout.",
            object(json!({"layout": {"type": "object"}}), &["layout"]),
            false,
        ),
        info(
            "panel.open",
            "Shows a panel (Scene, Viewport, Inspector, Assets, Console, Terminal, Code, History, Profiler, Memory or a plugin panel): brings its tab to the front, or opens a closed one beside `target` on `side` (left, right, top, bottom or center), else as a tab of the first stack.",
            object(
                json!({"panel": {"type": "string"}, "target": {"type": "string"}, "side": side_schema()}),
                &["panel"],
            ),
            false,
        ),
        info(
            "panel.close",
            "Closes a panel (the Viewport stays). `panel.open` brings it back.",
            object(json!({"panel": {"type": "string"}}), &["panel"]),
            false,
        ),
        info(
            "panel.move",
            "Moves a panel beside another panel's stack (`side` left, right, top or bottom), into it as a tab (`center`), or, without `target`, along a whole edge of the window (e.g. the Terminal to the right: {\"panel\": \"Terminal\", \"side\": \"right\"}).",
            object(
                json!({"panel": {"type": "string"}, "target": {"type": "string"}, "side": side_schema()}),
                &["panel", "side"],
            ),
            false,
        ),
        info(
            "panel.float",
            "Tears a panel off into a window of its own (the window shows it when one is open), at `rect` [x, y, width, height] on the screen or where the window likes. The Viewport stays. `panel.dock` puts it back.",
            object(
                json!({"panel": {"type": "string"}, "rect": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4}}),
                &["panel"],
            ),
            false,
        ),
        info(
            "panel.dock",
            "Puts a floating panel's window back in the main window: its panels return where they were.",
            object(json!({"panel": {"type": "string"}}), &["panel"]),
            false,
        ),
        info(
            "play",
            "Starts (or resumes) play mode: the game runs on a copy of the scene, inside the editor or, with `process`, as its own process (the project's play_command) attached over remote control.",
            object(json!({"process": {"type": "boolean"}}), &[]),
            false,
        ),
        info(
            "pause",
            "Freezes the play world's clock.",
            none.clone(),
            false,
        ),
        info(
            "step",
            "Runs the paused play world for `ticks` ticks (default 1).",
            object(json!({"ticks": {"type": "integer", "minimum": 1}}), &[]),
            false,
        ),
        info(
            "stop",
            "Ends play mode; with `keep`, play-time changes to scene nodes become undoable edits.",
            object(json!({"keep": {"type": "boolean"}}), &[]),
            false,
        ),
        info(
            "play.view",
            "Chooses what the viewport shows while the game plays inside the editor: `game` (the game's own camera, as the player sees it) or `scene` (the running scene through the editor's camera).",
            object(json!({"view": {"enum": ["game", "scene"]}}), &["view"]),
            false,
        ),
        info(
            "play.focus",
            "Gives the editor window's keyboard and mouse to the running game, or (false) takes them back.",
            object(json!({"focused": {"type": "boolean"}}), &[]),
            false,
        ),
        info(
            "play.state",
            "Changes the running game's state by name, such as `Paused` or `Screen::Paused`: `set` it instead of all others, `push` it on top of them, or `leave` it with all on top of it. Answers with the states the game has and is in, which `editor.state` also gives as `play_states`; without an argument it only answers.",
            object(
                json!({"set": {"type": "string"}, "push": {"type": "string"}, "leave": {"type": "string"}}),
                &[],
            ),
            false,
        ),
        info(
            "play.input",
            "Plays the running game: input lines applied in order in its next frame, such as `press KeyD`, `release KeyD`, `tap Space`, `click Left`, `cursor 640 360`, `motion 4 0`, `scroll 0 1`, `text hello`, `padpress south`, `padaxis left_stick_x 0.5`, `releaseall`. A pressed key stays down until released.",
            object(
                json!({"events": {"type": "array", "items": {"type": "string"}}}),
                &["events"],
            ),
            false,
        ),
        info(
            "doc.open",
            "Opens a plugin document (a tile map, voxel structure, clip...) by its path under the asset folder (as kind, when the file name doesn't say) and, unless activate is false, makes it the one tools edit.",
            object(
                json!({"path": {"type": "string"}, "kind": {"type": "string"}, "activate": {"type": "boolean"}}),
                &["path"],
            ),
            false,
        ),
        info(
            "doc.edit",
            "Applies one operation to a plugin document (the active one when path is left out); undoable. Each document kind documents its operations.",
            object(
                json!({"path": {"type": "string"}, "op": {"type": "object"}}),
                &["op"],
            ),
            false,
        ),
        info(
            "doc.save",
            "Writes a plugin document, or every changed one when path is left out. Refuses a file that changed on disk since the editor read it unless force.",
            object(
                json!({"path": {"type": "string"}, "force": {"type": "boolean"}}),
                &[],
            ),
            false,
        ),
        info(
            "doc.reload",
            "Reads a plugin document from its file again, dropping its unsaved changes and undo steps.",
            object(json!({"path": {"type": "string"}}), &["path"]),
            false,
        ),
        info(
            "doc.check",
            "Looks whether the files of the open scene and documents changed on disk: reads those again that have no unsaved changes, and reports conflicts for the others.",
            none.clone(),
            false,
        ),
        info(
            "doc.autosave",
            "Writes recovery copies of changed documents now (the window does it every 20 seconds); the files themselves are untouched.",
            none.clone(),
            false,
        ),
        info(
            "doc.recover",
            "Loads the recovery copy an earlier editor session left for a document as unsaved changes, or deletes it with discard.",
            object(
                json!({"path": {"type": "string"}, "discard": {"type": "boolean"}}),
                &["path"],
            ),
            false,
        ),
        info(
            "doc.close",
            "Closes a plugin document; refuses unsaved changes unless discard.",
            object(
                json!({"path": {"type": "string"}, "discard": {"type": "boolean"}}),
                &["path"],
            ),
            false,
        ),
        info(
            "doc.list",
            "Lists open plugin documents with their kind, dirty flag and summary.",
            none.clone(),
            false,
        ),
        info(
            "tool.select",
            "Activates a plugin viewport tool by id, or the transform gizmo when tool is left out.",
            object(json!({"tool": {"type": "string"}}), &[]),
            false,
        ),
        info(
            "tool.set",
            "Merges settings (an object) into a tool's settings, such as the tile or block it paints.",
            object(
                json!({"tool": {"type": "string"}, "settings": {"type": "object"}}),
                &["tool", "settings"],
            ),
            false,
        ),
        info(
            "stats",
            "The editor's own measurements: frame and action times (microseconds), redraws, heap use when counted, scene size and undo depth.",
            none.clone(),
            false,
        ),
        info(
            "theme.set",
            "Sets the window's theme: dark, light or midnight.",
            object(
                json!({"name": {"enum": crate::workbench::THEMES}}),
                &["name"],
            ),
            false,
        ),
        info(
            "shortcut.set",
            "Binds a key chord (such as ctrl+shift+b or f9) to an action line such as 'camera.zoom factor=0.5', or removes the binding when action is left out.",
            object(
                json!({"chord": {"type": "string"}, "action": {"type": "string"}}),
                &["chord"],
            ),
            false,
        ),
        info(
            "screenshot",
            "Writes a PNG of the editor window.",
            object(
                json!({"path": {"type": "string"}, "width": {"type": "integer"}, "height": {"type": "integer"}}),
                &["path"],
            ),
            false,
        ),
    ]
}
