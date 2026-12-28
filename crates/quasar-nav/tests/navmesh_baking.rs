//! Navigation meshes made from what a crowd sees.
#![cfg(all(feature = "crowd3d", feature = "navmesh"))]
use quasar_jobs::JobPool;
use quasar_math::Vec3;
use quasar_nav::SearchOptions;
use quasar_nav::crowd::{Abilities, Agent, Crowd, CrowdSettings, Thing};
use quasar_nav::navmesh_support::NavMesh;
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;

struct Level(PhysicsWorld);

impl Level {
    fn new(half: f32) -> Self {
        let mut level = Self(PhysicsWorld::default());
        level.block([0.0, -0.5, 0.0], [half, 0.5, half], 0.0);
        level
    }

    fn block(&mut self, at: [f32; 3], half: [f32; 3], turn: f32) {
        let shape = ColliderBuilder::cuboid(half[0], half[1], half[2])
            .translation(Vector::from_array(at))
            .rotation(Vector::Y * turn);
        self.0.insert_collider(shape, None);
    }

    fn crowd(&self) -> Crowd<u32> {
        let mut crowd = Crowd::default();
        crowd.look_3d(&self.0, &|_| Thing::Ground);
        let agent = Agent {
            id: 1,
            at: Vec3::ZERO,
            goal: None,
            can: Abilities::default(),
            falls: None,
        };
        crowd.update(&[agent], &CrowdSettings::default(), &JobPool::manual(), 0.1);
        crowd
    }
}

const BOX: [[f32; 3]; 2] = [[-100.0, -1.0, -100.0], [100.0, 10.0, 100.0]];

fn mesh(level: &Level, can: &Abilities) -> NavMesh {
    level.crowd().mesh(can, Some(1), BOX[0], BOX[1]).unwrap()
}

fn area(mesh: &NavMesh) -> f32 {
    let corner = |i: u32| Vec3::from(mesh.vertices()[i as usize]);
    let areas = mesh.triangles().iter().map(|t| {
        let [a, b, c] = t.map(corner);
        (b - a).cross(c - a).length() / 2.0
    });
    areas.sum()
}

fn length(path: &[Vec3]) -> f32 {
    path.windows(2).map(|p| p[0].distance(p[1])).sum()
}

fn path(mesh: &NavMesh, from: Vec3, to: Vec3) -> Option<Vec<Vec3>> {
    let [from, to] = [from, to].map(|at| mesh.nearest(at.to_array(), 0.5));
    let path = mesh.find_path(from?, to?, SearchOptions::default())?;
    Some(path.into_iter().map(Vec3::from).collect())
}

/// Stairs up to a floor, a table nobody gets on, and a wall with a gap.
fn house() -> Level {
    let mut level = Level::new(10.0);
    for i in 0..10 {
        let up = 0.1 * (i + 1) as f32;
        level.block([-6.0 + i as f32 * 0.4, up, -6.0], [0.2, up, 1.0], 0.0);
    }
    level.block([0.8, 1.9, -6.0], [3.0, 0.1, 2.0], 0.0);
    level.block([5.0, 0.5, 5.0], [1.0, 0.5, 1.0], 0.4);
    level.block([-5.6, 1.5, 2.0], [4.4, 1.5, 0.2], 0.0);
    level.block([5.4, 1.5, 2.0], [4.6, 1.5, 0.2], 0.0);
    level
}

#[test]
fn it_goes_up_stairs_and_through_gaps_that_are_wide_enough() {
    let level = house();
    let can = Abilities::default();
    let made = mesh(&level, &can);
    let (below, above) = (Vec3::new(1.0, 0.0, -6.0), Vec3::new(1.0, 2.0, -6.0));
    let up = path(&made, below, above).unwrap();
    // To the stairs, up, and back on the floor above.
    assert!(up.iter().any(|p| p.x < -5.5), "{up:?}");
    let table = Vec3::new(5.0, 1.0, 5.0);
    assert!(made.nearest(table.to_array(), 0.1).is_some());
    assert!(path(&made, below, table).is_none());

    // The gap is 2 metres wide.
    let beyond = Vec3::new(-8.0, 0.0, 8.0);
    assert!(path(&made, below, beyond).is_some());
    let ogre = Abilities {
        radius: 1.1,
        height: 3.0,
        ..can
    };
    assert!(path(&mesh(&level, &ogre), below, beyond).is_none());
    let baby = Abilities {
        step_height: 0.1,
        ..can
    };
    assert!(path(&mesh(&level, &baby), below, above).is_none());
}

#[test]
fn it_keeps_away_from_walls_and_has_no_more_triangles_than_it_needs() {
    let open = mesh(&Level::new(10.0), &Abilities::default());
    assert!((area(&open) - 400.0).abs() < 9.0, "{}", area(&open));
    assert!(open.triangles().len() < 140, "{}", open.triangles().len());
    let mut level = Level::new(10.0);
    level.block([0.0, 1.0, 0.0], [2.0, 1.0, 2.0], 0.5);
    let made = mesh(&level, &Abilities::default());
    // A square with rounded corners is missing, and its top is there.
    let missing = 4.8 * 4.8 - 0.14;
    let expected = area(&open) - missing + 16.0;
    assert!(
        (area(&made) - expected).abs() < 2.5,
        "{} {expected}",
        area(&made)
    );
    for corner in made.vertices().iter().filter(|v| v[1] < 0.5) {
        let at = quasar_math::Quat::from_rotation_y(-0.5) * Vec3::from(*corner);
        let off = Vec3::new(at.x.abs() - 2.0, 0.0, at.z.abs() - 2.0).max(Vec3::ZERO);
        assert!(off.length() > 0.4 - 0.12, "{corner:?} {off:?}");
    }
}

#[test]
fn paths_on_it_are_like_those_of_agents() {
    let mut level = Level::new(40.0);
    let mut seed = 11u64;
    let mut next = |from: f32, to: f32| {
        let next = seed.wrapping_mul(6_364_136_223_846_793_005);
        seed = next.wrapping_add(1_442_695_040_888_963_407);
        from + (seed >> 40) as f32 / (1u64 << 24) as f32 * (to - from)
    };
    for _ in 0..90 {
        let at = [next(-38.0, 38.0), 1.0, next(-38.0, 38.0)];
        level.block(at, [next(0.2, 5.0), 1.0, next(0.2, 2.0)], next(0.0, 3.0));
    }
    let crowd = level.crowd();
    let can = Abilities::default();
    let made = mesh(&level, &can);
    let (mut compared, mut longer) = (0, 0.0);
    for _ in 0..200 {
        let (from, to) = (
            Vec3::new(next(-39.0, 39.0), 0.0, next(-39.0, 39.0)),
            Vec3::new(next(-39.0, 39.0), 0.0, next(-39.0, 39.0)),
        );
        let Some((way, true)) = crowd.find_path(&can, Some(1), from, to, 0.0) else {
            continue;
        };
        let on_mesh = path(&made, way[0], way[way.len() - 1]).unwrap();
        let by = length(&on_mesh) / length(&way).max(1.0);
        compared += 1;
        longer += by;
        assert!((0.9..1.35).contains(&by), "{from} {to}: {by}");
    }
    assert!(compared > 150);
    assert!(longer / (compared as f32) < 1.02);
}

#[test]
fn it_is_the_same_every_time_and_comes_back_from_a_file() {
    let level = house();
    let made = mesh(&level, &Abilities::default());
    let again = mesh(&level, &Abilities::default());
    assert_eq!(made.vertices(), again.vertices());
    assert_eq!(made.triangles(), again.triangles());
    let file = serde_json::to_string(&made).unwrap();
    let read: NavMesh = serde_json::from_str(&file).unwrap();
    assert_eq!(made.vertices(), read.vertices());
    assert_eq!(made.triangles(), read.triangles());
    let wrong = r#"{"vertices": [[0, 0, 0]], "triangles": [[0, 1, 2]]}"#;
    assert!(serde_json::from_str::<NavMesh>(wrong).is_err());
}

#[test]
fn only_what_is_in_the_box_is_in_the_mesh() {
    let level = house();
    let crowd = level.crowd();
    let can = Abilities::default();
    let part = crowd.mesh(&can, None, [0.0, 1.0, -9.0], [4.0, 3.0, 0.0]);
    let part = part.unwrap();
    for [x, y, z] in part.vertices() {
        assert!((-0.2..4.4).contains(x) && *y > 1.0 && (-9.2..0.2).contains(z));
    }
    let whole = crowd.mesh(&can, None, BOX[0], BOX[1]).unwrap();
    let all = crowd.mesh(&can, None, Vec3::NEG_INFINITY, Vec3::INFINITY);
    let all = all.unwrap();
    assert_eq!(all.triangles(), whole.triangles());
    let nothing = crowd.mesh(&can, None, [50.0; 3], [60.0; 3]).unwrap();
    assert!(nothing.triangles().is_empty() && nothing.nearest([0.0; 3], 9.0).is_none());
    assert!(
        Crowd::<u32>::default()
            .mesh(&can, None, BOX[0], BOX[1])
            .is_none()
    );
}
