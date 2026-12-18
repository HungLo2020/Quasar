use quasar_config::{CommonArgs, ConfigError};
use quasar_diagnostics::{Field, Level as LogLevel};
use quasar_ecs::prelude::*;
use quasar_runtime::{App, AppExit, Clock, FixedTick, TimeSource};
use starfall::content::Content;
use starfall::session::{GameSession, StepResult};
use starfall::settings::{GameCli, GameSettings};
use starfall::world::{GameError, GameInput, autoplay_input};

#[cfg(feature = "desktop")]
mod desktop;

fn main() {
    if let Err(error) = run() {
        eprintln!("starfall: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), GameError> {
    let mut common = CommonArgs::from_env("STARFALL")
        .map_err(|error: ConfigError| GameError::invalid(error.to_string()))?;
    common
        .parse_into(std::env::args().skip(1))
        .map_err(|error| GameError::invalid(error.to_string()))?;
    if common.help {
        print!("{}", common.help("starfall", GameCli::help()));
        return Ok(());
    }
    if common.version {
        println!("starfall {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let cli = GameCli::parse(&common.remaining)?;
    let settings = GameSettings::load(&common, &cli)?;
    let diagnostics = starfall::diagnostics(&settings);
    diagnostics.event_with(
        LogLevel::Info,
        "starfall.app",
        "starting",
        [
            Field::new("headless", settings.headless),
            Field::new("seed", settings.seed),
            Field::new("level", settings.level_path.clone()),
        ],
    );
    if settings.headless {
        return run_headless_app(settings, diagnostics);
    }
    #[cfg(feature = "desktop")]
    {
        desktop::run(settings, diagnostics)
    }
    #[cfg(not(feature = "desktop"))]
    {
        Err(GameError::invalid(
            "this build has no desktop feature; use --headless or rebuild with default features",
        ))
    }
}

/// The running game (a runtime resource): live play, a recording or a replay.
#[derive(Resource)]
pub(crate) struct Session(pub(crate) GameSession);

/// Loaded content and settings (runtime resources).
#[derive(Resource)]
pub(crate) struct Loaded {
    pub(crate) settings: GameSettings,
    pub(crate) content: Content,
}

/// Loads content and starts a live or replay session, as resources of a new
/// runtime app ticking at 60 Hz.
pub(crate) fn build_app(settings: GameSettings) -> Result<App, GameError> {
    let diagnostics = starfall::diagnostics(&settings);
    let content = starfall::load_content_blocking(&settings, &diagnostics)?;
    let world = starfall::world_from_content(&content, &settings)?;
    let session = if let Some(path) = &settings.replay {
        GameSession::from_file(world, path, &settings)?
    } else {
        GameSession::live(world, &settings)
    };
    let mut app = App::new();
    app.set_clock(Clock::new(TICK_HZ, 8))
        .insert_resource(Session(session))
        .insert_resource(Loaded { settings, content });
    Ok(app)
}

/// Simulation rate.
pub(crate) const TICK_HZ: f64 = 60.0;

/// Headless tick: the bot or no input for live runs; replays verify every
/// hash and stop when exhausted.
fn headless_tick(mut session: ResMut<Session>, loaded: Res<Loaded>, mut exit: ResMut<AppExit>) {
    if exit.code().is_some() {
        return;
    }
    let session = &mut session.0;
    let result = if session.is_replay() {
        session.step(GameInput::default())
    } else {
        let input = if loaded.settings.autoplay {
            autoplay_input(session.world())
        } else {
            GameInput::default()
        };
        session.step(input)
    };
    match result {
        Ok(StepResult::Exhausted) => exit.request(0),
        Ok(_) => {}
        Err(error) => exit.fail(error),
    }
}

fn run_headless_app(
    settings: GameSettings,
    _diagnostics: quasar_diagnostics::Diagnostics,
) -> Result<(), GameError> {
    let ticks = settings.ticks;
    let mut app = build_app(settings)?;
    app.add_systems(FixedTick, headless_tick);
    // One tick per frame of exactly one step.
    let step = app.world().resource::<Clock>().step_duration();
    app.set_time_source(TimeSource::Fixed(step));
    for _ in 0..ticks {
        app.update();
        if app.exit_requested().is_some() {
            break;
        }
    }
    app.shutdown();
    let error = app.exit_error().map(GameError::invalid);
    let world = app.world();
    let session = &world.resource::<Session>().0;
    let loaded = world.resource::<Loaded>();
    println!("{}", session.summary());
    if let Some(path) = &loaded.settings.record {
        session.write_record(path)?;
        println!("record={}", path.display());
    }
    if let Some(path) = &loaded.settings.screenshot {
        starfall::render_screenshot(&loaded.settings, &loaded.content, session.world())?;
        println!("screenshot={}", path.display());
    }
    error.map_or(Ok(()), Err)
}
