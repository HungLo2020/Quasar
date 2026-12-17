//! A minimal headless runtime app: a 20 Hz ordered tick moving entities in
//! insertion order, run for two simulated seconds.
//!
//! cargo run -p quasar-runtime --example runtime-headless

use quasar_runtime::prelude::*;
use std::time::Duration;

struct Ticking;

#[derive(Component)]
struct Position(i64);

fn spawn(mut commands: Commands) {
    for i in 0..5 {
        commands.spawn((Position(i * 10), InOrder::<Ticking>::new()));
    }
}

fn tick(world: &mut World) {
    run_in_order::<Ticking>(world, |world, e| {
        world.get_mut::<Position>(e).unwrap().0 += 1;
    });
}

fn report(clock: Res<Clock>, q: Query<&Position>, mut exit: ResMut<AppExit>) {
    if clock.tick() == 40 {
        let sum: i64 = q.iter().map(|p| p.0).sum();
        println!("tick {} sum {sum}", clock.tick());
        exit.request(0);
    }
}

fn main() {
    let mut app = App::new();
    app.init_resource::<EntityOrder<Ticking>>()
        .set_schedule_mode(FixedTick, ScheduleMode::Ordered)
        .add_systems(Startup, spawn)
        .add_systems(FixedTick, (tick, report));
    std::process::exit(run_headless(
        app,
        HeadlessRun::fixed(1000, Duration::from_millis(50)),
    ));
}
