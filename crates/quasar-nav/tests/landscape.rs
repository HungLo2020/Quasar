//! Agents that find their way across a landscape.
#![cfg(feature = "terrain")]
use quasar_jobs::JobPool;
use quasar_math::Vec3;
use quasar_nav::crowd::*;
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;
use quasar_terrain::*;
use std::sync::Arc;

type Way = (Vec<Vec3>, bool);

/// Where its middle is, so that a mix-up of places shows.
const AT: Vec3 = Vec3::new(100.0, 5.0, -40.0);

fn land(height: impl Fn(f32, f32) -> f32 + Send + Sync + 'static) -> Land {
    Land::new(
        Arc::new(height),
        Grounds::default(),
        LandSettings::default(),
    )
}

fn crowd(land: &Land, plants: Option<&Plants>, physics: &PhysicsWorld) -> Crowd<u32> {
    let mut crowd = Crowd::default();
    put(&mut crowd, land, plants, None);
    crowd.look_3d(physics, &|_| Thing::Ground);
    crowd
}

fn put(crowd: &mut Crowd<u32>, land: &Land, plants: Option<&Plants>, changed: Option<Areas>) {
    let land = Landscape {
        land: land.clone(),
        plants: plants.cloned(),
        at: AT,
        layers: [1, u32::MAX],
    };
    crowd.put_land(1, land, changed);
}

fn way(crowd: &Crowd<u32>, land: &Land, from: [f32; 2], to: [f32; 2]) -> Way {
    let on = |[x, z]: [f32; 2]| AT + Vec3::new(x, land.surface(x, z).0 + 0.9, z);
    crowd
        .find_path(&Abilities::default(), None, on(from), on(to), 0.0)
        .expect("a place to stand")
}

/// Points every 10 cm along a way, in the land's space.
fn along((points, _): &Way) -> Vec<Vec3> {
    let pairs = points.windows(2).flat_map(|p| {
        let steps = (p[0].distance(p[1]) * 10.0).ceil().max(1.0) as u32;
        (0..=steps).map(move |i| p[0].lerp(p[1], i as f32 / steps as f32) - AT)
    });
    pairs.collect()
}

#[test]
fn goes_around_steep_slopes_and_holes() {
    // A ridge that is too steep, but for a pass far off to the side.
    let ridge = |x: f32, z: f32| {
        let high = if (z - 30.0).abs() < 4.0 { 1.0 } else { 12.0 };
        high * (1.0 - x.abs() / 6.0).max(0.0)
    };
    let mut land = land(ridge);
    let physics = PhysicsWorld::default();
    let mut crowd = crowd(&land, None, &physics);
    let found = way(&crowd, &land, [-15.0, 0.0], [15.0, 0.0]);
    assert!(found.1, "{found:?}");
    let over = along(&found);
    let over = over.iter().filter(|p| p.x.abs() < 5.0);
    assert!(over.clone().count() > 50);
    over.for_each(|p| assert!((p.z - 30.0).abs() < 5.0, "{p}"));

    // A hole all across the pass closes it.
    let brush = Brush {
        at: [0.0, 30.0],
        radius: 6.0,
        soft: 0.0,
    };
    let area = land.apply(&brush, &Stroke::Cut).unwrap();
    let point = |(i, j): (i32, i32)| [i as f32 + AT.x, j as f32 + AT.z];
    let changed = vec![[point(area.from), point(area.to)]];
    put(&mut crowd, &land, None, Some(changed));
    crowd.look_3d(&physics, &|_| Thing::Ground);
    let found = way(&crowd, &land, [-15.0, 0.0], [15.0, 0.0]);
    assert!(!found.1, "{found:?}");

    // Without the land there is nowhere to stand.
    crowd.remove_land(1);
    crowd.look_3d(&physics, &|_| Thing::Ground);
    let from = AT + Vec3::Y;
    let found = crowd.find_path(&Abilities::default(), None, from, from + Vec3::X, 0.0);
    assert_eq!(found, None);
}

#[test]
fn goes_around_trunks_until_they_are_felled() {
    let kinds = r#"{"format": 1, "plants": [{"name": "tree", "density": 0, "trunk": [0.5, 6]}]}"#;
    let mut plants = Plants::new(Arc::new(PlantKinds::from_json(kinds).unwrap()), 1);
    let land = land(|x, _| x * 0.2);
    // A fence of trees, half a metre apart.
    let row: Vec<_> = (-6..=6)
        .map(|i| plants.add(0, [0.0, i as f32 * 1.5], 0.0, 1.0).unwrap())
        .collect();
    let physics = PhysicsWorld::default();
    let mut crowd = crowd(&land, Some(&plants), &physics);
    let found = way(&crowd, &land, [-8.0, 0.0], [8.0, 0.0]);
    assert!(found.1);
    for p in along(&found) {
        let near = (-6..=6).map(|i| Vec3::new(p.x, 0.0, p.z - i as f32 * 1.5).length());
        assert!(near.fold(f32::MAX, f32::min) > 0.8, "{p}");
    }
    assert!(along(&found).iter().any(|p| p.z.abs() > 9.0));

    plants.remove(row[6]);
    plants.remove(row[7]);
    let changed = vec![[[AT.x - 1.0, AT.z - 1.0], [AT.x + 1.0, AT.z + 2.5]]];
    put(&mut crowd, &land, Some(&plants), Some(changed));
    crowd.look_3d(&physics, &|_| Thing::Ground);
    let found = way(&crowd, &land, [-8.0, 0.0], [8.0, 0.0]);
    assert!(found.1 && along(&found).iter().all(|p| p.z.abs() < 3.0));
}

#[test]
fn houses_and_bridges_stand_on_it() {
    // A ditch with walls that are too steep, and a bridge over it.
    let ditch = |x: f32, _: f32| if x.abs() < 3.0 { -6.0 } else { 0.0 };
    let land = land(ditch);
    let mut physics = PhysicsWorld::default();
    let mut block = |at: [f32; 3], half: [f32; 3]| {
        let built = ColliderBuilder::cuboid(half[0], half[1], half[2]);
        let at = AT + Vec3::from_array(at);
        physics.insert_collider(built.translation(at), None);
    };
    block([0.0, 0.0, 12.0], [5.0, 0.1, 1.5]);
    // And a house in the way to it.
    block([-8.0, 1.5, 6.0], [2.0, 1.5, 2.0]);
    let crowd = crowd(&land, None, &physics);
    let found = way(&crowd, &land, [-12.0, 0.0], [12.0, 0.0]);
    assert!(found.1, "{found:?}");
    for p in along(&found) {
        assert!(p.x.abs() > 2.9 || (p.z - 12.0).abs() < 1.51, "{p}");
        let house = (p.x + 8.0).abs().max((p.z - 6.0).abs());
        assert!(house > 2.2, "{p}");
    }
}

#[test]
fn goes_on_when_the_way_is_longer_than_one_search() {
    let land = land(|x, z| (x * 0.1).sin() + (z * 0.07).cos());
    let physics = PhysicsWorld::default();
    let mut crowd = crowd(&land, None, &physics);
    let on = |x: f32, z: f32| AT + Vec3::new(x, land.surface(x, z).0, z);
    let jobs = JobPool::manual();
    let settings = CrowdSettings {
        search_limit: 300,
        ..Default::default()
    };
    let mut agent = Agent {
        id: 7,
        at: on(0.0, 0.0),
        goal: Some(on(120.0, 50.0)),
        can: Abilities {
            speed: 10.0,
            ..Default::default()
        },
        falls: None,
    };
    let dt = 1.0 / 20.0;
    let mut ticks = 0;
    loop {
        if crowd.is_due(&settings) {
            crowd.look_3d(&physics, &|_| Thing::Ground);
        }
        let told = crowd.update(&[agent], &settings, &jobs, dt).remove(0);
        if told.status == Status::Arrived {
            break;
        }
        let looks = ticks == 0 && told.status == Status::Searching;
        assert!(looks || told.status == Status::Moving, "at {}", agent.at);
        agent.at = crowd.place_after(&agent, told.velocity, dt);
        ticks += 1;
        assert!(ticks < 300, "at {}", agent.at);
    }
    assert!(agent.at.distance(agent.goal.unwrap()) < 1.0);
}
