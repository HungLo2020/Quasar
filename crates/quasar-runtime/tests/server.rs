//! Server loops: pacing, between-ticks work, frozen ticks, idle pause,
//! sprints, and the listen server on its own thread.

use quasar_runtime::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Resource, Default)]
struct Counts {
    ticks: u64,
    frozen: u64,
    work: u64,
}

#[derive(Resource, Default)]
struct Log(Vec<&'static str>);

fn counting_app(rate: f64) -> App {
    let mut app = App::new();
    app.set_clock(Clock::new(rate, 4))
        .init_resource::<Counts>()
        .add_systems(FixedTick, |mut c: ResMut<Counts>| c.ticks += 1)
        .add_systems(FrozenTick, |mut c: ResMut<Counts>| c.frozen += 1);
    app
}

/// Runs the server on a thread for `time`, then stops it and returns the app
/// state the closure extracts at `Shutdown`.
fn run_for<T: Send + 'static>(
    app: impl FnOnce() -> App + Send + 'static,
    run: ServerRun,
    time: Duration,
    read: impl Fn(&World) -> T + Send + Sync + 'static,
) -> T {
    let out = Arc::new(Mutex::new(None));
    let slot = out.clone();
    let read = Arc::new(read);
    let mut server = ListenServer::spawn(
        move || {
            let mut app = app();
            app.add_systems(Shutdown, move |world: &mut World| {
                *slot.lock().unwrap() = Some(read(world));
            });
            app
        },
        run,
    )
    .unwrap();
    thread::sleep(time);
    let status = server.stop(|_, _| {});
    assert_eq!(status, ServerStatus::Stopped(0));
    out.lock().unwrap().take().expect("shutdown ran")
}

#[test]
fn frame_loop_runs_frozen_ticks_while_frozen() {
    let mut app = counting_app(20.0);
    app.world_mut().resource_mut::<Clock>().freeze();
    app.frame(Duration::from_millis(100));
    let counts = app.world().resource::<Counts>();
    assert_eq!((counts.ticks, counts.frozen), (0, 2));
    assert_eq!(app.world().resource::<Clock>().tick(), 0);
    // A requested step replaces one frozen tick.
    app.world_mut().resource_mut::<Clock>().step(1);
    app.frame(Duration::from_millis(100));
    let counts = app.world().resource::<Counts>();
    assert_eq!((counts.ticks, counts.frozen), (1, 3));
}

#[test]
fn sprint_restores_the_clock_and_reports() {
    let mut app = counting_app(20.0);
    {
        let mut clock = app.world_mut().resource_mut::<Clock>();
        clock.freeze();
        clock.set_sprint_budget(Duration::from_secs(30));
        clock.sprint(300);
        assert!(clock.is_sprinting());
    }
    app.frame(Duration::ZERO);
    app.frame(Duration::ZERO);
    let clock = app.world().resource::<Clock>();
    assert_eq!(clock.tick(), 300);
    assert!(
        clock.is_frozen(),
        "the clock is frozen again after the sprint"
    );
    let report = clock.last_sprint().expect("sprint report");
    assert_eq!(report.ticks, 300);
    assert!(!report.stopped);
}

#[test]
fn run_server_stops_after_max_ticks_and_runs_shutdown() {
    let mut app = counting_app(500.0);
    let over = Arc::new(AtomicBool::new(false));
    let flag = over.clone();
    app.add_systems(Shutdown, move || flag.store(true, Ordering::Relaxed));
    let handle = ServerHandle::new();
    app.insert_resource(handle.clone());
    let start = Instant::now();
    let code = run_server(
        app,
        ServerRun {
            max_ticks: Some(50),
            ..ServerRun::default()
        },
    );
    assert_eq!(code, 0);
    assert_eq!(handle.status(), ServerStatus::Stopped(0));
    assert_eq!(handle.tick(), 50);
    assert!(over.load(Ordering::Relaxed));
    // 50 ticks at 500 Hz pace to about 100 ms.
    assert!(start.elapsed() >= Duration::from_millis(90));
}

#[test]
fn stage_order_is_configurable() {
    let mut app = App::new();
    app.set_clock(Clock::new(1000.0, 1))
        .init_resource::<Log>()
        .add_systems(InputSchedule, |mut log: ResMut<Log>| log.0.push("input"))
        .add_systems(FixedTick, |mut log: ResMut<Log>| log.0.push("tick"))
        .add_systems(BetweenTicks, |mut log: ResMut<Log>| log.0.push("between"));
    let log = run_for(
        move || app,
        ServerRun {
            order: vec![LoopStage::Ticks, LoopStage::BetweenTicks, LoopStage::Input],
            ..ServerRun::default()
        },
        Duration::from_millis(30),
        |world| world.resource::<Log>().0.clone(),
    );
    // BetweenTicks runs again while it waits for the next tick.
    let mut stages = log.clone();
    stages.dedup();
    assert_eq!(&stages[..4], ["tick", "between", "input", "tick"]);
}

#[derive(Resource, Default)]
struct Queue {
    done: u64,
}

/// A 20 ms tick that takes 30 ms, and a background queue where each item
/// takes 1 ms and more is always waiting. One tick per iteration, as in a
/// simple server loop.
fn overrunning_app(policy: FixedRate) -> App {
    let mut app = counting_app(50.0);
    app.set_clock(Clock::new(50.0, 1))
        .insert_resource(ServerPacing::new(policy))
        .init_resource::<Queue>()
        .add_systems(FixedTick, |_: ResMut<Counts>| {
            thread::sleep(Duration::from_millis(30))
        })
        .add_systems(
            BetweenTicks,
            |mut q: ResMut<Queue>, mut work: ResMut<BetweenTicksWork>| {
                thread::sleep(Duration::from_millis(1));
                q.done += 1;
                work.more();
            },
        );
    app
}

#[test]
fn between_ticks_deadline_gives_overrunning_ticks_background_time() {
    let read = |w: &World| (w.resource::<Counts>().ticks, w.resource::<Queue>().done);
    let (ticks, starved) = run_for(
        || overrunning_app(FixedRate::default()),
        ServerRun::default(),
        Duration::from_millis(600),
        read,
    );
    assert!(ticks > 5);
    // Every tick overran, so the deadline (the next tick) has passed:
    // one pass per iteration.
    assert!(starved <= ticks + 2, "{starved} items in {ticks} ticks");
    let (ticks, fed) = run_for(
        || {
            overrunning_app(FixedRate {
                min_background: Duration::from_millis(20),
            })
        },
        ServerRun::default(),
        Duration::from_millis(600),
        read,
    );
    assert!(ticks > 5);
    // A full step (20 ms) of background work after each tick.
    assert!(fed >= ticks * 8, "{fed} items in {ticks} ticks");
}

/// Ticks after a skip: the policy logs how far behind it was.
struct Recording {
    inner: FixedRate,
    skipped: Arc<Mutex<Vec<Duration>>>,
}

impl PacingPolicy for Recording {
    fn decide(&mut self, ctx: &PacingContext) -> PacingDecision {
        self.inner.decide(ctx)
    }
    fn skipped(&mut self, behind: Duration) {
        self.skipped.lock().unwrap().push(behind);
    }
}

#[test]
fn a_server_that_falls_behind_skips_ahead_instead_of_replaying() {
    let skipped = Arc::new(Mutex::new(Vec::new()));
    let policy = Recording {
        inner: FixedRate::default(),
        skipped: skipped.clone(),
    };
    let (ticks, skips) = run_for(
        move || {
            let mut app = counting_app(50.0);
            // Catch up at most 2 ticks; a 100 ms tick is 5 steps.
            app.set_clock(Clock::new(50.0, 2))
                .insert_resource(ServerPacing::new(policy))
                .add_systems(FixedTick, |_: ResMut<Counts>| {
                    thread::sleep(Duration::from_millis(100))
                });
            app
        },
        ServerRun::default(),
        Duration::from_millis(700),
        |w| {
            (
                w.resource::<Counts>().ticks,
                w.resource::<ServerLoopStats>().skips,
            )
        },
    );
    assert!(skips >= 2, "{skips} skips");
    // Without skipping, catching up would run about 35 ticks.
    assert!(ticks <= 9, "{ticks} ticks");
    assert!(
        skipped
            .lock()
            .unwrap()
            .iter()
            .all(|b| *b >= Duration::from_millis(40))
    );
}

#[test]
fn frozen_server_runs_only_the_frozen_subset() {
    let (ticks, frozen) = run_for(
        || {
            let mut app = counting_app(100.0);
            app.world_mut().resource_mut::<Clock>().freeze();
            app.world_mut().resource_mut::<Clock>().step(3);
            app
        },
        ServerRun::default(),
        Duration::from_millis(200),
        |w| {
            let c = w.resource::<Counts>();
            (c.ticks, c.frozen)
        },
    );
    assert_eq!(ticks, 3);
    assert!(frozen >= 5, "{frozen} frozen ticks");
}

#[test]
fn idle_pause_stops_ticks_but_not_background_work() {
    let (ticks, work, paused) = run_for(
        || {
            let mut app = counting_app(100.0);
            app.insert_resource(ServerIdle(true))
                .add_systems(BetweenTicks, |mut c: ResMut<Counts>| c.work += 1);
            app
        },
        ServerRun {
            idle_pause_after: Some(Duration::from_millis(30)),
            ..ServerRun::default()
        },
        Duration::from_millis(300),
        |w| {
            (
                w.resource::<Counts>().ticks,
                w.resource::<Counts>().work,
                w.resource::<ServerLoopStats>().idle_paused,
            )
        },
    );
    assert!(paused);
    assert!(ticks <= 6, "{ticks} ticks while idle");
    assert!(work >= 20, "{work} background passes");
}

#[test]
fn server_sprint_runs_without_waits_and_reports() {
    let (ticks, report, frozen) = run_for(
        || {
            let mut app = counting_app(20.0);
            app.add_systems(Startup, |mut clock: ResMut<Clock>| {
                clock.freeze();
                clock.sprint(400);
            });
            app
        },
        ServerRun::default(),
        Duration::from_millis(400),
        |w| {
            let clock = w.resource::<Clock>();
            (
                w.resource::<Counts>().ticks,
                w.resource::<ServerLoopStats>().last_sprint,
                clock.is_frozen(),
            )
        },
    );
    // 400 ticks at 20 Hz would take 20 s.
    assert_eq!(ticks, 400);
    assert_eq!(report.expect("sprint report").ticks, 400);
    assert!(frozen, "the clock is frozen again after the sprint");
}

#[test]
fn listen_server_keeps_its_own_pace_pauses_and_saves() {
    let handle = ServerHandle::new();
    let saved = Arc::new(Mutex::new(false));
    let saved_by_server = saved.clone();
    let mut server = ListenServer::spawn_with(
        handle.clone(),
        move || {
            let mut app = counting_app(20.0);
            app.set_role(Role::Server)
                .add_systems(Shutdown, move |handle: Res<ServerHandle>| {
                    for chunk in 0..4 {
                        handle.report_progress(chunk as f32 / 4.0, "Saving world");
                        thread::sleep(Duration::from_millis(10));
                    }
                    *saved_by_server.lock().unwrap() = true;
                });
            app
        },
        ServerRun::default(),
    )
    .unwrap();

    // The client renders at 4 fps; the server ticks at 20 Hz regardless.
    let mut client = App::new();
    client.set_role(Role::Client);
    let start = Instant::now();
    for _ in 0..4 {
        client.update();
        thread::sleep(Duration::from_millis(250));
    }
    let ticks = handle.tick() as f64;
    let expected = start.elapsed().as_secs_f64() * 20.0;
    assert!(
        ticks >= expected * 0.75 && ticks <= expected + 2.0,
        "{ticks} ticks in {:?}",
        start.elapsed()
    );

    // Pause: no ticks, and resume does not replay the paused time.
    handle.pause();
    thread::sleep(Duration::from_millis(80));
    assert_eq!(handle.status(), ServerStatus::Paused);
    let paused_at = handle.tick();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(handle.tick(), paused_at);
    handle.resume();
    thread::sleep(Duration::from_millis(120));
    let after = handle.tick() - paused_at;
    assert!((1..=4).contains(&after), "{after} ticks after resume");

    let mut seen = Vec::new();
    let status = server.stop(|_, progress| {
        if let Some(p) = progress
            && seen.last() != Some(&p.fraction)
        {
            seen.push(p.fraction);
        }
    });
    assert_eq!(status, ServerStatus::Stopped(0));
    assert!(*saved.lock().unwrap());
    assert!(seen.len() >= 2, "progress seen: {seen:?}");
}

#[derive(Resource, Default)]
struct Heard(Vec<ServerEvent>);

fn client_with(server: ListenServer) -> App {
    let mut client = App::new();
    client
        .set_role(Role::Client)
        .add_plugins(ListenServerPlugin::new(server))
        .init_resource::<Heard>()
        .add_systems(
            Frame,
            |mut events: MessageReader<ServerEvent>, mut heard: ResMut<Heard>| {
                heard.0.extend(events.read().cloned());
            },
        );
    client
}

fn frames_until_heard(client: &mut App) -> Vec<ServerEvent> {
    for _ in 0..200 {
        client.frame(Duration::from_millis(10));
        if !client.world().resource::<Heard>().0.is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    client.world().resource::<Heard>().0.clone()
}

#[test]
fn server_errors_reach_the_client_app() {
    let server = ListenServer::spawn(
        || {
            let mut app = counting_app(100.0);
            app.add_systems(FixedTick, |c: Res<Counts>| {
                if c.ticks == 3 {
                    panic!("chunk 3 is corrupt");
                }
            });
            app
        },
        ServerRun::default(),
    )
    .unwrap();
    let mut client = client_with(server);
    let heard = frames_until_heard(&mut client);
    assert_eq!(heard.len(), 1);
    let ServerEvent::Failed(message) = &heard[0] else {
        panic!("expected a failure, got {heard:?}");
    };
    assert!(message.contains("chunk 3 is corrupt"), "{message}");

    let server = ListenServer::spawn(
        || {
            let mut app = counting_app(100.0);
            app.add_systems(FixedTick, |mut exit: ResMut<AppExit>| {
                exit.fail("disk full")
            });
            app
        },
        ServerRun::default(),
    )
    .unwrap();
    let mut client = client_with(server);
    assert_eq!(
        frames_until_heard(&mut client),
        [ServerEvent::Failed("disk full".into())]
    );
}

#[test]
fn client_shutdown_stops_the_server_after_it_saves() {
    let saved = Arc::new(Mutex::new(false));
    let flag = saved.clone();
    let server = ListenServer::spawn(
        move || {
            let mut app = counting_app(20.0);
            app.add_systems(Shutdown, move || *flag.lock().unwrap() = true);
            app
        },
        ServerRun::default(),
    )
    .unwrap();
    let handle = server.handle().clone();
    let mut client = client_with(server);
    client.frame(Duration::from_millis(10));
    client.shutdown();
    assert!(*saved.lock().unwrap());
    assert_eq!(handle.status(), ServerStatus::Stopped(0));
}

#[test]
fn fixed_rate_drop_whole_skips_past_the_cap_and_keeps_the_phase() {
    let mut clock = Clock::new(20.0, 10);
    clock.set_backlog(Backlog::DropWhole);
    let start = Instant::now();
    let now = start + Duration::from_millis(5025);
    let mut policy = FixedRate::default();
    let ctx = |ran| PacingContext {
        now,
        next_tick: start,
        clock: &clock,
        ticks_this_iteration: ran,
    };
    // 101 ticks due (the one at `start` plus 100 whole steps behind): skip
    // 91 of them so exactly the cap remains due, 25 ms into a step.
    assert_eq!(
        policy.decide(&ctx(0)),
        PacingDecision::SkipTo(start + Duration::from_millis(91 * 50))
    );
    let skipped = PacingContext {
        now,
        next_tick: start + Duration::from_millis(91 * 50),
        clock: &clock,
        ticks_this_iteration: 0,
    };
    assert_eq!(policy.decide(&skipped), PacingDecision::Tick);
}

#[test]
fn listen_server_builder_names_the_thread_and_sets_its_stack() {
    let seen = Arc::new(Mutex::new(None));
    let record = seen.clone();
    let server = ListenServer::builder()
        .thread_name("game-server")
        .stack_size(8 << 20)
        .spawn(
            move || {
                *record.lock().unwrap() = thread::current().name().map(str::to_owned);
                // Deep enough to overflow a 2 MiB stack, fine in 8 MiB.
                fn deep(n: u32) -> u64 {
                    let pad = std::hint::black_box([n as u8; 4096]);
                    if n == 0 {
                        pad[0] as u64
                    } else {
                        deep(n - 1) + pad[1] as u64
                    }
                }
                std::hint::black_box(deep(1000));
                counting_app(20.0)
            },
            ServerRun {
                max_ticks: Some(1),
                ..ServerRun::default()
            },
        )
        .unwrap();
    while !server.status().is_finished() {
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(server.status(), ServerStatus::Stopped(0));
    assert_eq!(seen.lock().unwrap().as_deref(), Some("game-server"));
}

#[test]
fn a_server_runs_its_ticks_at_the_speed_of_the_clock() {
    for (speed, millis) in [(0.5, 800), (1.0, 400), (2.0, 200)] {
        let mut app = counting_app(50.0);
        app.world_mut().resource_mut::<Clock>().set_speed(speed);
        app.add_systems(Shutdown, |stats: Res<ServerLoopStats>| {
            assert_eq!(stats.skips, 0);
        });
        let run = ServerRun {
            max_ticks: Some(21),
            ..ServerRun::default()
        };
        let start = Instant::now();
        assert_eq!(run_server(app, run), 0);
        let (took, wanted) = (start.elapsed(), Duration::from_millis(millis));
        assert!(took >= wanted, "{took:?} at {speed}");
        assert!(took < wanted * 2, "{took:?} at {speed}");
    }
}

#[test]
fn a_server_that_is_sped_up_does_not_wait_for_the_slow_tick() {
    let mut app = counting_app(50.0);
    // A tick every 200 seconds.
    app.world_mut().resource_mut::<Clock>().set_speed(1e-4);
    app.add_systems(BetweenTicks, |mut clock: ResMut<Clock>| {
        clock.set_speed(1.0);
    });
    let run = ServerRun {
        max_ticks: Some(3),
        ..ServerRun::default()
    };
    let start = Instant::now();
    assert_eq!(run_server(app, run), 0);
    assert!(start.elapsed() < Duration::from_secs(20));
}
