//! How well many agents get past each other: how long they take, how often
//! they overlap, who never arrives, and what it costs.
//!
//! ```sh
//! cargo run --release -p quasar-nav --features crowd3d --example crowd_meetings
//! ```
use quasar_jobs::JobPool;
use quasar_math::{Vec2, Vec3};
use quasar_nav::crowd::{Abilities, Agent, Crowd, CrowdSettings, Status, Thing};
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;
use std::time::{Duration, Instant};

const RADIUS: f32 = 0.4;
const STEP: f32 = 1.0 / 30.0;

/// Where each goes from and to, and the walls: middles and half sizes.
#[derive(Default)]
struct Meeting {
    ways: Vec<[Vec2; 2]>,
    walls: Vec<[Vec2; 2]>,
    /// They stay when they are there. The others leave.
    stay: bool,
}

impl Meeting {
    /// A block of agents in `rows` rows, and how far all of them go.
    fn group(&mut self, count: usize, rows: usize, middle: Vec2, by: Vec2) {
        for i in 0..count {
            let columns = count.div_ceil(rows);
            let (x, y) = (i / rows, i % rows);
            let at = Vec2::new(
                x as f32 - (columns - 1) as f32 * 0.5,
                y as f32 - (rows - 1) as f32 * 0.5,
            );
            // Not all on one line.
            let off = Vec2::new((i * 7 % 5) as f32, (i * 3 % 7) as f32) * 0.03;
            let ahead = by.normalize();
            let at = middle + ahead * at.x * 1.2 + ahead.perp() * at.y * 1.2 + off;
            self.ways.push([at, at + by]);
        }
    }

    /// Everyone on a circle goes to the other side.
    fn circle(count: usize) -> Self {
        let size = (count as f32 * 1.2 / std::f32::consts::TAU).max(5.0);
        let at =
            |i: usize| Vec2::from_angle(i as f32 / count as f32 * std::f32::consts::TAU) * size;
        let ways = (0..count).map(|i| [at(i), -at(i)]).collect();
        Self {
            ways,
            stay: true,
            ..Default::default()
        }
    }

    fn crossing(count: usize) -> Self {
        let mut meeting = Self::default();
        let rows = (count as f32 / 2.0).sqrt().ceil() as usize;
        let away = rows as f32 * 1.2 + 4.0;
        meeting.group(count / 2, rows, Vec2::new(-away, 0.0), Vec2::X * away * 2.0);
        meeting.group(count / 2, rows, Vec2::new(0.0, -away), Vec2::Y * away * 2.0);
        meeting
    }

    /// Two groups in a corridor, against each other.
    fn corridor(count: usize, wide: f32) -> Self {
        let mut meeting = Self::default();
        let rows = (wide / 2.0).ceil() as usize;
        let long = (count / 2).div_ceil(rows) as f32 * 1.2;
        let away = long * 0.5 + 4.0;
        for side in [1.0, -1.0] {
            let at = Vec2::new(-away * side, 0.0);
            meeting.group(count / 2, rows, at, Vec2::X * away * 2.0 * side);
            let wall = Vec2::new(0.0, side * (wide * 0.5 + 0.5));
            meeting
                .walls
                .push([wall, Vec2::new(away * 2.0 + 10.0, 0.5)]);
        }
        meeting
    }

    /// A wall with a door. `back` of all come from the other side.
    fn door(count: usize, wide: f32, back: usize) -> Self {
        let mut meeting = Self::default();
        let rows = (count as f32).sqrt().ceil() as usize;
        let away = rows as f32 * 0.6 + 4.0;
        let by = Vec2::X * away * 2.0;
        meeting.group(count - back, rows, Vec2::new(-away, 0.0), by);
        if back > 0 {
            meeting.group(back, rows, Vec2::new(away, 0.0), -by);
        }
        for side in [1.0, -1.0] {
            let wall = Vec2::new(0.0, side * (wide * 0.5 + 20.0));
            meeting.walls.push([wall, Vec2::new(0.25, 20.0)]);
        }
        meeting
    }

    /// Some go through a crowd that stands.
    fn standing(count: usize) -> Self {
        let mut meeting = Self {
            stay: true,
            ..Default::default()
        };
        meeting.group(count, 10, Vec2::ZERO, Vec2::X * 0.01);
        meeting.group(5, 5, Vec2::new(-12.0, 0.0), Vec2::X * 24.0);
        meeting
    }

    fn run(&self, what: &str) {
        let mut world = PhysicsWorld::default();
        let mut block = |at: Vec2, half: Vec3| {
            let shape = ColliderBuilder::cuboid(half.x, half.y, half.z);
            let at = Vector::new(at.x, if half.y < 1.0 { -half.y } else { half.y }, at.y);
            world.insert_collider(shape.translation(at), None);
        };
        block(Vec2::ZERO, Vec3::new(150.0, 0.5, 150.0));
        for [at, half] in &self.walls {
            block(*at, Vec3::new(half.x, 1.5, half.y));
        }
        let settings = CrowdSettings {
            fixed_delay: 1,
            step: STEP,
            ..Default::default()
        };
        let jobs = JobPool::manual();
        let mut crowd = Crowd::<usize>::default();
        let agents = self.ways.iter().enumerate().map(|(id, [from, to])| Agent {
            id,
            at: Vec3::new(from.x, 0.0, from.y),
            goal: Some(Vec3::new(to.x, 0.0, to.y)),
            can: Abilities {
                radius: RADIUS,
                stop_distance: 0.5,
                ..Default::default()
            },
            falls: None,
        });
        let mut agents: Vec<_> = agents.collect();
        let mut arrived = vec![None; agents.len()];
        let (mut spent, mut most) = (Duration::ZERO, Duration::ZERO);
        let (mut deepest, mut overlaps, mut walls) = (0.0f32, 0u32, 0u32);
        let mut ticks = 0;
        let limit = 1800;
        while ticks < limit && arrived.contains(&None) {
            if crowd.is_due(&settings) {
                crowd.look_3d(&world, &|_| Thing::Ground);
            }
            let began = Instant::now();
            let told = crowd.update(&agents, &settings, &jobs, STEP);
            if ticks > 5 {
                spent += began.elapsed();
                most = most.max(began.elapsed());
            }
            for told in told {
                let Some(place) = agents.iter().position(|a| a.id == told.id) else {
                    continue;
                };
                if told.status == Status::Arrived {
                    arrived[told.id].get_or_insert(ticks);
                    if !self.stay {
                        agents.swap_remove(place);
                        continue;
                    }
                }
                let agent = &mut agents[place];
                if told.steers {
                    agent.at = crowd.place_after(agent, told.velocity, STEP);
                }
            }
            for (i, a) in agents.iter().enumerate() {
                for b in &agents[..i] {
                    let deep = 2.0 * RADIUS - a.at.distance(b.at);
                    // A tenth of their radius is a brush of the shoulder.
                    overlaps += u32::from(deep > RADIUS * 0.1);
                    deepest = deepest.max(deep);
                }
                let at = Vec2::new(a.at.x, a.at.z);
                walls += u32::from(self.walls.iter().any(|[middle, half]| {
                    let off = ((at - *middle).abs() - *half).max(Vec2::ZERO);
                    off.length() < RADIUS * 0.75
                }));
            }
            ticks += 1;
        }
        let count = self.ways.len();
        // How much longer than alone.
        let late: f32 = arrived
            .iter()
            .zip(&self.ways)
            .map(|(at, [from, to])| {
                let alone = (from.distance(*to) - 0.5).max(3.0) / 3.0;
                at.unwrap_or(limit) as f32 * STEP / alone
            })
            .sum::<f32>()
            / count as f32;
        let last = ticks as f32 * STEP;
        let missing = arrived.iter().filter(|at| at.is_none()).count();
        println!(
            "| {what} | {count} | {last:.1} s | {late:.2} | {missing} | {:.2} % | {:.0} % | {:.2} % | {:.1} µs | {:.2?} |",
            overlaps as f32 / (ticks * count as u32) as f32 * 100.0,
            deepest / (2.0 * RADIUS) * 100.0,
            walls as f32 / (ticks * count as u32) as f32 * 100.0,
            spent.as_secs_f64() * 1e6 / f64::from(ticks) / count as f64,
            most
        );
    }
}

fn main() {
    println!(
        "| | agents | last one there | times as long as alone | never there | overlapping | deepest | in a wall | an agent, a tick | longest tick |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|");
    Meeting::circle(2).run("two meet");
    for count in [8, 40, 150] {
        Meeting::circle(count).run("circle");
    }
    Meeting::standing(100).run("through a crowd that stands");
    for count in [20, 100, 400] {
        Meeting::crossing(count).run("crossing");
    }
    for count in [20, 100, 400] {
        Meeting::corridor(count, 8.0).run("corridor, both ways");
    }
    Meeting::corridor(10, 2.6).run("narrow corridor, both ways");
    for count in [10, 50, 150] {
        Meeting::door(count, 1.4, 0).run("door");
    }
    for count in [2, 10, 50] {
        Meeting::door(count, 1.4, count / 2).run("door, both ways");
    }
}
