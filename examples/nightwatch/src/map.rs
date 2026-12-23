//! The compound: Nightwatch's courtyard as a brush map with cells and
//! portals (the Black Ops-shaped map fixture for [`brush`](crate::brush)).
//!
//! The courtyard (x and z within 15.5) is walled. A two-room bunker lies
//! north of it and a shed east of it; doors are portals. The courtyard's
//! boxed props (other than its floor and perimeter, which are brushes here)
//! are static props. `assets/maps/compound.json` is this map
//! written out; a test keeps the two equal.

use crate::brush::{Aabb, Brush, Cell, MapFile, Portal, Shape, StaticProp, contents};
use crate::props::{Prop, courtyard};
use quasar_math::{Quat, Vec3};
use quasar_physics::dim3::Shape3;

const T: f32 = 0.25;
const H: f32 = 6.0;
const DOOR: f32 = 3.0;

fn wall(min: [f32; 3], max: [f32; 3]) -> Brush {
    Brush::cuboid(Vec3::from(min), Vec3::from(max), contents::SOLID)
}

fn cell(name: &str, min: [f32; 3], max: [f32; 3]) -> Cell {
    Cell {
        name: name.into(),
        shape: Shape::Box {
            min: Vec3::from(min),
            max: Vec3::from(max),
        },
    }
}

/// A wall along x at `z` from `x0` to `x1` with a door from `d0` to `d1`.
fn wall_x(z: f32, x0: f32, x1: f32, door: Option<(f32, f32)>) -> Vec<Brush> {
    match door {
        None => vec![wall([x0, 0.0, z - T], [x1, H, z + T])],
        Some((d0, d1)) => vec![
            wall([x0, 0.0, z - T], [d0, H, z + T]),
            wall([d1, 0.0, z - T], [x1, H, z + T]),
            wall([d0, DOOR, z - T], [d1, H, z + T]),
        ],
    }
}

/// A wall along z at `x` from `z0` to `z1` with a door from `d0` to `d1`.
fn wall_z(x: f32, z0: f32, z1: f32, door: Option<(f32, f32)>) -> Vec<Brush> {
    match door {
        None => vec![wall([x - T, 0.0, z0], [x + T, H, z1])],
        Some((d0, d1)) => vec![
            wall([x - T, 0.0, z0], [x + T, H, d0]),
            wall([x - T, 0.0, d1], [x + T, H, z1]),
            wall([x - T, DOOR, d0], [x + T, H, d1]),
        ],
    }
}

fn door_x(z: f32, d0: f32, d1: f32) -> Vec<Vec3> {
    vec![
        Vec3::new(d0, 0.0, z),
        Vec3::new(d1, 0.0, z),
        Vec3::new(d1, DOOR, z),
        Vec3::new(d0, DOOR, z),
    ]
}

fn door_z(x: f32, d0: f32, d1: f32) -> Vec<Vec3> {
    vec![
        Vec3::new(x, 0.0, d0),
        Vec3::new(x, 0.0, d1),
        Vec3::new(x, DOOR, d1),
        Vec3::new(x, DOOR, d0),
    ]
}

fn static_prop(prop: &Prop) -> Option<StaticProp> {
    let Some(Shape3::Cuboid { half }) = prop.collider else {
        return None;
    };
    // The floor and the perimeter (walls, rails, posts, the gate) are
    // brushes in the map.
    let perimeter = ["floor", "wall", "rail", "post", "gate"];
    if perimeter.iter().any(|p| prop.name.contains(p)) {
        return None;
    }
    let [x, y, z, w] = prop.pose.rotation;
    Some(StaticProp {
        model: prop.name.clone(),
        position: Vec3::from(prop.pose.translation),
        rotation: Quat::from_xyzw(x, y, z, w),
        scale: 1.0,
        bounds: Aabb::new(-Vec3::from(half), Vec3::from(half)),
        solid: true,
    })
}

/// The compound map.
pub fn compound() -> MapFile {
    let c = 15.5;
    let mut brushes = vec![
        // One floor slab under everything.
        wall([-c, -1.0, -39.0], [25.0, 0.0, c]),
    ];
    // Courtyard walls: doors north (bunker) and east (shed).
    brushes.extend(wall_x(c, -c, c, None));
    brushes.extend(wall_z(-c, -c, c, None));
    brushes.extend(wall_x(-c, -c, c, Some((-1.5, 1.5))));
    brushes.extend(wall_z(c, -c, c, Some((-1.5, 1.5))));
    // Bunker: hall (z -27..-15.5) and store (z -39..-27), roofed.
    brushes.extend(wall_z(-6.0, -39.0, -c, None));
    brushes.extend(wall_z(6.0, -39.0, -c, None));
    brushes.extend(wall_x(-27.0, -6.0, 6.0, Some((2.0, 4.0))));
    brushes.extend(wall_x(-39.0, -6.0, 6.0, None));
    brushes.push(wall([-6.0, H, -39.0], [6.0, H + 1.0, -c]));
    // Shed (x 15.5..25, z -5..5), roofed.
    brushes.extend(wall_x(-5.0, c, 25.0, None));
    brushes.extend(wall_x(5.0, c, 25.0, None));
    brushes.extend(wall_z(25.0, -5.0, 5.0, None));
    brushes.push(wall([c, H, -5.0], [25.0, H + 1.0, 5.0]));
    // A drainage channel of water in the courtyard.
    brushes.push(Brush::cuboid(
        Vec3::new(-14.0, 0.0, 12.0),
        Vec3::new(14.0, 0.3, 13.0),
        contents::WATER,
    ));
    MapFile {
        format: 1,
        name: "compound".into(),
        brushes,
        cells: vec![
            cell("courtyard", [-c, 0.0, -c], [c, 12.0, c]),
            cell("bunker_hall", [-6.0, 0.0, -27.0], [6.0, H, -c]),
            cell("bunker_store", [-6.0, 0.0, -39.0], [6.0, H, -27.0]),
            cell("shed", [c, 0.0, -5.0], [25.0, H, 5.0]),
        ],
        portals: vec![
            Portal {
                cells: ["courtyard".into(), "bunker_hall".into()],
                points: door_x(-c, -1.5, 1.5),
            },
            Portal {
                cells: ["bunker_hall".into(), "bunker_store".into()],
                points: door_x(-27.0, 2.0, 4.0),
            },
            Portal {
                cells: ["courtyard".into(), "shed".into()],
                points: door_z(c, -1.5, 1.5),
            },
        ],
        props: courtyard().iter().filter_map(static_prop).collect(),
    }
}
