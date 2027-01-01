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
use crate::widgets::{
    accent_button, add, button, fixed, flat_button, hstack, label, layers, text_input, vstack,
};
use crate::xform::{self, Xform};
use crate::{AssetBrowser, EditCommand, Editor, Placeable, PlayStates};
use quasar_ui::CursorHint;
use quasar_ui::dock::{DockArea, DockAreaEvent, DockAxis, DockFrame, DockLayout, DockNode};
use quasar_ui::menu::{ContextMenu, Menu, MenuBar, MenuEvent, MenuItem};
use quasar_ui::property::{PropertyAsk, PropertyChange, PropertyGrid, PropertyRow, PropertyValue};
use quasar_ui::tree::{Tree, TreeItem};
use quasar_ui::{
    ActionId, Color, Edges, Layer, LayoutItem, Length, NodeId, NodeStyle, PanelLayout,
    PointerButton, Rect, StackDirection, TextMeasure, TextStyle, Theme, Ui, UiEvent, UiInput,
    UiText, UiValue, Vec2, Widget, WidgetColors,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod add;
mod assets;
mod blocks;
mod branches;
mod command;
mod copies;
mod dialogs;
mod floats;
mod inspector;
mod layout;
mod menus;
mod palette;
mod panels;
mod plugin_panel;
pub(crate) mod shortcuts;
mod theme;
mod timeline;
pub use blocks::{WIRES_KIND, Wire};
mod toolbar;
mod tree;
mod viewport;
pub use assets::THUMB_BASE;
use assets::{AssetItem, TILE_EDGE, TILE_LABEL, assets_panel};
use command::{COMMAND_BASE, Command, SAVE, act, act_text, as_text, gizmo_mode, opens_code, side};
use dialogs::{
    Answer, Ask, GUIDE, Help, build_form, build_help, build_unsaved, dialog, perform_or_ask,
};
use floats::FloatSurface;
pub use floats::FloatWindow;
use inspector::asset_edit;
#[cfg(feature = "terrain")]
pub use inspector::generator_choices;
pub use inspector::{clip_choices, property_request, property_rows};
use layout::new_dock;
pub use layout::{
    ASSETS, CODE, CONSOLE, HISTORY, INSPECTOR, MEMORY, PANELS, PROFILER, SCENE, TERMINAL, VIEWPORT,
    default_layout, default_layout_for,
};
pub use palette::palette_matches;
use panels::{PanelState, build_panel};
use plugin_panel::{Film, field_request, plugin_items};
pub use plugin_panel::{IMAGE_BASE, LOOK_IMAGE, Look};
pub use shortcuts::normalize_chord;
use shortcuts::{SHORTCUTS, strip_keys};
pub use theme::{THEMES, editor_theme, editor_theme_named};
pub use viewport::FlyKeys;
use viewport::{Drag, SharedWorld, WorldKey, edge_cursor};

/// `Widget::Custom` kind of the viewport.
pub const VIEWPORT_KIND: u64 = 0x5155_4544_5650; // "QUEDVP"

const MENU_HEIGHT: f32 = 26.0;
const TOOLBAR_HEIGHT: f32 = 34.0;
const STATUS_HEIGHT: f32 = 26.0;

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
    /// The timeline of a plugin's panel.
    lanes: Option<timeline::Lanes>,
    /// The blocks of a plugin's panel.
    board: Option<blocks::Board>,
    /// The ball with a shader in a plugin's panel.
    look: Option<plugin_panel::Look>,
    /// The tree of a plugin's panel.
    branches: Option<branches::Branches>,
    /// How wide the panel is that is being built, in units.
    width: f32,
    /// How high it is.
    height: f32,
}

impl Parts {
    /// The action of a button that runs `command`.
    fn command(&mut self, command: Command) -> ActionId {
        self.commands.push(command);
        ActionId::new(COMMAND_BASE | (self.commands.len() as u64 - 1))
    }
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
    tree: Tree<String>,
    tree_rows: Vec<tree::TreeRow>,
    tree_scroll: usize,
    /// The selection that the tree was last unfolded to show.
    revealed: Vec<String>,
    /// The mouse button is down, or came up in this frame.
    pressed: bool,
    /// Blocks in a plugin's panel are what was pressed last: keys such as
    /// Delete are about them.
    at_blocks: bool,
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
    #[cfg(test)]
    build_count: usize,
    // Tests of scene invalidation must not observe unrelated work in parallel tests.
    #[cfg(test)]
    fixed_asset_revision: Option<u64>,
    generation: u64,
    rect: Rect,
    scale: f32,
    drag: Option<Drag>,
    preview: Option<EditorAction>,
    camera_preview: Option<CameraState>,
    ui_preview: Option<crate::ui_view::UiMove>,
    flat_view: std::cell::RefCell<crate::flat::FlatView>,
    /// Where bones are now, until the editor knows.
    bones: std::cell::RefCell<Option<xform::Bones>>,
    limbs: std::cell::RefCell<crate::outlines::Limbs>,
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
            tree: Tree::new(),
            tree_rows: Vec::new(),
            tree_scroll: 0,
            revealed: Vec::new(),
            pressed: false,
            at_blocks: false,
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
            #[cfg(test)]
            build_count: 0,
            #[cfg(test)]
            fixed_asset_revision: None,
            generation: 0,
            rect: Rect::new(0.0, 0.0, 1600.0, 960.0),
            scale: 1.0,
            drag: None,
            preview: None,
            camera_preview: None,
            ui_preview: None,
            flat_view: Default::default(),
            limbs: Default::default(),
            bones: Default::default(),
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
            Some(
                Drag::Keys(_)
                | Drag::Blocks(_)
                | Drag::Branch(_)
                | Drag::Rows(_)
                | Drag::Asset { .. }
                | Drag::Box { .. }
                | Drag::Band { .. },
            )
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

    /// Performs a `code.*` action with the Code panel and its Problems in
    /// front.
    pub fn show_code(&mut self, editor: &mut Editor, request: ActionRequest) {
        let problems = ActionRequest::new("code.panel", json!({"side": "problems"}));
        self.run(editor, Command::ShowAct(CODE.into(), problems));
        self.run(editor, Command::ShowAct(CODE.into(), request));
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
            "timeline.select" if !request.args["node"].is_null() => {
                self.show_panel(editor, "Timeline");
            }
            "timeline.new" => {
                self.assets_dirty = true;
                self.show_panel(editor, "Timeline");
            }
            "asset.sheet" | "tilemap.new" | "particles.new" | "material.new" | "tree.new" => {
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

    /// Whether undo and redo act on what is being typed in the focused field.
    /// Once that is submitted they act on the scene.
    fn field_undoes(&self) -> bool {
        let field = self.ui.focused().filter(|_| self.ui_field_focused());
        let node = field.and_then(|id| self.ui.node(id));
        node.is_some_and(|node| node.edited)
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
        let floats = self.floats.iter().map(|f| &f.parts);
        let looks = std::iter::once(&self.parts).chain(floats);
        let look_moves = looks.filter_map(|p| p.look.as_ref()).any(|l| l.moves);
        // Animated tool drawing (such as animated tiles) changes with time.
        let now = crate::plugin::preview_ms();
        // So do particles and sprites, which play in the scene that is being edited.
        let revision = editor.revision();
        let moves = match self.moves.get() {
            Some((at, moves)) if at == revision => moves,
            _ => moving(editor),
        };
        self.moves.set(Some((revision, moves)));
        if moves || look_moves {
            (now / 33).hash(&mut h);
        }
        for tool in &editor.plugins().tools {
            if let Some(period) = tool.animation.as_ref().and_then(|a| a(editor)) {
                (now / u64::from(period.max(16))).hash(&mut h);
            }
        }
        h.finish()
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
        if let Some(bones) = self.bones.take() {
            editor.set_bones(bones);
        }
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
        if editor.is_playing_clips() {
            editor.pose();
        }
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
        } else if (input.undo || input.redo) && !self.field_undoes() {
            sanitized = UiInput {
                undo: false,
                redo: false,
                ..input.clone()
            };
            &sanitized
        } else {
            input
        };
        self.pressed = input.primary_down || input.primary_released;
        let presses = [input.secondary.pressed, input.middle.pressed];
        if input.primary_pressed || presses.contains(&true) {
            // Until the event for it says otherwise.
            self.at_blocks = false;
        }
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
        if let Some(change) = (self.dock).wheel(input.pointer, self.ui.scroll_lines(input)) {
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

    fn pointer(&self, input: &UiInput) -> Option<[f32; 2]> {
        input.pointer.map(|p| [p.x, p.y])
    }

    fn handle(&mut self, editor: &mut Editor, event: &UiEvent, modifiers: quasar_ui::Modifiers) {
        let popup = self.context.as_ref().and_then(|c| c.handle(event));
        if let Some(menu) = popup.or_else(|| self.menubar.handle(event)) {
            self.context = None;
            self.generation += 1;
            if let MenuEvent::Chosen(text) = menu
                && let Some(command) = Command::from_text(&text)
            {
                self.run(editor, command);
            }
            return;
        }
        let used = self.inspector_event(editor, event) || self.form_event(editor, event);
        if used || self.lanes_event(editor, event) || self.branches_event(editor, event) {
            return;
        }
        if self.blocks_event(editor, event) {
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
                self.open_asset(editor);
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
                if Some(*id) == p.viewport {
                    self.viewport_press(editor, *button, *position, *modifiers);
                } else {
                    let r = self.node_rect(*id).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                    let at = Vec2::new(r.x + position.x, r.y + position.y);
                    self.press_assets(editor, *id, *button, at);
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
        // What a panel shows of a file may be on its way.
        let draft_revision = quasar_assets::drafts::changes();
        #[cfg(test)]
        let draft_revision = self.fixed_asset_revision.unwrap_or(draft_revision);
        draft_revision.hash(&mut h);
        #[cfg(feature = "cook")]
        {
            let cooking_revision = crate::tools::cooking::changes();
            #[cfg(test)]
            let cooking_revision = self.fixed_asset_revision.unwrap_or(cooking_revision);
            cooking_revision.hash(&mut h);
        }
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
        #[cfg(test)]
        {
            self.build_count += 1;
        }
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
        let mut new = Ui::new(self.theme.clone());
        let ui = &mut new;
        if let Some(shared) = &self.code.clipboard {
            ui.set_clipboard(crate::code_panel::ui_clipboard(shared));
        }
        let mut parts = Parts::default();
        self.code.begin_build();
        let rect = self.rect;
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
        let floating = self.current_float.is_some();
        let mut dock_rect = rect;
        if !floating {
            self.build_menus(ui, root, editor, &mut parts, measure);
            self.build_toolbar(ui, root, editor, &mut parts, measure);
            let bars = MENU_HEIGHT + TOOLBAR_HEIGHT;
            dock_rect.y += bars;
            dock_rect.height = (rect.height - bars - STATUS_HEIGHT).max(0.0);
        }
        let font = self.theme.font_size;
        let tab_width = |title: &str| measure.measure_style(title, TextStyle::Body, font).x;
        let origin = Vec2::new(rect.x, rect.y);
        let shown = self.dock.build(ui, root, origin, dock_rect, &tab_width);
        for (name, node) in self.dock.part_nodes() {
            parts.named.push((name, node));
        }
        for (panel, content_rect) in shown {
            self.build_content(ui, root, editor, &mut parts, &panel, content_rect);
        }
        self.dock.finish(ui, root, origin);
        self.build_rename(ui, &mut parts, rename);
        for (name, node) in self.dock.part_nodes() {
            if name.starts_with("splitter:") {
                parts.named.push((name, node));
            }
        }
        if !floating {
            self.build_status(ui, root, &mut parts);
            self.build_palette(ui, editor, &mut parts);
            self.build_dialog(ui, editor, &mut parts);
        }
        if self.popup_in == self.current_float {
            self.build_popups(ui, editor, &mut parts, measure);
        }
        self.parts = parts;
        std::mem::replace(&mut self.ui, new)
    }

    /// Where `r` of the window is in the root of its widgets.
    fn placed(&self, r: Rect) -> LayoutItem {
        LayoutItem {
            width: Length::Fixed(r.width.max(0.0)),
            height: Length::Fixed(r.height.max(0.0)),
            offset: Vec2::new(r.x - self.rect.x, r.y - self.rect.y),
            ..LayoutItem::auto()
        }
    }

    /// The panel that shows at `content_rect`.
    fn build_content(
        &mut self,
        ui: &mut Ui,
        root: NodeId,
        editor: &Editor,
        parts: &mut Parts,
        panel: &str,
        content_rect: Rect,
    ) {
        let row = self.theme.row_height;
        let pad = if matches!(panel, VIEWPORT | CODE | TERMINAL) {
            Edges::ZERO
        } else {
            Edges::all(6.0)
        };
        let content = add(ui, root, vstack(4.0, pad), self.placed(content_rect));
        if panel == CODE || panel == TERMINAL {
            self.code.build(
                ui,
                content,
                panel,
                editor,
                &mut |r| parts.command(Command::Act(r)),
                row,
            );
            return;
        }
        parts.width = content_rect.width / self.scale - pad.left - pad.right - 10.0;
        parts.height = content_rect.height / self.scale - pad.top - pad.bottom;
        build_panel(
            ui,
            content,
            panel,
            editor,
            parts,
            &mut Parts::command,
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

    /// The field over the row of the tree that is being renamed.
    fn build_rename(&mut self, ui: &mut Ui, parts: &mut Parts, rename: Option<Rect>) {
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
    }

    /// The dialog that is open.
    fn build_dialog(&self, ui: &mut Ui, editor: &Editor, parts: &mut Parts) {
        let (rect, row) = (self.rect, self.theme.row_height);
        let cmd = &mut Parts::command;
        if let Some(form) = &self.form {
            build_form(ui, form, rect, row, parts, cmd);
        } else if let Some(help) = &self.help {
            let close = cmd(parts, Command::Help(None));
            build_help(ui, help, editor, rect, row, close);
        } else if let Some(ask) = &self.ask {
            build_unsaved(ui, ask, rect, row, parts, cmd);
        } else if let Some(conflict) = copies::Conflict::of(editor).filter(|_| self.resolving) {
            copies::build_conflict(ui, conflict, rect, row, parts, cmd);
        } else if let Some(copy) = copies::waiting(editor) {
            copies::build_recovery(ui, editor, copy, rect, row, parts, cmd);
        }
    }

    /// The right-click menu, what to add, and the colour picker.
    fn build_popups(
        &mut self,
        ui: &mut Ui,
        editor: &Editor,
        parts: &mut Parts,
        measure: &dyn TextMeasure,
    ) {
        let (rect, row) = (self.rect, self.theme.row_height);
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
}

/// Whether something in the scene moves although nothing is played.
fn moving(editor: &Editor) -> bool {
    // One that was renamed or deleted is not watched any more.
    let there = |id: &String| id.contains('/') || editor.scene().node(id).is_some();
    let plays = |p: &crate::posed::Preview| matches!(p, crate::posed::Preview::Since(_));
    if (editor.animated().iter()).any(|(id, p)| there(id) && plays(p)) {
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

/// The viewport is the screen of the game that plays inside the editor.
fn plays_in_view(play: &PlayState) -> bool {
    play.mode != PlayMode::Stopped && !play.process && play.view == PlayView::Game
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
        let mut bench = Workbench {
            fixed_asset_revision: Some(0),
            ..Default::default()
        };
        let screen = Rect::new(0.0, 0.0, 1600.0, 960.0);
        for (id, rebuilds) in [("b", 0), ("a", 1)] {
            let ids = vec![id.to_owned()];
            let mode = SelectMode::Replace;
            editor.act(EditorAction::Select { ids, mode }).unwrap();
            // Settle the panels after the selection changes. Count actual
            // builds, not changes to the cached key (which can stay equal
            // even if a regression rebuilds the panels anyway).
            bench.prepare(&editor, screen, 1.0, &quasar_ui::MonospaceMeasure);
            for tick in 1..=8 {
                let before = bench.build_count;
                editor.advance(0.1).unwrap();
                bench.prepare(&editor, screen, 1.0, &quasar_ui::MonospaceMeasure);
                assert_eq!(
                    bench.build_count - before,
                    rebuilds,
                    "{id} inspected, tick {tick}"
                );
            }
        }
        // A file that changed may show in a panel: that is one rebuild.
        editor.act(EditorAction::Stop { keep: false }).unwrap();
        bench.prepare(&editor, screen, 1.0, &quasar_ui::MonospaceMeasure);
        for (revision, rebuilds) in [(0, 0), (1, 1), (1, 0), (2, 1)] {
            bench.fixed_asset_revision = Some(revision);
            let before = bench.build_count;
            bench.prepare(&editor, screen, 1.0, &quasar_ui::MonospaceMeasure);
            assert_eq!(bench.build_count - before, rebuilds, "draft {revision}");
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
        for menu in menus::menus(ViewMode::ThreeD, true, &[], &panels, false, true) {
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
