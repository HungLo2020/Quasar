use quasar_runtime::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Resource, Default)]
struct Log(Vec<String>);

fn logger(name: &'static str) -> impl FnMut(ResMut<Log>) {
    move |mut log: ResMut<Log>| log.0.push(name.to_string())
}

fn log(app: &App) -> Vec<String> {
    app.world().resource::<Log>().0.clone()
}

#[test]
fn frame_runs_schedules_in_order_with_ticks_between_input_and_frame() {
    let mut app = App::new();
    app.init_resource::<Log>()
        .add_systems(Startup, logger("startup"))
        .add_systems(InputSchedule, logger("input"))
        .add_systems(PreTick, logger("pre"))
        .add_systems(FixedTick, logger("tick"))
        .add_systems(PostTick, logger("post"))
        .add_systems(Frame, logger("frame"))
        .add_systems(Extract, logger("extract"))
        .add_systems(Render, logger("render"));
    app.frame(Duration::from_millis(100)); // two 50 ms ticks
    assert_eq!(
        log(&app),
        [
            "startup", "input", "pre", "tick", "post", "pre", "tick", "post", "frame", "extract",
            "render"
        ]
    );
    assert_eq!(app.world().resource::<Clock>().tick(), 2);
    assert_eq!(app.world().resource::<FrameTime>().frame, 1);
}

#[test]
fn catch_up_is_capped_and_excess_dropped() {
    let mut app = App::new();
    app.set_clock(Clock::new(20.0, 3));
    app.frame(Duration::from_secs(1)); // 20 ticks due, cap 3
    assert_eq!(app.world().resource::<Clock>().tick(), 3);
    app.frame(Duration::from_millis(10));
    assert_eq!(app.world().resource::<Clock>().tick(), 3, "backlog dropped");

    let mut keep = App::new();
    let mut clock = Clock::new(20.0, 3);
    clock.set_backlog(Backlog::Keep);
    keep.set_clock(clock);
    keep.frame(Duration::from_millis(250)); // 5 due
    keep.frame(Duration::ZERO);
    assert_eq!(keep.world().resource::<Clock>().tick(), 5);
}

#[test]
fn partial_ticks_accumulate_and_interpolate() {
    let mut app = App::new();
    app.frame(Duration::from_millis(30));
    assert_eq!(app.world().resource::<Clock>().tick(), 0);
    assert!((app.world().resource::<Clock>().interpolation() - 0.6).abs() < 1e-9);
    app.frame(Duration::from_millis(30));
    assert_eq!(app.world().resource::<Clock>().tick(), 1);
}

#[test]
fn freeze_step_and_sprint() {
    let mut app = App::new();
    app.world_mut().resource_mut::<Clock>().freeze();
    app.frame(Duration::from_secs(1));
    let shown = |app: &App| {
        app.world()
            .resource::<Clock>()
            .shown(Duration::from_secs(1))
    };
    assert_eq!(app.world().resource::<Clock>().tick(), 0);
    assert_eq!(shown(&app), Duration::ZERO);
    app.world_mut().resource_mut::<Clock>().step(2);
    app.frame(Duration::ZERO);
    assert_eq!(app.world().resource::<Clock>().tick(), 2);
    assert_eq!(shown(&app), Duration::from_millis(100));
    app.world_mut().resource_mut::<Clock>().unfreeze();
    assert_eq!(shown(&app), Duration::from_secs(1));
    app.world_mut().resource_mut::<Clock>().sprint(500);
    // Budget large enough that the sprint completes in one frame.
    app.world_mut()
        .resource_mut::<Clock>()
        .set_sprint_budget(Duration::from_secs(30));
    app.frame(Duration::ZERO);
    assert_eq!(app.world().resource::<Clock>().tick(), 502);
    assert_eq!(app.world().resource::<Clock>().sprint_remaining(), 0);
    assert_eq!(
        app.world().resource::<Clock>().elapsed(),
        Duration::from_millis(50) * 502
    );
}

#[test]
fn ordered_schedule_runs_systems_in_insertion_order() {
    for _ in 0..20 {
        let mut app = App::new();
        app.init_resource::<Log>();
        app.set_schedule_mode(FixedTick, ScheduleMode::Ordered);
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        for n in &names[..4] {
            app.add_systems(FixedTick, logger(n));
        }
        app.add_systems(
            FixedTick,
            (logger(names[4]), logger(names[5]), logger(names[6])),
        );
        app.add_systems(FixedTick, logger(names[7]));
        app.fixed_tick();
        assert_eq!(log(&app), names);
    }
}

#[derive(Component)]
struct Spawned;

#[test]
fn ordered_schedule_applies_commands_between_systems() {
    let mut app = App::new();
    app.set_schedule_mode(FixedTick, ScheduleMode::Ordered);
    app.init_resource::<Log>();
    app.add_systems(FixedTick, |mut c: Commands| {
        c.spawn(Spawned);
    });
    app.add_systems(FixedTick, |q: Query<&Spawned>, mut log: ResMut<Log>| {
        log.0.push(format!("{}", q.iter().count()));
    });
    app.fixed_tick();
    assert_eq!(log(&app), ["1"]);
}

#[test]
fn exclusive_systems_and_parallel_systems_mix() {
    let mut app = App::new();
    app.init_resource::<Log>();
    app.add_systems(FixedTick, |world: &mut World| {
        world.resource_mut::<Log>().0.push("exclusive".into());
    });
    app.fixed_tick();
    assert_eq!(log(&app), ["exclusive"]);
}

struct Counter;
impl Plugin for Counter {
    fn build(&self, app: &mut App) {
        app.init_resource::<Log>()
            .add_systems(Startup, logger("counter"));
    }
    fn finish(&self, app: &mut App) {
        app.world_mut()
            .resource_mut::<Log>()
            .0
            .push("finish".into());
    }
}

#[test]
fn plugins_are_added_once_and_finished_before_startup() {
    let mut app = App::new();
    app.add_plugins(Counter)
        .add_plugins((Counter, |app: &mut App| {
            app.add_systems(Startup, logger("closure"));
        }));
    assert!(app.has_plugin(std::any::type_name::<Counter>()));
    app.startup();
    assert_eq!(log(&app), ["finish", "counter", "closure"]);
}

#[derive(Message)]
struct Ping(u32);

#[test]
fn messages_written_in_a_tick_are_read_in_frame() {
    let mut app = App::new();
    app.add_message::<Ping>().init_resource::<Log>();
    app.add_systems(FixedTick, |mut w: MessageWriter<Ping>| {
        w.write(Ping(7));
    });
    app.add_systems(Frame, |mut r: MessageReader<Ping>, mut log: ResMut<Log>| {
        for p in r.read() {
            log.0.push(p.0.to_string());
        }
    });
    app.frame(Duration::from_millis(50));
    app.frame(Duration::from_millis(0));
    app.frame(Duration::from_millis(0));
    assert_eq!(log(&app), ["7"]);
}

#[test]
fn headless_run_stops_on_exit_request_and_runs_shutdown() {
    let mut app = App::new();
    app.add_systems(FixedTick, |clock: Res<Clock>, mut exit: ResMut<AppExit>| {
        if clock.tick() == 10 {
            exit.request(3);
        }
    });
    let over = Arc::new(AtomicBool::new(false));
    let flag = over.clone();
    app.add_systems(Shutdown, move || flag.store(true, Ordering::Relaxed));
    let code = run_headless(app, HeadlessRun::fixed(1000, Duration::from_millis(50)));
    assert_eq!(code, 3);
    assert!(over.load(Ordering::Relaxed));
}

/// Child mode: a game that fails, for the test below.
#[test]
fn child_fails() {
    if std::env::var_os("QUASAR_CHILD_FAILS").is_some() {
        let mut app = App::new();
        app.add_systems(Startup, |mut exit: ResMut<AppExit>| exit.fail("disk full"));
        let step = Duration::from_millis(50);
        std::process::exit(run_headless(app, HeadlessRun::fixed(1, step)));
    }
}

#[test]
fn a_headless_game_that_fails_says_why() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["child_fails", "--exact", "--nocapture"])
        .env("QUASAR_CHILD_FAILS", "1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("disk full"), "{text}");
}

#[test]
fn closures_and_function_pointers_are_plugins_of_their_own() {
    fn count(by: u32) -> impl Fn(&mut App) + Send + Sync + 'static {
        move |app| app.world_mut().get_resource_or_init::<Built>().0 += by
    }
    fn hundred(app: &mut App) {
        count(100)(app);
    }
    fn thousand(app: &mut App) {
        count(1000)(app);
    }
    let mut app = App::new();
    app.add_plugins((|app: &mut App| count(1)(app), |app: &mut App| count(2)(app)))
        .add_plugins((count(10), count(20)));
    assert_eq!(app.world().resource::<Built>().0, 33);
    // The same one twice counts once.
    for _ in 0..2 {
        app.add_plugins(hundred);
    }
    assert_eq!(app.world().resource::<Built>().0, 133);
    let pointers: [fn(&mut App); 2] = [hundred, thousand];
    for plugin in pointers {
        app.add_plugins(plugin);
    }
    assert_eq!(app.world().resource::<Built>().0, 1233);
}

#[derive(Resource, Default)]
struct Built(u32);

#[test]
fn a_plugin_added_while_another_is_finished_is_finished_too() {
    struct Outer;
    struct Inner;
    impl Plugin for Outer {
        fn build(&self, _: &mut App) {}
        fn finish(&self, app: &mut App) {
            app.add_plugins(Inner);
        }
    }
    impl Plugin for Inner {
        fn build(&self, _: &mut App) {}
        fn finish(&self, app: &mut App) {
            app.insert_resource(Built(1));
        }
    }
    let mut app = App::new();
    app.add_plugins(Outer).startup();
    assert!(app.world().contains_resource::<Built>());
}

#[derive(Component)]
struct Spark;

/// Sends a message and removes a component in every tick.
fn busy() -> App {
    let mut app = App::new();
    app.add_message::<Ping>()
        .add_systems(FixedTick, |world: &mut World| {
            world.write_message(Ping(1));
            let spark = world.spawn(Spark).id();
            world.despawn(spark);
        });
    app
}

fn kept(app: &App) -> (usize, usize) {
    let world = app.world();
    let id = world.component_id::<Spark>().unwrap();
    let removed = world
        .removed_components()
        .get(id)
        .map_or(0, |all| all.len());
    (world.resource::<Messages<Ping>>().len(), removed)
}

#[test]
fn ticks_without_frames_dont_pile_up_messages_and_removals() {
    let mut app = busy();
    for _ in 0..100 {
        app.step_tick();
    }
    let (messages, removed) = kept(&app);
    assert!(messages <= 2 && removed <= 2, "{messages} {removed}");
}

#[test]
fn a_hidden_window_doesnt_pile_up_removals() {
    let mut app = busy();
    for _ in 0..100 {
        app.begin_frame(Duration::from_millis(50));
        app.end_frame_without_render();
    }
    let (messages, removed) = kept(&app);
    assert!(messages <= 2 && removed <= 2, "{messages} {removed}");
}

#[test]
fn headless_frame_limit() {
    let mut app = App::new();
    app.set_clock(Clock::new(60.0, 4));
    let code = run_headless(
        app,
        HeadlessRun::fixed(30, Duration::from_secs_f64(1.0 / 60.0)),
    );
    assert_eq!(code, 0);
}

#[test]
fn roles() {
    assert!(Role::Listen.is_server() && Role::Listen.is_client());
    assert!(Role::Server.is_server() && !Role::Server.is_client());
    let mut app = App::new();
    app.set_role(Role::Server);
    assert_eq!(*app.world().resource::<Role>(), Role::Server);
}

#[test]
fn systems_borrow_world_data_in_scoped_engine_jobs() {
    #[derive(Resource)]
    struct Heights(Vec<u32>);
    #[derive(Resource, Default)]
    struct Sums(Vec<u32>);
    for workers in [JobWorkers::Manual, JobWorkers::Count(3)] {
        let mut app = App::new();
        app.add_plugins(quasar_runtime::JobsPlugin { workers })
            .insert_resource(Heights((0..1000).collect()))
            .init_resource::<Sums>()
            .add_systems(
                FixedTick,
                |jobs: Res<quasar_runtime::EngineJobs>,
                 heights: Res<Heights>,
                 mut sums: ResMut<Sums>| {
                    sums.0 = jobs
                        .scope(|s| {
                            for chunk in heights.0.chunks(100) {
                                s.spawn(move || chunk.iter().sum::<u32>());
                            }
                        })
                        .unwrap();
                },
            );
        app.run_ticks(1);
        let sums = &app.world().resource::<Sums>().0;
        assert_eq!(sums.len(), 10);
        assert_eq!(sums[0], (0..100).sum::<u32>());
        assert_eq!(sums.iter().sum::<u32>(), 499_500);
    }
}

#[test]
fn drop_whole_skips_whole_ticks_but_keeps_the_fraction() {
    let mut app = App::new();
    let mut clock = Clock::new(20.0, 10);
    clock.set_backlog(Backlog::DropWhole);
    app.set_clock(clock);
    app.frame(Duration::from_millis(5025)); // 100.5 ticks due, cap 10
    let clock = app.world().resource::<Clock>();
    assert_eq!(clock.tick(), 10);
    assert!((clock.interpolation() - 0.5).abs() < 1e-9);
    app.frame(Duration::from_millis(25));
    assert_eq!(app.world().resource::<Clock>().tick(), 11, "phase kept");
    assert!(app.world().resource::<Clock>().interpolation().abs() < 1e-9);

    // Frozen-tick pacing keeps the fraction the same way.
    let mut frozen = Clock::new(20.0, 10);
    frozen.set_backlog(Backlog::DropWhole);
    frozen.freeze();
    frozen.plan(Duration::from_millis(5025));
    assert_eq!(frozen.frozen_ticks_this_frame(), 10);
    frozen.plan(Duration::from_millis(25));
    assert_eq!(frozen.frozen_ticks_this_frame(), 1);
}

/// A client timer kept by hand: the partial tick lives in an `f32` and
/// grows by `elapsed_ms / 50` each frame, at most 10 ticks per frame.
struct FloatTimer {
    partial: f32,
}

impl TickPlanner for FloatTimer {
    fn plan(&mut self, _clock: &Clock, elapsed: Duration) -> TickPlan {
        self.partial += elapsed.as_millis() as f32 / 50.0;
        let ticks = self.partial as u32;
        self.partial -= ticks as f32;
        TickPlan {
            ticks: ticks.min(10),
            interpolation: f64::from(self.partial),
        }
    }
}

#[derive(Resource, Default)]
struct Ticks(u32);

#[test]
fn a_frame_planner_decides_ticks_and_interpolation() {
    let mut app = App::new();
    app.init_resource::<Ticks>()
        .add_systems(FixedTick, |mut ticks: ResMut<Ticks>| ticks.0 += 1)
        .insert_resource(FramePlanner::new(FloatTimer { partial: 0.0 }));
    app.frame(Duration::from_millis(125)); // 2.5 ticks
    let clock = app.world().resource::<Clock>();
    assert_eq!(clock.ticks_this_frame(), 2);
    assert_eq!(clock.tick(), 2);
    assert!((clock.interpolation() - 0.5).abs() < 1e-6);
    assert_eq!(app.world().resource::<Ticks>().0, 2);

    // Requested steps still add to what the planner decided.
    app.world_mut().resource_mut::<Clock>().step(1);
    app.frame(Duration::from_millis(25)); // 0.5 + 0.5 = 1 tick
    assert_eq!(app.world().resource::<Clock>().ticks_this_frame(), 2);

    // A frozen clock does not ask the planner.
    app.world_mut().resource_mut::<Clock>().freeze();
    app.frame(Duration::from_millis(500));
    assert_eq!(app.world().resource::<Clock>().ticks_this_frame(), 0);
    assert_eq!(app.world().resource::<Ticks>().0, 4);
}

#[test]
fn a_closure_plans_ticks_from_outside_local_time() {
    // Lock-step: ticks come from a script, not from elapsed time.
    let mut script = vec![3u32, 0, 1].into_iter();
    let mut app = App::new();
    app.insert_resource(FramePlanner::new(move |_: &Clock, _: Duration| TickPlan {
        ticks: script.next().unwrap_or(0),
        interpolation: 2.0, // clamped
    }));
    app.frame(Duration::ZERO);
    assert_eq!(app.world().resource::<Clock>().tick(), 3);
    assert_eq!(app.world().resource::<Clock>().interpolation(), 1.0);
    app.frame(Duration::from_secs(10));
    assert_eq!(app.world().resource::<Clock>().tick(), 3);
    app.frame(Duration::ZERO);
    assert_eq!(app.world().resource::<Clock>().tick(), 4);
}

#[derive(Resource, Default)]
struct Presses {
    ticks: u32,
    tick_presses: u32,
    tick_held: u32,
    frame_presses: u32,
}

fn press_app() -> App {
    use quasar_input::Key;
    let mut app = App::new();
    app.init_resource::<Presses>()
        .init_resource::<VirtualInput>()
        .add_systems(FixedTick, |input: Res<Input>, mut p: ResMut<Presses>| {
            p.ticks += 1;
            p.tick_presses += u32::from(input.0.pressed(Key::Space));
            p.tick_held += u32::from(input.0.held(Key::KeyD));
        })
        .add_systems(Frame, |input: Res<Input>, mut p: ResMut<Presses>| {
            p.frame_presses += u32::from(input.0.pressed(Key::Space));
        });
    app
}

fn play(app: &mut App, commands: &[&str], elapsed: Duration) {
    for c in commands {
        app.world_mut()
            .resource_mut::<VirtualInput>()
            .apply(&c.parse().unwrap());
    }
    VirtualInput::fill(app.world_mut());
    app.frame(elapsed);
}

/// At 20 ticks and 60 frames a second a tap lands in a frame without a
/// tick two times in three; tick systems still see each press once.
#[test]
fn a_press_between_ticks_reaches_exactly_one_tick() {
    let mut app = press_app();
    let frame = Duration::from_micros(16_667);
    for n in 0..60 {
        let taps: &[&str] = if n % 7 == 3 { &["tap Space"] } else { &[] };
        play(&mut app, taps, frame);
    }
    play(&mut app, &[], Duration::from_millis(50));
    let p = app.world().resource::<Presses>();
    assert_eq!((p.tick_presses, p.frame_presses), (9, 9));

    // Several ticks in one frame: the press is in the first only.
    let mut app = press_app();
    play(
        &mut app,
        &["tap Space", "press KeyD"],
        Duration::from_millis(150),
    );
    let p = app.world().resource::<Presses>();
    assert_eq!(
        (p.ticks, p.tick_presses, p.tick_held, p.frame_presses),
        (3, 1, 3, 1)
    );
}

#[test]
fn a_press_in_a_paused_game_is_forgotten() {
    let mut app = press_app();
    app.world_mut().resource_mut::<Clock>().freeze();
    play(&mut app, &["tap Space"], Duration::from_millis(16));
    app.world_mut().resource_mut::<Clock>().unfreeze();
    play(&mut app, &[], Duration::from_millis(100));
    let p = app.world().resource::<Presses>();
    assert!(p.ticks > 0);
    assert_eq!((p.tick_presses, p.frame_presses), (0, 1));
}

/// What a tick system consumes is gone for `Frame` systems, also when the
/// tick saw a press from an earlier frame.
#[test]
fn ticks_consume_input_for_the_rest_of_the_frame() {
    use quasar_input::Key;
    let mut app = press_app();
    app.add_systems(PreTick, |mut input: ResMut<Input>| {
        input.0.consume_pressed(Key::Space);
    });
    play(&mut app, &["tap Space"], Duration::from_millis(10));
    play(&mut app, &["tap Space"], Duration::from_millis(45));
    let p = app.world().resource::<Presses>();
    assert_eq!((p.ticks, p.tick_presses, p.frame_presses), (1, 0, 1));
}

/// File drops are one-frame input, just like presses, but carry ordered paths
/// and positions. Exercise the actual app schedules rather than just copying
/// snapshots: a fixed tick may consume input before the frame systems see it.
#[test]
fn pending_file_drops_reach_only_the_first_tick_and_respect_consumption() {
    use quasar_input::{FileDrop, InputState, Key};
    use std::path::PathBuf;

    #[derive(Debug, PartialEq)]
    struct Seen {
        drops: Vec<FileDrop>,
        hovered: Vec<PathBuf>,
        held: bool,
        pressed: bool,
    }

    #[derive(Resource, Default)]
    struct Observations {
        ticks: Vec<Seen>,
        frames: Vec<Seen>,
    }

    let observe = |input: &Input| Seen {
        drops: input.0.dropped_files().to_vec(),
        hovered: input.0.hovered_files().to_vec(),
        held: input.0.held(Key::KeyD),
        pressed: input.0.pressed(Key::KeyD),
    };
    let drop_at = |path: &str, position| FileDrop {
        paths: vec![PathBuf::from(path)],
        position: Some(position),
    };
    let first = drop_at("first", (10.0, 20.0));
    let second = drop_at("second", (30.0, 40.0));
    let third = drop_at("third", (50.0, 60.0));

    for consume in [false, true] {
        let mut app = App::new();
        app.init_resource::<Observations>()
            .add_systems(
                FixedTick,
                move |mut input: ResMut<Input>, mut seen: ResMut<Observations>| {
                    let observation = observe(&input);
                    if consume && !observation.drops.is_empty() {
                        assert_eq!(input.0.take_dropped_files(), observation.drops);
                    }
                    seen.ticks.push(observation);
                },
            )
            .add_systems(
                Frame,
                move |input: Res<Input>, mut seen: ResMut<Observations>| {
                    seen.frames.push(observe(&input));
                },
            );

        let mut state = InputState::default();
        let next_frame = |app: &mut App, state: &mut InputState, elapsed| {
            let frame = app.world().resource::<FrameTime>().frame + 1;
            app.world_mut().resource_mut::<Input>().0 = state.frame(frame);
            app.frame(Duration::from_millis(elapsed));
            state.consume_edges();
        };

        state.cursor_moved(10.0, 20.0);
        state.drop_file("first");
        next_frame(&mut app, &mut state, 10);
        state.cursor_moved(30.0, 40.0);
        state.drop_file("second");
        next_frame(&mut app, &mut state, 10);
        assert!(app.world().resource::<Observations>().ticks.is_empty());

        state.cursor_moved(50.0, 60.0);
        state.drop_file("third");
        state.hover_file("hovered");
        state.key(Key::KeyD, true);
        next_frame(&mut app, &mut state, 130); // three due ticks
        next_frame(&mut app, &mut state, 50); // one later tick

        let seen = app.world().resource::<Observations>();
        let observation = |drops, hovered, held, pressed| Seen {
            drops,
            hovered: if hovered {
                vec![PathBuf::from("hovered")]
            } else {
                vec![]
            },
            held,
            pressed,
        };
        assert_eq!(
            seen.ticks,
            [
                observation(
                    vec![first.clone(), second.clone(), third.clone()],
                    true,
                    true,
                    true
                ),
                observation(vec![], true, true, false),
                observation(vec![], true, true, false),
                observation(vec![], true, true, false),
            ],
            "consume={consume}: pending drops must be delivered once, in order",
        );
        assert_eq!(
            seen.frames,
            [
                observation(vec![first.clone()], false, false, false),
                observation(vec![second.clone()], false, false, false),
                observation(
                    if consume { vec![] } else { vec![third.clone()] },
                    true,
                    true,
                    true
                ),
                observation(vec![], true, true, false),
            ],
            "consume={consume}: frame systems see only their own unconsumed input",
        );
    }
}

#[test]
fn every_app_has_input() {
    let mut app = App::new();
    app.add_systems(Frame, |input: Res<Input>| {
        assert_eq!(input.0.cursor_physical(), None);
    });
    assert_eq!(
        run_headless(app, HeadlessRun::fixed(3, Duration::from_millis(50))),
        0
    );
}

#[test]
fn a_speed_changes_when_ticks_come_and_nothing_else() {
    let step = Duration::from_millis(50);
    for (speed, ticks) in [(0.5, 10), (1.0, 20), (2.0, 40)] {
        let mut app = App::new();
        app.world_mut().resource_mut::<Clock>().set_speed(speed);
        for _ in 0..100 {
            app.frame(Duration::from_millis(10));
        }
        let clock = app.world().resource::<Clock>();
        assert_eq!((clock.tick(), clock.step_duration()), (ticks, step));
        assert_eq!(clock.elapsed(), step * ticks as u32);
        assert_eq!(clock.tick_interval(), step.div_f64(speed));
        assert_eq!(clock.shown(step), step.mul_f64(speed));
    }
    // In the middle of a tick, a change of speed is no jump.
    let mut app = App::new();
    app.frame(Duration::from_millis(30));
    let mut clock = app.world_mut().resource_mut::<Clock>();
    clock.set_speed(0.25);
    assert_eq!(clock.plan(Duration::ZERO), 0);
    assert!((clock.interpolation() - 0.6).abs() < 1e-6);
    assert_eq!(clock.plan(Duration::from_millis(79)), 0);
    assert_eq!(clock.plan(Duration::from_millis(2)), 1);
    // The rate and the speed don't undo each other.
    clock.set_rate(10.0);
    assert_eq!(clock.tick_interval(), Duration::from_millis(400));
    // Frozen ticks keep the pace, and steps are whole ticks.
    clock.freeze();
    clock.plan(Duration::from_millis(800));
    assert_eq!(clock.frozen_ticks_this_frame(), 2);
    clock.step(1);
    assert_eq!(clock.plan(Duration::ZERO), 1);
    assert_eq!(clock.shown(Duration::ZERO), Duration::from_millis(100));
    // No speed is too extreme to go on.
    clock.unfreeze();
    for speed in [f64::MIN_POSITIVE, f64::MAX, 1.0] {
        clock.set_speed(speed);
        assert!(clock.plan(Duration::from_millis(1)) <= clock.max_catch_up());
        assert!(clock.interpolation().is_finite());
    }
}

#[test]
fn a_schedule_runs_only_while_all_of_its_conditions_are_true() {
    #[derive(Resource)]
    struct InUse(bool);

    let mut app = App::new();
    app.init_resource::<Log>()
        .insert_resource(InUse(false))
        .add_systems(FixedTick, logger("fixed"))
        .add_systems(PostTick, logger("post"))
        .add_schedule_condition(PostTick, |used: Res<InUse>| used.0)
        .add_schedule_condition(PostTick, |clock: Res<Clock>| clock.tick() != 3)
        // Added later, by somebody else.
        .add_systems(PostTick, |changed: Res<InUse>, mut log: ResMut<Log>| {
            log.0.push(format!("changed: {}", changed.is_changed()));
        });
    app.run_ticks(1);
    assert_eq!(log(&app), ["fixed"]);
    app.world_mut().resource_mut::<InUse>().0 = true;
    app.set_schedule_mode(PostTick, ScheduleMode::SingleThreaded);
    app.run_ticks(3);
    let mut seen = log(&app)[1..].to_vec();
    seen.retain(|s| s != "post");
    let expected = ["fixed", "changed: true", "fixed", "fixed", "changed: false"];
    assert_eq!(seen, expected);
    assert_eq!(log(&app).iter().filter(|s| *s == "post").count(), 2);
}
