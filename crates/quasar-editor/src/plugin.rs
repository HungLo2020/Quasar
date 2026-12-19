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
    /// palette. With a request, a button labelled `label` under the
    /// picture performs it (`on` shows it pressed).
    Image {
        file: std::path::PathBuf,
        source: [f32; 4],
        size: [f32; 2],
        label: String,
        request: Option<ActionRequest>,
        on: bool,
    },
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

    /// A picture (see [`PanelItem::Image`]) that performs `request` when
    /// its button is pressed.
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

/// A viewport tool (a toolbar button). `tool.select` activates it.
#[derive(Clone)]
pub struct ViewportTool {
    pub id: String,
    pub label: String,
    pub gesture: ToolGesture,
    pub paint: Option<ToolPaint>,
    /// Makes the window redraw while the tool's drawing moves.
    pub animation: Option<ToolAnimation>,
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
        }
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
