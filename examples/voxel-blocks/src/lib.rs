//! Voxel Blocks: a small block world on Quasar's voxel stack with
//! MattMC-style defaults (16³ chunks, per-block models, AO, block and sky
//! light, cutout and translucent layers, connectivity culling). With
//! `--showcase` it also shows coloured light, water, plant variants, biomes
//! and a custom vertex format ([`showcase`]).
pub mod content;
pub mod net;
pub mod render;
pub mod server;
pub mod settings;
pub mod showcase;
pub mod terrain;
pub mod world;

use quasar_app::{AppContext, Application, Flow, HeadlessConfig, run_headless as run_app_headless};
use quasar_diagnostics::{Diagnostics, Level};
use quasar_frame::OffscreenTarget;
use quasar_voxel_world::live::VoxelTimings;
use settings::Settings;
use std::time::Instant;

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
    let config = HeadlessConfig {
        ticks: settings.ticks,
        step: std::time::Duration::from_secs_f64(1.0 / 60.0),
    };
    run_app_headless(
        HeadlessApp {
            settings,
            diagnostics,
            world: None,
            shot: None,
            samples: Vec::new(),
            settle_ms: 0.0,
            settle_stages: Default::default(),
        },
        config,
    )
    .map_err(err)
}

struct HeadlessApp {
    settings: Settings,
    diagnostics: Diagnostics,
    world: Option<world::BlockWorld>,
    /// The offscreen renderer for `--screenshot`, made before the world
    /// settles so meshes upload as they finish instead of piling up.
    shot: Option<(quasar_frame::Gpu, render::Graphics)>,
    samples: Vec<f64>,
    settle_ms: f64,
    /// Stage times of the initial settle (the world's go on counting).
    settle_stages: VoxelTimings,
}

/// Hands finished meshes to the screenshot renderer, or drops them when
/// there is none (nothing would draw them).
fn drain_meshes(
    shot: &mut Option<(quasar_frame::Gpu, render::Graphics)>,
    world: &mut world::BlockWorld,
    error: &mut Option<BlocksError>,
) {
    match shot {
        Some((gal, graphics)) => {
            if let Err(e) = graphics.sync(gal, world)
                && error.is_none()
            {
                *error = Some(err(e));
            }
        }
        None => drop(world.take_mesh_updates()),
    }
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

impl Application for HeadlessApp {
    type Error = BlocksError;
    fn setup(&mut self, _: &mut AppContext<'_>) -> Result<()> {
        let content = self.settings.content()?;
        let mut world = world::BlockWorld::with_shape(
            content,
            self.settings.shape(),
            self.settings.seed,
            self.settings.radius,
            self.settings.workers,
        );
        world.set_wait(true);
        if self.settings.screenshot.is_some() {
            let gal = quasar_frame::Gpu::headless().map_err(err)?;
            let graphics = render::Graphics::for_settings(&gal, &self.settings).map_err(err)?;
            self.shot = Some((gal, graphics));
        }
        let started = Instant::now();
        let mut error = None;
        let shot = &mut self.shot;
        world.settle_with(|world| drain_meshes(shot, world, &mut error));
        if let Some(error) = error {
            return Err(error);
        }
        self.settle_ms = started.elapsed().as_secs_f64() * 1e3;
        self.settle_stages = world.timings();
        // Travel measures the real loop: meshing runs in the background.
        world.set_wait(!self.settings.travel);
        self.diagnostics.event_with(
            Level::Info,
            "voxel-blocks.app",
            "initialized",
            [
                quasar_diagnostics::Field::new("headless", true),
                quasar_diagnostics::Field::new("seed", self.settings.seed),
                quasar_diagnostics::Field::new("chunks", world.stats.chunks as u64),
            ],
        );
        self.world = Some(world);
        Ok(())
    }
    fn tick(&mut self, _: &mut AppContext<'_>) -> Result<Flow> {
        let Some(world) = &mut self.world else {
            return Ok(Flow::Continue);
        };
        let input = if self.settings.travel {
            world::travel_input(world)
        } else if self.settings.autoplay {
            world::autoplay_input(world)
        } else {
            world::Input::default()
        };
        let started = Instant::now();
        world.update(input);
        self.samples.push(started.elapsed().as_secs_f64() * 1e3);
        let mut error = None;
        drain_meshes(&mut self.shot, world, &mut error);
        match error {
            Some(error) => Err(error),
            None => Ok(Flow::Continue),
        }
    }
    fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<()> {
        let Some(world) = &mut self.world else {
            return Ok(());
        };
        let s = world.stats;
        let p = world.player.position;
        println!(
            "voxel-blocks ticks={} columns={} chunks={} meshed={} quads={} placed={} removed={} light_changes={} player=[{:.2},{:.2},{:.2}] hash={:016x}",
            world.tick(),
            s.columns,
            s.chunks,
            s.meshed,
            s.quads,
            s.placed,
            s.removed,
            s.light_changes,
            p.x,
            p.y,
            p.z,
            world.state_hash()
        );
        let mean = self.samples.iter().sum::<f64>() / self.samples.len().max(1) as f64;
        let p99 = percentile(&self.samples, 0.99);
        println!(
            "voxel-blocks settle_ms={:.1} meshes_built={} tick_mean_ms={mean:.3} tick_p99_ms={p99:.3}",
            self.settle_ms, s.meshes_built
        );
        for (label, t) in [
            ("settle", self.settle_stages),
            ("ticks", since(world.timings(), self.settle_stages)),
        ] {
            println!(
                "voxel-blocks stages {label}_generate_ms={:.1} {label}_light_ms={:.1} {label}_mesh_prepare_ms={:.1} {label}_mesh_wait_ms={:.1} {label}_unload_ms={:.1}",
                t.generate_ms, t.light_ms, t.mesh_prepare_ms, t.mesh_wait_ms, t.unload_ms,
            );
        }
        println!(
            "voxel-blocks volume_mb={:.1} pending_meshes={}",
            world.volume().memory_bytes() as f64 / 1048576.0,
            s.pending_meshes
        );
        let cull = cull_benchmark(world);
        println!(
            "voxel-blocks cull_median_ms={:.4} cull_visible={} cull_hash={:016x}",
            cull.median_ms, cull.visible, cull.hash
        );
        let mut prepare_us = None;
        if let (Some(path), Some((gal, graphics))) = (&self.settings.screenshot, self.shot.take()) {
            prepare_us = Some(render_screenshot(
                gal,
                graphics,
                world,
                &self.settings,
                path,
            )?);
            println!(
                "screenshot={} prepare_us={:.1}",
                path.display(),
                prepare_us.unwrap_or_default()
            );
        }
        if let Some(path) = &self.settings.benchmark_file {
            let json = format!(
                "{{\n  \"settle_ms\": {:.2},\n  \"chunks\": {},\n  \"meshed\": {},\n  \"quads\": {},\n  \"meshes_built\": {},\n  \"tick_mean_ms\": {mean:.4},\n  \"tick_p99_ms\": {p99:.4},\n  \"prepare_us\": {}\n}}\n",
                self.settle_ms,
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
fn cull_benchmark(world: &mut world::BlockWorld) -> CullBenchmark {
    use std::hash::{Hash, Hasher};
    const DIRECTIONS: usize = 8;
    const ROUNDS: usize = 16;
    let far = (world.view_radius as f32 + 1.0) * world::EDGE as f32;
    let eye = world.player.eye();
    let views: Vec<_> = (0..DIRECTIONS)
        .filter_map(|i| {
            let yaw = i as f32 * std::f32::consts::TAU / DIRECTIONS as f32;
            let forward = quasar_math::Vec3::new(yaw.sin(), -0.2, -yaw.cos()).normalize();
            render::view_camera(eye, forward, 16.0 / 9.0, far).map(|(_, vp)| vp)
        })
        .collect();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut visible = 0;
    for &vp in &views {
        if let Some(chunks) = world.visible_chunks(vp, far) {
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
            std::hint::black_box(world.visible_chunks(vp, far));
            samples.push(started.elapsed().as_secs_f64() * 1e3);
        }
    }
    CullBenchmark {
        median_ms: percentile(&samples, 0.5),
        visible: visible / views.len().max(1),
        hash: hasher.finish(),
    }
}

/// Renders the world offscreen, writes a PNG and returns the mean CPU
/// time of preparing the voxel pass over several frames (µs).
fn render_screenshot(
    gal: quasar_frame::Gpu,
    mut graphics: render::Graphics,
    world: &mut world::BlockWorld,
    settings: &Settings,
    path: &std::path::Path,
) -> Result<f64> {
    let (width, height) = (settings.width, settings.height);
    let target = OffscreenTarget::new(&gal, width, height).map_err(err)?;
    let mut prepare = Vec::new();
    let mut image = Vec::new();
    // Far terrain uploads within a budget; let it finish first.
    for _ in 0..64 {
        if graphics.update_far(&gal, world).map_err(err)? == 0 {
            break;
        }
    }
    for frame in 0..8 {
        let report = target
            .render(&gal, |gal, target| {
                graphics.commands(gal, target, world, true)
            })
            .map_err(err)?;
        graphics.submitted(&gal);
        if frame >= 3 {
            prepare.push(graphics.prepare_micros);
        }
        image = report.rgba;
    }
    let file = std::fs::File::create(path)
        .map_err(|e| BlocksError::invalid(format!("create {}: {e}", path.display())))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut header| header.write_image_data(&image))
        .map_err(|e| BlocksError::invalid(format!("write screenshot: {e}")))?;
    let stats = graphics.voxel_stats;
    let (geometry, pages) = graphics.geometry();
    println!(
        "voxel-blocks render geometry_mb={:.1} pages={pages} records={} occlusion_culled={} gpu_culled={} cpu_culled={} batches={} direct={} triangles={}",
        geometry as f64 / 1048576.0,
        stats.records,
        stats.occlusion_culled,
        stats.gpu_culled_records,
        stats.cpu_culled,
        stats.indirect_batches,
        stats.direct_draws,
        stats.triangles
    );
    target.release(&gal).map_err(err)?;
    graphics.release(&gal).map_err(err)?;
    gal.wait().map_err(err)?;
    Ok(prepare.iter().sum::<f64>() / prepare.len().max(1) as f64)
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
