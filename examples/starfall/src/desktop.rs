//! Native window, GAL and audio lifecycle.

use quasar_app::{AppConfig, Flow, RenderPolicy, TimingConfig};
use quasar_audio::{AudioEngine, EngineConfig, PlaybackConfig};
use quasar_core::FixedStepConfig;
use quasar_diagnostics::{Diagnostics, Field, Level as LogLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{CompletionPolicy, FrameSurface, Gpu};
use quasar_input::{Binding, Bindings, FrameInput, GamepadButton, Key};
use quasar_profile::{FrameProfiler, FrameSample};
use quasar_runtime::{
    ActionBindings, AppExit, Clock, FixedTick, Input as FrameActions, InputSchedule, PrimaryWindow,
    Render, Shutdown, Suspend, WindowEvents, WindowRequests, WindowSize, WindowState, run_windowed,
};
use quasar_text::{FontData, FontStack};
use quasar_ui::{
    Edges, Layer, LayoutItem, PanelLayout, Rect, ShapedTextMeasure, StackDirection, TextRenderer,
    TextRendererOptions, UiBindings, UiTextStyles, Widget, from_frame_input,
};
use quasar_window::winit::window::Window;
use quasar_window::{DesktopConfig, WindowConfig, winit::event::WindowEvent};
use starfall::{
    content::SoundBank,
    content::TextureData,
    menu::{Menu, MenuAction, Options},
    render::Graphics,
    session::{GameSession, StepResult},
    settings::GameSettings,
    world::{GameError, GameEvent, GameInput},
};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use vulkanic_gal::PresentMode;

/// Game actions plus UI navigation actions installed on one input state.
fn desktop_bindings(game: &Bindings) -> Result<Bindings, GameError> {
    let mut bindings = game.clone();
    bindings
        .bind("ui_up", Binding::key(Key::ArrowUp))
        .bind("ui_down", Binding::key(Key::ArrowDown))
        .bind("ui_left", Binding::key(Key::ArrowLeft))
        .bind("ui_right", Binding::key(Key::ArrowRight))
        .bind("ui_next", Binding::key(Key::Tab))
        .bind("ui_previous", Binding::key(Key::ArrowUp))
        .bind("ui_activate", Binding::key(Key::Enter))
        .bind("ui_cancel", Binding::key(Key::Escape))
        .bind("ui_up", Binding::gamepad_button(GamepadButton::DPadUp))
        .bind("ui_down", Binding::gamepad_button(GamepadButton::DPadDown))
        .bind("ui_left", Binding::gamepad_button(GamepadButton::DPadLeft))
        .bind(
            "ui_right",
            Binding::gamepad_button(GamepadButton::DPadRight),
        )
        .bind("ui_activate", Binding::gamepad_button(GamepadButton::South))
        .bind("ui_cancel", Binding::gamepad_button(GamepadButton::East));
    Ok(bindings)
}

fn build_text(settings: &GameSettings) -> Result<(ShapedTextMeasure, TextRenderer), GameError> {
    let fonts = settings.assets_root.join("fonts");
    let mut stack = FontStack::new();
    for (name, license) in [
        ("DejaVuSans.ttf", "Bitstream Vera / public-domain changes"),
        (
            "DejaVuSans-Bold.ttf",
            "Bitstream Vera / public-domain changes",
        ),
        (
            "NotoSansDevanagari-Regular.ttf",
            "SIL Open Font License 1.1",
        ),
    ] {
        let path = fonts.join(name);
        let bytes = std::fs::read(&path)
            .map_err(|error| GameError::invalid(format!("{}: {error}", path.display())))?;
        stack.add_font(FontData::new(name, bytes).with_license(license));
    }
    stack.with_default_family("DejaVu Sans");
    let engine = stack
        .build("en-US")
        .map_err(|error| GameError::invalid(format!("font system: {error}")))?;
    let engine = Rc::new(RefCell::new(engine));
    let styles = UiTextStyles::new("DejaVu Sans");
    let renderer = TextRenderer::new(engine, styles, TextRendererOptions::default())
        .map_err(|error| GameError::invalid(format!("text renderer: {error}")))?;
    let measure = renderer.measure();
    Ok((measure, renderer))
}

pub fn run(settings: GameSettings, diagnostics: Diagnostics) -> Result<(), GameError> {
    let mut settings = settings;
    let saved = Options::load_default();
    if let Some(saved) = &saved {
        settings.fullscreen = saved.fullscreen;
        settings.audio_volume = saved.volume;
        settings.mouse_sensitivity = saved.sensitivity;
    }
    let config = AppConfig {
        window: WindowConfig {
            title: settings.window_title.clone(),
            application_id: "starfall".into(),
            size: (settings.window_width, settings.window_height),
            minimum_size: (640, 360),
            fullscreen: settings.fullscreen,
            resizable: true,
        },
        desktop: DesktopConfig::for_application("starfall"),
        timing: TimingConfig::Fixed(FixedStepConfig::for_rate(60.0, 8)),
        render: RenderPolicy::EveryFrame,
        max_frame_wait: Duration::from_millis(16),
        frame_interval: None,
        pacing: quasar_app::FramePacing::Wait,
        desktop_errors: Default::default(),
    };
    let initial = saved.unwrap_or(Options {
        fullscreen: settings.fullscreen,
        volume: settings.audio_volume,
        sensitivity: settings.mouse_sensitivity,
        player_name: "Pilot".into(),
        language: "en".into(),
    });
    let (text_measure, text_renderer) = build_text(&settings)?;
    let mut app = crate::build_app(settings.clone())?;
    let loaded = app.world().resource::<crate::Loaded>();
    let texture = loaded.content.texture.clone();
    let sounds = loaded.content.sounds.clone();
    let mut starfall =
        StarfallApp::new(settings, diagnostics, initial, text_measure, text_renderer);
    starfall.texture = Some(texture);
    starfall.sounds = Some(sounds);
    let capture = !starfall.menu.is_open();
    starfall.cursor_captured = capture;
    app.insert_resource(ActionBindings::new(desktop_bindings(
        &starfall.game_bindings,
    )?));
    app.world_mut().insert_non_send(starfall);
    app.add_systems(InputSchedule, route_input)
        .add_systems(FixedTick, tick)
        .add_systems(Render, render)
        .add_systems(Suspend, |world: &mut World| {
            with_app(world, |app, _| app.release_graphics());
        })
        .add_systems(Shutdown, |world: &mut World| {
            with_app(world, |app, _| -> Result<(), GameError> {
                app.release_graphics()?;
                app.write_outputs();
                Ok(())
            });
        });
    app.insert_resource(WindowRequests {
        ime_allowed: Some(true),
        cursor_capture: Some(capture),
        ..WindowRequests::default()
    });
    run_windowed(app, config)
        .map(|_| ())
        .map_err(|error| GameError::invalid(error.to_string()))
}

/// What the desktop systems read and change besides the game itself.
struct Ctx<'a> {
    input: &'a mut FrameInput,
    requests: &'a mut WindowRequests,
    size: (u32, u32),
    scale_factor: f64,
    elapsed: Duration,
    interpolation: f64,
    focus_changed: Option<bool>,
    window: Option<Arc<Window>>,
}

/// Runs `f` on the desktop state with the session resource, the frame's
/// input and window requests lent to it. Errors stop the app.
fn with_app<T>(
    world: &mut World,
    f: impl FnOnce(&mut StarfallApp, &mut Ctx<'_>) -> Result<T, GameError>,
) -> Option<T> {
    let mut app = world.remove_non_send::<StarfallApp>()?;
    app.session = world
        .remove_resource::<crate::Session>()
        .map(|session| session.0);
    let mut input = std::mem::take(&mut world.resource_mut::<FrameActions>().0);
    let mut requests = std::mem::take(&mut *world.resource_mut::<WindowRequests>());
    let size = world
        .get_resource::<WindowSize>()
        .copied()
        .unwrap_or_default();
    let state = world
        .get_resource::<WindowState>()
        .copied()
        .unwrap_or_default();
    let mut ctx = Ctx {
        input: &mut input,
        requests: &mut requests,
        size: (size.width, size.height),
        scale_factor: size.scale_factor,
        elapsed: world.resource::<quasar_runtime::FrameTime>().delta,
        interpolation: world.resource::<Clock>().interpolation(),
        focus_changed: state.focus_changed,
        window: world.get_resource::<PrimaryWindow>().map(|w| w.0.clone()),
    };
    let result = f(&mut app, &mut ctx);
    world.resource_mut::<FrameActions>().0 = input;
    *world.resource_mut::<WindowRequests>() = requests;
    if let Some(bindings) = app.pending_bindings.take() {
        world.resource_mut::<ActionBindings>().set(bindings);
    }
    if let Some(session) = app.session.take() {
        world.insert_resource(crate::Session(session));
    }
    world.insert_non_send(app);
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            world.resource_mut::<AppExit>().fail(error);
            None
        }
    }
}

fn flow(world: &mut World, flow: Option<Flow>) {
    if flow == Some(Flow::Exit) {
        world.resource_mut::<AppExit>().request(0);
    }
}

/// Start of every frame, before ticks: window events, menus, console and
/// pause routing (they consume input the simulation must not see).
fn route_input(world: &mut World) {
    let events = std::mem::take(&mut world.resource_mut::<WindowEvents>().0);
    let result = with_app(world, |app, ctx| {
        for event in &events {
            app.window_event(ctx, event);
        }
        app.frame_update(ctx)
    });
    flow(world, result);
}

fn tick(world: &mut World) {
    let result = with_app(world, |app, ctx| app.tick(ctx));
    flow(world, result);
}

fn render(world: &mut World) {
    with_app(world, |app, ctx| {
        if let Some(window) = ctx.window.clone() {
            app.initialize(&window)?;
        }
        app.render(ctx)
    });
}

struct StarfallApp {
    settings: GameSettings,
    diagnostics: Diagnostics,
    session: Option<GameSession>,
    graphics: Option<Graphics>,
    surface: Option<FrameSurface>,
    gal: Option<Gpu>,
    audio: Option<AudioEngine>,
    sounds: Option<SoundBank>,
    texture: Option<TextureData>,
    profiler: FrameProfiler,
    frames: u64,
    samples: u64,
    exit_after_render: bool,
    recorded_written: bool,
    menu: Menu,
    interactive: bool,
    playing: bool,
    cursor_captured: bool,
    text_measure: ShapedTextMeasure,
    text_renderer: Option<TextRenderer>,
    player_name: String,
    /// Game actions as rebound on the controls screen.
    game_bindings: Bindings,
    pending_bindings: Option<Bindings>,
    /// Hit-stop, camera shake and render interpolation.
    feel: starfall::feel::Feel,
    interpolation: f32,
    /// Developer console (backquote), with its own per-frame UI.
    console: Option<quasar_ui::console::Console>,
    console_ui: Option<quasar_ui::Ui>,
    console_commands: quasar_ui::console::CommandSet<starfall::console::ConsoleState>,
}
impl StarfallApp {
    fn new(
        settings: GameSettings,
        diagnostics: Diagnostics,
        initial_options: Options,
        text_measure: ShapedTextMeasure,
        text_renderer: TextRenderer,
    ) -> Self {
        let profiler = FrameProfiler::new(settings.profile_capacity);
        let interactive = !settings.headless
            && !settings.benchmark
            && settings.replay.is_none()
            && !settings.autoplay;
        let player_name = initial_options.player_name.clone();
        let mut menu = Menu::new(initial_options);
        let defaults = settings.controls.bindings().unwrap_or_default();
        let game_bindings =
            match quasar_ui::load_bindings(starfall::menu::controls_path(), &defaults) {
                Ok(bindings) => bindings,
                Err(error) => {
                    diagnostics.event_with(
                        LogLevel::Warn,
                        "starfall.settings",
                        "controls_load_failed",
                        [Field::new("error", error.to_string())],
                    );
                    defaults.clone()
                }
            };
        menu.set_bindings(game_bindings.clone(), defaults);
        if interactive {
            menu.open_main();
        }
        Self {
            settings,
            diagnostics,
            session: None,
            graphics: None,
            surface: None,
            gal: None,
            audio: None,
            sounds: None,
            texture: None,
            profiler,
            frames: 0,
            samples: 0,
            exit_after_render: false,
            recorded_written: false,
            menu,
            interactive,
            playing: !interactive,
            cursor_captured: false,
            text_measure,
            text_renderer: Some(text_renderer),
            player_name,
            game_bindings,
            pending_bindings: None,
            feel: starfall::feel::Feel::new(),
            interpolation: 0.0,
            console: None,
            console_ui: None,
            console_commands: starfall::console::commands(),
        }
    }
    /// Creates the GPU surface, renderers and audio once a window exists.
    fn initialize(&mut self, window: &Arc<Window>) -> Result<(), GameError> {
        if self.graphics.is_some() {
            return Ok(());
        }
        let size = window.inner_size();
        let (gal, mut surface) = FrameSurface::for_window(window.clone(), size.width, size.height)
            .map_err(|e| GameError::invalid(format!("create graphics: {e}")))?;
        surface.config.present_mode = if self.settings.benchmark {
            PresentMode::AutoNoVsync
        } else {
            PresentMode::AutoVsync
        };
        surface
            .reconfigure(&gal)
            .map_err(|e| GameError::invalid(e.to_string()))?;

        let texture = self
            .texture
            .as_ref()
            .ok_or_else(|| GameError::invalid("content texture missing"))?;
        let mut graphics = Graphics::new(&gal, texture)
            .map_err(|error| GameError::invalid(format!("create renderers: {error}")))?;
        if let Some(text) = self.text_renderer.take() {
            graphics.enable_text(text);
        }
        self.surface = Some(surface);
        self.graphics = Some(graphics);
        gal.set_gpu_timestamps(self.settings.benchmark);
        self.gal = Some(gal);
        if self.settings.audio_enabled && self.audio.is_none() {
            match AudioEngine::open(
                self.settings.audio_device.as_deref(),
                EngineConfig::default(),
            ) {
                Ok(mut engine) => {
                    engine.set_diagnostics(Some(self.diagnostics.clone()));
                    let _ = engine.set_master_volume(self.settings.audio_volume);
                    self.audio = Some(engine);
                    self.diagnostics.event_with(
                        LogLevel::Info,
                        "starfall.audio",
                        "ready",
                        [Field::new("volume", f64::from(self.settings.audio_volume))],
                    );
                }
                Err(error) => {
                    self.diagnostics.event_with(
                        LogLevel::Warn,
                        "starfall.audio",
                        "unavailable",
                        [Field::new("error", error.to_string())],
                    );
                }
            }
        }
        self.diagnostics.event_with(
            LogLevel::Info,
            "starfall.app",
            "initialized",
            [
                Field::new("width", u64::from(size.width)),
                Field::new("height", u64::from(size.height)),
                Field::new(
                    "replay",
                    self.session.as_ref().is_some_and(GameSession::is_replay),
                ),
            ],
        );
        Ok(())
    }
    fn frame_update(&mut self, context: &mut Ctx<'_>) -> Result<Flow, GameError> {
        if self.exit_after_render {
            return Ok(Flow::Exit);
        }
        // `elapsed` is the wall time since the previous frame.
        let dt = context.elapsed.as_secs_f32();
        if !self.menu.is_open() {
            self.feel.frame(dt.min(0.1));
        }
        if context.focus_changed == Some(false)
            && self.interactive
            && self.playing
            && !self.menu.is_open()
        {
            self.playing = false;
            self.menu.open_pause();
            self.set_cursor_capture(context.requests, false);
            context.input.consume_all();
            return Ok(Flow::Continue);
        }
        if self.menu.is_open() {
            let viewport = Rect::new(0.0, 0.0, context.size.0 as f32, context.size.1 as f32);
            let scale = context.scale_factor.max(0.5) as f32;
            let action = if self.menu.is_capturing() {
                // A controls row waits for a key (or, for analogue rows, a
                // stick): offer raw presses and axes instead of navigation.
                let axes = quasar_input::GamepadAxis::ALL
                    .map(|axis| (axis, context.input.gamepad_axis(axis)));
                match self.menu.capture(&context.input.pressed_buttons())? {
                    MenuAction::None => self.menu.capture_axes(&axes)?,
                    action => action,
                }
            } else {
                let input = from_frame_input(context.input, &UiBindings::default());
                self.menu.update(
                    &input,
                    viewport,
                    scale,
                    &self.text_measure,
                    context.elapsed.as_secs_f32(),
                )?
            };
            context.input.consume_all();
            if let Some(flow) = self.apply_menu_action(action, context.requests)? {
                return Ok(flow);
            }
            return Ok(Flow::Continue);
        }
        if self.interactive && self.playing && context.input.pressed(Key::Backquote) {
            self.console = match self.console.take() {
                Some(_) => None,
                None => {
                    let mut console = quasar_ui::console::Console::new();
                    console.print(
                        "Developer console. Tab completes; /help lists commands.",
                        quasar_ui::console::LogKind::Info,
                    );
                    Some(console)
                }
            };
            context.input.consume_all();
            return Ok(Flow::Continue);
        }
        if let Some(console) = &mut self.console {
            let input = from_frame_input(context.input, &UiBindings::default());
            let state = starfall::console::ConsoleState {
                volume: self.settings.audio_volume,
                shake: 1.0,
                hit_stop: self.feel.hit_stop.enabled(),
            };
            let outcome =
                console.handle(&self.console_commands, &state, &input, &self.text_measure);
            context.input.consume_all();
            match outcome {
                quasar_ui::console::ConsoleOutcome::Close => self.console = None,
                quasar_ui::console::ConsoleOutcome::Command(matched) => {
                    use starfall::console::ConsoleCommand;
                    match starfall::console::interpret(&matched) {
                        ConsoleCommand::Help => {
                            for line in self.console_commands.help() {
                                console.print(line, quasar_ui::console::LogKind::Info);
                            }
                        }
                        ConsoleCommand::Restart => {
                            console.print("Restarting.", quasar_ui::console::LogKind::Info);
                            self.restart_session()?;
                        }
                        ConsoleCommand::Volume(volume) => {
                            self.settings.audio_volume = volume;
                            if let Some(audio) = &self.audio {
                                let _ = audio.set_master_volume(volume);
                            }
                        }
                        ConsoleCommand::Shake(scale) => self.feel.shake.set_scale(scale),
                        ConsoleCommand::HitStop(on) => self.feel.hit_stop.set_enabled(on),
                    }
                }
                quasar_ui::console::ConsoleOutcome::None => {}
            }
            // Rebuild the overlay for this frame (the console owns its state).
            if let Some(console) = &self.console {
                let mut ui = quasar_ui::Ui::new(quasar_ui::Theme::modern());
                let root = ui.add_root(
                    Widget::Panel {
                        layout: PanelLayout::Stack {
                            direction: StackDirection::Vertical,
                            gap: 0.0,
                        },
                        padding: Edges::all(12.0),
                        clip: false,
                        scrollable: false,
                    },
                    LayoutItem::fill(),
                    Layer::Overlay,
                    false,
                );
                ui.set_style(root, Some(quasar_ui::NodeStyle::transparent()))
                    .map_err(|e| GameError::invalid(e.to_string()))?;
                console
                    .build(&mut ui, root, &self.text_measure)
                    .map_err(|e| GameError::invalid(e.to_string()))?;
                let viewport = Rect::new(0.0, 0.0, context.size.0 as f32, context.size.1 as f32);
                let scale = context.scale_factor.max(0.5) as f32;
                ui.layout(viewport, scale, Edges::ZERO, &self.text_measure);
                self.console_ui = Some(ui);
            } else {
                self.console_ui = None;
            }
            return Ok(Flow::Continue);
        }
        self.console_ui = None;
        if self.interactive && context.input.pressed(Key::Escape) {
            self.playing = false;
            self.menu.open_pause();
            self.set_cursor_capture(context.requests, false);
            context.input.consume_all();
            return Ok(Flow::Continue);
        }
        Ok(Flow::Continue)
    }

    fn tick(&mut self, context: &mut Ctx<'_>) -> Result<Flow, GameError> {
        if self.exit_after_render {
            return Ok(Flow::Exit);
        }
        if self.menu.is_open() || self.console.is_some() {
            return Ok(Flow::Deferred);
        }
        // Hit-stop: hold the simulation for a beat (interactive play only,
        // so headless runs and recordings are unchanged).
        if self.interactive && self.feel.frozen() {
            return Ok(Flow::Deferred);
        }
        let Some(session) = &mut self.session else {
            return Ok(Flow::Continue);
        };
        self.feel.record(session.world());
        if session.is_replay() {
            if session.step(GameInput::default())? == StepResult::Exhausted {
                self.diagnostics
                    .event(LogLevel::Info, "starfall.replay", "complete");
                return Ok(Flow::Exit);
            }
        } else if self.playing {
            if self.settings.controls.quit_requested(context.input) {
                return Ok(Flow::Exit);
            }
            let input = if self.settings.autoplay {
                starfall::world::autoplay_input(session.world())
            } else {
                self.settings.input(context.input)
            };
            session.step(input)?;
        }
        let events = session.world().events.clone();
        if self.interactive {
            self.feel.on_events(&events);
        }
        self.play_events(&events);
        Ok(Flow::Continue)
    }

    fn apply_menu_action(
        &mut self,
        action: MenuAction,
        window: &mut WindowRequests,
    ) -> Result<Option<Flow>, GameError> {
        match action {
            MenuAction::None => {}
            MenuAction::Start | MenuAction::Resume => {
                self.playing = true;
                self.menu.close();
                self.set_cursor_capture(window, true);
            }
            MenuAction::Restart => {
                self.playing = true;
                self.menu.close();
                self.set_cursor_capture(window, true);
                self.restart_session()?;
            }
            MenuAction::QuitToMenu => {
                self.playing = false;
                self.restart_session()?;
                self.menu.open_main();
                self.set_cursor_capture(window, false);
            }
            MenuAction::Quit => return Ok(Some(Flow::Exit)),
            MenuAction::ApplyBindings(bindings) => {
                self.game_bindings = bindings;
                // Installed by the runner through `take_bindings`.
                self.pending_bindings = Some(desktop_bindings(&self.game_bindings)?);
                if let Err(error) =
                    quasar_ui::save_bindings(starfall::menu::controls_path(), &self.game_bindings)
                {
                    self.diagnostics.event_with(
                        LogLevel::Error,
                        "starfall.settings",
                        "controls_save_failed",
                        [Field::new("error", error.to_string())],
                    );
                }
            }
            MenuAction::Apply(options) => {
                self.settings.fullscreen = options.fullscreen;
                self.settings.audio_volume = options.volume;
                self.settings.mouse_sensitivity = options.sensitivity;
                self.player_name.clone_from(&options.player_name);
                window.set_fullscreen(options.fullscreen);
                if let Some(audio) = &self.audio
                    && let Err(error) = audio.set_master_volume(options.volume)
                {
                    self.diagnostics.event_with(
                        LogLevel::Warn,
                        "starfall.audio",
                        "volume_apply_failed",
                        [Field::new("error", error.to_string())],
                    );
                }
                if let Err(error) = options.save(&Options::path()) {
                    self.diagnostics.event_with(
                        LogLevel::Error,
                        "starfall.settings",
                        "save_failed",
                        [Field::new("error", error.to_string())],
                    );
                }
            }
        }
        Ok(None)
    }

    fn restart_session(&mut self) -> Result<(), GameError> {
        if let Some(session) = &mut self.session
            && !session.is_replay()
        {
            session.step(GameInput {
                restart: true,
                ..GameInput::default()
            })?;
        }
        Ok(())
    }

    fn set_cursor_capture(&mut self, window: &mut WindowRequests, capture: bool) {
        if self.cursor_captured == capture {
            return;
        }
        // The runner logs capture failures (some compositors refuse it).
        window.capture_cursor(capture);
        self.cursor_captured = capture;
    }
    fn play_events(&mut self, events: &[GameEvent]) {
        for event in events {
            if matches!(event, GameEvent::Won | GameEvent::Lost) {
                self.diagnostics
                    .event(LogLevel::Info, "starfall.game", "run_finished");
            }
            let (Some(audio), Some(sounds)) = (&self.audio, &self.sounds) else {
                continue;
            };
            if let Some(clip) = sounds.for_event(*event) {
                let _ = audio.play(
                    clip.clone(),
                    PlaybackConfig {
                        volume: 0.65,
                        ..PlaybackConfig::default()
                    },
                );
            }
        }
    }
    fn render(&mut self, context: &mut Ctx<'_>) -> Result<(), GameError> {
        if self.exit_after_render {
            return Ok(());
        }
        self.interpolation = context.interpolation as f32;
        let Some(session) = &self.session else {
            return Ok(());
        };
        let (Some(surface), Some(graphics), Some(gal)) = (
            self.surface.as_mut(),
            self.graphics.as_mut(),
            self.gal.as_mut(),
        ) else {
            return Ok(());
        };
        let menu = self.menu.ui().or(self.console_ui.as_ref());
        // Draw between ticks, with the camera shaken by recent hits.
        let shown = self.feel.shown(session.world(), self.interpolation);
        graphics.camera_shake = self.feel.camera_shake();
        let report = surface
            .render(gal, CompletionPolicy::Poll, |gal, target| {
                graphics.commands(gal, target, &shown, menu)
            })
            .map_err(|error| GameError::invalid(format!("render: {error}")))?;
        if let Some(report) = report {
            self.frames += 1;
            if self.settings.benchmark && self.frames > 8 {
                let mut sample = FrameSample::from_frame_report(self.frames, &report);
                sample.with_renderer_stats(graphics.last_stats());
                self.profiler.record(sample);
                self.samples += 1;
                if self.samples >= self.settings.benchmark_frames {
                    self.exit_after_render = true;
                }
            }
        }
        Ok(())
    }
    fn release_graphics(&mut self) -> Result<(), GameError> {
        if let Some(gpu) = self.gal.take() {
            gpu.wait().map_err(|e| GameError::invalid(e.to_string()))?;
            drop(self.graphics.take());
            drop(self.surface.take());
            gpu.wait().map_err(|e| GameError::invalid(e.to_string()))?;
            if let Some(report) = gpu.instance.generate_report() {
                let buffers = report.hub.buffers.num_kept_from_user;
                let textures = report.hub.textures.num_kept_from_user;
                let views = report.hub.texture_views.num_kept_from_user;
                self.diagnostics.event_with(
                    LogLevel::Info,
                    "starfall.resources",
                    "teardown",
                    [
                        Field::new("live_buffers", buffers as u64),
                        Field::new("live_textures", textures as u64),
                        Field::new("live_views", views as u64),
                    ],
                );
                if buffers + textures + views != 0 {
                    return Err(GameError::invalid("GPU resources remain owned at teardown"));
                }
            }
        }
        self.audio.take();
        Ok(())
    }
    fn write_outputs(&mut self) {
        if let Some(session) = &self.session
            && let Some(path) = &self.settings.record
        {
            if let Err(error) = session.write_record(path) {
                self.diagnostics.event_with(
                    LogLevel::Error,
                    "starfall.record",
                    "write_failed",
                    [Field::new("error", error.to_string())],
                );
            } else if !self.recorded_written {
                self.recorded_written = true;
                self.diagnostics.event_with(
                    LogLevel::Info,
                    "starfall.record",
                    "written",
                    [Field::new("path", path.display().to_string())],
                );
            }
        }
        if self.settings.benchmark
            && let Some(path) = &self.settings.benchmark_file
            && let Err(error) = self.profiler.write_json(path)
        {
            self.diagnostics.event_with(
                LogLevel::Error,
                "starfall.benchmark",
                "write_failed",
                [Field::new("error", error.to_string())],
            );
        }
    }
}
impl StarfallApp {
    /// F11 works even while menus consume input; resizes drop the old
    /// swapchain targets.
    fn window_event(&mut self, context: &mut Ctx<'_>, event: &WindowEvent) {
        if let WindowEvent::KeyboardInput { event, .. } = event
            && event.state == quasar_window::winit::event::ElementState::Pressed
            && !event.repeat
            && matches!(
                event.physical_key,
                quasar_window::winit::keyboard::PhysicalKey::Code(
                    quasar_window::winit::keyboard::KeyCode::F11
                )
            )
        {
            self.settings.fullscreen = !self.settings.fullscreen;
            context.requests.set_fullscreen(self.settings.fullscreen);
        }
        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            let size = context.window.as_ref().map_or(
                quasar_window::winit::dpi::PhysicalSize::new(1, 1),
                |window| window.inner_size(),
            );
            if let Some(surface) = &mut self.surface
                && let Some(graphics) = &mut self.graphics
                && let Some(gal) = &mut self.gal
            {
                let _ = surface.finish(gal);
                let _ = graphics.release_targets(gal);
                surface.resize(size.width, size.height);
            }
        }
    }
}
