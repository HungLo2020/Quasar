use super::*;
use pong::Phase;
use quasar_app::{AppConfig, RenderPolicy, TimingConfig};
use quasar_core::{DisplayOptions, Filter, FixedStepConfig, Scaling};
use quasar_render_2d::{PresentOutcome, Renderer2D, Textures};
use quasar_runtime::{
    ActionBindings, Frame, Input as FrameActions, PreTick, PrimaryWindow, Render, Shutdown,
    Suspend, WindowRequests, WindowSize, WindowState, run_windowed,
};
use quasar_storage::{GamePaths, read_json, write_json};
use quasar_window::{DesktopConfig, WindowConfig};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize)]
struct DisplaySettings {
    version: u32,
    width: u32,
    height: u32,
    fullscreen: bool,
    linear: bool,
    integer: bool,
}
impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            version: 1,
            width: 960,
            height: 600,
            fullscreen: false,
            linear: false,
            integer: false,
        }
    }
}
impl DisplaySettings {
    fn valid(&self) -> bool {
        self.version == 1
            && (320..=16384).contains(&self.width)
            && (200..=16384).contains(&self.height)
    }
    fn options(&self) -> DisplayOptions {
        DisplayOptions {
            filter: if self.linear {
                Filter::Linear
            } else {
                Filter::Nearest
            },
            scaling: if self.integer {
                Scaling::Integer
            } else {
                Scaling::Fit
            },
            aspect: None,
        }
    }
}
#[derive(Serialize, Deserialize)]
struct Records {
    version: u32,
    longest_rally: u32,
}

pub fn run(mut app: App, explicit_controls: Option<controls::Controls>) -> Result {
    let options = &app.world().resource::<Settings>().0;
    let paths = GamePaths::discover(Some(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .as_path(),
    ))?;
    let controls_path = paths.shared_config.join("controls.json");
    let (controls, save_controls) = if let Some(controls) = explicit_controls {
        (controls, false)
    } else if options.no_save {
        (controls::Controls::default(), false)
    } else {
        match read_json::<controls::Controls>(&controls_path) {
            Ok(Some(controls)) => match controls.validate() {
                Ok(()) => (controls, false),
                Err(error) => {
                    eprintln!("Invalid controls ({error}); preserving file and using defaults");
                    (controls::Controls::default(), false)
                }
            },
            Ok(None) => (controls::Controls::default(), true),
            Err(error) => {
                eprintln!("Cannot load controls ({error}); preserving file and using defaults");
                (controls::Controls::default(), false)
            }
        }
    };
    let (mut display, save_display) = if options.no_save {
        (DisplaySettings::default(), false)
    } else {
        match read_json::<DisplaySettings>(&paths.config.join("display.json")) {
            Ok(Some(display)) if display.valid() => (display, true),
            Ok(None) => (DisplaySettings::default(), true),
            Ok(Some(_)) => {
                eprintln!("Unsupported display settings; preserving file and using defaults");
                (DisplaySettings::default(), false)
            }
            Err(error) => {
                eprintln!(
                    "Cannot load display settings ({error}); preserving file and using defaults"
                );
                (DisplaySettings::default(), false)
            }
        }
    };
    let (records, save_records) = if options.no_save {
        (
            Records {
                version: 1,
                longest_rally: 0,
            },
            false,
        )
    } else {
        match read_json::<Records>(&paths.save.join("records.json")) {
            Ok(Some(records)) if records.version == 1 => (records, true),
            Ok(None) => (
                Records {
                    version: 1,
                    longest_rally: 0,
                },
                true,
            ),
            _ => {
                eprintln!("Cannot load records; preserving file");
                (
                    Records {
                        version: 1,
                        longest_rally: 0,
                    },
                    false,
                )
            }
        }
    };
    display.width = options.width.unwrap_or(display.width);
    display.height = options.height.unwrap_or(display.height);
    display.fullscreen |= options.fullscreen;
    display.linear |= options.linear;
    display.integer |= options.integer;

    let config = AppConfig {
        window: WindowConfig {
            title: "Quasar / Pong".into(),
            application_id: "quasar-pong".into(),
            size: (display.width, display.height),
            minimum_size: (320, 200),
            fullscreen: display.fullscreen,
            resizable: true,
        },
        desktop: DesktopConfig::for_application("quasar-pong"),
        // The runtime clock schedules ticks; this only documents the rate.
        timing: TimingConfig::Fixed(FixedStepConfig::for_rate(pong::TICK_HZ, 8)),
        render: RenderPolicy::EveryFrame,
        max_frame_wait: Duration::from_millis(16),
        frame_interval: None,
    };
    let failure = Failure::default();
    app.world_mut().insert_non_send(Presenter(None));
    app.insert_resource(ActionBindings::new(controls.bindings.clone()))
        .insert_resource(Desktop {
            textures: Textures::default(),
            controls,
            save_controls,
            display,
            paths,
            save_display,
            save_records,
            records,
            size: (0, 0),
            frames: 0,
            exercise_stage: 0,
            started: Instant::now(),
            pause_pending: false,
            fullscreen_toggled: false,
        })
        .insert_resource(failure.clone())
        .add_systems(Frame, frame_update)
        .add_systems(PreTick, read_input)
        .add_systems(Render, render)
        .add_systems(Suspend, |world: &mut World| {
            world.non_send_mut::<Presenter>().0.take();
        })
        .add_systems(Shutdown, |world: &mut World| {
            if let Err(error) = write_outputs(world) {
                fail(world, error);
            }
        });
    let code = run_windowed(app, config)?;
    if let Some(error) = failure.0.lock().unwrap().take() {
        return Err(error.into());
    }
    if code != 0 {
        return Err(format!("pong exited with code {code}").into());
    }
    Ok(())
}

/// The first error raised by a system; the run stops with exit code 1.
#[derive(Resource, Clone, Default)]
struct Failure(Arc<Mutex<Option<String>>>);

fn fail(world: &mut World, error: Box<dyn Error>) {
    let failure = world.resource::<Failure>().0.clone();
    failure.lock().unwrap().get_or_insert(error.to_string());
    world.resource_mut::<AppExit>().request(1);
}

/// The window presenter. GPU surfaces are not `Send`, so this lives in the
/// world's main-thread storage and only exclusive systems touch it.
struct Presenter(Option<Renderer2D>);

/// Runs `f` with the presenter and the desktop state taken out of the world.
fn with_presenter<T>(
    world: &mut World,
    f: impl FnOnce(&mut World, &mut Desktop, &mut Option<Renderer2D>) -> T,
) -> T {
    let mut presenter = world
        .remove_non_send::<Presenter>()
        .unwrap_or(Presenter(None));
    let result = world.resource_scope(|world, mut desktop: Mut<Desktop>| {
        f(world, &mut desktop, &mut presenter.0)
    });
    world.insert_non_send(presenter);
    result
}

/// Desktop-only state: controls, saved settings and smoke-test
/// bookkeeping.
#[derive(Resource)]
struct Desktop {
    textures: Textures,
    controls: controls::Controls,
    save_controls: bool,
    display: DisplaySettings,
    paths: GamePaths,
    save_display: bool,
    save_records: bool,
    records: Records,
    size: (u32, u32),
    frames: u64,
    exercise_stage: u8,
    started: Instant,
    pause_pending: bool,
    fullscreen_toggled: bool,
}

fn automated(options: &Options, session: &Session) -> bool {
    options.autoplay || session.replay.is_some() || options.smoke_frames.is_some()
}

/// Before every tick: the frame's actions become the tick's input.
fn read_input(
    actions: Res<FrameActions>,
    mut desktop: ResMut<Desktop>,
    mut live: ResMut<LiveInput>,
) {
    let mut input = controls::game_input(&actions.0);
    if desktop.pause_pending {
        input.pause = true;
        desktop.pause_pending = false;
    }
    live.0 = input;
}

fn frame_update(world: &mut World) {
    if let Err(error) = try_frame_update(world) {
        fail(world, error);
    }
}

fn try_frame_update(world: &mut World) -> Result {
    let size = *world.resource::<WindowSize>();
    let state = *world.resource::<WindowState>();
    let automated = automated(&world.resource::<Settings>().0, world.resource::<Session>());
    let playing = world.resource::<Session>().game.phase == Phase::Playing;
    let smoke = world.resource::<Settings>().0.smoke_frames.is_some();
    with_presenter(world, |world, desktop, presenter| -> Result {
        if smoke && desktop.started.elapsed() > Duration::from_secs(30) {
            return Err("native smoke run timed out before presenting requested frames".into());
        }
        if desktop.fullscreen_toggled {
            desktop.display.fullscreen = state.fullscreen;
            desktop.fullscreen_toggled = false;
        }
        let new_size = (size.width, size.height);
        if new_size != desktop.size {
            if let Some(presenter) = presenter {
                presenter.resize(new_size.0, new_size.1);
            }
            desktop.size = new_size;
            if !desktop.display.fullscreen && new_size.0 > 0 && new_size.1 > 0 {
                let logical = quasar_window::winit::dpi::PhysicalSize::new(new_size.0, new_size.1)
                    .to_logical::<u32>(size.scale_factor);
                desktop.display.width = logical.width.clamp(320, 16384);
                desktop.display.height = logical.height.clamp(200, 16384);
            }
        }
        if state.focus_changed == Some(false) && !automated && playing {
            desktop.pause_pending = true;
        }
        let mut actions = world.resource_mut::<FrameActions>();
        let mut pressed = |name| {
            let pressed = actions.0.action(name).pressed;
            if pressed {
                actions.0.consume_action(name);
            }
            pressed
        };
        let quit = pressed(controls::QUIT);
        let fullscreen = !quit && pressed(controls::FULLSCREEN);
        let filter = !quit && pressed(controls::FILTER);
        let scale = !quit && pressed(controls::SCALE);
        if quit {
            world.resource_mut::<AppExit>().request(0);
            return Ok(());
        }
        if fullscreen {
            world.resource_mut::<WindowRequests>().toggle_fullscreen();
            desktop.fullscreen_toggled = true;
        }
        let mut options = presenter.as_ref().map(|presenter| presenter.options());
        let mut changed = false;
        if filter {
            desktop.display.linear = !desktop.display.linear;
            if let Some(options) = &mut options {
                options.filter = if desktop.display.linear {
                    Filter::Linear
                } else {
                    Filter::Nearest
                };
                changed = true;
            }
        }
        if scale {
            desktop.display.integer = !desktop.display.integer;
            if let Some(options) = &mut options {
                options.scaling = if desktop.display.integer {
                    Scaling::Integer
                } else {
                    Scaling::Fit
                };
                changed = true;
            }
        }
        if changed && let (Some(options), Some(presenter)) = (options, presenter) {
            presenter.set_options(options)?;
        }
        Ok(())
    })
}

fn render(world: &mut World) {
    if let Err(error) = try_render(world) {
        fail(world, error);
    }
}

fn try_render(world: &mut World) -> Result {
    if !world.resource::<WindowState>().drawable {
        return Ok(());
    }
    let Some(window) = world.get_resource::<PrimaryWindow>().map(|w| w.0.clone()) else {
        return Ok(());
    };
    let exercise = world.resource::<Settings>().0.exercise_window;
    let smoke_frames = world.resource::<Settings>().0.smoke_frames;
    with_presenter(world, |world, desktop, presenter| -> Result {
        if presenter.is_none() {
            let size = window.inner_size();
            *presenter = Some(Renderer2D::for_window(
                window.clone(),
                (size.width.max(1), size.height.max(1)),
                desktop.display.options(),
            )?);
            desktop.size = (size.width, size.height);
        }
        let game = &world.resource::<Session>().game;
        let renderer = presenter.as_mut().unwrap();
        let outcome = renderer.present(
            &render::scene_with_hints(game, &desktop.controls.hints()),
            &desktop.textures,
        )?;
        if outcome == PresentOutcome::Presented {
            desktop.frames += 1;
            if exercise {
                exercise_window(world, desktop, renderer, &window)?;
            }
            if smoke_frames.is_some_and(|n| desktop.frames >= n) {
                println!(
                    "presented_frames={} window_exercise_stages={}",
                    desktop.frames, desktop.exercise_stage
                );
                world.resource_mut::<AppExit>().request(0);
            }
        }
        Ok(())
    })
}

/// `--exercise-window`: resize, enter and leave fullscreen, then check that a
/// zero-size surface defers presentation.
fn exercise_window(
    world: &mut World,
    desktop: &mut Desktop,
    presenter: &mut Renderer2D,
    window: &quasar_window::winit::window::Window,
) -> Result {
    match desktop.exercise_stage {
        0 if desktop.frames >= 2 => {
            world.resource_mut::<WindowRequests>().set_size(800, 600);
            desktop.exercise_stage = 1;
        }
        1 if desktop.frames >= 5 => {
            world.resource_mut::<WindowRequests>().set_fullscreen(true);
            desktop.exercise_stage = 2;
        }
        2 if desktop.frames >= 10 => {
            world.resource_mut::<WindowRequests>().set_fullscreen(false);
            desktop.exercise_stage = 3;
        }
        3 if desktop.frames >= 13 => {
            let game = &world.resource::<Session>().game;
            presenter.set_options(DisplayOptions {
                filter: Filter::Linear,
                scaling: Scaling::Integer,
                aspect: None,
            })?;
            presenter.resize(0, 0);
            if presenter.present(
                &render::scene_with_hints(game, &desktop.controls.hints()),
                &desktop.textures,
            )? != PresentOutcome::Deferred
            {
                return Err("zero-size surface was not deferred".into());
            }
            let size = window.inner_size();
            presenter.resize(size.width, size.height);
            desktop.exercise_stage = 4;
        }
        _ => {}
    }
    Ok(())
}

fn write_outputs(world: &mut World) -> Result {
    with_presenter(world, |world, desktop, presenter| -> Result {
        let options = &world.resource::<Settings>().0;
        let session = world.resource::<Session>();
        let mut screenshot = None;
        if let Some(presenter) = presenter
            && options.screenshot.is_some()
        {
            let canvas = render::scene_with_hints(&session.game, &desktop.controls.hints());
            screenshot = Some(presenter.render_to_image(&canvas, &desktop.textures)?);
        }
        if options.smoke_frames.is_some()
            && let Some(renderer) = presenter
        {
            println!("render_2d_stats={:?}", renderer.stats());
        }
        session.outputs(
            options,
            Some(&desktop.controls.hints()),
            screenshot.as_deref(),
        )?;
        if desktop.save_controls {
            write_json(
                &desktop.paths.shared_config.join("controls.json"),
                &desktop.controls,
            )?;
        }
        if desktop.save_display {
            write_json(&desktop.paths.config.join("display.json"), &desktop.display)?;
        }
        if desktop.save_records {
            desktop.records.longest_rally = desktop.records.longest_rally.max(session.best_rally);
            write_json(&desktop.paths.save.join("records.json"), &desktop.records)?;
        }
        Ok(())
    })
}
