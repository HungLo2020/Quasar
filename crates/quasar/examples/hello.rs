//! The smallest game on Quasar: three balls that fall and bounce, without a
//! window.
//!
//! ```sh
//! cargo run -p quasar --example hello --features tools
//! cargo run -p quasar --example hello --features tools -- +set gravity 2
//! ```
//!
//! With `--remote 127.0.0.1:7777` it runs until another program tells it to
//! stop, and answers what that program asks.

use quasar::prelude::*;
use std::time::Duration;

#[derive(Component)]
struct Height(f64);

#[derive(Component, Default)]
struct Speed(f64);

#[derive(Resource, Default)]
struct Bounces(u32);

fn spawn(mut commands: Commands) {
    for height in [10.0, 11.0, 12.0] {
        commands.spawn((Height(height), Speed::default()));
    }
}

fn fall(
    clock: Res<Clock>,
    cvars: Res<Cvars>,
    mut bounces: ResMut<Bounces>,
    mut balls: Query<(&mut Height, &mut Speed)>,
) {
    let seconds = clock.step_duration().as_secs_f64();
    let gravity = cvars.float("gravity").unwrap_or(9.8);
    for (mut height, mut speed) in &mut balls {
        speed.0 -= gravity * seconds;
        height.0 += speed.0 * seconds;
        if height.0 < 0.0 {
            height.0 = -height.0;
            speed.0 *= -0.8;
            bounces.0 += 1;
        }
    }
}

fn report(clock: Res<Clock>, bounces: Res<Bounces>, balls: Query<&Height>) {
    if clock.tick().is_multiple_of(20) {
        let heights: Vec<_> = balls.iter().map(|h| format!("{:.2}", h.0)).collect();
        println!("{} bounces, heights {}", bounces.0, heights.join(" "));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let remote = args.iter().position(|arg| arg == "--remote");
    let listen = remote.and_then(|at| args.get(at + 1)).cloned();

    let mut app = App::new();
    app.add_plugins(RemoteControlPlugin {
        listen,
        stdio: false,
    })
    .add_cvar("gravity", 9.8, CvarFlags::NONE, "How fast things fall")
    .init_resource::<Bounces>()
    .add_systems(Startup, spawn)
    .add_systems(FixedTick, (fall, report).chain());
    let _ = app.world_mut().resource_mut::<Cvars>().apply_args(&args);

    let run = if remote.is_some() {
        HeadlessRun {
            frames: None,
            time: TimeSource::Real,
        }
    } else {
        HeadlessRun::fixed(200, Duration::from_millis(50))
    };
    std::process::exit(run_headless(app, run));
}
