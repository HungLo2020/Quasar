//! The standard renderer draws the built-in components with no game code.
#![cfg(feature = "standard")]

use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape, Sprite, Text};
use quasar_components::{ComponentsPlugin, Transform};
use quasar_math::Quat;
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_graph::standard::{StandardFrame, StandardRenderPlugin};
use quasar_runtime::prelude::*;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin::default(), StandardRenderPlugin::default()));
    let w = app.world_mut();
    // A camera at +Z looking at the origin.
    w.spawn((
        Transform::from_xyz(0.0, 0.0, 6.0),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Camera::default()
        },
    ));
    w.spawn((
        Transform::from_xyz(0.0, 0.0, 0.0).with_rotation(Quat::from_rotation_x(-0.3)),
        Light {
            kind: LightKind::Directional,
            intensity: 1.5,
            ..Light::default()
        },
    ));
    // A red cube on the left, an unlit green sprite on the right.
    w.spawn((
        Transform::from_xyz(-1.5, 0.0, 0.0),
        Mesh {
            shape: Shape::Cube,
            color: [1.0, 0.0, 0.0, 1.0],
            ..Mesh::default()
        },
    ));
    w.spawn((
        Transform::from_xyz(1.5, 0.0, 0.0),
        Sprite {
            size: [1.2, 1.2],
            tint: [0.0, 1.0, 0.0, 1.0],
            ..Sprite::default()
        },
    ));
    w.spawn((
        Transform::from_xyz(-1.0, 1.6, 0.0),
        Text {
            text: "Quasar".into(),
            size: 0.6,
            color: [1.0, 1.0, 1.0, 1.0],
        },
    ));
    app
}

fn extract(app: &mut App) -> quasar_render_graph::OwnedSnapshot {
    let world = app.world_mut();
    quasar_components::propagate_transforms(world);
    world.resource_mut::<Extracted>().0 = Default::default();
    world.run_schedule(Extract);
    std::mem::take(&mut world.resource_mut::<Extracted>().0)
}

#[test]
fn extract_copies_the_components_in_a_stable_order() {
    let mut app = app();
    let snapshot = extract(&mut app);
    let frame = snapshot.get::<StandardFrame>().expect("a standard frame");
    assert!(frame.camera.is_some());
    assert_eq!(frame.meshes.len(), 1);
    assert_eq!(frame.sprites.len(), 1);
    assert_eq!(frame.lights.len(), 1);
    assert_eq!(frame.texts.len(), 1);
    // The light points along the transform's -Z, tilted down.
    assert!(frame.lights[0].direction[1] < -0.2, "{:?}", frame.lights[0]);
    let again = extract(&mut app);
    assert_eq!(again.get::<StandardFrame>(), Some(frame));
    // The registry knows the components with defaults (the editor's Add
    // component list).
    let registry = app.world().resource::<quasar_reflect::TypeRegistry>();
    for name in ["Camera", "Mesh", "Sprite", "Light", "Text"] {
        let r = registry
            .get(name)
            .unwrap_or_else(|| panic!("{name} registered"));
        assert!(r.default_value().is_some(), "{name} has a default");
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn draws_meshes_sprites_and_text() {
    let mut app = app();
    let snapshot = extract(&mut app);
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let setup = app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).unwrap();
    let (w, h) = (320u32, 200u32);
    let target = quasar_frame::OffscreenTarget::new(&gpu, w, h).unwrap();
    let report = composer
        .render_offscreen(&gpu, &target, &snapshot.view())
        .unwrap();
    let px = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [report.rgba[i], report.rgba[i + 1], report.rgba[i + 2]]
    };
    let count = |f: &dyn Fn([u8; 3]) -> bool| {
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .filter(|&(x, y)| f(px(x, y)))
            .count()
    };
    let red = count(&|p| p[0] > 100 && p[1] < 40 && p[2] < 40);
    let green = count(&|p| p[1] > 200 && p[0] < 40 && p[2] < 40);
    let white = count(&|p| p[0] > 200 && p[1] > 200 && p[2] > 200);
    assert!((400..800).contains(&red), "{red} red cube pixels");
    assert!(green > 800, "{green} green sprite pixels");
    assert!(white > 40, "{white} text pixels");
    // The cube is on the left, the sprite on the right.
    assert!(px(w / 2 - 60, h / 2)[0] > 100);
    assert!(px(w / 2 + 60, h / 2)[1] > 200);
    // The background is the camera's clear colour.
    assert_eq!(px(2, 2), [0, 0, 0]);
    composer.release(&gpu).unwrap();
    target.release(&gpu).unwrap();
    gpu.wait().unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn draws_gltf_models_from_the_asset_root() {
    use quasar_render_graph::standard::AssetRoot;
    let mut app = App::new();
    app.insert_resource(AssetRoot(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/nightwatch/assets"
        )
        .into(),
    ));
    app.add_plugins((ComponentsPlugin::default(), StandardRenderPlugin::default()));
    let w = app.world_mut();
    w.spawn((
        Transform::from_xyz(0.0, 0.6, 2.5),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Camera::default()
        },
    ));
    w.spawn((
        Transform::default(),
        Mesh {
            shape: Shape::Model("blaster-kit/crate-medium.glb".into()),
            color: [1.0; 4],
            ..Mesh::default()
        },
    ));
    let snapshot = extract(&mut app);
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let setup = app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).unwrap();
    let target = quasar_frame::OffscreenTarget::new(&gpu, 160, 120).unwrap();
    let report = composer
        .render_offscreen(&gpu, &target, &snapshot.view())
        .unwrap();
    let drawn = report
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 20 || p[1] > 20 || p[2] > 20)
        .count();
    assert!(drawn > 200, "{drawn} model pixels");
    composer.release(&gpu).unwrap();
    target.release(&gpu).unwrap();
    gpu.wait().unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_missing_file_is_named_and_shows_up_once_it_is_there() {
    use quasar_render_graph::standard::AssetRoot;
    let kit = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/nightwatch/assets/blaster-kit");
    let dir = std::env::temp_dir().join(format!("quasar-missing-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("Textures")).unwrap();
    std::fs::copy(kit.join("crate-medium.glb"), dir.join("crate.glb")).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot(dir.clone()));
    app.add_plugins((ComponentsPlugin::default(), StandardRenderPlugin::default()));
    app.world_mut()
        .spawn((Transform::from_xyz(0.0, 0.6, 2.5), Camera::default()));
    app.world_mut().spawn((
        Transform::default(),
        Mesh {
            shape: Shape::Model("crate.glb".into()),
            ..Mesh::default()
        },
    ));
    let snapshot = extract(&mut app);
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let setup = app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).unwrap();
    let target = quasar_frame::OffscreenTarget::new(&gpu, 160, 120).unwrap();
    let mut problems = || -> Vec<String> {
        composer
            .render_offscreen(&gpu, &target, &snapshot.view())
            .unwrap();
        composer.problems().map(str::to_owned).collect()
    };
    let first = problems();
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(
        first[0].contains("crate.glb: ") && first[0].contains("needs Textures/colormap.png"),
        "{first:?}"
    );
    std::fs::copy(
        kit.join("Textures/colormap.png"),
        dir.join("Textures/colormap.png"),
    )
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(problems(), Vec::<String>::new());
    composer.release(&gpu).unwrap();
    target.release(&gpu).unwrap();
    gpu.wait().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
