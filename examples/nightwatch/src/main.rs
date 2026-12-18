use nightwatch::{
    Result,
    settings::Settings,
    world::{Input, World, autoplay},
};
#[cfg(feature = "desktop")]
mod desktop;
#[cfg(feature = "desktop")]
mod sound;
fn main() {
    if let Err(error) = run() {
        eprintln!("nightwatch: {error}");
        std::process::exit(1);
    }
    report_memory("nightwatch");
}

/// Heap use for budget checks (`tools/check_budgets.py` sets
/// `QUASAR_MEMORY_REPORT`).
#[global_allocator]
static ALLOC: quasar_memory::CountingAllocator = quasar_memory::CountingAllocator::new();

fn report_memory(name: &str) {
    if std::env::var_os("QUASAR_MEMORY_REPORT").is_some() {
        let s = ALLOC.stats();
        println!(
            "{name} memory heap_peak_mb={:.1} heap_live_mb={:.1} allocations={}",
            s.peak_bytes as f64 / 1048576.0,
            s.live_bytes as f64 / 1048576.0,
            s.allocations
        );
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--net-bots") {
        return run_net(&args, i);
    }
    let Some(settings) = Settings::parse(std::env::args().skip(1))? else {
        return Ok(());
    };
    if settings.headless {
        let mut world = World::new(settings.seed);
        for _ in 0..settings.ticks {
            let input = if settings.autoplay {
                autoplay(&world)
            } else {
                Input::default()
            };
            world.update(input);
        }
        println!(
            "nightwatch ticks={} wave={} kills={} shots={} health={} hash={:016x}",
            world.tick,
            world.wave,
            world.kills,
            world.shots_fired,
            world.health,
            world.state_hash()
        );
        if let Some(path) = &settings.screenshot {
            #[cfg(feature = "graphics")]
            nightwatch::render::screenshot_with_asset_root(
                &world,
                settings.width,
                settings.height,
                path,
                nightwatch::render::GraphicsOptions {
                    shadows: settings.shadows,
                    normal_maps: settings.normal_maps,
                    shadow_resolution: settings.shadow_resolution,
                },
                settings.submission(),
                settings.asset_root.as_deref(),
            )?;
            #[cfg(not(feature = "graphics"))]
            {
                let _ = path;
                return Err("screenshots require --features graphics".into());
            }
        }
        return Ok(());
    }
    #[cfg(feature = "desktop")]
    {
        desktop::run(settings)
    }
    #[cfg(not(feature = "desktop"))]
    {
        Err("desktop disabled; use --headless".into())
    }
}

/// `--net-bots N [--ticks N]`: a 60 Hz bot match over a simulated network.
fn run_net(args: &[String], at: usize) -> Result<()> {
    let number = |i: usize, flag: &str| -> Result<u32> {
        args.get(i)
            .ok_or_else(|| format!("{flag} needs a value"))?
            .parse()
            .map_err(|_| format!("{flag} needs a number").into())
    };
    let mut config = nightwatch::net::ArenaConfig {
        bots: number(at + 1, "--net-bots")?,
        ..Default::default()
    };
    if let Some(i) = args.iter().position(|a| a == "--ticks") {
        config.ticks = number(i + 1, "--ticks")?;
    }
    let r = nightwatch::net::run_arena(config);
    println!(
        "nightwatch net bots={} ticks={} shots={} rewound_hits={} present_hits={} corrections={} converged={} server_ms_mean={:.3} server_ms_max={:.3} bytes_per_client_second={:.0} hash={:016x}",
        r.connected,
        r.ticks,
        r.shots.shots,
        r.shots.rewound_hits,
        r.shots.present_hits,
        r.corrections,
        r.converged,
        r.server_ms_mean,
        r.server_ms_max,
        r.bytes_per_client_second,
        r.match_hash
    );
    Ok(())
}
