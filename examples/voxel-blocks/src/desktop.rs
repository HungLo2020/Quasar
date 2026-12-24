//! The game in a window. The engine's runner has the loop; here is what is
//! special about this one: the captured mouse, full screen, and measuring.
use quasar_app::AppConfig;
use quasar_components::Mine;
use quasar_diagnostics::{Diagnostics, Field, Level};
use quasar_frame::Presentation;
use quasar_input::Key;
use quasar_profile::{FrameProfiler, FrameSample, RendererStats};
use quasar_render_graph::runtime::{LastFrame, RenderRequests, WindowPresentation};
use quasar_render_standard::VoxelDrawing;
use quasar_runtime::prelude::*;
use quasar_systems::voxel::Voxels;
use quasar_window::WindowConfig;
use std::path::PathBuf;
use voxel_blocks::game::{self, VoxelBlocks};
use voxel_blocks::menu::Screen;
use voxel_blocks::settings::Settings;
use voxel_blocks::{BlocksError, Result};

pub fn run(mut settings: Settings, diagnostics: Diagnostics) -> Result<()> {
    // Whoever asks for a world, or watches, is not shown the menu.
    settings.menu = settings.world.is_none()
        && settings.host.is_none()
        && settings.join.is_none()
        && settings.scene.is_none()
        && settings.remote.is_none()
        && !(settings.autoplay || settings.travel || settings.benchmark);
    if !settings.benchmark {
        settings.creatures.get_or_insert(3);
    }
    let config = AppConfig::for_window(WindowConfig {
        title: "Voxel Blocks - Quasar".into(),
        application_id: "voxel-blocks".into(),
        size: (settings.width, settings.height),
        minimum_size: (640, 360),
        ..WindowConfig::default()
    });
    let mut app = VoxelBlocks::new(settings.clone())?.app()?;
    app.add_systems(Frame, (window_keys, hold_the_mouse))
        .insert_resource(Log(diagnostics))
        .add_systems(Shutdown, finished);
    if let Some(address) = &settings.remote {
        app.add_plugins((
            quasar_tools::RemoteControlPlugin {
                listen: Some(address.clone()),
                stdio: false,
            },
            quasar_scene::remote::SceneRemotePlugin,
        ));
        // The editor sets this when it plays without a window.
        if std::env::var_os("QUASAR_HEADLESS").is_some() {
            return match quasar_runtime::run_headless(app, HeadlessRun::default()) {
                0 => Ok(()),
                code => Err(BlocksError::invalid(format!("the game ended with {code}"))),
            };
        }
    }
    if settings.benchmark {
        // All of it is there before the first frame that counts.
        quasar_runtime::init_window_resources(&mut app);
        game::load(&mut app);
        app.insert_resource(WindowPresentation(
            Presentation::default().with_vsync(false),
        ))
        .insert_resource(RenderRequests {
            gpu_times: true,
            ..RenderRequests::default()
        })
        .insert_resource(Benchmark {
            profiler: FrameProfiler::new(settings.benchmark_frames.max(16)),
            frames: settings.benchmark_frames,
            file: settings.benchmark_file,
            seen: 0,
            warm: 0,
        })
        .add_systems(Frame, measure);
    }
    match quasar_runtime::run_windowed(app, config) {
        Ok(_) => Ok(()),
        Err(e) => Err(BlocksError::invalid(e.to_string())),
    }
}

fn window_keys(input: Res<Input>, mut window: ResMut<WindowRequests>) {
    if input.0.pressed(Key::F11) {
        window.toggle_fullscreen();
    }
}

/// The mouse looks around while the game is played, and is free in menus.
fn hold_the_mouse(
    screen: Res<State<Screen>>,
    state: Res<WindowState>,
    mut window: ResMut<WindowRequests>,
) {
    if screen.is_changed() || state.focus_changed == Some(true) {
        window.capture_cursor(*screen.get() == Screen::Playing);
    }
}

#[derive(Resource)]
struct Log(Diagnostics);

fn finished(
    log: Res<Log>,
    worlds: Query<&Voxels>,
    players: Query<&voxel_blocks::world::Player, With<Mine>>,
) {
    let (Some(voxels), Some(player)) = (worlds.iter().next(), players.iter().next()) else {
        return;
    };
    log.0.event_with(
        Level::Info,
        "voxel-blocks.app",
        "finished",
        [
            Field::new("placed", player.placed),
            Field::new("removed", player.removed),
            Field::new("chunks", voxels.stats().chunks as u64),
        ],
    );
}

/// `--benchmark`.
#[derive(Resource)]
struct Benchmark {
    profiler: FrameProfiler,
    /// How many to measure.
    frames: usize,
    file: Option<PathBuf>,
    /// Frames finished so far, and how many of them drew everything.
    seen: u64,
    warm: u32,
}

/// Frames that don't count, while things settle.
const WARM_UP: u32 = 8;

fn measure(
    mut benchmark: ResMut<Benchmark>,
    last: Res<LastFrame>,
    drawing: Res<VoxelDrawing>,
    worlds: Query<&Voxels>,
    mut exit: ResMut<AppExit>,
) {
    if last.finished == benchmark.seen || benchmark.profiler.len() >= benchmark.frames {
        return;
    }
    benchmark.seen = last.finished;
    if benchmark.warm < WARM_UP {
        let settled = |v: &Voxels| v.stats().meshes_built > 0 && v.stats().pending_meshes == 0;
        benchmark.warm += u32::from(worlds.iter().all(settled));
        return;
    }
    let mut sample = FrameSample::from_frame_report(last.finished, &last.report);
    sample.with_renderer_stats(RendererStats {
        draws: last.compose.totals().draws,
        geometry_upload_bytes: drawing.stats().uploaded_bytes as u64,
        ..RendererStats::default()
    });
    sample.gpu_steps = last.compose.gpu_steps.clone();
    benchmark.profiler.record(sample);
    if benchmark.profiler.len() < benchmark.frames {
        return;
    }
    if let Some(file) = &benchmark.file
        && let Err(e) = benchmark.profiler.write_json(file)
    {
        exit.fail(format!("write {}: {e}", file.display()));
    }
    exit.request(0);
}
