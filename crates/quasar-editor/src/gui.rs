//! The windowed editor (feature `gui`): the [`Workbench`] drawn with
//! `quasar-render-2d` and shaped text, its viewport (grid, markers,
//! gizmos, and whatever the game's [`ViewportPainter`] draws), remote
//! control while the window is open, and offscreen screenshots.
use crate::Editor;
use crate::remote::EditorHandle;
use crate::view::{Surface, ViewCamera, ViewPaint};
use crate::workbench::{VIEWPORT_KIND, Workbench};
use crate::xform::Xform;
use quasar_app::{
    AppConfig, AppContext, Application, DesktopApplication, Flow, RenderPolicy, TimingConfig,
};
use quasar_frame::{CompletionPolicy, FrameSurface, Gpu, GraphicsResult, RenderTarget};
use quasar_input::{Binding, Bindings, Key};
use quasar_math::{Mat4, Vec3};
use quasar_render_2d::{Canvas, Color, DisplayOptions, LoadOp, Rect, RenderState2D, Textures};
use quasar_ui::{
    BitmapTextMeasure, PaintCommand, ShapedTextMeasure, TextMeasure, TextRenderer, UiBindings,
    UiRenderer, from_frame_input,
};
use quasar_window::{DesktopConfig, WindowConfig};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use vulkanic_gal::CommandBuffer;

mod app;
mod art;
mod input;
mod look;
mod shot;
mod view;
pub use app::{GuiError, WindowOptions, run};
use art::{Icons, ImageFiles, PROBLEM_TEXT, SolidPass, VIEW_TEXT, ViewArt, fade, rgba};
use input::{chords, fly_keys};
pub use input::{cursor_shape, play_commands};
pub(crate) use input::{system_clipboard, units, window_input};
pub use shot::{offscreen_hook, render_workbench, workbench_screenshot};
pub(crate) use view::clear_target;
pub use view::{WorkbenchView, editor_text};

/// Keeps compiled shaders in the person's cache folder, so that the editor
/// and its launcher open faster the next time.
pub(crate) fn keep_pipelines(gpu: &Gpu) {
    // Without a folder they only start slower.
    if let Ok(paths) = quasar_storage::ProgramPaths::discover("quasar") {
        let _ = gpu.keep_pipelines(&paths.cache.join("pipelines"));
    }
}

/// Draws game content into the editor's viewport: called each frame after
/// the grid and before markers and gizmos, with the canvas clipped to the
/// viewport. `world` holds the shown nodes' world transforms (with a gizmo
/// drag's preview applied).
pub trait ViewportPainter {
    fn paint(
        &mut self,
        canvas: &mut Canvas,
        view: &ViewCamera,
        editor: &Editor,
        world: &BTreeMap<String, Xform>,
    );
}

/// Makes a viewport painter (from a project's editor, for its game).
pub type PainterFactory = std::sync::Arc<dyn Fn() -> Box<dyn ViewportPainter> + Send + Sync>;

/// What the viewport shows besides the editor's own overlay: the game's
/// renderer drawing the scene on the GPU (see [`crate::scene_view`]) and
/// a 2D painter on top of it.
#[derive(Clone, Default)]
pub struct ViewportContent {
    pub renderer: Option<crate::scene_view::RendererFactory>,
    pub painter: Option<PainterFactory>,
}

impl ViewportContent {
    /// A renderer only.
    pub fn renderer(renderer: crate::scene_view::RendererFactory) -> Self {
        Self {
            renderer: Some(renderer),
            painter: None,
        }
    }
}
