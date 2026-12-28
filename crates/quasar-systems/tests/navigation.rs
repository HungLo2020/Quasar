//! Agents finding their way in a running game.
use quasar_components::{ComponentsPlugin, InLevel, Transform};
use quasar_math::{Quat, Vec3};
use quasar_runtime::prelude::*;
use quasar_systems::navigation::*;
use quasar_systems::physics::*;
use std::time::Duration;

fn app(plugin: PhysicsPlugin) -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, plugin, NavigationPlugin));
    // So that the tests don't depend on how busy the computer is.
    app.insert_resource(NavigationSettings {
        fixed_delay: 1,
        ..Default::default()
    });
    app
}

fn three() -> App {
    let mut app = app(PhysicsPlugin::three_d());
    block(&mut app, [0.0, -0.5, 0.0], [40.0, 1.0, 40.0]);
    app
}

fn block(app: &mut App, at: [f32; 3], size: [f32; 3]) -> Entity {
    app.world_mut()
        .spawn((
            Collider::cuboid(size[0], size[1], size[2]),
            Transform::from_xyz(at[0], at[1], at[2]),
        ))
        .id()
}

fn agent(app: &mut App, at: [f32; 3], to: [f32; 3]) -> Entity {
    let mut agent = Agent {
        stop_distance: 0.1,
        ..Default::default()
    };
    agent.go_to(to);
    app.world_mut()
        .spawn((agent, Transform::from_xyz(at[0], at[1], at[2])))
        .id()
}

fn place(app: &App, e: Entity) -> Vec3 {
    app.world().get::<Transform>(e).unwrap().translation
}

fn status(app: &App, e: Entity) -> AgentStatus {
    app.world().get::<AgentState>(e).unwrap().status
}

fn tick(app: &mut App) {
    app.frame(Duration::from_millis(50));
}

/// Runs until the agent arrived, checking every tick, and returns how many
/// ticks it took.
#[track_caller]
fn arrive(app: &mut App, e: Entity, most: u32, mut check: impl FnMut(&App, Vec3)) -> u32 {
    for i in 0..most {
        tick(app);
        check(app, place(app, e));
        if status(app, e) == AgentStatus::Arrived {
            return i;
        }
    }
    panic!("{:?} at {}", status(app, e), place(app, e));
}

#[test]
fn goes_around_a_wall_however_it_is_moved() {
    // Seen from above in 2D, on a floor in 3D.
    for flat in [true, false] {
        for moved_by in ["itself", "character", "body"] {
            let mut app = if flat {
                app(PhysicsPlugin::two_d().with_gravity([0.0; 3]))
            } else {
                three()
            };
            let to = |x: f32, z: f32, y: f32| if flat { [x, z, 0.0] } else { [x, y, z] };
            block(&mut app, to(0.0, 0.0, 1.5), to(1.0, 8.0, 3.0));
            let e = agent(&mut app, to(-4.0, 0.0, 0.92), to(4.0, 0.5, 0.0));
            let mut entity = app.world_mut().entity_mut(e);
            match moved_by {
                "character" => {
                    entity.insert((
                        Collider::capsule(0.4, 1.8 * f32::from(u8::from(!flat)).max(0.45)),
                        Character::default(),
                    ));
                }
                "body" => {
                    entity.insert((
                        Collider::capsule(0.4, 1.8 * f32::from(u8::from(!flat)).max(0.45)),
                        Body {
                            lock_turn: [true; 3],
                            ..Default::default()
                        },
                    ));
                }
                _ => {}
            }
            let what = format!("flat {flat}, moved by {moved_by}");
            let mut last = place(&app, e);
            let ticks = arrive(&mut app, e, 200, |_, at| {
                let across = if flat { at.y } else { at.z };
                assert!(
                    at.x.abs() > 0.85 || across.abs() > 4.35,
                    "{what}: in the wall at {at}"
                );
                assert!(at.distance(last) < 0.2, "{what}: jumped to {at}");
                last = at;
            });
            // About 12 units at 3 a second.
            assert!((70..130).contains(&ticks), "{what}: {ticks}");
            let [x, y, z] = to(4.0, 0.5, 0.9);
            let end = Vec3::new(x, y, z);
            assert!(
                place(&app, e).distance(end) < 0.2,
                "{what}: {}",
                place(&app, e)
            );
            // And it stays there.
            let end = place(&app, e);
            (0..20).for_each(|_| tick(&mut app));
            assert!(place(&app, e).distance(end) < 0.05, "{what}");
        }
    }
}

#[test]
fn follows_a_player_who_walks_on() {
    let mut app = three();
    block(&mut app, [0.0, 1.5, 0.0], [1.0, 3.0, 8.0]);
    let player = app
        .world_mut()
        .spawn((Name::new("Player"), Transform::from_xyz(-3.0, 1.0, 0.0)))
        .id();
    let mut chaser = Agent::default();
    chaser.follow("Player");
    let e = app
        .world_mut()
        .spawn((chaser, Transform::from_xyz(-8.0, 0.0, 0.0)))
        .id();
    arrive(&mut app, e, 100, |_, _| {});
    // To the other side of the wall and on.
    for i in 0..200 {
        app.world_mut()
            .get_mut::<Transform>(player)
            .unwrap()
            .translation = Vec3::new(3.0 + i as f32 * 0.02, 1.0, 0.0);
        tick(&mut app);
    }
    let gap = place(&app, e).with_y(0.0) - place(&app, player).with_y(0.0);
    assert!(gap.length() < 1.0, "{gap}");
    app.world_mut().entity_mut(player).despawn();
    tick(&mut app);
    assert_eq!(status(&app, e), AgentStatus::Idle);
}

#[test]
fn a_wall_put_in_its_way_sends_it_around() {
    let mut app = three();
    let e = agent(&mut app, [-6.0, 0.0, 0.0], [6.0, 0.0, 0.0]);
    (0..20).for_each(|_| tick(&mut app));
    assert!(place(&app, e).z.abs() < 0.2);
    let wall = block(&mut app, [2.0, 1.5, 0.0], [1.0, 3.0, 8.0]);
    let mut widest = 0.0f32;
    arrive(&mut app, e, 200, |_, at| {
        widest = widest.max(at.z.abs());
        assert!((at.x - 2.0).abs() > 0.85 || at.z.abs() > 4.35, "{at}");
    });
    assert!(widest > 4.3, "{widest}");
    // And straight back once it is gone.
    app.world_mut().entity_mut(wall).despawn();
    (0..10).for_each(|_| tick(&mut app));
    app.world_mut()
        .get_mut::<Agent>(e)
        .unwrap()
        .go_to([-6.0, 0.0, 0.0]);
    tick(&mut app);
    arrive(&mut app, e, 200, |_, at| assert!(at.z.abs() < 0.3, "{at}"));
}

#[test]
fn climbs_stairs_and_slopes_to_the_floor_above() {
    let mut app = three();
    // A floor 3 units up, over part of the ground.
    block(&mut app, [10.0, 2.9, 0.0], [8.0, 0.2, 8.0]);
    // Stairs up to it: 12 steps of 0.25.
    for i in 1..=12 {
        let height = i as f32 * 0.25;
        block(
            &mut app,
            [i as f32 * 0.4, height / 2.0, 0.0],
            [0.4, height, 2.0],
        );
    }
    block(&mut app, [5.5, 2.9, 0.0], [1.0, 0.2, 2.0]);
    let up = agent(&mut app, [-4.0, 0.0, 3.0], [12.0, 3.0, 0.0]);
    let under = agent(&mut app, [-4.0, 0.0, -3.0], [12.0, 0.0, 0.0]);
    let mut last = Vec3::ZERO;
    arrive(&mut app, up, 300, |_, at| {
        assert!((at.y - last.y).abs() < 0.31, "{at}");
        last = at;
    });
    assert!(
        (place(&app, up).y - 3.0).abs() < 0.05,
        "{}",
        place(&app, up)
    );
    assert_eq!(status(&app, under), AgentStatus::Arrived);
    assert!(place(&app, under).y.abs() < 0.05);

    // A ramp of 30 degrees it can climb, and one of 60 it can't.
    for (degrees, reaches) in [(30.0f32, true), (60.0, false)] {
        let mut app = three();
        let angle = degrees.to_radians();
        let length = 3.0 / angle.sin();
        let middle = [length * angle.cos() / 2.0, 1.5 - 0.1 / angle.cos(), 0.0];
        let ramp = block(&mut app, middle, [length, 0.2, 3.0]);
        app.world_mut().get_mut::<Transform>(ramp).unwrap().rotation = Quat::from_rotation_z(angle);
        let end = length * angle.cos();
        block(&mut app, [end + 2.0, 2.9, 0.0], [4.0, 0.2, 3.0]);
        let e = agent(&mut app, [-3.0, 0.0, 0.0], [end + 2.0, 3.0, 0.0]);
        for _ in 0..200 {
            tick(&mut app);
        }
        let arrived = status(&app, e) == AgentStatus::Arrived;
        assert_eq!(
            arrived,
            reaches,
            "{degrees}: {} {:?}",
            place(&app, e),
            app.world().get::<AgentState>(e)
        );
    }
}

#[test]
fn goes_as_near_as_it_can_to_what_it_cannot_reach() {
    let mut app = three();
    for (at, size) in [
        ([8.0, 1.5, 3.0], [7.0, 3.0, 1.0]),
        ([8.0, 1.5, -3.0], [7.0, 3.0, 1.0]),
        ([5.0, 1.5, 0.0], [1.0, 3.0, 7.0]),
        ([11.0, 1.5, 0.0], [1.0, 3.0, 7.0]),
    ] {
        block(&mut app, at, size);
    }
    let e = agent(&mut app, [-4.0, 0.0, 0.0], [7.0, 0.0, 0.0]);
    (0..120).for_each(|_| tick(&mut app));
    assert_eq!(status(&app, e), AgentStatus::Unreachable);
    let at = place(&app, e);
    assert!((at.x - 4.0).abs() < 0.4 && at.z.abs() < 0.6, "{at}");
    // That is not yet said of the next place.
    let mut guard = app.world_mut().get_mut::<Agent>(e).unwrap();
    guard.go_to([-4.0, 0.0, 0.0]);
    tick(&mut app);
    assert_eq!(status(&app, e), AgentStatus::Searching);
    arrive(&mut app, e, 200, |_, _| {});
    // Something to stand on that is nowhere near.
    let lost = agent(&mut app, [100.0, 0.0, 0.0], [0.0, 0.0, 0.0]);
    (0..5).for_each(|_| tick(&mut app));
    assert_eq!(status(&app, lost), AgentStatus::Unreachable);
    assert_eq!(place(&app, lost), Vec3::new(100.0, 0.0, 0.0));
}

#[test]
fn a_crowd_passes_through_itself_without_touching() {
    let mut app = three();
    let mut agents = Vec::new();
    for i in 0..5 {
        let z = i as f32 * 1.2 - 2.4;
        agents.push(agent(&mut app, [-6.0, 0.0, z], [6.0, 0.0, z]));
        agents.push(agent(&mut app, [6.0, 0.0, z], [-6.0, 0.0, z]));
    }
    let mut nearest = f32::MAX;
    for _ in 0..300 {
        tick(&mut app);
        for (i, a) in agents.iter().enumerate() {
            for b in &agents[i + 1..] {
                nearest = nearest.min(place(&app, *a).distance(place(&app, *b)));
            }
        }
    }
    for e in &agents {
        assert_eq!(
            status(&app, *e),
            AgentStatus::Arrived,
            "{}",
            place(&app, *e)
        );
    }
    assert!(nearest > 0.7, "{nearest}");
}

#[test]
fn the_same_game_goes_the_same_way() {
    let play = || {
        let mut app = three();
        block(&mut app, [0.0, 1.5, 0.0], [1.0, 3.0, 8.0]);
        let agents: Vec<_> = (0..6)
            .map(|i| agent(&mut app, [-5.0, 0.0, i as f32], [5.0, 0.0, -(i as f32)]))
            .collect();
        let mut seen = Vec::new();
        for _ in 0..100 {
            tick(&mut app);
            seen.extend(agents.iter().map(|e| place(&app, *e).to_array()));
        }
        seen
    };
    assert_eq!(play(), play());
}

#[test]
fn paths_can_be_asked_for() {
    let mut app = three();
    block(&mut app, [0.0, 1.5, 0.0], [1.0, 3.0, 8.0]);
    agent(&mut app, [-15.0, 0.0, 0.0], [-15.0, 0.0, 0.0]);
    tick(&mut app);
    let navigation = app.world().resource::<Navigation>();
    let (path, reached) = navigation
        .find_path(&Agent::default(), None, [-4.0, 0.0, 0.0], [4.0, 0.0, 0.0])
        .unwrap();
    assert!(reached);
    assert!(path[0].abs_diff_eq(Vec3::new(-4.0, 0.0, 0.0), 1e-5));
    assert!(
        path.last()
            .unwrap()
            .abs_diff_eq(Vec3::new(4.0, 0.0, 0.0), 1e-5)
    );
    assert!((3..=6).contains(&path.len()), "{path:?}");
    let length: f32 = path.windows(2).map(|p| p[0].distance(p[1])).sum();
    // The shortest way passes both corners at 0.4: 12.57.
    assert!((12.5..13.6).contains(&length), "{length}");
}

#[test]
fn agents_come_from_scene_files() {
    let agent: Agent =
        serde_json::from_str(r#"{"target": {"kind": "entity", "name": "Player"}, "speed": 5.0}"#)
            .unwrap();
    assert_eq!(agent.speed, 5.0);
    assert_eq!(agent.radius, Agent::default().radius);
    assert_eq!(
        agent.target,
        AgentTarget::Entity {
            name: "Player".into()
        }
    );
}

#[cfg(feature = "tilemap")]
#[test]
fn solid_tiles_are_walls_until_they_are_dug_out() {
    use quasar_systems::tilemap::{TileGrid, TileMap};
    // 40 by 9 tiles seen from above: rock along the edges, and a wall with
    // no way through at column 20.
    let cells: Vec<u32> = (0..40 * 9)
        .map(|i| u32::from(matches!((i % 40, i / 40), (0 | 20 | 39, _) | (_, 0 | 8))))
        .collect();
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 16, "tile_height": 16, "width": 40, "height": 9,
        "tilesets": [{
            "first_gid": 1, "name": "t", "image": "t.png", "image_width": 16, "image_height": 16,
            "tile_width": 16, "tile_height": 16, "columns": 1, "tile_count": 1,
            "tiles": {"0": {"properties": [{"name": "solid", "type": "bool", "value": true}]}}
        }],
        "layers": [{
            "id": 1, "name": "rock",
            "content": {"kind": "tiles", "chunks":
                [{"x": 0, "y": 0, "width": 40, "height": 9, "cells": cells}]}
        }]
    });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("cave.tilemap.json"), map.to_string()).unwrap();
    let mut app = app(PhysicsPlugin::two_d().with_gravity([0.0; 3]));
    app.insert_resource(quasar_components::AssetRoot::folder(dir.path()));
    let cave = app
        .world_mut()
        .spawn((
            TileMap::new("cave.tilemap.json"),
            Collider::default(),
            Transform::IDENTITY,
        ))
        .id();
    let e = agent(&mut app, [15.5, -4.5, 0.0], [25.5, -4.5, 0.0]);
    (0..60).for_each(|_| tick(&mut app));
    assert_eq!(status(&app, e), AgentStatus::Unreachable);
    assert!((place(&app, e).x - 19.5).abs() < 0.2, "{}", place(&app, e));
    app.world_mut()
        .get_mut::<TileGrid>(cave)
        .unwrap()
        .set_tile(0, 20, 6, 0)
        .unwrap();
    arrive(&mut app, e, 200, |_, at| {
        // Through the one tile that is open.
        assert!(
            (at.x - 20.5).abs() > 0.85 || (at.y + 6.5).abs() < 0.15,
            "{at}"
        );
    });
}

/// The example of [`Agent`].
#[test]
fn a_patrol_walks_back_and_forth() {
    let mut app = three();
    app.add_systems(FixedTick, |mut guards: Query<(&mut Agent, &AgentState)>| {
        for (mut guard, state) in &mut guards {
            if state.status == AgentStatus::Arrived {
                let goal = if state.goal.x > 0.0 { -4.0 } else { 4.0 };
                guard.go_to(Vec3::new(goal, 0.0, 0.0));
            }
        }
    });
    let e = agent(&mut app, [0.0; 3], [4.0, 0.0, 0.0]);
    let (mut side, mut turns) = (-1.0, 0);
    for _ in 0..400 {
        tick(&mut app);
        let x = place(&app, e).x;
        if x * side > 3.8 {
            side = -side;
            turns += 1;
        } else if turns == 0 && x > 3.8 {
            (side, turns) = (-1.0, 1);
        }
    }
    // Eight units take it 2.7 of the 20 seconds.
    assert!(turns >= 6, "{turns}");
}

#[test]
fn agents_fall_as_their_level_pulls() {
    use quasar_components::Level;
    // Seen from above, but for one level that is seen from the side.
    let mut app = app(PhysicsPlugin::two_d().with_gravity([0.0; 3]));
    let level = Level::new("cave").with_gravity([0.0, -9.81, 0.0]);
    let level = app.world_mut().spawn(level).id();
    let floor = [([0.0, -0.5], [40.0, 1.0]), ([6.0, 0.5], [6.0, 1.0])];
    for ([x, y], [wide, high]) in floor {
        app.world_mut().spawn((
            Collider::rectangle(wide, high),
            Transform::from_xyz(x, y, 0.0),
            ChildOf(level),
        ));
    }
    let mut agent = Agent {
        jump: 7.0,
        stop_distance: 0.2,
        ..Default::default()
    };
    agent.go_to([6.0, 1.0, 0.0]);
    let e = app.world_mut().spawn((
        agent,
        Character::default(),
        Collider::capsule(0.4, 1.8),
        Transform::from_xyz(-3.0, 0.92, 0.0),
        ChildOf(level),
    ));
    let e = e.id();
    arrive(&mut app, e, 200, |_, _| {});
    assert!((place(&app, e).y - 1.9).abs() < 0.1, "{}", place(&app, e));
}

#[test]
fn what_moves_is_no_wall_far_from_the_origin() {
    let mut app = app(PhysicsPlugin::three_d());
    block(&mut app, [1000.0, -0.5, 0.0], [40.0, 1.0, 40.0]);
    agent(&mut app, [985.0, 0.0, 0.0], [985.0, 0.0, 0.0]);
    let cart = block(&mut app, [1000.0, 1.5, -2.0], [1.0, 3.0, 12.0]);
    app.world_mut().entity_mut(cart).insert((
        Body {
            kind: BodyKind::Kinematic,
            ..Default::default()
        },
        Velocity {
            linear: Vec3::Z * 3.0,
            ..Default::default()
        },
    ));
    for _ in 0..20 {
        tick(&mut app);
    }
    let navigation = app.world().resource::<Navigation>();
    let (from, to) = ([996.0, 0.0, 0.0], [1004.0, 0.0, 0.0]);
    let (path, reached) = navigation
        .find_path(&Agent::default(), None, from, to)
        .unwrap();
    assert!(reached && path.len() == 2, "{path:?}");
}

#[test]
fn a_path_asked_for_is_that_of_the_agent_and_the_settings() {
    let mut app = three();
    let gate = block(&mut app, [0.0, 1.5, 0.0], [1.0, 3.0, 40.0]);
    app.world_mut().get_mut::<Collider>(gate).unwrap().layer = "gate".into();
    let ghost = agent(&mut app, [-15.0, 0.0, 0.0], [-15.0, 0.0, 0.0]);
    app.world_mut().entity_mut(ghost).insert((
        Character::default(),
        Collider {
            ignores: vec!["gate".into()],
            ..Collider::capsule(0.4, 1.8)
        },
    ));
    let ask = |app: &App, like| {
        let navigation = app.world().resource::<Navigation>();
        let (from, to) = ([-4.0, 0.0, 0.0], [4.0, 0.0, 0.0]);
        let found = navigation.find_path(&Agent::default(), like, from, to);
        found.unwrap().1
    };
    tick(&mut app);
    tick(&mut app);
    assert!(!ask(&app, None));
    assert!(ask(&app, Some(ghost)));
    app.world_mut()
        .resource_mut::<NavigationSettings>()
        .search_limit = 3;
    tick(&mut app);
    assert!(!ask(&app, Some(ghost)));
}

#[cfg(feature = "water")]
#[test]
fn stays_out_of_deep_water() {
    let mut app = app(PhysicsPlugin::three_d());
    block(&mut app, [0.0, -2.5, 0.0], [40.0, 1.0, 40.0]);
    // Two shores and a bank between them.
    for x in [-12.0, 12.0] {
        block(&mut app, [x, -1.0, 0.0], [8.0, 2.0, 30.0]);
    }
    block(&mut app, [0.0, -1.25, 12.0], [18.0, 1.5, 3.0]);
    let sea = quasar_components::Water::sea();
    app.world_mut().spawn((sea, Transform::default()));
    let walker = agent(&mut app, [-12.0, 0.0, 0.0], [12.0, 0.0, 0.0]);
    app.world_mut()
        .get_mut::<Agent>(walker)
        .unwrap()
        .step_height = 0.6;
    arrive(&mut app, walker, 1500, |_, at| {
        assert!(at.y > -0.7, "it swims at {at}");
    });
}

#[test]
fn a_level_that_never_ran_can_be_walked_and_made_into_a_mesh() {
    let build = || {
        let mut app = three();
        block(&mut app, [0.0, 1.5, 0.0], [1.0, 3.0, 8.0]);
        // A floor above, on something that is turned and moved.
        let parent = Transform::from_xyz(10.0, 3.0, 0.0);
        let parent = parent.with_rotation(Quat::from_rotation_y(0.5));
        let parent = app.world_mut().spawn(parent).id();
        let floor = Collider::cuboid(6.0, 0.5, 6.0);
        let child = app.world_mut().spawn((floor, Transform::default())).id();
        app.world_mut().entity_mut(parent).add_child(child);
        app
    };
    let agent = Agent::default();
    let mut still = build();
    let known = Navigation::look_at(still.world_mut(), InLevel::MAIN).unwrap();
    let (from, to) = ([-4.0, 0.0, 0.0], [4.0, 0.0, 0.0]);
    let (way, there) = known.find_path(&agent, None, from, to).unwrap();
    assert!(there && way.len() > 2, "{way:?}");
    let mesh = |known: &Navigation| {
        let all = known.mesh(&agent, None, Vec3::NEG_INFINITY, Vec3::INFINITY);
        all.unwrap()
    };
    let made = mesh(&known);
    assert!(made.nearest([10.0, 3.25, 0.0], 0.3).is_some());
    assert!(made.nearest([0.0; 3], 0.5).is_none());
    let on_mesh = made.find_path(from, to, SearchOptions::default()).unwrap();
    assert!(on_mesh.len() > 2, "{on_mesh:?}");

    let mut running = build();
    self::agent(&mut running, from, to);
    tick(&mut running);
    tick(&mut running);
    let known = running.world().resource::<Navigation>();
    assert_eq!(mesh(known).vertices(), made.vertices());

    // It is looked at anew every time.
    block(&mut still, [10.0, 4.0, 0.0], [6.0, 2.0, 6.0]);
    let known = Navigation::look_at(still.world_mut(), InLevel::MAIN).unwrap();
    assert!(mesh(&known).nearest([10.0, 3.25, 0.0], 0.5).is_none());
}

#[test]
fn links_lead_where_no_ground_does() {
    #[derive(Resource, Default)]
    struct Heard(Vec<(&'static str, Entity)>);
    let mut app = three();
    // Another floor behind a gap, and higher.
    block(&mut app, [45.0, 1.5, 0.0], [40.0, 1.0, 40.0]);
    app.init_resource::<Heard>();
    app.world_mut()
        .add_observer(|on: On<LinkReached>, mut heard: ResMut<Heard>| {
            heard.0.push(("reached", on.link));
        });
    app.world_mut()
        .add_observer(|on: On<LinkLeft>, mut heard: ResMut<Heard>| {
            heard
                .0
                .push((if on.crossed { "crossed" } else { "left" }, on.link));
        });
    let jump = NavLink {
        kind: "jump".into(),
        waits: true,
        ..NavLink::to([8.0, 2.0, 0.0])
    };
    let place = Transform::from_xyz(19.0, 0.0, 0.0);
    let link = app.world_mut().spawn((jump, place)).id();
    let e = agent(&mut app, [10.0, 0.0, 0.0], [35.0, 2.0, 0.0]);
    (0..120).for_each(|_| tick(&mut app));
    assert_eq!(status(&app, e), AgentStatus::Unreachable);
    app.world_mut().get_mut::<Agent>(e).unwrap().links = vec!["swim".into(), "jump".into()];
    (0..120).for_each(|_| tick(&mut app));
    let state = app.world().get::<AgentState>(e).unwrap();
    let on = state.crossing.unwrap();
    assert!(on.waits && on.link == link && state.status == AgentStatus::Moving);
    assert_eq!(app.world().resource::<Heard>().0, [("reached", link)]);
    let mut navigation = app.world_mut().resource_mut::<Navigation>();
    navigation.cross(e);
    let mut highest = 0.0f32;
    arrive(&mut app, e, 200, |_, at| highest = highest.max(at.y));
    assert!((highest - 2.0).abs() < 0.05, "{highest}");
    assert_eq!(
        app.world().resource::<Heard>().0,
        [("reached", link), ("crossed", link)]
    );
    // Locked, there is no way back.
    app.world_mut().get_mut::<NavLink>(link).unwrap().enabled = false;
    app.world_mut().get_mut::<Agent>(e).unwrap().go_to([0.0; 3]);
    (0..120).for_each(|_| tick(&mut app));
    assert_eq!(status(&app, e), AgentStatus::Unreachable);
}

#[test]
fn characters_step_off_a_ledge_and_only_down() {
    let mut app = three();
    block(&mut app, [10.0, 1.0, 0.0], [6.0, 2.0, 6.0]);
    let ledge = NavLink {
        both_ways: false,
        ..NavLink::to([-1.5, -2.0, 0.0])
    };
    let place = Transform::from_xyz(7.4, 2.0, 0.0);
    app.world_mut().spawn((ledge, place));
    let e = agent(&mut app, [10.0, 2.92, 0.0], [0.0, 0.0, 0.0]);
    app.world_mut()
        .entity_mut(e)
        .insert((Collider::capsule(0.4, 1.8), Character::default()));
    arrive(&mut app, e, 300, |_, _| {});
    assert!(place_y(&app, e) < 1.0);
    app.world_mut()
        .get_mut::<Agent>(e)
        .unwrap()
        .go_to([10.0, 2.0, 0.0]);
    (0..100).for_each(|_| tick(&mut app));
    assert_eq!(status(&app, e), AgentStatus::Unreachable);
}

fn place_y(app: &App, e: Entity) -> f32 {
    place(app, e).y
}

#[test]
fn links_come_from_scene_files() {
    let text = r#"{"to": [0, 3, 1], "kind": "ladder", "both_ways": false, "cost": 6}"#;
    let link: NavLink = serde_json::from_str(text).unwrap();
    assert!(link.enabled && !link.waits);
    let again = serde_json::from_str(&serde_json::to_string(&link).unwrap()).unwrap();
    assert_eq!(link, again);
}
