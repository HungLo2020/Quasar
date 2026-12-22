//! Agents finding their way in worlds seen from the side.
#![cfg(all(feature = "navigation", feature = "tilemap", feature = "physics-2d"))]
use quasar_components::position::{STEP, set_origin};
use quasar_components::{AssetRoot, ComponentsPlugin, InLevel, Origins, Transform};
use quasar_math::{DVec3, Vec3};
use quasar_runtime::prelude::*;
use quasar_systems::navigation::*;
use quasar_systems::physics::*;
use quasar_systems::tilemap::*;
use std::time::Duration;

const TALL: f32 = 1.6;

/// `#` stone, `-` a platform, `H` a ladder. The first row is at the top, from
/// 0 down.
fn game(rows: &[&str]) -> (App, Entity) {
    let (wide, high) = (rows[0].len(), rows.len());
    let number = |b| "#-H".find(char::from(b)).map_or(0, |i| i + 1);
    let cells: Vec<usize> = rows.iter().flat_map(|r| r.bytes()).map(number).collect();
    let is = |name: &str| serde_json::json!({"properties": [{"name": name, "type": "bool", "value": true}]});
    let map = serde_json::json!({
        "quasar_version": 1, "tile_width": 8, "tile_height": 8, "infinite": true,
        "width": wide, "height": high,
        "tilesets": [{
            "first_gid": 1, "name": "t", "image": "t.png", "image_width": 24,
            "image_height": 8, "tile_width": 8, "tile_height": 8, "columns": 3, "tile_count": 3,
            "tiles": {"0": is("solid"), "1": is("platform"), "2": is("climb")}
        }],
        "layers": [{"id": 1, "name": "l", "content": {"kind": "tiles", "chunks":
            [{"x": 0, "y": 0, "width": wide, "height": high, "cells": cells}]}}]
    });
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("m.tilemap.json"), map.to_string()).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot(folder.path().into()));
    app.add_plugins((
        ComponentsPlugin::default(),
        PhysicsPlugin::two_d(),
        NavigationPlugin,
    ));
    // So that the tests don't depend on how busy the computer is.
    app.insert_resource(NavigationSettings {
        fixed_delay: 1,
        ..Default::default()
    });
    let map = (TileMap::new("m.tilemap.json"), Collider::default());
    let map = app.world_mut().spawn(map).id();
    app.startup();
    app.frame(Duration::from_millis(50));
    (app, map)
}

fn creature(app: &mut App, x: f32, feet: f32, change: impl FnOnce(&mut Agent)) -> Entity {
    let mut agent = Agent {
        radius: 0.35,
        height: TALL,
        speed: 4.0,
        jump: 7.5,
        stop_distance: 0.2,
        ..Default::default()
    };
    change(&mut agent);
    app.world_mut()
        .spawn((
            agent,
            Character::default(),
            Collider::capsule(0.35, TALL),
            Transform::from_xyz(x, feet + TALL / 2.0, 0.0),
        ))
        .id()
}

fn feet(app: &App, e: Entity) -> Vec3 {
    app.world().get::<Transform>(e).unwrap().translation - Vec3::Y * (TALL / 2.0)
}

fn status(app: &App, e: Entity) -> AgentStatus {
    app.world().get::<AgentState>(e).unwrap().status
}

fn run(app: &mut App, ticks: usize) {
    for _ in 0..ticks {
        app.frame(Duration::from_millis(50));
    }
}

#[track_caller]
fn arrives(app: &mut App, e: Entity, seconds: usize, at: [f32; 2]) {
    for _ in 0..seconds * 20 {
        run(app, 1);
        if status(app, e) == AgentStatus::Arrived {
            let feet = feet(app, e);
            let off = (feet - Vec3::new(at[0], at[1], 0.0)).abs();
            assert!(off.x < 0.3 && off.y < 0.1, "{feet}");
            return;
        }
    }
    panic!("{:?} at {}", status(app, e), feet(app, e));
}

const LEDGES: [&str; 11] = [
    "#......................#",
    "#......................#",
    "#..................---.#",
    "#......................#",
    "#...............##.....#",
    "#...............##.....#",
    "#.........##....##.....#",
    "#####...####....##...###",
    "#####...####....##...###",
    "#####...####....##...###",
    "#...#...#..#....##...#.#",
];

#[test]
fn it_follows_a_player_over_gaps_and_up_ledges() {
    let (mut app, _) = game(&LEDGES);
    let player = app
        .world_mut()
        .spawn((Name::new("player"), Transform::from_xyz(20.5, -1.2, 0.0)))
        .id();
    let hunter = creature(&mut app, 2.5, -7.0, |a| a.follow("player"));
    arrives(&mut app, hunter, 15, [20.5, -2.0]);
    // Back over the same ground, while it is on its way.
    let to = Transform::from_xyz(2.5, -6.0, 0.0);
    *app.world_mut().get_mut::<Transform>(player).unwrap() = to;
    arrives(&mut app, hunter, 15, [2.5, -7.0]);
}

/// Also in mid-air: all numbers change, but not where anything is.
#[test]
fn it_does_not_notice_that_the_origin_moves() {
    let way = |moves: bool| {
        let (mut app, _) = game(&LEDGES);
        let hunter = creature(&mut app, 2.5, -7.0, |a| a.go_to([20.5, -2.0, 0.0]));
        let mut way = Vec::new();
        for i in 0..300 {
            if moves && i % 9 == 4 {
                let to = DVec3::new(f64::from(i % 5) - 2.0, 0.0, 0.0) * STEP;
                set_origin(app.world_mut(), InLevel::MAIN, to);
            }
            run(&mut app, 1);
            let origins = app.world().resource::<Origins>();
            way.push(origins.to_world(InLevel::MAIN, feet(&app, hunter)));
            if status(&app, hunter) == AgentStatus::Arrived {
                return way;
            }
        }
        panic!("it is at {:?}", way.last());
    };
    let (still, moved) = (way(false), way(true));
    for (i, pair) in moved.windows(2).enumerate() {
        assert!(pair[0].distance(pair[1]) < 0.8, "tick {i}: {pair:?}");
    }
    assert!(
        moved.len() < still.len() * 3 / 2,
        "{} {}",
        moved.len(),
        still.len()
    );
}

#[test]
fn it_only_goes_where_it_can() {
    let rows = [
        "..................",
        "...............###",
        "..................",
        "..................",
        "........###.......",
        "........###.......",
        "##################",
    ];
    // Two high is fine, three more is not.
    let (mut app, _) = game(&rows);
    let jumps = creature(&mut app, 2.5, -6.0, |a| a.go_to([9.5, -3.5, 0.0]));
    arrives(&mut app, jumps, 8, [9.5, -4.0]);
    app.world_mut()
        .get_mut::<Agent>(jumps)
        .unwrap()
        .go_to([16.5, -0.5, 0.0]);
    let mut highest = f32::MIN;
    for _ in 0..200 {
        run(&mut app, 1);
        highest = highest.max(feet(&app, jumps).y);
    }
    assert_eq!(status(&app, jumps), AgentStatus::Unreachable);
    // It does not hop about where that doesn't help.
    assert!(highest < -1.0, "{highest}");
    // One that can't jump stays below.
    let walks = creature(&mut app, 2.5, -6.0, |a| {
        a.jump = 0.0;
        a.go_to([9.5, -3.5, 0.0]);
    });
    run(&mut app, 100);
    assert_eq!(status(&app, walks), AgentStatus::Unreachable);
    assert!((feet(&app, walks).y - -6.0).abs() < 0.1);
}

#[test]
fn it_minds_how_deep_it_falls() {
    let rows = [
        "...............", //
        "...............",
        "####...........",
        "...............",
        "...............",
        "...............",
        "...............",
        "###############",
    ];
    let (mut app, _) = game(&rows);
    let careful = creature(&mut app, 1.5, -2.0, |a| {
        a.max_drop = 4.0;
        a.go_to([10.5, -7.0, 0.0]);
    });
    run(&mut app, 100);
    assert_eq!(status(&app, careful), AgentStatus::Unreachable);
    assert!((feet(&app, careful).y - -2.0).abs() < 0.1);
    app.world_mut().get_mut::<Agent>(careful).unwrap().max_drop = 6.0;
    arrives(&mut app, careful, 10, [10.5, -7.0]);
}

#[test]
fn it_takes_ladders_and_steps_off_half_way() {
    let rows = [
        "........H.......",
        "........H.......",
        "........H.......",
        "....####H.......",
        "........H.......",
        "........H.......",
        "........H.......",
        "........H.......",
        "........H.......",
        "........H.......",
        "################",
    ];
    let (mut app, _) = game(&rows);
    let climber = creature(&mut app, 13.5, -10.0, |a| {
        a.climb = 3.0;
        a.max_drop = 2.0;
        a.go_to([5.5, -2.5, 0.0]);
    });
    arrives(&mut app, climber, 15, [5.5, -3.0]);
    // Down again: too deep to fall, so it steps over onto the ladder.
    app.world_mut()
        .get_mut::<Agent>(climber)
        .unwrap()
        .go_to([2.5, -10.0, 0.0]);
    let mut fastest: f32 = 0.0;
    for _ in 0..200 {
        run(&mut app, 1);
        let state = app.world().get::<CharacterState>(climber).unwrap();
        fastest = fastest.min(state.rise);
    }
    assert_eq!(
        status(&app, climber),
        AgentStatus::Arrived,
        "{}",
        feet(&app, climber)
    );
    assert!(fastest > -4.0, "it fell: {fastest}");
}

#[test]
fn it_finds_another_way_when_the_world_changes() {
    let rows = [
        "....................",
        "....................",
        "#..................#",
        "####............####",
        "####............####",
        "####------------####",
        "####............####",
        "####............####",
        "####............####",
        "####################",
    ];
    let (mut app, map) = game(&rows);
    let agent = creature(&mut app, 1.5, -3.0, |a| a.go_to([18.5, -3.0, 0.0]));
    run(&mut app, 25);
    // Someone digs the bridge away under it. It can't get out of the pit.
    let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
    for x in 4..16 {
        grid.set_tile(0, x, 5, 0).unwrap();
    }
    run(&mut app, 100);
    assert_eq!(status(&app, agent), AgentStatus::Unreachable);
    assert!((feet(&app, agent).y - -9.0).abs() < 0.1);
    // Until someone builds steps.
    let mut grid = app.world_mut().get_mut::<TileGrid>(map).unwrap();
    for (x, y) in [(13, 8), (13, 7), (12, 8), (12, 7), (12, 6), (12, 5)] {
        grid.set_tile(0, x, y, 1).unwrap();
    }
    arrives(&mut app, agent, 12, [18.5, -3.0]);
}

#[test]
fn it_walks_over_plain_colliders_and_what_flies_goes_straight() {
    let mut app = App::new();
    app.add_plugins((
        ComponentsPlugin::default(),
        PhysicsPlugin::two_d(),
        NavigationPlugin,
    ));
    app.insert_resource(NavigationSettings {
        fixed_delay: 1,
        ..Default::default()
    });
    let block = |app: &mut App, at: [f32; 2], size: [f32; 2], turn: f32| {
        app.world_mut().spawn((
            Collider::rectangle(size[0], size[1]),
            Transform::from_xyz(at[0], at[1], 0.0)
                .with_rotation(quasar_math::Quat::from_rotation_z(turn.to_radians())),
        ));
    };
    block(&mut app, [0.0, -0.5], [30.0, 1.0], 0.0);
    // A ramp up to a box, and one more box after a gap.
    block(&mut app, [-2.0, 0.2], [6.0, 1.0], 25.0);
    block(&mut app, [3.0, 0.75], [4.8, 1.9], 0.0);
    block(&mut app, [8.5, 1.0], [2.0, 2.0], 0.0);
    let walker = creature(&mut app, -8.0, 0.0, |a| a.go_to([8.5, 2.5, 0.0]));
    let bat = creature(&mut app, -8.0, 4.0, |a| a.go_to([8.0, 5.0, 0.0]));
    app.world_mut().get_mut::<Character>(bat).unwrap().gravity = 0.0;
    app.startup();
    run(&mut app, 200);
    assert_eq!(
        status(&app, walker),
        AgentStatus::Arrived,
        "{}",
        feet(&app, walker)
    );
    assert!((feet(&app, walker).y - 2.0).abs() < 0.1);
    assert_eq!(status(&app, bat), AgentStatus::Arrived);
    assert!(app.world().resource::<Navigation>().problems().is_empty());
}
