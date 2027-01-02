//! Cameras that draw into a picture, which other things show.
#![cfg(all(feature = "voxel", feature = "particles", feature = "sky"))]
use quasar_components::render::{Camera, Light, Mesh, Shape, Sprite, Text};
use quasar_components::ui::{UiPicture, UiPlace};
use quasar_components::{
    AssetRoot, CameraPicture, Lighting3d, Material, ParticleEffect, Particles, PictureRefresh,
    Projection, Sky, Transform,
};
use quasar_math::{IVec3, Quat, Vec3};
use quasar_render_graph::runtime::{Extracted, LastFrame, RenderRequests, RenderSetup, Renderer};
use quasar_render_standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;
use quasar_systems::voxel::{VoxelWorld, Voxels};
use std::time::Duration;

const SIZE: (u32, u32) = (320, 200);
const BLOCKS: &str = r##"
[[block]]
name = "red"
color = "#c04030"
[[block]]
name = "glass"
color = "#40c06080"
draw = "blend"
"##;

fn save(name: &str, rgba: &[u8]) {
    if let Some(folder) = std::env::var_os("QUASAR_TEST_PICTURES") {
        quasar_frame::Image::new(SIZE.0, SIZE.1, rgba.to_vec())
            .unwrap()
            .write_png(std::path::Path::new(&folder).join(format!("camera-{name}.png")))
            .unwrap();
    }
}

fn shot(app: &mut App, name: &str) -> Vec<u8> {
    let rgba = screenshot(app, SIZE).unwrap();
    save(name, &rgba);
    rgba
}

fn camera(order: i32) -> Camera {
    Camera {
        clear_color: [0.1, 0.2, 0.4, 1.0],
        order,
        projection: Projection::Perspective {
            fov_y: 60.0,
            near: 0.1,
            far: 200.0,
        },
        ..Camera::default()
    }
}

/// Everything there is, between two cameras that look at each other.
fn yard(realistic: bool) -> (App, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blocks.toml"), BLOCKS).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins(StandardRenderPlugin::default());
    let w = app.world_mut();
    w.spawn((
        Light {
            shadows: true,
            ..Light::default()
        },
        Transform::IDENTITY.with_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.8)),
    ));
    let mut mesh = |shape, color: [f32; 4], at: [f32; 3], size: f32| {
        let mesh = Mesh {
            shape,
            color,
            ..Mesh::default()
        };
        let place = Transform::from_translation(at.into()).with_scale(Vec3::splat(size));
        w.spawn((mesh, place)).id()
    };
    mesh(Shape::Plane, [0.5, 0.5, 0.5, 1.0], [0.0, -1.0, 0.0], 40.0);
    mesh(Shape::Cube, [0.9, 0.6, 0.1, 1.0], [-2.5, 0.0, 1.0], 1.0);
    // Which of these is in front depends on the camera.
    mesh(Shape::Sphere, [0.9, 0.1, 0.9, 0.5], [2.0, 0.0, 1.5], 1.4);
    mesh(Shape::Sphere, [0.1, 0.9, 0.9, 0.5], [2.4, 0.2, -1.5], 1.4);
    let front = Transform::from_xyz(0.0, 1.6, 0.0);
    let text = Text {
        text: "HELLO".into(),
        ..Text::default()
    };
    w.spawn((text, front));
    let sprite = Sprite {
        tint: [1.0, 1.0, 0.2, 0.7],
        ..Sprite::default()
    };
    w.spawn((sprite, Transform::from_xyz(-2.5, 0.6, -2.0)));
    let puff = ParticleEffect {
        // One dot that stays as it is.
        rate: 0.0,
        burst: 1,
        life: [900.0; 2],
        speed: [0.0; 2],
        size: [0.5; 2],
        size_varies: 0.0,
        colors: vec![[1.0, 1.0, 1.0, 0.8]],
        ..ParticleEffect::default()
    };
    let puff = Particles {
        effect: puff,
        ..Particles::default()
    };
    w.spawn((puff, Transform::from_xyz(0.0, 0.0, 3.0)));
    let blocks = w
        .spawn((
            VoxelWorld {
                terrain: String::new(),
                distance: 2,
                ..VoxelWorld::new("blocks.toml")
            },
            Transform::default(),
        ))
        .id();
    if realistic {
        let lighting = Lighting3d {
            // These are not in pictures.
            screen_reflections: 0.0,
            occlusion: 0.0,
            ..Lighting3d::default()
        };
        w.spawn((lighting, Sky::default()));
    }
    app.startup();
    app.run_ticks(1);
    let mut voxels = app.world_mut().get_mut::<Voxels>(blocks).unwrap();
    voxels
        .fill(IVec3::new(-1, -1, -1), IVec3::new(0, 0, 0), "red")
        .unwrap();
    voxels
        .fill(IVec3::new(4, -1, 0), IVec3::new(4, 1, 0), "glass")
        .unwrap();
    app.run_ticks(20);
    (app, dir)
}

fn there() -> Transform {
    Transform::from_xyz(3.0, 1.5, -8.0).looking_at(Vec3::ZERO)
}

fn here() -> Transform {
    Transform::from_xyz(0.5, 1.0, 8.0).looking_at(Vec3::ZERO)
}

fn picture(name: &str) -> CameraPicture {
    CameraPicture {
        name: name.into(),
        size: [SIZE.0, SIZE.1],
        ..CameraPicture::default()
    }
}

/// An image over all of the window, which is 800 units high.
fn cover(app: &mut App, name: &str) -> Entity {
    let size = UiPlace::default().with_size(1280.0, 800.0);
    let image = UiPicture::new(format!("camera:{name}"));
    app.world_mut().spawn((image, size)).id()
}

fn extract(app: &mut App) -> quasar_render_graph::OwnedSnapshot {
    let world = app.world_mut();
    quasar_components::propagate_transforms(world);
    world.resource_mut::<Extracted>().0 = Default::default();
    world.run_schedule(Extract);
    std::mem::take(&mut world.resource_mut::<Extracted>().0)
}

/// How many pixels are clearly different.
fn differ(a: &[u8], b: &[u8]) -> usize {
    let pairs = a.chunks(4).zip(b.chunks(4));
    let far = |(a, b): &(&[u8], &[u8])| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 4);
    pairs.filter(far).count()
}

#[test]
#[ignore = "needs a GPU"]
fn a_picture_shows_what_a_camera_there_would_see() {
    for realistic in [false, true] {
        let name = if realistic { "lit" } else { "plain" };
        let (mut app, _dir) = yard(realistic);
        let main = app.world_mut().spawn((camera(0), here())).id();
        let alone = shot(&mut app, &format!("{name}-here"));
        // It would be the first if it drew the window.
        let second = (camera(-1), there(), picture("there"));
        let second = app.world_mut().spawn(second).id();
        let both = shot(&mut app, &format!("{name}-both"));
        assert_eq!(differ(&alone, &both), 0, "the frame stays as it is");

        let cover = cover(&mut app, "there");
        let shown = shot(&mut app, &format!("{name}-picture"));
        let w = app.world_mut();
        w.despawn(cover);
        w.despawn(main);
        w.entity_mut(second).remove::<CameraPicture>();
        let direct = shot(&mut app, &format!("{name}-there"));
        assert!(differ(&direct, &alone) > 10_000);
        let off = differ(&direct, &shown);
        assert!(off < 300, "{name}: {off} pixels differ");
    }
}

fn screen(texture: &str) -> Mesh {
    Mesh {
        shape: Shape::Quad,
        texture: texture.into(),
        color: [1.0; 4],
        unlit: true,
        ..Mesh::default()
    }
}

/// A wall in front of the window's camera that shows `camera:back`, which
/// looks at a cube behind it.
fn wall(picture: CameraPicture) -> (App, Entity, Entity) {
    let mut app = App::new();
    app.add_plugins(StandardRenderPlugin::default());
    let w = app.world_mut();
    w.spawn((camera(0), Transform::from_xyz(0.0, 0.0, 3.0)));
    w.spawn((screen("camera:back"), Transform::default()));
    let cube = Mesh {
        shape: Shape::Cube,
        color: [1.0, 0.0, 0.0, 1.0],
        unlit: true,
        ..Mesh::default()
    };
    let cube = w.spawn((cube, Transform::from_xyz(0.0, 0.0, 20.0))).id();
    let back = Transform::from_xyz(0.0, 0.0, 18.0).looking_at(Vec3::Z * 20.0);
    let back = w.spawn((camera(0), back, picture)).id();
    (app, back, cube)
}

fn run(app: &mut App) {
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let w = app.world_mut();
    let composer = w.resource::<RenderSetup>().build(&gpu).unwrap();
    let renderer = Renderer::inline_offscreen(gpu, composer, SIZE.0, SIZE.1).unwrap();
    w.insert_non_send(renderer);
    w.resource_mut::<RenderRequests>().readback = true;
}

/// The color in the middle of the window after another 50 milliseconds.
fn middle(app: &mut App) -> [u8; 3] {
    app.frame(Duration::from_millis(50));
    let last = app.world().resource::<LastFrame>().clone();
    let rgba = last.rgba.unwrap();
    let i = ((SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn paint(app: &mut App, cube: Entity, color: [f32; 4]) {
    app.world_mut().get_mut::<Mesh>(cube).unwrap().color = color;
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const GREEN_PAINT: [f32; 4] = [0.0, 1.0, 0.0, 1.0];

#[test]
#[ignore = "needs a GPU"]
fn a_picture_is_drawn_when_it_should_be() {
    let refresh = |refresh| CameraPicture {
        refresh,
        ..picture("back")
    };
    let (mut app, back, cube) = wall(refresh(PictureRefresh::Asked { times: 0 }));
    run(&mut app);
    for _ in 0..4 {
        assert_eq!(middle(&mut app), RED);
    }
    paint(&mut app, cube, GREEN_PAINT);
    for _ in 0..4 {
        assert_eq!(middle(&mut app), RED, "nobody asked");
    }
    let mut now = app.world_mut().get_mut::<CameraPicture>(back).unwrap();
    now.draw_again();
    assert_eq!(middle(&mut app), GREEN);

    // Five times a second is every fourth of these frames.
    let (mut app, back, cube) = wall(refresh(PictureRefresh::Times { per_second: 5.0 }));
    run(&mut app);
    for _ in 0..6 {
        assert_eq!(middle(&mut app), RED);
    }
    paint(&mut app, cube, GREEN_PAINT);
    let colors: Vec<_> = (0..4).map(|_| middle(&mut app)).collect();
    assert_eq!(colors[3], GREEN);
    let blue = [0.0, 0.0, 1.0, 1.0];
    paint(&mut app, cube, blue);
    assert_ne!([0; 2].map(|_| middle(&mut app)), [[0, 0, 255]; 2]);
    // Its camera is off: the picture stays.
    app.world_mut().get_mut::<Camera>(back).unwrap().active = false;
    let last = middle(&mut app);
    paint(&mut app, cube, GREEN_PAINT);
    for _ in 0..6 {
        assert_eq!(middle(&mut app), last);
    }
}

#[test]
#[ignore = "needs a GPU"]
fn a_camera_can_see_its_own_picture() {
    let mut app = App::new();
    app.add_plugins(StandardRenderPlugin::default());
    let w = app.world_mut();
    let eye = Transform::from_xyz(0.0, 0.0, 2.0);
    w.spawn((camera(0), eye));
    w.spawn((camera(0), eye, picture("self")));
    w.spawn((screen("camera:self"), Transform::from_xyz(0.3, 0.0, 0.0)));
    run(&mut app);
    for _ in 0..8 {
        middle(&mut app);
    }
    let last = app.world().resource::<LastFrame>().clone();
    save("self", &last.rgba.unwrap());
    // The background, in a picture of a picture.
    let sky = [26, 51, 102];
    let now = middle(&mut app);
    assert!(
        now.iter().zip(sky).all(|(a, b)| a.abs_diff(b) < 3),
        "{now:?}"
    );
}

#[test]
#[ignore = "needs a GPU"]
fn a_camera_has_its_own_line_in_the_times_and_parts_can_be_left_out() {
    let without = CameraPicture {
        without: vec!["objects".into()],
        ..picture("back")
    };
    let (mut app, _, _) = wall(without);
    run(&mut app);
    app.world_mut().resource_mut::<RenderRequests>().gpu_times = true;
    let [r, g, b] = middle(&mut app);
    let off = [r.abs_diff(26), g.abs_diff(51), b.abs_diff(102)];
    assert!(off.iter().all(|o| *o < 3), "only the background");
    let last = app.world().resource::<LastFrame>().clone();
    if let Some(times) = last.compose.gpu_steps {
        let steps = times.get().unwrap();
        assert_eq!(steps.iter().filter(|s| s.name == "camera back").count(), 1);
    }
}

#[test]
#[ignore = "needs a GPU"]
fn names_that_no_camera_or_several_have_are_problems() {
    let (mut app, back, _) = wall(picture("back"));
    app.run_ticks(1);
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let setup = app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).unwrap();
    let target = quasar_frame::OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
    let mut problems = |app: &mut App| -> Vec<String> {
        for _ in 0..2 {
            let snapshot = extract(app);
            composer
                .render_offscreen(&gpu, &target, &snapshot.view())
                .unwrap();
        }
        composer.problems().map(str::to_owned).collect()
    };
    assert_eq!(problems(&mut app), [""; 0]);
    let twin = app.world_mut().spawn((camera(0), picture("back"))).id();
    let found = problems(&mut app);
    assert!(found[0].contains("camera:back"), "{found:?}");
    app.world_mut().despawn(twin);
    app.world_mut().despawn(back);
    let found = problems(&mut app);
    assert!(found[0].contains("camera:back"), "{found:?}");
}

#[test]
#[ignore = "needs a GPU"]
fn meshes_materials_and_sprites_show_pictures() {
    let (mut app, _, _) = wall(picture("back"));
    let w = app.world_mut();
    let sprite = Sprite {
        image: "camera:back".into(),
        size: [1.0, 1.0],
        ..Sprite::default()
    };
    w.spawn((sprite, Transform::from_xyz(1.2, 0.0, 0.0)));
    let glowing = Mesh {
        color: [0.0, 0.0, 0.0, 1.0],
        emissive: [1.0; 3],
        unlit: false,
        ..screen("")
    };
    let material = Material {
        glow_map: "camera:back".into(),
        ..Material::default()
    };
    w.spawn((glowing, material, Transform::from_xyz(0.0, 1.2, 0.0)));
    let rgba = shot(&mut app, "shown-by");
    // One unit is 58 pixels here.
    for (x, y) in [(160, 100), (230, 100), (160, 30)] {
        let i = (y * SIZE.0 as usize + x) * 4;
        let [r, g, b, _] = rgba[i..i + 4] else {
            unreachable!()
        };
        assert!(r > 240 && g < 20 && b < 20, "{x} {y}: {r} {g} {b}");
    }
}
