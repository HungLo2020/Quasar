//! The editor window's interface: a menu bar, a toolbar and dockable
//! panels ([`PANELS`], and those of plugins) on `quasar-ui`, working on an
//! [`Editor`].
//!
//! The workbench owns no window or renderer. The host feeds it a
//! [`UiInput`] per frame, draws [`Workbench::ui`], in the viewport the grid
//! ([`view::ground_grid`]) with [`Workbench::overlay_paint`] and
//! [`Workbench::tool_paint`] over it, and turns key presses into
//! [`Workbench::shortcut`] chords. Every change a person makes is one
//! [`ActionRequest`] performed on the editor, the same request an agent
//! sends over remote control or a script lists, so
//! [`WorkbenchOutput::performed`] replayed with `editor run` gives the
//! same scene. Only view details (tree folding, scroll positions, the
//! open menu) stay inside the workbench.
use crate::action::{ActionRequest, EditorAction, SelectMode};
use crate::choices;
use crate::code_panel::KeyFocus;
use crate::plugin::PanelItem;
use crate::state::{
    CameraState, GizmoMode, GizmoSpace, PlayMode, PlayState, PlayView, ViewMode, ViewSide,
};
use crate::unsaved::Leaving;
use crate::view::{self, GizmoDrag, GizmoHandle, ViewCamera, ViewPaint};
use crate::xform::{self, Xform};
use crate::{AssetBrowser, EditCommand, Editor, Placeable, PlayStates};
use quasar_input::Key;
use quasar_ui::CursorHint;
use quasar_ui::dock::{DockArea, DockAreaEvent, DockAxis, DockFrame, DockLayout, DockNode};
use quasar_ui::menu::{ContextMenu, Menu, MenuBar, MenuEvent, MenuItem};
use quasar_ui::property::{PropertyAsk, PropertyGrid, PropertyRow, PropertyValue};
use quasar_ui::tree::{TreeItem, TreeRow, TreeState};
use quasar_ui::{
    ActionId, Color, Edges, Layer, LayoutItem, Length, NodeId, NodeStyle, PanelLayout,
    PointerButton, Rect, StackDirection, TextMeasure, TextStyle, Theme, Ui, UiEvent, UiInput,
    UiText, UiValue, Vec2, Widget, WidgetColors,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod add;
mod copies;
mod inspector;
mod tree;
mod viewport;
use inspector::asset_edit;
pub use inspector::{clip_choices, property_request, property_rows};
pub use viewport::FlyKeys;

pub const SCENE: &str = "Scene";
pub const VIEWPORT: &str = "Viewport";
pub const INSPECTOR: &str = "Inspector";
pub const ASSETS: &str = "Assets";
pub const CONSOLE: &str = "Console";
pub const HISTORY: &str = "History";
pub const PROFILER: &str = "Profiler";
pub const MEMORY: &str = "Memory";
pub use crate::code_panel::{CODE, TERMINAL};
/// Every panel.
pub const PANELS: [&str; 10] = [
    SCENE, VIEWPORT, INSPECTOR, ASSETS, CONSOLE, HISTORY, PROFILER, MEMORY, CODE, TERMINAL,
];

/// `Widget::Custom` kind of the viewport.
pub const VIEWPORT_KIND: u64 = 0x5155_4544_5650; // "QUEDVP"

const MENU_HEIGHT: f32 = 26.0;
const TOOLBAR_HEIGHT: f32 = 34.0;
const STATUS_HEIGHT: f32 = 26.0;
const COMMAND_BASE: u64 = 0x5745_0000_0000; // "WE"
/// Image IDs of asset thumbnails start here.
pub const THUMB_BASE: u64 = 0x5448_0000_0000; // "TH"

/// The default arrangement: Scene and Assets on the left, the viewport
/// above Console and History in the middle, the Inspector on the right.
pub fn default_layout() -> DockLayout {
    layout_with(&[])
}

/// The default layout with plugin panels as tabs beside the Console.
pub fn default_layout_for(editor: &Editor) -> DockLayout {
    let panels: Vec<&str> = editor
        .plugins()
        .panels
        .iter()
        .map(|p| p.title.as_str())
        .collect();
    layout_with(&panels)
}

fn layout_with(extra: &[&str]) -> DockLayout {
    let mut bottom = vec![CONSOLE, TERMINAL, HISTORY, PROFILER, MEMORY];
    bottom.extend(extra.iter().filter(|p| !PANELS.contains(p)));
    DockLayout::new(DockNode::split(
        DockAxis::Horizontal,
        0.2,
        DockNode::split(
            DockAxis::Vertical,
            0.6,
            DockNode::tabs(&[SCENE]),
            DockNode::tabs(&[ASSETS]),
        ),
        DockNode::split(
            DockAxis::Horizontal,
            0.74,
            DockNode::split(
                DockAxis::Vertical,
                0.74,
                DockNode::tabs(&[VIEWPORT, CODE]),
                DockNode::tabs(&bottom),
            ),
            DockNode::tabs(&[INSPECTOR]),
        ),
    ))
}

/// A dock for the editor's panels: the viewport can't be closed or float;
/// other tabs dragged out of the window tear off into windows of their own.
fn new_dock(layout: DockLayout) -> DockArea {
    let mut dock = DockArea::new(layout);
    dock.set_fixed(&[VIEWPORT]);
    dock.tear_off = true;
    dock
}

/// Size of a floating panel window when its panel's size is unknown.
const FLOAT_SIZE: (f32, f32) = (480.0, 600.0);

/// The editor's built-in themes (`theme.set {"name": ..}`).
pub const THEMES: [&str; 3] = ["dark", "light", "midnight"];

/// A built-in theme by name (see [`THEMES`]); unknown names are dark.
pub fn editor_theme_named(name: &str) -> Theme {
    let mut t = editor_theme();
    match name {
        "light" => {
            t.name = "light".into();
            t.background = Color::rgb(214, 218, 225);
            t.panel = Color::rgb(236, 238, 242);
            t.panel_alt = Color::rgb(224, 228, 234);
            t.text = Color::rgb(28, 32, 40);
            t.dim_text = Color::rgb(82, 90, 104);
            t.button = Color::rgb(210, 215, 224);
            t.button_hover = Color::rgb(194, 202, 216);
            t.button_active = Color::rgb(126, 160, 214);
            t.selection = Color::rgb(160, 190, 232);
            t.track = Color::rgb(250, 251, 253);
            t.accent = Color::rgb(30, 100, 200);
            t.focus = t.accent;
        }
        "midnight" => {
            t.name = "midnight".into();
            t.background = Color::rgb(12, 13, 18);
            t.panel = Color::rgb(20, 22, 30);
            t.panel_alt = Color::rgb(28, 31, 42);
            t.button = Color::rgb(34, 38, 52);
            t.button_hover = Color::rgb(46, 52, 72);
            t.button_active = Color::rgb(90, 70, 150);
            t.selection = Color::rgb(70, 56, 120);
            t.accent = Color::rgb(170, 140, 255);
            t.focus = t.accent;
        }
        _ => {}
    }
    t
}

/// The keys shortcuts can use, with their names in a chord: letters, digits,
/// `num0` to `num9` on the number pad, `f1` to `f12`, `up`, `space`, `/` and
/// so on.
pub(crate) fn chord_keys() -> &'static [(Key, String)] {
    const NAMED: &[(Key, &str)] = &[
        (Key::Delete, "delete"),
        (Key::Escape, "escape"),
        (Key::Home, "home"),
        (Key::End, "end"),
        (Key::PageUp, "pageup"),
        (Key::PageDown, "pagedown"),
        (Key::Insert, "insert"),
        (Key::Backspace, "backspace"),
        (Key::Enter, "enter"),
        (Key::Tab, "tab"),
        (Key::Space, "space"),
        (Key::ArrowUp, "up"),
        (Key::ArrowDown, "down"),
        (Key::ArrowLeft, "left"),
        (Key::ArrowRight, "right"),
        (Key::Minus, "-"),
        (Key::Equal, "="),
        (Key::Comma, ","),
        (Key::Period, "."),
        (Key::Slash, "/"),
        (Key::Backslash, "\\"),
        (Key::Semicolon, ";"),
        (Key::Quote, "'"),
        (Key::Backquote, "`"),
        (Key::BracketLeft, "["),
        (Key::BracketRight, "]"),
    ];
    static KEYS: std::sync::OnceLock<Vec<(Key, String)>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        let letters = ('A'..='Z').map(|c| (format!("Key{c}"), c.to_ascii_lowercase().to_string()));
        let digits = (0..=9).map(|d| (format!("Digit{d}"), d.to_string()));
        let pad = (0..=9).map(|d| (format!("Numpad{d}"), format!("num{d}")));
        let functions = (1..=12).map(|f| (format!("F{f}"), format!("f{f}")));
        let all = letters.chain(digits).chain(pad).chain(functions);
        let named = NAMED.iter().map(|(key, name)| (*key, (*name).to_owned()));
        all.filter_map(|(code, name)| Some((Key::from_name(&code)?, name)))
            .chain(named)
            .collect()
    })
}

/// A chord in the form shortcuts use: lower case, modifiers first in the
/// order ctrl, alt, shift (`Shift+Ctrl+B` is `ctrl+shift+b`). Refuses keys
/// that no shortcut can use.
pub fn normalize_chord(chord: &str) -> Result<String, String> {
    let parts: Vec<String> = chord
        .split('+')
        .map(|p| p.trim().to_ascii_lowercase())
        .collect();
    let (key, mods) = parts.split_last().ok_or("empty chord")?;
    if key.is_empty() {
        return Err(format!("'{chord}' has no key"));
    }
    if !chord_keys().iter().any(|(_, name)| name == key) {
        return Err(format!(
            "no key '{key}' in '{chord}': a key is a letter, a digit, num0 to num9, f1 to f12, \
             a sign such as / or one of delete, escape, home, end, pageup, pagedown, insert, \
             backspace, enter, tab, space, up, down, left, right"
        ));
    }
    let mut out = Vec::new();
    for m in ["ctrl", "alt", "shift"] {
        if mods
            .iter()
            .any(|x| x == m || (m == "ctrl" && x == "control"))
        {
            out.push(m.to_owned());
        }
    }
    if let Some(bad) = mods
        .iter()
        .find(|x| !["ctrl", "control", "alt", "shift"].contains(&x.as_str()))
    {
        return Err(format!("unknown modifier '{bad}' in '{chord}'"));
    }
    out.push(key.clone());
    Ok(out.join("+"))
}

/// Actions matching a palette search, best first: names that start with
/// the text, then names that contain it, then descriptions that do.
pub fn palette_matches(actions: &[crate::ActionInfo], text: &str) -> Vec<crate::ActionInfo> {
    let word = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut scored: Vec<(u8, &crate::ActionInfo)> = actions
        .iter()
        .filter_map(|a| {
            let name = a.name.to_ascii_lowercase();
            let score = if word.is_empty() || name.starts_with(&word) {
                0
            } else if name.contains(&word) {
                1
            } else if a.description.to_ascii_lowercase().contains(&word) {
                2
            } else {
                return None;
            };
            Some((score, a))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    scored.into_iter().map(|(_, a)| a.clone()).collect()
}

/// Required argument names of an action.
fn required_args(info: &crate::ActionInfo) -> Vec<String> {
    info.args
        .get("required")
        .and_then(Value::as_array)
        .map(|r| {
            r.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The editor's compact dark theme.
pub fn editor_theme() -> Theme {
    let mut t = Theme::modern();
    t.name = "dark".into();
    t.background = Color::rgb(30, 33, 40);
    t.panel = Color::rgb(37, 41, 50);
    t.panel_alt = Color::rgb(44, 49, 60);
    t.button = Color::rgb(52, 58, 71);
    t.button_hover = Color::rgb(64, 73, 90);
    t.button_active = Color::rgb(74, 98, 140);
    t.font_size = 14.0;
    t.heading_size = 16.0;
    t.small_size = 12.0;
    t.row_height = 24.0;
    t.padding = 6.0;
    t.gap = 4.0;
    t.modal_outline = false;
    t.focus = t.accent;
    t.focus_width = 1.0;
    t.control_inset = 3.0;
    t.scroll_bar = 8.0;
    t
}

/// Decides when the window draws: after new input, when the workbench
/// shows something new ([`Workbench::paint_key`]), and every frame while
/// the game plays. An idle editor draws nothing, so it uses no GPU.
#[derive(Clone, Debug, Default)]
pub struct RedrawGate {
    input: String,
    paint: u64,
    pending: u8,
    started: bool,
}

impl RedrawGate {
    /// Call once per frame after [`Workbench::update`] with that frame's
    /// input; true when the frame should be drawn.
    pub fn should_draw(&mut self, bench: &Workbench, editor: &Editor, input: &UiInput) -> bool {
        let input = format!("{input:?}");
        let paint = bench.paint_key(editor);
        if !self.started || input != self.input || paint != self.paint {
            self.started = true;
            self.input = input;
            self.paint = paint;
            // One more frame after a change, for state that settles the
            // frame after the input that caused it.
            self.pending = 2;
        }
        if editor.state().play.mode == PlayMode::Playing || bench.loading.get() {
            self.pending = self.pending.max(1);
        }
        if self.pending > 0 {
            self.pending -= 1;
            true
        } else {
            false
        }
    }
}

/// The open scene's file, as short as the project allows.
pub(crate) fn scene_name(editor: &Editor) -> String {
    let Some(path) = &editor.state().scene_path else {
        return "new scene".into();
    };
    let root = editor.project_root();
    let short = root.and_then(|root| path.strip_prefix(root).ok());
    short.unwrap_or(path).display().to_string()
}

/// The status line after an action worked, and answered `done`.
fn done_text(editor: &Editor, action: &str, done: &Value) -> String {
    let path = done["path"].as_str().unwrap_or_default();
    // What an action on nodes was done to: they are selected.
    let nodes = match editor.state().selection.as_slice() {
        [] => "nothing".to_owned(),
        [one] => one.clone(),
        more => format!("{} nodes", more.len()),
    };
    match action {
        "select" => format!("Selected {nodes}"),
        "transform.translate" | "node.drop" | "node.to_camera" => format!("Moved {nodes}"),
        "transform.rotate" => format!("Turned {nodes}"),
        "transform.scale" => format!("Scaled {nodes}"),
        "node.add" | "node.create" | "asset.instance" => format!("Added {nodes}"),
        "node.duplicate" => format!("Copied as {nodes}"),
        "node.copy" => format!("Copied {nodes}"),
        "node.paste" => format!("Pasted {nodes}"),
        "node.delete" => "Deleted: Ctrl+Z brings it back".into(),
        "node.rename" => format!("Renamed to {nodes}"),
        "node.reparent" => format!("Moved {nodes} in the tree"),
        "node.hide" => "Hidden or shown in the view; the game is as before".into(),
        "node.lock" => "Locked or unlocked for clicks in the view".into(),
        "edit" => match editor.session().history().last() {
            Some(change) => change.summary(),
            None => "Changed".into(),
        },
        "play" => "Playing on a copy of the scene: Stop (F8) puts it back".into(),
        "pause" => "Paused: F5 goes on, F7 runs one tick".into(),
        "step" => "Stepped one tick".into(),
        "stop" => "Stopped".into(),
        "play.focus" => "Playing".into(),
        "scene.save" | "code.save" | "doc.save" | "editor.save" | "preferences.set" => {
            "Saved".into()
        }
        "editor.reload" => "Building your code".into(),
        "scene.open" => "Opened".into(),
        "prefab.save" => format!("Saved as {path}"),
        "prefab.apply" => format!("Changed {path}, for all that use it"),
        "prefab.open" => "Opened the prefab".into(),
        "prefab.close" => "Back in the scene".into(),
        "prefab.unpack" => "Unpacked: these are ordinary nodes now".into(),
        "project.main_scene" => "The game starts with this scene now".into(),
        "undo" => "Undone".into(),
        "redo" => "Redone".into(),
        // The window shows what these did.
        _ => "ready".into(),
    }
}

/// What one frame did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkbenchOutput {
    /// The requests performed this frame, in order, with their results.
    pub performed: Vec<(ActionRequest, Result<Value, String>)>,
    /// The person chose File > Quit.
    pub quit: bool,
    /// The person wants the list of projects (File > Projects).
    pub projects: bool,
    /// A web page or folder to show, from the Help and File menus.
    pub page: Option<String>,
}

/// The guide on the web.
const GUIDE: &str = "https://hunglo2020.github.io/Quasar/";

/// The keys of the editor for Help > Keyboard shortcuts, by what they are
/// for.
const SHORTCUTS: &[(&str, &str)] = &[
    ("Play, pause, step, stop", "F5, F6, F7, F8"),
    ("Build new code and reopen", "Ctrl+Shift+R"),
    ("Every command", "Ctrl+Shift+P or F1"),
    ("Save, open a scene", "Ctrl+S, Ctrl+O"),
    ("Undo, redo", "Ctrl+Z, Ctrl+Shift+Z"),
    ("Move, rotate, scale", "W, E, R"),
    ("Look at the selection", "F"),
    ("Duplicate, delete", "Ctrl+D, Delete"),
    ("Find a file, find in all files", "Ctrl+P, Ctrl+Shift+F"),
    ("Go to line, complete (in code)", "Ctrl+G, Ctrl+Space"),
    ("Maximize the panel", "Ctrl+M"),
];

/// What a dialog that is only to be read shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Help {
    Shortcuts,
    About,
    /// A title and its lines ([`Workbench::tell`]).
    Told(String, Vec<String>),
}

/// Something a button or menu item does.
#[derive(Clone, Debug)]
enum Command {
    Act(ActionRequest),
    Tab(String),
    /// Closes an open panel or reopens a closed one (`ui:panel:NAME`).
    TogglePanel(String),
    /// Maximizes the viewport's (or the hovered panel's) stack, or restores.
    Maximize,
    /// Floats the panel last under the pointer in a window of its own.
    Float,
    /// Puts every floating panel back in the main window.
    DockAll,
    /// Opens the list of things to add, to the scene or into the selection.
    Add {
        inside: bool,
    },
    Rename,
    Copy,
    Cut,
    Paste,
    /// Opens the list of components the selected node can add.
    AddComponent,
    /// Opens the menu of the running game's states.
    PlayStates,
    AddComponentNamed(String),
    RemoveComponent(String),
    CopyComponent(String),
    Instance,
    AssetsUp,
    RefreshAssets,
    RenameAsset,
    AssetReferences,
    ResetLayout,
    Palette,
    /// Opens the palette with a command line to finish (`ui:palette:LINE`).
    PaletteWith(String),
    /// Opens a form for an action's arguments (`ui:form:ACTION`).
    Form(String),
    /// The same, filled in with the arguments the request has
    /// (`ui:ask:REQUEST`).
    Ask(ActionRequest),
    FormSubmit,
    FormCancel,
    /// Shows a panel, then performs the request (`ui:show:PANEL:REQUEST`).
    ShowAct(String, ActionRequest),
    Quit,
    /// Shows the list of projects.
    Projects,
    /// Shows the guide.
    Guide,
    /// Shows the finished game's folder.
    Finished,
    /// Opens or closes what Help shows.
    Help(Option<Help>),
    /// An answer to the question about unsaved work.
    Leave(Answer),
    /// Decides later which version of a file stays.
    CloseConflict,
}

/// Saves the scene to its file.
const SAVE: EditorAction = EditorAction::SceneSave {
    path: None,
    force: false,
    replace: false,
};

/// What to do about unsaved work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Save,
    Discard,
    Cancel,
}

/// The open question about unsaved work.
#[derive(Clone, Debug)]
struct Ask {
    leaving: Leaving,
    lost: Vec<crate::unsaved::Unsaved>,
    /// Why saving failed.
    error: Option<String>,
}

impl Command {
    /// Menu items carry commands as text.
    fn from_text(text: &str) -> Option<Self> {
        match text {
            "ui:quit" => Some(Self::Quit),
            "ui:projects" => Some(Self::Projects),
            "ui:finished" => Some(Self::Finished),
            "ui:guide" => Some(Self::Guide),
            "ui:shortcuts" => Some(Self::Help(Some(Help::Shortcuts))),
            "ui:about" => Some(Self::Help(Some(Help::About))),
            "ui:reset_layout" => Some(Self::ResetLayout),
            "ui:add" => Some(Self::Add { inside: false }),
            "ui:add:inside" => Some(Self::Add { inside: true }),
            "ui:rename" => Some(Self::Rename),
            "ui:copy" => Some(Self::Copy),
            "ui:cut" => Some(Self::Cut),
            "ui:paste" => Some(Self::Paste),
            "ui:maximize" => Some(Self::Maximize),
            "ui:float" => Some(Self::Float),
            "ui:dock_all" => Some(Self::DockAll),
            t if t.starts_with("ui:panel:") => {
                Some(Self::TogglePanel(t["ui:panel:".len()..].to_owned()))
            }
            "ui:instance" => Some(Self::Instance),
            "ui:uses" => Some(Self::AssetReferences),
            "ui:refresh_assets" => Some(Self::RefreshAssets),
            "ui:palette" => Some(Self::Palette),
            t if t.starts_with("ui:palette:") => {
                Some(Self::PaletteWith(t["ui:palette:".len()..].to_owned()))
            }
            t if t.starts_with("ui:show:") => {
                let (panel, line) = t["ui:show:".len()..].split_once(':')?;
                let request = ActionRequest::parse_command(line).ok()?;
                Some(Self::ShowAct(panel.to_owned(), request))
            }
            t if t.starts_with("ui:tab:") => Some(Self::Tab(t["ui:tab:".len()..].to_owned())),
            t if t.starts_with("ui:ask:") => {
                let request = ActionRequest::parse_command(&t["ui:ask:".len()..]).ok()?;
                Some(Self::Ask(request))
            }
            t if t.starts_with("ui:form:") => Some(Self::Form(t["ui:form:".len()..].to_owned())),
            t if t.starts_with("ui:remove_component:") => Some(Self::RemoveComponent(
                t["ui:remove_component:".len()..].to_owned(),
            )),
            t if t.starts_with("ui:copy_component:") => Some(Self::CopyComponent(
                t["ui:copy_component:".len()..].to_owned(),
            )),
            t if t.starts_with("ui:add_component:") => Some(Self::AddComponentNamed(
                t["ui:add_component:".len()..].to_owned(),
            )),
            _ => ActionRequest::parse_command(text).ok().map(Self::Act),
        }
    }
}

fn as_text(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn act(action: EditorAction) -> Command {
    Command::Act(action.into())
}

fn act_text(action: EditorAction) -> String {
    serde_json::to_string(&ActionRequest::from(action)).expect("requests serialize")
}

#[derive(Clone, Debug)]
enum Drag {
    Gizmo(GizmoDrag),
    Camera {
        pan: bool,
        start: [f32; 2],
        button: PointerButton,
    },
    /// Looking around and flying, from where the pointer was last.
    Look {
        last: [f32; 2],
    },
    /// Selecting with a rectangle.
    Box {
        start: [f32; 2],
        to: [f32; 2],
        additive: bool,
    },
    Asset {
        index: usize,
        start: [f32; 2],
        active: bool,
    },
    /// A row of the scene tree, and with it the selection.
    Rows(tree::RowDrag),
    /// A plugin tool gesture: pointer positions so far.
    Tool {
        points: Vec<[f32; 2]>,
        shift: bool,
        control: bool,
    },
    /// A part of the game's UI, and what a click without a move selects.
    Ui {
        drag: crate::ui_view::UiDrag,
        click: Option<String>,
    },
    /// Nodes in the 2D view, and what a click without a move selects.
    Move {
        drag: crate::flat::FlatMove,
        click: Option<String>,
    },
    /// A sprite's edges.
    Size(crate::flat::FlatDrag),
    /// A box around what to select, and what a click without a move does.
    Band {
        start: [f32; 2],
        additive: bool,
        click: Option<String>,
    },
}

#[derive(Default)]
struct Parts {
    commands: Vec<Command>,
    named: Vec<(String, NodeId)>,
    viewport: Option<NodeId>,
    tree: Option<NodeId>,
    /// The row of the tree to scroll to: what was selected since the last
    /// time.
    show_row: Option<usize>,
    filter: Option<NodeId>,
    rename_node: Option<NodeId>,
    add_input: Option<NodeId>,
    add_list: Option<NodeId>,
    name: Option<NodeId>,
    grids: Vec<PropertyGrid>,
    /// The bands above the components in the inspector.
    heads: Vec<(NodeId, String)>,
    /// The panel of an open list or colour picker.
    popup: Option<NodeId>,
    console: Option<NodeId>,
    assets: Option<NodeId>,
    asset_tiles: Vec<(NodeId, usize)>,
    rename: Option<NodeId>,
    status: Option<NodeId>,
    palette_input: Option<NodeId>,
    /// The open form's inputs and the field each edits.
    form_inputs: Vec<(NodeId, usize)>,
    /// The console's log list (it follows new lines).
    console_list: Option<NodeId>,
    palette_list: Option<NodeId>,
    /// Plugin panel pictures: image ID and file.
    images: Vec<(u64, std::path::PathBuf)>,
    /// Inputs of plugin panels, by their path in `grids`: the request a
    /// change performs, and the argument that takes the new value.
    fields: BTreeMap<String, (ActionRequest, String)>,
    /// Moving pictures of plugin panels.
    films: Vec<Film>,
}

/// A [`PanelItem::Film`] on screen.
struct Film {
    node: NodeId,
    frames: Vec<([f32; 4], f32)>,
    /// The frame it shows.
    shown: usize,
}

/// One entry of the asset panel: a folder or a file.
#[derive(Clone, Debug, PartialEq)]
struct AssetItem {
    path: String,
    folder: bool,
    scene: bool,
    /// Width and height of a picture.
    size: Option<(u32, u32)>,
}

/// See the module docs.
pub struct Workbench {
    /// Whether the scene moves by itself, at the editor's revision.
    moves: std::cell::Cell<Option<(u64, bool)>>,
    ui: Ui,
    theme: Theme,
    /// The panels' dock: tab bars, splitters, moving and closing panels.
    dock: DockArea,
    layout_source: Option<Value>,
    menubar: MenuBar,
    context: Option<ContextMenu>,
    /// The floating window that the open menu or list is in, if it isn't
    /// the main one.
    popup_in: Option<u32>,
    tree: TreeState,
    tree_rows: Vec<TreeRow>,
    tree_scroll: usize,
    /// The selection that the tree was last unfolded to show.
    revealed: Vec<String>,
    /// The mouse button is down, or came up in this frame.
    pressed: bool,
    /// The node whose new name is being typed.
    renaming: Option<String>,
    /// The list of things to add, while it is open.
    adding: Option<add::Adding>,
    /// An action's arguments being filled in (a dialog).
    form: Option<crate::form::Form>,
    /// What the Help menu shows over the window.
    help: Option<Help>,
    /// The question about unsaved work that waits for an answer.
    ask: Option<Ask>,
    /// Saving was refused: asks which version of a file stays, while one is
    /// in conflict.
    resolving: bool,
    /// What goes on once the scene has got a file in the save form.
    after_save: Option<Leaving>,
    /// The form field that had focus, kept across rebuilds.
    form_focus: usize,
    /// Components folded away in the inspector.
    folded: std::collections::BTreeSet<String>,
    /// Whether changing one number of a scale changes all of them; `None`
    /// is for models and prefabs only.
    link_scale: Option<bool>,
    /// The open colour picker.
    picking: Option<inspector::Picking>,
    asset_index: usize,
    asset_items: Vec<AssetItem>,
    /// The folder that `asset_items` is of.
    asset_folder: Option<String>,
    browser: Option<AssetBrowser>,
    assets_dirty: bool,
    thumbs: BTreeMap<String, u64>,
    parts: Parts,
    built: Option<BuildKey>,
    generation: u64,
    rect: Rect,
    scale: f32,
    drag: Option<Drag>,
    preview: Option<EditorAction>,
    camera_preview: Option<CameraState>,
    ui_preview: Option<crate::ui_view::UiMove>,
    flat_view: std::cell::RefCell<crate::flat::FlatView>,
    size_preview: Option<crate::flat::FlatSize>,
    /// The flat thing under the pointer.
    over: Option<String>,
    /// The other corner of a box that is being dragged.
    band: Option<[f32; 2]>,
    ui_view: std::cell::RefCell<crate::ui_view::UiView>,
    /// The viewport is still loading what it shows.
    loading: std::cell::Cell<bool>,
    /// The game's renderer drew the scene in the viewport.
    drawn: std::cell::Cell<bool>,
    fly: viewport::Fly,
    hot: Option<GizmoHandle>,
    status: String,
    out: WorkbenchOutput,
    /// The command palette's text while it is open.
    palette: Option<String>,
    palette_items: Vec<crate::ActionInfo>,
    /// Seconds since a stats panel last refreshed.
    stats_age: f32,
    /// Seconds since open documents' files were last checked on disk.
    disk_age: f32,
    /// Seconds since unsaved documents were last copied for recovery.
    autosave_age: f32,
    /// [`Workbench::world`] without a drag preview, for the scene it was
    /// computed from ([`Editor::scene_key`] and the hidden nodes).
    world_cache: std::cell::RefCell<Option<(WorldKey, SharedWorld)>>,
    /// The Code and Terminal panels.
    code: crate::code_panel::CodePanels,
    /// The pointer at the last update.
    last_pointer: Option<Vec2>,
    /// The running game had the keyboard last frame.
    play_focused: bool,
    /// [`crate::code_panel::CodePanels::ui_key`] when last built.
    code_key: u64,
    /// The main window's panel last under the pointer (outside menus):
    /// what Window > Float panel floats.
    last_panel: Option<String>,
    /// Panels floating in windows of their own: one surface each, in the
    /// order of the layout's floats.
    floats: Vec<FloatSurface>,
    /// The float whose surface is swapped in while it updates.
    current_float: Option<u32>,
    /// A float's dock changed while it updated (its panels go back into
    /// the layout after).
    float_dirty: bool,
    /// Panels a float asked to show that live elsewhere.
    pending_show: Vec<String>,
    /// A tab torn out of a float: the panel and where it was let go.
    pending_tear: Option<(String, Vec2)>,
    /// The main window's place on the screen (for tearing panels off at
    /// the pointer and dropping them back from other windows).
    screen: Option<Rect>,
}

/// Build key of a surface: session revision, view state, log length and
/// workbench generation.
type BuildKey = (u64, u64, usize, u64);

/// One floating panel window's UI: the workbench swaps it in while it
/// updates that window, so panels build and behave as in the main window.
struct FloatSurface {
    id: u32,
    ui: Ui,
    parts: Parts,
    code: crate::code_panel::CodeSurface,
    /// The window's own dock, holding the float's panels.
    dock: DockArea,
    rect: Rect,
    scale: f32,
    built: Option<BuildKey>,
    last_pointer: Option<Vec2>,
    drag: Option<Drag>,
    tree_scroll: usize,
    /// The window's place on the screen.
    origin: Option<Vec2>,
}

impl FloatSurface {
    fn new(float: &quasar_ui::dock::DockFloat, theme: &Theme) -> Self {
        let mut dock = DockArea::new(float.layout());
        dock.tear_off = true;
        Self {
            id: float.id,
            ui: Ui::new(theme.clone()),
            parts: Parts::default(),
            code: Default::default(),
            dock,
            rect: Rect::new(0.0, 0.0, 480.0, 600.0),
            scale: 1.0,
            built: None,
            last_pointer: None,
            drag: None,
            tree_scroll: 0,
            origin: None,
        }
    }
}

/// A floating panel window the host should show.
#[derive(Clone, Debug, PartialEq)]
pub struct FloatWindow {
    pub id: u32,
    /// The window title: its panels' names.
    pub title: String,
    /// `[x, y, width, height]` on the screen, once known.
    pub rect: Option<[f32; 4]>,
}

type WorldKey = ((u64, u64), Vec<String>, Option<String>);
type SharedWorld = std::sync::Arc<BTreeMap<String, Xform>>;

impl Default for Workbench {
    fn default() -> Self {
        Self::new(editor_theme())
    }
}

impl Workbench {
    pub fn new(theme: Theme) -> Self {
        Self {
            ui: Ui::new(theme.clone()),
            theme,
            dock: new_dock(default_layout()),
            layout_source: None,
            menubar: MenuBar::default(),
            context: None,
            popup_in: None,
            tree: TreeState::default(),
            tree_rows: Vec::new(),
            tree_scroll: 0,
            revealed: Vec::new(),
            pressed: false,
            renaming: None,
            adding: None,
            form: None,
            help: None,
            ask: None,
            resolving: false,
            after_save: None,
            form_focus: 0,
            folded: Default::default(),
            link_scale: None,
            picking: None,
            asset_index: 0,
            asset_items: Vec::new(),
            asset_folder: None,
            browser: None,
            assets_dirty: true,
            thumbs: BTreeMap::new(),
            moves: Default::default(),
            parts: Parts::default(),
            built: None,
            generation: 0,
            rect: Rect::new(0.0, 0.0, 1600.0, 960.0),
            scale: 1.0,
            drag: None,
            preview: None,
            camera_preview: None,
            ui_preview: None,
            flat_view: Default::default(),
            size_preview: None,
            over: None,
            band: None,
            ui_view: Default::default(),
            loading: Default::default(),
            drawn: Default::default(),
            fly: Default::default(),
            hot: None,
            status: "ready".into(),
            out: WorkbenchOutput::default(),
            palette: None,
            palette_items: Vec::new(),
            stats_age: 0.0,
            disk_age: 0.0,
            autosave_age: 0.0,
            world_cache: Default::default(),
            code: Default::default(),
            code_key: 0,
            last_pointer: None,
            play_focused: false,
            last_panel: None,
            floats: Vec::new(),
            current_float: None,
            float_dirty: false,
            pending_show: Vec::new(),
            pending_tear: None,
            screen: None,
        }
    }

    /// The UI, for painting.
    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    /// The status line.
    pub fn status(&self) -> &str {
        &self.status
    }

    /// Shows `status` on the status line.
    pub fn set_status(&mut self, status: String) {
        self.status = status;
        self.generation += 1;
    }

    /// The dock layout in use.
    pub fn layout(&self) -> &DockLayout {
        self.dock.layout()
    }

    /// The arranged dock (panel rectangles) after the last update.
    pub fn dock(&self) -> &DockFrame {
        self.dock.frame()
    }

    /// The pointer shape for what is under the pointer: resize arrows over
    /// splitters, a hand while dragging in the viewport or moving an asset,
    /// a crosshair for a viewport tool, an I-beam over text.
    pub fn cursor(&self, editor: &Editor) -> CursorHint {
        let dock = self.dock.cursor();
        if dock != CursorHint::Default {
            return dock;
        }
        match &self.drag {
            Some(Drag::Camera { .. } | Drag::Look { .. } | Drag::Gizmo(_)) => {
                return CursorHint::Grabbing;
            }
            Some(Drag::Move { .. }) => return CursorHint::Move,
            Some(Drag::Size(drag)) => return edge_cursor(drag.edges()),
            Some(Drag::Asset { active: true, .. }) => return CursorHint::Grabbing,
            Some(Drag::Tool { .. }) => return CursorHint::Crosshair,
            Some(Drag::Ui { drag, .. }) => match drag.edges() {
                [0, 0] if drag.moves() => return CursorHint::Grabbing,
                [0, 0] => {}
                edges => return edge_cursor(edges),
            },
            Some(Drag::Rows(drag)) if drag.active() => return CursorHint::Grabbing,
            Some(Drag::Rows(_) | Drag::Asset { .. } | Drag::Box { .. } | Drag::Band { .. })
            | None => {}
        }
        let Some(p) = self.last_pointer else {
            return CursorHint::Default;
        };
        if self.viewport_rect().is_some_and(|r| r.contains(p)) {
            let edges = (editor.state().primary())
                .filter(|_| editor.state().tool.is_none() && !plays_in_view(&editor.state().play))
                .and_then(|id| {
                    let at = [p.x, p.y];
                    let ui = self.ui_view.borrow().handle(id, at);
                    ui.or_else(|| self.size_handle(editor, id, at))
                });
            return if self.hot.is_some() {
                CursorHint::Grab
            } else if let Some(edges) = edges {
                edge_cursor(edges)
            } else if editor.state().tool.is_some() {
                CursorHint::Crosshair
            } else {
                CursorHint::Default
            };
        }
        let over = |node: Option<NodeId>| {
            node.and_then(|n| self.node_rect(n))
                .is_some_and(|r| r.contains(p))
        };
        if over(self.code.code_node()) || over(self.code.term_node()) {
            return CursorHint::Text;
        }
        self.ui.cursor_at(Some(p))
    }

    /// Tells the workbench where the main window is on the screen (in the
    /// units of its rectangle): torn-off panels open at the pointer, and
    /// tabs dragged out of a floating window dock where they are let go.
    pub fn set_screen_rect(&mut self, rect: Option<Rect>) {
        self.screen = rect;
    }

    /// The floating panel windows the host should show.
    pub fn float_windows(&self) -> Vec<FloatWindow> {
        self.dock
            .floating()
            .iter()
            .map(|f| FloatWindow {
                id: f.id,
                title: f.panels().join(", "),
                rect: f.rect,
            })
            .collect()
    }

    /// A floating window's UI, for painting.
    pub fn float_ui(&self, id: u32) -> Option<&Ui> {
        self.floats.iter().find(|f| f.id == id).map(|f| &f.ui)
    }

    /// The code editor and terminal text areas in a floating window's UI.
    pub fn float_code_nodes(&self, id: u32) -> (Option<NodeId>, Option<NodeId>) {
        self.floats
            .iter()
            .find(|f| f.id == id)
            .map_or((None, None), |f| {
                crate::code_panel::CodePanels::surface_nodes(&f.code)
            })
    }

    /// The pointer shape for a floating window.
    pub fn float_cursor(&self, id: u32) -> CursorHint {
        let Some(f) = self.floats.iter().find(|f| f.id == id) else {
            return CursorHint::Default;
        };
        let dock = f.dock.cursor();
        if dock != CursorHint::Default {
            return dock;
        }
        let Some(p) = f.last_pointer else {
            return CursorHint::Default;
        };
        let (code, term) = crate::code_panel::CodePanels::surface_nodes(&f.code);
        let over = |node: Option<NodeId>| {
            node.and_then(|n| f.ui.layout_entries().iter().find(|e| e.id == n))
                .is_some_and(|e| e.rect.contains(p))
        };
        if over(code) || over(term) {
            return CursorHint::Text;
        }
        f.ui.cursor_at(Some(p))
    }

    /// Records where the host shows floating window `id` (`[x, y, width,
    /// height]` on the screen). Saved with the layout's next change.
    pub fn set_float_rect(&mut self, id: u32, rect: [f32; 4]) {
        self.dock.set_float_rect(id, rect);
    }

    /// Moves `panel` into a floating window of its own (at `rect` on the
    /// screen, or where the host likes). The Viewport stays.
    pub fn float_panel(
        &mut self,
        editor: &mut Editor,
        panel: &str,
        rect: Option<[f32; 4]>,
    ) -> bool {
        if self.dock.float(panel, rect).is_some() {
            self.commit_layout(editor);
            true
        } else {
            false
        }
    }

    /// Puts floating window `id`'s panels back in the main window, where
    /// they were (the person closed the window, or chose to dock them).
    pub fn dock_float(&mut self, editor: &mut Editor, id: u32) -> Vec<String> {
        let panels = self.dock.dock_back(id);
        if !panels.is_empty() {
            self.commit_layout(editor);
            self.status = format!("{} back in the main window", panels.join(", "));
        }
        panels
    }

    /// Makes a surface for each float in the layout (and drops surfaces
    /// of floats that went), and keeps each float window's dock in step
    /// with the layout.
    fn sync_floats(&mut self) {
        if self.current_float.is_some() {
            return;
        }
        let floating = self.dock.floating().to_vec();
        self.floats
            .retain(|s| floating.iter().any(|f| f.id == s.id));
        for f in &floating {
            match self.floats.iter_mut().find(|s| s.id == f.id) {
                Some(surface) => {
                    if surface.dock.layout().root != f.root {
                        surface.dock.set_layout(f.layout());
                        surface.built = None;
                    }
                }
                None => self.floats.push(FloatSurface::new(f, &self.theme)),
            }
        }
    }

    /// Swaps float `i`'s surface with the main window's (twice restores).
    fn swap_surface(&mut self, i: usize) {
        let f = &mut self.floats[i];
        std::mem::swap(&mut self.ui, &mut f.ui);
        std::mem::swap(&mut self.parts, &mut f.parts);
        self.code.swap_surface(&mut f.code);
        std::mem::swap(&mut self.dock, &mut f.dock);
        std::mem::swap(&mut self.rect, &mut f.rect);
        std::mem::swap(&mut self.scale, &mut f.scale);
        std::mem::swap(&mut self.built, &mut f.built);
        std::mem::swap(&mut self.last_pointer, &mut f.last_pointer);
        std::mem::swap(&mut self.drag, &mut f.drag);
        std::mem::swap(&mut self.tree_scroll, &mut f.tree_scroll);
        self.current_float = match self.current_float {
            Some(_) => None,
            None => Some(f.id),
        };
    }

    /// Runs one frame of floating window `id`: its input, at `rect` (its
    /// size, from 0,0) and `origin` (its place on the screen).
    #[allow(clippy::too_many_arguments)]
    pub fn update_float(
        &mut self,
        editor: &mut Editor,
        id: u32,
        input: &UiInput,
        rect: Rect,
        scale: f32,
        measure: &dyn TextMeasure,
        dt: f32,
        origin: Option<Vec2>,
    ) -> WorkbenchOutput {
        self.sync_layout(editor);
        self.sync_floats();
        let Some(i) = self.floats.iter().position(|f| f.id == id) else {
            return WorkbenchOutput::default();
        };
        self.floats[i].origin = origin;
        self.in_float(editor, id, |bench, editor| {
            if bench.rect != rect || bench.scale != scale {
                bench.built = None;
            }
            bench.rect = rect;
            bench.scale = scale;
            bench.frame(editor, input, measure, dt);
            bench.ensure_built(editor, measure);
        });
        std::mem::take(&mut self.out)
    }

    /// Runs `f` with floating window `id`'s surface in place of the main
    /// window's; `None` when there is no such window.
    fn in_float<T>(
        &mut self,
        editor: &mut Editor,
        id: u32,
        f: impl FnOnce(&mut Self, &mut Editor) -> T,
    ) -> Option<T> {
        let i = self.floats.iter().position(|f| f.id == id)?;
        self.swap_surface(i);
        let out = f(self, editor);
        self.swap_surface(i);
        self.after_float(editor, i);
        Some(out)
    }

    /// Applies what a float's update asked of the main layout.
    fn after_float(&mut self, editor: &mut Editor, i: usize) {
        let id = self.floats[i].id;
        let mut changed = false;
        if std::mem::take(&mut self.float_dirty) {
            let root = self.floats[i].dock.layout().root.clone();
            changed |= self.dock.set_float_root(id, root);
        }
        for panel in std::mem::take(&mut self.pending_show) {
            changed |= self.dock.show(&panel);
        }
        if let Some((panel, at)) = self.pending_tear.take() {
            let origin = self.floats.get(i).and_then(|f| f.origin);
            if self.tear_from_float(id, &panel, at, origin) {
                changed = true;
                self.status = if self.dock.layout().in_tree(&panel) {
                    format!("{panel} is back in the main window")
                } else {
                    format!("{panel} floats in its own window")
                };
            }
        }
        if changed {
            self.commit_layout(editor);
        }
        self.sync_floats();
    }

    /// A tab dragged out of float `id` and let go at `at` (in that
    /// window): over the main window it docks where it was let go; else
    /// it gets a window of its own (unless it is alone in its float).
    fn tear_from_float(&mut self, id: u32, panel: &str, at: Vec2, origin: Option<Vec2>) -> bool {
        let Some(origin) = origin else {
            return false;
        };
        let screen = Vec2::new(origin.x + at.x, origin.y + at.y);
        if let Some(main) = self.screen
            && main.contains(screen)
        {
            let local = Vec2::new(
                screen.x - main.x + self.rect.x,
                screen.y - main.y + self.rect.y,
            );
            return self.dock.drop_panel_at(panel, local) || self.dock.unfloat_panel(panel);
        }
        let alone = self
            .dock
            .floating()
            .iter()
            .find(|f| f.id == id)
            .is_some_and(|f| f.panels().len() == 1);
        if alone {
            return false;
        }
        let size = self
            .dock
            .floating()
            .iter()
            .find(|f| f.id == id)
            .and_then(|f| f.rect)
            .map_or(FLOAT_SIZE, |r| (r[2], r[3]));
        self.dock
            .float(
                panel,
                Some([screen.x - 40.0, screen.y - 12.0, size.0, size.1]),
            )
            .is_some()
    }

    /// A tab torn out of the main window at `at`: it floats there, at its
    /// size in the dock.
    fn tear_from_main(&mut self, editor: &mut Editor, panel: &str, at: Vec2) {
        let size = self.dock.frame().stack_of(panel).map_or(FLOAT_SIZE, |s| {
            (s.rect.width.max(320.0), s.rect.height.max(240.0))
        });
        let rect = self.screen.map(|main| {
            [
                main.x + at.x - self.rect.x - 40.0,
                main.y + at.y - self.rect.y - 12.0,
                size.0,
                size.1,
            ]
        });
        if self.float_panel(editor, panel, rect) {
            self.status = format!(
                "{panel} floats in its own window: drag its tab back or close the window to dock it"
            );
        }
    }

    /// The viewport's rectangle, when the viewport panel is showing.
    pub fn viewport_rect(&self) -> Option<Rect> {
        self.node_rect(self.parts.viewport?)
    }

    /// The path of the asset that is being dragged (for drawing its label).
    pub fn asset_drag(&self) -> Option<&str> {
        match &self.drag {
            Some(Drag::Asset {
                index,
                active: true,
                ..
            }) => self.asset_items.get(*index).map(|i| i.path.as_str()),
            _ => None,
        }
    }

    /// Image IDs and files of the thumbnails the asset panel shows: the
    /// host loads each into its renderer (`UiRenderer::set_texture`).
    pub fn thumbnails(&self, editor: &Editor) -> Vec<(u64, std::path::PathBuf)> {
        self.thumbs
            .iter()
            .filter(|(path, _)| crate::assets::is_picture(path))
            .map(|(path, id)| (*id, editor.assets_root().join(path)))
            .collect()
    }

    /// Image IDs and asset paths of the models, prefabs and other things
    /// that the asset panel shows a picture of when the host has drawn one
    /// ([`crate::asset_pictures`]).
    #[cfg(feature = "gui")]
    pub fn drawn_thumbnails(&self) -> Vec<(u64, String)> {
        let drawn = |path: &String| crate::asset_pictures::is_drawn(path);
        let all = self.asset_items.iter().filter(|i| !i.folder);
        all.filter(|i| drawn(&i.path))
            .filter_map(|i| Some((*self.thumbs.get(&i.path)?, i.path.clone())))
            .collect()
    }

    /// Whether the main window (`float` `None`) or a floating one shows the
    /// Assets panel.
    pub fn shows_assets(&self, float: Option<u32>) -> bool {
        let parts = match float {
            None => Some(&self.parts),
            Some(id) => self.floats.iter().find(|f| f.id == id).map(|f| &f.parts),
        };
        parts.is_some_and(|p| p.assets.is_some())
    }

    /// Image IDs and files of the pictures plugin panels show.
    pub fn images(&self) -> Vec<(u64, std::path::PathBuf)> {
        let mut out = self.parts.images.clone();
        for f in &self.floats {
            out.extend(f.parts.images.iter().cloned());
        }
        out
    }

    /// Rescans the asset folder (after files changed on disk).
    pub fn refresh_assets(&mut self) {
        self.assets_dirty = true;
        self.generation += 1;
    }

    /// Drops the asset `index` at window point `p`: a scene into the
    /// viewport (at the ground point) or onto a tree row (as its child),
    /// any asset onto an inspector asset or text field.
    fn drop_asset(&mut self, editor: &mut Editor, index: usize, p: [f32; 2]) {
        let Some(item) = self.asset_items.get(index).cloned() else {
            return;
        };
        if item.folder {
            return;
        }
        let point = Vec2::new(p[0], p[1]);
        if let Some(view) = self.view(editor)
            && view.rect.contains(point)
        {
            if self.placeable(&item) {
                let world = self.world(editor);
                let hidden = &editor.state().hidden;
                let below = crate::marks::meets(editor, &world, view.ray(p), hidden)
                    .filter(|_| view.mode == ViewMode::ThreeD);
                let made = below.and_then(|(_, id)| made_of(editor, &id, &item.path));
                let action = made.unwrap_or_else(|| EditorAction::AssetInstance {
                    at: self.landing(editor, &view, p, &item.path),
                    path: item.path,
                    id: None,
                    parent: None,
                });
                self.perform_action(editor, action);
            }
            return;
        }
        if let Some(tree) = self.part("tree")
            && tree.contains(point)
        {
            if self.placeable(&item) {
                let h = self.theme.row_height * self.scale;
                let row = ((p[1] - tree.y) / h).floor().max(0.0) as usize + self.tree_scroll();
                let parent = self.tree_rows.get(row).map(|r| r.id.clone());
                let made = parent
                    .as_deref()
                    .and_then(|id| made_of(editor, id, &item.path));
                let action = made.unwrap_or(EditorAction::AssetInstance {
                    path: item.path,
                    id: None,
                    parent,
                    at: None,
                });
                self.perform_action(editor, action);
            }
            return;
        }
        let field = self.parts.grids.iter().find_map(|g| {
            g.rows().find_map(|r| {
                let node = g.editor_node(&r.path)?;
                self.node_rect(node)?
                    .contains(point)
                    .then(|| (r.path.clone(), r.value.clone()))
            })
        });
        let Some((address, value)) = field else {
            return;
        };
        if self.parts.fields.contains_key(&address)
            && matches!(value, PropertyValue::Asset(_))
            && inspector::file_fits(&address, &item.path)
        {
            self.change_property(editor, &address, &PropertyValue::Asset(item.path), true);
            return;
        }
        let edit = Some(()).filter(|()| !self.parts.fields.contains_key(&address));
        match edit.and_then(|()| asset_edit(editor, &address, &value, &item.path)) {
            Some((address, value)) => {
                self.perform_action(
                    editor,
                    EditorAction::Edit(EditCommand::SetField { address, value }),
                );
            }
            None => {
                let field = address.rsplit(':').next().unwrap_or(&address);
                self.status = format!("{field} doesn't take a file");
                self.generation += 1;
            }
        }
    }

    /// Whether the asset can be added to the scene; says why not.
    fn placeable(&mut self, item: &AssetItem) -> bool {
        let ok = Placeable::of(&item.path).is_some();
        if !ok {
            self.status = format!(
                "{} can't be added to the scene (models, pictures, sprite sheets, tile maps, effects, materials and scenes can)",
                item.path
            );
            self.generation += 1;
        }
        ok
    }

    /// The gizmo handle under the pointer.
    pub fn hot(&self) -> Option<GizmoHandle> {
        self.hot
    }

    /// The camera the viewport shows: the editor's, or the one a camera
    /// drag in progress previews.
    pub fn camera(&self, editor: &Editor) -> CameraState {
        self.camera_preview.unwrap_or(editor.state().camera)
    }

    /// Where the game's on-screen UI was last drawn in the viewport.
    pub fn ui_view(&self) -> std::cell::Ref<'_, crate::ui_view::UiView> {
        self.ui_view.borrow()
    }

    /// Tells whether the viewport is still loading what it shows, so that
    /// the window goes on drawing (hosts that draw it).
    pub fn set_loading(&self, loading: bool) {
        self.loading.set(loading);
    }

    /// Tells where the game's on-screen UI is (hosts that draw it).
    pub fn set_ui_view(&self, view: crate::ui_view::UiView) {
        *self.ui_view.borrow_mut() = view;
    }

    /// What a drag of a UI part in progress makes of it.
    pub fn ui_preview(&self) -> Option<&crate::ui_view::UiMove> {
        self.ui_preview.as_ref()
    }

    /// What a drag that sizes a sprite makes of it so far.
    pub fn size_preview(&self) -> Option<&crate::flat::FlatSize> {
        self.size_preview.as_ref()
    }

    /// Where flat things were last drawn in the 2D view.
    pub fn flat_view(&self) -> std::cell::Ref<'_, crate::flat::FlatView> {
        self.flat_view.borrow()
    }

    /// Tells where flat things are (hosts that draw them).
    pub fn set_flat_view(&self, view: crate::flat::FlatView) {
        *self.flat_view.borrow_mut() = view;
    }

    /// The gizmo of the selection. In the 2D view something flat is moved by
    /// itself, without arrows.
    fn gizmo(
        &self,
        editor: &Editor,
        view: &ViewCamera,
        world: &BTreeMap<String, Xform>,
    ) -> Option<view::Gizmo> {
        let gizmo = view::Gizmo::for_editor(editor, view, world)?;
        let flat = view.mode == ViewMode::TwoD
            && gizmo.mode == GizmoMode::Move
            && (gizmo.ids.last()).is_some_and(|id| self.flat_view.borrow().has(id));
        (!flat).then_some(gizmo)
    }

    /// Whether the selected sprite has handles to size it.
    fn sizes(&self, editor: &Editor) -> bool {
        let state = editor.state();
        state.play.mode == PlayMode::Stopped
            && state.gizmo.mode == GizmoMode::Move
            && state.camera.mode == ViewMode::TwoD
            && state.tool.is_none()
            && (state.primary()).is_some_and(|id| !state.locked.iter().any(|l| l == id))
    }

    fn size_handle(
        &self,
        editor: &Editor,
        id: &str,
        p: [f32; 2],
    ) -> Option<crate::flat::FlatEdges> {
        let view = self.view(editor).filter(|_| self.sizes(editor))?;
        self.flat_view.borrow().handle(&view, id, p)
    }

    /// The shown nodes that have only a marker.
    fn bare(&self, view: &ViewCamera, world: &BTreeMap<String, Xform>) -> BTreeMap<String, Xform> {
        let mut bare = world.clone();
        if view.mode == ViewMode::TwoD {
            let flat = self.flat_view.borrow();
            let drawn = flat.ids();
            bare.retain(|id, _| !drawn.contains(id.as_str()));
        }
        bare
    }

    /// A press at `p` in the 2D view: takes a sprite's handle, or what is
    /// there, or starts a box.
    fn press_flat(&mut self, editor: &mut Editor, view: &ViewCamera, p: [f32; 2], additive: bool) {
        let world = self.world(editor);
        let state = editor.state();
        let primary = state.primary().map(str::to_owned);
        if !additive
            && let Some(id) = &primary
            && let Some(edges) = self.size_handle(editor, id, p)
        {
            let flat = self.flat_view.borrow();
            let drag = flat.begin_size(editor.scene(), id, edges, p);
            drop(flat);
            self.drag = drag.map(Drag::Size);
            return;
        }
        let marker = self.pick(editor, view, &self.bare(view, &world), p);
        let mut here: Vec<String> = marker.into_iter().collect();
        here.extend(
            (self.flat_view.borrow().at(view, &state.locked, p))
                .into_iter()
                .map(str::to_owned),
        );
        if additive {
            match here.into_iter().next() {
                Some(id) => self.perform_action(editor, view::click_action(Some(id), true)),
                None => {
                    self.drag = Some(Drag::Band {
                        start: p,
                        additive,
                        click: None,
                    })
                }
            }
            return;
        }
        let selected = here.iter().position(|id| state.selection.contains(id));
        let (taken, click) = if let Some(i) = selected {
            // What is selected moves from anywhere on it, also behind other
            // things. Another click goes to what is under it.
            let next = here[(i + 1) % here.len()].clone();
            let several = state.selection.len() > 1;
            let click = if several { here[0].clone() } else { next };
            (true, Some(click))
        } else {
            let top = here.first().cloned();
            let loose = top.as_ref().is_some_and(|id| {
                let flat = self.flat_view.borrow();
                !flat.has(id) || flat.loose(id)
            });
            (loose, top)
        };
        if !taken {
            self.drag = Some(Drag::Band {
                start: p,
                additive,
                click,
            });
            return;
        }
        let click = match selected {
            Some(_) => click,
            None => {
                self.perform_action(editor, view::click_action(click, false));
                None
            }
        };
        let state = editor.state();
        let locked = view::id_set(&state.locked);
        let free = |id: &&String| world.contains_key(*id) && !locked.contains(id.as_str());
        let ids = state.selection.iter().filter(free).cloned().collect();
        let drag = self.flat_view.borrow().begin_move(&world, ids, p);
        self.drag = drag.map(|drag| Drag::Move { drag, click });
    }

    /// A press at `p` on the game's on-screen UI, if it is on it.
    fn press_ui(&mut self, editor: &mut Editor, p: [f32; 2], additive: bool) -> bool {
        let (picked, drag) = {
            let ui = self.ui_view.borrow();
            let state = editor.state();
            let scene = editor.scene();
            let picked = ui.pick(p, &state.locked).map(str::to_owned);
            let primary =
                (state.primary()).filter(|id| !additive && !state.locked.iter().any(|l| l == id));
            let edges = primary.and_then(|id| Some((id, ui.handle(id, p)?)));
            let drag = if let Some((id, edges)) = edges {
                ui.begin(scene, id, edges, p)
            } else if picked.is_some() && !additive {
                // What is selected moves from anywhere on it, also where
                // something else is in front.
                (primary.filter(|id| ui.covers(id, p)))
                    .and_then(|id| ui.begin(scene, id, [0, 0], p))
                    .filter(crate::ui_view::UiDrag::moves)
                    .or_else(|| ui.begin(scene, picked.as_deref()?, [0, 0], p))
            } else {
                None
            };
            (picked.filter(|_| edges.is_none()), drag)
        };
        let Some(drag) = drag else {
            let Some(id) = picked else { return false };
            self.perform_action(editor, view::click_action(Some(id), additive));
            return true;
        };
        let mut click = picked;
        if click.as_deref() == Some(drag.id()) {
            let id = click.take();
            if editor.state().primary() != id.as_deref() {
                self.perform_action(editor, view::click_action(id, false));
            }
        }
        self.drag = Some(Drag::Ui { drag, click });
        true
    }

    /// The viewport camera for this frame.
    pub fn view(&self, editor: &Editor) -> Option<ViewCamera> {
        Some(ViewCamera::new(&self.camera(editor), self.viewport_rect()?))
    }

    /// Nodes as the viewport shows them, with a gizmo drag's preview.
    pub fn world(&self, editor: &Editor) -> std::sync::Arc<BTreeMap<String, Xform>> {
        let world = self.shown(editor);
        if let Some(size) = &self.size_preview
            && let Some(at) = world.get(&size.id)
        {
            let ids = Some(vec![size.id.clone()]);
            let delta = xform::sub(size.middle, at.translation);
            let to = EditorAction::Translate { ids, delta };
            return std::sync::Arc::new(view::preview(editor.scene(), &world, &to));
        }
        match &self.preview {
            Some(action) => std::sync::Arc::new(view::preview(editor.scene(), &world, action)),
            None => world,
        }
    }

    /// The shown nodes' world transforms, computed once per scene change
    /// (hover, picking and drawing all ask for them every frame).
    fn shown(&self, editor: &Editor) -> std::sync::Arc<BTreeMap<String, Xform>> {
        let state = editor.state();
        let key = (
            editor.scene_key(),
            state.hidden.clone(),
            state.level.clone(),
        );
        let mut cache = self.world_cache.borrow_mut();
        if let Some((k, world)) = cache.as_ref()
            && *k == key
        {
            return world.clone();
        }
        let scene = editor.live_scene().unwrap_or(editor.scene());
        let world = std::sync::Arc::new(view::shown(scene, &state.hidden, state.level.as_deref()));
        *cache = Some((key, world.clone()));
        world
    }

    /// What the viewport draws this frame (grid, markers, gizmo, and the
    /// active plugin tool's drawing).
    pub fn viewport_paint(&self, editor: &Editor) -> Option<(Rect, Vec<ViewPaint>)> {
        let view = self.view(editor)?;
        let world = self.world(editor);
        let mut paint = view::ground_grid(editor, &view);
        paint.extend(self.overlay_paint(editor, &view, &world));
        paint.extend(self.tool_paint(editor, &view));
        Some((view.rect, paint))
    }

    /// What plugin tools draw: each tool draws its active document, and
    /// the active tool also previews the gesture in progress, or the one
    /// that a click would make where the pointer is.
    pub fn tool_paint(&self, editor: &Editor, view: &ViewCamera) -> Vec<ViewPaint> {
        let gesture = match &self.drag {
            Some(Drag::Tool {
                points,
                shift,
                control,
            }) => self.tool_input(editor, points, *shift, *control),
            Some(_) => None,
            None => self
                .last_pointer
                .filter(|p| view.rect.contains(*p) && !plays_in_view(&editor.state().play))
                .and_then(|p| self.tool_input(editor, &[[p.x, p.y]], false, false)),
        };
        let active = editor.state().tool.as_deref();
        let mut out = Vec::new();
        for tool in &editor.plugins().tools {
            if let Some(draw) = &tool.paint {
                let input = gesture
                    .as_ref()
                    .filter(|_| active == Some(tool.id.as_str()));
                out.extend(draw(editor, view, input));
            }
        }
        out
    }

    /// A tool gesture's rays and ground points for window points.
    fn tool_input(
        &self,
        editor: &Editor,
        points: &[[f32; 2]],
        shift: bool,
        control: bool,
    ) -> Option<crate::plugin::ToolInput> {
        let view = self.view(editor)?;
        let first = *points.first()?;
        let dragged = points.iter().any(|p| view::dragged(first, *p));
        Some(crate::plugin::ToolInput {
            mode: view.mode,
            rays: points.iter().map(|p| view.ray(*p)).collect(),
            ground: points
                .iter()
                .map(|p| view::ground_point(&view, *p))
                .collect(),
            shift,
            control,
            dragged,
        })
    }

    /// The rectangle of a named part, for hosts and tests: `menu:Edit`,
    /// `button:Play`, `tab:Console`, `panel:Scene`, `field:ADDRESS`,
    /// `input:filter`, `input:add`, `input:node_id`, `input:name`, `input:console`,
    /// `swatch:ADDRESS`, `file:ADDRESS`, `reset:ADDRESS`, `handle:ADDRESS@1`
    /// (what to drag for the second number), `head:COMPONENT`, `picker`,
    /// `tree`, `assets`, `viewport`, `splitter:N`, `close:PANEL` (a tab's
    /// close button, shown on the active or hovered tab).
    pub fn part(&self, name: &str) -> Option<Rect> {
        if let Some(panel) = name.strip_prefix("panel:") {
            return self.dock.frame().content_of(panel);
        }
        if let Some(field) = name.strip_prefix("field:") {
            let node = self
                .parts
                .grids
                .iter()
                .find_map(|g| g.editor_node(field).or_else(|| g.element_node(field, 0)))?;
            return self.node_rect(node);
        }
        let button = |ask: PropertyAsk, path: &str| {
            let mut grids = self.parts.grids.iter();
            grids.find_map(|g| g.button_node(path, ask))
        };
        let node = match name.split_once(':') {
            Some(("swatch", path)) => button(PropertyAsk::Color, path),
            Some(("file", path)) => button(PropertyAsk::File, path),
            Some(("reset", path)) => button(PropertyAsk::Reset, path),
            Some(("link", path)) => button(PropertyAsk::Link, path),
            Some(("handle", path)) => {
                let (path, index) = path.rsplit_once('@').unwrap_or((path, "0"));
                let index = index.parse().ok()?;
                let mut grids = self.parts.grids.iter();
                grids.find_map(|g| g.handle_node(path, index))
            }
            _ => None,
        };
        if let Some(node) = node {
            return self.node_rect(node);
        }
        let node = match name {
            "viewport" => self.parts.viewport?,
            "tree" => self.parts.tree?,
            "assets" => self.parts.assets?,
            _ => self.parts.named.iter().find(|(n, _)| n == name)?.1,
        };
        self.node_rect(node)
    }

    /// The scene tree's first visible row (it scrolls with the wheel).
    fn tree_scroll(&self) -> usize {
        self.parts
            .tree
            .and_then(|t| self.ui.list_scroll(t))
            .unwrap_or(self.tree_scroll)
    }

    /// The centre of a tree row (by node ID), if it is in view.
    pub fn tree_row_point(&self, id: &str) -> Option<Vec2> {
        let rect = self.part("tree")?;
        let row = self.tree_rows.iter().position(|r| r.id == id)?;
        let row = row.checked_sub(self.tree_scroll())?;
        let h = self.theme.row_height * self.scale;
        Some(Vec2::new(
            rect.x + rect.width / 2.0,
            rect.y + h * (row as f32 + 0.5),
        ))
    }

    fn node_rect(&self, id: NodeId) -> Option<Rect> {
        self.ui
            .layout_entries()
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.rect)
    }

    /// Starts the game, in the code this editor has.
    pub fn play(&mut self, editor: &mut Editor) {
        let _ = self.perform_now(editor, EditorAction::Play { process: false }.into());
    }

    /// Performs what the person asked for, or asks first when it loses
    /// unsaved work.
    fn perform(&mut self, editor: &mut Editor, request: ActionRequest) {
        let leaving = Leaving::Perform(request.clone());
        let lost = leaving.loses(editor);
        if !lost.is_empty() {
            self.ask_first(leaving, lost);
            return;
        }
        // The person plays what they see: code they changed is built first,
        // and the game starts in the editor that has it.
        let plays = editor.is_windowed()
            && request.action == "play"
            && request.args["process"] != true
            && editor.state().play.mode == PlayMode::Stopped;
        if plays && crate::reload::outdated(editor) {
            let reload = ActionRequest::new("editor.reload", json!({"play": true}));
            let _ = self.perform_now(editor, reload);
            return;
        }
        let saves = request.action == "scene.save" && request.args["path"].is_null();
        if saves && editor.state().scene_path.is_none() {
            self.open_form(editor, "scene.save");
            self.status = "this scene has no file yet: choose where to save it".into();
            return;
        }
        let _ = self.perform_now(editor, request);
        // Save means what is open beside the scene as well.
        if saves && editor.documents().any_dirty() {
            let docs = EditorAction::DocSave {
                path: None,
                force: false,
            };
            let _ = self.perform_now(editor, docs.into());
        }
    }

    fn perform_now(&mut self, editor: &mut Editor, request: ActionRequest) -> Result<(), String> {
        let result = editor.perform(request.clone());
        if request.action.starts_with("asset") && request.action != "asset.references" {
            self.assets_dirty = true;
        }
        match &result {
            // Moving panels is not news worth the status line.
            Ok(_) if request.action == "layout.set" => {}
            Ok(done) => self.status = done_text(editor, &request.action, done),
            Err(e) => self.status = format!("{}: {e}", request.action),
        }
        if let Ok(done) = &result {
            self.show_result(editor, &request, done);
        }
        if result.is_err() {
            self.generation += 1;
        }
        let saves = matches!(
            request.action.as_str(),
            "scene.save" | "doc.save" | "editor.save"
        );
        self.resolving |= saves && result.is_err();
        self.resolving &= copies::Conflict::of(editor).is_some();
        let done = result.as_ref().map(|_| ()).map_err(String::clone);
        let opened_code = done.is_ok() && opens_code(&request);
        self.out.performed.push((request, result));
        if opened_code {
            self.show_panel(editor, CODE);
        }
        done
    }

    /// Brings a panel's tab to the front (opening it if closed). In a
    /// floating window, a panel that lives elsewhere is shown there.
    fn show_panel(&mut self, editor: &mut Editor, panel: &str) {
        if self.current_float.is_some() && !self.dock.layout().contains(panel) {
            self.pending_show.push(panel.to_owned());
            return;
        }
        if self.dock.show(panel) {
            self.commit_layout(editor);
        }
    }

    fn close_conflict(&mut self) {
        self.resolving = false;
        self.generation += 1;
    }

    fn perform_action(&mut self, editor: &mut Editor, action: EditorAction) {
        self.perform(editor, action.into());
    }

    /// Runs a keyboard chord such as `ctrl+z`, `delete`, `w` or `f5` that
    /// was pressed in the main window. Single keys are ignored while a text
    /// field has focus. Returns what was performed.
    pub fn shortcut(&mut self, editor: &mut Editor, chord: &str) -> WorkbenchOutput {
        self.press_chord(editor, chord);
        std::mem::take(&mut self.out)
    }

    /// [`Self::shortcut`] for a chord that was pressed in floating window
    /// `id`.
    pub fn float_shortcut(&mut self, editor: &mut Editor, id: u32, chord: &str) -> WorkbenchOutput {
        self.in_float(editor, id, |bench, editor| bench.press_chord(editor, chord));
        std::mem::take(&mut self.out)
    }

    fn press_chord(&mut self, editor: &mut Editor, chord: &str) {
        if self.flying() {
            return;
        }
        let typing = self.ui_field_focused();
        let chord = normalize_chord(chord).unwrap_or_else(|_| chord.to_ascii_lowercase());
        // Saving or playing includes the field being typed into.
        if matches!(chord.as_str(), "ctrl+s" | "f5" | "f7") {
            self.commit_field(editor, self.ui.focused());
        }
        if chord == "escape" && (self.context.take().is_some() | self.menubar.open.take().is_some())
        {
            self.generation += 1;
            return;
        }
        if self.renaming.is_some() {
            // The field owns the keyboard.
            if chord == "escape" {
                self.end_rename(editor, None);
            }
            return;
        }
        if self.picking.is_some() && chord == "escape" {
            self.picking = None;
            self.generation += 1;
            return;
        }
        if self.adding.is_some() {
            match chord.as_str() {
                "escape" => self.close_add(),
                "up" => self.step_add(editor, -1),
                "down" => self.step_add(editor, 1),
                _ => {}
            }
            return;
        }
        if self.form.is_some() {
            // The dialog owns the keyboard: Escape cancels, the rest types.
            if chord == "escape" {
                self.form = None;
                self.after_save = None;
                self.generation += 1;
            }
            return;
        }
        if self.help.is_some() {
            if chord == "escape" {
                self.help = None;
                self.generation += 1;
            }
            return;
        }
        if self.ask.is_some() {
            // Enter presses the button that has the focus: Save first.
            if chord == "escape" {
                self.answer(editor, Answer::Cancel);
            }
            return;
        }
        if self.resolving {
            if chord == "escape" {
                self.close_conflict();
            }
            return;
        }
        if !self.code.allows_shortcut(&chord) && self.palette.is_none() {
            return;
        }
        if self.palette.is_some() && chord == "escape" {
            self.close_palette();
            return;
        }
        if chord == "ctrl+shift+p" || chord == "f1" {
            self.open_palette();
            return;
        }
        if chord == "escape" && self.dock.cancel_drag() {
            self.generation += 1;
            return;
        }
        if chord == "ctrl+m" {
            self.run(editor, Command::Maximize);
            return;
        }
        let own = match chord.as_str() {
            "f2" => Some(Command::Rename),
            "ctrl+c" => Some(Command::Copy),
            "ctrl+x" => Some(Command::Cut),
            "ctrl+v" => Some(Command::Paste),
            "shift+a" | "ctrl+shift+a" => Some(Command::Add {
                inside: chord == "ctrl+shift+a",
            }),
            _ => None,
        };
        if let Some(command) = own.filter(|_| !typing)
            && !editor.state().shortcuts.contains_key(&chord)
        {
            self.run(editor, command);
            return;
        }
        // Keys without Ctrl or Alt type text while a field has focus.
        let plain = !chord.starts_with("ctrl+") && !chord.starts_with("alt+");
        if !(typing && plain)
            && let Some(line) = editor.state().shortcuts.get(&chord).cloned()
        {
            match ActionRequest::parse_command(&line) {
                Ok(request) => self.perform(editor, request),
                Err(e) => {
                    self.status = format!("shortcut {chord}: {e}");
                    self.generation += 1;
                }
            }
            return;
        }
        let action = match chord.as_str() {
            "ctrl+z" => Some(EditorAction::Undo {}),
            "ctrl+shift+z" | "ctrl+y" => Some(EditorAction::Redo {}),
            "ctrl+s" => Some(SAVE),
            "ctrl+o" => {
                self.run(editor, Command::Form("scene.open".into()));
                return;
            }
            "ctrl+p" | "ctrl+shift+f" => {
                let side = if chord == "ctrl+p" { "files" } else { "search" };
                let request = ActionRequest::new("code.panel", json!({"side": side}));
                self.run(editor, Command::ShowAct(CODE.into(), request));
                return;
            }
            "ctrl+shift+r" => {
                self.perform(editor, ActionRequest::new("editor.reload", json!({})));
                return;
            }
            "ctrl+d" => Some(EditorAction::NodeDuplicate { ids: None }),
            "ctrl+a" if !typing => Some(EditorAction::SelectAll {}),
            "delete" if !typing => Some(EditorAction::NodeDelete { ids: None }),
            "escape" if !typing => Some(EditorAction::SelectNone {}),
            "w" if !typing => Some(gizmo_mode(GizmoMode::Move)),
            "e" if !typing => Some(gizmo_mode(GizmoMode::Rotate)),
            "r" if !typing => Some(gizmo_mode(GizmoMode::Scale)),
            "f" if !typing => Some(EditorAction::CameraFocus { ids: None }),
            "end" if !typing => Some(EditorAction::NodeDrop { ids: None }),
            "num1" if !typing => Some(side(ViewSide::Front)),
            "ctrl+num1" => Some(side(ViewSide::Back)),
            "num3" if !typing => Some(side(ViewSide::Right)),
            "ctrl+num3" => Some(side(ViewSide::Left)),
            "num7" if !typing => Some(side(ViewSide::Top)),
            "ctrl+num7" => Some(side(ViewSide::Bottom)),
            "f5" => Some(EditorAction::Play { process: false }),
            "f6" => Some(EditorAction::Pause {}),
            "f7" => Some(EditorAction::Step { ticks: 1 }),
            "f8" => Some(EditorAction::Stop { keep: false }),
            _ => None,
        };
        if let Some(action) = action {
            self.perform_action(editor, action);
        }
    }

    /// Opens a form for `action`'s arguments (New component, New system, Add
    /// field, and any palette action that needs arguments).
    pub fn open_form(&mut self, editor: &Editor, action: &str) {
        let Some(info) = editor.actions().into_iter().find(|a| a.name == action) else {
            self.status = format!("no action {action}");
            self.generation += 1;
            return;
        };
        let Some(mut form) =
            crate::form::Form::for_action(&info.name, &info.description, &info.args)
        else {
            self.status = format!("{action} takes no arguments: run it from the palette");
            self.generation += 1;
            return;
        };
        if action == "preferences.set" {
            form.title = "Preferences".into();
            form.button = "Save".into();
            let order = crate::prefs::shown(editor).map(|(key, _)| key);
            form.fields
                .sort_by_key(|f| order.iter().position(|k| *k == f.key));
            form = form.with_choices("ui_scale", crate::prefs::sizes(editor));
            for (key, value) in crate::prefs::shown(editor) {
                form.set(key, &value);
            }
        }
        if action == "scene.open"
            && let Some(root) = editor.project_root()
        {
            let scenes: Vec<String> = crate::refs::scene_files(root)
                .iter()
                .filter_map(|p| p.strip_prefix(root).ok())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect();
            if !scenes.is_empty() {
                form = form.with_choices("path", scenes);
            }
        }
        // Arguments that are pictures of the asset folder.
        let properties = info.args["properties"].as_object();
        for (key, about) in properties.into_iter().flatten() {
            if about["format"] == "picture" {
                let assets = AssetBrowser::new(editor.assets_root());
                let pictures = assets.entries().iter().map(|e| e.path.clone());
                let mut pictures: Vec<String> =
                    pictures.filter(|p| crate::assets::is_picture(p)).collect();
                let needed = info.args["required"].as_array();
                if !pictures.is_empty() && !needed.is_some_and(|r| r.contains(&json!(key))) {
                    pictures.insert(0, String::new());
                }
                form = form.with_choices(key, pictures);
            }
        }
        if action == "particles.new" {
            let flat = editor.state().camera.mode == ViewMode::TwoD;
            form.set("flat", &flat.to_string());
        }
        if action == "code.field.add" {
            let mut components = editor.schema().components();
            components.retain(|c| crate::about::about(c).is_none());
            form = form.with_choices("component", components);
            if let Some(selected) = editor
                .state()
                .primary()
                .and_then(|id| editor.scene().node(id))
                .and_then(|n| {
                    n.components
                        .keys()
                        .find(|c| crate::about::about(c).is_none())
                        .cloned()
                })
            {
                form.set("component", &selected);
            }
        }
        self.form = Some(form);
        self.form_focus = 0;
        self.generation += 1;
    }

    /// Performs a `code.*` action with the Code panel and its Problems in
    /// front.
    pub fn show_code(&mut self, editor: &mut Editor, request: ActionRequest) {
        let problems = ActionRequest::new("code.panel", json!({"side": "problems"}));
        self.run(editor, Command::ShowAct(CODE.into(), problems));
        self.run(editor, Command::ShowAct(CODE.into(), request));
    }

    /// Shows `lines` in a dialog until the person closes it.
    pub fn tell(&mut self, title: &str, lines: Vec<String>) {
        self.help = Some(Help::Told(title.to_owned(), lines));
        self.generation += 1;
    }

    /// Closes the window, or asks first when something is unsaved. True
    /// when it may close now.
    pub fn request_quit(&mut self, editor: &mut Editor) -> bool {
        self.leave(editor, Leaving::Quit);
        self.out.quit
    }

    /// Goes ahead with `leaving`, or asks first when it loses unsaved work.
    fn leave(&mut self, editor: &mut Editor, leaving: Leaving) {
        match leaving {
            Leaving::Perform(request) => self.perform(editor, request),
            Leaving::Quit => {
                let lost = leaving.loses(editor);
                if lost.is_empty() {
                    self.out.quit = true;
                } else {
                    self.ask_first(leaving, lost);
                }
            }
        }
    }

    fn ask_first(&mut self, leaving: Leaving, lost: Vec<crate::unsaved::Unsaved>) {
        self.ask = Some(Ask {
            leaving,
            lost,
            error: None,
        });
        self.generation += 1;
    }

    /// Whether the window asks about unsaved work.
    pub fn asks_to_save(&self) -> bool {
        self.ask.is_some()
    }

    fn answer(&mut self, editor: &mut Editor, answer: Answer) {
        use crate::unsaved::UnsavedKind;
        let Some(mut ask) = self.ask.take() else {
            return;
        };
        self.generation += 1;
        match answer {
            Answer::Cancel => {}
            Answer::Discard => match ask.leaving.without_saving() {
                Some(request) => self.perform(editor, request),
                None => {
                    editor.drop_recovery_copies();
                    self.out.quit = true;
                }
            },
            Answer::Save => {
                let new = |u: &&crate::unsaved::Unsaved| u.path.is_empty();
                if ask.lost.iter().any(|u| new(&u)) {
                    // It needs a name first; what was asked goes on after.
                    self.open_form(editor, "scene.save");
                    self.after_save = Some(ask.leaving);
                    return;
                }
                let mut failed = None;
                for item in &ask.lost {
                    let request = match item.kind {
                        UnsavedKind::Scene => SAVE.into(),
                        UnsavedKind::Document => {
                            ActionRequest::new("doc.save", json!({"path": item.path}))
                        }
                        UnsavedKind::Code => {
                            ActionRequest::new("code.save", json!({"path": item.path}))
                        }
                    };
                    if let Err(e) = self.perform_now(editor, request) {
                        failed = Some(e);
                    }
                }
                match failed {
                    None => self.leave(editor, ask.leaving),
                    Some(e) => {
                        ask.lost = ask.leaving.loses(editor);
                        ask.error = Some(e);
                        self.ask = Some(ask);
                    }
                }
            }
        }
    }

    /// The open form, if any.
    pub fn form(&self) -> Option<&crate::form::Form> {
        self.form.as_ref()
    }

    /// Fills a field of the open form (for agents and tests).
    pub fn form_set(&mut self, key: &str, value: &str) {
        if let Some(form) = &mut self.form {
            form.set(key, value);
            self.generation += 1;
        }
    }

    /// After a request that opens or makes a document: shows the panel that
    /// edits it.
    fn show_result(&mut self, editor: &mut Editor, request: &ActionRequest, done: &Value) {
        if let (Some(id), Some(size)) = (done["id"].as_str(), done["size"].as_array()) {
            let size: Vec<f64> = size.iter().filter_map(Value::as_f64).collect();
            let most = size.iter().copied().fold(0.0, f64::max);
            let odd = match most {
                m if m > 40.0 => "very big",
                m if m < 0.05 => "very small",
                _ => return,
            };
            let by = size.iter().map(f64::to_string).collect::<Vec<_>>();
            let by = by.join(" x ");
            self.status = format!("{id} is {odd} ({by}): change its Scale in the inspector");
            return;
        }
        let path = match done {
            Value::String(path) => Some(path.as_str()),
            done => done["path"].as_str(),
        };
        let Some(path) = path.map(str::to_owned) else {
            return;
        };
        match request.action.as_str() {
            "doc.open" | "tilemap.edit" => {
                let panel = editor
                    .documents()
                    .kind_of(&path)
                    .and_then(|k| k.panel.clone());
                if let Some(panel) = panel {
                    self.show_panel(editor, &panel);
                }
            }
            "asset.delete" => {
                let uses = done["uses"].as_u64().unwrap_or(0);
                let to = done["moved_to"].as_str().unwrap_or_default();
                self.status = match uses {
                    0 => format!("Deleted {path}; a copy is in {to}"),
                    n => format!("Deleted {path}, which {n} places still use; a copy is in {to}"),
                };
            }
            "asset.sheet" | "tilemap.new" | "particles.new" | "material.new" => {
                self.assets_dirty = true;
                // A new map is there to be painted.
                let open = match request.action.as_str() {
                    "tilemap.new" => "tilemap.edit",
                    _ => "doc.open",
                };
                self.perform(editor, ActionRequest::new(open, json!({"path": path})));
            }
            _ => {}
        }
    }

    /// Performs the open form's action; on an error the form stays open and
    /// shows it.
    pub fn submit_form(&mut self, editor: &mut Editor) {
        let Some(form) = self.form.clone() else {
            return;
        };
        self.generation += 1;
        let args = match form.args() {
            Ok(args) => args,
            Err(e) => {
                if let Some(f) = &mut self.form {
                    f.error = Some(e);
                }
                return;
            }
        };
        let request = ActionRequest::new(form.action.clone(), args);
        let leaving = Leaving::Perform(request.clone());
        if !leaving.loses(editor).is_empty() {
            self.form = None;
            self.leave(editor, leaving);
            return;
        }
        match self.perform_now(editor, request) {
            Ok(()) => {
                self.form = None;
                if let Some(leaving) = self.after_save.take() {
                    self.leave(editor, leaving);
                }
            }
            Err(e) => {
                if let Some(f) = &mut self.form {
                    f.error = Some(e);
                }
            }
        }
    }

    /// Opens the command palette (Ctrl+Shift+P or F1): every action of the
    /// editor and its plugins, searchable; Enter runs the first match, or a
    /// typed line such as `camera.zoom factor=0.5`.
    pub fn open_palette(&mut self) {
        self.palette = Some(String::new());
        self.generation += 1;
    }

    pub fn close_palette(&mut self) {
        self.palette = None;
        self.generation += 1;
    }

    pub fn palette_open(&self) -> bool {
        self.palette.is_some()
    }

    fn refresh_code_key(&mut self, editor: &Editor) {
        let k = self.code.ui_key(editor);
        if k != self.code_key {
            self.code_key = k;
            self.generation += 1;
        }
    }

    /// Whether a text field of the workbench (not the code area) has focus.
    fn ui_field_focused(&self) -> bool {
        self.ui
            .focused()
            .and_then(|id| self.ui.node(id))
            .is_some_and(|n| matches!(n.widget, Widget::TextInput { .. }))
    }

    fn code_pointer(&mut self, editor: &mut Editor, events: &[UiEvent]) {
        let before = self.code.focus;
        self.code.pointer(editor, &self.ui, events);
        if self.code.focus != before {
            self.generation += 1;
        }
    }

    /// Gives a widget event to the code panels; true when it was theirs.
    fn code_event(&mut self, editor: &mut Editor, event: &UiEvent) -> bool {
        let (mut done, mut leaving) = (Vec::new(), Vec::new());
        let taken = self.code.handle(editor, event, &mut |ed, r| {
            perform_or_ask(ed, r, &mut done, &mut leaving)
        });
        self.record(done);
        for leaving in leaving {
            self.leave(editor, leaving);
        }
        taken
    }

    fn record(&mut self, done: Vec<(ActionRequest, Result<Value, String>)>) {
        for (request, result) in done {
            if let Err(e) = &result {
                self.status = format!("{}: {e}", request.action);
                self.generation += 1;
            }
            self.out.performed.push((request, result));
        }
    }

    /// Gives key presses to the code editor or terminal when one has the
    /// keyboard. Returns true when they were taken; the window then skips
    /// its own shortcuts for them.
    ///
    /// These are the main window's keys, [`Self::float_keys`] a floating
    /// one's.
    pub fn keys(&mut self, editor: &mut Editor, keys: &[crate::keys::KeyPress]) -> bool {
        if self.game_takes_input(editor) {
            return true;
        }
        if keys.is_empty()
            || self.palette.is_some()
            || self.adding.is_some()
            || self.renaming.is_some()
            || self.form.is_some()
            || self.ask.is_some()
            || self.resolving
            || self.help.is_some()
            || self.ui_field_focused()
        {
            return false;
        }
        let (mut done, mut leaving) = (Vec::new(), Vec::new());
        let taken = self.code.keys(editor, keys, &mut |ed, r| {
            perform_or_ask(ed, r, &mut done, &mut leaving)
        });
        self.record(done);
        for leaving in leaving {
            self.leave(editor, leaving);
        }
        if let Some(status) = self.code.status.take() {
            self.status = status;
        }
        self.refresh_code_key(editor);
        taken
    }

    /// [`Self::keys`] for keys pressed in floating window `id`.
    pub fn float_keys(
        &mut self,
        editor: &mut Editor,
        id: u32,
        keys: &[crate::keys::KeyPress],
    ) -> bool {
        let taken = self.in_float(editor, id, |bench, editor| bench.keys(editor, keys));
        taken.unwrap_or(false)
    }

    /// Whether the window's keys and mouse go to the game running in the
    /// viewport: it was given them (by Play, a click into it, or the
    /// `play.focus` action) and nothing of the editor's is open over it.
    pub fn game_takes_input(&self, editor: &Editor) -> bool {
        editor.state().play.takes_input()
            && self.palette.is_none()
            && self.adding.is_none()
            && self.renaming.is_none()
            && self.form.is_none()
            && self.ask.is_none()
            && !self.resolving
            && self.help.is_none()
            && self.menubar.open.is_none()
            && self.context.is_none()
            && !self.ui_field_focused()
    }

    /// Hands the keyboard over when the game got it, and takes it back at
    /// a click outside the viewport.
    fn sync_play_focus(&mut self, editor: &mut Editor, input: &UiInput) {
        let focused = editor.state().play.takes_input();
        if focused && !self.play_focused {
            self.ui.focus(None);
            if self.code.focus != KeyFocus::None {
                self.code.focus = KeyFocus::None;
                self.generation += 1;
            }
        }
        self.play_focused = focused;
        let pressed = input.primary_pressed || input.secondary.pressed || input.middle.pressed;
        let outside = match (input.pointer, self.viewport_rect()) {
            (Some(p), Some(r)) => !r.contains(p),
            // Another window, or no viewport on screen.
            (Some(_), None) => true,
            (None, _) => false,
        };
        if focused && pressed && outside {
            self.play_focused = false;
            self.perform_action(editor, EditorAction::PlayFocus { focused: false });
        }
    }

    /// Performs several edits as one step; none is nothing.
    fn perform_edits(&mut self, editor: &mut Editor, mut commands: Vec<EditCommand>) {
        let command = match commands.len() {
            0 => return,
            1 => commands.remove(0),
            _ => EditCommand::Batch { commands },
        };
        self.perform_action(editor, EditorAction::Edit(command));
    }

    /// Adds a component to every selected node without it.
    fn add_component(&mut self, editor: &mut Editor, component: &str) {
        let value = editor.schema().default_value(component);
        let value = value.map_or_else(|| json!({}), choices::tidy);
        let without = |id: &&String| {
            let node = editor.scene().node(id);
            node.is_some_and(|n| !n.components.contains_key(component))
        };
        let ids = editor.state().selection.iter().filter(without);
        let each = ids.map(|id| EditCommand::SetComponent {
            id: id.clone(),
            component: component.to_owned(),
            value: value.clone(),
        });
        self.perform_edits(editor, each.collect());
        self.folded.remove(component);
    }

    /// Applies what was typed into the inspector field `id` as Enter would.
    fn commit_field(&mut self, editor: &mut Editor, id: Option<NodeId>) {
        let Some(id) = id else { return };
        let inspector =
            Some(id) == self.parts.name || self.parts.grids.iter().any(|g| g.owns_text(id));
        let Some(node) = self.ui.node(id).filter(|n| n.edited && inspector) else {
            return;
        };
        let Widget::TextInput { text, .. } = &node.widget else {
            return;
        };
        let text = text.clone();
        self.ui.set_edited(id, false);
        self.handle(
            editor,
            &UiEvent::Submitted { id, text },
            quasar_ui::Modifiers::default(),
        );
    }

    /// Ends typing into `field`, which had the keyboard before this
    /// frame's input, when it lost it or the person clicked elsewhere. What
    /// was typed is applied; Escape drops it.
    fn leave_field(&mut self, editor: &mut Editor, field: Option<NodeId>, input: &UiInput) {
        let Some(id) = field.filter(|_| self.palette.is_none() && self.form.is_none()) else {
            return;
        };
        if !matches!(
            self.ui.node(id).map(|n| &n.widget),
            Some(Widget::TextInput { .. })
        ) {
            return;
        }
        let left = self.ui.focused() != field;
        let pressed = input.primary_pressed || input.secondary.pressed || input.middle.pressed;
        let elsewhere = pressed
            && match (input.pointer, self.node_rect(id)) {
                (Some(p), Some(r)) => !r.contains(p),
                _ => false,
            };
        if input.cancel {
            self.ui.set_edited(id, false);
            self.generation += 1;
        } else if left || elsewhere {
            if field == self.parts.rename_node {
                let text = self.text_of(field);
                self.end_rename(editor, Some(&text));
            } else {
                self.commit_field(editor, field);
            }
            if !left {
                self.ui.focus(None);
            }
        }
    }

    /// Where text is being typed in the main window, or in a floating one,
    /// for an input method's window to be beside; `None` when nowhere.
    pub fn ime_area(&self, editor: &Editor, float: Option<u32>) -> Option<[f32; 4]> {
        let (ui, code) = match float {
            Some(id) => (self.float_ui(id)?, self.float_code_nodes(id).0),
            None => (&self.ui, self.code.code_node()),
        };
        if let Some(r) = ui.focused_text() {
            return Some([r.x, r.y, r.width, r.height]);
        }
        let rect = ui
            .layout_entries()
            .iter()
            .find(|e| Some(e.id) == code)?
            .rect;
        self.code.ime_area(editor, rect)
    }

    /// Gives the main window's screen reader the code that shows.
    pub fn update_access_text(&mut self, editor: &Editor) {
        let Some(node) = self.code.code_node() else {
            return;
        };
        let entries = self.ui.layout_entries();
        let Some(rect) = entries.iter().find(|e| e.id == node).map(|e| e.rect) else {
            return;
        };
        let text = self.code.access_text(editor, rect);
        let _ = self.ui.set_access_text(node, text);
        let _ = self.ui.set_access_name(node, Some("Code".into()));
    }

    /// The code editor and terminal panels.
    pub fn code(&self) -> &crate::code_panel::CodePanels {
        &self.code
    }

    pub fn code_mut(&mut self) -> &mut crate::code_panel::CodePanels {
        &mut self.code
    }

    /// Sets the clipboard used by text fields and the code panels.
    pub fn set_clipboard(&mut self, clipboard: crate::code_panel::SharedClipboard) {
        self.code.clipboard = Some(clipboard);
    }

    /// Changes whenever what the window shows changes: the panels were
    /// rebuilt, the status line changed, or a viewport drag is under way.
    /// The window redraws only when this (or the input) changes, so an
    /// idle editor draws nothing.
    pub fn paint_key(&self, editor: &Editor) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.built.hash(&mut h);
        self.status_text(editor).hash(&mut h);
        self.drag.is_some().hash(&mut h);
        if let Some(camera) = self.camera_preview {
            let place = [camera.yaw, camera.pitch, camera.distance].into_iter();
            for v in place.chain(camera.target) {
                v.to_bits().hash(&mut h);
            }
        }
        self.hot.is_some().hash(&mut h);
        self.code.paint_key(editor).hash(&mut h);
        let floats = self.floats.iter().map(|f| &f.parts);
        for film in std::iter::once(&self.parts)
            .chain(floats)
            .flat_map(|p| &p.films)
        {
            film.shown.hash(&mut h);
        }
        // Animated tool drawing (such as animated tiles) changes with time.
        let now = crate::plugin::preview_ms();
        // So do particles and sprites, which play in the scene that is being edited.
        let revision = editor.revision();
        let moves = match self.moves.get() {
            Some((at, moves)) if at == revision => moves,
            _ => moving(editor),
        };
        self.moves.set(Some((revision, moves)));
        if moves {
            (now / 33).hash(&mut h);
        }
        for tool in &editor.plugins().tools {
            if let Some(period) = tool.animation.as_ref().and_then(|a| a(editor)) {
                (now / u64::from(period.max(16))).hash(&mut h);
            }
        }
        h.finish()
    }

    /// Runs a palette choice: the action if it needs no arguments,
    /// otherwise its name in the palette for the arguments.
    fn choose(&mut self, editor: &mut Editor, info: crate::ActionInfo) {
        let required = required_args(&info);
        if required.is_empty() {
            self.palette = None;
            self.perform(editor, ActionRequest::new(info.name.clone(), json!({})));
        } else if crate::form::Form::for_action(&info.name, &info.description, &info.args).is_some()
        {
            self.palette = None;
            self.open_form(editor, &info.name);
        } else {
            self.palette = Some(format!("{} ", info.name));
            self.status = format!(
                "{} needs {}: type them as key=value",
                info.name,
                required.join(", ")
            );
        }
        self.generation += 1;
    }

    fn submit_palette(&mut self, editor: &mut Editor, text: &str) {
        let text = text.trim();
        if text.contains(char::is_whitespace) || text.starts_with('{') {
            match ActionRequest::parse_command(text) {
                Ok(request) => {
                    self.palette = None;
                    self.perform(editor, request);
                }
                Err(e) => self.status = format!("palette: {e}"),
            }
            self.generation += 1;
            return;
        }
        if let Some(exact) = editor.actions().into_iter().find(|a| a.name == text) {
            return self.choose(editor, exact);
        }
        match palette_matches(&editor.actions(), text).into_iter().next() {
            Some(first) => self.choose(editor, first),
            None => {
                self.status = format!("no action matches '{text}'");
                self.generation += 1;
            }
        }
    }

    /// Lays the workbench out for `editor` without input (for screenshots
    /// and the first frame).
    pub fn prepare(&mut self, editor: &Editor, rect: Rect, scale: f32, measure: &dyn TextMeasure) {
        if self.rect != rect || self.scale != scale {
            self.generation += 1;
        }
        self.rect = rect;
        self.scale = scale;
        self.sync_layout(editor);
        self.ensure_built(editor, measure);
        if let Some(status) = self.parts.status {
            let _ = self
                .ui
                .set_text(status, UiText::literal(self.status_text(editor)));
        }
    }

    /// Runs one frame: handles `input`, performs what it asks on `editor`,
    /// and rebuilds the panels when the editor changed.
    pub fn update(
        &mut self,
        editor: &mut Editor,
        input: &UiInput,
        rect: Rect,
        scale: f32,
        measure: &dyn TextMeasure,
        dt: f32,
    ) -> WorkbenchOutput {
        if self.rect != rect || self.scale != scale {
            self.generation += 1;
        }
        self.rect = rect;
        self.scale = scale;
        // A visible Profiler or Memory panel refreshes twice a second.
        self.stats_age += dt;
        if self.stats_age >= 0.5 {
            self.stats_age = 0.0;
            let docks = std::iter::once(&self.dock).chain(self.floats.iter().map(|f| &f.dock));
            let mut stacks = docks.flat_map(|dock| &dock.frame().stacks);
            if stacks.any(|s| matches!(s.active.as_deref(), Some(PROFILER | MEMORY))) {
                self.generation += 1;
            }
        }
        self.watch_documents(editor, dt);
        self.refresh_code_key(editor);
        self.sync_layout(editor);
        self.frame(editor, input, measure, dt);
        if self.menubar.open.is_none()
            && self.context.is_none()
            && let Some(panel) = input.pointer.and_then(|p| self.dock.panel_at(p))
        {
            self.last_panel = Some(panel);
        }
        self.hover(editor, input);
        self.sync_layout(editor);
        self.ensure_built(editor, measure);
        if let Some(status) = self.parts.status {
            let _ = self
                .ui
                .set_text(status, UiText::literal(self.status_text(editor)));
        }
        std::mem::take(&mut self.out)
    }

    /// What a frame does in every window, on the surface that is in place:
    /// `input` to widgets, drags, the dock and the code panels.
    fn frame(&mut self, editor: &mut Editor, input: &UiInput, measure: &dyn TextMeasure, dt: f32) {
        self.ensure_built(editor, measure);
        // While the code editor or terminal has the keyboard, keys reach
        // them through [`Workbench::keys`], not the widgets' focus. A game
        // that takes input gets it from the window.
        self.sync_play_focus(editor, input);
        let composing = (input.preedit.clone(), input.preedit_cursor);
        let sanitized;
        let input = if self.game_takes_input(editor)
            || (self.code.focus != KeyFocus::None && !self.ui_field_focused())
        {
            let mut i = input.clone();
            strip_keys(&mut i);
            sanitized = i;
            &sanitized
        } else {
            input
        };
        self.pressed = input.primary_down || input.primary_released;
        let field = self.ui.focused();
        let frame = self
            .ui
            .update(input, self.rect, self.scale, Edges::ZERO, measure, dt);
        self.leave_field(editor, field, input);
        self.close_popups(input);
        self.code_pointer(editor, &frame.events);
        self.continue_drag(editor, input, dt);
        if input.cancel && self.dock.cancel_drag() {
            self.generation += 1;
        }
        for event in &frame.events {
            if let Some(change) = self.dock.event(event) {
                self.dock_changed(editor, change);
            } else if !self.code_event(editor, event) {
                self.handle(editor, event, frame.modifiers);
            }
        }
        self.settle_property(editor);
        self.last_pointer = input.pointer;
        if let Some(change) = self.dock.pointer(input.pointer, input.primary_down) {
            self.dock_changed(editor, change);
        }
        if let Some(change) = self.dock.wheel(input.pointer, input.scroll) {
            self.dock_changed(editor, change);
        }
        let composing = (composing.0.as_str(), composing.1);
        self.code
            .update(editor, &self.ui, input.pointer, composing, dt);
        if let Some(status) = self.code.status.take() {
            self.status = status;
        }
        self.refresh_code_key(editor);
    }

    /// About once a second, notices files of open documents changed by
    /// other programs; while the scene or a document is unsaved, writes
    /// recovery copies every [`crate::docs::AUTOSAVE_SECONDS`].
    fn watch_documents(&mut self, editor: &mut Editor, dt: f32) {
        self.disk_age += dt;
        if self.disk_age >= 1.0 {
            self.disk_age = 0.0;
            if let Some(change) = editor.check_documents().last() {
                self.status = change.message();
            }
        }
        if !editor.has_unsaved() {
            self.autosave_age = 0.0;
            return;
        }
        self.autosave_age += dt;
        if self.autosave_age >= crate::docs::AUTOSAVE_SECONDS {
            self.autosave_age = 0.0;
            if let Err(e) = editor.autosave() {
                self.status = format!("autosave failed: {e}");
            }
        }
    }

    fn status_text(&self, editor: &Editor) -> String {
        let scene = scene_name(editor);
        let dirty = if editor.session().is_dirty() {
            " *"
        } else {
            ""
        };
        let play = match editor.state().play.mode {
            PlayMode::Stopped => String::new(),
            _ if editor.play_starting() => {
                "   building and starting the game (Stop cancels)...".into()
            }
            PlayMode::Playing => {
                let hint = if editor.state().play.process {
                    ": play in the game's own window"
                } else if self.game_takes_input(editor) {
                    ": keys and mouse go to the game, click outside it to edit"
                } else if editor.state().play.view == PlayView::Game {
                    ": click the view to play"
                } else {
                    ""
                };
                format!("   playing, tick {}{hint}", editor.state().play.tick)
            }
            PlayMode::Paused => format!("   paused, tick {}", editor.state().play.tick),
        };
        format!("{}{dirty}{play}   |   {}", scene, self.status)
    }

    /// Takes the editor's layout when it changed (an agent may set it).
    fn sync_layout(&mut self, editor: &Editor) {
        if self.current_float.is_some() {
            return;
        }
        let source = &editor.state().layout;
        if self.layout_source.as_ref() == Some(source) {
            return;
        }
        let layout = if source.is_null() {
            default_layout_for(editor)
        } else {
            serde_json::from_value(source.clone()).unwrap_or_else(|e| {
                self.status = format!("layout ignored: {e}");
                default_layout_for(editor)
            })
        };
        self.dock.set_layout(layout);
        self.layout_source = Some(source.clone());
        self.generation += 1;
        self.sync_floats();
    }

    fn dock_changed(&mut self, editor: &mut Editor, change: DockAreaEvent) {
        match change {
            DockAreaEvent::Redraw | DockAreaEvent::Maximized(_) => self.generation += 1,
            DockAreaEvent::Changed | DockAreaEvent::Activated(_) | DockAreaEvent::Closed(_) => {
                self.commit_layout(editor)
            }
            DockAreaEvent::TornOff { panel, at } => {
                if self.current_float.is_some() {
                    self.pending_tear = Some((panel, at));
                } else {
                    self.tear_from_main(editor, &panel, at);
                }
                self.generation += 1;
            }
        }
    }

    /// The panel under the pointer last frame, else the viewport.
    fn focused_panel(&self) -> Option<String> {
        self.last_pointer
            .and_then(|p| self.dock.panel_at(p))
            .or_else(|| self.dock.is_open(VIEWPORT).then(|| VIEWPORT.to_owned()))
    }

    fn commit_layout(&mut self, editor: &mut Editor) {
        if self.current_float.is_some() {
            // A float's own dock: its panels go back into the layout once
            // its update is over.
            self.float_dirty = true;
            self.generation += 1;
            return;
        }
        let layout = serde_json::to_value(self.dock.layout()).expect("layouts serialize");
        self.perform_action(editor, EditorAction::LayoutSet { layout });
        // The dock already shows it (and may be mid-drag).
        self.layout_source = Some(editor.state().layout.clone());
        self.generation += 1;
        self.sync_floats();
    }

    fn pointer(&self, input: &UiInput) -> Option<[f32; 2]> {
        input.pointer.map(|p| [p.x, p.y])
    }

    fn continue_drag(&mut self, editor: &mut Editor, input: &UiInput, dt: f32) {
        let Some(drag) = self.drag.clone() else {
            return;
        };
        let Some(p) = self.pointer(input) else {
            return;
        };
        match drag {
            Drag::Gizmo(g) => {
                let Some(view) = self.view(editor) else {
                    self.drag = None;
                    return;
                };
                // Ctrl snaps, or doesn't when snapping is on.
                let gizmo = snapping(editor, input.active_modifiers());
                let action = g.action(&view, p, &gizmo);
                if input.primary_down {
                    self.preview = action;
                } else {
                    self.drag = None;
                    self.preview = None;
                    if let Some(action) = action {
                        self.perform_action(editor, action);
                    }
                }
            }
            Drag::Look { last } => self.continue_look(editor, input, p, last, dt),
            Drag::Box {
                start, additive, ..
            } => self.continue_box(editor, input.primary_down, start, p, additive),
            Drag::Rows(drag) => self.continue_rows(editor, input.primary_down, p, drag),
            Drag::Asset {
                index,
                start,
                active,
            } => {
                if input.primary_down {
                    if view::dragged(start, p) && !active {
                        self.drag = Some(Drag::Asset {
                            index,
                            start,
                            active: true,
                        });
                    }
                } else {
                    self.drag = None;
                    if active {
                        self.drop_asset(editor, index, p);
                    }
                }
            }
            Drag::Tool {
                mut points,
                shift,
                control,
            } => {
                let last = *points.last().expect("a gesture starts with a point");
                if (p[0] - last[0]).hypot(p[1] - last[1]) >= 3.0 {
                    points.push(p);
                }
                if input.primary_down {
                    self.drag = Some(Drag::Tool {
                        points,
                        shift,
                        control,
                    });
                } else {
                    self.drag = None;
                    let request = (|| {
                        let tool = editor.plugins().tool(editor.state().tool.as_deref()?)?;
                        let gesture = tool.gesture.clone();
                        let input = self.tool_input(editor, &points, shift, control)?;
                        gesture(editor, &input)
                    })();
                    if let Some(request) = request {
                        self.perform(editor, request);
                    }
                }
            }
            Drag::Ui { drag, click } => {
                let to = drag.at(p, editor.state().gizmo.snap);
                if input.primary_down {
                    self.ui_preview = to;
                } else {
                    self.drag = None;
                    self.ui_preview = None;
                    if let Some(to) = to {
                        self.perform_action(editor, drag.action(editor.scene(), &to));
                    } else if click.is_some() && !drag.moved(p) {
                        self.perform_action(editor, view::click_action(click, false));
                    } else if drag.moved(p) && !drag.moves() {
                        self.status = "its panel places it: give the panel the free layout, or \
                                       drag the panel"
                            .into();
                        self.generation += 1;
                    }
                }
            }
            Drag::Move { drag, click } => {
                let Some(view) = self.view(editor) else {
                    self.drag = None;
                    return;
                };
                let held = input.active_modifiers();
                let gizmo = snapping(editor, held);
                let action = drag.at(&view, p, &gizmo, held.shift);
                if input.primary_down {
                    self.preview = action;
                } else {
                    self.drag = None;
                    self.preview = None;
                    if let Some(action) = action {
                        self.perform_action(editor, action);
                    } else if click.is_some() && !drag.moved(p) {
                        self.perform_action(editor, view::click_action(click, false));
                    }
                }
            }
            Drag::Size(drag) => {
                let Some(view) = self.view(editor) else {
                    self.drag = None;
                    return;
                };
                let held = input.active_modifiers();
                let gizmo = snapping(editor, held);
                let to = drag.at(&view, p, &gizmo, held.shift, held.alt);
                if input.primary_down {
                    self.size_preview = to;
                } else {
                    self.drag = None;
                    self.size_preview = None;
                    if let Some(to) = to {
                        self.perform_action(editor, drag.action(editor.scene(), &to));
                    }
                }
            }
            Drag::Band {
                start,
                additive,
                click,
            } => {
                let moved = crate::flat::moved(start, p);
                if input.primary_down {
                    self.band = moved.then_some(p);
                    return;
                }
                self.drag = None;
                self.band = None;
                if !moved {
                    if click.is_some() || !editor.state().selection.is_empty() {
                        self.perform_action(editor, view::click_action(click, additive));
                    }
                    return;
                }
                let Some(view) = self.view(editor) else {
                    return;
                };
                let world = self.shown(editor);
                let locked = &editor.state().locked;
                let mut ids = self.flat_view.borrow().inside(&view, locked, [start, p]);
                let within = |v: f32, i: usize| start[i].min(p[i]) <= v && v <= start[i].max(p[i]);
                for (id, at) in &self.bare(&view, &world) {
                    let at = view.project(at.translation);
                    if at.is_some_and(|at| within(at[0], 0) && within(at[1], 1))
                        && !locked.contains(id)
                    {
                        ids.push(id.clone());
                    }
                }
                let mode = if additive {
                    SelectMode::Add
                } else {
                    SelectMode::Replace
                };
                self.perform_action(editor, EditorAction::Select { ids, mode });
            }
            Drag::Camera { pan, start, button } => {
                let height = self.viewport_rect().map_or(600.0, |r| r.height);
                let action = view::camera_drag(
                    &editor.state().camera,
                    [p[0] - start[0], p[1] - start[1]],
                    height,
                    pan,
                );
                if input.button(button).down {
                    let mut cam = editor.state().camera;
                    apply_camera(&mut cam, &action);
                    self.camera_preview = Some(cam);
                } else {
                    self.drag = None;
                    self.camera_preview = None;
                    if p != start {
                        self.perform_action(editor, action);
                    }
                }
            }
        }
    }

    /// Highlights the gizmo handle under the pointer.
    fn hover(&mut self, editor: &Editor, input: &UiInput) {
        if matches!(self.drag, Some(Drag::Gizmo(_))) {
            return;
        }
        let hot = (|| {
            let view = self.view(editor)?;
            let p = self.pointer(input)?;
            if !view.rect.contains(Vec2::new(p[0], p[1])) || editor.state().selection.is_empty() {
                return None;
            }
            let world = self.shown(editor);
            self.gizmo(editor, &view, &world)?.hit(&view, p)
        })();
        self.hot = hot;
        self.over = (|| {
            let view = self.view(editor)?;
            let p = self.pointer(input)?;
            let state = editor.state();
            if hot.is_some()
                || view.mode != ViewMode::TwoD
                || state.tool.is_some()
                || self.context.is_some()
                || plays_in_view(&state.play)
                || !view.rect.contains(Vec2::new(p[0], p[1]))
                || self.ui_view.borrow().pick(p, &state.locked).is_some()
            {
                return None;
            }
            let flat = self.flat_view.borrow();
            let here = flat.at(&view, &state.locked, p);
            here.first().map(|id| (*id).to_owned())
        })();
    }

    fn handle(&mut self, editor: &mut Editor, event: &UiEvent, modifiers: quasar_ui::Modifiers) {
        if let Some(context) = &self.context
            && let Some(menu) = context.handle(event)
        {
            self.context = None;
            self.generation += 1;
            if let MenuEvent::Chosen(text) = menu
                && let Some(command) = Command::from_text(&text)
            {
                self.run(editor, command);
            }
            return;
        }
        if let Some(menu) = self.menubar.handle(event) {
            self.context = None;
            self.generation += 1;
            if let MenuEvent::Chosen(text) = menu
                && let Some(command) = Command::from_text(&text)
            {
                self.run(editor, command);
            }
            return;
        }
        if self.inspector_event(editor, event) {
            return;
        }
        let p = &self.parts;
        match event {
            UiEvent::Pressed(ActionId(id)) if id & !0xFFFF == COMMAND_BASE => {
                if let Some(command) = p.commands.get((id & 0xFFFF) as usize).cloned() {
                    self.run(editor, command);
                }
            }
            UiEvent::Changed {
                id,
                value: UiValue::UInt(row),
            } if Some(*id) == p.tree => {
                // The arrow keys; a press comes as `PointerPressed`.
                let row = self.tree_rows.get(*row as usize).map(|r| r.id.clone());
                if let Some(id) = row.filter(|_| !self.pressed) {
                    let ids = vec![id];
                    let mode = SelectMode::Replace;
                    self.perform_action(editor, EditorAction::Select { ids, mode });
                }
            }
            UiEvent::PointerPressed {
                id,
                button,
                position,
                ..
            } if Some(*id) == p.tree => {
                let origin = self.node_rect(*id).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                let at = Vec2::new(origin.x + position.x, origin.y + position.y);
                self.press_tree(editor, *button, at, modifiers);
            }
            UiEvent::DoubleClicked { id, button, .. }
                if Some(*id) == p.tree && *button == PointerButton::Primary =>
            {
                // Looks at it.
                if !modifiers.shift && !modifiers.control && editor.state().primary().is_some() {
                    self.perform_action(editor, EditorAction::CameraFocus { ids: None });
                }
            }
            UiEvent::DoubleClicked { id, .. } if p.asset_tiles.iter().any(|(n, _)| n == id) => {
                let item = self.asset_items.get(self.asset_index).cloned();
                self.drag = None;
                match item {
                    Some(i) if i.folder => {
                        self.perform_action(editor, EditorAction::AssetsFolder { path: i.path });
                    }
                    Some(i)
                        if crate::assets::is_sound(&i.path)
                            && editor.actions().iter().any(|a| a.name == "sound.play") =>
                    {
                        let play = json!({ "path": i.path });
                        self.perform(editor, ActionRequest::new("sound.play", play));
                    }
                    Some(i) if editor.documents().kind_of(&i.path).is_some() => {
                        let open = ActionRequest::new("doc.open", json!({ "path": i.path }));
                        self.perform(editor, open);
                    }
                    Some(_) => self.run(editor, Command::Instance),
                    _ => {}
                }
            }
            UiEvent::Submitted { id, text } if Some(*id) == p.filter => {
                let text = text.clone();
                self.perform_action(editor, EditorAction::FilterSet { text });
            }
            UiEvent::TextChanged { id, text } if Some(*id) == p.filter => {
                let text = text.clone();
                self.perform_action(editor, EditorAction::FilterSet { text });
            }
            UiEvent::Submitted { id, text } if Some(*id) == p.rename_node => {
                let text = text.clone();
                self.end_rename(editor, Some(&text));
            }
            UiEvent::TextChanged { id, text } if Some(*id) == p.add_input => {
                self.ui.set_edited(*id, false);
                let text = text.clone();
                self.type_add(&text);
            }
            UiEvent::Submitted { id, .. } if Some(*id) == p.add_input => self.submit_add(editor),
            UiEvent::Changed {
                id,
                value: UiValue::UInt(row),
            } if Some(*id) == p.add_list => self.choose_add(editor, *row as usize),
            UiEvent::Submitted { id, text } if Some(*id) == p.name => {
                if let Some(node) = editor.state().primary().map(str::to_owned) {
                    let command = EditCommand::Rename {
                        id: node,
                        name: text.clone(),
                    };
                    self.perform_action(editor, EditorAction::Edit(command));
                }
            }
            UiEvent::TextChanged { id, text } if p.form_inputs.iter().any(|(n, _)| n == id) => {
                // The form holds the text, not the field.
                self.ui.set_edited(*id, false);
                let i = p.form_inputs.iter().find(|(n, _)| n == id).unwrap().1;
                if let Some(f) = self.form.as_mut().and_then(|f| f.fields.get_mut(i)) {
                    f.text = text.clone();
                }
                self.form_focus = i;
            }
            UiEvent::Changed { id, value } if p.form_inputs.iter().any(|(n, _)| n == id) => {
                let i = p.form_inputs.iter().find(|(n, _)| n == id).unwrap().1;
                if let Some(f) = self.form.as_mut().and_then(|f| f.fields.get_mut(i)) {
                    f.choice = match value {
                        UiValue::UInt(v) => *v as usize,
                        UiValue::Bool(b) => usize::from(*b),
                        _ => f.choice,
                    };
                }
                self.form_focus = i;
            }
            UiEvent::Submitted { id, .. } if p.form_inputs.iter().any(|(n, _)| n == id) => {
                self.submit_form(editor);
            }
            UiEvent::TextChanged { id, text } if Some(*id) == p.palette_input => {
                self.ui.set_edited(*id, false);
                self.palette = Some(text.clone());
                self.generation += 1;
            }
            UiEvent::Submitted { id, text } if Some(*id) == p.palette_input => {
                let text = text.clone();
                self.submit_palette(editor, &text);
            }
            UiEvent::Changed {
                id,
                value: UiValue::UInt(row),
            } if Some(*id) == p.palette_list => {
                if let Some(info) = self.palette_items.get(*row as usize).cloned() {
                    self.choose(editor, info);
                }
            }
            UiEvent::Submitted { id, text } if Some(*id) == p.console => {
                match ActionRequest::parse_command(text) {
                    Ok(request) => self.perform(editor, request),
                    Err(e) => {
                        self.status = format!("console: {e}");
                    }
                }
                self.generation += 1;
            }
            UiEvent::PointerPressed {
                id,
                button,
                position,
                modifiers,
                ..
            } => {
                if let Some(&(_, index)) = p.asset_tiles.iter().find(|(n, _)| n == id) {
                    if *button == PointerButton::Secondary {
                        let r = self.node_rect(*id).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                        self.asset_index = index;
                        let at = Vec2::new(r.x + position.x, r.y + position.y);
                        self.open_asset_menu(editor, Some(index), at);
                    } else if *button == PointerButton::Primary {
                        if self.asset_index != index {
                            self.asset_index = index;
                            self.generation += 1;
                        }
                        let r = self.node_rect(*id).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                        self.drag = Some(Drag::Asset {
                            index,
                            start: [r.x + position.x, r.y + position.y],
                            active: false,
                        });
                    }
                } else if Some(*id) == p.assets && *button == PointerButton::Secondary {
                    let r = self.node_rect(*id).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                    let at = Vec2::new(r.x + position.x, r.y + position.y);
                    self.open_asset_menu(editor, None, at);
                } else if Some(*id) == p.viewport {
                    self.viewport_press(editor, *button, *position, *modifiers);
                }
            }
            UiEvent::Scrolled { id, delta, .. }
                if Some(*id) == p.viewport
                    && delta.y != 0.0
                    && !plays_in_view(&editor.state().play) =>
            {
                if self.flying() {
                    self.change_fly_speed(delta.y);
                } else {
                    self.perform_action(editor, view::wheel_zoom(delta.y));
                }
            }
            _ => {}
        }
    }

    fn viewport_press(
        &mut self,
        editor: &mut Editor,
        button: PointerButton,
        local: Vec2,
        modifiers: quasar_ui::Modifiers,
    ) {
        let Some(view) = self.view(editor) else {
            return;
        };
        let p = [view.rect.x + local.x, view.rect.y + local.y];
        // The viewport is the game's screen: a click gives it the keyboard,
        // and picks nothing.
        if plays_in_view(&editor.state().play) {
            let play = editor.state().play;
            if play.mode == PlayMode::Playing && !play.focused {
                self.perform_action(editor, EditorAction::PlayFocus { focused: true });
            }
            return;
        }
        match button {
            PointerButton::Primary if modifiers.alt => {
                self.drag = Some(Drag::Camera {
                    pan: false,
                    start: p,
                    button,
                });
            }
            PointerButton::Primary if editor.state().tool.is_some() => {
                self.drag = Some(Drag::Tool {
                    points: vec![p],
                    shift: modifiers.shift,
                    control: modifiers.control,
                });
            }
            PointerButton::Primary => {
                let world = self.world(editor);
                if let Some(g) = self.gizmo(editor, &view, &world)
                    && let Some(handle) = g.hit(&view, p)
                {
                    self.drag = Some(Drag::Gizmo(g.begin(handle, p)));
                    return;
                }
                let additive = modifiers.shift || modifiers.control;
                if self.press_ui(editor, p, additive) {
                    return;
                }
                if view.mode == ViewMode::TwoD {
                    self.press_flat(editor, &view, p, additive);
                    return;
                }
                match self.pick(editor, &view, &world, p) {
                    Some(id) => {
                        self.perform_action(editor, view::click_action(Some(id), additive));
                    }
                    None => {
                        self.drag = Some(Drag::Box {
                            start: p,
                            to: p,
                            additive,
                        });
                    }
                }
            }
            PointerButton::Secondary if view.mode == ViewMode::ThreeD => {
                self.fly.stop();
                self.drag = Some(Drag::Look { last: p });
            }
            PointerButton::Secondary | PointerButton::Middle => {
                let pan = modifiers.shift;
                self.drag = Some(Drag::Camera {
                    pan,
                    start: p,
                    button,
                });
            }
            _ => {}
        }
    }

    fn run(&mut self, editor: &mut Editor, command: Command) {
        match command {
            Command::Act(mut request) => {
                // A panel's "Add to scene": where the person looks.
                let instance = request.action == "asset.instance";
                if instance && request.args.get("at").is_none() {
                    request.args["at"] = json!(Self::looked_at(editor));
                }
                self.perform(editor, request);
            }
            Command::Tab(panel) => self.show_panel(editor, &panel),
            Command::TogglePanel(panel) => {
                if self.dock.is_open(&panel) {
                    if self.dock.close(&panel) {
                        self.commit_layout(editor);
                    }
                } else if self.dock.show(&panel) {
                    self.commit_layout(editor);
                }
            }
            Command::Maximize => {
                let panel = self
                    .dock
                    .maximized()
                    .map(str::to_owned)
                    .or_else(|| self.focused_panel());
                if let Some(panel) = panel {
                    self.dock.toggle_maximize(&panel);
                    self.generation += 1;
                }
            }
            Command::Float => {
                let panel = self
                    .last_panel
                    .clone()
                    .filter(|p| p != VIEWPORT && self.dock.layout().in_tree(p))
                    .or_else(|| {
                        self.dock
                            .frame()
                            .stacks
                            .iter()
                            .filter_map(|s| s.active.clone())
                            .find(|p| p != VIEWPORT)
                    });
                match panel {
                    Some(panel) => {
                        let size = self
                            .dock
                            .frame()
                            .stack_of(&panel)
                            .map_or(FLOAT_SIZE, |s| (s.rect.width, s.rect.height));
                        let rect = self
                            .screen
                            .map(|m| [m.x + (m.width - size.0) / 2.0, m.y + 80.0, size.0, size.1]);
                        self.float_panel(editor, &panel, rect);
                    }
                    None => self.status = "no panel to float".into(),
                }
            }
            Command::DockAll => {
                let ids: Vec<u32> = self.dock.floating().iter().map(|f| f.id).collect();
                for id in ids {
                    self.dock.dock_back(id);
                }
                self.commit_layout(editor);
            }
            Command::ResetLayout => {
                self.dock.set_layout(default_layout_for(editor));
                self.commit_layout(editor);
            }
            Command::Palette => self.open_palette(),
            Command::Form(action) => {
                self.open_form(editor, &action);
            }
            Command::Ask(request) => {
                self.open_form(editor, &request.action);
                if let (Some(form), Some(args)) = (&mut self.form, request.args.as_object()) {
                    form.fill(args);
                }
            }
            Command::FormSubmit => self.submit_form(editor),
            Command::FormCancel => {
                self.form = None;
                self.after_save = None;
                self.generation += 1;
            }
            Command::PaletteWith(line) => {
                self.palette = Some(line);
                self.generation += 1;
            }
            Command::ShowAct(panel, request) => {
                self.show_panel(editor, &panel);
                // "Find file" and "Find in project" are for typing at once.
                match request.args["side"].as_str() {
                    Some("files") => self.code.focus_find(false),
                    Some("search") => self.code.focus_find(true),
                    _ => {}
                }
                self.generation += 1;
                self.perform(editor, request);
            }
            Command::Quit => self.leave(editor, Leaving::Quit),
            Command::Projects => self.out.projects = true,
            Command::Guide => {
                self.out.page = Some(GUIDE.into());
                self.status = format!("The guide is at {GUIDE}");
                self.generation += 1;
            }
            Command::Finished => {
                let dist = editor.project_root().map(|root| root.join("dist"));
                let built = editor.extension::<crate::code::CodeWorkspace>();
                let folder = built.and_then(|ws| ws.built.clone()).or(dist);
                self.status = match folder.filter(|f| f.is_dir()) {
                    Some(folder) => {
                        let text = folder.display().to_string();
                        self.out.page = Some(text.clone());
                        format!("The finished game is in {text}")
                    }
                    None => "No finished game yet: Build finished game makes one".into(),
                };
                self.generation += 1;
            }
            Command::Help(help) => {
                self.help = help;
                self.generation += 1;
            }
            Command::Leave(answer) => self.answer(editor, answer),
            Command::CloseConflict => self.close_conflict(),
            Command::Add { inside } => self.open_add(editor, inside),
            Command::Rename => self.begin_rename(editor),
            Command::Copy => {
                self.copy_nodes(editor);
            }
            Command::Cut => {
                if self.copy_nodes(editor) {
                    self.perform_action(editor, EditorAction::NodeDelete { ids: None });
                }
            }
            Command::Paste => self.paste_nodes(editor),
            Command::AddComponent => {
                if editor.state().primary().is_some() {
                    self.open_components();
                }
            }
            Command::CopyComponent(component) => self.copy_component(editor, &component),
            Command::PlayStates => {
                let states = editor.play_states();
                let Some(anchor) = self.part("button:State").filter(|_| !states.is_empty()) else {
                    return;
                };
                let name = |s: &PlayStates, state: &str| match states.len() {
                    1 => state.to_owned(),
                    _ => format!("{}::{state}", s.kind),
                };
                let mut items = Vec::new();
                for s in states {
                    for (i, state) in s.all.iter().enumerate() {
                        let only = s.now.len() == 1 && s.now[0] == *state;
                        let name = name(s, state);
                        let action = act_text(EditorAction::PlayState {
                            set: Some(name.clone()),
                            push: None,
                            leave: None,
                        });
                        let item = MenuItem::new(name, action).checked(only);
                        items.push(if i == 0 && !items.is_empty() {
                            item.separated()
                        } else {
                            item
                        });
                    }
                }
                // On top of the one below, as a pause is.
                let mut first = true;
                for s in states {
                    for state in s.all.iter().filter(|a| s.now.first() != Some(a)) {
                        let there = s.now.contains(state);
                        let name = name(s, state);
                        let action = act_text(EditorAction::PlayState {
                            set: None,
                            push: (!there).then(|| name.clone()),
                            leave: there.then(|| name.clone()),
                        });
                        let item = MenuItem::new(format!("On top: {name}"), action).checked(there);
                        items.push(if std::mem::take(&mut first) {
                            item.separated()
                        } else {
                            item
                        });
                    }
                }
                self.open_menu_near(items, anchor);
            }
            Command::AddComponentNamed(component) => self.add_component(editor, &component),
            Command::RemoveComponent(component) => {
                let has = |id: &String| {
                    let node = editor.scene().node(id);
                    node.is_some_and(|n| n.components.contains_key(&component))
                };
                let ids = editor.state().selection.iter().filter(|id| has(id));
                let each = ids.map(|id| EditCommand::RemoveComponent {
                    id: id.clone(),
                    component: component.clone(),
                });
                self.perform_edits(editor, each.collect());
            }
            Command::Instance => {
                let Some(item) = self.asset_items.get(self.asset_index).cloned() else {
                    return;
                };
                if item.folder {
                    self.status = "choose a model, picture or scene to add".into();
                    self.generation += 1;
                    return;
                }
                if !self.placeable(&item) {
                    return;
                }
                let parent = editor.state().primary().map(str::to_owned);
                // Where the person looks, if it goes under no node.
                let at = Self::looked_at(editor).filter(|_| parent.is_none());
                self.perform_action(
                    editor,
                    EditorAction::AssetInstance {
                        path: item.path,
                        id: None,
                        parent,
                        at,
                    },
                );
            }
            Command::RefreshAssets => {
                self.assets_dirty = true;
                self.generation += 1;
            }
            Command::RenameAsset => {
                let Some(item) = self.asset_items.get(self.asset_index).cloned() else {
                    return;
                };
                let text = self.text_of(self.parts.rename).trim().to_owned();
                if let Some(input) = self.parts.rename {
                    self.ui.set_edited(input, false);
                }
                if text.is_empty() {
                    self.status = "type the new name first".into();
                    self.generation += 1;
                    return;
                }
                // A bare name stays in the same folder.
                let to = match (text.contains('/'), item.path.rsplit_once('/')) {
                    (false, Some((dir, _))) => format!("{dir}/{text}"),
                    _ => text,
                };
                self.perform_action(
                    editor,
                    EditorAction::AssetRename {
                        from: item.path,
                        to,
                    },
                );
            }
            Command::AssetReferences => {
                let Some(item) = self.asset_items.get(self.asset_index).cloned() else {
                    return;
                };
                let path = item.path.clone();
                self.perform_action(editor, EditorAction::AssetReferences { path });
                if let Some((_, Ok(uses))) = self.out.performed.last() {
                    let open = uses["open"].as_array().map_or(0, Vec::len);
                    let files = uses["files"].as_array().map_or(0, Vec::len);
                    self.status = format!(
                        "{}: {open} in this scene, used by {files} other scene files",
                        item.path
                    );
                    self.generation += 1;
                }
            }
            Command::AssetsUp => {
                let folder = editor.state().asset_folder.clone();
                let up = folder.rsplit_once('/').map_or("", |(a, _)| a).to_owned();
                self.perform_action(editor, EditorAction::AssetsFolder { path: up });
            }
        }
    }

    /// Opens a popup menu under `anchor`, or above it when there is no room
    /// below.
    fn open_menu_near(&mut self, items: Vec<MenuItem>, anchor: Rect) {
        let anchor = Rect::new(anchor.x, anchor.y - 2.0, anchor.width, anchor.height + 4.0);
        self.context = Some(ContextMenu::beside(items, anchor));
        self.popup_in = self.current_float;
        self.generation += 1;
    }

    /// Where a popup menu item is on screen (for tests and agents that drive
    /// the window by pointer).
    pub fn menu_item_point(&self, label: &str) -> Option<Vec2> {
        let items = &self.context.as_ref()?.items;
        let index = items.iter().position(|item| item.label == label)?;
        let item = ActionId::new(quasar_ui::menu::MENU_ACTION_BASE | index as u64);
        let is_item = |id| match self.ui.node(id).map(|node| &node.widget) {
            Some(Widget::Button { action, .. }) => *action == Some(item),
            _ => false,
        };
        let entry = self.ui.layout_entries().iter().find(|e| is_item(e.id))?;
        Some(Vec2::new(
            entry.rect.x + 35.0,
            entry.rect.y + entry.rect.height / 2.0,
        ))
    }

    /// Opens the menu of an asset, or that of the open folder.
    fn open_asset_menu(&mut self, editor: &Editor, index: Option<usize>, at: Vec2) {
        let ask = |request: ActionRequest| {
            let request = serde_json::to_string(&request).expect("requests serialize");
            format!("ui:ask:{request}")
        };
        let mut items = Vec::new();
        if let Some(item) = index.and_then(|i| self.asset_items.get(i)) {
            let path = &item.path;
            if item.folder {
                let path = path.clone();
                let open = act_text(EditorAction::AssetsFolder { path });
                items.push(MenuItem::new("Open", open));
            } else if item.scene {
                let file = editor.assets_root().join(path).display().to_string();
                let open = act_text(EditorAction::SceneOpen {
                    path: file,
                    discard: false,
                });
                items.push(MenuItem::new("Open scene", open));
            }
            if editor.documents().kind_of(path).is_some() {
                let open = ActionRequest::new("doc.open", json!({ "path": path }));
                let open = serde_json::to_string(&open).expect("requests serialize");
                items.push(MenuItem::new("Edit", open));
            }
            if crate::assets::is_sound(path)
                && editor.actions().iter().any(|a| a.name == "sound.play")
            {
                let play = ActionRequest::new("sound.play", json!({ "path": path }));
                let play = serde_json::to_string(&play).expect("requests serialize");
                items.push(MenuItem::new("Listen", play));
            }
            if Placeable::of(path).is_some() {
                items.push(MenuItem::new("Add to scene", "ui:instance"));
            }
            #[cfg(feature = "tools")]
            if crate::assets::is_picture(path) {
                let file = editor.assets_root().join(path);
                let unit = editor.pictures().pixels_per_unit.map(|u| u.get());
                let [width, height] = crate::assets::guess_frame(&file, unit);
                let args = json!({"path": path, "width": width, "height": height});
                let cut = ask(ActionRequest::new("asset.sheet", args));
                items.push(MenuItem::new("Cut into frames…", cut));
            }
            let rename = ActionRequest::new("asset.rename", json!({"from": path, "to": path}));
            let rename = MenuItem::new("Rename or move…", ask(rename));
            items.push(if items.is_empty() {
                rename
            } else {
                rename.separated()
            });
            if !item.folder {
                items.push(MenuItem::new("Find uses", "ui:uses"));
                let path = path.clone();
                let delete = act_text(EditorAction::AssetDelete { path });
                items.push(MenuItem::new("Delete", delete));
            }
        }
        let folder = editor.state().asset_folder.trim_matches('/');
        let mut first = true;
        for (action, label, file) in NEW_ASSETS {
            if editor.actions().iter().any(|a| a.name == *action) {
                let path = match folder {
                    "" => (*file).to_owned(),
                    folder => format!("{folder}/{file}"),
                };
                let args = json!({"path": path, "node": null});
                let new = ask(ActionRequest::new(*action, args));
                let item = MenuItem::new(*label, new);
                items.push(if first { item.separated() } else { item });
                first = false;
            }
        }
        items.push(MenuItem::new("Refresh", "ui:refresh_assets"));
        self.context = Some(ContextMenu::new(items, at));
        self.generation += 1;
    }

    /// The middle of the 2D view.
    fn looked_at(editor: &Editor) -> Option<[f32; 3]> {
        let camera = &editor.state().camera;
        let flat = camera.mode == ViewMode::TwoD;
        flat.then(|| [camera.target[0], camera.target[1], 0.0])
    }

    /// Shows the frame of every moving picture that is due.
    fn play_films(&mut self) {
        let now = crate::plugin::preview_ms() as f64 / 1000.0;
        for film in &mut self.parts.films {
            let due = crate::plugin::film_frame(&film.frames, now);
            if due != film.shown {
                film.shown = due;
                let [x, y, w, h] = film.frames[due].0;
                let _ = (self.ui).set_image_source(film.node, Some(Rect::new(x, y, w, h)));
            }
        }
    }

    fn text_of(&self, id: Option<NodeId>) -> String {
        match id.and_then(|id| self.ui.node(id)).map(|n| &n.widget) {
            Some(Widget::TextInput { text, .. }) => text.clone(),
            _ => String::new(),
        }
    }

    /// A number that changes when what the panels show besides the edited
    /// scene does. The camera and the layout are not in it, nor is the tick
    /// of the running game: only what the panels show of the game.
    fn view_key(&self, editor: &Editor) -> u64 {
        use std::hash::{Hash, Hasher};
        let crate::EditorState {
            camera: _,
            layout: _,
            scene_path,
            selection,
            gizmo,
            play,
            filter,
            asset_folder,
            hidden,
            hide_ui,
            level,
            locked,
            document,
            tool,
            tools,
            theme,
            shortcuts,
        } = editor.state();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (scene_path, selection, filter, asset_folder, hidden, hide_ui).hash(&mut h);
        (level, locked, document, tool, theme, shortcuts).hash(&mut h);
        let mode = PlayState { tick: 0, ..*play };
        as_text(&(gizmo, mode, tools)).hash(&mut h);
        if play.mode != PlayMode::Stopped {
            for s in editor.play_states() {
                (&s.kind, &s.now, &s.all).hash(&mut h);
            }
        }
        if let Some(live) = editor.live_scene() {
            view::levels(live).hash(&mut h);
            let node = editor.state().primary().and_then(|id| live.node(id));
            node.map(|n| as_text(&n.components)).hash(&mut h);
            // Nobody knows what a plugin's panel shows of the game.
            let mut stacks = self.dock.frame().stacks.iter();
            if stacks.any(|s| {
                let panel = s.active.as_deref();
                panel.is_some_and(|p| editor.plugins().panel(p).is_some())
            }) {
                play.tick.hash(&mut h);
            }
        }
        h.finish()
    }

    fn ensure_built(&mut self, editor: &Editor, measure: &dyn TextMeasure) {
        let state = editor.state();
        let theme = if state.theme.is_empty() {
            "dark"
        } else {
            state.theme.as_str()
        };
        if self.theme.name != theme {
            self.theme = editor_theme_named(theme);
        }
        let key = (
            editor.session().revision(),
            self.view_key(editor),
            editor.log().len(),
            self.generation,
        );
        if self.built == Some(key) {
            self.play_films();
            return;
        }
        // Keep the tree's scroll position across rebuilds.
        self.tree_scroll = self.tree_scroll();
        // Every list keeps its scroll position across rebuilds (node IDs are
        // stable while the layout is).
        let list_scrolls: Vec<(NodeId, usize)> = self
            .ui
            .layout_entries()
            .iter()
            .filter_map(|e| Some((e.id, self.ui.list_scroll(e.id)?)))
            .filter(|(_, scroll)| *scroll > 0)
            .collect();
        let console_follow = self
            .parts
            .console_list
            .is_none_or(|id| self.ui.list_at_end(id));
        let rename = self.rename_rect();
        if rename.is_none() && self.parts.rename_node.is_some() {
            self.renaming = None;
        }
        let old_parts = std::mem::take(&mut self.parts);
        let in_popup = old_parts.add_input.or(old_parts.rename_node).is_some();
        let old = self.build(editor, measure, rename);
        self.built = Some(key);
        let scrolled = self.ui.carry_scroll(&old);
        self.ui.layout(self.rect, self.scale, Edges::ZERO, measure);
        if scrolled {
            // What is in a panel may be less than before.
            self.ui.layout(self.rect, self.scale, Edges::ZERO, measure);
        }
        // The person's click, drag or half-typed text goes on in the new
        // panels: they are rebuilt often, also while the game plays.
        for (name, node) in &self.parts.named {
            let name = match name.as_str() {
                "input:name" => format!("{name}:{}", editor.state().primary().unwrap_or("")),
                _ => name.clone(),
            };
            if self.ui.key(*node).is_none() && self.ui.node_with_key(&name).is_none() {
                let _ = self.ui.set_key(*node, Some(name));
            }
        }
        self.ui.carry_from(&old);
        self.code.place_focus(&mut self.ui);
        for grid in &mut self.parts.grids {
            for old in &old_parts.grids {
                grid.carry_from(old);
            }
        }
        for (id, scroll) in list_scrolls {
            let _ = self.ui.set_list_scroll(id, scroll);
        }
        if let (Some(tree), Some(row)) = (self.parts.tree, self.parts.show_row) {
            let _ = self.ui.scroll_list_to(tree, row);
        }
        if console_follow && let Some(id) = self.parts.console_list {
            let _ = self.ui.set_list_scroll(id, usize::MAX);
        }
        let focused = self.ui.focused();
        if self.ask.is_some() {
            let answers = |name: &str| name.starts_with("button:unsaved");
            let mut buttons = self.parts.named.iter().filter(|(n, _)| answers(n));
            if !buttons.clone().any(|(_, id)| focused == Some(*id)) {
                let save = buttons.next_back().map(|(_, id)| *id);
                self.ui.focus(save);
            }
        } else if let Some(input) = self
            .parts
            .palette_input
            .or(self.parts.add_input)
            .or(self.parts.rename_node)
        {
            if focused != Some(input) {
                self.ui.focus(Some(input));
            }
        } else if self
            .parts
            .form_inputs
            .iter()
            .any(|(id, _)| focused == Some(*id))
        {
        } else if let Some((input, _)) = self
            .parts
            .form_inputs
            .iter()
            .find(|(_, i)| *i == self.form_focus)
            .or(self.parts.form_inputs.first())
        {
            self.ui.focus(Some(*input));
        } else if in_popup {
            // The arrow keys and F2 go on working on the tree.
            self.ui.focus(self.parts.tree);
        }
    }

    /// Builds the panels into a new [`Ui`] and returns the old one.
    /// `rename`: where the field for a node's new name goes.
    fn build(&mut self, editor: &Editor, measure: &dyn TextMeasure, rename: Option<Rect>) -> Ui {
        let old = std::mem::replace(&mut self.ui, Ui::new(self.theme.clone()));
        if let Some(shared) = &self.code.clipboard {
            self.ui
                .set_clipboard(crate::code_panel::ui_clipboard(shared));
        }
        let mut parts = Parts::default();
        self.code.begin_build();
        let ui = &mut self.ui;
        let rect = self.rect;
        let row = self.theme.row_height;
        let root = ui.add_root(
            Widget::Panel {
                layout: PanelLayout::Absolute,
                padding: Edges::ZERO,
                clip: true,
                scrollable: false,
            },
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        let place = |r: Rect| LayoutItem {
            width: Length::Fixed(r.width.max(0.0)),
            height: Length::Fixed(r.height.max(0.0)),
            offset: Vec2::new(r.x - rect.x, r.y - rect.y),
            ..LayoutItem::auto()
        };
        let mut cmd = |parts: &mut Parts, c: Command| {
            parts.commands.push(c);
            ActionId::new(COMMAND_BASE | (parts.commands.len() as u64 - 1))
        };
        let floating = self.current_float.is_some();
        if !floating {
            // Menu bar.
            let menu_row = Rect::new(rect.x, rect.y, rect.width, MENU_HEIGHT);
            let bar = add(
                ui,
                root,
                hstack(2.0, Edges::new(4.0, 0.0, 4.0, 0.0)),
                place(menu_row),
            );
            let state = editor.state();
            let play = state.play.mode;
            let mut all_panels: Vec<String> = PANELS.iter().map(|p| (*p).to_owned()).collect();
            for p in &editor.plugins().panels {
                if !all_panels.contains(&p.title) {
                    all_panels.push(p.title.clone());
                }
            }
            let panel_items: Vec<(String, bool)> = all_panels
                .into_iter()
                .map(|p| {
                    let open = self.dock.is_open(&p);
                    (p, open)
                })
                .collect();
            let scene = editor.live_scene().unwrap_or(editor.scene());
            let mut levels: Vec<(String, String, bool)> = Vec::new();
            for (id, name) in view::levels(scene) {
                if levels.is_empty() {
                    levels.push((String::new(), "main".into(), state.level.is_none()));
                }
                let shown = state.level.as_deref() == Some(id);
                levels.push((id.to_owned(), name.to_owned(), shown));
            }
            self.menubar.menus = menus(
                state.camera.mode,
                !state.hide_ui,
                &levels,
                &panel_items,
                self.dock.maximized().is_some(),
                !self.dock.floating().is_empty(),
            );
            let _ = self.menubar.build(
                ui,
                bar,
                MENU_HEIGHT,
                measure,
                Some(&|n: NodeId| {
                    old.layout_entries()
                        .iter()
                        .find(|e| e.id == n)
                        .map(|e| e.rect)
                }),
            );
            for (menu, node) in self.menubar.menus.iter().zip(self.menubar.title_nodes()) {
                parts.named.push((format!("menu:{}", menu.title), *node));
            }
            // Toolbar: segmented groups on the left, play controls in the middle.
            let tool_row = Rect::new(rect.x, rect.y + MENU_HEIGHT, rect.width, TOOLBAR_HEIGHT);
            let tools = add(
                ui,
                root,
                hstack(10.0, Edges::new(6.0, 4.0, 6.0, 4.0)),
                place(tool_row),
            );
            let theme = self.theme.clone();
            let _ = ui.set_style(tools, Some(NodeStyle::filled(theme.background)));
            // How wide the groups before the play controls are.
            let left = std::cell::Cell::new(0.0);
            let group = |ui: &mut Ui| {
                let g = add(
                    ui,
                    tools,
                    hstack(2.0, Edges::all(2.0)),
                    LayoutItem::size(Length::Auto, Length::Fill),
                );
                left.set(left.get() + 12.0);
                let _ = ui.set_style(g, Some(NodeStyle::filled(theme.panel).with_radius(5.0)));
                g
            };
            let font = theme.font_size;
            // How wide a button is.
            let wide = |text: &str| text.chars().count() as f32 * font * 0.62 + 18.0;
            let toggle = |ui: &mut Ui,
                          parts: &mut Parts,
                          group: NodeId,
                          label: &str,
                          text: &str,
                          on: bool,
                          command: Command| {
                let action = cmd(parts, command);
                let width = wide(text);
                left.set(left.get() + width + 2.0);
                let node = add(
                    ui,
                    group,
                    button(text, action),
                    LayoutItem::size(Length::Fixed(width), Length::Fill),
                );
                let _ = ui.set_style(node, Some(NodeStyle::transparent().with_radius(4.0)));
                let _ = ui.set_colors(
                    node,
                    Some(WidgetColors {
                        background: Some(if on {
                            theme.button_active
                        } else {
                            Color::TRANSPARENT
                        }),
                        text: Some(if on {
                            theme.text
                        } else {
                            theme.dim_text.lerp(theme.text, 0.5)
                        }),
                        ..WidgetColors::default()
                    }),
                );
                parts.named.push((format!("button:{label}"), node));
            };
            let g = state.gizmo;
            let gizmo = group(ui);
            for (label, mode) in [
                ("Move", GizmoMode::Move),
                ("Rotate", GizmoMode::Rotate),
                ("Scale", GizmoMode::Scale),
            ] {
                toggle(
                    ui,
                    &mut parts,
                    gizmo,
                    label,
                    label,
                    g.mode == mode,
                    act(gizmo_mode(mode)),
                );
            }
            let space = group(ui);
            for (label, sp) in [("World", GizmoSpace::World), ("Local", GizmoSpace::Local)] {
                let a = EditorAction::GizmoSet {
                    mode: None,
                    space: Some(sp),
                    snap: None,
                };
                toggle(ui, &mut parts, space, label, label, g.space == sp, act(a));
            }
            let snap = EditorAction::GizmoSet {
                mode: None,
                space: None,
                snap: Some(!g.snap),
            };
            toggle(ui, &mut parts, space, "Snap", "Snap", g.snap, act(snap));
            let views = group(ui);
            for (label, mode) in [("2D", ViewMode::TwoD), ("3D", ViewMode::ThreeD)] {
                toggle(
                    ui,
                    &mut parts,
                    views,
                    label,
                    label,
                    state.camera.mode == mode,
                    act(EditorAction::ViewMode { mode }),
                );
            }
            let plugin_tools = &editor.plugins().tools;
            if !plugin_tools.is_empty() {
                let tg = group(ui);
                toggle(
                    ui,
                    &mut parts,
                    tg,
                    "Select",
                    "Select",
                    state.tool.is_none(),
                    act(EditorAction::ToolSelect { tool: None }),
                );
                for tool in plugin_tools {
                    toggle(
                        ui,
                        &mut parts,
                        tg,
                        &tool.label,
                        &tool.label,
                        state.tool.as_deref() == Some(tool.id.as_str()),
                        act(EditorAction::ToolSelect {
                            tool: Some(tool.id.clone()),
                        }),
                    );
                }
            }
            // The play controls stay in the middle of the window, or as near as
            // there is room, also when more appears beside them.
            let mut play_labels = ["▶  Play", "❚❚  Pause", "▸❚  Step", "■  Stop"];
            let room = |labels: [&str; 4]| labels.map(wide).iter().sum::<f32>() + 10.0;
            // Pictures alone where the window is too narrow for the words.
            if left.get() + room(play_labels) + wide("Commands") + 60.0 > rect.width {
                play_labels = ["▶", "❚❚", "▸❚", "■"];
            }
            let controls = room(play_labels);
            let views_and_commands = wide("Game view") + wide("Scene view") + 140.0;
            let middle = (rect.width - controls) * 0.5;
            let latest = rect.width - controls - views_and_commands;
            let gap = middle.min(latest) - 16.0 - left.get();
            if gap > 0.0 {
                add(
                    ui,
                    tools,
                    Widget::Spacer,
                    LayoutItem::size(Length::Fixed(gap), Length::Fixed(row)),
                );
            }
            let playing = group(ui);
            toggle(
                ui,
                &mut parts,
                playing,
                "Play",
                play_labels[0],
                play == PlayMode::Playing,
                act(EditorAction::Play { process: false }),
            );
            toggle(
                ui,
                &mut parts,
                playing,
                "Pause",
                play_labels[1],
                play == PlayMode::Paused,
                act(EditorAction::Pause {}),
            );
            toggle(
                ui,
                &mut parts,
                playing,
                "Step",
                play_labels[2],
                false,
                act(EditorAction::Step { ticks: 1 }),
            );
            toggle(
                ui,
                &mut parts,
                playing,
                "Stop",
                play_labels[3],
                false,
                act(EditorAction::Stop { keep: false }),
            );
            if play == PlayMode::Stopped {
                for (name, node) in &parts.named {
                    if matches!(name.as_str(), "button:Pause" | "button:Stop") {
                        let _ = ui.set_enabled(*node, false);
                    }
                }
            }
            let states = editor.play_states();
            if !states.is_empty() {
                let now: Vec<String> = states.iter().map(|s| s.now.join(" + ")).collect();
                let text = format!("State: {}  ▾", now.join(", "));
                let held = group(ui);
                let open = cmd(&mut parts, Command::PlayStates);
                let width = measure.measure_style(&text, TextStyle::Body, font).x + 24.0;
                let node = add(
                    ui,
                    held,
                    button(&text, open),
                    LayoutItem::size(Length::Fixed(width), Length::Fill),
                );
                let _ = ui.set_style(node, Some(NodeStyle::transparent().with_radius(4.0)));
                parts.named.push(("button:State".into(), node));
            }
            if play != PlayMode::Stopped && !state.play.process {
                let shown = group(ui);
                for (label, view) in [
                    ("Game view", PlayView::Game),
                    ("Scene view", PlayView::Scene),
                ] {
                    toggle(
                        ui,
                        &mut parts,
                        shown,
                        label,
                        label,
                        state.play.view == view,
                        act(EditorAction::PlayView { view }),
                    );
                }
            }
            add(
                ui,
                tools,
                Widget::Spacer,
                LayoutItem::size(Length::Fill, Length::Fixed(row)),
            );
            // The command palette, for everything else.
            let commands = group(ui);
            let palette = cmd(&mut parts, Command::Palette);
            // Without its keys where the window is too narrow for them.
            let text = if rect.width < 1250.0 {
                "Commands"
            } else {
                "Commands  Ctrl+Shift+P"
            };
            let node = add(
                ui,
                commands,
                button(text, palette),
                LayoutItem::size(
                    Length::Fixed(text.chars().count() as f32 * font * 0.62 + 18.0),
                    Length::Fill,
                ),
            );
            let _ = ui.set_style(node, Some(NodeStyle::transparent().with_radius(4.0)));
            let _ = ui.set_colors(
                node,
                Some(WidgetColors {
                    background: Some(Color::TRANSPARENT),
                    text: Some(theme.dim_text),
                    ..WidgetColors::default()
                }),
            );
            parts.named.push(("button:Commands".into(), node));
        }
        // Dock.
        let dock_rect = if floating {
            rect
        } else {
            Rect::new(
                rect.x,
                rect.y + MENU_HEIGHT + TOOLBAR_HEIGHT,
                rect.width,
                (rect.height - MENU_HEIGHT - TOOLBAR_HEIGHT - STATUS_HEIGHT).max(0.0),
            )
        };
        let font = self.theme.font_size;
        let tab_width = |title: &str| measure.measure_style(title, TextStyle::Body, font).x;
        let origin = Vec2::new(rect.x, rect.y);
        let shown = self.dock.build(ui, root, origin, dock_rect, &tab_width);
        for (name, node) in self.dock.part_nodes() {
            parts.named.push((name, node));
        }
        for (panel, content_rect) in shown {
            let pad = if matches!(panel.as_str(), VIEWPORT | CODE | TERMINAL) {
                Edges::ZERO
            } else {
                Edges::all(6.0)
            };
            let content = add(ui, root, vstack(4.0, pad), place(content_rect));
            if panel == CODE || panel == TERMINAL {
                self.code.build(
                    ui,
                    content,
                    &panel,
                    editor,
                    &mut |r| cmd(&mut parts, Command::Act(r)),
                    row,
                );
                continue;
            }
            build_panel(
                ui,
                content,
                &panel,
                editor,
                &mut parts,
                &mut cmd,
                PanelState {
                    tree: &mut self.tree,
                    tree_rows: &mut self.tree_rows,
                    tree_scroll: self.tree_scroll,
                    revealed: &mut self.revealed,
                    folded: &self.folded,
                    link_scale: self.link_scale,
                    asset_index: &mut self.asset_index,
                    asset_items: &mut self.asset_items,
                    asset_folder: &mut self.asset_folder,
                    browser: &mut self.browser,
                    assets_dirty: &mut self.assets_dirty,
                    thumbs: &mut self.thumbs,
                    width: content_rect.width,
                    row,
                },
            );
        }
        self.dock.finish(ui, root, origin);
        // The row may be folded away or filtered out by now.
        let row_shown =
            |id: &String| parts.tree.is_some() && self.tree_rows.iter().any(|r| r.id == *id);
        if rename.is_some() && !self.renaming.as_ref().is_some_and(row_shown) {
            self.renaming = None;
        }
        if let (Some(id), Some(at)) = (&self.renaming, rename) {
            // Typing replaces the old name.
            let mut field = text_input(id, "a new name");
            if let Widget::TextInput { anchor, .. } = &mut field {
                *anchor = 0;
            }
            let input = ui.add_root(
                field,
                LayoutItem {
                    width: Length::Fixed(at.width / self.scale),
                    height: Length::Fixed(at.height / self.scale),
                    offset: Vec2::new(at.x / self.scale, at.y / self.scale),
                    ..LayoutItem::auto()
                },
                Layer::Overlay,
                false,
            );
            parts.rename_node = Some(input);
            parts.named.push(("input:node_id".into(), input));
        }
        for (name, node) in self.dock.part_nodes() {
            if name.starts_with("splitter:") {
                parts.named.push((name, node));
            }
        }
        if !floating {
            // Status bar.
            let status_row = Rect::new(
                rect.x,
                rect.y + rect.height - STATUS_HEIGHT,
                rect.width,
                STATUS_HEIGHT,
            );
            let status_bar = add(
                ui,
                root,
                hstack(0.0, Edges::new(8.0, 0.0, 8.0, 0.0)),
                place(status_row),
            );
            let _ = ui.set_style(
                status_bar,
                Some(NodeStyle::filled(
                    self.theme.background.lerp(Color::BLACK, 0.18),
                )),
            );
            parts.status = Some(add(
                ui,
                status_bar,
                label(&self.status, TextStyle::Small),
                LayoutItem::fill(),
            ));
            if let Some(text) = &self.palette {
                self.palette_items = palette_matches(&editor.actions(), text);
                let shown = self.palette_items.len().min(14);
                let width = (rect.width * 0.5).clamp(320.0, 720.0);
                let height = row * (shown as f32 + 2.0) + 16.0;
                let pal = ui.add_root(
                    vstack(4.0, Edges::all(6.0)),
                    LayoutItem {
                        width: Length::Fixed(width),
                        height: Length::Fixed(height),
                        offset: Vec2::new((rect.width - width) / 2.0, MENU_HEIGHT + 8.0),
                        ..LayoutItem::auto()
                    },
                    Layer::Overlay,
                    false,
                );
                let theme = ui.theme().clone();
                let _ = ui.set_style(
                    pal,
                    Some(NodeStyle {
                        background: Some(theme.panel_alt),
                        border: Some(quasar_ui::Border {
                            width: 1.0,
                            color: theme.accent,
                        }),
                        radius: 4.0,
                        ..NodeStyle::default()
                    }),
                );
                let input = add(
                    ui,
                    pal,
                    text_input(text, "type an action, or name key=value ..."),
                    LayoutItem::size(Length::Fill, Length::Fixed(row)),
                );
                let items: Vec<UiText> = self.palette_items[..shown]
                    .iter()
                    .map(|a| UiText::literal(format!("{}  —  {}", a.name, a.description)))
                    .collect();
                let list = add(
                    ui,
                    pal,
                    Widget::List {
                        items,
                        selected: 0,
                        scroll: 0,
                        action: None,
                    },
                    LayoutItem::fill(),
                );
                parts.palette_input = Some(input);
                parts.palette_list = Some(list);
                parts.named.push(("input:palette".into(), input));
                parts.named.push(("palette".into(), list));
            }
            if let Some(form) = &self.form {
                build_form(ui, form, rect, row, &mut parts, &mut cmd);
            } else if let Some(help) = &self.help {
                let close = cmd(&mut parts, Command::Help(None));
                build_help(ui, help, editor, rect, row, close);
            } else if let Some(ask) = &self.ask {
                build_unsaved(ui, ask, rect, row, &mut parts, &mut cmd);
            } else if let Some(conflict) = copies::Conflict::of(editor).filter(|_| self.resolving) {
                copies::build_conflict(ui, conflict, rect, row, &mut parts, &mut cmd);
            } else if let Some(copy) = copies::waiting(editor) {
                copies::build_recovery(ui, editor, copy, rect, row, &mut parts, &mut cmd);
            }
        }
        if self.popup_in == self.current_float {
            if let Some(context) = &self.context {
                let _ = context.build(ui, row, rect, measure);
            }
            if let Some(adding) = &self.adding {
                let (panel, input, list) = add::build(ui, editor, adding, rect, row);
                parts.popup = Some(panel);
                parts.add_input = Some(input);
                parts.add_list = Some(list);
                parts.named.push(("input:add".into(), input));
                parts.named.push(("add".into(), list));
            }
            if let Some(picking) = &mut self.picking {
                parts.popup = inspector::build_picker(ui, &parts.grids, picking, rect, row);
                if let Some(panel) = parts.popup {
                    parts.named.push(("picker".into(), panel));
                } else {
                    self.picking = None;
                }
            }
        }
        self.parts = parts;
        old
    }
}

/// The box of a dialog in the upper middle of the window, over a dim
/// backdrop that takes the clicks behind it.
fn dialog(ui: &mut Ui, rect: Rect, width: f32, height: f32) -> NodeId {
    let backdrop = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        },
        LayoutItem::fill(),
        Layer::Overlay,
        true,
    );
    ui.set_modal(Some(backdrop));
    let _ = ui.set_style(
        backdrop,
        Some(NodeStyle::filled(quasar_ui::Color::rgba(0, 0, 0, 110))),
    );
    let dialog = add(
        ui,
        backdrop,
        vstack(6.0, Edges::all(12.0)),
        LayoutItem {
            width: Length::Fixed(width),
            height: Length::Fixed(height),
            offset: Vec2::new(
                (rect.width - width) / 2.0,
                (rect.height * 0.22).max(MENU_HEIGHT + 8.0),
            ),
            ..LayoutItem::auto()
        },
    );
    let theme = ui.theme().clone();
    let _ = ui.set_style(
        dialog,
        Some(NodeStyle {
            background: Some(theme.panel_alt),
            border: Some(quasar_ui::Border {
                width: 1.0,
                color: theme.accent,
            }),
            radius: 6.0,
            ..NodeStyle::default()
        }),
    );
    dialog
}

/// The dialog for an action's arguments: a field per argument, the error,
/// Cancel and the action's button.
fn build_form(
    ui: &mut Ui,
    form: &crate::form::Form,
    rect: Rect,
    row: f32,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
) {
    use crate::form::FormKind;
    let width = (rect.width * 0.4).clamp(420.0, 620.0);
    let extra = usize::from(form.error.is_some()) + 2 * usize::from(!form.description.is_empty());
    let height =
        row * (form.fields.len() + extra + 2) as f32 + 6.0 * (form.fields.len() + 4) as f32 + 24.0;
    let dialog = dialog(ui, rect, width, height);
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    add(ui, dialog, label(&form.title, TextStyle::Heading), line);
    if !form.description.is_empty() {
        add(
            ui,
            dialog,
            Widget::wrapped_label(UiText::literal(&form.description), TextStyle::Small, None),
            LayoutItem::size(Length::Fill, Length::Fixed(row * 2.0)),
        );
    }
    let label_width = 124.0;
    for (i, field) in form.fields.iter().enumerate() {
        let r = add(ui, dialog, hstack(6.0, Edges::ZERO), line);
        let name = if field.required {
            format!("{} *", field.label)
        } else {
            field.label.clone()
        };
        add(
            ui,
            r,
            label(&name, TextStyle::Small),
            fixed(label_width, row).with_align(quasar_ui::Align::Center),
        );
        let input = match &field.kind {
            FormKind::Choice(options) => add(
                ui,
                r,
                Widget::Select {
                    label: UiText::literal(""),
                    options: options.iter().map(UiText::literal).collect(),
                    selected: field.choice.min(options.len().saturating_sub(1)),
                    action: None,
                },
                LayoutItem::fill(),
            ),
            FormKind::Bool => add(
                ui,
                r,
                Widget::Checkbox {
                    label: UiText::literal(""),
                    checked: field.choice == 1,
                    action: None,
                },
                LayoutItem::fill(),
            ),
            _ => add(
                ui,
                r,
                text_input(&field.text, &field.hint),
                LayoutItem::fill(),
            ),
        };
        if !field.hint.is_empty() {
            let _ = ui.set_tooltip(input, Some(quasar_ui::Tooltip::text(field.hint.clone())));
        }
        parts.form_inputs.push((input, i));
        parts.named.push((format!("form:{}", field.key), input));
    }
    if let Some(error) = &form.error {
        let e = add(ui, dialog, label(error, TextStyle::Small), line);
        let _ = ui.set_text_color(e, Some(quasar_ui::Color::rgb(240, 110, 100)));
    }
    let buttons = add(ui, dialog, hstack(8.0, Edges::ZERO), line);
    add(ui, buttons, Widget::Spacer, LayoutItem::fill());
    let a = cmd(parts, Command::FormCancel);
    let b = add(ui, buttons, button("Cancel", a), fixed(96.0, row));
    parts.named.push(("button:form cancel".into(), b));
    let a = cmd(parts, Command::FormSubmit);
    let b = add(ui, buttons, button(&form.button, a), fixed(150.0, row));
    accent_button(ui, b);
    parts.named.push(("button:form submit".into(), b));
}

/// The dialog of a Help menu entry.
fn build_help(ui: &mut Ui, help: &Help, editor: &Editor, rect: Rect, row: f32, close: ActionId) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let (title, rows): (&str, Vec<(String, String)>) = match help {
        Help::Shortcuts => {
            let own = editor.state().shortcuts.iter();
            let built_in = SHORTCUTS.iter().map(|(what, keys)| (*what, *keys));
            let own = own.map(|(chord, line)| (line.as_str(), chord.as_str()));
            let all = built_in.chain(own);
            (
                "Keyboard shortcuts",
                all.map(|(a, b)| (a.to_owned(), b.to_owned())).collect(),
            )
        }
        Help::Told(title, lines) => {
            let height = row * (2 + 3 * lines.len()) as f32 + 24.0 + 6.0 * lines.len() as f32;
            let dialog = dialog(ui, rect, 620.0, height);
            add(ui, dialog, label(title, TextStyle::Heading), line);
            for text in lines {
                let text = Widget::wrapped_label(UiText::literal(text), TextStyle::Body, None);
                let item = LayoutItem::size(Length::Fill, Length::Fixed(row * 3.0));
                add(ui, dialog, text, item);
            }
            help_close(ui, dialog, close, row);
            return;
        }
        Help::About => {
            let project = editor.project_root().map(|r| r.display().to_string());
            (
                "About Quasar",
                vec![
                    ("Quasar".into(), env!("CARGO_PKG_VERSION").into()),
                    (
                        "Project".into(),
                        project.unwrap_or_else(|| "none".to_owned()),
                    ),
                    ("Guide".into(), GUIDE.into()),
                ],
            )
        }
    };
    let height = row * (rows.len() + 2) as f32 + 6.0 * (rows.len() + 2) as f32 + 24.0;
    let dialog = dialog(ui, rect, 560.0, height);
    add(ui, dialog, label(title, TextStyle::Heading), line);
    for (what, keys) in &rows {
        let r = add(ui, dialog, hstack(6.0, Edges::ZERO), line);
        let left = fixed(250.0, row).with_align(quasar_ui::Align::Center);
        add(ui, r, label(what, TextStyle::Body), left);
        let right = LayoutItem::size(Length::Fill, Length::Fixed(row));
        let right = right.with_align(quasar_ui::Align::Center);
        add(ui, r, label(keys, TextStyle::Dim), right);
    }
    help_close(ui, dialog, close, row);
}

fn help_close(ui: &mut Ui, dialog: NodeId, close: ActionId, row: f32) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let buttons = add(ui, dialog, hstack(8.0, Edges::ZERO), line);
    add(ui, buttons, Widget::Spacer, LayoutItem::fill());
    let b = add(ui, buttons, button("Close", close), fixed(96.0, row));
    accent_button(ui, b);
}

/// Performs a request of the code panels, unless it loses unsaved work: that
/// is asked about first.
fn perform_or_ask(
    editor: &mut Editor,
    request: ActionRequest,
    done: &mut Vec<(ActionRequest, Result<Value, String>)>,
    leaving: &mut Vec<Leaving>,
) {
    let ask = Leaving::Perform(request.clone());
    if ask.loses(editor).is_empty() {
        let result = editor.perform(request.clone());
        done.push((request, result));
    } else {
        leaving.push(ask);
    }
}

/// The dialog that asks before unsaved work is lost ([`crate::unsaved`]).
fn build_unsaved(
    ui: &mut Ui,
    ask: &Ask,
    rect: Rect,
    row: f32,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
) {
    const SHOWN: usize = 6;
    let width = (rect.width * 0.4).clamp(420.0, 560.0);
    let more = ask.lost.len().saturating_sub(SHOWN);
    let lines = ask.lost.len().min(SHOWN) + usize::from(more > 0);
    let height = row * (lines + 3 + usize::from(ask.error.is_some())) as f32 + 60.0;
    let dialog = dialog(ui, rect, width, height);
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    add(
        ui,
        dialog,
        label(ask.leaving.question(), TextStyle::Heading),
        line,
    );
    add(
        ui,
        dialog,
        label("These have changes that are not saved:", TextStyle::Body),
        line,
    );
    for item in ask.lost.iter().take(SHOWN) {
        let text = format!("    {}", item.title());
        add(ui, dialog, label(&text, TextStyle::Body), line);
    }
    if more > 0 {
        let text = format!("    and {more} more");
        add(ui, dialog, label(&text, TextStyle::Dim), line);
    }
    if let Some(error) = &ask.error {
        let e = add(ui, dialog, label(error, TextStyle::Small), line);
        let _ = ui.set_text_color(e, Some(quasar_ui::Color::rgb(240, 110, 100)));
    }
    let buttons = add(ui, dialog, hstack(8.0, Edges::ZERO), line);
    let a = cmd(parts, Command::Leave(Answer::Discard));
    let b = add(ui, buttons, button("Don't save", a), fixed(110.0, row));
    parts.named.push(("button:unsaved discard".into(), b));
    add(ui, buttons, Widget::Spacer, LayoutItem::fill());
    let a = cmd(parts, Command::Leave(Answer::Cancel));
    let b = add(ui, buttons, button("Cancel", a), fixed(96.0, row));
    parts.named.push(("button:unsaved cancel".into(), b));
    let a = cmd(parts, Command::Leave(Answer::Save));
    let b = add(ui, buttons, button("Save", a), fixed(120.0, row));
    accent_button(ui, b);
    parts.named.push(("button:unsaved save".into(), b));
}

fn apply_camera(cam: &mut CameraState, action: &EditorAction) {
    match *action {
        EditorAction::CameraOrbit { yaw, pitch } => cam.orbit(yaw, pitch),
        EditorAction::CameraPan { right, up } => cam.pan(right, up),
        EditorAction::CameraZoom { factor } => cam.zoom(factor),
        _ => {}
    }
}

fn side(side: ViewSide) -> EditorAction {
    EditorAction::CameraSide { side }
}

fn gizmo_mode(mode: GizmoMode) -> EditorAction {
    EditorAction::GizmoSet {
        mode: Some(mode),
        space: None,
        snap: None,
    }
}

/// The gizmo's settings, with snapping the other way round while Ctrl is held.
fn snapping(editor: &Editor, held: quasar_ui::Modifiers) -> crate::GizmoState {
    let mut gizmo = editor.state().gizmo;
    gizmo.snap ^= held.control;
    gizmo
}

/// The pointer over an edge or a corner of a UI part.
fn edge_cursor(edges: crate::ui_view::UiEdges) -> CursorHint {
    match edges {
        [_, 0] => CursorHint::ResizeHorizontal,
        [0, _] => CursorHint::ResizeVertical,
        _ => CursorHint::Move,
    }
}

fn menus(
    view: ViewMode,
    ui: bool,
    levels: &[(String, String, bool)],
    panels: &[(String, bool)],
    maximized: bool,
    floating: bool,
) -> Vec<Menu> {
    let a = act_text;
    // The level that is shown, if there are several.
    let levels = levels.iter().enumerate().map(|(i, (id, name, shown))| {
        let action = a(EditorAction::ViewLevel { level: id.clone() });
        let item = MenuItem::new(format!("Level: {name}"), action).checked(*shown);
        if i == 0 { item.separated() } else { item }
    });
    let levels: Vec<MenuItem> = levels.collect();
    let mut window = vec![
        MenuItem::new("Maximize panel", "ui:maximize")
            .shortcut("Ctrl+M")
            .checked(maximized),
        MenuItem::new("Float panel in a window", "ui:float"),
    ];
    if floating {
        window.push(MenuItem::new("Dock floating panels", "ui:dock_all"));
    }
    window.push(MenuItem::new("Reset layout", "ui:reset_layout"));
    for (i, (panel, open)) in panels.iter().enumerate() {
        let item = MenuItem::new(panel.clone(), format!("ui:panel:{panel}")).checked(*open);
        window.push(if i == 0 { item.separated() } else { item });
    }
    vec![
        Menu::new(
            "File",
            vec![
                MenuItem::new(
                    "New scene",
                    a(EditorAction::SceneNew {
                        name: "untitled".into(),
                        path: None,
                        discard: false,
                        replace: false,
                    }),
                ),
                MenuItem::new("Open scene...", "ui:form:scene.open").shortcut("Ctrl+O"),
                MenuItem::new("Save", a(SAVE)).shortcut("Ctrl+S"),
                MenuItem::new("Save as...", "ui:form:scene.save"),
                MenuItem::new("Save everything", "editor.save"),
                MenuItem::new("Start the game with this scene", "project.main_scene").separated(),
                MenuItem::new("Build finished game", format!("ui:show:{CODE}:build.game")),
                MenuItem::new("Open the finished game's folder", "ui:finished"),
                MenuItem::new("Projects...", "ui:projects").separated(),
                MenuItem::new("Quit", "ui:quit").separated(),
            ],
        ),
        Menu::new(
            "Edit",
            vec![
                MenuItem::new("Undo", a(EditorAction::Undo {})).shortcut("Ctrl+Z"),
                MenuItem::new("Redo", a(EditorAction::Redo {})).shortcut("Ctrl+Shift+Z"),
                MenuItem::new("Add...", "ui:add")
                    .shortcut("Shift+A")
                    .icon("add")
                    .separated(),
                MenuItem::new("Add inside selection...", "ui:add:inside").shortcut("Ctrl+Shift+A"),
                MenuItem::new("Cut", "ui:cut")
                    .shortcut("Ctrl+X")
                    .icon("cut")
                    .separated(),
                MenuItem::new("Copy", "ui:copy")
                    .shortcut("Ctrl+C")
                    .icon("copy"),
                MenuItem::new("Paste", "ui:paste")
                    .shortcut("Ctrl+V")
                    .icon("paste"),
                MenuItem::new("Duplicate", a(EditorAction::NodeDuplicate { ids: None }))
                    .shortcut("Ctrl+D"),
                MenuItem::new("Rename", "ui:rename")
                    .shortcut("F2")
                    .icon("edit"),
                MenuItem::new("Delete", a(EditorAction::NodeDelete { ids: None }))
                    .shortcut("Del")
                    .icon("delete"),
                MenuItem::new(
                    "Save as prefab",
                    a(EditorAction::PrefabSave {
                        id: None,
                        path: None,
                        replace: false,
                    }),
                )
                .icon("package")
                .separated(),
                MenuItem::new(
                    "Open prefab",
                    a(EditorAction::PrefabOpen {
                        id: None,
                        path: None,
                    }),
                ),
                MenuItem::new("Unpack prefab", a(EditorAction::PrefabUnpack { ids: None })),
                MenuItem::new("Drop to floor", a(EditorAction::NodeDrop { ids: None }))
                    .shortcut("End")
                    .separated(),
                MenuItem::new(
                    "Move to the view's camera",
                    a(EditorAction::NodeToCamera { ids: None }),
                ),
                MenuItem::new("Select all", a(EditorAction::SelectAll {}))
                    .shortcut("Ctrl+A")
                    .separated(),
                MenuItem::new("Select none", a(EditorAction::SelectNone {})).shortcut("Esc"),
                MenuItem::new("Preferences...", "ui:form:preferences.set").separated(),
            ],
        ),
        Menu::new(
            "View",
            [
                vec![
                    MenuItem::new(
                        "2D",
                        a(EditorAction::ViewMode {
                            mode: ViewMode::TwoD,
                        }),
                    )
                    .checked(view == ViewMode::TwoD),
                    MenuItem::new(
                        "3D",
                        a(EditorAction::ViewMode {
                            mode: ViewMode::ThreeD,
                        }),
                    )
                    .checked(view == ViewMode::ThreeD),
                    MenuItem::new("Game UI", a(EditorAction::ViewUi { shown: !ui }))
                        .checked(ui)
                        .separated(),
                    MenuItem::new(
                        "Focus selection",
                        a(EditorAction::CameraFocus { ids: None }),
                    )
                    .shortcut("F")
                    .separated(),
                    MenuItem::new("From the front", a(side(ViewSide::Front)))
                        .shortcut("Num 1")
                        .separated(),
                    MenuItem::new("From the back", a(side(ViewSide::Back))).shortcut("Ctrl+Num 1"),
                    MenuItem::new("From the right", a(side(ViewSide::Right))).shortcut("Num 3"),
                    MenuItem::new("From the left", a(side(ViewSide::Left))).shortcut("Ctrl+Num 3"),
                    MenuItem::new("From above", a(side(ViewSide::Top))).shortcut("Num 7"),
                    MenuItem::new("From below", a(side(ViewSide::Bottom))).shortcut("Ctrl+Num 7"),
                    MenuItem::new(
                        "Look through selection",
                        a(EditorAction::CameraToNode { id: None }),
                    )
                    .separated(),
                    MenuItem::new("Command palette", "ui:palette")
                        .shortcut("Ctrl+Shift+P")
                        .separated(),
                    MenuItem::new("Dark theme", "preferences.set theme=dark").separated(),
                    MenuItem::new("Light theme", "preferences.set theme=light"),
                    MenuItem::new("Midnight theme", "preferences.set theme=midnight"),
                ],
                levels,
            ]
            .concat(),
        ),
        Menu::new(
            "Code",
            vec![
                MenuItem::new("Code editor", format!("ui:tab:{CODE}")),
                MenuItem::new("Terminal", format!("ui:tab:{TERMINAL}")),
                MenuItem::new("New terminal", format!("ui:show:{TERMINAL}:terminal.new")),
                MenuItem::new("Find file", format!("ui:show:{CODE}:code.panel side=files"))
                    .shortcut("Ctrl+P")
                    .separated(),
                MenuItem::new(
                    "Find in project",
                    format!("ui:show:{CODE}:code.panel side=search"),
                )
                .shortcut("Ctrl+Shift+F"),
                MenuItem::new(
                    "Problems",
                    format!("ui:show:{CODE}:code.panel side=problems"),
                ),
                MenuItem::new("Save all", "code.save all=true").separated(),
                MenuItem::new("Format file", "code.format"),
                MenuItem::new("Check (cargo check)", format!("ui:show:{CODE}:build.check")),
                MenuItem::new("Stop building", "build.stop"),
                MenuItem::new("New component...", "ui:form:code.component.new").separated(),
                MenuItem::new("New system...", "ui:form:code.system.new"),
                MenuItem::new("Add field...", "ui:form:code.field.add"),
                MenuItem::new("Rebuild and reopen editor", "editor.reload")
                    .shortcut("Ctrl+Shift+R")
                    .separated(),
            ],
        ),
        Menu::new(
            "Play",
            vec![
                MenuItem::new("Play", a(EditorAction::Play { process: false })).shortcut("F5"),
                MenuItem::new(
                    "Play as separate process",
                    a(EditorAction::Play { process: true }),
                ),
                MenuItem::new("Pause", a(EditorAction::Pause {})).shortcut("F6"),
                MenuItem::new("Step", a(EditorAction::Step { ticks: 1 })).shortcut("F7"),
                MenuItem::new("Stop", a(EditorAction::Stop { keep: false })).shortcut("F8"),
                MenuItem::new(
                    "Show the game's view",
                    a(EditorAction::PlayView {
                        view: PlayView::Game,
                    }),
                )
                .separated(),
                MenuItem::new(
                    "Show the scene view",
                    a(EditorAction::PlayView {
                        view: PlayView::Scene,
                    }),
                ),
            ],
        ),
        Menu::new("Window", window),
        Menu::new(
            "Help",
            vec![
                MenuItem::new("Guide", "ui:guide"),
                MenuItem::new("Keyboard shortcuts", "ui:shortcuts"),
                MenuItem::new("About Quasar", "ui:about").separated(),
            ],
        ),
    ]
}

struct PanelState<'a> {
    tree: &'a mut TreeState,
    tree_rows: &'a mut Vec<TreeRow>,
    tree_scroll: usize,
    revealed: &'a mut Vec<String>,
    folded: &'a std::collections::BTreeSet<String>,
    link_scale: Option<bool>,
    asset_index: &'a mut usize,
    asset_items: &'a mut Vec<AssetItem>,
    asset_folder: &'a mut Option<String>,
    browser: &'a mut Option<AssetBrowser>,
    assets_dirty: &'a mut bool,
    thumbs: &'a mut BTreeMap<String, u64>,
    width: f32,
    row: f32,
}

/// A column that fills `parent` and scrolls. It keeps its place while the UI
/// is rebuilt with the same `key`.
fn scroll_panel(ui: &mut Ui, parent: NodeId, key: &str) -> NodeId {
    let panel = Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap: 3.0,
        },
        // Beside the scroll bar.
        padding: Edges {
            right: 10.0,
            ..Edges::ZERO
        },
        clip: true,
        scrollable: true,
    };
    let panel = add(ui, parent, panel, LayoutItem::fill());
    let _ = ui.set_key(panel, Some(key.to_owned()));
    panel
}

fn build_panel(
    ui: &mut Ui,
    content: NodeId,
    panel: &str,
    editor: &Editor,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    s: PanelState<'_>,
) {
    let row = s.row;
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let state = editor.state();
    match panel {
        VIEWPORT => {
            parts.viewport = Some(add(
                ui,
                content,
                quasar_ui::viewport::viewport_widget(VIEWPORT_KIND, Vec2::new(64.0, 64.0)),
                LayoutItem::fill(),
            ));
        }
        SCENE => {
            if let Some(before) = editor.scene_before() {
                let name = before.file_name().unwrap_or_default().to_string_lossy();
                let name = name.split('.').next().unwrap_or_default();
                let a = cmd(parts, Command::Act(EditorAction::PrefabClose {}.into()));
                let text = format!("Back to {name}");
                let b = add(ui, content, button(&text, a), line);
                let _ = ui.set_icon(b, Some(quasar_ui::Icon::new("arrow-left").sized(14.0)));
                accent_button(ui, b);
                parts.named.push(("button:Back".into(), b));
            }
            parts.filter = Some(add(
                ui,
                content,
                text_input(&state.filter, "Filter nodes…"),
                line,
            ));
            let items: Vec<TreeItem> = editor
                .scene()
                .nodes
                .iter()
                .map(|n| {
                    let label = if n.name.is_empty() || n.name == n.id {
                        n.id.clone()
                    } else {
                        format!("{} ({})", n.name, n.id)
                    };
                    TreeItem::new(n.id.clone(), n.parent.as_deref(), label)
                })
                .collect();
            s.tree.filter = state.filter.clone();
            if *s.revealed != state.selection {
                s.tree
                    .reveal_all(&items, state.selection.iter().map(String::as_str));
            }
            let news = *s.revealed != state.selection;
            s.revealed.clone_from(&state.selection);
            *s.tree_rows = s.tree.rows(&items);
            let (text, looks) = tree::looks(editor, s.tree_rows, ui.theme());
            let selected = state
                .primary()
                .and_then(|p| s.tree_rows.iter().position(|r| r.id == p))
                .unwrap_or(s.tree_rows.len());
            parts.show_row = (news && selected < s.tree_rows.len()).then_some(selected);
            parts.tree = Some(add(
                ui,
                content,
                Widget::List {
                    items: text,
                    selected,
                    scroll: s.tree_scroll.min(s.tree_rows.len().saturating_sub(1)),
                    action: None,
                },
                LayoutItem::fill(),
            ));
            if let Some(tree) = parts.tree {
                let _ = ui.set_list_rows(tree, looks);
                let _ = ui.set_pointer_events(tree, true);
            }
            let a = cmd(parts, Command::Add { inside: false });
            let b = add(ui, content, button("Add", a), line);
            let _ = ui.set_icon(b, Some(quasar_ui::Icon::new("add").sized(14.0)));
            accent_button(ui, b);
            parts.named.push(("button:Add".into(), b));
        }
        INSPECTOR => {
            let look = inspector::Look {
                folded: s.folded,
                link_scale: s.link_scale,
                row,
                width: s.width - 22.0,
            };
            // Another node is shown from its top.
            let key = format!("scroll:{INSPECTOR}:{}", state.primary().unwrap_or(""));
            let list = scroll_panel(ui, content, &key);
            inspector::build_inspector(ui, list, editor, parts, cmd, &look);
        }
        ASSETS => {
            let root_changed = s
                .browser
                .as_ref()
                .is_some_and(|b| b.root() != editor.assets_root());
            let folder = state.asset_folder.trim_matches('/');
            let mut stale = s.asset_folder.as_deref() != Some(folder);
            if s.browser.is_none() || root_changed {
                *s.browser = Some(AssetBrowser::new(editor.assets_root()));
                stale = true;
            } else if *s.assets_dirty
                && let Some(b) = s.browser.as_mut()
            {
                b.refresh();
                stale = true;
            }
            *s.assets_dirty = false;
            if stale {
                let browser = s.browser.as_ref().expect("browser");
                *s.asset_items = asset_items(browser, folder);
                *s.asset_folder = Some(folder.to_owned());
            }
            let tools = add(ui, content, hstack(4.0, Edges::ZERO), line);
            for (name, text, command) in [
                ("Up", "↑", Command::AssetsUp),
                ("Refresh", "↻", Command::RefreshAssets),
            ] {
                let a = cmd(parts, command);
                let b = add(ui, tools, button(text, a), fixed(30.0, row));
                flat_button(ui, b);
                parts.named.push((format!("button:{name}"), b));
            }
            let shown = if folder.is_empty() {
                "assets".to_owned()
            } else {
                format!("assets / {}", folder.replace('/', " / "))
            };
            add(
                ui,
                tools,
                label(&shown, TextStyle::Small),
                LayoutItem::fill().with_align(quasar_ui::Align::Center),
            );
            *s.asset_index = (*s.asset_index).min(s.asset_items.len().saturating_sub(1));
            const TILE: (f32, f32) = (84.0, 96.0);
            let columns = ((s.width - 12.0) / (TILE.0 + 4.0)).floor().max(1.0) as u32;
            let grid = add(
                ui,
                content,
                Widget::Panel {
                    layout: PanelLayout::Grid { columns, gap: 4.0 },
                    padding: Edges::ZERO,
                    clip: true,
                    scrollable: true,
                },
                LayoutItem::fill(),
            );
            let _ = ui.set_key(grid, Some(format!("scroll:{ASSETS}:{folder}")));
            parts.assets = Some(grid);
            if s.asset_items.is_empty() {
                let hint = if folder.is_empty() {
                    "No assets yet: files you put in the assets folder show here."
                } else {
                    "This folder is empty."
                };
                add(
                    ui,
                    grid,
                    Widget::wrapped_label(UiText::literal(hint), TextStyle::Dim, None),
                    fixed((s.width - 16.0).max(80.0), row * 2.0),
                );
            }
            for (i, item) in s.asset_items.iter().enumerate() {
                let tile = add(
                    ui,
                    grid,
                    vstack(2.0, Edges::all(4.0)),
                    fixed(TILE.0, TILE.1),
                );
                let _ = ui.set_pointer_events(tile, true);
                let _ = ui.set_style(
                    tile,
                    Some(NodeStyle {
                        background: Some(if i == *s.asset_index {
                            ui.theme().selection
                        } else {
                            ui.theme().panel_alt
                        }),
                        border: None,
                        radius: 4.0,
                        ..NodeStyle::default()
                    }),
                );
                let name = item.path.rsplit('/').next().unwrap_or(&item.path);
                let mut image = || {
                    let next = THUMB_BASE + s.thumbs.len() as u64;
                    *s.thumbs.entry(item.path.clone()).or_insert(next)
                };
                if crate::assets::is_picture(name) {
                    let id = image();
                    // In its own proportions, in the middle.
                    let room = (TILE.0 - 8.0, 64.0);
                    let (w, h) = item.size.unwrap_or((1, 1));
                    let scale = (room.0 / w as f32).min(room.1 / h as f32);
                    let size = Vec2::new(w as f32 * scale, h as f32 * scale);
                    let mut place = fixed(size.x, size.y);
                    place.margin = Edges {
                        left: (room.0 - size.x) / 2.0,
                        top: (room.1 - size.y) / 2.0,
                        right: 0.0,
                        bottom: (room.1 - size.y) / 2.0,
                    };
                    add(
                        ui,
                        tile,
                        Widget::Image {
                            image: id,
                            source: None,
                            size,
                            tint: Color::WHITE,
                        },
                        place,
                    );
                } else {
                    let (badge, color) = if item.folder {
                        ("folder".to_owned(), Color::rgb(170, 140, 70))
                    } else if item.scene {
                        ("scene".to_owned(), Color::rgb(70, 120, 180))
                    } else {
                        (badge_of(name), Color::rgb(80, 88, 104))
                    };
                    let place = fixed(TILE.0 - 8.0, 64.0);
                    #[cfg(feature = "gui")]
                    let drawn = !item.folder && crate::asset_pictures::is_drawn(name);
                    #[cfg(not(feature = "gui"))]
                    let drawn = false;
                    let holder = if drawn {
                        add(ui, tile, layers(), place)
                    } else {
                        tile
                    };
                    let node = add(ui, holder, label(&badge, TextStyle::Body), place);
                    let _ = ui.set_style(
                        node,
                        Some(NodeStyle {
                            background: Some(color),
                            border: None,
                            radius: 3.0,
                            ..NodeStyle::default()
                        }),
                    );
                    // Covers the name of its kind once it is there.
                    if drawn {
                        let picture = Widget::Image {
                            image: image(),
                            source: None,
                            size: Vec2::new(TILE.0 - 8.0, 64.0),
                            tint: Color::WHITE,
                        };
                        add(ui, holder, picture, place);
                    }
                }
                add(
                    ui,
                    tile,
                    label(name, TextStyle::Small),
                    fixed(TILE.0 - 8.0, 18.0),
                );
                parts.asset_tiles.push((tile, i));
                parts.named.push((format!("asset:{}", item.path), tile));
            }
            // What to do with the selected asset.
            let selected = s.asset_items.get(*s.asset_index);
            let name = selected.map_or("", |i| i.path.rsplit('/').next().unwrap_or(&i.path));
            let tools = add(ui, content, hstack(4.0, Edges::ZERO), line);
            let rename = add(
                ui,
                tools,
                text_input("", &format!("Rename {name} to…")),
                LayoutItem::fill(),
            );
            parts.rename = Some(rename);
            parts.named.push(("input:rename".into(), rename));
            let a = cmd(parts, Command::RenameAsset);
            let b = add(ui, tools, button("Rename", a), fixed(66.0, row));
            parts.named.push(("button:Rename".into(), b));
            let tools = add(ui, content, hstack(4.0, Edges::ZERO), line);
            let inst = cmd(parts, Command::Instance);
            let b = add(ui, tools, button("Add to scene", inst), LayoutItem::fill());
            accent_button(ui, b);
            parts.named.push(("button:Instance".into(), b));
            let a = cmd(parts, Command::AssetReferences);
            let b = add(ui, tools, button("Find uses", a), fixed(84.0, row));
            parts.named.push(("button:References".into(), b));
        }
        CONSOLE => {
            let log = editor.log();
            // Moving panels and switching tabs (layout.set) is not news.
            let shown: Vec<_> = log.iter().filter(|e| e.action != "layout.set").collect();
            let items: Vec<UiText> = shown
                .iter()
                .skip(shown.len().saturating_sub(300))
                .map(|e| {
                    let args = if e.args.is_null() || e.args == json!({}) {
                        String::new()
                    } else {
                        let text = e.args.to_string();
                        if text.chars().count() > 140 {
                            format!(" {}…", text.chars().take(140).collect::<String>())
                        } else {
                            format!(" {text}")
                        }
                    };
                    UiText::literal(match &e.error {
                        None => format!("✓ {}{args}", e.action),
                        Some(err) => format!("✗ {}{args}: {err}", e.action),
                    })
                })
                .collect();
            let n = items.len();
            let list = add(
                ui,
                content,
                Widget::List {
                    items,
                    selected: n,
                    scroll: n.saturating_sub(8),
                    action: None,
                },
                LayoutItem::fill(),
            );
            parts.console_list = Some(list);
            let input = add(
                ui,
                content,
                text_input("", "action, e.g. camera.zoom factor=0.5"),
                line,
            );
            parts.console = Some(input);
            parts.named.push(("input:console".into(), input));
        }
        HISTORY => {
            let tools = add(ui, content, hstack(3.0, Edges::ZERO), line);
            for (text, action) in [
                ("Undo", EditorAction::Undo {}),
                ("Redo", EditorAction::Redo {}),
            ] {
                let a = cmd(parts, act(action));
                let b = add(ui, tools, button(text, a), fixed(56.0, row));
                parts.named.push((format!("button:{text}"), b));
            }
            let history = editor.session().history();
            let items: Vec<UiText> = history
                .iter()
                .enumerate()
                .map(|(i, c)| UiText::literal(format!("{:>3}   {}", i + 1, c.summary())))
                .collect();
            let n = items.len();
            add(
                ui,
                content,
                Widget::List {
                    items,
                    selected: n.saturating_sub(1),
                    scroll: n.saturating_sub(8),
                    action: None,
                },
                LayoutItem::fill(),
            );
        }
        PROFILER => {
            let st = editor.stats();
            let f = st.frames();
            let a = st.actions();
            let ms = |us: f64| format!("{:.2} ms", us / 1000.0);
            let (frames, redraws) = st.redraws();
            let lines = [
                "Editor frames (CPU, last 240)".to_owned(),
                format!(
                    "  mean {}   p99 {}   max {}",
                    ms(f.mean),
                    ms(f.p99 as f64),
                    ms(f.max as f64)
                ),
                format!("  redrawn {redraws} of {frames} frames (idle frames skip drawing)"),
                "Actions (last 240)".to_owned(),
                format!(
                    "  mean {}   p99 {}   max {}   (target: under 1 ms)",
                    ms(a.mean),
                    ms(a.p99 as f64),
                    ms(a.max as f64)
                ),
                format!(
                    "Play: {:?}, tick {}{}",
                    state.play.mode,
                    state.play.tick,
                    if state.play.process {
                        " (own process)"
                    } else {
                        ""
                    }
                ),
            ];
            for l in lines {
                add(ui, content, label(&l, TextStyle::Small), line);
            }
            let items: Vec<UiText> = st
                .recent_actions(40)
                .into_iter()
                .map(|(n, us)| UiText::literal(format!("{:>9}  {n}", ms(us as f64))))
                .collect();
            add(
                ui,
                content,
                Widget::List {
                    items,
                    selected: 0,
                    scroll: 0,
                    action: None,
                },
                LayoutItem::fill(),
            );
        }
        MEMORY => {
            let st = editor.stats();
            let mut lines = Vec::new();
            match st.memory() {
                Some(m) => {
                    lines.push(format!(
                        "Heap: {} live, {} peak, {} allocations",
                        crate::stats::bytes(m.live_bytes),
                        crate::stats::bytes(m.peak_bytes),
                        m.allocations
                    ));
                }
                None => lines.push(
                    "Heap: not counted (the binary installs no counting allocator)".to_owned(),
                ),
            }
            let scene = editor.scene();
            let components: usize = scene.nodes.iter().map(|n| n.components.len()).sum();
            lines.push(format!(
                "Scene: {} nodes, {} components, {} as text",
                scene.nodes.len(),
                components,
                crate::stats::bytes(scene.to_text().len() as u64)
            ));
            lines.push(format!(
                "Undo: {} steps; log: {} actions",
                editor.session().undo_len(),
                editor.log().len()
            ));
            let docs = editor.documents().paths();
            lines.push(format!("Plugin documents open: {}", docs.len()));
            for d in docs.iter().take(8) {
                let dirty = if editor.documents().is_dirty(d) {
                    " (changed)"
                } else {
                    ""
                };
                lines.push(format!("  {d}{dirty}"));
            }
            if let Some(live) = editor.live_scene() {
                lines.push(format!("Play world: {} nodes", live.nodes.len()));
            }
            for l in lines {
                add(ui, content, label(&l, TextStyle::Small), line);
            }
        }
        _ => match editor.plugins().panel(panel) {
            Some(p) => {
                let items = (p.build)(editor);
                // Plugin panels (a tile palette...) can be taller than
                // their dock: they scroll.
                let scroll = scroll_panel(ui, content, &format!("scroll:{panel}"));
                plugin_items(ui, scroll, &items, parts, cmd, row);
            }
            None => {
                add(
                    ui,
                    content,
                    label(&format!("{panel}: no such panel"), TextStyle::Dim),
                    line,
                );
            }
        },
    }
    for (name, node) in [("input:filter", parts.filter), ("input:name", parts.name)] {
        if let Some(node) = node
            && !parts.named.iter().any(|(n, _)| n == name)
        {
            parts.named.push((name.into(), node));
        }
    }
}

/// Builds plugin panel or inspector items.
fn plugin_items(
    ui: &mut Ui,
    parent: NodeId,
    items: &[PanelItem],
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    row: f32,
) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    for item in items {
        match item {
            PanelItem::Heading(text) => {
                add(ui, parent, label(text, TextStyle::Heading), line);
            }
            PanelItem::Text(text) => {
                add(ui, parent, label(text, TextStyle::Small), line);
            }
            PanelItem::Button {
                label: text,
                request,
                on,
            } => {
                let a = cmd(parts, Command::Act(request.clone()));
                let b = add(ui, parent, button(text, a), line);
                if *on {
                    let active = ui.theme().button_active;
                    let _ = ui.set_colors(
                        b,
                        Some(WidgetColors {
                            background: Some(active),
                            ..WidgetColors::default()
                        }),
                    );
                }
                parts.named.push((format!("button:{text}"), b));
            }
            PanelItem::Row(children) => {
                let height = children
                    .iter()
                    .map(|c| item_height(c, row))
                    .fold(row, f32::max);
                let r = add(
                    ui,
                    parent,
                    hstack(3.0, Edges::ZERO),
                    LayoutItem::size(Length::Fill, Length::Fixed(height)),
                );
                for child in children {
                    let cell = add(
                        ui,
                        r,
                        vstack(0.0, Edges::ZERO),
                        LayoutItem::size(Length::Fill, Length::Fixed(height)),
                    );
                    plugin_items(ui, cell, std::slice::from_ref(child), parts, cmd, row);
                }
            }
            PanelItem::Image {
                file,
                source,
                size,
                label: text,
                request,
                on,
            } => {
                let height = item_height(item, row);
                let width = size[0].max(if text.is_empty() { 0.0 } else { size[1] });
                let cell = add(
                    ui,
                    parent,
                    Widget::Panel {
                        layout: PanelLayout::Absolute,
                        padding: Edges::ZERO,
                        clip: true,
                        scrollable: false,
                    },
                    fixed(width + 2.0 * TILE_EDGE, height),
                );
                if *on {
                    let accent = ui.theme().accent;
                    let _ = ui.set_style(cell, Some(NodeStyle::filled(accent).with_radius(3.0)));
                }
                let inside = add(
                    ui,
                    cell,
                    vstack(1.0, Edges::all(TILE_EDGE)),
                    LayoutItem::fill(),
                );
                picture(ui, inside, parts, file, *source, *size);
                if !text.is_empty() {
                    add(
                        ui,
                        inside,
                        label(text, TextStyle::Small),
                        LayoutItem::size(Length::Fill, Length::Fixed(TILE_LABEL)),
                    );
                }
                if let Some(request) = request {
                    let a = cmd(parts, Command::Act(request.clone()));
                    let b = add(ui, cell, button("", a), LayoutItem::fill());
                    let _ = ui.set_colors(
                        b,
                        Some(WidgetColors {
                            background: Some(Color::TRANSPARENT),
                            hover: Some(Color::rgba(255, 255, 255, 40)),
                            active: Some(Color::rgba(255, 255, 255, 70)),
                            ..WidgetColors::default()
                        }),
                    );
                    let _ = ui.set_access_name(b, Some(text.clone()));
                    parts.named.push((format!("button:{text}"), b));
                    let name = format!("tile:{}:{text}", request.action);
                    parts.named.push((name, b));
                }
            }
            PanelItem::Film { file, frames, size } => {
                let now = crate::plugin::preview_ms() as f64 / 1000.0;
                let shown = crate::plugin::film_frame(frames, now);
                let Some((source, _)) = frames.get(shown) else {
                    continue;
                };
                let node = picture(ui, parent, parts, file, *source, *size);
                parts.films.push(Film {
                    node,
                    frames: frames.clone(),
                    shown,
                });
            }
            PanelItem::Column(items) => {
                let column = add(
                    ui,
                    parent,
                    vstack(3.0, Edges::ZERO),
                    LayoutItem::size(Length::Fill, Length::Auto),
                );
                plugin_items(ui, column, items, parts, cmd, row);
            }
            PanelItem::Grid { min_width, items } => {
                let grid = add(
                    ui,
                    parent,
                    Widget::Panel {
                        layout: PanelLayout::AutoGrid {
                            min_width: *min_width,
                            gap: 2.0,
                        },
                        padding: Edges::ZERO,
                        clip: false,
                        scrollable: false,
                    },
                    LayoutItem::size(Length::Fill, Length::Auto),
                );
                plugin_items(ui, grid, items, parts, cmd, row);
            }
            PanelItem::Ask {
                label: text,
                request,
            } => {
                let a = cmd(parts, Command::Ask(request.clone()));
                let b = add(ui, parent, button(text, a), line);
                parts.named.push((format!("button:{text}"), b));
            }
            PanelItem::Field {
                label: text,
                value,
                request,
                key,
            } => {
                let mut path = format!("{}:{key}", request.action);
                // The second such field, for another color, has a 2 behind it.
                let same = |path: &String| parts.fields.contains_key(path);
                if same(&path) {
                    let more = (2..).map(|n| format!("{path}:{n}"));
                    path = more.into_iter().find(|p| !same(p)).unwrap_or_default();
                }
                let mut field = PropertyRow::new(&path, text, value.clone());
                field.file = matches!(value, PropertyValue::Asset(_));
                if let Ok(grid) = PropertyGrid::build(ui, parent, vec![field], 110.0, row) {
                    parts.grids.push(grid);
                    parts.fields.insert(path, (request.clone(), key.clone()));
                }
            }
        }
    }
}

/// What the Assets panel's menu makes: the action (offered if the editor has
/// it), what the menu calls it and the file's name to start from.
const NEW_ASSETS: &[(&str, &str, &str)] = &[
    ("tilemap.new", "New tile map…", "level.tilemap.json"),
    (
        "particles.new",
        "New particle effect…",
        "effect.particles.json",
    ),
    ("material.new", "New material…", "new.material.json"),
];

/// What the Assets panel shows for a file without a picture: `sprites` for
/// `hero.sprites.json`, `wav` for `jump.wav`.
fn badge_of(name: &str) -> String {
    let mut parts = name.rsplit('.');
    let last = parts.next().unwrap_or_default().to_ascii_lowercase();
    match (last.as_str(), parts.next(), parts.next()) {
        ("json", Some(kind), Some(_)) => kind.to_ascii_lowercase(),
        (_, None, _) => "file".into(),
        _ => last,
    }
}

/// Around the picture of a [`PanelItem::Image`]; shows whether it is on.
const TILE_EDGE: f32 = 2.0;
/// The height of the text under one.
const TILE_LABEL: f32 = 14.0;

/// Part of a PNG file in a plugin panel.
fn picture(
    ui: &mut Ui,
    parent: NodeId,
    parts: &mut Parts,
    file: &std::path::Path,
    source: [f32; 4],
    size: [f32; 2],
) -> NodeId {
    let id = image_id(file);
    if !parts.images.iter().any(|(i, _)| *i == id) {
        parts.images.push((id, file.to_owned()));
    }
    let [x, y, w, h] = source;
    add(
        ui,
        parent,
        Widget::Image {
            image: id,
            source: Some(Rect::new(x, y, w, h)),
            size: Vec2::new(size[0], size[1]),
            tint: Color::WHITE,
        },
        fixed(size[0], size[1]),
    )
}

/// `request` with a plugin panel's input as its argument `key`.
fn field_request(
    request: &ActionRequest,
    key: &str,
    value: &PropertyValue,
) -> Option<ActionRequest> {
    let value = match value {
        PropertyValue::Number { value, integer, .. } if *integer => json!(value.round() as i64),
        PropertyValue::Number { value, .. } => json!(value),
        PropertyValue::Bool(on) => json!(on),
        PropertyValue::Text(text) | PropertyValue::Asset(text) => json!(text),
        PropertyValue::Choice { options, selected } => json!(options.get(*selected)?),
        PropertyValue::Numbers { values, .. } => json!(values),
        PropertyValue::ReadOnly(_) => return None,
    };
    let mut request = request.clone();
    if !request.args.is_object() {
        request.args = json!({});
    }
    request.args[key] = value;
    Some(request)
}

/// Image IDs of plugin panel pictures start here.
pub const IMAGE_BASE: u64 = 0x494d_0000_0000; // "IM"

/// A stable image ID for a picture file.
fn image_id(file: &std::path::Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    file.hash(&mut h);
    IMAGE_BASE | (h.finish() & 0xffff_ffff)
}

/// How tall a plugin item is in a panel with rows `row` units tall.
fn item_height(item: &PanelItem, row: f32) -> f32 {
    match item {
        PanelItem::Image { size, label, .. } => {
            let text = if label.is_empty() {
                0.0
            } else {
                TILE_LABEL + 1.0
            };
            size[1] + 2.0 * TILE_EDGE + text
        }
        PanelItem::Film { size, .. } => size[1],
        PanelItem::Row(children) => children
            .iter()
            .map(|c| item_height(c, row))
            .fold(row, f32::max),
        _ => row,
    }
}

fn asset_items(browser: &AssetBrowser, folder: &str) -> Vec<AssetItem> {
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for e in browser.entries() {
        let Some(rest) = e.path.strip_prefix(&prefix) else {
            continue;
        };
        match rest.split_once('/') {
            Some((sub, _)) => {
                let path = format!("{prefix}{sub}");
                if !folders.iter().any(|f: &AssetItem| f.path == path) {
                    folders.push(AssetItem {
                        path,
                        folder: true,
                        scene: false,
                        size: None,
                    });
                }
            }
            None => files.push(AssetItem {
                size: crate::assets::is_picture(&e.path)
                    .then(|| crate::assets::picture_size(&browser.root().join(&e.path)))
                    .flatten(),
                path: e.path.clone(),
                folder: false,
                scene: e.scene,
            }),
        }
    }
    folders.extend(files);
    folders
}

/// Whether a request shows a file in the code editor (so its tab comes to
/// the front).
fn opens_code(request: &ActionRequest) -> bool {
    match request.action.as_str() {
        "code.open" | "code.definition" => true,
        "code.component.new" | "code.system.new" => request.args["open"].as_bool() != Some(false),
        _ => false,
    }
}

/// Whether something in the scene moves although nothing is played.
fn moving(editor: &Editor) -> bool {
    // One that was renamed or deleted is not watched any more.
    let there = |id: &String| id.contains('/') || editor.scene().node(id).is_some();
    if editor.animated().keys().any(there) {
        return true;
    }
    let hidden = crate::view::id_set(&editor.state().hidden);
    (editor.scene().nodes.iter())
        .filter(|n| !hidden.contains(n.id.as_str()))
        .any(|n| {
            let plays = |c: &str| {
                let c = n.components.get(c);
                c.is_some_and(|c| c["playing"].as_bool() != Some(false))
            };
            let sheet = |s: &Value| {
                s["image"]
                    .as_str()
                    .is_some_and(|i| i.ends_with(crate::assets::SHEET))
            };
            plays("Particles")
                || plays("Animation") && n.components.get("Sprite").is_some_and(sheet)
        })
}

/// The edit that makes `id` of the material `file`: if that is a material,
/// and the node is a mesh.
fn made_of(editor: &Editor, id: &str, file: &str) -> Option<EditorAction> {
    let node = editor.scene().node(id)?;
    let fits = Placeable::of(file) == Some(Placeable::Material);
    (fits && node.components.contains_key("Mesh")).then(|| {
        EditorAction::Edit(EditCommand::SetComponent {
            id: id.to_owned(),
            component: "Material".into(),
            value: json!({ "file": file }),
        })
    })
}

// Small widget helpers. Every add targets a node just created, so it
// cannot fail.
/// A button that shows only its text until hovered.
fn flat_button(ui: &mut Ui, node: NodeId) {
    let _ = ui.set_style(node, Some(NodeStyle::transparent().with_radius(4.0)));
    let _ = ui.set_colors(
        node,
        Some(WidgetColors {
            background: Some(Color::TRANSPARENT),
            ..WidgetColors::default()
        }),
    );
}

/// The panel's main button, in the accent colour.
pub(crate) fn accent_button(ui: &mut Ui, node: NodeId) {
    let theme = ui.theme().clone();
    let _ = ui.set_style(node, Some(NodeStyle::transparent().with_radius(4.0)));
    let _ = ui.set_colors(
        node,
        Some(WidgetColors {
            background: Some(theme.button_active),
            hover: Some(theme.button_active.lerp(Color::WHITE, 0.12)),
            active: Some(theme.accent),
            text: Some(Color::WHITE),
            ..WidgetColors::default()
        }),
    );
}

fn add(ui: &mut Ui, parent: NodeId, widget: Widget, item: LayoutItem) -> NodeId {
    ui.add_child(parent, widget, item)
        .expect("workbench parent")
}

fn fixed(w: f32, h: f32) -> LayoutItem {
    LayoutItem::size(Length::Fixed(w), Length::Fixed(h))
}

/// Its children lie on top of each other.
fn layers() -> Widget {
    Widget::Panel {
        layout: PanelLayout::Absolute,
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    }
}

fn hstack(gap: f32, padding: Edges) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Horizontal,
            gap,
        },
        padding,
        clip: true,
        scrollable: false,
    }
}

fn vstack(gap: f32, padding: Edges) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap,
        },
        padding,
        clip: true,
        scrollable: false,
    }
}

fn label(text: &str, style: TextStyle) -> Widget {
    Widget::Label {
        text: UiText::literal(text),
        style,
        wrap: quasar_ui::LabelWrap::None,
        max_width: None,
    }
}

fn button(text: &str, action: ActionId) -> Widget {
    Widget::Button {
        text: UiText::literal(text),
        action: Some(action),
    }
}

fn text_input(text: &str, placeholder: &str) -> Widget {
    Widget::TextInput {
        text: text.to_owned(),
        placeholder: UiText::literal(placeholder),
        cursor: text.chars().count(),
        anchor: text.chars().count(),
        max_len: 4096,
        password: false,
        action: None,
    }
}

/// The viewport is the screen of the game that plays inside the editor.
fn plays_in_view(play: &PlayState) -> bool {
    play.mode != PlayMode::Stopped && !play.process && play.view == PlayView::Game
}

/// Clears the keyboard part of `input`, leaving pointer and modifiers.
fn strip_keys(input: &mut UiInput) {
    input.up = false;
    input.down = false;
    input.left = false;
    input.right = false;
    input.next = false;
    input.previous = false;
    input.activate = false;
    input.cancel = false;
    input.text.clear();
    input.backspace = false;
    input.delete = false;
    input.home = false;
    input.end = false;
    input.preedit.clear();
    input.select_all = false;
    input.copy = false;
    input.cut = false;
    input.paste = false;
    input.page_up = false;
    input.page_down = false;
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_scene::Scene;

    /// Runs nothing; the node `a` moves at every tick.
    struct Moving(Scene, u64);

    impl crate::PlayHost for Moving {
        fn start(&mut self, scene: &Scene) -> Result<(), String> {
            self.0 = scene.clone();
            Ok(())
        }
        fn set_paused(&mut self, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn step(&mut self, _: u64) -> Result<(), String> {
            Ok(())
        }
        fn advance(&mut self, _: f64) -> Result<(), String> {
            self.1 += 1;
            Ok(())
        }
        fn tick(&self) -> u64 {
            self.1
        }
        fn capture(&mut self) -> Result<Scene, String> {
            let mut now = self.0.clone();
            let at = json!({"translation": [self.1, 0.0, 0.0]});
            let a = now.nodes.iter_mut().find(|n| n.id == "a").unwrap();
            a.components.insert("Transform".into(), at);
            Ok(now)
        }
        fn stop(&mut self) {}
        fn inspect(&mut self, _: &str) -> Option<BTreeMap<String, Value>> {
            None
        }
    }

    #[test]
    fn a_tick_rebuilds_the_panels_only_for_what_they_show() {
        let mut scene = Scene::new("s");
        for id in ["a", "b"] {
            scene.nodes.push(quasar_scene::Node {
                id: id.into(),
                ..Default::default()
            });
        }
        let mut editor = Editor::new(scene, std::sync::Arc::new(crate::OpenSchema), ".").unwrap();
        editor.set_play_host(Some(Box::new(Moving(Scene::new("s"), 0))));
        editor.act(EditorAction::Play { process: false }).unwrap();
        let mut bench = Workbench::default();
        let mut built = |editor: &mut Editor| {
            editor.advance(0.1).unwrap();
            let screen = Rect::new(0.0, 0.0, 1600.0, 960.0);
            bench.prepare(editor, screen, 1.0, &quasar_ui::MonospaceMeasure);
            bench.built
        };
        for (id, rebuilds) in [("b", false), ("a", true)] {
            let ids = vec![id.to_owned()];
            let mode = SelectMode::Replace;
            editor.act(EditorAction::Select { ids, mode }).unwrap();
            let before = built(&mut editor);
            assert_eq!(built(&mut editor) != before, rebuilds, "{id} is inspected");
        }
    }

    /// The window has no powers of its own: every menu item that changes
    /// the project performs a named action, which scripts, the command line
    /// and agents can perform too. Only arranging the window itself is not.
    #[test]
    fn every_menu_item_is_an_action_anyone_can_perform() {
        let mut editor =
            Editor::new(Scene::new("s"), std::sync::Arc::new(crate::OpenSchema), ".").unwrap();
        crate::code::install(&mut editor).unwrap();
        crate::reload::install(&mut editor).unwrap();
        crate::unsaved::install(&mut editor).unwrap();
        crate::project::install(&mut editor).unwrap();
        crate::prefs::install(&mut editor).unwrap();
        let known: Vec<String> = editor.actions().into_iter().map(|a| a.name).collect();
        let panels = [("Scene".to_owned(), true)];
        for menu in menus(ViewMode::ThreeD, true, &[], &panels, false, true) {
            for item in menu.items {
                let command = Command::from_text(&item.command)
                    .unwrap_or_else(|| panic!("{}: {}", item.label, item.command));
                let action = match command {
                    Command::Act(r) | Command::ShowAct(_, r) => r.action,
                    Command::Form(action) => action,
                    Command::Ask(request) => request.action,
                    Command::Add { .. } => "node.add".into(),
                    Command::Rename => "node.rename".into(),
                    Command::Copy | Command::Cut => "node.copy".into(),
                    Command::Paste => "node.paste".into(),
                    Command::Tab(_)
                    | Command::TogglePanel(_)
                    | Command::Maximize
                    | Command::Float
                    | Command::DockAll
                    | Command::ResetLayout
                    | Command::Palette
                    | Command::Projects
                    | Command::Guide
                    | Command::Finished
                    | Command::Help(_)
                    | Command::Quit => continue,
                    other => panic!("{}: {other:?} has no action", item.label),
                };
                // The terminal's come from a feature this editor may lack.
                if !action.starts_with("terminal.") {
                    assert!(known.contains(&action), "{}: {action}", item.label);
                }
            }
        }
    }
}
