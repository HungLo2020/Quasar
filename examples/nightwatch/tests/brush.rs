use nightwatch::brush::*;
use quasar_math::{Quat, Vec3};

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

/// Three rooms: A (x 0..10), B (x 10..20) east of it, C north of B
/// (z 10..20). Doors: A-B at x 10, z 4..6; B-C at z 10, x 16..18. Doors are
/// 3 high in 4-high rooms.
fn rooms() -> MapFile {
    let t = 0.25;
    let mut brushes = vec![
        // Floor and ceiling.
        wall([0.0, -1.0, 0.0], [20.0, 0.0, 20.0]),
        wall([0.0, 4.0, 0.0], [20.0, 5.0, 20.0]),
        // Outer walls.
        wall([-t, 0.0, 0.0], [t, 4.0, 10.0]),
        wall([0.0, 0.0, -t], [20.0, 4.0, t]),
        wall([0.0, 0.0, 10.0 - t], [10.0, 4.0, 10.0 + t]),
        wall([20.0 - t, 0.0, 0.0], [20.0 + t, 4.0, 20.0]),
        wall([10.0 - t, 0.0, 10.0], [10.0 + t, 4.0, 20.0]),
        wall([10.0, 0.0, 20.0 - t], [20.0, 4.0, 20.0 + t]),
        // A-B wall with a door at z 4..6, lintel above 3.
        wall([10.0 - t, 0.0, 0.0], [10.0 + t, 4.0, 4.0]),
        wall([10.0 - t, 0.0, 6.0], [10.0 + t, 4.0, 10.0]),
        wall([10.0 - t, 3.0, 4.0], [10.0 + t, 4.0, 6.0]),
        // B-C wall with a door at x 16..18.
        wall([10.0, 0.0, 10.0 - t], [16.0, 4.0, 10.0 + t]),
        wall([18.0, 0.0, 10.0 - t], [20.0, 4.0, 10.0 + t]),
        wall([16.0, 3.0, 10.0 - t], [18.0, 4.0, 10.0 + t]),
    ];
    // A pool of water in C.
    brushes.push(Brush::cuboid(
        Vec3::new(12.0, 0.0, 14.0),
        Vec3::new(14.0, 0.5, 16.0),
        contents::WATER,
    ));
    MapFile {
        format: 1,
        name: "rooms".into(),
        brushes,
        cells: vec![
            cell("a", [0.0, 0.0, 0.0], [10.0, 4.0, 10.0]),
            cell("b", [10.0, 0.0, 0.0], [20.0, 4.0, 10.0]),
            cell("c", [10.0, 0.0, 10.0], [20.0, 4.0, 20.0]),
        ],
        portals: vec![
            Portal {
                cells: ["a".into(), "b".into()],
                points: vec![
                    Vec3::new(10.0, 0.0, 4.0),
                    Vec3::new(10.0, 3.0, 4.0),
                    Vec3::new(10.0, 3.0, 6.0),
                    Vec3::new(10.0, 0.0, 6.0),
                ],
            },
            Portal {
                cells: ["b".into(), "c".into()],
                points: vec![
                    Vec3::new(16.0, 0.0, 10.0),
                    Vec3::new(18.0, 0.0, 10.0),
                    Vec3::new(18.0, 3.0, 10.0),
                    Vec3::new(16.0, 3.0, 10.0),
                ],
            },
        ],
        props: vec![
            StaticProp {
                model: "crate".into(),
                position: Vec3::new(15.0, 0.0, 2.0),
                rotation: Quat::IDENTITY,
                scale: 1.0,
                bounds: Aabb::new(Vec3::new(-0.5, 0.0, -0.5), Vec3::new(0.5, 1.0, 0.5)),
                solid: true,
            },
            StaticProp {
                model: "plant".into(),
                position: Vec3::new(15.0, 0.0, 15.0),
                rotation: Quat::from_rotation_y(0.7),
                scale: 2.0,
                bounds: Aabb::new(Vec3::new(-0.2, 0.0, -0.2), Vec3::new(0.2, 1.0, 0.2)),
                solid: false,
            },
        ],
    }
}

fn map() -> BrushMap {
    BrushMap::build(rooms()).unwrap()
}

const EYE: f32 = 1.6;

#[test]
fn rays_stop_at_walls_with_the_surface_epsilon() {
    let m = map();
    let t = m.ray(
        Vec3::new(5.0, EYE, 5.0),
        Vec3::new(5.0, EYE, -5.0),
        contents::MASK_SHOT,
    );
    assert!(t.hit());
    // Enters the wall face z = 0.25 at (4.75 - 0.125) / 10.
    assert!((t.fraction - 0.4625).abs() < 1e-5, "{}", t.fraction);
    assert_eq!(t.plane.unwrap().normal, Vec3::Z);
    assert_eq!(t.contents, contents::SOLID);
    assert_eq!(t.solid, Some(3));
    assert!((t.end.z - 0.375).abs() < 1e-4);
}

#[test]
fn doors_let_rays_and_small_boxes_through() {
    let m = map();
    let through = m.ray(
        Vec3::new(5.0, EYE, 5.0),
        Vec3::new(15.0, EYE, 5.0),
        contents::MASK_SHOT,
    );
    assert!(!through.hit());
    assert_eq!(through.end, Vec3::new(15.0, EYE, 5.0));
    let player = Vec3::new(0.4, 0.9, 0.4);
    let walk = m.trace(
        Vec3::new(5.0, 1.0, 5.0),
        Vec3::new(13.0, 1.0, 5.0),
        player,
        contents::MASK_PLAYER,
    );
    assert!(!walk.hit());
    // Too wide for the door: stops on the frame.
    let wide = m.trace(
        Vec3::new(5.0, 1.0, 5.0),
        Vec3::new(13.0, 1.0, 5.0),
        Vec3::new(1.2, 0.9, 1.2),
        contents::MASK_PLAYER,
    );
    assert!(wide.hit());
    assert_eq!(wide.plane.unwrap().normal, Vec3::NEG_X);
    assert!(wide.end.x + 1.2 < 9.75 && wide.end.x + 1.2 > 9.6);
    // Too tall: the lintel at 3 stops a 3.4-high box.
    let tall = m.trace(
        Vec3::new(5.0, 1.75, 5.0),
        Vec3::new(13.0, 1.75, 5.0),
        Vec3::new(0.4, 1.7, 0.4),
        contents::MASK_PLAYER,
    );
    assert!(tall.hit());
}

#[test]
fn start_and_all_solid_and_masks() {
    let m = map();
    let inside = m.ray(
        Vec3::new(10.0, 1.0, 1.0),
        Vec3::new(10.1, 1.0, 1.0),
        contents::MASK_SHOT,
    );
    assert!(inside.start_solid && inside.all_solid);
    assert_eq!(inside.fraction, 0.0);
    let leaving = m.ray(
        Vec3::new(10.0, 1.0, 1.0),
        Vec3::new(5.0, 1.0, 1.0),
        contents::MASK_SHOT,
    );
    assert!(leaving.start_solid && !leaving.all_solid);
    assert_eq!(
        m.point_contents(Vec3::new(13.0, 0.25, 15.0)),
        contents::WATER
    );
    assert_eq!(m.point_contents(Vec3::new(13.0, 1.0, 15.0)), 0);
    // Water does not stop bullets or players.
    let swim = m.ray(
        Vec3::new(11.0, 0.25, 15.0),
        Vec3::new(19.0, 0.25, 15.0),
        contents::MASK_SHOT,
    );
    assert!(!swim.hit());
    let wet = m.ray(
        Vec3::new(11.0, 0.25, 15.0),
        Vec3::new(19.0, 0.25, 15.0),
        contents::WATER,
    );
    assert_eq!(wet.contents, contents::WATER);
}

#[test]
fn solid_props_block_and_falling_boxes_land_on_the_floor() {
    let m = map();
    let shot = m.ray(
        Vec3::new(12.0, 0.5, 2.0),
        Vec3::new(18.0, 0.5, 2.0),
        contents::MASK_SHOT,
    );
    assert_eq!(shot.contents, contents::PROP);
    let fall = m.trace(
        Vec3::new(5.0, 2.0, 5.0),
        Vec3::new(5.0, -3.0, 5.0),
        Vec3::new(0.4, 0.9, 0.4),
        contents::MASK_PLAYER,
    );
    assert_eq!(fall.plane.unwrap().normal, Vec3::Y);
    assert!((fall.end.y - 0.9).abs() < 0.2, "{}", fall.end.y);
}

#[test]
fn portals_decide_visibility() {
    let m = map();
    let (a, b, c) = (0, 1, 2);
    assert_eq!(m.cell_at(Vec3::new(2.0, EYE, 5.0)), Some(a));
    assert_eq!(m.cell_at(Vec3::new(15.0, EYE, 15.0)), Some(c));
    assert_eq!(m.cell_at(Vec3::new(30.0, EYE, 5.0)), None);
    // Deep in A, C's door is out of line of sight through A's door.
    assert_eq!(m.visible_cells(Vec3::new(2.0, EYE, 5.0), None), vec![a, b]);
    // Standing in the doorway, the view widens enough to reach C.
    assert_eq!(
        m.visible_cells(Vec3::new(9.9, EYE, 5.5), None),
        vec![a, b, c]
    );
    // From B, both neighbors.
    assert_eq!(
        m.visible_cells(Vec3::new(17.0, EYE, 5.0), None),
        vec![a, b, c]
    );
    // Looking away from the door, B is culled by the view frustum.
    let eye = Vec3::new(8.0, EYE, 5.0);
    let away = frustum(eye, Vec3::NEG_X, Vec3::Y, 1.2, 16.0 / 9.0);
    assert_eq!(m.visible_cells(eye, Some(&away)), vec![a]);
    let toward = frustum(eye, Vec3::X, Vec3::Y, 1.2, 16.0 / 9.0);
    assert_eq!(m.visible_cells(eye, Some(&toward)), vec![a, b]);
    // Props follow their cells.
    assert_eq!(m.visible_props(Vec3::new(2.0, EYE, 5.0), None), vec![0]);
    assert_eq!(
        m.visible_props(Vec3::new(17.0, EYE, 15.0), None),
        vec![0, 1]
    );
}

#[test]
fn maps_round_trip_and_validate() {
    let m = map();
    let text = m.to_json();
    let back = BrushMap::from_json(&text).unwrap();
    assert_eq!(back.file(), m.file());
    assert_eq!(back.name(), "rooms");

    let mut bad = rooms();
    bad.portals[0].cells[1] = "nowhere".into();
    assert!(matches!(
        BrushMap::build(bad),
        Err(MapError::UnknownCell { .. })
    ));
    let mut bad = rooms();
    bad.portals[1].points[2].z += 1.0;
    assert!(matches!(
        BrushMap::build(bad),
        Err(MapError::BadPortal { .. })
    ));
    let mut bad = rooms();
    bad.brushes.push(Brush {
        shape: Shape::Planes(vec![Plane::new(Vec3::X, 1.0)]),
        contents: contents::SOLID,
    });
    assert!(matches!(
        BrushMap::build(bad),
        Err(MapError::EmptySolid { .. })
    ));
    let mut bad = rooms();
    bad.format = 2;
    assert!(matches!(BrushMap::build(bad), Err(MapError::Format(2))));
}

#[test]
fn slanted_brushes_and_prop_regions() {
    // A ramp: a wedge rising from x 0 to x 4 (height 2).
    let n = Vec3::new(-2.0, 4.0, 0.0).normalize();
    let ramp = Brush {
        shape: Shape::Planes(vec![
            Plane::new(Vec3::NEG_Y, 0.0),
            Plane::new(Vec3::X, 4.0),
            Plane::new(Vec3::NEG_Z, 0.0),
            Plane::new(Vec3::Z, 4.0),
            Plane::through(Vec3::ZERO, n),
        ]),
        contents: contents::SOLID,
    };
    let mut file = rooms();
    file.brushes = vec![ramp];
    file.cells.clear();
    file.portals.clear();
    let m = BrushMap::build(file).unwrap();
    let down = m.ray(
        Vec3::new(2.0, 5.0, 2.0),
        Vec3::new(2.0, -1.0, 2.0),
        contents::MASK_SHOT,
    );
    assert!((down.end.y - 1.0).abs() < 0.2, "{}", down.end.y);
    assert!((down.plane.unwrap().normal - n).length() < 1e-5);
    let regions = m.prop_regions(8.0);
    assert_eq!(regions.len(), 2);
    assert_eq!(regions[&quasar_world::Cell::new(1, 0, 0)], vec![0]);
    assert_eq!(regions[&quasar_world::Cell::new(1, 0, 1)], vec![1]);
}
