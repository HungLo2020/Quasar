//! The standard renderer draws particle effects with no game code.
#![cfg(all(feature = "standard", feature = "particles"))]
use quasar_components::render::{Camera, Mesh, Shape, Sprite};
use quasar_components::{AssetRoot, ParticleEffect, Particles, Transform};
use quasar_frame::Gpu;
use quasar_math::{Quat, Vec3};
use quasar_render_graph::runtime::{LastFrame, RenderRequests, RenderSetup, Renderer, flush};
use quasar_render_graph::standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;
use std::time::Duration;

const SIZE: (u32, u32) = (160, 120);

fn app() -> App {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/effects"
    )));
    app.add_plugins(StandardRenderPlugin::default());
    app
}

fn run(app: &mut App, seconds: f32) {
    for _ in 0..(seconds * 20.0).round() as u32 {
        app.frame(Duration::from_millis(50));
    }
}

fn brightness(rgba: &[u8]) -> f32 {
    let sum: u64 = rgba
        .chunks(4)
        .map(|p| p[..3].iter().map(|c| u64::from(*c)).sum::<u64>())
        .sum();
    sum as f32 / (rgba.len() / 4) as f32
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * SIZE.0 + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

/// A dark evening with a floor.
fn evening() -> App {
    let mut app = app();
    let w = app.world_mut();
    w.spawn((
        Camera {
            clear_color: [0.01, 0.01, 0.02, 1.0],
            ambient: [0.05; 3],
            ..Default::default()
        },
        Transform::from_xyz(0.0, 1.5, 6.0).with_rotation(Quat::from_rotation_x(-0.05)),
    ));
    w.spawn((
        Mesh {
            shape: Shape::Plane,
            color: [0.1, 0.1, 0.1, 1.0],
            ..Default::default()
        },
        Transform::IDENTITY.with_scale(Vec3::splat(20.0)),
    ));
    app
}

fn save(name: &str, rgba: &[u8]) {
    if let Some(folder) = std::env::var_os("QUASAR_TEST_PICTURES") {
        quasar_frame::Image::new(SIZE.0, SIZE.1, rgba.to_vec())
            .unwrap()
            .write_png(std::path::Path::new(&folder).join(name))
            .unwrap();
    }
}

#[test]
#[ignore = "needs a GPU"]
fn a_campfire_burns_and_an_explosion_is_over_soon() {
    let mut app = evening();
    let dark = brightness(&screenshot(&mut app, SIZE).unwrap());
    let fire = app
        .world_mut()
        .spawn((
            Particles::new("campfire.particles.json"),
            Transform::from_xyz(0.0, 0.1, 0.0),
        ))
        .id();
    run(&mut app, 2.0);
    let burning = screenshot(&mut app, SIZE).unwrap();
    save("campfire.png", &burning);
    // Orange somewhere in the flames.
    let flames = (72..88).flat_map(|x| (60..78).map(move |y| (x, y)));
    let hot = flames.filter(|&(x, y)| {
        let [r, g, b] = pixel(&burning, x, y);
        r > 180 && r > g && g > b
    });
    assert!(hot.count() > 20);
    assert!(brightness(&burning) > dark + 3.0);
    app.world_mut().entity_mut(fire).despawn();

    let boom = app
        .world_mut()
        .spawn((
            Particles::once("explosion.particles.json"),
            Transform::from_xyz(0.0, 1.5, 0.0),
        ))
        .id();
    run(&mut app, 0.1);
    let flash = screenshot(&mut app, SIZE).unwrap();
    save("explosion-1.png", &flash);
    assert!(brightness(&flash) > dark + 12.0, "{}", brightness(&flash));
    run(&mut app, 0.4);
    save("explosion-2.png", &screenshot(&mut app, SIZE).unwrap());
    run(&mut app, 2.0);
    assert!(app.world().get_entity(boom).is_err());
    let after = brightness(&screenshot(&mut app, SIZE).unwrap());
    assert!((after - dark).abs() < 0.5, "{after} {dark}");
}

#[test]
#[ignore = "needs a GPU"]
fn particles_keep_to_their_layer_among_sprites() {
    let mut app = app();
    let w = app.world_mut();
    w.spawn((
        Transform::from_xyz(0.0, 0.0, 5.0),
        Camera::orthographic(4.0),
    ));
    w.spawn((
        Sprite {
            size: [4.0, 4.0],
            tint: [0.0, 0.0, 1.0, 1.0],
            layer: 1,
            ..Default::default()
        },
        Transform::IDENTITY,
    ));
    let one = |x: f32, layer: i32| {
        let effect = ParticleEffect {
            rate: 0.0,
            burst: 1,
            life: [100.0; 2],
            speed: [0.0; 2],
            size: [2.0; 2],
            colors: vec![[1.0, 0.0, 0.0, 1.0]],
            flat: true,
            layer,
            ..Default::default()
        };
        (Particles::from(effect), Transform::from_xyz(x, 0.0, 0.0))
    };
    w.spawn(one(-1.0, 0));
    w.spawn(one(1.0, 2));
    run(&mut app, 0.1);
    let picture = screenshot(&mut app, SIZE).unwrap();
    save("layers.png", &picture);
    assert_eq!(pixel(&picture, 50, 60), [0, 0, 255]);
    let [r, _, b] = pixel(&picture, 110, 60);
    assert!(r > 240 && b < 60, "{:?}", pixel(&picture, 110, 60));
}

/// What the game looks like after `seconds`, drawn all along.
fn film(effect: ParticleEffect, seconds: f32) -> Vec<u8> {
    let mut app = evening();
    let gpu = Gpu::headless().unwrap();
    let composer = app.world().resource::<RenderSetup>().build(&gpu).unwrap();
    let renderer = Renderer::inline_offscreen(gpu, composer, SIZE.0, SIZE.1).unwrap();
    let w = app.world_mut();
    w.insert_non_send(renderer);
    w.resource_mut::<RenderRequests>().readback = true;
    w.spawn((Particles::from(effect), Transform::from_xyz(0.0, 0.5, 0.0)));
    run(&mut app, seconds);
    flush(app.world_mut()).unwrap();
    app.world().resource::<LastFrame>().rgba.clone().unwrap()
}

#[test]
#[ignore = "needs a GPU"]
fn the_graphics_card_moves_them_as_the_processor_does() {
    let few = ParticleEffect {
        rate: 400.0,
        life: [0.4, 1.2],
        spread: 25.0,
        speed: [1.0, 2.5],
        size: [0.25, 0.1],
        size_varies: 0.5,
        pull: [0.5, -1.0, 0.0],
        drag: 0.6,
        sway: 0.4,
        glow: true,
        colors: vec![[1.0, 0.5, 0.1, 0.5], [0.8, 0.1, 0.05, 0.0]],
        ..Default::default()
    };
    let many = ParticleEffect {
        many: true,
        ..few.clone()
    };
    let (a, b) = (film(few, 1.5), film(many.clone(), 1.5));
    save("few.png", &a);
    save("many.png", &b);
    let differs = a.iter().zip(&b).filter(|(a, b)| a.abs_diff(**b) > 24);
    assert!(brightness(&a) > 10.0, "{}", brightness(&a));
    let differs = differs.count();
    assert!(differs < a.len() / 200, "{differs}");

    // A picture taken without having drawn the time before shows them too.
    let mut app = evening();
    app.world_mut()
        .spawn((Particles::from(many), Transform::from_xyz(0.0, 0.5, 0.0)));
    run(&mut app, 1.5);
    let c = screenshot(&mut app, SIZE).unwrap();
    save("many-later.png", &c);
    let (b, c) = (brightness(&b), brightness(&c));
    assert!((b - c).abs() < b * 0.2, "{b} {c}");
}
