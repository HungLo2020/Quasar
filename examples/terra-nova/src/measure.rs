//! `--measure fly` and `--measure grow`: how long a tick takes, in real time
//! and without a window. `budgets.json` says how long it may take.
use crate::Player;
use crate::land::Planet;
use crate::values::WorldValues;
use quasar::math::Vec3;
use quasar::prelude::*;
use quasar::terrain::TerrainShape;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_nanos(16_666_667);

/// Makes the planet as alive as that, now, and changes the time of day.
pub fn set(app: &mut App, life: Option<f32>, hour: Option<f32>) {
    let world = app.world_mut();
    let mut air = world.query::<(&mut WorldValues, &mut DayTime)>();
    for (mut values, mut time) in air.iter_mut(world) {
        if let Some(life) = life {
            values.set("life", f64::from(life));
        }
        if let Some(hour) = hour {
            time.hour = hour.rem_euclid(24.0);
        }
    }
}

/// Runs a game for some seconds and prints what `tools/check_budgets.py`
/// reads.
pub fn measure(mut app: App, what: &str, seconds: f32) -> Result<(), String> {
    let fly = match what {
        "fly" => true,
        "grow" => false,
        _ => return Err(format!("--measure {what}: there is only fly and grow")),
    };
    app.startup();
    set(&mut app, Some(if fly { 1.0 } else { 0.0 }), None);
    let planet = Planet::new(11);
    let home = crate::home(&planet);
    let settle = arrive(&mut app)?;
    let mut times = Vec::new();
    let mut late = 0;
    let ticks = (seconds * 60.0) as u32;
    let start = Instant::now();
    for tick in 0..ticks {
        if fly {
            // 200 units a second, low over the land, on a wide curve.
            let along = tick as f32 / 60.0 * 200.0;
            let (x, z) = (home.x + along, home.z + (along / 900.0).sin() * 500.0);
            at(
                &mut app,
                Vec3::new(x, planet.height(x, z).max(0.0) + 25.0, z),
            );
        } else {
            // From bare to green and back.
            let part = tick as f32 / ticks as f32;
            set(&mut app, Some(1.0 - (part * 2.0 - 1.0).abs()), None);
        }
        let now = Instant::now();
        app.frame(TICK);
        times.push(now.elapsed().as_secs_f64() * 1000.0);
        late += u32::from(fly && !there(&mut app));
        let next = start + TICK * (tick + 1);
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    let mean = times.iter().sum::<f64>() / times.len().max(1) as f64;
    times.sort_by(f64::total_cmp);
    let part = |p: f64| times[((times.len() - 1) as f64 * p) as usize];
    println!(
        "terra-nova {what} settle_ms={settle:.1} tick_mean_ms={mean:.3} tick_p99_ms={:.3} \
         tick_max_ms={:.3} late_ticks={late}",
        part(0.99),
        part(1.0),
    );
    Ok(())
}

/// Until all that is seen is loaded; tells how long it took, in
/// milliseconds.
fn arrive(app: &mut App) -> Result<f64, String> {
    let start = Instant::now();
    for _ in 0..3 {
        app.frame(TICK);
    }
    loop {
        app.frame(TICK);
        let world = app.world_mut();
        let mut views = world.query::<(&TerrainView, &FoliageView)>();
        let mut views = views.iter(world);
        if views
            .next()
            .is_some_and(|(l, p)| !l.is_loading() && !p.is_loading())
        {
            return Ok(start.elapsed().as_secs_f64() * 1000.0);
        }
        if start.elapsed().as_secs() > 60 {
            return Err("the planet never came".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn at(app: &mut App, to: Vec3) {
    let world = app.world_mut();
    let mut players = world.query::<(&mut Transform, &mut Player)>();
    for (mut place, mut player) in players.iter_mut(world) {
        place.translation = to;
        (player.flies, player.turn) = (true, -1.57);
    }
}

/// Whether the ground below the player is there, and fine.
fn there(app: &mut App) -> bool {
    let world = app.world_mut();
    let mut players = world.query_filtered::<&GlobalTransform, With<Player>>();
    let me = players.iter(world).next().map(|t| t.translation());
    let mut views = world.query::<(&TerrainLand, &TerrainView)>();
    let (Some(me), Some((land, view))) = (me, views.iter(world).next()) else {
        return false;
    };
    let point = |v: f32| (v / land.spacing()).floor() as i32;
    let (x, z) = (point(me.x), point(me.z));
    let below = view.drawn().iter().find(|d| {
        let area = d.tile.node.area();
        (area.from.0..area.to.0).contains(&x) && (area.from.1..area.to.1).contains(&z)
    });
    below.is_some_and(|d| d.tile.node.level <= 1)
}
