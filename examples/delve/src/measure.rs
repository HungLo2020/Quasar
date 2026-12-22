//! `--measure race` and `--measure hunt`: how long a tick takes, in real
//! time and without a window. `budgets.json` says how long it may take.
use crate::{Crawler, Crawlers, Player};
use quasar::math::Vec3;
use quasar::prelude::*;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_nanos(16_666_667);

/// Runs a game for some seconds and prints what `tools/check_budgets.py`
/// reads.
pub fn measure(mut app: App, what: &str, seconds: f32) -> Result<(), String> {
    let race = match what {
        "race" => true,
        "hunt" => false,
        _ => return Err(format!("--measure {what}: there is only race and hunt")),
    };
    // The race has some on its way; the hunt brings its own.
    app.world_mut().resource_mut::<Crawlers>().most = if race { 8 } else { 0 };
    app.startup();
    let settle = arrive(&mut app)?;
    let land = crate::land::Land::new(5);
    let depth = land.shaft(4200).bottom + 200;
    if race {
        at(&mut app, 4200.0, depth);
        arrive(&mut app)?;
    } else {
        for i in 0..60 {
            let x = 4140 + i * 2;
            let place = Vec3::new(x as f32 + 0.5, 1.0 - land.surface(x) as f32, 0.0);
            app.world_mut().spawn(crate::crawler(place));
        }
    }
    let mut times = Vec::new();
    let (mut late, mut moving) = (0, 0);
    let ticks = (seconds * 60.0) as u32;
    let start = Instant::now();
    for tick in 0..ticks {
        if race {
            // A tile a tick, up and down through the caves: 60 tiles a
            // second is several times as fast as anyone falls.
            let along = tick as f32;
            let deep = depth + ((along / 90.0).sin() * 90.0) as i32;
            at(&mut app, 4200.0 + along, deep);
        } else {
            // To and fro over the hills.
            let x = 4200.0 + (tick as f32 / 200.0).sin() * 40.0;
            at(&mut app, x, land.surface(x as i32) - 1);
        }
        let now = Instant::now();
        app.frame(TICK);
        times.push(now.elapsed().as_secs_f64() * 1000.0);
        late += u32::from(!there(&mut app));
        moving = moving.max(hunting(&mut app));
        let next = start + TICK * (tick + 1);
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    let mean = times.iter().sum::<f64>() / times.len().max(1) as f64;
    times.sort_by(f64::total_cmp);
    let part = |p: f64| times[((times.len() - 1) as f64 * p) as usize];
    println!(
        "delve {what} settle_ms={:.1} tick_mean_ms={mean:.3} tick_p99_ms={:.3} tick_max_ms={:.3} \
         late_ticks={late} hunting={moving}",
        settle,
        part(0.99),
        part(1.0),
    );
    if late > 0 {
        return Err(format!("the ground wasn't there in {late} ticks"));
    }
    if !race && moving < 40 {
        return Err(format!("only {moving} crawlers were on their way"));
    }
    Ok(())
}

/// Until all that is near the player is loaded; tells how long it took, in
/// milliseconds.
fn arrive(app: &mut App) -> Result<f64, String> {
    let start = Instant::now();
    app.frame(TICK);
    loop {
        app.frame(TICK);
        if settled(app) {
            return Ok(start.elapsed().as_secs_f64() * 1000.0);
        }
        if start.elapsed().as_secs() > 30 {
            return Err("the world never came".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn at(app: &mut App, x: f32, row: i32) {
    let world = app.world_mut();
    let mut q = world.query_filtered::<(&mut Transform, &mut Player), With<Player>>();
    for (mut place, mut player) in q.iter_mut(world) {
        place.translation.x = x;
        place.translation.y = -(row as f32) - 0.09;
        player.safe = u32::MAX;
    }
}

fn settled(app: &mut App) -> bool {
    let world = app.world_mut();
    let mut q = world.query::<&TileWorldState>();
    let stats = q.iter(world).next().map(TileWorldState::stats);
    stats.is_some_and(|s| s.loading == 0 && s.loaded > 0)
}

/// Whether all that the player could see is loaded.
fn there(app: &mut App) -> bool {
    let world = app.world_mut();
    let mut q = world.query_filtered::<&Transform, With<Player>>();
    let me = q.iter(world).next().map(|t| t.translation);
    let mut q = world.query::<&TileGrid>();
    let (Some(me), Some(grid)) = (me, q.iter(world).next()) else {
        return false;
    };
    let (x, y) = (me.x as i32, -me.y as i32);
    [(-25, -14), (25, -14), (-25, 14), (25, 14)]
        .iter()
        .all(|(a, b)| grid.is_loaded(x + a, y + b))
}

fn hunting(app: &mut App) -> usize {
    let world = app.world_mut();
    let mut q = world.query_filtered::<&AgentState, With<Crawler>>();
    let moving = |s: &&AgentState| s.status == AgentStatus::Moving;
    q.iter(world).filter(moving).count()
}
