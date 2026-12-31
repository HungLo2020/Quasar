//! The window, and its picture without one.
use crate::app::App;
use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow};
use quasar_frame::{
    CompletionPolicy, FrameSurface, Gpu, GraphicsResult, OffscreenTarget, RenderTarget,
};
use quasar_icons::IconSet;
use quasar_input::{Binding, Bindings, Key};
use quasar_render_2d::{self as r2d, Canvas, DisplayOptions, LoadOp, RenderState2D, Textures};
use quasar_text::{FontStack, SystemFonts};
use quasar_ui::{
    Command, Commands, CursorHint, Rect, ShapedTextMeasure, TextRenderer, UiBindings, UiRenderer,
    UiTextStyles, from_frame_input,
};
use quasar_window::winit::event::WindowEvent;
use quasar_window::{CursorShape, GameWindow, WindowConfig};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub type Error = Box<dyn std::error::Error>;

/// An [`Error`] as the window's loop takes it.
#[derive(Debug)]
struct Failed(Error);

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for Failed {}

/// What draws the interface into any target.
struct View {
    state: RenderState2D,
    textures: Textures,
    ui: UiRenderer,
    icons: IconSet,
}

impl View {
    /// With the fonts of this computer.
    fn new(gpu: &Gpu) -> Result<(Self, ShapedTextMeasure), Error> {
        let system = SystemFonts::scan();
        let family = system.default_family().ok_or("no fonts are installed")?;
        let mut fonts = FontStack::new();
        fonts.with_system_fonts(&system);
        let engine = Rc::new(RefCell::new(fonts.build("en-US")?));
        let text = TextRenderer::new(engine, UiTextStyles::new(family), Default::default())?;
        let measure = text.measure();
        let mut ui = UiRenderer::new();
        ui.enable_text(text);
        let view = Self {
            state: RenderState2D::new(gpu)?,
            textures: Textures::default(),
            ui,
            icons: IconSet::builtin(),
        };
        Ok((view, measure))
    }

    fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        app: &App,
    ) -> GraphicsResult<Vec<vulkanic_gal::CommandBuffer>> {
        let (ui, state, textures) = (app.ui(), &mut self.state, &mut self.textures);
        self.ui.prepare_text(state, gpu, textures, ui)?;
        self.ui
            .prepare_icons(state, gpu, textures, ui, &mut self.icons)?;
        let mut canvas = Canvas::new(target.width, target.height)
            .map_err(|error| quasar_frame::error(error.to_string()))?;
        let back = ui.theme().background;
        canvas.clear = r2d::Color([back.r, back.g, back.b, 255]);
        self.ui.draw(&mut canvas, ui);
        draw_plan(&mut canvas, app);
        let options = DisplayOptions::default();
        let prepared = state.prepare(gpu, &canvas, textures, target, options, LoadOp::Clear)?;
        Ok(vec![prepared.commands])
    }
}

/// The vehicle in its pane, drawn by the program itself.
fn draw_plan(canvas: &mut Canvas, app: &App) {
    let rect = |rect: Rect| r2d::Rect::new(rect.x, rect.y, rect.width, rect.height);
    let color = |c: quasar_ui::Color| r2d::Color([c.r, c.g, c.b, c.a]);
    let (room, shapes) = app.plan();
    let (line, theme) = (app.ui().scale(), app.ui().theme());
    canvas.set_clip(Some(rect(room)));
    for shape in &shapes {
        canvas.rect(rect(shape.rect), color(shape.color));
        canvas.outline_rect(rect(shape.rect), line, color(theme.dim_text));
    }
    for shape in shapes.iter().filter(|shape| shape.selected) {
        canvas.outline_rect(rect(shape.rect), line * 2.0, color(theme.accent));
    }
    canvas.set_clip(None);
}

/// Draws the workshop once without a window.
pub fn screenshot(app: &mut App, size: (u32, u32), scale: f32, file: &Path) -> Result<(), Error> {
    let gpu = Gpu::headless()?;
    let (mut view, measure) = View::new(&gpu)?;
    let window = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    // The second time with the panes at their sizes.
    for _ in 0..2 {
        app.update(&Default::default(), window, scale, &measure, 0.0)?;
    }
    let target = OffscreenTarget::new(&gpu, size.0, size.1)?;
    let report = target.render(&gpu, |gpu, target| view.draw(gpu, target, app))?;
    quasar_frame::Image::new(size.0, size.1, report.rgba)?.write_png(file)?;
    Ok(())
}

struct Window {
    app: App,
    commands: Commands,
    /// Where the vehicle and the panes are kept.
    file: PathBuf,
    graphics: Option<(Gpu, FrameSurface, View, ShapedTextMeasure)>,
}

impl Window {
    fn open(&mut self, context: &AppContext<'_>) -> Result<(), Error> {
        if let (Some(window), None) = (context.window, &self.graphics) {
            let size = window.inner_size();
            let native = window.shared_native();
            let (gpu, surface) = FrameSurface::for_window(native, size.width, size.height)?;
            let (view, measure) = View::new(&gpu)?;
            self.graphics = Some((gpu, surface, view, measure));
        }
        Ok(())
    }

    fn frame(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Error> {
        let (Some((.., measure)), Some(window)) = (&self.graphics, context.window) else {
            return Ok(Flow::Continue);
        };
        let input = from_frame_input(context.input, &UiBindings::default());
        let room = Rect::new(0.0, 0.0, context.size.0 as f32, context.size.1 as f32);
        let scale = context.scale_factor as f32;
        let seconds = context.elapsed.as_secs_f32();
        let frame = self.app.update(&input, room, scale, measure, seconds)?;
        // A text box undoes its own typing first.
        for command in self.commands.pressed(context.input, &frame, &[]) {
            self.app.act(&command);
        }
        window.set_cursor_shape(match self.app.ui().cursor_at(input.pointer) {
            CursorHint::Pointer => CursorShape::Pointer,
            CursorHint::Text => CursorShape::Text,
            CursorHint::ResizeHorizontal => CursorShape::ResizeHorizontal,
            CursorHint::ResizeVertical => CursorShape::ResizeVertical,
            _ => CursorShape::Default,
        });
        Ok(if self.app.quit {
            Flow::Exit
        } else {
            Flow::Continue
        })
    }

    fn draw(&mut self) -> Result<(), Error> {
        if let Some((gpu, surface, view, _)) = &mut self.graphics {
            let app = &self.app;
            surface.render(gpu, CompletionPolicy::Poll, |gpu, target| {
                view.draw(gpu, target, app)
            })?;
        }
        Ok(())
    }

    fn save(&self) -> Result<(), Error> {
        Ok(quasar_storage::write_json(&self.file, &self.app.saved())?)
    }

    fn close(&mut self) -> Result<(), Error> {
        if let Some((gpu, surface, view, _)) = self.graphics.take() {
            gpu.wait()?;
            drop((view, surface));
        }
        Ok(())
    }
}

impl Application for Window {
    type Error = Failed;

    fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), Failed> {
        self.open(context).map_err(Failed)
    }

    fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Failed> {
        self.frame(context).map_err(Failed)
    }

    fn render(&mut self, _: &mut AppContext<'_>) -> Result<Flow, Failed> {
        self.draw().map_err(Failed)?;
        Ok(Flow::Continue)
    }

    fn suspended(&mut self, _: &mut AppContext<'_>) -> Result<(), Failed> {
        self.close().map_err(Failed)
    }

    fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), Failed> {
        self.save().map_err(Failed)?;
        self.close().map_err(Failed)
    }
}

impl DesktopApplication for Window {
    fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), Failed> {
        self.open(context).map_err(Failed)
    }

    fn configure_window(&mut self, window: &mut GameWindow) -> Result<(), Failed> {
        let mut bindings = Bindings::default();
        for (name, key) in [
            ("ui_up", Key::ArrowUp),
            ("ui_down", Key::ArrowDown),
            ("ui_left", Key::ArrowLeft),
            ("ui_right", Key::ArrowRight),
            ("ui_next", Key::Tab),
            ("ui_activate", Key::Enter),
            ("ui_cancel", Key::Escape),
        ] {
            bindings.bind(name, Binding::key(key));
        }
        window
            .input
            .set_bindings(bindings)
            .map_err(|error| Failed(error.into()))
    }

    fn window_event(
        &mut self,
        context: &mut AppContext<'_>,
        event: &WindowEvent,
    ) -> Result<(), Failed> {
        if let WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } = event
            && let (Some(window), Some((gpu, surface, view, _))) =
                (context.window, &mut self.graphics)
        {
            let size = window.inner_size();
            let freed = (surface.finish(gpu)).and_then(|_| view.state.release_targets(gpu));
            freed.map_err(|error| Failed(error.into()))?;
            surface.resize(size.width, size.height);
        }
        Ok(())
    }
}

/// Opens the workshop and returns when the window has closed.
pub fn run(app: App, file: PathBuf) -> Result<(), Error> {
    let config = WindowConfig {
        title: "Workshop".into(),
        application_id: "quasar-workshop".into(),
        size: (1200, 720),
        minimum_size: (640, 360),
        ..WindowConfig::default()
    };
    let window = Window {
        app,
        commands: Commands::new([
            Command::new("undo").key("Ctrl+Z"),
            Command::new("redo").key("Ctrl+Y").key("Ctrl+Shift+Z"),
        ]),
        file,
        graphics: None,
    };
    quasar_app::run(window, AppConfig::for_window(config)).map_err(|error| error.to_string().into())
}
