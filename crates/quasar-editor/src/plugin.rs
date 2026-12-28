//! Editor plugins: actions, documents, panels, viewport tools and custom
//! inspectors that games and Quasar crates add to the editor.
//!
//! A plugin never changes anything behind the editor's back. Everything it
//! does is a named action ([`Editor::register_action`], with a JSON Schema
//! for its arguments), so a person in the window, an action script and an
//! agent over remote control all use it the same way. Panels only read the
//! editor and offer buttons that perform actions; viewport tools turn one
//! pointer gesture into one action; inspectors add rows under a component.
//! Plugin documents ([`crate::docs`]) share the undo history with the
//! scene.
//!
//! ```
//! use quasar_editor::plugin::{EditorPlugin, Panel, PanelItem};
//! use quasar_editor::{ActionInfo, ActionRequest, Editor};
//! use serde_json::json;
//!
//! struct Counter;
//! impl EditorPlugin for Counter {
//!     fn name(&self) -> &str {
//!         "counter"
//!     }
//!     fn build(&self, editor: &mut Editor) -> Result<(), String> {
//!         editor.register_action(
//!             ActionInfo::new("counter.bump", "Adds one.", json!({"type": "object"}), false),
//!             |editor, _| {
//!                 let n = editor.state().tools.get("counter").and_then(|v| v.as_u64()).unwrap_or(0);
//!                 editor.state_mut().tools.insert("counter".into(), json!(n + 1));
//!                 Ok(json!(n + 1))
//!             },
//!         )?;
//!         editor.add_panel(Panel::new("Counter", |editor| {
//!             let n = editor.state().tools.get("counter").cloned().unwrap_or(json!(0));
//!             vec![
//!                 PanelItem::text(format!("count: {n}")),
//!                 PanelItem::button("Bump", ActionRequest::new("counter.bump", json!({}))),
//!             ]
//!         }));
//!         Ok(())
//!     }
//! }
//! ```
use crate::action::ActionRequest;
use crate::editor::Editor;
use crate::state::ViewMode;
use crate::view::{ViewCamera, ViewPaint};
use quasar_ui::property::PropertyValue;
use serde_json::Value;
use std::sync::Arc;

/// See the module docs.
pub trait EditorPlugin {
    fn name(&self) -> &str;
    /// Registers the plugin's actions, documents, panels, tools and
    /// inspectors.
    fn build(&self, editor: &mut Editor) -> Result<(), String>;
}

/// One line of a plugin panel or inspector.
#[derive(Clone, Debug, PartialEq)]
pub enum PanelItem {
    Heading(String),
    Text(String),
    /// A button that performs `request`; `on` shows it pressed.
    Button {
        label: String,
        request: ActionRequest,
        on: bool,
    },
    /// Items side by side.
    Row(Vec<PanelItem>),
    /// The `source` rectangle (x, y, width, height in pixels) of a PNG
    /// file, drawn `size` units wide and tall, such as a tile in a
    /// palette, with `label` under it. With a request, a click on it
    /// performs that (`on` shows it pressed).
    Image {
        file: std::path::PathBuf,
        source: [f32; 4],
        size: [f32; 2],
        label: String,
        request: Option<ActionRequest>,
        on: bool,
    },
    /// An input. A change performs `request` with the new value as its
    /// argument `key` (a choice is given by name). `settings.radius` is the
    /// `radius` in the argument `settings`.
    Field {
        label: String,
        value: PropertyValue,
        request: ActionRequest,
        key: String,
    },
    /// Items in as many columns of at least `min_width` units as fit.
    Grid {
        min_width: f32,
        items: Vec<PanelItem>,
    },
    /// Items below each other. In a [`Grid`](Self::Grid), what stands side
    /// by side in a wide panel and below each other in a narrow one.
    Column(Vec<PanelItem>),
    /// A picture that moves: parts of a PNG file, one after another, each
    /// for so many seconds, over and over.
    Film {
        file: std::path::PathBuf,
        frames: Vec<([f32; 4], f32)>,
        size: [f32; 2],
    },
    /// A button that opens a form for the arguments of `request`, filled in
    /// with those it has.
    Ask {
        label: String,
        request: ActionRequest,
    },
    /// Keys in rows, along the time.
    Timeline(Box<Timeline>),
    /// Rows that lie in each other, and can be dragged to another place.
    Tree(Box<PanelTree>),
    /// Blocks with wires between them. It fills the panel's height, and
    /// `beside` stands right of it.
    Blocks {
        blocks: Box<Blocks>,
        beside: Vec<PanelItem>,
    },
    /// A ball with a shader, drawn by the game's renderer.
    Look {
        /// The shader, which needn't be a file. While it is empty, the one
        /// before stays.
        text: String,
        /// What the text is: `.wgsl` or `.shader.json`.
        suffix: &'static str,
        /// It changes with the time.
        moves: bool,
        size: [f32; 2],
    },
}

/// See [`PanelItem::Blocks`]. The requests get the arguments that are named
/// with them.
#[derive(Clone, Debug, PartialEq)]
pub struct Blocks {
    pub blocks: Vec<PanelBlock>,
    pub wires: Vec<BlockWire>,
    /// The place in the upper left corner, and how large everything is.
    /// `None` shows all blocks.
    pub view: Option<([f32; 2], f32)>,
    /// A press on a block or on none, or a box around some: `nodes` with their
    /// names, and whether to `add` them.
    pub select: ActionRequest,
    /// The selected blocks were dragged: `by` so much. It is tried out
    /// meanwhile ([`ActionInfo::trial`](crate::ActionInfo::trial)).
    pub shift: ActionRequest,
    /// A wire was dragged `from` an output (`block` or `block.part`) to the
    /// `input` of a `node`. `off` is the `node.input` that it was taken from.
    pub link: ActionRequest,
    /// A wire was taken off an `input` of a `node` and let go.
    pub unlink: ActionRequest,
    /// What a double-click opens a form for. When a wire is let go where there
    /// is no block, with where it comes `from`.
    pub add: ActionRequest,
    /// The view was moved, to `at` and `zoom`; or `place` is where the next
    /// block goes.
    pub look: ActionRequest,
    /// The Delete key.
    pub remove: ActionRequest,
    /// Ctrl+D.
    pub duplicate: ActionRequest,
}

/// A block of [`Blocks`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PanelBlock {
    /// What requests call it.
    pub name: String,
    pub title: String,
    pub color: crate::view::Rgba,
    pub at: [f32; 2],
    pub size: [f32; 2],
    pub on: bool,
    /// Shows it as one with a mistake.
    pub wrong: bool,
    /// It can be dragged.
    pub moves: bool,
    pub inputs: Vec<BlockPort>,
    pub outputs: Vec<BlockPort>,
}

/// An input or an output of a [`PanelBlock`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockPort {
    /// What requests call it. The only output of a block may have none.
    pub name: String,
    pub label: String,
    /// Shown beside the label, such as the value that is there.
    pub note: String,
    pub color: crate::view::Rgba,
}

/// A line from an output to an input: the names of the blocks and their ports.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockWire {
    pub from: (String, String),
    pub to: (String, String),
}

/// See [`PanelItem::Tree`]. The requests get the arguments that are named with
/// them.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelTree {
    /// From the top down, each before those that are in it.
    pub rows: Vec<PanelTreeRow>,
    /// A press on a row: its name as `node`.
    pub select: ActionRequest,
    /// The row `node` was dragged `into` another one, `before` one that is in
    /// there or, when that is null, to the end.
    pub shift: ActionRequest,
}

/// A row of a [`PanelTree`].
#[derive(Clone, Debug, PartialEq)]
pub struct PanelTreeRow {
    /// What requests call it.
    pub name: String,
    pub label: String,
    /// An icon of `quasar-icons`.
    pub icon: &'static str,
    pub depth: usize,
    /// It is the chosen one.
    pub on: bool,
    /// Others can be dragged into it.
    pub into: bool,
    pub tone: RowTone,
}

/// The color of a [`PanelTreeRow`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowTone {
    #[default]
    Usual,
    Dim,
    Good,
    Bad,
}

/// See [`PanelItem::Timeline`]. The requests get the arguments that are named
/// with them.
#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    pub rows: Vec<TimelineRow>,
    /// Seconds that it is long.
    pub length: f32,
    /// The times that the rows begin and end with.
    pub view: [f32; 2],
    /// Where the playhead is.
    pub clock: Clock,
    /// Markers: their times and names.
    pub marks: Vec<(f32, String)>,
    /// Lines to draw under the rows, such as the numbers of the chosen row:
    /// the values of each at equal steps from the start to the end of `view`.
    pub graph: Vec<Vec<f32>>,
    /// A press or a drag on the times: `time`.
    pub seek: ActionRequest,
    /// A press on a name (`track`, empty for none), on keys or a box around
    /// them: `keys` as `[[row, time], ...]`, and whether to `add` them.
    pub select: ActionRequest,
    /// The selected keys were dragged: `by` so many seconds. It is tried out
    /// meanwhile ([`ActionInfo::trial`](crate::ActionInfo::trial)).
    pub shift: ActionRequest,
    /// A double-click where there is no key: `track` and `time`.
    pub add: ActionRequest,
    /// A marker was dragged: `name`, the time it `was` at and the new `time`.
    pub mark: ActionRequest,
    /// The wheel on the times: `from` and `to`, or neither for all.
    pub zoom: ActionRequest,
}

/// A row of a [`Timeline`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineRow {
    /// What requests call it.
    pub name: String,
    pub label: String,
    /// Shown beside the label, such as the value now.
    pub note: String,
    /// Shows the row as one with a mistake.
    pub wrong: bool,
    /// It is the chosen one.
    pub on: bool,
    /// Its value jumps from key to key.
    pub steps: bool,
    /// The times of its keys, and whether they are selected.
    pub keys: Vec<(f32, bool)>,
}

/// Where the playhead of a [`Timeline`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clock {
    At(f32),
    /// It moves since then.
    Since {
        start: std::time::Instant,
        speed: f32,
        /// It starts over at the end.
        looping: bool,
    },
}

impl Clock {
    /// The time now, in something that is `length` seconds long.
    pub fn time(self, length: f32) -> f32 {
        match self {
            Self::At(time) => time,
            Self::Since {
                start,
                speed,
                looping,
            } => {
                let time = start.elapsed().as_secs_f32() * speed;
                if looping && length > 0.0 {
                    time.rem_euclid(length)
                } else {
                    time.clamp(0.0, length)
                }
            }
        }
    }
}

/// The frame of a [`PanelItem::Film`] that shows after `time` seconds.
pub fn film_frame(frames: &[([f32; 4], f32)], time: f64) -> usize {
    let length: f64 = frames.iter().map(|(_, s)| f64::from(*s)).sum();
    if length <= 0.0 {
        return 0;
    }
    let mut left = time % length;
    for (i, (_, seconds)) in frames.iter().enumerate() {
        left -= f64::from(*seconds);
        if left < 0.0 {
            return i;
        }
    }
    frames.len() - 1
}

impl PanelItem {
    pub fn heading(text: impl Into<String>) -> Self {
        Self::Heading(text.into())
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    pub fn button(label: impl Into<String>, request: ActionRequest) -> Self {
        Self::Button {
            label: label.into(),
            request,
            on: false,
        }
    }

    /// See [`PanelItem::Field`].
    pub fn field(
        label: impl Into<String>,
        value: PropertyValue,
        request: ActionRequest,
        key: impl Into<String>,
    ) -> Self {
        Self::Field {
            label: label.into(),
            value,
            request,
            key: key.into(),
        }
    }

    /// See [`PanelItem::Ask`].
    pub fn ask(label: impl Into<String>, request: ActionRequest) -> Self {
        Self::Ask {
            label: label.into(),
            request,
        }
    }

    /// A picture (see [`PanelItem::Image`]) that performs `request` when
    /// it is clicked.
    pub fn image_button(
        file: impl Into<std::path::PathBuf>,
        source: [f32; 4],
        size: [f32; 2],
        label: impl Into<String>,
        on: bool,
        request: ActionRequest,
    ) -> Self {
        Self::Image {
            file: file.into(),
            source,
            size,
            label: label.into(),
            request: Some(request),
            on,
        }
    }

    pub fn toggle(label: impl Into<String>, on: bool, request: ActionRequest) -> Self {
        Self::Button {
            label: label.into(),
            request,
            on,
        }
    }
}

/// Builds a panel's items from the editor.
pub type PanelBuild = Arc<dyn Fn(&Editor) -> Vec<PanelItem> + Send + Sync>;

/// A dock panel (a tab) a plugin adds.
#[derive(Clone)]
pub struct Panel {
    /// Tab title and dock ID; must not clash with a built-in panel.
    pub title: String,
    pub build: PanelBuild,
}

impl Panel {
    pub fn new(
        title: impl Into<String>,
        build: impl Fn(&Editor) -> Vec<PanelItem> + Send + Sync + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            build: Arc::new(build),
        }
    }
}

impl std::fmt::Debug for Panel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Panel")
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

/// One pointer gesture in the viewport while a tool is active: where the
/// press, the drag and the release were. A tool turns the whole gesture
/// into at most one action.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolInput {
    pub mode: ViewMode,
    /// Each pointer position's ray (origin, unit direction), first is the
    /// press and last the release.
    pub rays: Vec<([f32; 3], [f32; 3])>,
    /// Where each ray meets the ground (y = 0 in 3D, z = 0 in 2D).
    pub ground: Vec<Option<[f32; 3]>>,
    pub shift: bool,
    pub control: bool,
    /// The pointer moved during the gesture.
    pub dragged: bool,
}

/// Turns a gesture into an action.
pub type ToolGesture = Arc<dyn Fn(&Editor, &ToolInput) -> Option<ActionRequest> + Send + Sync>;
/// Extra viewport drawing while the tool is active (and for its preview
/// while a gesture is in progress).
pub type ToolPaint =
    Arc<dyn Fn(&Editor, &ViewCamera, Option<&ToolInput>) -> Vec<ViewPaint> + Send + Sync>;

/// While a tool's viewport drawing animates: how many milliseconds each
/// of its frames lasts (`None` when nothing moves).
pub type ToolAnimation = Arc<dyn Fn(&Editor) -> Option<u32> + Send + Sync>;

/// Milliseconds since the editor started: the clock animated tool
/// drawing (such as animated tiles) runs on.
pub fn preview_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// See [`ViewportTool::useful`].
pub type ToolUse = Arc<dyn Fn(&Editor) -> bool + Send + Sync>;

/// A viewport tool (a toolbar button). `tool.select` activates it.
#[derive(Clone)]
pub struct ViewportTool {
    pub id: String,
    pub label: String,
    pub gesture: ToolGesture,
    pub paint: Option<ToolPaint>,
    /// Makes the window redraw while the tool's drawing moves.
    pub animation: Option<ToolAnimation>,
    /// The component of the nodes it works on. Selecting another node puts
    /// the tool down.
    pub component: Option<String>,
    /// Whether there is something it can work on. Its button is only there
    /// while there is; without this, always.
    pub useful: Option<ToolUse>,
    /// Whether its drawing is still being worked out. A picture of the
    /// window waits for it.
    pub busy: Option<ToolUse>,
}

impl ViewportTool {
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        gesture: impl Fn(&Editor, &ToolInput) -> Option<ActionRequest> + Send + Sync + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            gesture: Arc::new(gesture),
            paint: None,
            animation: None,
            component: None,
            useful: None,
            busy: None,
        }
    }

    /// See [`ViewportTool::useful`].
    pub fn useful_when(mut self, useful: impl Fn(&Editor) -> bool + Send + Sync + 'static) -> Self {
        self.useful = Some(Arc::new(useful));
        self
    }

    /// See [`ViewportTool::busy`].
    pub fn busy_while(mut self, busy: impl Fn(&Editor) -> bool + Send + Sync + 'static) -> Self {
        self.busy = Some(Arc::new(busy));
        self
    }

    /// See [`ViewportTool::component`].
    pub fn for_component(mut self, component: impl Into<String>) -> Self {
        self.component = Some(component.into());
        self
    }

    pub fn with_paint(
        mut self,
        paint: impl Fn(&Editor, &ViewCamera, Option<&ToolInput>) -> Vec<ViewPaint>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.paint = Some(Arc::new(paint));
        self
    }

    /// See [`ViewportTool::animation`].
    pub fn with_animation(
        mut self,
        animation: impl Fn(&Editor) -> Option<u32> + Send + Sync + 'static,
    ) -> Self {
        self.animation = Some(Arc::new(animation));
        self
    }
}

impl std::fmt::Debug for ViewportTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewportTool")
            .field("id", &self.id)
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// Extra inspector rows for a component: given the node ID and the
/// component's value.
pub type InspectorBuild = Arc<dyn Fn(&Editor, &str, &Value) -> Vec<PanelItem> + Send + Sync>;

/// Everything plugins added.
#[derive(Clone, Default)]
pub struct Plugins {
    pub names: Vec<String>,
    pub panels: Vec<Panel>,
    pub tools: Vec<ViewportTool>,
    pub inspectors: Vec<(String, InspectorBuild)>,
}

impl std::fmt::Debug for Plugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugins")
            .field("names", &self.names)
            .field("panels", &self.panels)
            .field("tools", &self.tools)
            .finish_non_exhaustive()
    }
}

impl Plugins {
    pub fn tool(&self, id: &str) -> Option<&ViewportTool> {
        self.tools.iter().find(|t| t.id == id)
    }

    pub fn panel(&self, title: &str) -> Option<&Panel> {
        self.panels.iter().find(|p| p.title == title)
    }
}
