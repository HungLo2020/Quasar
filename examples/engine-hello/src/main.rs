//! The smallest game on Quasar's integrated engine layer: only the `quasar`
//! umbrella crate in Cargo.toml, ECS derives through it, an ordered 20 Hz
//! tick, a cvar and the remote-control API.
//!
//! ```sh
//! cargo run -p engine-hello                     # 100 headless ticks
//! cargo run -p engine-hello -- --remote 127.0.0.1:7777 +set gravity 2
//! ```

use quasar::prelude::*;
use std::time::Duration;

struct Movers;

#[derive(Component, Debug)]
struct Height(f64);

#[derive(Component)]
struct Velocity(f64);

#[derive(Resource, Default)]
struct Bounces(u32);

fn spawn(mut commands: Commands) {
    for i in 0..3 {
        commands.spawn((
            Height(10.0 + f64::from(i)),
            Velocity(0.0),
            InOrder::<Movers>::new(),
        ));
    }
}

fn fall(world: &mut World) {
    let gravity = world.resource::<Cvars>().float("gravity").unwrap_or(1.0);
    run_in_order::<Movers>(world, |world, e| {
        let mut entity = world.entity_mut(e);
        let mut v = entity.get::<Velocity>().unwrap().0 - gravity * 0.05;
        let mut h = entity.get::<Height>().unwrap().0 + v * 0.05;
        if h < 0.0 {
            h = -h;
            v = -v * 0.8;
            world.resource_mut::<Bounces>().0 += 1;
            entity = world.entity_mut(e);
        }
        entity.get_mut::<Velocity>().unwrap().0 = v;
        entity.get_mut::<Height>().unwrap().0 = h;
    });
}

fn report(clock: Res<Clock>, bounces: Res<Bounces>, q: Query<&Height>) {
    if clock.tick().is_multiple_of(20) {
        let heights: Vec<String> = q.iter().map(|h| format!("{:.2}", h.0)).collect();
        println!(
            "tick {:>4}  bounces {:>3}  heights {}",
            clock.tick(),
            bounces.0,
            heights.join(" ")
        );
    }
}

pub fn build(args: &[String]) -> App {
    let mut app = App::new();
    let remote = args
        .iter()
        .position(|a| a == "--remote")
        .and_then(|i| args.get(i + 1))
        .cloned();
    app.add_plugins(RemoteControlPlugin {
        listen: remote,
        stdio: false,
    })
    .add_cvar(
        "gravity",
        1.0,
        CvarFlags::NONE,
        "Gravity in units per second squared",
    )
    .set_schedule_mode(FixedTick, ScheduleMode::Ordered)
    .init_resource::<EntityOrder<Movers>>()
    .init_resource::<Bounces>()
    .add_systems(Startup, spawn)
    .add_systems(FixedTick, (fall, report));
    let _ = app.world_mut().resource_mut::<Cvars>().apply_args(args);
    app
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let app = build(&args);
    let frames = if args.iter().any(|a| a == "--remote") {
        None
    } else {
        Some(100)
    };
    let run = HeadlessRun {
        frames,
        time: if frames.is_some() {
            TimeSource::Fixed(Duration::from_millis(50))
        } else {
            TimeSource::Real
        },
    };
    std::process::exit(run_headless(app, run));
}
