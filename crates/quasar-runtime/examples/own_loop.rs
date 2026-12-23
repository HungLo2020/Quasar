//! A game that keeps its own loop and its own data, and lets Quasar run its
//! systems once a frame.
//!
//! cargo run -p quasar-runtime --example own_loop

use quasar_runtime::prelude::*;
use std::time::Duration;

const FRAME: Duration = Duration::from_millis(50);

/// The game's own array of monsters. Systems see it as a resource.
#[derive(Resource)]
struct Monsters(Vec<i32>);

/// What the game did before it had an engine, still called from its loop.
fn old_update(monsters: &mut Monsters) {
    for health in &mut monsters.0 {
        *health -= 7;
    }
}

/// New code can be a system, and work on the same data.
fn bury_the_dead(clock: Res<Clock>, mut monsters: ResMut<Monsters>) {
    let before = monsters.0.len();
    monsters.0.retain(|health| *health > 0);
    let dead = before - monsters.0.len();
    if dead > 0 {
        println!("tick {}: {dead} died", clock.tick());
    }
}

fn main() {
    let mut app = App::new();
    app.insert_resource(Monsters(vec![20, 50, 100]))
        .add_systems(FixedTick, bury_the_dead);

    while !app.world().resource::<Monsters>().0.is_empty() {
        old_update(&mut app.world_mut().resource_mut::<Monsters>());
        app.frame(FRAME);
    }
}
