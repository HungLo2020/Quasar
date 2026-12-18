mod cli;
mod controls;
#[cfg(feature = "desktop")]
mod desktop;
use cli::Options;
use pong::{Game, Input, Mode, Replay, render};
use quasar_ecs::prelude::*;
use quasar_runtime::{App, AppExit, Clock, FixedTick, TimeSource};
use std::{error::Error, path::Path};
type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

/// The match and its replay/recording bookkeeping (a runtime resource).
#[derive(Resource)]
struct Session {
    game: Game,
    replay: Option<Replay>,
    recording: Option<Replay>,
    ticks: usize,
    best_rally: u32,
}
impl Session {
    fn new(options: &Options) -> Result<Self> {
        let replay: Option<Replay> = options
            .replay
            .as_ref()
            .map(|path| -> Result<Replay> {
                let replay: Replay = serde_json::from_slice(&std::fs::read(path)?)?;
                replay.validate()?;
                Ok(replay)
            })
            .transpose()?;
        let mode = replay
            .as_ref()
            .map(|r| r.mode)
            .unwrap_or(if options.two_player {
                Mode::Local
            } else {
                Mode::Solo
            });
        if options.two_player && mode != Mode::Local {
            return Err("--two-player conflicts with replay mode".into());
        }
        Ok(Self {
            game: Game::new(mode),
            replay,
            recording: options.record.as_ref().map(|_| Replay::new(mode)),
            ticks: 0,
            best_rally: 0,
        })
    }
    fn tick(&mut self, live: Input, autoplay: bool) -> bool {
        let input = if let Some(replay) = &self.replay {
            let Some(input) = replay.inputs.get(self.ticks) else {
                return false;
            };
            *input
        } else if autoplay {
            self.game.autoplay()
        } else {
            live
        };
        self.game.tick(input);
        self.best_rally = self.best_rally.max(self.game.longest_rally);
        self.ticks += 1;
        if let Some(recording) = &mut self.recording {
            recording.inputs.push(input);
        }
        true
    }
    fn outputs(
        &self,
        options: &Options,
        hints: Option<&pong::render::ControlHints>,
        gpu_pixels: Option<&[u8]>,
    ) -> Result {
        if let Some(path) = &options.record {
            quasar_storage::write_json(path, self.recording.as_ref().unwrap())?;
        }
        if let Some(path) = &options.state {
            quasar_storage::write_json(path, &self.game)?;
        }
        if let Some(path) = &options.screenshot {
            let pixels = gpu_pixels.map(ToOwned::to_owned).unwrap_or_else(|| {
                hints.map_or_else(
                    || render::frame(&self.game),
                    |hints| render::frame_with_hints(&self.game, hints),
                )
            });
            write_png(path, &pixels)?;
        }
        println!(
            "ticks={} score={}:{} phase={:?} longest_rally={}",
            self.ticks,
            self.game.score[0],
            self.game.score[1],
            self.game.phase,
            self.game.longest_rally
        );
        Ok(())
    }
}
fn write_png(path: &Path, rgba: &[u8]) -> Result {
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(std::fs::File::create(path)?),
        pong::WIDTH,
        pong::HEIGHT,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(rgba)?;
    Ok(())
}
/// The parsed command line (a runtime resource).
#[derive(Resource)]
struct Settings(Options);

/// The input for the next tick. Headless runs leave it at the default; the
/// desktop runner fills it from the frame's actions before every tick.
#[derive(Resource, Default)]
struct LiveInput(Input);

/// One fixed tick: advance the match and stop when the run is over.
fn tick_session(
    mut session: ResMut<Session>,
    settings: Res<Settings>,
    live: Res<LiveInput>,
    mut exit: ResMut<AppExit>,
) {
    if exit.code().is_some() {
        return;
    }
    let advanced = session.tick(live.0, settings.0.autoplay);
    let exhausted = session
        .replay
        .as_ref()
        .is_some_and(|r| session.ticks >= r.inputs.len());
    if !advanced || exhausted || settings.0.ticks.is_some_and(|n| session.ticks >= n) {
        exit.request(0);
    }
}

/// The Pong runtime app shared by headless and desktop runs: the session is a
/// resource and the match advances in `FixedTick` at [`pong::TICK_HZ`].
fn build_app(options: Options, session: Session) -> App {
    let mut app = App::new();
    app.set_clock(Clock::new(pong::TICK_HZ, 8))
        .insert_resource(session)
        .insert_resource(Settings(options))
        .init_resource::<LiveInput>()
        .add_systems(FixedTick, tick_session);
    app
}

fn main() -> Result {
    let Some(options) = Options::parse(std::env::args().skip(1))? else {
        return Ok(());
    };
    if let Some(path) = &options.write_default_bindings {
        quasar_storage::write_json(path, &controls::Controls::default())?;
        println!("Wrote default Pong controls to {}", path.display());
        return Ok(());
    }
    if let Some(path) = &options.check_bindings {
        controls::Controls::load(path)?;
        println!("Pong controls are valid");
        return Ok(());
    }
    let controls = options
        .bindings
        .as_ref()
        .map(|path| controls::Controls::load(path))
        .transpose()?;
    let mut options = options;
    let session = Session::new(&options)?;
    if options.headless {
        options.ticks = Some(
            options
                .ticks
                .unwrap_or_else(|| session.replay.as_ref().map_or(3600, |r| r.inputs.len())),
        );
        let mut app = build_app(options, session);
        // One tick per frame of exactly one step: reproducible and unthrottled.
        let step = app.world().resource::<Clock>().step_duration();
        app.set_time_source(TimeSource::Fixed(step));
        while app.exit_requested().is_none() {
            app.update();
        }
        app.shutdown();
        let world = app.world();
        return world
            .resource::<Session>()
            .outputs(&world.resource::<Settings>().0, None, None);
    }
    #[cfg(feature = "desktop")]
    {
        desktop::run(build_app(options, session), controls)
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = (controls, session);
        Err("desktop support was disabled at build time; use --headless or rebuild with default features".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_runtime::{Input as FrameActions, PreTick};
    use quasar_test::{GoldenImage, InputScript, RgbaImage, ScriptedInput, ScriptedInputPlugin};

    fn scripted_input(actions: Res<FrameActions>, mut live: ResMut<LiveInput>) {
        live.0 = controls::game_input(&actions.0);
    }

    /// A two-player session driven by a key script through the real default
    /// bindings, compared against a golden frame.
    #[test]
    fn scripted_session_matches_golden_frame() {
        let script = InputScript::parse(
            "# serve, then both paddles move\n\
             10 tap Space\n\
             20 press W\n\
             20 press ArrowDown\n\
             70 release W\n\
             95 release ArrowDown\n\
             140 press S\n\
             180 release S\n",
        )
        .unwrap();
        let options = Options {
            headless: true,
            two_player: true,
            ticks: Some(240),
            ..Options::default()
        };
        let session = Session::new(&options).unwrap();
        let mut app = build_app(options, session);
        app.add_plugins(ScriptedInputPlugin(script))
            .add_systems(PreTick, scripted_input);
        app.world_mut()
            .resource_mut::<ScriptedInput>()
            .state_mut()
            .set_bindings(controls::Controls::default().bindings)
            .unwrap();
        let step = app.world().resource::<Clock>().step_duration();
        app.set_time_source(TimeSource::Fixed(step));
        while app.exit_requested().is_none() {
            app.update();
        }
        let session = app.world().resource::<Session>();
        assert_eq!(session.ticks, 240);
        assert_ne!(session.game.phase, pong::Phase::Ready);
        let frame = RgbaImage::new(pong::WIDTH, pong::HEIGHT, render::frame(&session.game));
        let golden = GoldenImage::new(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"),
            "scripted-session",
            quasar_test::Tolerance::EXACT,
        );
        golden.check(&frame).unwrap();
    }
}
