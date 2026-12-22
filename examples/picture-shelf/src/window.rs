//! The program's window, and its picture without one.
use crate::app::App;
use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow};
use quasar_frame::{
    CompletionPolicy, FrameSurface, Gpu, GraphicsResult, OffscreenTarget, RenderTarget,
};
use quasar_input::{Binding, Bindings, Key};
use quasar_render_2d::{Canvas, Color, DisplayOptions, LoadOp, RenderState2D, Textures};
use quasar_text::{FontStack, SystemFonts};
use quasar_ui::{
    CursorHint, PaintCommand, Rect, ShapedTextMeasure, TextRenderer, UiBindings, UiInput,
    UiRenderer, UiTextStyles, Vec2, from_frame_input,
};
use quasar_window::winit::event::WindowEvent;
use quasar_window::{CursorShape, GameWindow, WindowConfig};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Anything that ends the program, in words.
#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

/// Lets `?` take each of these.
macro_rules! errors {
    ($($error:ty),* $(,)?) => {
        $(impl From<$error> for Error {
            fn from(error: $error) -> Self {
                Self(error.to_string())
            }
        })*
    };
}
errors![
    quasar_frame::GraphicsError,
    quasar_input::BindingError,
    quasar_text::TextError,
    quasar_window::DesktopError,
];

fn text() -> Result<(ShapedTextMeasure, TextRenderer), Error> {
    let system = SystemFonts::scan();
    let mut fonts = FontStack::new();
    fonts.with_system_fonts(&system);
    let family = system
        .default_family()
        .ok_or_else(|| Error("no fonts are installed on this computer".into()))?
        .to_owned();
    let engine = Rc::new(RefCell::new(fonts.build("en-US")?));
    let renderer = TextRenderer::new(engine, UiTextStyles::new(family), Default::default())?;
    Ok((renderer.measure(), renderer))
}

/// What draws the interface into any target.
struct View {
    state: RenderState2D,
    textures: Textures,
    ui: UiRenderer,
}

impl View {
    fn new(gpu: &Gpu, text: TextRenderer) -> GraphicsResult<Self> {
        let mut ui = UiRenderer::new();
        ui.enable_text(text);
        Ok(Self {
            state: RenderState2D::new(gpu)?,
            textures: Textures::default(),
            ui,
        })
    }

    fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        app: &mut App,
    ) -> GraphicsResult<Vec<vulkanic_gal::CommandBuffer>> {
        let (state, textures) = (&mut self.state, &mut self.textures);
        self.ui
            .prepare_pictures(state, gpu, textures, &mut app.pictures)?;
        self.ui.prepare_text(state, gpu, textures, app.ui())?;
        let mut canvas = Canvas::new(target.width, target.height)
            .map_err(|error| quasar_frame::error(error.to_string()))?;
        canvas.clear = Color([0, 0, 0, 255]);
        self.ui.draw(&mut canvas, app.ui());
        let options = DisplayOptions::default();
        let drawn =
            self.state
                .prepare(gpu, &canvas, &self.textures, target, options, LoadOp::Clear)?;
        Ok(vec![drawn.commands])
    }
}

fn viewport(size: (u32, u32)) -> Rect {
    Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32)
}

/// Draws the interface once without a window. `app` has no workers.
pub fn screenshot(mut app: App, size: (u32, u32), scale: f32, file: &Path) -> Result<(), Error> {
    let (measure, text) = text()?;
    let gpu = Gpu::headless()?;
    // Ask for the pictures, load them, show them.
    for _ in 0..2 {
        app.update(&UiInput::default(), viewport(size), scale, &measure, 0.0);
        app.pictures.run();
    }
    let mut view = View::new(&gpu, text)?;
    let target = OffscreenTarget::new(&gpu, size.0, size.1)?;
    let report = target.render(&gpu, |gpu, target| view.draw(gpu, target, &mut app))?;
    quasar_frame::Image::new(size.0, size.1, report.rgba)?.write_png(file)?;
    Ok(())
}

/// Scrolls from the first cover to the last at 60 frames a second and prints
/// what that costs. Without `draw` it leaves the drawing out and needs no GPU.
pub fn scroll(
    mut app: App,
    size: (u32, u32),
    scale: f32,
    frames: u32,
    draw: bool,
) -> Result<(), Error> {
    const FRAME: Duration = Duration::from_micros(16_667);
    let (measure, text) = text()?;
    let mut picture = if draw {
        let gpu = Gpu::headless()?;
        let view = View::new(&gpu, text)?;
        let target = OffscreenTarget::new(&gpu, size.0, size.1)?;
        Some((gpu, view, target))
    } else {
        None
    };
    let mut frame = |app: &mut App| -> Result<(Duration, Duration), Error> {
        let start = Instant::now();
        app.update(&UiInput::default(), viewport(size), scale, &measure, 0.016);
        let update = start.elapsed();
        if let Some((gpu, view, target)) = &mut picture {
            target.render(gpu, |gpu, target| view.draw(gpu, target, app))?;
        }
        Ok((update, start.elapsed()))
    };
    while app.is_busy() {
        frame(&mut app)?;
        std::thread::sleep(Duration::from_millis(1));
    }
    frame(&mut app)?;
    let shelf = app.shelf().ok_or_else(|| Error("no shelf".into()))?;
    let length = app.ui().node(shelf).map_or(0.0, |node| node.content_size.y);
    let (mut updates, mut wholes) = (Vec::new(), Vec::new());
    let mut most = 0;
    for index in 1..=frames {
        let start = Instant::now();
        let place = length * index as f32 / frames as f32;
        app.ui_mut()
            .set_scroll(shelf, Vec2::new(0.0, place))
            .map_err(|error| Error(error.to_string()))?;
        let (update, whole) = frame(&mut app)?;
        updates.push(update);
        wholes.push(whole);
        most = most.max(app.pictures.stats().bytes);
        std::thread::sleep(FRAME.saturating_sub(start.elapsed()));
    }
    // Now stop: how long until everything in view is there?
    let stopped = Instant::now();
    while app.pictures.stats().loading > 0 {
        std::thread::sleep(Duration::from_millis(1));
        frame(&mut app)?;
    }
    let settled = stopped.elapsed();
    for (name, times) in [("update", &mut updates), ("frame", &mut wholes)] {
        if name == "frame" && !draw {
            continue;
        }
        times.sort();
        let at = |share: usize| times.get(times.len() * share / 100);
        let ms = |time: Option<&Duration>| time.map_or(0.0, |time| time.as_secs_f64() * 1e3);
        println!(
            "{name}_p50_ms={:.2} {name}_p99_ms={:.2} {name}_worst_ms={:.2}",
            ms(at(50)),
            ms(at(99)),
            ms(times.last()),
        );
    }
    println!(
        "covers={} pictures_mb={:.1} settled_ms={:.0}",
        app.covers.len(),
        most as f64 / f64::from(1 << 20),
        settled.as_secs_f64() * 1e3
    );
    Ok(())
}

struct Window {
    app: App,
    measure: Option<ShapedTextMeasure>,
    graphics: Option<(Gpu, FrameSurface, View)>,
    /// The picture on screen.
    shown: Vec<PaintCommand>,
}

impl Window {
    fn open(&mut self, context: &AppContext<'_>) -> Result<(), Error> {
        let Some(window) = context.window else {
            return Ok(());
        };
        if self.graphics.is_some() {
            return Ok(());
        }
        let wake = context.wake_handle();
        self.app.set_wake(move || wake.wake());
        let size = window.inner_size();
        let (measure, text) = text()?;
        let (gpu, surface) =
            FrameSurface::for_window(window.shared_native(), size.width, size.height)?;
        let view = View::new(&gpu, text)?;
        self.measure = Some(measure);
        self.graphics = Some((gpu, surface, view));
        self.shown.clear();
        Ok(())
    }

    fn close(&mut self) -> Result<(), Error> {
        if let Some((gpu, surface, view)) = self.graphics.take() {
            gpu.wait()?;
            drop((view, surface));
            // Their pixels went with the GPU.
            self.app.pictures.clear();
        }
        Ok(())
    }
}

impl Application for Window {
    type Error = Error;

    fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), Error> {
        self.open(context)
    }

    fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Error> {
        let (Some(measure), Some(window)) = (&self.measure, context.window) else {
            return Ok(Flow::Continue);
        };
        let input = from_frame_input(context.input, &UiBindings::default());
        let scale = context.scale_factor as f32;
        let seconds = context.elapsed.as_secs_f32();
        let area = viewport((context.size.0, context.size.1));
        self.app.update(&input, area, scale, measure, seconds);
        window.set_cursor_shape(match self.app.ui().cursor_at(input.pointer) {
            CursorHint::Pointer => CursorShape::Pointer,
            _ => CursorShape::Default,
        });
        // Draw only a picture that differs, then sleep until the next one.
        let picture = self.app.ui().paint_list(measure);
        if picture != self.shown {
            self.shown = picture;
            context.request_redraw();
        }
        if let Some(seconds) = self.app.ui().next_change() {
            context.wake_after(Duration::from_secs_f32(seconds.max(1.0 / 60.0)));
        }
        Ok(Flow::Continue)
    }

    fn render(&mut self, _: &mut AppContext<'_>) -> Result<Flow, Error> {
        if let Some((gpu, surface, view)) = &mut self.graphics {
            let app = &mut self.app;
            surface.render(gpu, CompletionPolicy::Poll, |gpu, target| {
                view.draw(gpu, target, app)
            })?;
        }
        Ok(Flow::Continue)
    }

    fn suspended(&mut self, _: &mut AppContext<'_>) -> Result<(), Error> {
        self.close()
    }

    fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), Error> {
        self.app.close();
        self.close()
    }
}

impl DesktopApplication for Window {
    fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), Error> {
        self.open(context)
    }

    fn configure_window(&mut self, window: &mut GameWindow) -> Result<(), Error> {
        let mut bindings = Bindings::default();
        for (name, key) in [
            ("ui_up", Key::ArrowUp),
            ("ui_down", Key::ArrowDown),
            ("ui_next", Key::Tab),
            ("ui_activate", Key::Enter),
            ("ui_cancel", Key::Escape),
        ] {
            bindings.bind(name, Binding::key(key));
        }
        window.input.set_bindings(bindings)?;
        Ok(())
    }

    fn window_event(
        &mut self,
        context: &mut AppContext<'_>,
        event: &WindowEvent,
    ) -> Result<(), Error> {
        if let WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } = event
            && let (Some(window), Some((gpu, surface, view))) = (context.window, &mut self.graphics)
        {
            let size = window.inner_size();
            surface.finish(gpu)?;
            view.state.release_targets(gpu)?;
            surface.resize(size.width, size.height);
            self.shown.clear();
        }
        Ok(())
    }
}

/// Opens the program and returns when the window has closed.
pub fn run(app: App) -> Result<(), Error> {
    let config = WindowConfig {
        title: "Picture Shelf".into(),
        application_id: "quasar-picture-shelf".into(),
        size: (900, 600),
        minimum_size: (420, 300),
        ..WindowConfig::default()
    };
    let window = Window {
        app,
        measure: None,
        graphics: None,
        shown: Vec::new(),
    };
    quasar_app::run(window, AppConfig::for_program(config))
        .map_err(|error| Error(error.to_string()))
}
