//! Scenes with `Lighting3d`: materials and light as in the real world.
#![cfg(feature = "standard")]
use quasar_components::render::{Camera, Mesh, Shape, Sprite, Text};
use quasar_components::{AssetRoot, Lighting3d, Material, Sky, ToneCurve, Transform};
use quasar_math::{Quat, Vec3};
use quasar_render_graph::standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;
use std::path::{Path, PathBuf};

const SIZE: (u32, u32) = (160, 120);

fn app_at(camera: Transform, ambient: f32) -> App {
    let mut app = App::new();
    app.add_plugins(StandardRenderPlugin::default());
    app.world_mut().spawn((
        Camera {
            clear_color: [0.1, 0.2, 0.4, 1.0],
            ambient: [ambient; 3],
            ..Default::default()
        },
        camera,
    ));
    app
}

fn picture_of(app: &mut App, name: &str, size: (u32, u32)) -> Vec<u8> {
    let rgba = screenshot(app, size).unwrap();
    if let Some(folder) = std::env::var_os("QUASAR_TEST_PICTURES") {
        quasar_frame::Image::new(size.0, size.1, rgba.clone())
            .unwrap()
            .write_png(Path::new(&folder).join(format!("realistic-{name}.png")))
            .unwrap();
    }
    rgba
}

fn picture(app: &mut App, name: &str) -> Vec<u8> {
    picture_of(app, name, SIZE)
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [i32; 3] {
    let i = ((y * SIZE.0 + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]].map(i32::from)
}

/// A folder for this test's files.
fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("realistic-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn write(folder: &Path, name: &str, size: (u32, u32), rgba: Vec<u8>) {
    let image = quasar_frame::Image::new(size.0, size.1, rgba).unwrap();
    image.write_png(folder.join(name)).unwrap();
}

/// Colors that no light changes are the same in both ways of drawing, all the
/// way from the component to the screen.
#[test]
#[ignore = "needs a GPU"]
fn colors_stay_what_they_were_chosen_to_be() {
    let folder = folder("colors");
    write(&folder, "gray.png", (1, 1), vec![90, 140, 200, 255]);
    let scene = |realistic: bool| {
        let mut app = App::new();
        app.insert_resource(AssetRoot(folder.clone()));
        app.add_plugins(StandardRenderPlugin::default());
        let w = app.world_mut();
        w.spawn((
            Camera {
                clear_color: [0.1, 0.2, 0.4, 1.0],
                ..Default::default()
            },
            Transform::from_xyz(0.0, 0.0, 6.0),
        ));
        let mut card = |x: f32, y: f32, mesh: Mesh| {
            w.spawn((mesh, Transform::from_xyz(x, y, 0.0)));
        };
        let plain = Mesh {
            shape: Shape::Quad,
            unlit: true,
            ..Default::default()
        };
        card(
            -2.0,
            1.0,
            Mesh {
                color: [0.7, 0.4, 0.1, 1.0],
                ..plain.clone()
            },
        );
        card(
            0.0,
            1.0,
            Mesh {
                texture: "gray.png".into(),
                color: [1.0, 0.8, 0.6, 1.0],
                ..plain
            },
        );
        w.spawn((
            Sprite {
                image: "gray.png".into(),
                tint: [0.9, 0.5, 0.9, 1.0],
                ..Default::default()
            },
            Transform::from_xyz(2.0, 1.0, 0.0),
        ));
        w.spawn((
            Text {
                text: "Hm".into(),
                size: 2.0,
                color: [0.3, 0.9, 0.6, 1.0],
            },
            Transform::from_xyz(-3.0, -1.0, 0.0),
        ));
        if realistic {
            w.spawn(Lighting3d {
                tone: ToneCurve::None,
                ..Default::default()
            });
        }
        picture(
            &mut app,
            if realistic {
                "colors"
            } else {
                "colors-classic"
            },
        )
    };
    let (classic, realistic) = (scene(false), scene(true));
    let _ = std::fs::remove_dir_all(&folder);
    assert_eq!(pixel(&classic, 45, 43), [178, 102, 26]);
    for (x, y) in [(45, 43), (80, 43), (114, 43), (3, 3), (33, 75)] {
        let (a, b) = (pixel(&classic, x, y), pixel(&realistic, x, y));
        let near = a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 5);
        assert!(near, "at {x} {y}: {a:?} became {b:?}");
    }
}

/// Balls from smooth to rough, metal behind plastic, under a sky.
#[test]
#[ignore = "needs a GPU"]
fn balls_under_a_sky() {
    let camera = Transform::from_xyz(0.0, 2.2, 7.5).with_rotation(Quat::from_rotation_x(-0.2));
    let mut app = app_at(camera, 0.3);
    let w = app.world_mut();
    w.spawn((Sky::default(), Transform::IDENTITY));
    w.spawn(Lighting3d::default());
    w.spawn((
        Mesh {
            shape: Shape::Plane,
            color: [0.55, 0.5, 0.45, 1.0],
            ..Default::default()
        },
        Material::rough(0.8),
        Transform::IDENTITY.with_scale(Vec3::splat(60.0)),
    ));
    for i in 0..7 {
        let roughness = i as f32 / 6.0;
        for (z, metal, color) in [
            (0.0, 1.0, [1.0, 0.78, 0.4, 1.0]),
            (1.6, 0.0, [0.75, 0.1, 0.1, 1.0]),
        ] {
            w.spawn((
                Mesh {
                    shape: Shape::Sphere,
                    color,
                    ..Default::default()
                },
                Material {
                    metal,
                    roughness,
                    ..Default::default()
                },
                Transform::from_xyz((i as f32 - 3.0) * 1.2, 0.5 + 0.6 * metal, z),
            ));
        }
    }
    let size = (960, 540);
    let big = picture_of(&mut app, "balls", size);
    assert_eq!(big.len(), 960 * 540 * 4);
}
