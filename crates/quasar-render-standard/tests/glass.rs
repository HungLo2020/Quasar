//! See-through things, and glass that bends and blurs what is behind it.
use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape};
use quasar_components::{Lighting3d, Material, Transform};
use quasar_math::{Quat, Vec3};
use quasar_render_standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;

const SIZE: (u32, u32) = (240, 160);

type Thing = (Transform, Mesh, Option<Material>);

/// The picture of `things`, seen from 6 in front of the middle.
fn picture(realistic: bool, things: &[Thing]) -> Vec<u8> {
    let mut app = App::new();
    app.add_plugins(StandardRenderPlugin::default());
    let world = app.world_mut();
    if realistic {
        world.spawn(Lighting3d::default());
    }
    world.spawn((
        Transform::from_xyz(0.0, 0.0, 6.0).looking_at(Vec3::ZERO),
        Camera::default(),
    ));
    let sun = Light {
        kind: LightKind::Directional,
        ..Light::default()
    };
    world.spawn((
        Transform::default().looking_at(Vec3::new(0.0, -0.5, -1.0)),
        sun,
    ));
    for (at, mesh, material) in things {
        let mut thing = world.spawn((*at, mesh.clone()));
        if let Some(material) = material {
            thing.insert(material.clone());
        }
    }
    screenshot(&mut app, SIZE).unwrap()
}

fn thing(shape: Shape, at: [f32; 3], size: [f32; 3], color: [f32; 4]) -> Thing {
    let at = Transform {
        translation: at.into(),
        scale: size.into(),
        ..Transform::default()
    };
    let mesh = Mesh {
        shape,
        color,
        ..Mesh::default()
    };
    (at, mesh, None)
}

fn glass(shape: Shape, at: [f32; 3], size: [f32; 3], material: Material) -> Thing {
    let (at, mesh, _) = thing(shape, at, size, [1.0; 4]);
    (at, mesh, Some(material))
}

/// A wall of its own light behind everything: red on the left, blue on the
/// right.
fn wall() -> Vec<Thing> {
    [(-5.0, [1.0, 0.0, 0.0, 1.0]), (5.0, [0.0, 0.0, 1.0, 1.0])]
        .map(|(x, color)| {
            let mut half = thing(Shape::Cube, [x, 0.0, -3.0], [10.0, 20.0, 0.1], color);
            half.1.unlit = true;
            half
        })
        .to_vec()
}

fn with(mut things: Vec<Thing>, more: impl IntoIterator<Item = Thing>) -> Vec<Thing> {
    things.extend(more);
    things
}

fn pixel(picture: &[u8], x: u32, y: u32) -> [i32; 3] {
    let at = ((y * SIZE.0 + x) * 4) as usize;
    std::array::from_fn(|i| i32::from(picture[at + i]))
}

fn apart(a: [i32; 3], b: [i32; 3]) -> i32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).max().unwrap()
}

const MIDDLE: (u32, u32) = (SIZE.0 / 2, SIZE.1 / 2);

#[test]
#[ignore = "requires a GPU"]
fn panes_that_cross_both_show() {
    let pane = |turn: f32, color| {
        let mut pane = thing(Shape::Cube, [0.0; 3], [3.0, 2.0, 0.05], color);
        pane.0.rotation = Quat::from_rotation_y(turn);
        pane
    };
    let red = pane(0.7, [0.9, 0.1, 0.1, 0.5]);
    let blue = pane(-0.7, [0.1, 0.1, 0.9, 0.5]);
    let shots = [vec![red.clone(), blue.clone()], vec![red], vec![blue]];
    for realistic in [false, true] {
        let [both, red, blue] = shots.each_ref().map(|things| picture(realistic, things));
        for x in [MIDDLE.0 - 20, MIDDLE.0 + 20] {
            let at = |shot| pixel(shot, x, MIDDLE.1);
            assert!(apart(at(&both), at(&red)) > 20, "blue is missing at {x}");
            assert!(apart(at(&both), at(&blue)) > 20, "red is missing at {x}");
        }
    }
}

#[test]
#[ignore = "requires a GPU"]
fn a_see_through_ball_is_even() {
    // Its light comes from above, so its left and right look the same.
    let ball = thing(Shape::Sphere, [0.0; 3], [3.0; 3], [0.3, 0.9, 0.5, 0.4]);
    for realistic in [false, true] {
        let shot = picture(realistic, std::slice::from_ref(&ball));
        let mut uneven = 0;
        for y in 0..SIZE.1 {
            for x in 0..MIDDLE.0 {
                let other = pixel(&shot, SIZE.0 - 1 - x, y);
                uneven += u32::from(apart(pixel(&shot, x, y), other) > 24);
            }
        }
        assert!(uneven < 60, "{uneven} pixels differ from the other side");
    }
}

#[test]
#[ignore = "requires a GPU"]
fn layers_come_before_distance() {
    let pane = |z: f32, layer, color| {
        let mut pane = thing(Shape::Cube, [0.0, 0.0, z], [2.0, 2.0, 0.05], color);
        (pane.1.layer, pane.1.unlit) = (layer, true);
        pane
    };
    let shot = |layer| {
        let red = pane(-1.0, layer, [1.0, 0.0, 0.0, 0.7]);
        let blue = pane(1.0, 0, [0.0, 0.0, 1.0, 0.7]);
        pixel(&picture(false, &[red, blue]), MIDDLE.0, MIDDLE.1)
    };
    let [r, _, b] = shot(0);
    assert!(b > r, "the near one is on top: {r} {b}");
    let [r, _, b] = shot(1);
    assert!(r > b, "the higher layer is on top: {r} {b}");
}

#[test]
#[ignore = "requires a GPU"]
fn glass_blurs_bends_and_tints() {
    let bare = picture(true, &wall());
    let pane = |material| glass(Shape::Cube, [0.0; 3], [3.0, 2.0, 0.05], material);
    let left = (MIDDLE.0 - 4, MIDDLE.1);
    let at = |shot: &[u8], (x, y)| pixel(shot, x, y);

    let clear = picture(true, &with(wall(), [pane(Material::glass(0.0))]));
    let [r, _, b] = at(&clear, left);
    assert!(r > 150 && b < 90, "clear glass is clear: {r} {b}");

    let frosted = picture(true, &with(wall(), [pane(Material::glass(0.6))]));
    let [_, _, mixed] = at(&frosted, left);
    assert!(mixed > b + 40, "rough glass blurs: {mixed} {b}");

    let mut green = pane(Material::glass(0.0));
    green.1.color = [0.0, 1.0, 0.0, 1.0];
    let [r, ..] = at(&picture(true, &with(wall(), [green])), left);
    assert!(r < 90, "green glass lets no red through: {r}");

    // Near its edge a ball shows the other side, unless it doesn't bend light.
    let ball = |refraction| Material {
        thickness: 1.0,
        refraction,
        ..Material::glass(0.0)
    };
    let side = (MIDDLE.0 - 30, MIDDLE.1);
    for (refraction, swapped) in [(2.4, true), (1.0, false)] {
        let ball = glass(Shape::Sphere, [0.0; 3], [3.0; 3], ball(refraction));
        let [r, _, b] = at(&picture(true, &with(wall(), [ball])), side);
        assert_eq!(b > r, swapped, "refraction {refraction}: {r} {b}");
    }
    assert_eq!(at(&clear, (5, 5)), at(&bare, (5, 5)));
}

#[test]
#[ignore = "requires a GPU"]
fn glass_shows_glass_but_nothing_in_front() {
    let pane = |z: f32, color: [f32; 4]| {
        let clear = Material::glass(0.0);
        let mut pane = glass(Shape::Cube, [0.0, 0.0, z], [3.0, 2.0, 0.05], clear);
        pane.1.color = color;
        pane
    };
    let left = |things: Vec<Thing>| pixel(&picture(true, &things), MIDDLE.0 - 20, MIDDLE.1);
    // More than there are copies for: the nearest ones still show the rest.
    let clear = |i| pane(-1.0 + i as f32 * 0.25, [1.0; 4]);
    let five = with(wall(), (1..6).map(clear));
    let without = left(five.clone());
    let six = left(with(five, [pane(-1.0, [0.0, 1.0, 0.0, 1.0])]));
    assert!(
        without[0] > 150 && six[0] + 60 < without[0],
        "{without:?} {six:?}"
    );

    // A pole in front of a ball isn't seen a second time inside it.
    let bent = Material {
        thickness: 1.0,
        ..Material::glass(0.0)
    };
    let ball = glass(Shape::Sphere, [0.0; 3], [3.0; 3], bent);
    let mut pole = thing(
        Shape::Cube,
        [0.0, 0.0, 2.5],
        [0.2, 9.0, 0.2],
        [0.0, 1.0, 0.0, 1.0],
    );
    (pole.1.unlit, pole.1.shadows) = (true, false);
    let shot = picture(true, &with(wall(), [ball, pole]));
    let greens = |y| {
        (0..SIZE.0)
            .filter(|x| {
                let [r, g, b] = pixel(&shot, *x, y);
                g > r.max(b) + 60
            })
            .count()
    };
    let (beside, inside) = (greens(3), greens(MIDDLE.1));
    assert!(beside > 5 && inside <= beside + 2, "{beside} {inside}");
}

#[test]
#[ignore = "requires a GPU"]
fn glass_without_realistic_light_is_see_through() {
    let pane = glass(
        Shape::Cube,
        [0.0; 3],
        [3.0, 2.0, 0.05],
        Material::glass(0.0),
    );
    let shot = picture(false, &with(wall(), [pane]));
    let [r, _, b] = pixel(&shot, MIDDLE.0 - 20, MIDDLE.1);
    assert!(r > b + 80, "{r} {b}");
}

#[test]
#[ignore = "requires a GPU"]
fn a_see_through_box_shows_from_inside() {
    let around = thing(Shape::Cube, [0.0, 0.0, 6.0], [9.0; 3], [0.0, 1.0, 0.0, 0.5]);
    let [_, before, _] = pixel(&picture(false, &wall()), MIDDLE.0 - 20, MIDDLE.1);
    let shot = picture(false, &with(wall(), [around]));
    let [_, after, _] = pixel(&shot, MIDDLE.0 - 20, MIDDLE.1);
    assert!(after > before + 40, "{before} {after}");
}
