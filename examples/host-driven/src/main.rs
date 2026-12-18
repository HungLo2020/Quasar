//! cargo run -p host-driven -- [--frames N] [--remote 127.0.0.1:7798] [--wait SECONDS]

use std::time::{Duration, Instant};

fn main() {
    let mut frames = 100u64;
    let mut remote = None;
    let mut wait = 0u64;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().expect("missing value");
        match arg.as_str() {
            "--frames" => frames = value().parse().expect("--frames N"),
            "--remote" => remote = Some(value()),
            "--wait" => wait = value().parse().expect("--wait SECONDS"),
            other => {
                eprintln!("unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let mut app = host_driven::build_app(remote);
    host_driven::run(&mut app, frames);
    // Keep serving tools for a while (the legacy loop idles).
    let until = Instant::now() + Duration::from_secs(wait);
    while Instant::now() < until && app.exit_requested().is_none() {
        app.frame(Duration::ZERO);
        std::thread::sleep(Duration::from_millis(10));
    }
    let world = app.world();
    let ents = world.resource::<host_driven::Gentities>();
    let streams = world.resource::<quasar_world::WorldStreams>();
    let streamer = streams.streamer(host_driven::OVERWORLD).unwrap();
    let cells: Vec<_> = world
        .resource::<host_driven::ChunkTable>()
        .chunks
        .keys()
        .map(|(x, z)| quasar_world::Cell::column(*x, *z))
        .collect();
    let audit = quasar_bridge::audit(&cells, streamer);
    println!(
        "host-driven frames={frames} ticks={} entities={} chunks={} streaming_matches={}",
        world.resource::<quasar_runtime::Clock>().tick(),
        ents.slots.iter().flatten().count(),
        cells.len(),
        audit.matches()
    );
    if !audit.matches() {
        std::process::exit(1);
    }
}
