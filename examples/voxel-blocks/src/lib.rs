//! Voxel Blocks: a small block world on Quasar's voxel stack with
//! MattMC-style defaults (16³ chunks, per-block models, AO, block and sky
//! light, cutout and translucent layers, connectivity culling). With
//! `--showcase` it also shows coloured light, water, plant variants, biomes
//! and a custom vertex format ([`showcase`]).
//!
//! It is a normal Quasar game: [`game::VoxelBlocks`] is its plugin and
//! `scenes/main.scene.json` its world. What the engine can't know, the
//! blocks, the terrain and the rules, is here.
pub mod content;
pub mod creatures;
pub mod game;
mod hud;
pub mod menu;
pub mod net;
pub mod server;
pub mod session;
pub mod settings;
pub mod showcase;
pub mod terrain;
pub mod world;

use quasar_diagnostics::{Diagnostics, Level};
use quasar_math::Vec3;
use quasar_systems::saves::Saves;
use quasar_voxel_world::live::VoxelTimings;
use session::Session;
use settings::Settings;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct BlocksError(String);

impl BlocksError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}
impl std::fmt::Display for BlocksError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}
impl std::error::Error for BlocksError {}

impl From<quasar_config::CliError> for BlocksError {
    fn from(error: quasar_config::CliError) -> Self {
        Self::invalid(error.to_string())
    }
}
pub type Result<T> = std::result::Result<T, BlocksError>;

fn err(error: impl std::fmt::Display) -> BlocksError {
    BlocksError::invalid(error.to_string())
}

pub fn diagnostics(settings: &Settings) -> Diagnostics {
    Diagnostics::stderr(settings.log_level)
}

pub fn run_headless(settings: Settings, diagnostics: Diagnostics) -> Result<()> {
    if let Some(mode) = &settings.net {
        return run_net(&settings, mode);
    }
    if settings.server {
        return run_server(&settings);
    }
    run_ticks(settings, &diagnostics)
}

/// Time spent between two readings.
fn since(now: VoxelTimings, before: VoxelTimings) -> VoxelTimings {
    VoxelTimings {
        generate_ms: now.generate_ms - before.generate_ms,
        light_ms: now.light_ms - before.light_ms,
        mesh_prepare_ms: now.mesh_prepare_ms - before.mesh_prepare_ms,
        mesh_wait_ms: now.mesh_wait_ms - before.mesh_wait_ms,
        unload_ms: now.unload_ms - before.unload_ms,
    }
}

fn percentile(samples: &[f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[((sorted.len() - 1) as f64 * p) as usize]
}

/// Plays `--ticks` ticks without a window and prints what came of it.
fn run_ticks(mut settings: Settings, diagnostics: &Diagnostics) -> Result<()> {
    // Creatures sleep in a world that is saved, so crossing one does it all.
    let crossing = settings.travel && settings.creatures.is_some() && settings.world.is_none();
    if crossing {
        let folder = format!("voxel-blocks-crossing-{}", std::process::id());
        settings.saves = Some(std::env::temp_dir().join(folder));
        settings.world = Some("crossing".into());
    }
    let ran = run_world(&settings, diagnostics);
    if let Some(folder) = settings.saves.filter(|_| crossing) {
        let _ = std::fs::remove_dir_all(folder);
    }
    ran
}

fn run_world(settings: &Settings, diagnostics: &Diagnostics) -> Result<()> {
    let mut game = game::VoxelBlocks::new(settings.clone())?;
    game.draws = settings.screenshot.is_some();
    let started = Instant::now();
    // Nothing here draws the geometry.
    let mut session = Session::watched(game, |s| drop(s.take_meshes()))?;
    let settle_ms = started.elapsed().as_secs_f64() * 1e3;
    // The world's own go on counting.
    let settle_stages = session.timings();
    // Travel measures the real loop: loading and meshing in the background.
    session.set_wait(!settings.travel);
    if settings.travel {
        // And saving, as often as nobody would.
        let mut saves = session.app.world_mut().resource_mut::<Saves>();
        saves.background = Some(true);
        saves.autosave = Some(Duration::from_secs(4));
    }
    diagnostics.event_with(
        Level::Info,
        "voxel-blocks.app",
        "initialized",
        [
            quasar_diagnostics::Field::new("headless", true),
            quasar_diagnostics::Field::new("seed", settings.seed),
            quasar_diagnostics::Field::new("chunks", session.stats().chunks as u64),
        ],
    );
    let mut samples = Vec::new();
    for _ in 0..settings.ticks {
        let started = Instant::now();
        session.advance();
        samples.push(started.elapsed().as_secs_f64() * 1e3);
        drop(session.take_meshes());
    }

    let (s, player, p) = (session.stats(), session.player(), session.position());
    println!(
        "voxel-blocks ticks={} columns={} chunks={} meshed={} quads={} placed={} removed={} light_changes={} player=[{:.2},{:.2},{:.2}] hash={:016x}",
        session.tick(),
        s.columns,
        s.chunks,
        s.meshed,
        s.quads,
        player.placed,
        player.removed,
        s.light_changes,
        p.x,
        p.y,
        p.z,
        session.state_hash()
    );
    if settings.creatures.is_some() {
        let (awake, asleep, born) = creatures::census(session.app.world_mut());
        println!("voxel-blocks creatures awake={awake} asleep={asleep} born={born}");
    }
    if let Some(slot) = &settings.world {
        let world = session.app.world_mut();
        quasar_systems::saves::save_now(world).map_err(err)?;
        // Every creature is in it, awake or asleep with its land.
        let saved = world.resource::<Saves>().slots().newest(slot);
        let saved = saved
            .map_err(err)?
            .ok_or_else(|| err("nothing was saved"))?;
        let saved = creatures::count_saved(&saved.path).map_err(err)?;
        let (.., born) = creatures::census(world);
        println!("voxel-blocks world saved_creatures={saved}");
        if saved as u64 != born {
            return Err(err(format!("{born} creatures became {saved}")));
        }
    }
    let mean = samples.iter().sum::<f64>() / samples.len().max(1) as f64;
    let p99 = percentile(&samples, 0.99);
    let max = percentile(&samples, 1.0);
    println!(
        "voxel-blocks settle_ms={settle_ms:.1} meshes_built={} tick_mean_ms={mean:.3} tick_p99_ms={p99:.3} tick_max_ms={max:.3}",
        s.meshes_built
    );
    for (label, t) in [
        ("settle", settle_stages),
        ("ticks", since(session.timings(), settle_stages)),
    ] {
        println!(
            "voxel-blocks stages {label}_generate_ms={:.1} {label}_light_ms={:.1} {label}_mesh_prepare_ms={:.1} {label}_mesh_wait_ms={:.1} {label}_unload_ms={:.1}",
            t.generate_ms, t.light_ms, t.mesh_prepare_ms, t.mesh_wait_ms, t.unload_ms,
        );
    }
    println!(
        "voxel-blocks volume_mb={:.1} pending_meshes={}",
        session.volume().memory_bytes() as f64 / 1048576.0,
        s.pending_meshes
    );
    let cull = cull_benchmark(&mut session, settings.radius);
    println!(
        "voxel-blocks cull_median_ms={:.4} cull_visible={} cull_hash={:016x}",
        cull.median_ms, cull.visible, cull.hash
    );
    let mut prepare_us = None;
    if let Some(path) = &settings.screenshot {
        let us = save_screenshot(&mut session, settings, path)?;
        println!("screenshot={} prepare_us={us:.1}", path.display());
        prepare_us = Some(us);
    }
    if let Some(path) = &settings.benchmark_file {
        let json = format!(
            "{{\n  \"settle_ms\": {settle_ms:.2},\n  \"chunks\": {},\n  \"meshed\": {},\n  \"quads\": {},\n  \"meshes_built\": {},\n  \"tick_mean_ms\": {mean:.4},\n  \"tick_p99_ms\": {p99:.4},\n  \"prepare_us\": {}\n}}\n",
            s.chunks,
            s.meshed,
            s.quads,
            s.meshes_built,
            prepare_us.map_or("null".into(), |v: f64| format!("{v:.1}"))
        );
        std::fs::write(path, json)
            .map_err(|e| BlocksError::invalid(format!("write {}: {e}", path.display())))?;
    }
    Ok(())
}

/// Cave-culling cost from the final player position.
struct CullBenchmark {
    /// Median time of one `visible_chunks` call (ms).
    median_ms: f64,
    /// Mean visible chunks per call.
    visible: usize,
    /// Hash of every visit order, so runs can show identical results.
    hash: u64,
}

/// Times `visible_chunks` looking in eight directions around the player
/// at 16:9 (one warm-up pass, then sixteen timed rounds). The median
/// resists background jobs that are still running.
fn cull_benchmark(session: &mut Session, radius: i32) -> CullBenchmark {
    use std::hash::{Hash, Hasher};
    const DIRECTIONS: usize = 8;
    const ROUNDS: usize = 16;
    let far = (radius as f32 + 1.0) * world::EDGE as f32;
    let eye = session.position() + Vec3::Y * world::EYE;
    let views: Vec<_> = (0..DIRECTIONS)
        .filter_map(|i| {
            let yaw = i as f32 * std::f32::consts::TAU / DIRECTIONS as f32;
            let forward = Vec3::new(yaw.sin(), -0.2, -yaw.cos());
            let projection =
                quasar_math::perspective(75f32.to_radians(), 16.0 / 9.0, 0.05, far + 64.0)?;
            Some(projection * quasar_math::look_to(eye, forward, Vec3::Y)?)
        })
        .collect();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut visible = 0;
    for &vp in &views {
        if let Some(chunks) = session.visible_chunks(vp, far) {
            visible += chunks.len();
            for c in chunks {
                c.to_array().hash(&mut hasher);
            }
        }
    }
    let mut samples = Vec::with_capacity(ROUNDS * views.len());
    for _ in 0..ROUNDS {
        for &vp in &views {
            let started = Instant::now();
            std::hint::black_box(session.visible_chunks(vp, far));
            samples.push(started.elapsed().as_secs_f64() * 1e3);
        }
    }
    CullBenchmark {
        median_ms: percentile(&samples, 0.5),
        visible: visible / views.len().max(1),
        hash: hasher.finish(),
    }
}

/// Draws the game, writes a PNG and returns the mean CPU time of preparing
/// the blocks over several frames (µs).
fn save_screenshot(
    session: &mut Session,
    settings: &Settings,
    path: &std::path::Path,
) -> Result<f64> {
    session.start_drawing((settings.width, settings.height))?;
    session.picture()?;
    let mut prepare = Vec::new();
    let (mut image, mut stats) = session.picture()?;
    for _ in 0..5 {
        (image, stats) = session.picture()?;
        prepare.push(stats.prepare_micros);
    }
    image
        .write_png(path)
        .map_err(|e| BlocksError::invalid(format!("write {}: {e}", path.display())))?;
    let pass = stats.pass;
    println!(
        "voxel-blocks render geometry_mb={:.1} records={} occlusion_culled={} gpu_culled={} cpu_culled={} batches={} direct={} triangles={}",
        stats.geometry_bytes as f64 / 1048576.0,
        pass.records,
        pass.occlusion_culled,
        pass.gpu_culled_records,
        pass.cpu_culled,
        pass.indirect_batches,
        pass.direct_draws,
        pass.triangles
    );
    session.stop_drawing()?;
    Ok(prepare.iter().sum::<f64>() / prepare.len() as f64)
}

/// `--server`: the 20 Hz runtime server for `--ticks` ticks.
fn run_server(settings: &Settings) -> Result<()> {
    use quasar_runtime::prelude::*;
    let mut app = server::run_ticks(
        server::ServerSettings {
            seed: settings.seed,
            radius: settings.radius,
            workers: settings.workers,
            autoplay: settings.autoplay,
        },
        settings.ticks,
    );
    let world = app.world_mut();
    let mobs = world.resource::<EntityOrder<server::Mobs>>().len();
    let issued = world.resource::<NetworkIds>().peek().0 - 1;
    let tick = world.resource::<Clock>().tick();
    let hash = quasar_runtime::determinism::state_hash(world);
    println!("voxel-blocks server ticks={tick} mobs={mobs} spawned={issued} hash={hash}");
    Ok(())
}

/// `--listen`, `--serve` and `--connect`: networked headless play.
fn run_net(settings: &Settings, mode: &settings::NetMode) -> Result<()> {
    use quasar_replicate::{
        Client, EndpointConfig, Server, TcpClientTransport, TcpServerTransport,
    };
    use quasar_runtime::prelude::*;
    let server_settings = server::ServerSettings {
        seed: settings.seed,
        radius: settings.radius,
        workers: settings.workers,
        autoplay: false,
    };
    let ticks = u32::try_from(settings.ticks).map_err(err)?;
    let config = EndpointConfig {
        resend: false,
        ..EndpointConfig::default()
    };
    let started = Instant::now();
    fn report<T: quasar_replicate::Transport>(label: &str, server: &mut net::NetServer<T>) {
        let hash = quasar_runtime::determinism::state_hash(server.app.world_mut());
        let snapshot = server.entities();
        println!(
            "voxel-blocks {label} ticks={} mobs={} avatars={} replication_bytes={} hash={hash}",
            server.tick(),
            snapshot.mobs.len(),
            snapshot.avatars.len(),
            server.stats().replication_bytes
        );
    }
    match mode {
        settings::NetMode::Listen => {
            let mut game = net::ListenGame::new(server_settings, ticks);
            game.run(usize::MAX).map_err(err)?;
            report("listen", &mut game.server);
            let last = game.client.statuses.last().copied();
            println!(
                "voxel-blocks client statuses={} last={last:?}",
                game.client.statuses.len()
            );
        }
        settings::NetMode::Serve(address) => {
            let transport = TcpServerTransport::bind(address.as_str()).map_err(err)?;
            println!(
                "voxel-blocks serving on {}",
                transport.local_addr().map_err(err)?
            );
            let mut server = net::NetServer::new(
                server_settings,
                Server::new(transport, config),
                Role::Server,
                settings.clients,
                ticks,
            );
            // Keep serving briefly after the last tick so clients hear it.
            let mut done_at = None;
            loop {
                let now = started.elapsed().as_millis() as u64;
                server.update(now).map_err(err)?;
                if server.finished() && done_at.is_none() {
                    done_at = Some(now);
                }
                if done_at.is_some_and(|t| now > t + 500) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
            report("server", &mut server);
        }
        settings::NetMode::Connect(address) => {
            let transport = TcpClientTransport::connect(address.as_str()).map_err(err)?;
            let server_address = transport.server();
            let seed = settings
                .name
                .bytes()
                .fold(0u32, |h, b| h.wrapping_mul(31) ^ u32::from(b));
            let mut client = net::NetClient::new(
                Client::new(transport, server_address, &settings.name, config),
                &settings.name,
                seed,
            );
            while client.last_tick() < ticks {
                client
                    .update(started.elapsed().as_millis() as u64)
                    .map_err(err)?;
                if started.elapsed().as_secs() > 600 {
                    return Err(BlocksError::invalid("timed out waiting for the server"));
                }
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
            let snapshot = client.entities();
            println!(
                "voxel-blocks client name={} ticks={} mobs={} avatars={}",
                settings.name,
                client.last_tick(),
                snapshot.mobs.len(),
                snapshot.avatars.len()
            );
        }
    }
    Ok(())
}
