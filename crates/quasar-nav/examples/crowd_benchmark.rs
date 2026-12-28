//! How long agents take to find long ways, and how long those are.
//!
//! ```sh
//! cargo run --release -p quasar-nav --features crowd3d,navmesh --example crowd_benchmark
//! ```
use quasar_jobs::JobPool;
use quasar_math::Vec3;
use quasar_nav::SearchOptions;
use quasar_nav::crowd::{Abilities, Agent, Crowd, CrowdSettings, Link, Thing};
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;
use std::time::Instant;

fn block(world: &mut PhysicsWorld, at: [f32; 3], half: [f32; 3]) {
    let shape = ColliderBuilder::cuboid(half[0], half[1], half[2]);
    let _ = world.insert_collider(shape.translation(Vector::from_array(at)), None);
}

/// Level ground of `size` by `size`.
fn ground(size: f32) -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    block(&mut world, [0.0, -0.5, 0.0], [size / 2.0, 0.5, size / 2.0]);
    world
}

/// A house for every 60 square metres.
fn town(size: f32) -> PhysicsWorld {
    let mut world = ground(size);
    let mut seed = 7u64;
    let mut next = || {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 40) as f32 / (1u64 << 24) as f32
    };
    for _ in 0..(size * size / 60.0) as usize {
        let at = [(next() - 0.5) * size, 1.5, (next() - 0.5) * size];
        let half = [0.3 + next() * 3.0, 1.5, 0.3 + next() * 3.0];
        block(&mut world, at, half);
    }
    world
}

/// Walls from side to side, each with a gap at one end.
fn walls(size: f32, apart: f32) -> PhysicsWorld {
    let mut world = ground(size);
    for i in 1..(size / apart) as i32 {
        let side = if i % 2 == 0 { 2.0 } else { -2.0 };
        let z = i as f32 * apart - size / 2.0;
        block(&mut world, [side, 1.5, z], [size / 2.0 - 1.0, 1.5, 0.2]);
    }
    world
}

/// A closed room in the far corner.
fn room(size: f32) -> PhysicsWorld {
    let mut world = town(size);
    let at = size / 2.0 - 2.0;
    for (dx, dz) in [(-1.5, 0.0), (1.5, 0.0), (0.0, -1.5), (0.0, 1.5)] {
        let half = if dx == 0.0 {
            [1.7, 1.5, 0.2]
        } else {
            [0.2, 1.5, 1.7]
        };
        block(&mut world, [at + dx, 1.5, at + dz], half);
    }
    world
}

/// How long many agents take in a town where something is built or taken away
/// in one corner all the time.
/// Links of `reach` lead over the houses, and count as `cost` times that.
fn changing(size: f32, count: u32, links: u64, reach: f32, cost: f32) {
    let mut world = town(size);
    let jobs = JobPool::manual();
    let settings = CrowdSettings::default();
    let mut crowd = Crowd::<u32>::default();
    let half = size / 2.0 - 5.0;
    let mut seed = 3u32;
    let mut place = || {
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) as f32 / (1 << 24) as f32 * 2.0 - 1.0) * half
        };
        Vec3::new(next(), 0.0, next())
    };
    let agents = (0..count).map(|id| Agent {
        id,
        at: place(),
        goal: Some(place()),
        can: Abilities::default(),
        falls: None,
    });
    let mut agents: Vec<_> = agents.collect();
    crowd.set_links((0..links).map(|id| {
        let from = place();
        let to = from + (place() - from).normalize_or_zero() * reach;
        let link = Link {
            from,
            to,
            cost,
            ..Default::default()
        };
        (id, link)
    }));
    let mut built = None;
    for (what, builds) in [("nothing changes", false), ("a corner changes", true)] {
        let (mut looks, mut updates, mut longest) = Default::default();
        for tick in 0..400 {
            if tick % 10 == 0 && builds {
                match built.take() {
                    Some(block) => drop(world.remove_collider(block)),
                    None => {
                        let shape = ColliderBuilder::cuboid(1.0, 1.0, 1.0);
                        let at = Vector::new(-half, 1.0, half);
                        built = world.insert_collider(shape.translation(at), None).into();
                    }
                }
            }
            let began = Instant::now();
            if crowd.is_due(&settings) {
                crowd.look_3d(&world, &|_| Thing::Ground);
            }
            let looked = Instant::now();
            let told = crowd.update(&agents, &settings, &jobs, 0.05);
            // The first ones look for everything.
            if tick >= 100 {
                looks += looked - began;
                updates += looked.elapsed();
                longest = looked.elapsed().max(longest);
            }
            for told in told {
                let agent = &mut agents[told.id as usize];
                agent.at = crowd.place_after(agent, told.velocity, 0.05);
            }
        }
        let each = |all: std::time::Duration| all / 300;
        println!(
            "{count} agents, {size} m, {links} links, {what}: look {:.2?}, agents {:.2?} a tick, at most {longest:.2?}",
            each(looks),
            each(updates)
        );
    }
}

fn main() {
    changing(400.0, 300, 0, 0.0, 1.0);
    changing(400.0, 300, 100, 12.0, 1.0);
    // Portals.
    changing(400.0, 300, 10, 200.0, 0.0);
    for (what, size, mut world) in [
        ("town", 100.0f32, town(100.0)),
        ("town", 400.0, town(400.0)),
        ("town", 1000.0, town(1000.0)),
        ("walls", 100.0, walls(100.0, 10.0)),
        ("walls", 300.0, walls(300.0, 30.0)),
        ("closed room", 200.0, room(200.0)),
    ] {
        let jobs = JobPool::manual();
        let settings = CrowdSettings::default();
        let mut crowd = Crowd::<u32>::default();
        let agent = Agent {
            id: 1,
            at: Vec3::ZERO,
            goal: None,
            can: Abilities::default(),
            falls: None,
        };
        let began = Instant::now();
        crowd.look_3d(&world, &|_| Thing::Ground);
        println!("{what}, {size} m: first look {:.2?}", began.elapsed());
        crowd.update(&[agent], &settings, &jobs, 0.05);
        let half = size / 2.0 - 2.0;
        let (from, to) = (Vec3::new(-half, 0.0, -half), Vec3::new(half, 0.0, half));
        for _ in 0..3 {
            let began = Instant::now();
            let way = crowd.find_path(&agent.can, Some(1), from, to, 0.0);
            let took = began.elapsed();
            let Some((way, reached)) = way else {
                println!("  {took:.2?}: no way");
                continue;
            };
            let length: f32 = way.windows(2).map(|p| p[0].distance(p[1])).sum();
            println!("  {took:.2?}: {length:.1} m, there: {reached}");
        }
        if size < 500.0 {
            let began = Instant::now();
            let half = Vec3::new(size, 10.0, size);
            let mesh = crowd.mesh(&agent.can, Some(1), -half, half).unwrap();
            println!(
                "  mesh: {:.2?}, {} triangles",
                began.elapsed(),
                mesh.triangles().len()
            );
            let began = Instant::now();
            let ends = [from, to].map(|at| mesh.nearest(at.to_array(), 1.0));
            if let [Some(from), Some(to)] = ends {
                let way = mesh.find_path(from, to, SearchOptions::default());
                let corners = way.map_or(0, |way| way.len());
                println!("  way on it: {:.2?}, {corners} corners", began.elapsed());
            }
        }
        // A look every few ticks, and one after something was built.
        let mut look = |world: &PhysicsWorld| {
            let began = Instant::now();
            crowd.look_3d(world, &|_| Thing::Ground);
            began.elapsed()
        };
        let still = look(&world);
        block(&mut world, [0.0, 0.5, 0.0], [0.5; 3]);
        println!("  look: {still:.2?}, after a change: {:.2?}", look(&world));
    }
}
