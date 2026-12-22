//! Scenes with `Lighting3d`: materials and light as in the real world.
#![cfg(feature = "standard")]
use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape, Sprite, Text};
use quasar_components::{
    AssetRoot, BouncedLight, EdgeSmoothing, Lighting3d, Material, ReflectionProbe, Sky, ToneCurve,
    Transform,
};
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
        app.insert_resource(AssetRoot::folder(folder.clone()));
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
    let smooth = picture_of(&mut app, "balls", size);
    app.insert_resource(EdgeSmoothing::Off);
    let steps = picture_of(&mut app, "balls-steps", size);
    // How abruptly the picture changes along the outline of the left ball.
    let row = |image: &[u8], y: usize| {
        let at = |x: usize| i32::from(image[(y * 960 + x) * 4]);
        (150..180).map(|x| (at(x + 1) - at(x)).abs()).max().unwrap()
    };
    let sum = |image: &[u8]| (290..325).map(|y| row(image, y)).sum::<i32>();
    assert!(
        sum(&smooth) * 10 < sum(&steps) * 9,
        "{} {}",
        sum(&smooth),
        sum(&steps)
    );
}

/// Bricks: their color, bumps, and openness, roughness and metal in one.
fn write_bricks(folder: &Path) {
    let size = 128u32;
    let height = |x: i32, y: i32| {
        let (x, y) = (x.rem_euclid(128), y.rem_euclid(128));
        let x = (x + (y / 32 % 2) * 32) % 64;
        let edge = x.min(63 - x).min((y % 32).min(31 - y % 32));
        (edge as f32 / 4.0).clamp(0.0, 1.0)
    };
    let mut pictures = [const { Vec::new() }; 3];
    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let h = height(x, y);
            let brick = h > 0.4;
            let color = if brick {
                [150, 70, 50]
            } else {
                [150, 145, 135]
            };
            pictures[0].extend([color[0], color[1], color[2], 255]);
            let slope = |a: f32, b: f32| ((a - b) * 0.5 * 127.0 + 128.0) as u8;
            pictures[1].extend([
                slope(height(x - 1, y), height(x + 1, y)),
                // Up in the picture is up in the bumps.
                slope(height(x, y + 1), height(x, y - 1)),
                230,
                255,
            ]);
            pictures[2].extend([
                (120.0 + 135.0 * h) as u8,
                if brick { 90 } else { 250 },
                0,
                255,
            ]);
        }
    }
    for (name, rgba) in ["bricks", "bumps", "finish"].iter().zip(pictures) {
        write(folder, &format!("{name}.png"), (size, size), rgba);
    }
}

/// A corner of a room with a lamp, in both ways of drawing.
fn room(folder: &Path, realistic: bool, floor: Material) -> App {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(folder));
    app.add_plugins(StandardRenderPlugin::default());
    let w = app.world_mut();
    w.spawn((
        Camera {
            ambient: [0.25; 3],
            ..Default::default()
        },
        Transform::from_xyz(0.0, 1.6, 4.5).with_rotation(Quat::from_rotation_x(-0.15)),
    ));
    if realistic {
        w.spawn(Lighting3d::default());
    }
    w.spawn((
        Light {
            kind: LightKind::Point,
            color: [1.0, 0.8, 0.55],
            intensity: if realistic { 6.0 } else { 1.0 },
            range: 12.0,
            ..Default::default()
        },
        Transform::from_xyz(1.6, 2.2, 1.0),
    ));
    w.spawn((
        Mesh {
            shape: Shape::Plane,
            color: [1.0; 4],
            ..Default::default()
        },
        floor,
        Transform::IDENTITY.with_scale(Vec3::splat(8.0)),
    ));
    w.spawn((
        Mesh {
            shape: Shape::Quad,
            texture: "bricks.png".into(),
            color: [1.0; 4],
            ..Default::default()
        },
        Material {
            tiles: [4.0, 2.0],
            roughness: 1.0,
            ..bumpy()
        },
        Transform::from_xyz(0.0, 2.0, -2.0).with_scale(Vec3::new(8.0, 4.0, 1.0)),
    ));
    for (x, material) in [(-1.2, Material::metal(0.15)), (0.4, Material::rough(0.35))] {
        w.spawn((
            Mesh {
                shape: Shape::Sphere,
                color: [0.9, 0.85, 0.8, 1.0],
                ..Default::default()
            },
            material,
            Transform::from_xyz(x, 0.6, 0.0).with_scale(Vec3::splat(1.2)),
        ));
    }
    app
}

fn bumpy() -> Material {
    Material {
        normal_map: "bumps.png".into(),
        roughness_map: "finish.png".into(),
        metal_map: "finish.png".into(),
        occlusion_map: "finish.png".into(),
        ..Default::default()
    }
}

#[test]
#[ignore = "needs a GPU"]
fn a_material_file_and_its_pictures() {
    let folder = folder("room");
    write_bricks(&folder);
    let text = r#"{ "texture": "bricks.png", "color": [0.9, 0.9, 1, 1],
        "normal_map": "bumps.png", "roughness": 0.4, "tiles": [6, 6] }"#;
    std::fs::write(folder.join("floor.material.json"), text).unwrap();
    let mut both = [false, true].map(|realistic| {
        let mut app = room(&folder, realistic, Material::file("floor.material.json"));
        let name = if realistic { "room" } else { "room-classic" };
        picture(&mut app, name)
    });
    let _ = std::fs::remove_dir_all(&folder);
    let bright = |p: &[u8], x, y| pixel(p, x, y).iter().sum::<i32>();
    for picture in &mut both {
        // Bricks and what is between them, on the wall and on the floor.
        for (row, columns) in [(20, 40..120), (110, 20..140)] {
            let row: Vec<i32> = columns.map(|x| pixel(picture, x, row)[2]).collect();
            let (least, most) = (row.iter().min().unwrap(), row.iter().max().unwrap());
            assert!(*most > least + 15, "no bricks: {row:?}");
        }
    }
    let [classic, realistic] = &both;
    // Metal has no color of its own: it is dark but for the lamp in it.
    let (metal, plastic) = ((55, 72), (92, 67));
    assert!(bright(classic, metal.0, metal.1) > 250);
    assert!(bright(realistic, metal.0, metal.1) < 250);
    assert!(bright(realistic, plastic.0, plastic.1) > 400);
    let lamp = (58..70).flat_map(|x| (54..66).map(move |y| (x, y)));
    let lamp = lamp.map(|(x, y)| bright(realistic, x, y)).max();
    assert!(lamp > Some(500), "{lamp:?}");
}

/// Corners and the places under things get less light from around, and what a
/// lamp lights does not get darker.
#[test]
#[ignore = "needs a GPU"]
fn corners_are_darker() {
    let scene = |occlusion: f32, sun: bool| {
        let camera = Transform::from_xyz(0.0, 3.0, 5.0).looking_at(Vec3::ZERO);
        let mut app = app_at(camera, if sun { 0.0 } else { 0.5 });
        let w = app.world_mut();
        w.spawn(Lighting3d {
            occlusion,
            ..Default::default()
        });
        let mut slab = |size: Vec3, at: Vec3| {
            let color = [0.8, 0.8, 0.8, 1.0];
            w.spawn((
                Mesh {
                    color,
                    ..Default::default()
                },
                Transform::from_translation(at).with_scale(size),
            ));
        };
        slab(Vec3::new(12.0, 0.2, 12.0), Vec3::new(0.0, -0.1, 0.0));
        slab(Vec3::new(1.5, 1.5, 1.5), Vec3::new(0.0, 0.75, 0.0));
        w.spawn((
            Light {
                intensity: if sun { 0.8 } else { 0.0 },
                shadows: false,
                ..Default::default()
            },
            Transform::from_xyz(3.0, 6.0, 5.0).looking_at(Vec3::ZERO),
        ));
        app
    };
    let mut name = 0;
    let mut shot = |occlusion, sun| {
        name += 1;
        picture(&mut scene(occlusion, sun), &format!("corner-{name}"))
    };
    let (open, shaded) = (shot(0.0, false), shot(1.0, false));
    // On the floor, close before the box and far from it.
    let (close, far) = ((80, 69), (20, 100));
    let green = |p: &[u8], (x, y): (u32, u32)| pixel(p, x, y)[1];
    assert!((green(&open, far) - green(&shaded, far)).abs() <= 3);
    assert!(green(&shaded, close) < green(&open, close) - 12);
    // Not a dirty picture: the floor away from things stays even.
    let row: Vec<i32> = (10..40).map(|x| green(&shaded, (x, 100))).collect();
    assert!(row.iter().max().unwrap() - row.iter().min().unwrap() <= 4);
    // With no light from around nothing changes.
    let (open, shaded) = (shot(0.0, true), shot(1.0, true));
    let off = |a: &u8, b: &u8| a.abs_diff(*b);
    let most = open.iter().zip(&shaded).map(|(a, b)| off(a, b)).max();
    assert!(most <= Some(2), "{most:?}");
}

/// A closed room with a red wall on the left, a green one on the right and a
/// lamp in it.
fn lit_room(bounced: Option<BouncedLight>) -> App {
    let camera = Transform::from_xyz(0.0, 1.5, 3.8).looking_at(Vec3::new(0.0, 1.5, -4.0));
    let mut app = app_at(camera, 0.4);
    let w = app.world_mut();
    w.spawn(Lighting3d::default());
    if let Some(bounced) = bounced {
        w.spawn((bounced, Transform::from_xyz(0.0, 1.5, 0.0)));
    }
    let mut slab = |name: &'static str, size: [f32; 3], at: [f32; 3], [r, g, b]: [f32; 3]| {
        w.spawn((
            Name::new(name),
            Mesh {
                color: [r, g, b, 1.0],
                ..Default::default()
            },
            Transform::from_translation(at.into()).with_scale(size.into()),
        ));
    };
    let white = [0.85; 3];
    slab("floor", [7.0, 0.5, 9.0], [0.0, -0.25, 0.0], white);
    slab("roof", [7.0, 0.5, 9.0], [0.0, 3.25, 0.0], white);
    slab("back", [7.0, 4.0, 0.5], [0.0, 1.5, -4.25], white);
    slab("front", [7.0, 4.0, 0.5], [0.0, 1.5, 4.25], white);
    slab(
        "left",
        [0.5, 4.0, 9.0],
        [-3.25, 1.5, 0.0],
        [0.85, 0.05, 0.05],
    );
    slab(
        "right",
        [0.5, 4.0, 9.0],
        [3.25, 1.5, 0.0],
        [0.05, 0.7, 0.05],
    );
    w.spawn((
        Light {
            kind: LightKind::Point,
            intensity: 3.0,
            range: 20.0,
            ..Default::default()
        },
        Transform::from_xyz(0.0, 2.0, 0.0),
    ));
    app
}

#[test]
#[ignore = "needs a GPU"]
fn light_bounces_off_walls() {
    let around = BouncedLight::default();
    let room = BouncedLight {
        spacing: 1.0,
        area: [6.0, 3.0, 8.0],
        ..Default::default()
    };
    // The back wall beside the red wall and beside the green one, and the
    // ceiling in between.
    let (left, right, ceiling) = ((55, 60), (105, 60), (80, 25));
    let red = |p: &[u8], (x, y)| {
        let [r, g, _] = pixel(p, x, y);
        r - g
    };
    let bright = |p: &[u8], (x, y)| pixel(p, x, y).iter().sum::<i32>();
    let flat = picture(&mut lit_room(None), "bounce-none");
    assert!((red(&flat, left) - red(&flat, right)).abs() <= 6);
    for (name, light) in [("around", around), ("room", room)] {
        let mut app = lit_room(Some(light));
        let lit = picture(&mut app, &format!("bounce-{name}"));
        assert!(red(&lit, left) > red(&lit, right) + 12, "{name}");
        assert!(bright(&lit, ceiling) > 60, "{name}");
        // Without the lamp there is nothing left: the room has no window.
        let mut lamps = app.world_mut().query::<&mut Light>();
        lamps.single_mut(app.world_mut()).unwrap().intensity = 0.0;
        let dark = picture(&mut app, &format!("bounce-{name}-dark"));
        assert!(
            bright(&dark, ceiling) < 12,
            "{name}: {}",
            bright(&dark, ceiling)
        );
        // Light from outside comes in once the roof is gone.
        let w = app.world_mut();
        let mut names = w.query::<(Entity, &Name)>();
        let roof = names.iter(w).find(|(_, n)| n.as_str() == "roof").unwrap().0;
        w.despawn(roof);
        let open = picture(&mut app, &format!("bounce-{name}-open"));
        assert!(bright(&open, (80, 60)) > 60, "{name}");
    }
}

/// A mirror ball in the room of [`lit_room`].
fn mirrored(probes: &[(ReflectionProbe, Vec3)]) -> App {
    let mut app = lit_room(None);
    let w = app.world_mut();
    w.spawn((
        Mesh {
            shape: Shape::Sphere,
            ..Default::default()
        },
        Material::metal(0.0),
        Transform::from_xyz(0.0, 1.0, 0.0).with_scale(Vec3::splat(1.6)),
    ));
    for (probe, at) in probes {
        w.spawn((*probe, Transform::from_translation(*at)));
    }
    app
}

#[test]
#[ignore = "needs a GPU"]
fn a_mirror_in_a_room_shows_the_room() {
    let room = ReflectionProbe {
        size: [6.0, 3.0, 8.0],
        blend: 0.0,
        ..Default::default()
    };
    // On the left and right side of the ball, where it shows the walls.
    let (left, right) = ((65, 71), (96, 71));
    let sky = picture(&mut mirrored(&[]), "mirror-none");
    for at in [left, right] {
        let [r, g, b] = pixel(&sky, at.0, at.1);
        assert!((r - g).abs() < 6 && (g - b).abs() < 6, "{r} {g} {b}");
    }
    let mut app = mirrored(&[(room, Vec3::new(0.0, 1.5, 0.0))]);
    let shown = picture(&mut app, "mirror-room");
    let [r, g, _] = pixel(&shown, left.0, left.1);
    assert!(r > g + 40, "the red wall on the left: {r} {g}");
    let [r, g, _] = pixel(&shown, right.0, right.1);
    assert!(g > r + 40, "the green wall on the right: {r} {g}");
    // In front of a probe's room there is the sky again.
    let away = mirrored(&[(room, Vec3::new(0.0, 1.5, 30.0))]);
    let away = picture(&mut { away }, "mirror-away");
    assert_eq!(pixel(&away, left.0, left.1), pixel(&sky, left.0, left.1));
}

#[test]
#[ignore = "needs a GPU"]
fn a_polished_floor_shows_what_stands_on_it() {
    let scene = |screen_reflections: f32, roughness: f32| {
        let camera = Transform::from_xyz(0.0, 1.5, 6.0).looking_at(Vec3::new(0.0, 0.7, 0.0));
        let mut app = app_at(camera, 0.6);
        let w = app.world_mut();
        w.spawn(Lighting3d {
            screen_reflections,
            occlusion: 0.0,
            ..Default::default()
        });
        w.spawn((
            Mesh {
                shape: Shape::Plane,
                color: [0.95, 0.95, 0.95, 1.0],
                ..Default::default()
            },
            Material::metal(roughness),
            Transform::default().with_scale(Vec3::splat(30.0)),
        ));
        w.spawn((
            Mesh {
                color: [0.1, 0.1, 0.1, 1.0],
                emissive: [0.9, 0.1, 0.05],
                ..Default::default()
            },
            Transform::from_xyz(0.0, 1.0, 0.0).with_scale(Vec3::new(1.5, 2.0, 1.0)),
        ));
        app
    };
    let shot = |name: &str, screen, roughness| {
        picture(&mut scene(screen, roughness), &format!("floor-{name}"))
    };
    let (off, on) = (shot("off", 0.0, 0.0), shot("on", 1.0, 0.0));
    let rough = shot("rough", 1.0, 0.8);
    let red = |p: &[u8], x, y| {
        let [r, g, _] = pixel(p, x, y);
        r - g
    };
    // Below the box, and beside its reflection.
    assert!(red(&off, 80, 95) < 10);
    assert!(red(&on, 80, 95) > 100, "{:?}", pixel(&on, 80, 95));
    assert!(red(&on, 25, 95) < 10);
    assert_eq!(pixel(&on, 25, 95), pixel(&off, 25, 95));
    assert!(red(&rough, 80, 95) < 10);
}
