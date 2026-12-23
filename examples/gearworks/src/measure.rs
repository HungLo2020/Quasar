//! `--measure many`: how long a tick takes with a great many machines, in
//! real time and without a window. `budgets.json` says how long it may take.
use crate::belt_between;
use crate::factory::*;
use quasar::math::Vec3;
use quasar::prelude::*;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_nanos(16_666_667);

/// Builds factories far away until there are so many machines, all on the
/// same wires. They work meanwhile, so that not all of them began at once.
pub fn build(factory: &mut Factory, machines: u32) -> Result<(), MachineError> {
    let mut last = None;
    while factory.len() < machines as usize {
        let pole = factory.add("pole")?;
        if let Some(last) = last.replace(pole) {
            factory.wire(last, pole)?;
        }
        let belt = |far: f32| belt_between(Vec3::ZERO, Vec3::X * far);
        let mut wired = Vec::new();
        for _ in 0..2 {
            let generator = factory.add("generator")?;
            let coal = factory.add("coal drill")?;
            factory.belt(coal, generator, belt(5.0))?;
            wired.push(generator);
        }
        let chest = factory.add("chest")?;
        let assembler = factory.add("assembler")?;
        factory.belt(assembler, chest, belt(4.0))?;
        wired.push(assembler);
        for i in 0..3 {
            let furnace = factory.add("furnace")?;
            factory.belt(furnace, assembler, belt(6.0 + i as f32))?;
            wired.push(furnace);
            for i in 0..2 {
                let drill = factory.add("iron drill")?;
                factory.belt(drill, furnace, belt(5.0 + i as f32))?;
                wired.push(drill);
            }
        }
        for one in wired {
            factory.wire(pole, one)?;
        }
        factory.tick();
    }
    Ok(())
}

/// Runs the game with them for ten seconds, and prints what
/// `tools/check_budgets.py` reads.
pub fn measure(mut app: App, what: &str, machines: u32) -> Result<(), String> {
    if what != "many" {
        return Err(format!("--measure {what}: there is only many"));
    }
    app.startup();
    app.frame(TICK);
    let world = app.world_mut();
    let mut factories = world.query::<&mut Factory>();
    let mut factory = factories.single_mut(world).map_err(|e| e.to_string())?;
    build(&mut factory, machines).map_err(|e| e.to_string())?;
    // Two minutes, until all of it is under way.
    factory.run(7200, u64::MAX);
    let before = (factory.happened(), factory.made_and_used("gear").0);
    // The same machines once more, to see what they take of a tick.
    let mut alone = factory.clone();
    let mut own = Vec::new();
    let mut times = Vec::new();
    let start = Instant::now();
    for tick in 0..600 {
        let now = Instant::now();
        app.frame(TICK);
        times.push(now.elapsed().as_secs_f64() * 1000.0);
        let now = Instant::now();
        alone.tick();
        own.push(now.elapsed().as_secs_f64() * 1000.0);
        let next = start + TICK * (tick + 1);
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    let world = app.world_mut();
    let factory = factories.single(world).map_err(|e| e.to_string())?;
    let happened = (factory.happened() - before.0) / 600;
    let gears = factory.made_and_used("gear").0 - before.1;
    let machines = factory.len();
    let mut away = factory.clone();
    let now = Instant::now();
    away.run(60 * 600, u64::MAX);
    let away = now.elapsed().as_secs_f64() * 1000.0;
    let (mean, p99, max) = sum_up(&mut times);
    let (own_mean, own_p99, _) = sum_up(&mut own);
    println!(
        "gearworks many machines_mean_ms={own_mean:.3} machines_p99_ms={own_p99:.3} \
         tick_mean_ms={mean:.3} tick_p99_ms={p99:.3} tick_max_ms={max:.3} \
         ten_minutes_away_ms={away:.0} machines={machines} happened_each_tick={happened} \
         gears={gears}"
    );
    if gears < u64::from(machines as u32) / 20 {
        return Err(format!("they made only {gears} gears"));
    }
    Ok(())
}

/// The mean, what 99 of 100 stay under, and the most.
fn sum_up(times: &mut [f64]) -> (f64, f64, f64) {
    times.sort_by(f64::total_cmp);
    let mean = times.iter().sum::<f64>() / times.len() as f64;
    (mean, times[times.len() * 99 / 100], times[times.len() - 1])
}
