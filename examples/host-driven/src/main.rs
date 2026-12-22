//! cargo run -p host-driven -- [--frames N]

fn main() {
    let mut frames = 100u64;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--frames" => {
                let n = args.next().expect("--frames N");
                frames = n.parse().expect("--frames N");
            }
            other => {
                eprintln!("unknown argument {other}");
                std::process::exit(2);
            }
        }
    }
    let mut app = host_driven::build_app();
    host_driven::run(&mut app, frames);
    let world = app.world();
    let ents = world.resource::<host_driven::Gentities>();
    let matches = host_driven::streaming_matches(world);
    println!(
        "host-driven frames={frames} ticks={} entities={} chunks={} streaming_matches={matches}",
        world.resource::<quasar_runtime::Clock>().tick(),
        ents.slots.iter().flatten().count(),
        world.resource::<host_driven::ChunkTable>().chunks.len(),
    );
    if !matches {
        std::process::exit(1);
    }
}
