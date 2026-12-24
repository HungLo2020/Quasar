//! Agents that keep out of deep water.
#![cfg(feature = "water")]
use quasar_math::Vec3;
use quasar_nav::crowd::*;
use quasar_outdoors::{Water, WaterSurface};
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;

/// A floor at 0 that has a ditch 2 deep along Z in the middle, with a ford 0.5
/// deep at Z 10.
fn ditch() -> PhysicsWorld {
    let mut physics = PhysicsWorld::default();
    let mut floor = |size: [f32; 3], at: [f32; 3]| {
        let block = ColliderBuilder::cuboid(size[0], size[1], size[2]);
        physics.insert_collider(block.translation(Vector::from_array(at)), None);
    };
    // Its banks are shallow stairs.
    for i in 0..8 {
        let (x, top) = (4.0 + i as f32, -2.0 + 0.25 * (i + 1) as f32);
        for side in [-1.0, 1.0] {
            floor([0.5, 0.5, 20.0], [side * (x + 0.5), top - 0.5, 0.0]);
        }
    }
    for side in [-1.0, 1.0] {
        floor([4.0, 0.5, 20.0], [side * 16.0, -0.5, 0.0]);
    }
    floor([4.0, 0.5, 20.0], [0.0, -2.5, 0.0]);
    floor([12.0, 0.75, 1.0], [0.0, -1.25, 10.0]);
    physics
}

fn surface(water: &Water, y: f32) -> WaterSurface {
    WaterSurface::new(water, Vec3::new(0.0, y, 0.0), [0.0; 2], 0.0)
}

fn look(crowd: &mut Crowd<u32>, physics: &PhysicsWorld, waters: &[WaterSurface]) {
    crowd.set_waters((0..).zip(waters));
    crowd.look_3d(physics, &|_| Thing::Ground);
}

fn way(crowd: &Crowd<u32>, max_depth: f32, from: [f32; 3], to: [f32; 3]) -> (Vec<Vec3>, bool) {
    let can = Abilities {
        max_depth,
        ..Default::default()
    };
    crowd
        .find_path(&can, None, from, to, 0.0)
        .expect("a place to stand")
}

/// How far down a way leads, and how far along Z.
fn extent(points: &[Vec3]) -> (f32, f32) {
    let low = points.iter().map(|p| p.y).fold(0.0, f32::min);
    (low, points.iter().map(|p| p.z).fold(0.0, f32::max))
}

const HERE: [f32; 3] = [-16.0, 0.0, 0.0];
const THERE: [f32; 3] = [16.0, 0.0, 0.0];

#[test]
fn deep_water_is_gone_around() {
    let physics = ditch();
    let mut crowd = Crowd::default();
    look(&mut crowd, &physics, &[]);
    let (dry, reached) = way(&crowd, 1.0, HERE, THERE);
    assert!(reached && extent(&dry).1 < 1.0, "{dry:?}");

    // It takes the ford, but not without wet feet.
    let river = Water::river(vec![[0.0, 0.0, -30.0, 24.0], [0.0, 0.0, 30.0, 24.0]], 1.0);
    let river = surface(&river, 0.0);
    look(&mut crowd, &physics, std::slice::from_ref(&river));
    let (wet, reached) = way(&crowd, 1.0, HERE, THERE);
    assert!(reached && extent(&wet).1 > 8.0, "{wet:?}");
    assert!(!way(&crowd, 0.2, HERE, THERE).1);
    let (through, reached) = way(&crowd, 3.0, HERE, THERE);
    assert!(reached && extent(&through).1 < 1.0, "{through:?}");

    // One out in the water can't be reached from the shore.
    let (points, reached) = way(&crowd, 1.0, HERE, [0.0, -2.0, 0.0]);
    assert!(!reached);
    let end = points.last().unwrap();
    assert!(end.y >= -1.0 && end.x > -10.0, "{end}");

    // One in the water gets out.
    let (points, reached) = way(&crowd, 1.0, [0.0, -2.0, 0.0], THERE);
    assert!(reached && points[0].y < -1.9, "{points:?}");
}

#[test]
fn water_that_sinks_or_goes_opens_the_way() {
    let physics = ditch();
    let mut crowd = Crowd::default();
    let sea = Water::sea();
    let straight = |crowd: &Crowd<u32>| extent(&way(crowd, 1.0, HERE, THERE).0).1 < 1.0;
    look(&mut crowd, &physics, &[surface(&sea, 0.0)]);
    assert!(!straight(&crowd));
    look(&mut crowd, &physics, &[surface(&sea, -1.2)]);
    assert!(straight(&crowd));
    // It creeps up, little by little.
    for i in 0..=60 {
        let y = -1.2 + i as f32 * 0.02;
        look(&mut crowd, &physics, &[surface(&sea, y)]);
    }
    assert!(!straight(&crowd));
    look(&mut crowd, &physics, &[]);
    assert!(straight(&crowd));
    // A lake elsewhere, and one that ends above the ground.
    let far = Water {
        size: [4.0, 4.0],
        ..Water::sea()
    };
    let mut far = surface(&far, 0.0);
    far.place.z = 15.0;
    let thin = Water {
        depth: 0.5,
        ..Water::sea()
    };
    look(&mut crowd, &physics, &[far, surface(&thin, 0.0)]);
    assert!(straight(&crowd));
}
