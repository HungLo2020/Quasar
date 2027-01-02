//! The program's window, and its picture without one.
use crate::apart::NoteWindow;
use crate::app::App;
use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, WindowKey};
use quasar_desktop::{Appearance, AppearanceWatch, SingleInstance};
use quasar_frame::{
    CompletionPolicy, FrameSurface, Gpu, GraphicsResult, OffscreenTarget, RenderTarget,
};
use quasar_icons::IconSet;
use quasar_input::{Binding, Bindings, Key};
use quasar_render_2d::{Canvas, Color, DisplayOptions, LoadOp, RenderState2D, Textures};
use quasar_text::{FontStack, SystemFonts};
use quasar_ui::{
    CursorHint, PaintCommand, Rect, ShapedTextMeasure, TextRenderer, Ui, UiBindings, UiInput,
    UiRenderer, UiTextStyles, from_frame_input,
};
use quasar_window::clipboard::Clipboard;
use quasar_window::winit::event::WindowEvent;
use quasar_window::{CursorShape, GameWindow, WindowConfig, WindowIcon, WindowPlacement};
use std::cell::RefCell;
use std::path::PathBuf;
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
    std::io::Error,
    quasar_frame::GraphicsError,
    quasar_icons::IconError,
    quasar_input::BindingError,
    quasar_text::TextError,
    quasar_window::DesktopError,
];

/// The program's own icon, for the taskbar.
const LOGO: &[u8] = include_bytes!("../assets/desktop-notes.svg");

/// The desktop's fonts, in its own default family.
fn text(look: &Appearance) -> Result<(ShapedTextMeasure, TextRenderer), Error> {
    let system = SystemFonts::scan();
    let mut fonts = FontStack::new();
    fonts.with_system_fonts(&system);
    let chosen = look
        .font
        .as_ref()
        .and_then(|font| system.find(&font.family));
    let family = chosen
        .or_else(|| system.default_family().map(str::to_owned))
        .ok_or_else(|| Error("no fonts are installed on this computer".into()))?;
    let engine = Rc::new(RefCell::new(fonts.build("en-US")?));
    let renderer = TextRenderer::new(engine, UiTextStyles::new(family), Default::default())?;
    Ok((renderer.measure(), renderer))
}

/// What draws the interface into any target.
struct View {
    state: RenderState2D,
    textures: Textures,
    ui: UiRenderer,
    icons: IconSet,
}

impl View {
    fn new(gpu: &Gpu, text: TextRenderer) -> GraphicsResult<Self> {
        let mut ui = UiRenderer::new();
        ui.enable_text(text);
        Ok(Self {
            state: RenderState2D::new(gpu)?,
            textures: Textures::default(),
            ui,
            icons: IconSet::builtin(),
        })
    }

    fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        ui: &Ui,
    ) -> GraphicsResult<Vec<vulkanic_gal::CommandBuffer>> {
        self.ui
            .prepare_text(&mut self.state, gpu, &mut self.textures, ui)?;
        self.ui.prepare_icons(
            &mut self.state,
            gpu,
            &mut self.textures,
            ui,
            &mut self.icons,
        )?;
        let mut canvas = Canvas::new(target.width, target.height)
            .map_err(|error| quasar_frame::error(error.to_string()))?;
        let back = ui.theme().background;
        canvas.clear = Color([back.r, back.g, back.b, 255]);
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

/// Draws the interface once without a window.
pub fn screenshot(
    app: &mut App,
    size: (u32, u32),
    scale: f32,
    file: &std::path::Path,
) -> Result<(), Error> {
    let (measure, text) = text(&Appearance::default())?;
    let gpu = Gpu::headless()?;
    let viewport = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    app.update(&Default::default(), viewport, scale, &measure, 0.0);
    let mut view = View::new(&gpu, text)?;
    let target = OffscreenTarget::new(&gpu, size.0, size.1)?;
    let report = target.render(&gpu, |gpu, target| view.draw(gpu, target, app.ui()))?;
    quasar_frame::Image::new(size.0, size.1, report.rgba)?.write_png(file)?;
    Ok(())
}

/// `--measure`: how much an untouched window costs.
struct Measure {
    started: Instant,
    /// When the first picture was shown.
    shown: Option<Instant>,
    seconds: f32,
    quiet: Option<Quiet>,
}

/// The counters when the measured time began.
struct Quiet {
    since: Instant,
    frames: u32,
    pictures: u32,
    processor: Duration,
}

/// Start-up work is over this long after the first picture.
const SETTLE: Duration = Duration::from_millis(1000);

impl Measure {
    /// Prints the numbers and returns true once the time is up.
    fn done(&mut self, frames: u32, pictures: u32, context: &AppContext<'_>) -> bool {
        if pictures == 0 {
            return false;
        }
        let Some(quiet) = &self.quiet else {
            // Counted from the first picture: a slow start must not end up in
            // the quiet time.
            let shown = self.shown.get_or_insert_with(Instant::now).elapsed();
            if shown < SETTLE {
                context.wake_after(SETTLE.saturating_sub(shown));
                return false;
            }
            self.quiet = Some(Quiet {
                since: Instant::now(),
                frames,
                pictures,
                processor: processor_time().unwrap_or_default(),
            });
            context.wake_after(Duration::from_secs_f32(self.seconds));
            return false;
        };
        let left = Duration::from_secs_f32(self.seconds).saturating_sub(quiet.since.elapsed());
        if !left.is_zero() {
            context.wake_after(left);
            return false;
        }
        println!(
            "idle_frames={} idle_pictures={}",
            frames - quiet.frames,
            pictures - quiet.pictures
        );
        if let Some(now) = processor_time() {
            let used = (now - quiet.processor).as_secs_f64();
            let percent = 100.0 * used / quiet.since.elapsed().as_secs_f64();
            println!("idle_cpu_percent={percent:.2}");
        }
        if let Some(bytes) = memory() {
            println!("idle_rss_mb={:.1}", bytes as f64 / 1_048_576.0);
        }
        if let Ok(bytes) = std::env::current_exe().and_then(|p| p.metadata()) {
            println!("program_mb={:.1}", bytes.len() as f64 / 1_048_576.0);
        }
        true
    }
}

/// Processor time of the whole process so far (Linux).
fn processor_time() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // After the name, which may hold spaces: state is field 3 and the user
    // and system time are fields 14 and 15, in hundredths of a second.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let ticks = |i: usize| fields.get(i)?.parse::<u64>().ok();
    Some(Duration::from_millis((ticks(11)? + ticks(12)?) * 10))
}

/// Bytes of memory in use now (Linux).
fn memory() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    let kilobytes: u64 = line.trim().strip_suffix(" kB")?.parse().ok()?;
    Some(kilobytes * 1024)
}

pub struct Options {
    /// Where the window's size is remembered.
    pub placement: PathBuf,
    pub settings: PathBuf,
    pub started: Instant,
    /// Where later launches hand over their files.
    pub instance: Option<SingleInstance>,
    /// Measure for this many seconds, print and quit.
    pub measure: Option<f32>,
}

/// The window of a single note.
struct Apart {
    key: WindowKey,
    note: u64,
    graphics: Option<(FrameSurface, View)>,
    shown: Vec<PaintCommand>,
}

struct Window {
    app: App,
    watch: Option<AppearanceWatch>,
    measure: Option<ShapedTextMeasure>,
    graphics: Option<(Gpu, FrameSurface, View)>,
    /// The picture on screen.
    shown: Vec<PaintCommand>,
    apart: Vec<Apart>,
    placement: PathBuf,
    settings: PathBuf,
    instance: Option<SingleInstance>,
    frames: u32,
    pictures: u32,
    measuring: Option<Measure>,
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
        self.app.window_name = window.portal_parent();
        if let Some(instance) = &self.instance {
            let wake = context.wake_handle();
            instance.on_launch(move || wake.wake());
        }
        let wake = context.wake_handle();
        let watch = AppearanceWatch::start(move || wake.wake());
        let look = watch.now();
        self.watch = Some(watch);
        self.look(window, look.clone());
        let size = window.inner_size();
        let (measure, text) = text(&look)?;
        let (gpu, surface) =
            FrameSurface::for_window(window.shared_native(), size.width, size.height)?;
        let view = View::new(&gpu, text)?;
        self.measure = Some(measure);
        self.graphics = Some((gpu, surface, view));
        self.shown.clear();
        Ok(())
    }

    /// Dark or light: from the portal on Linux, from the window elsewhere.
    fn look(&mut self, window: &GameWindow, mut look: Appearance) {
        if look.scheme.is_none() {
            look.scheme = window.dark().map(|dark| match dark {
                true => quasar_desktop::ColorScheme::Dark,
                false => quasar_desktop::ColorScheme::Light,
            });
        }
        self.app.set_appearance(look);
    }

    /// Opens a window for each note that needs one, and runs their frames.
    fn note_windows(&mut self, context: &mut AppContext<'_>, measure: &ShapedTextMeasure) {
        for window in &mut self.app.apart {
            if self.apart.iter().any(|open| open.note == window.note) {
                continue;
            }
            let config = WindowConfig {
                title: window.title().to_owned(),
                application_id: "quasar-desktop-notes".into(),
                size: (520, 420),
                minimum_size: (380, 240),
                ..WindowConfig::default()
            };
            let Some(key) = context.open_window(config) else {
                continue;
            };
            let clipboard = SystemClipboard(Clipboard::new());
            window.ui_mut().set_clipboard(Box::new(clipboard));
            self.apart.push(Apart {
                key,
                note: window.note,
                graphics: None,
                shown: Vec::new(),
            });
        }
        let theme = self.app.theme();
        let look = (&theme, self.app.settings.text_size as f32);
        let seconds = context.elapsed.as_secs_f32();
        for open in &mut self.apart {
            let (Some(native), Some(keyboard)) = (
                context.secondary_window(open.key),
                context.window_input(open.key),
            ) else {
                continue;
            };
            let Some(note) = note_window(&mut self.app, open.note) else {
                continue;
            };
            let input = from_frame_input(keyboard, &UiBindings::default());
            let size = native.inner_size();
            let room = Rect::new(0.0, 0.0, size.width as f32, size.height as f32);
            let scale = native.native().scale_factor() as f32;
            let title = note.title().to_owned();
            let frame = note.update(&input, look, room, scale, measure, seconds);
            for command in note.keys().pressed(keyboard, &frame, &[]) {
                note.act(&command);
            }
            if self.app.answer_window(open.note) {
                context.close_window(open.key);
            }
            let Some(note) = note_window(&mut self.app, open.note) else {
                continue;
            };
            note.refresh(look, room, scale, measure);
            if note.title() != title {
                native.native().set_title(note.title());
            }
            native.set_cursor_shape(cursor(note.ui(), &input));
            let picture = note.ui().paint_list(measure);
            if picture != open.shown {
                open.shown = picture;
                context.request_redraw();
            }
            if let Some(seconds) = note.ui().next_change() {
                context.wake_after(next_frame(seconds));
            }
        }
    }

    fn remember(&self, window: &GameWindow) -> Result<(), Error> {
        quasar_storage::write_json(&self.placement, &window.placement())?;
        quasar_storage::write_json(&self.settings, &self.app.settings)?;
        Ok(())
    }

    fn close(&mut self) -> Result<(), Error> {
        self.apart.clear();
        if let Some((gpu, surface, view)) = self.graphics.take() {
            gpu.wait()?;
            drop((view, surface));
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
        let measure = measure.clone();
        self.frames += 1;
        if let Some(look) = self.watch.as_ref().and_then(|watch| watch.take_change()) {
            self.look(window, look);
        }
        for launch in self.instance.iter().flat_map(SingleInstance::launches) {
            let files: Vec<_> = launch.arguments.iter().map(|a| launch.path(a)).collect();
            if !files.is_empty() {
                self.app.import(&files);
            }
            window.bring_forward(launch.token.as_deref());
        }
        for drop in context.input.take_dropped_files() {
            self.app.import(&drop.paths);
        }
        self.app.hover_files(context.input.hovered_files().len());
        let input = from_frame_input(context.input, &UiBindings::default());
        let viewport = Rect::new(0.0, 0.0, context.size.0 as f32, context.size.1 as f32);
        let scale = context.scale_factor as f32;
        // All of the time slept, or the caret would blink too slowly.
        let seconds = context.elapsed.as_secs_f32();
        let frame = (self.app).update(&input, viewport, scale, &measure, seconds);
        // The interface has had its keys; the rest may be commands.
        for command in self.app.keys().pressed(context.input, &frame, &[]) {
            self.app.act(&command);
        }
        self.note_windows(context, &measure);
        self.app.refresh(viewport, scale, &measure);
        window.set_cursor_shape(cursor(self.app.ui(), &input));
        // Draw only a picture that differs, then sleep until the next one.
        let picture = self.app.ui().paint_list(&measure);
        if picture != self.shown {
            self.shown = picture;
            context.request_redraw();
        }
        if let Some(seconds) = self.app.ui().next_change() {
            context.wake_after(next_frame(seconds));
        }
        let measured = self
            .measuring
            .as_mut()
            .is_some_and(|measure| measure.done(self.frames, self.pictures, context));
        if self.app.quit || measured {
            self.remember(window)?;
            return Ok(Flow::Exit);
        }
        Ok(Flow::Continue)
    }

    fn render(&mut self, _: &mut AppContext<'_>) -> Result<Flow, Error> {
        let Some((gpu, surface, view)) = &mut self.graphics else {
            return Ok(Flow::Continue);
        };
        let ui = self.app.ui();
        surface.render(gpu, CompletionPolicy::Poll, |gpu, target| {
            view.draw(gpu, target, ui)
        })?;
        for open in &mut self.apart {
            let mut notes = self.app.apart.iter();
            if let Some((surface, view)) = &mut open.graphics
                && let Some(note) = notes.find(|note| note.note == open.note)
            {
                surface.render(gpu, CompletionPolicy::Poll, |gpu, target| {
                    view.draw(gpu, target, note.ui())
                })?;
            }
        }
        self.pictures += 1;
        if self.pictures == 1
            && let Some(measuring) = &self.measuring
        {
            let info = gpu.adapter.get_info();
            println!("device: {} ({:?})", info.name, info.backend);
            println!("startup_ms={}", measuring.started.elapsed().as_millis());
        }
        Ok(Flow::Continue)
    }

    fn suspended(&mut self, _: &mut AppContext<'_>) -> Result<(), Error> {
        self.close()
    }

    fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), Error> {
        self.close()
    }
}

impl DesktopApplication for Window {
    /// The button in the title bar saves too, and asks when that fails.
    fn close_requested(&mut self, context: &mut AppContext<'_>) -> Result<bool, Error> {
        self.app.act("quit");
        if let (true, Some(window)) = (self.app.quit, context.window) {
            self.remember(window)?;
        }
        context.wake_after(Duration::ZERO);
        Ok(self.app.quit)
    }

    fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), Error> {
        self.open(context)
    }

    fn configure_window(&mut self, window: &mut GameWindow) -> Result<(), Error> {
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
        window.input.set_bindings(bindings)?;
        Ok(())
    }

    fn window_opened(&mut self, context: &mut AppContext<'_>, key: WindowKey) -> Result<(), Error> {
        let open = self.apart.iter_mut().find(|open| open.key == key);
        if let (Some(open), Some(window), Some((gpu, ..))) =
            (open, context.secondary_window(key), &self.graphics)
        {
            let size = window.inner_size();
            let native = window.shared_native();
            let surface = FrameSurface::for_window_on(gpu, native, size.width, size.height)?;
            let look = self.watch.as_ref().map(AppearanceWatch::now);
            let (_, text) = text(&look.unwrap_or_default())?;
            open.graphics = Some((surface, View::new(gpu, text)?));
        }
        Ok(())
    }

    /// Asks in the window first when its text is not saved.
    fn window_close_requested(
        &mut self,
        _: &mut AppContext<'_>,
        key: WindowKey,
    ) -> Result<bool, Error> {
        let open = self.apart.iter().find(|open| open.key == key);
        let note = open.and_then(|open| note_window(&mut self.app, open.note));
        Ok(note.is_none_or(NoteWindow::close))
    }

    fn window_closing(&mut self, _: &mut AppContext<'_>, key: WindowKey) -> Result<(), Error> {
        if let Some(index) = self.apart.iter().position(|open| open.key == key) {
            let open = self.apart.remove(index);
            if let Some((gpu, ..)) = &self.graphics {
                gpu.wait()?;
            }
            self.app.window_closed(open.note);
        }
        Ok(())
    }

    fn secondary_window_event(
        &mut self,
        context: &mut AppContext<'_>,
        key: WindowKey,
        event: &WindowEvent,
    ) -> Result<(), Error> {
        let resized = matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        );
        let open = self.apart.iter_mut().find(|open| open.key == key);
        if let (true, Some(open), Some(window), Some((gpu, ..))) =
            (resized, open, context.secondary_window(key), &self.graphics)
            && let Some((surface, view)) = &mut open.graphics
        {
            let size = window.inner_size();
            surface.finish(gpu)?;
            view.state.release_targets(gpu)?;
            surface.resize(size.width, size.height);
            open.shown.clear();
        }
        Ok(())
    }

    fn window_event(
        &mut self,
        context: &mut AppContext<'_>,
        event: &WindowEvent,
    ) -> Result<(), Error> {
        match event {
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                if let (Some(window), Some((gpu, surface, view))) =
                    (context.window, &mut self.graphics)
                {
                    let size = window.inner_size();
                    surface.finish(gpu)?;
                    view.state.release_targets(gpu)?;
                    surface.resize(size.width, size.height);
                    self.shown.clear();
                }
            }
            WindowEvent::ThemeChanged(_) => {
                if let (Some(window), Some(watch)) = (context.window, &self.watch) {
                    self.look(window, watch.now());
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn note_window(app: &mut App, note: u64) -> Option<&mut NoteWindow> {
    app.apart.iter_mut().find(|window| window.note == note)
}

fn cursor(ui: &Ui, input: &UiInput) -> CursorShape {
    match ui.cursor_at(input.pointer) {
        CursorHint::Pointer => CursorShape::Pointer,
        CursorHint::Text => CursorShape::Text,
        _ => CursorShape::Default,
    }
}

fn next_frame(seconds: f32) -> Duration {
    Duration::from_secs_f32(seconds.max(1.0 / 60.0))
}

struct SystemClipboard(Clipboard);

impl quasar_ui::Clipboard for SystemClipboard {
    fn get(&mut self) -> Option<String> {
        self.0.get_text()
    }
    fn set(&mut self, text: String) {
        self.0.set_text(text);
    }
}

/// Opens the program and returns when the window has closed.
pub fn run(mut app: App, options: Options) -> Result<(), Error> {
    app.ui_mut()
        .set_clipboard(Box::new(SystemClipboard(Clipboard::new())));
    let placement: WindowPlacement =
        quasar_storage::read_json(&options.placement)?.unwrap_or_default();
    let mut icons = IconSet::empty();
    icons.add_svg("logo", LOGO)?;
    let logo = icons
        .render("logo", 64)
        .ok_or_else(|| Error("the icon cannot be drawn".into()))?;
    let config = WindowConfig {
        title: "Desktop Notes".into(),
        application_id: "quasar-desktop-notes".into(),
        size: (900, 600),
        minimum_size: (520, 320),
        icon: Some(WindowIcon::from_rgba(
            logo.size,
            logo.size,
            logo.rgba.clone(),
        )?),
        ..WindowConfig::default()
    };
    let window = Window {
        app,
        watch: None,
        measure: None,
        graphics: None,
        shown: Vec::new(),
        apart: Vec::new(),
        placement: options.placement,
        settings: options.settings,
        instance: options.instance,
        frames: 0,
        pictures: 0,
        measuring: options.measure.map(|seconds| Measure {
            started: options.started,
            shown: None,
            seconds,
            quiet: None,
        }),
    };
    let config = AppConfig::for_program(config.with_placement(&placement));
    quasar_app::run(window, config).map_err(|error| Error(error.to_string()))
}
