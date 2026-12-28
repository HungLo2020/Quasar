//! Smooth edges from several frames, and a scene drawn in another size than
//! the window, through components.
use quasar_components::render::{Animation, Camera, Mesh, Shape};
use quasar_components::ui::{UiLabel, UiPanel, UiPlace};
use quasar_components::{AssetRoot, EdgeSmoothing, Look, RenderScale, Transform};
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{Quat, Vec3};
use quasar_render_graph::Composer;
use quasar_render_graph::runtime::{Extracted, ForPicture, RenderSetup};
use quasar_render_standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::Extract;
use quasar_runtime::prelude::*;

const SIZE: (u32, u32) = (160, 100);

/// Poles thinner than a pixel, in front of a wall.
fn app() -> App {
    let mut app = App::new();
    let assets = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../quasar-assets/tests/fixtures"
    );
    app.insert_resource(AssetRoot::folder(assets));
    app.add_plugins(StandardRenderPlugin::default());
    let w = app.world_mut();
    w.spawn((
        Transform::from_xyz(0.0, 0.0, 6.0),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Camera::default()
        },
    ));
    let mut cube = |at: Vec3, size: Vec3, turn: f32, color: [f32; 4]| {
        let mesh = Mesh {
            shape: Shape::Cube,
            color,
            unlit: true,
            ..Mesh::default()
        };
        let at = Transform::from_translation(at).with_rotation(Quat::from_rotation_z(turn));
        w.spawn((mesh, at.with_scale(size)));
    };
    cube(
        Vec3::Z * -3.0,
        Vec3::new(30.0, 30.0, 0.1),
        0.0,
        [0.1, 0.2, 0.4, 1.0],
    );
    for i in 0..12 {
        let at = Vec3::new(i as f32 * 0.7 - 4.0, 0.0, 0.0);
        cube(at, Vec3::new(0.03, 5.0, 0.03), 0.2, [1.0, 0.9, 0.6, 1.0]);
    }
    app
}

fn set(app: &mut App, edges: EdgeSmoothing, scale: f32) {
    app.insert_resource(edges)
        .insert_resource(RenderScale(scale));
}

/// The mean difference between two pictures, from 0 to 255.
fn off(a: &[u8], b: &[u8]) -> f64 {
    let sum: f64 = a
        .iter()
        .zip(b)
        .map(|(a, b)| f64::from(a.abs_diff(*b)))
        .sum();
    sum / (a.len() / 4 * 3) as f64
}

/// `rgba` with every `times` pixels made one.
fn shrunk(rgba: &[u8], (w, h): (u32, u32), times: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            for c in 0..4 {
                let from = |i: u32| {
                    let (x, y) = (x * times + i % times, y * times + i / times);
                    u32::from(rgba[((y * w * times + x) * 4 + c) as usize])
                };
                let sum: u32 = (0..times * times).map(from).sum();
                out.push((sum / (times * times)) as u8);
            }
        }
    }
    out
}

/// The scene as it is, from many samples for each pixel.
fn truth(app: &mut App) -> Vec<u8> {
    set(app, EdgeSmoothing::Off, 1.0);
    let large = screenshot(app, (SIZE.0 * 6, SIZE.1 * 6)).unwrap();
    shrunk(&large, SIZE, 6)
}

/// A game's window: frame after frame.
struct Window {
    gpu: Gpu,
    composer: Composer,
}

impl Window {
    fn new(app: &mut App) -> Self {
        let gpu = Gpu::headless().unwrap();
        let setup = app.world().resource::<RenderSetup>().clone();
        Self {
            composer: setup.build(&gpu).unwrap(),
            gpu,
        }
    }

    fn frame(&mut self, app: &mut App, size: (u32, u32)) -> Vec<u8> {
        self.frame_for(app, size, false)
    }

    fn frame_for(&mut self, app: &mut App, size: (u32, u32), picture: bool) -> Vec<u8> {
        let world = app.world_mut();
        quasar_components::propagate_transforms(world);
        world.insert_resource(Extracted::default());
        world.run_schedule(Extract);
        let mut snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
        if picture {
            snapshot.insert(ForPicture);
        }
        let target = OffscreenTarget::new(&self.gpu, size.0, size.1).unwrap();
        let composer = &mut self.composer;
        let report = composer.render_offscreen(&self.gpu, &target, &snapshot.view());
        report.unwrap().rgba
    }
}

/// It is only one frame.
#[test]
#[ignore = "needs a graphics device"]
fn a_picture_of_the_running_game_is_smoothed_by_itself() {
    let mut app = app();
    set(&mut app, EdgeSmoothing::On, 1.0);
    let on = Window::new(&mut app).frame(&mut app, SIZE);
    set(&mut app, EdgeSmoothing::Temporal, 1.0);
    assert!(Window::new(&mut app).frame_for(&mut app, SIZE, true) == on);
    assert!(Window::new(&mut app).frame(&mut app, SIZE) != on);
}

#[test]
#[ignore = "needs a graphics device"]
fn a_picture_waits_until_the_edges_are_smooth() {
    let mut app = app();
    let truth = truth(&mut app);
    let mut with = |edges, scale| {
        set(&mut app, edges, scale);
        off(&screenshot(&mut app, SIZE).unwrap(), &truth)
    };
    let none = with(EdgeSmoothing::Off, 1.0);
    let one = with(EdgeSmoothing::On, 1.0);
    let many = with(EdgeSmoothing::Temporal, 1.0);
    assert!(many < 0.5 * none && many < 0.6 * one, "{none} {one} {many}");
    let enlarged = with(EdgeSmoothing::On, 0.5);
    let added = with(EdgeSmoothing::Temporal, 0.5);
    assert!(added < 0.7 * enlarged, "{enlarged} {added}");
    let large = with(EdgeSmoothing::Off, 2.0);
    assert!(large < 0.7 * none, "{none} {large}");
}

#[test]
#[ignore = "needs a graphics device"]
fn the_ui_is_as_fine_as_the_window() {
    let mut app = app();
    app.world_mut().spawn((
        UiPlace::default()
            .with_offset(100.0, 100.0)
            .with_size(900.0, 400.0),
        UiPanel {
            color: [0.1, 0.1, 0.1, 1.0],
            ..UiPanel::default()
        },
    ));
    app.world_mut().spawn((
        UiLabel::new("Fine print").with_size(150.0),
        UiPlace::default().with_offset(130.0, 150.0).with_order(1),
    ));
    set(&mut app, EdgeSmoothing::Off, 1.0);
    let whole = screenshot(&mut app, SIZE).unwrap();
    set(&mut app, EdgeSmoothing::Temporal, 0.5);
    let half = screenshot(&mut app, SIZE).unwrap();
    let ui: Vec<usize> = (0..SIZE.1 as usize * SIZE.0 as usize)
        .filter(|i| (16..50).contains(&(i / 160)) && (16..100).contains(&(i % 160)))
        .collect();
    let part = |all: &[u8]| -> Vec<u8> {
        ui.iter()
            .flat_map(|i| all[i * 4..i * 4 + 4].to_vec())
            .collect()
    };
    assert!(part(&whole).chunks(4).any(|p| p[0] > 200), "no text");
    assert_eq!(part(&whole), part(&half));
    assert_ne!(whole, half);
}

#[test]
#[ignore = "needs a graphics device"]
fn what_moves_and_windows_that_change_are_fine() {
    let mut app = app();
    let card = app
        .world_mut()
        .spawn((
            Mesh {
                shape: Shape::Cube,
                color: [0.8, 0.1, 0.1, 1.0],
                unlit: true,
                ..Mesh::default()
            },
            Transform::from_xyz(0.0, 0.0, 1.0),
        ))
        .id();
    // One with bones, and one that goes through the look's own target.
    app.world_mut().spawn((
        Mesh {
            shape: Shape::Model("skinned_bar.gltf".into()),
            ..Mesh::default()
        },
        Animation::new("bend"),
        Transform::from_xyz(2.0, 0.0, 0.0),
    ));
    app.world_mut().spawn(Look {
        saturation: 0.99,
        ..Look::default()
    });
    app.startup();
    set(&mut app, EdgeSmoothing::Temporal, 1.0);
    let mut window = Window::new(&mut app);
    let mut last = Vec::new();
    for i in 0..30 {
        app.run_ticks(1);
        let mut at = app.world_mut().get_mut::<Transform>(card).unwrap();
        at.translation.x = i as f32 * 0.05 - 1.5;
        last = window.frame(&mut app, SIZE);
        let problems: Vec<_> = window.composer.problems().collect();
        assert!(problems.is_empty(), "{problems:?}");
    }
    let truth = truth(&mut app);
    let bad = off(&last, &truth);
    assert!(bad < 3.0, "{bad}");
    // Where the cube was, there is only the wall and a pole.
    let row = |all: &[u8], x: usize| all[(50 * 160 + x) * 4];
    let red = (30..60).filter(|x| row(&last, *x) > row(&truth, *x).saturating_add(60));
    assert!(red.count() <= 2);

    // Other sizes, scales and settings, one after the other.
    for (edges, scale, size) in [
        (EdgeSmoothing::Temporal, 0.5, SIZE),
        (EdgeSmoothing::Temporal, 0.5, (90, 170)),
        (EdgeSmoothing::On, 0.7, (90, 170)),
        (EdgeSmoothing::Temporal, 0.01, (3, 3)),
        (EdgeSmoothing::Temporal, f32::NAN, SIZE),
        (EdgeSmoothing::Off, 1.0, SIZE),
        (EdgeSmoothing::Temporal, 9.0, SIZE),
    ] {
        set(&mut app, edges, scale);
        for _ in 0..3 {
            let frame = window.frame(&mut app, size);
            let colors = frame.as_chunks::<4>().0;
            let seen = colors.iter().any(|p| *p != [0, 0, 0, 255]);
            assert!(seen, "{edges:?} {scale} {:?}", &colors[..9]);
        }
    }
}

#[cfg(feature = "voxel")]
#[test]
#[ignore = "needs a graphics device"]
fn a_ship_of_blocks_is_followed() {
    use quasar_math::IVec3;
    use quasar_systems::voxel::{VoxelWorld, Voxels};
    let dir = tempfile::tempdir().unwrap();
    let blocks = "[[block]]\nname = \"red\"\ncolor = \"#ff0000\"\n[[block]]\nname = \"white\"\ncolor = \"#ffffff\"\n";
    std::fs::write(dir.path().join("blocks.toml"), blocks).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins(StandardRenderPlugin::default());
    app.world_mut().spawn((
        Transform::from_xyz(0.0, 0.0, 30.0),
        Camera {
            clear_color: [0.1, 0.2, 0.4, 1.0],
            ambient: [1.0; 3],
            ..Camera::default()
        },
    ));
    let world = VoxelWorld {
        terrain: String::new(),
        whole: true,
        corner_shade: 0.0,
        ..VoxelWorld::new("blocks.toml")
    };
    let ship = app.world_mut().spawn((world, Transform::default())).id();
    app.startup();
    app.run_ticks(1);
    // Stripes of one block, smaller than a pixel is worth being off by.
    let mut voxels = app.world_mut().get_mut::<Voxels>(ship).unwrap();
    for x in 0..16 {
        let name = if x % 2 == 0 { "red" } else { "white" };
        voxels
            .fill(IVec3::new(x, 0, 0), IVec3::new(x, 8, 3), name)
            .unwrap();
    }
    app.run_ticks(5);
    let mut windows = [Window::new(&mut app), Window::new(&mut app)];
    let (mut before, mut shimmer) = ([const { Vec::new() }; 2], [0.0; 2]);
    for i in 0..70 {
        let mut at = app.world_mut().get_mut::<Transform>(ship).unwrap();
        at.translation.x = (i.max(40) - 40) as f32 * 0.13 - 12.0;
        let edges = [EdgeSmoothing::Temporal, EdgeSmoothing::Off];
        let frames = [0, 1].map(|k| {
            set(&mut app, edges[k], 1.0);
            windows[k].frame(&mut app, SIZE)
        });
        if i < 64 {
            continue;
        }
        // How much what is wrong with it changes from frame to frame.
        let truth = truth(&mut app);
        for (k, frame) in frames.iter().enumerate() {
            let now = frame.iter().zip(&truth);
            let now: Vec<f64> = now.map(|(a, b)| f64::from(*a) - f64::from(*b)).collect();
            let change = now
                .iter()
                .zip(&before[k])
                .map(|(a, b): (_, &f64)| (a - b).abs());
            shimmer[k] += change.sum::<f64>();
            before[k] = now;
        }
        let bad = off(&frames[0], &truth);
        assert!(bad < 3.0, "{bad}");
    }
    assert!(shimmer[0] < 0.6 * shimmer[1], "{shimmer:?}");
}
