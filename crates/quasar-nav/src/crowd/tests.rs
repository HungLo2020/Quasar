//! Agents in a world seen from the side, on foot in `quasar-physics`.
use super::side::{How, Side, strips};
use super::*;
use quasar_physics::dim2::{ONE_WAY, PhysicsWorld, WalkState, Walker as Feet};
use quasar_physics::rapier2d::prelude::*;

const SIZE: [usize; 2] = [48, 32];
const GRAVITY: f32 = 9.81;
const LADDER: u128 = 1 << 64;
const STEP: f32 = 1.0 / 60.0;

fn what(user_data: u128) -> Thing<u32> {
    match user_data {
        0 => Thing::Ground,
        LADDER => Thing::Ladder,
        agent => Thing::Agent(agent as u32),
    }
}

/// `#` stone, `-` a platform, `H` a ladder.
fn world(rows: &[String]) -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    world.set_gravity([0.0, -GRAVITY]).unwrap();
    let mut stone = Vec::new();
    for (y, row) in rows.iter().enumerate() {
        let y = -1 - y as i32;
        let mut x = 0;
        // Side by side they are one, so that nothing catches between them.
        for run in row.as_bytes().chunk_by(|a, b| a == b) {
            let wide = run.len() as i32;
            let middle = Vector::new(x as f32 + wide as f32 / 2.0, y as f32 + 0.5);
            let one = ColliderBuilder::cuboid(wide as f32 / 2.0, 0.5).translation(middle);
            match run[0] {
                b'#' => stone.extend((x..x + wide).map(|x| IVector::new(x, y))),
                b'-' => _ = world.insert_collider(one.active_hooks(ONE_WAY), None),
                b'H' => _ = world.insert_collider(one.sensor(true).user_data(LADDER), None),
                _ => {}
            }
            x += wide;
        }
    }
    let stone = SharedShape::voxels(Vector::ONE, &stone);
    world.insert_collider(ColliderBuilder::new(stone), None);
    world.step_fixed();
    world
}

#[derive(Clone, Copy)]
struct Kind {
    radius: f32,
    height: f32,
    speed: f32,
    jump: f32,
    climb: f32,
}

impl Kind {
    fn can(&self) -> Abilities {
        Abilities {
            radius: self.radius,
            height: self.height,
            speed: self.speed,
            jump: self.jump,
            climb: self.climb,
            max_drop: 12.0,
            stop_distance: 0.1,
            ..Default::default()
        }
    }
}

struct Body {
    handle: RigidBodyHandle,
    collider: ColliderHandle,
    state: WalkState,
    feet: Feet,
    agent: Agent<u32>,
}

fn spawn(world: &mut PhysicsWorld, id: u32, kind: Kind, feet: Vec2, to: Vec2) -> Body {
    let at = Vector::new(feet.x, feet.y + kind.height / 2.0);
    let body = RigidBodyBuilder::kinematic_position_based().translation(at);
    let handle = world.insert_body(body);
    let half = kind.height / 2.0 - kind.radius;
    let shape = if half > 1e-5 {
        SharedShape::capsule_y(half, kind.radius)
    } else {
        SharedShape::ball(kind.radius)
    };
    let collider = ColliderBuilder::new(shape)
        .user_data(u128::from(id))
        // They don't bump into each other here.
        .collision_groups(InteractionGroups::new(
            Group::GROUP_2,
            !Group::GROUP_2,
            InteractionTestMode::And,
        ));
    Body {
        handle,
        collider: world.insert_collider(collider, Some(handle)),
        state: WalkState::default(),
        feet: Feet::default(),
        agent: Agent {
            id,
            at: Vec3::ZERO,
            goal: Some(to.extend(0.0)),
            can: kind.can(),
            falls: None,
        },
    }
}

/// Numbers that are the same in every run.
struct Dice(u32);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as usize % sides
    }
}

fn cave(dice: &mut Dice) -> Vec<String> {
    let [wide, high] = SIZE;
    let mut tiles = vec![vec![b'.'; wide]; high];
    for _ in 0..34 {
        let (x, y) = (dice.roll(wide), dice.roll(high));
        let (w, h) = (1 + dice.roll(8), 1 + dice.roll(3));
        let what = if dice.roll(4) == 0 { b'-' } else { b'#' };
        let h = if what == b'-' { 1 } else { h };
        for row in tiles.iter_mut().skip(y).take(h) {
            for tile in row.iter_mut().skip(x).take(w) {
                *tile = what;
            }
        }
    }
    for _ in 0..4 {
        let (x, y, h) = (dice.roll(wide), dice.roll(high), 3 + dice.roll(9));
        for row in tiles.iter_mut().skip(y).take(h) {
            row[x] = b'H';
        }
    }
    for row in &mut tiles {
        row[0] = b'#';
        row[wide - 1] = b'#';
    }
    tiles[high - 1].fill(b'#');
    tiles
        .into_iter()
        .map(|r| String::from_utf8(r).unwrap())
        .collect()
}

/// Sends agents of several kinds to and fro in worlds nobody made for them.
/// Whatever they plan has to work out.
#[test]
fn what_is_planned_can_be_done() {
    let kinds = [
        // The usual one, a small quick one and a large slow one.
        Kind {
            radius: 0.4,
            height: 1.8,
            speed: 5.0,
            jump: 9.0,
            climb: 3.0,
        },
        Kind {
            radius: 0.3,
            height: 0.6,
            speed: 8.0,
            jump: 11.0,
            climb: 0.0,
        },
        Kind {
            radius: 0.9,
            height: 2.7,
            speed: 2.5,
            jump: 7.0,
            climb: 0.0,
        },
    ];
    let settings = CrowdSettings {
        fixed_delay: 1,
        ..Default::default()
    };
    let jobs = JobPool::manual();
    let dt = 3.0 * STEP;
    let mut dice = Dice(7);
    let (mut arrived, mut legs, mut bad) = (0, [0; 6], Vec::new());
    for number in 0..5 {
        let rows = cave(&mut dice);
        let mut world = world(&rows);
        let mut crowd = Crowd::default();
        crowd.look_2d(&world, &what);
        let ground = crowd.ground.clone().unwrap();
        let mut bodies = Vec::new();
        let mut plans = Vec::new();
        for (k, kind) in kinds.iter().enumerate() {
            let can = kind.can();
            let able = able(&can, fit(&can, [u32::MAX; 2]), GRAVITY, STEP);
            let side = Side::new(
                ground.clone(),
                Arc::default(),
                able,
                strips(ground.tiles(), &able.fit, 0.0),
            );
            for _ in 0..12 {
                let mut place = || {
                    Vec2::new(
                        1.5 + dice.roll(SIZE[0] - 3) as f32,
                        -0.5 - dice.roll(SIZE[1] - 1) as f32,
                    )
                };
                let (from, to) = (place(), place());
                let route = side.route(from, to, false, 50_000);
                let Some(route) = route.filter(|r| r.reached && !r.legs.is_empty()) else {
                    continue;
                };
                for leg in &route.legs {
                    legs[match leg.how {
                        How::Walk => 0,
                        How::Fall => 1,
                        How::Drop => 2,
                        How::Jump(_) => 3,
                        How::Climb => 4,
                        How::Grab => 5,
                        How::Cross(..) => unreachable!("there are no links"),
                    }] += 1;
                }
                let time: f32 = route.legs.iter().map(|l| l.time).sum();
                let id = bodies.len() as u32 + 1;
                let start = route.start + Vec2::Y * 0.02;
                bodies.push(spawn(&mut world, id, *kind, start, to));
                plans.push((k, time, route));
            }
        }
        let longest = plans.iter().map(|p| p.1).fold(0.0, f32::max);
        let mut status = vec![Status::Idle; bodies.len()];
        for _ in 0..((longest * 1.5 + 3.0) / dt) as u32 {
            for _ in 0..3 {
                for body in &mut bodies {
                    let ladder = |c: &Collider| c.user_data == LADDER;
                    world.walk(body.collider, &body.feet, &mut body.state, ladder);
                }
                world.step_fixed();
            }
            if crowd.is_due(&settings) {
                crowd.look_2d(&world, &what);
            }
            let mut agents = Vec::new();
            for body in &mut bodies {
                body.agent.at = world.bodies[body.handle].translation().extend(0.0);
                body.agent.falls = Some(Falls {
                    gravity: GRAVITY,
                    on_ground: body.state.on_ground,
                    climbing: body.state.climbing,
                });
                agents.push(body.agent);
            }
            for told in crowd.update(&agents, &settings, &jobs, dt) {
                let body = &mut bodies[told.id as usize - 1];
                status[told.id as usize - 1] = told.status;
                body.feet.walk = Vector::new(told.velocity.x, 0.0);
                body.feet.climb = told.velocity.y;
                body.feet.drop = told.drop;
                body.state.jump = told.jump;
            }
        }
        for (i, (kind, time, route)) in plans.into_iter().enumerate() {
            let strays = crowd.side_walkers[&(i as u32 + 1)].strays;
            if status[i] == Status::Arrived && strays == 0 {
                arrived += 1;
                continue;
            }
            let at = world.bodies[bodies[i].handle].translation();
            bad.push(format!(
                "world {number} kind {kind}: {:?} at {at} after {time} s, astray {strays} times\n   {:?}",
                status[i], route.legs,
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "{arrived} went well, these did not:\n{}",
        bad.join("\n")
    );
    assert!(
        arrived > 40 && legs[..4].iter().all(|l| *l > 0),
        "{arrived} {legs:?}"
    );
}

#[test]
fn only_what_is_near_its_way_sends_an_agent_looking() {
    let mut rows = vec![".".repeat(200); 30];
    rows.push("#".repeat(200));
    let mut world = world(&rows);
    let mut crowd = Crowd::default();
    let kind = Kind {
        radius: 0.4,
        height: 1.8,
        speed: 5.0,
        jump: 9.0,
        climb: 0.0,
    };
    let settings = CrowdSettings {
        fixed_delay: 1,
        ..Default::default()
    };
    let jobs = JobPool::manual();
    let mut agent = Agent {
        id: 1,
        at: Vec3::new(20.0, -29.1, 0.0),
        goal: Some(Vec3::new(60.0, -30.0, 0.0)),
        can: kind.can(),
        falls: Some(Falls {
            gravity: GRAVITY,
            on_ground: true,
            climbing: false,
        }),
    };
    let mut asked = Vec::new();
    // Nothing, far away, over its head and in its way.
    for block in [
        None,
        Some([150.0, -29.5]),
        Some([40.0, -5.0]),
        Some([40.0, -29.5]),
    ] {
        if let Some([x, y]) = block {
            let shape = ColliderBuilder::cuboid(0.5, 0.5).translation(Vector::new(x, y));
            world.insert_collider(shape, None);
            world.step_fixed();
        }
        for _ in 0..20 {
            if crowd.is_due(&settings) {
                crowd.look_2d(&world, &what);
            }
            let told = crowd.update(&[agent], &settings, &jobs, 0.05);
            agent.at.x += told[0].velocity.x * 0.05;
        }
        asked.push(crowd.side_walkers[&1].asked);
    }
    assert_eq!(asked[0], asked[1]);
    assert_eq!(asked[0], asked[2]);
    assert!(asked[3] > asked[2], "{asked:?}");
}

#[test]
fn agents_take_links_seen_from_the_side() {
    // Two ledges too far apart to jump.
    let mut rows = vec![".".repeat(40); 10];
    rows.push(format!(
        "{}{}{}",
        "#".repeat(12),
        ".".repeat(16),
        "#".repeat(12)
    ));
    rows.extend(vec![".".repeat(40); 20]);
    let world = world(&rows);
    let settings = CrowdSettings {
        fixed_delay: 1,
        ..Default::default()
    };
    let jobs = JobPool::manual();
    let kind = Kind {
        radius: 0.4,
        height: 1.8,
        speed: 5.0,
        jump: 9.0,
        climb: 0.0,
    };
    let link = Link {
        from: Vec3::new(11.0, -10.0, 0.0),
        to: Vec3::new(29.0, -10.0, 0.0),
        waits: true,
        ..Default::default()
    };
    let none = Link { kinds: 1, ..link };
    for (link, gets_there) in [(link, true), (none, false)] {
        let mut crowd = Crowd::default();
        let mut agent = Agent {
            id: 1,
            at: Vec3::new(3.0, -9.1, 0.0),
            goal: Some(Vec3::new(36.0, -10.0, 0.0)),
            can: kind.can(),
            falls: Some(Falls {
                gravity: GRAVITY,
                on_ground: true,
                climbing: false,
            }),
        };
        let (mut status, mut waited) = (Status::Idle, 0);
        for _ in 0..400 {
            if crowd.is_due(&settings) {
                crowd.set_links([(5, link)]);
                crowd.look_2d(&world, &what);
            }
            let told = crowd.update(&[agent], &settings, &jobs, 0.05).remove(0);
            status = told.status;
            agent.at.x += told.velocity.x * 0.05;
            if let Some(on) = told.crossing {
                assert_eq!((on.link, on.waits), (5, true));
                assert_eq!(told.velocity, Vec3::ZERO);
                waited += 1;
                if waited == 20 {
                    agent.at.x = 29.0;
                }
            }
        }
        assert_eq!(
            status == Status::Arrived,
            gets_there,
            "{status:?} at {}",
            agent.at
        );
        assert_eq!(waited, if gets_there { 20 } else { 0 });
    }
}
