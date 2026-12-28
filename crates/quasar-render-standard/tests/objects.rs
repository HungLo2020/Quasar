//! The standard renderer draws the built-in components with no game code.

use quasar_animation::Marker;
use quasar_components::render::{
    Animation, AnimationState, Camera, Light, LightKind, Mesh, OnBone, PreviewAnimations, Shape,
    Sprite, Text,
};
use quasar_components::{
    AnimationEvent, AnimationEvents, AnimationLayers, ComponentsPlugin, DrawnTransforms,
    GlobalTransform, Hidden, Transform,
};
use quasar_math::{Quat, Vec3};
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_standard::{AssetRoot, Models, StandardFrame, StandardRenderPlugin};
use quasar_runtime::prelude::*;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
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
    assert_eq!(frame.all_meshes().count(), 1);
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

/// Scaled to nothing, something is not drawn and does no harm.
#[test]
fn what_has_no_size_is_left_out() {
    let mut app = app();
    for scale in [[0.0; 3], [1.0, 0.0, 1.0], [f32::NAN; 3]] {
        let place = Transform {
            scale: scale.into(),
            ..Transform::default()
        };
        app.world_mut().spawn((place, Mesh::default()));
    }
    let snapshot = extract(&mut app);
    let frame = snapshot.get::<StandardFrame>().unwrap();
    assert_eq!(frame.all_meshes().count(), 1);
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
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/nightwatch/assets"
    )));
    app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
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
    let kit = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/nightwatch/assets/blaster-kit");
    let dir = std::env::temp_dir().join(format!("quasar-missing-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("Textures")).unwrap();
    std::fs::copy(kit.join("crate-medium.glb"), dir.join("crate.glb")).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.clone()));
    app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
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
    // The colours of a corner and of where the crate is, and what is missing.
    let mut problems = || -> ([[u8; 3]; 2], Vec<String>) {
        let report = composer
            .render_offscreen(&gpu, &target, &snapshot.view())
            .unwrap();
        let colours = [0, 76 * 160 + 80].map(|i| [0, 1, 2].map(|c| report.rgba[i * 4 + c]));
        (colours, composer.problems().map(str::to_owned).collect())
    };
    // The model shows all the same, without its colours.
    let ([background, plain], first) = problems();
    assert!(plain[0] > background[0] + 30, "{plain:?} {background:?}");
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
    let ([_, coloured], left) = problems();
    assert_eq!(left, Vec::<String>::new());
    assert_ne!(coloured, plain);
    composer.release(&gpu).unwrap();
    target.release(&gpu).unwrap();
    gpu.wait().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Draws `app` offscreen; `QUASAR_SHOTS=DIR` keeps the picture as `name`.
fn shot(app: &mut App, name: &str, (w, h): (u32, u32)) -> Vec<u8> {
    let snapshot = extract(app);
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let setup = app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).unwrap();
    let target = quasar_frame::OffscreenTarget::new(&gpu, w, h).unwrap();
    let report = composer
        .render_offscreen(&gpu, &target, &snapshot.view())
        .unwrap();
    let problems: Vec<_> = composer.problems().map(str::to_owned).collect();
    assert!(problems.is_empty(), "{problems:?}");
    composer.release(&gpu).unwrap();
    target.release(&gpu).unwrap();
    gpu.wait().unwrap();
    if let Some(dir) = std::env::var_os("QUASAR_SHOTS") {
        let path = std::path::Path::new(&dir).join(format!("{name}.png"));
        quasar_frame::Image::new(w, h, report.rgba.clone())
            .unwrap()
            .write_png(path)
            .unwrap();
    }
    report.rgba
}

/// A floor with a few things standing on it, seen from above.
fn yard(light: Light, at: Transform) -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
    let w = app.world_mut();
    w.spawn((
        Transform::from_xyz(0.0, 6.0, 9.0).with_rotation(Quat::from_rotation_x(-0.6)),
        Camera::default(),
    ));
    w.spawn((at, light));
    w.spawn((
        Transform::default().with_scale(quasar_math::Vec3::new(40.0, 1.0, 40.0)),
        Mesh {
            shape: Shape::Plane,
            ..Mesh::default()
        },
    ));
    for (shape, x, z) in [
        (Shape::Cube, -2.5, 0.0),
        (Shape::Sphere, 0.0, 0.0),
        (Shape::Cylinder, 2.5, 0.0),
        (Shape::Cube, 1.0, -14.0),
    ] {
        w.spawn((
            Transform::from_xyz(x, 0.5, z),
            Mesh {
                shape,
                color: [0.8, 0.3, 0.2, 1.0],
                ..Mesh::default()
            },
        ));
    }
    app
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn every_kind_of_light_casts_shadows() {
    let size = (640u32, 400u32);
    for (name, kind, at) in [
        (
            "sun",
            LightKind::Directional,
            Transform::default()
                .with_rotation(Quat::from_rotation_y(0.9) * Quat::from_rotation_x(-0.8)),
        ),
        (
            "spot",
            LightKind::Spot,
            Transform::from_xyz(0.0, 6.0, 3.0).with_rotation(Quat::from_rotation_x(-1.1)),
        ),
        (
            "point",
            LightKind::Point,
            Transform::from_xyz(0.8, 2.5, 1.5),
        ),
    ] {
        let light = Light {
            kind,
            intensity: 1.0,
            range: 20.0,
            angle: 70.0,
            ..Light::default()
        };
        let with = shot(&mut yard(light, at), &format!("shadows_{name}"), size);
        let without = shot(
            &mut yard(
                Light {
                    shadows: false,
                    ..light
                },
                at,
            ),
            &format!("shadows_{name}_off"),
            size,
        );
        let bright = |p: &[u8]| p[0] as i32 + p[1] as i32 + p[2] as i32;
        let (mut darker, mut lighter) = (0, 0);
        for (a, b) in with.chunks(4).zip(without.chunks(4)) {
            darker += (bright(b) - bright(a) > 40) as u32;
            lighter += (bright(a) - bright(b) > 6) as u32;
        }
        let all = size.0 * size.1;
        assert!(
            darker > all / 600 && darker < all / 5,
            "{name}: {darker} of {all} pixels in shadow"
        );
        assert_eq!(lighter, 0, "{name}");
    }
}

/// The folder with the model `skinned_bar.gltf`: a bar two units high whose
/// clip `bend` turns its upper half.
fn bar_folder() -> std::path::PathBuf {
    concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../quasar-assets/tests/fixtures"
    )
    .into()
}

fn bar(animation: Option<Animation>) -> (App, Entity) {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(bar_folder()));
    app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
    let w = app.world_mut();
    w.spawn((
        Transform::from_xyz(0.0, 1.0, 5.0),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Camera::default()
        },
    ));
    let mut bar = w.spawn((
        Transform::default(),
        Mesh {
            shape: Shape::Model("skinned_bar.gltf".into()),
            color: [1.0; 4],
            unlit: true,
            ..Mesh::default()
        },
    ));
    if let Some(animation) = animation {
        bar.insert(animation);
    }
    let bar = bar.id();
    (app, bar)
}

#[test]
fn a_tool_watches_an_animation_that_is_not_played() {
    let waiting = Animation {
        playing: false,
        looping: false,
        ..Animation::new("bend")
    };
    let (mut app, e) = bar(Some(waiting));
    let mut time = |watched: Option<f32>| {
        let world = app.world_mut();
        let watched = watched.map(|seconds| (e, seconds));
        world.insert_resource(PreviewAnimations(watched.into_iter().collect()));
        let snapshot = extract(&mut app);
        let frame = snapshot.get::<StandardFrame>().unwrap();
        let state = frame.meshes[0].animation.clone().unwrap();
        (state.time, state.duration)
    };
    let (at, length) = time(Some(0.25));
    assert_eq!(at, 0.25);
    // It holds its end for a moment, and starts over.
    assert_eq!(time(Some(length + 0.5)).0, length);
    assert!((time(Some(length + 0.8)).0 - 0.1).abs() < 1e-3);
    assert_eq!(time(None).0, 0.0);
}

#[test]
fn what_is_hidden_is_left_out_with_all_below_it() {
    let mut app = app();
    let w = app.world_mut();
    let box_at = |x| (Transform::from_xyz(x, 0.0, 0.0), Mesh::default());
    let cart = w.spawn((box_at(1.0), Hidden {})).id();
    let wheel = w.spawn((box_at(1.0), ChildOf(cart))).id();
    let count = |app: &mut App| {
        let snapshot = extract(app);
        snapshot
            .get::<StandardFrame>()
            .unwrap()
            .all_meshes()
            .count()
    };
    let before = count(&mut app);
    app.world_mut().entity_mut(cart).remove::<Hidden>();
    assert_eq!(count(&mut app), before + 2);
    app.world_mut().entity_mut(wheel).insert(Hidden {});
    assert_eq!(count(&mut app), before + 1);
    app.world_mut().entity_mut(cart).insert(Hidden {});
    app.world_mut().entity_mut(wheel).remove::<Hidden>();
    assert_eq!(count(&mut app), before);
}

#[test]
fn what_is_on_a_bone_moves_with_it() {
    let paused = Animation {
        playing: false,
        ..Animation::new("bend")
    };
    let (mut app, bar) = bar(Some(paused));
    let w = app.world_mut();
    w.entity_mut(bar).insert(Transform::from_xyz(3.0, 0.0, 0.0));
    let held = |w: &mut World, bone: &str, parent, at: Transform| {
        w.spawn((OnBone::new(bone), at, Mesh::default(), ChildOf(parent)))
            .id()
    };
    let hat = held(w, "tip", bar, Transform::from_xyz(0.0, 1.0, 0.0));
    let feather = w
        .spawn((Transform::from_xyz(0.0, 0.5, 0.0), ChildOf(hat)))
        .id();
    let lost = held(w, "tail", bar, Transform::from_xyz(0.0, 1.0, 0.0));
    let mut drawn = |seconds: f32, e: Entity| {
        let w = app.world_mut();
        w.insert_resource(PreviewAnimations([(bar, seconds)].into_iter().collect()));
        extract(&mut app);
        let w = app.world();
        let drawn = w.resource::<DrawnTransforms>();
        let global = w.get::<GlobalTransform>(e).unwrap();
        (drawn.get(e, global).translation(), global.translation())
    };
    // Upright: on the end of the bar, a step above the bone.
    let (up, simulated) = drawn(0.0, hat);
    assert!(up.distance(Vec3::new(3.0, 2.0, 0.0)) < 1e-3, "{up}");
    assert_eq!(simulated, Vec3::new(3.0, 1.0, 0.0));
    // Bent and stretched: turned about the bone, which is higher now, and what
    // is on the hat with it. Nothing on it is stretched.
    let bone = Vec3::new(3.0, 1.5, 0.0);
    let turned = Vec3::new(-1.0, 1.0, 0.0).normalize();
    let (bent, simulated) = drawn(0.5, hat);
    assert!(bent.distance(bone + turned) < 1e-3, "{bent}");
    assert_eq!(simulated, Vec3::new(3.0, 1.0, 0.0));
    let (top, _) = drawn(0.5, feather);
    assert!(top.distance(bone + turned * 1.5) < 1e-3, "{top}");
    // A bone that the model lacks: where it would be without one.
    assert_eq!(drawn(0.5, lost).0, Vec3::new(3.0, 1.0, 0.0));
}

#[test]
fn animations_play_loop_fade_and_finish() {
    let (mut app, e) = bar(Some(Animation::new("bend")));
    let state = |app: &App| app.world().get::<AnimationState>(e).unwrap().clone();
    // In ticks of 50 ms.
    let run = |app: &mut App, ticks: u32| {
        for _ in 0..ticks {
            app.frame(std::time::Duration::from_millis(50));
        }
    };
    run(&mut app, 1);
    let length = state(&app).duration;
    assert_eq!(length, 1.0);
    run(&mut app, 4);
    assert!((state(&app).time - 0.25).abs() < 1e-3);
    // Paused with the game, and with its own switch.
    app.world_mut().resource_mut::<Clock>().freeze();
    run(&mut app, 5);
    app.world_mut().resource_mut::<Clock>().unfreeze();
    let animation = |app: &mut App, f: &dyn Fn(&mut Animation)| {
        f(&mut app.world_mut().get_mut::<Animation>(e).unwrap());
    };
    animation(&mut app, &|a| a.playing = false);
    run(&mut app, 5);
    assert!((state(&app).time - 0.25).abs() < 1e-3);
    animation(&mut app, &|a| a.playing = true);
    run(&mut app, 20);
    assert!((state(&app).time - 0.25).abs() < 1e-3, "it loops");
    assert!(!state(&app).finished());
    // Another clip (here the first one, by its empty name) fades in.
    animation(&mut app, &|a| a.play_once(""));
    run(&mut app, 2);
    let s = state(&app);
    assert_eq!(s.previous.as_ref().unwrap().0, "bend");
    assert!((s.weight - 0.5).abs() < 1e-3 && (s.time - 0.1).abs() < 1e-3);
    run(&mut app, 100);
    assert!(state(&app).finished() && state(&app).previous.is_none());
    app.world_mut()
        .get_mut::<AnimationState>(e)
        .unwrap()
        .restart();
    assert!(!state(&app).finished());
}

#[test]
fn a_layer_moves_its_bone_and_leaves_the_rest() {
    let still = Animation {
        playing: false,
        ..Animation::new("bend")
    };
    let (mut app, bar) = bar(Some(still));
    let mut layers = AnimationLayers::default();
    layers.play_once("tip", "bend");
    let marks = [("bend".into(), vec![Marker::new(0.3, "creak")])];
    let marks = AnimationEvents {
        clips: marks.into(),
    };
    app.world_mut().entity_mut(bar).insert((layers, marks));
    #[derive(Resource, Default)]
    struct Heard(Vec<AnimationEvent>);
    app.init_resource::<Heard>().add_systems(
        PostTick,
        |mut events: MessageReader<AnimationEvent>, mut heard: ResMut<Heard>| {
            heard.0.extend(events.read().cloned());
        },
    );
    let model = app.world().resource::<Models>().get("skinned_bar.gltf");
    let model = model.unwrap();
    let nodes = |app: &App| {
        let state = app.world().get::<AnimationState>(bar);
        let pose = model.pose(state);
        ["root", "tip"].map(|name| model.node(&pose, name).unwrap())
    };
    let ms = std::time::Duration::from_millis;
    app.frame(ms(0));
    let rest = nodes(&app);
    for _ in 0..5 {
        app.frame(ms(100));
    }
    let bent = nodes(&app);
    assert_eq!(bent[0], rest[0]);
    assert_ne!(bent[1][0], rest[1][0], "it turns");
    assert_eq!(bent[1][3], rest[1][3], "and stays where the root has it");
    for _ in 0..30 {
        app.frame(ms(100));
    }
    assert_eq!(nodes(&app), rest);
    let layers = app.world().get::<AnimationLayers>(bar).unwrap();
    assert!(!layers.is_playing("tip"));
    let heard = &app.world().resource::<Heard>().0;
    let creak = AnimationEvent {
        entity: bar,
        clip: "bend".into(),
        event: "creak".into(),
    };
    assert_eq!(*heard, [creak]);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn skinned_models_are_drawn_in_their_pose() {
    let size = (320u32, 320u32);
    let lit = |rgba: &[u8]| {
        rgba.chunks(4)
            .enumerate()
            .filter(|(_, p)| p[0] > 60)
            .map(|(i, _)| (i as u32 % size.0, i as u32 / size.0))
            .collect::<Vec<_>>()
    };
    // In its own pose the bar stands straight up.
    let rest = lit(&shot(&mut bar(None).0, "bar_rest", size));
    assert!(rest.len() > 500, "{} pixels", rest.len());
    let centre = |p: &[(u32, u32)]| p.iter().map(|p| p.0 as f32).sum::<f32>() / p.len() as f32;
    assert!((centre(&rest) - 160.0).abs() < 4.0, "{}", centre(&rest));
    // Bent, it reaches out to one side.
    let (mut app, _) = bar(Some(Animation {
        looping: false,
        ..Animation::new("bend")
    }));
    app.frame(std::time::Duration::from_secs(10));
    let bent = lit(&shot(&mut app, "bar_bent", size));
    assert!(bent.len() > 500, "{} pixels", bent.len());
    let widest = |p: &[(u32, u32)]| {
        let (a, b) = (p.iter().map(|p| p.0).min(), p.iter().map(|p| p.0).max());
        b.unwrap() - a.unwrap()
    };
    assert!(
        widest(&bent) > widest(&rest) + 20,
        "{} {}",
        widest(&bent),
        widest(&rest)
    );
}

/// Only what is in the level of the camera is drawn, lights and all.
#[test]
fn each_level_is_drawn_alone() {
    use quasar_components::level::move_to_level;
    use quasar_components::ui::{UiLabel, UiPlace};
    use quasar_components::{InLevel, Level, Look};
    use quasar_render_standard::LookFrame;
    let mut app = app();
    let w = app.world_mut();
    let cave = w.spawn(Level::new("cave")).id();
    let lamp = Light {
        kind: LightKind::Point,
        ..Light::default()
    };
    let fog = Look {
        priority: 7,
        ..Look::default()
    };
    w.spawn((Transform::IDENTITY, Mesh::default(), ChildOf(cave)));
    w.spawn((Transform::IDENTITY, Mesh::default(), ChildOf(cave)));
    w.spawn((Transform::IDENTITY, lamp, ChildOf(cave)));
    w.spawn((Transform::IDENTITY, fog, ChildOf(cave)));
    let label = |text: &str| UiLabel {
        text: text.into(),
        ..UiLabel::default()
    };
    w.spawn((UiPlace::default(), label("Lives: 3")));
    w.spawn((UiPlace::default(), label("Mind your head"), ChildOf(cave)));
    let seen = |app: &mut App| {
        app.frame(std::time::Duration::ZERO);
        let snapshot = extract(app);
        let frame = snapshot.get::<StandardFrame>().unwrap();
        let looks = snapshot.get::<LookFrame>().map_or(0, |l| l.looks.len());
        let ui = app.world().resource::<quasar_systems::ui::UiScreen>();
        (
            frame.all_meshes().count(),
            frame.sprites.len(),
            frame.lights[0].light.kind,
            looks,
            ui.parts().count(),
        )
    };
    assert_eq!(seen(&mut app), (1, 1, LightKind::Directional, 0, 1));
    let mut cameras = app.world_mut().query_filtered::<Entity, With<Camera>>();
    let camera = cameras.single(app.world()).unwrap();
    let to = InLevel::new(cave);
    move_to_level(app.world_mut(), camera, to, Transform::IDENTITY);
    assert_eq!(seen(&mut app), (2, 0, LightKind::Point, 1, 2));
}
