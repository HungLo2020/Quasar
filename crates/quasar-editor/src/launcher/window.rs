//! The launcher's window, and pictures of it.
use super::*;
use quasar_app::{
    AppConfig, AppContext, Application, DesktopApplication, Flow, RenderPolicy, TimingConfig,
};
use quasar_frame::{CompletionPolicy, FrameSurface, Gpu, GraphicsResult, RenderTarget};
use quasar_input::{Binding, Bindings, Key};
use quasar_render_2d::{Canvas, Color, DisplayOptions, LoadOp, RenderState2D, Textures};
use quasar_ui::{ShapedTextMeasure, UiRenderer};
use quasar_window::{DesktopConfig, WindowConfig};
use std::time::Duration;
use vulkanic_gal::CommandBuffer;

#[derive(Debug)]
struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn err(e: impl std::fmt::Display) -> Error {
    Error(e.to_string())
}

struct View {
    state: RenderState2D,
    textures: Textures,
    ui: UiRenderer,
}

impl View {
    fn commands(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        ui: &Ui,
        zoom: f32,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        if let Some(text) = self.ui.text_mut() {
            text.set_density(zoom);
        }
        self.ui
            .prepare_text(&mut self.state, gpu, &mut self.textures, ui)?;
        let problem = |e: quasar_render_2d::Error| quasar_frame::error(e.to_string());
        let mut canvas = Canvas::new(target.width, target.height).map_err(problem)?;
        canvas.clear = Color([30, 33, 40, 255]);
        let size = [target.width, target.height].map(|v| v as f32 / zoom);
        canvas
            .set_projection((zoom != 1.0).then_some(size))
            .map_err(problem)?;
        self.ui.draw(&mut canvas, ui);
        let prepared = self.state.prepare(
            gpu,
            &canvas,
            &self.textures,
            target,
            DisplayOptions::default(),
            LoadOp::Clear,
        )?;
        Ok(vec![prepared.commands])
    }
}

struct App {
    launcher: Launcher,
    measure: ShapedTextMeasure,
    text: Option<quasar_ui::TextRenderer>,
    gpu: Option<Gpu>,
    surface: Option<FrameSurface>,
    view: Option<View>,
    quit_after: Option<u64>,
    gate: (String, u64, u8),
    /// Pixels to a unit of the interface.
    zoom: f32,
    /// The person's settings, for the size of the interface.
    prefs: crate::prefs::Preferences,
}

impl App {
    fn init(&mut self, context: &mut AppContext<'_>) -> Result<(), Error> {
        if self.view.is_some() {
            return Ok(());
        }
        let window = context.window.ok_or_else(|| Error("no window".into()))?;
        let size = window.inner_size();
        let (mut gpu, surface) =
            FrameSurface::for_window(window.shared_native(), size.width, size.height)
                .map_err(err)?;
        crate::gui::keep_pipelines(&mut gpu);
        let mut ui = UiRenderer::new();
        if let Some(text) = self.text.take() {
            ui.enable_text(text);
        }
        self.view = Some(View {
            state: RenderState2D::new(&gpu).map_err(err)?,
            textures: Textures::default(),
            ui,
        });
        self.gpu = Some(gpu);
        self.surface = Some(surface);
        Ok(())
    }

    fn release(&mut self) -> Result<(), Error> {
        if let Some(gpu) = self.gpu.take() {
            gpu.wait().map_err(err)?;
            self.view = None;
            self.surface = None;
        }
        Ok(())
    }
}

impl Application for App {
    type Error = Error;

    fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), Error> {
        self.init(context)
    }

    fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Error> {
        self.zoom = self.prefs.zoom(context.scale_factor);
        let input = crate::gui::window_input(context.input, self.zoom);
        let rect = crate::gui::units((0.0, 0.0), context.size, self.zoom);
        let done = self.launcher.update(
            &input,
            rect,
            &self.measure,
            context.timing.frame_elapsed.as_secs_f32(),
        );
        if done {
            return Ok(Flow::Exit);
        }
        if let Some(window) = context.window {
            let hint = self.launcher.ui().cursor_at(input.pointer);
            window.set_cursor_shape(crate::gui::cursor_shape(hint));
        }
        // Draw only when something changed (and once more after).
        let key = (format!("{input:?}"), self.launcher.paint_key());
        if key.0 != self.gate.0 || key.1 != self.gate.1 {
            self.gate = (key.0, key.1, 2);
        }
        // The bar moves while nobody knows how long it takes.
        if self.launcher.is_busy() && self.launcher.progress.1 == 0 {
            self.gate.2 = self.gate.2.max(1);
        }
        if self.gate.2 > 0 {
            self.gate.2 -= 1;
            context.request_redraw();
        }
        if self.quit_after.is_some_and(|n| context.frame >= n) {
            return Ok(Flow::Exit);
        }
        Ok(Flow::Continue)
    }

    fn render(&mut self, _: &mut AppContext<'_>) -> Result<Flow, Error> {
        if let (Some(gpu), Some(surface), Some(view)) =
            (&mut self.gpu, &mut self.surface, &mut self.view)
        {
            let (ui, zoom) = (self.launcher.ui(), self.zoom);
            surface
                .render(gpu, CompletionPolicy::Poll, |gpu, target| {
                    view.commands(gpu, target, ui, zoom)
                })
                .map_err(err)?;
        }
        Ok(Flow::Continue)
    }

    fn suspended(&mut self, _: &mut AppContext<'_>) -> Result<(), Error> {
        self.release()
    }

    fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), Error> {
        self.release()
    }
}

impl DesktopApplication for App {
    fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), Error> {
        self.init(context)
    }

    fn configure_window(&mut self, window: &mut quasar_window::GameWindow) -> Result<(), Error> {
        let mut bindings = Bindings::default();
        bindings
            .bind("ui_up", Binding::key(Key::ArrowUp))
            .bind("ui_down", Binding::key(Key::ArrowDown))
            .bind("ui_left", Binding::key(Key::ArrowLeft))
            .bind("ui_right", Binding::key(Key::ArrowRight))
            .bind("ui_next", Binding::key(Key::Tab))
            .bind("ui_activate", Binding::key(Key::Enter))
            .bind("ui_cancel", Binding::key(Key::Escape));
        window.input.set_bindings(bindings).map_err(err)?;
        let _ = window.capture_cursor(false);
        Ok(())
    }

    fn window_event(
        &mut self,
        context: &mut AppContext<'_>,
        event: &quasar_window::winit::event::WindowEvent,
    ) -> Result<(), Error> {
        use quasar_window::winit::event::WindowEvent;
        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) && let (Some(window), Some(surface), Some(view), Some(gpu)) = (
            context.window,
            &mut self.surface,
            &mut self.view,
            &mut self.gpu,
        ) {
            let size = window.inner_size();
            let _ = surface.finish(gpu);
            let _ = view.state.release_targets(gpu);
            surface.resize(size.width, size.height);
        }
        Ok(())
    }
}

/// Opens the launcher window.
pub fn run(options: LauncherOptions) -> Result<(), String> {
    let (measure, text) = crate::gui::editor_text()?;
    let config = AppConfig {
        window: WindowConfig {
            title: "Quasar".into(),
            application_id: "quasar-launcher".into(),
            size: (1100, 760),
            minimum_size: (860, 600),
            fullscreen: false,
            resizable: true,
            ..Default::default()
        },
        desktop: DesktopConfig::for_application("quasar-launcher"),
        timing: TimingConfig::Variable,
        render: RenderPolicy::Manual,
        max_frame_wait: Duration::from_millis(16),
        frame_interval: None,
        pacing: quasar_app::FramePacing::Wait,
        desktop_errors: Default::default(),
    };
    quasar_app::run(
        App {
            launcher: {
                let mut l = Launcher::new(&options);
                l.clipboard = Some(crate::gui::system_clipboard());
                l
            },
            measure,
            text: Some(text),
            gpu: None,
            surface: None,
            view: None,
            quit_after: options.quit_after,
            gate: (String::new(), 0, 0),
            zoom: 1.0,
            prefs: crate::prefs::Preferences::default_path()
                .and_then(|path| crate::prefs::Preferences::load(&path).ok())
                .unwrap_or_default(),
        },
        config,
    )
    .map_err(|e| e.to_string())
}

/// Draws the launcher offscreen to a PNG (docs and tests).
pub fn screenshot(options: &LauncherOptions, size: (u32, u32), path: &Path) -> Result<(), String> {
    let gpu = Gpu::headless().map_err(|e| e.to_string())?;
    let target =
        quasar_frame::OffscreenTarget::new(&gpu, size.0, size.1).map_err(|e| e.to_string())?;
    let (measure, text) = crate::gui::editor_text()?;
    let mut launcher = Launcher::new(options);
    let rect = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    launcher.update(&UiInput::default(), rect, &measure, 0.0);
    let mut view = View {
        state: RenderState2D::new(&gpu).map_err(|e| e.to_string())?,
        textures: Textures::default(),
        ui: UiRenderer::new(),
    };
    view.ui.enable_text(text);
    let ui = launcher.ui();
    let report = target
        .render(&gpu, |gpu, t| view.commands(gpu, t, ui, 1.0))
        .map_err(|e| e.to_string())?;
    let image = quasar_frame::Image::new(size.0, size.1, report.rgba).map_err(|e| e.to_string())?;
    image.write_png(path).map_err(|e| e.to_string())?;
    drop(view);
    target.release(&gpu).map_err(|e| e.to_string())?;
    gpu.wait().map_err(|e| e.to_string())
}
