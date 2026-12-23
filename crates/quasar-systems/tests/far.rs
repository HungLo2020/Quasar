//! Places a long way out are as good as the middle.
use quasar_components::level::first_called;
use quasar_components::position::{STEP, Synced, set_origin};
use quasar_components::voxel::{VoxelViewer, VoxelWorld};
use quasar_components::{
    Agent, AgentState, AgentStatus, AgentTarget, AssetRoot, ComponentsPlugin, GlobalTransform,
    InLevel, Level, MovingOrigin, Origins, Persistent, Transform, WorldPosition,
};
use quasar_ecs::prelude::*;
use quasar_math::{DVec3, IVec3, Vec3};
use quasar_runtime::{App, Extract, TimeSource};
use quasar_scene::Scene;
use quasar_systems::navigation::{NavigationPlugin, NavigationSettings};
use quasar_systems::particles::{ParticleEffect, ParticlePlugin, ParticleState, Particles};
use quasar_systems::physics::*;
use quasar_systems::saves::{SavesPlugin, load_now, save_now};
use quasar_systems::scenes::{Scenes, ScenesPlugin, open_now};
use quasar_systems::voxel::{CellSpace, VoxelPlugin, Voxels};
use std::time::Duration;

const BLOCKS: &str = "[[block]]\nname = \"stone\"\ncolor = \"#808080\"\n";

/// Where the player starts in these tests, besides the middle.
const FAR: [DVec3; 2] = [
    DVec3::new(1.0e9 * 1.024, 0.0, -2.0e9 * 1.024),
    DVec3::new(-5.0e6 * 1.024, 0.0, 1024.0),
];

fn app() -> App {
    let mut app = App::new();
    app.set_time_source(TimeSource::Fixed(Duration::from_millis(50)));
    app.add_plugins((
        ComponentsPlugin,
        PhysicsPlugin::three_d(),
        NavigationPlugin,
        ParticlePlugin,
    ));
    app.insert_resource(NavigationSettings {
        fixed_delay: 1,
        ..Default::default()
    });
    app
}

fn at(app: &App, e: Entity) -> Vec3 {
    app.world().get::<Transform>(e).unwrap().translation
}

/// Where it really is.
fn place(app: &App, e: Entity) -> DVec3 {
    let level = *app.world().get::<InLevel>(e).unwrap();
    let origins = app.world().resource::<Origins>();
    origins.to_world(
        level,
        app.world().get::<GlobalTransform>(e).unwrap().translation(),
    )
}

fn origin(app: &App) -> DVec3 {
    app.world().resource::<Origins>().of(InLevel::MAIN)
}

fn body(app: &mut App, size: [f32; 3], at: DVec3, more: impl Bundle) -> Entity {
    let shape = Collider::cuboid(size[0], size[1], size[2]);
    app.world_mut().spawn((shape, WorldPosition(at), more)).id()
}

#[test]
fn walking_and_falling_are_the_same_everywhere() {
    let play = |start: DVec3| {
        let mut app = app();
        body(&mut app, [60.0, 1.0, 60.0], start - DVec3::Y * 0.5, ());
        body(
            &mut app,
            [4.0, 0.3, 4.0],
            start + DVec3::new(6.0, 0.15, 0.0),
            (),
        );
        let things: Vec<Entity> = (0..5)
            .map(|i| {
                let at = start + DVec3::new(0.125 * f64::from(i), 1.0 + f64::from(i), 3.0);
                body(&mut app, [0.9; 3], at, Body::default())
            })
            .collect();
        let player = app
            .world_mut()
            .spawn((
                Character {
                    walk: Vec3::new(3.0, 0.0, 0.1),
                    ..Default::default()
                },
                Collider::capsule(0.3, 1.8),
                WorldPosition(start + DVec3::Y * 0.95),
                MovingOrigin::default(),
            ))
            .id();
        let mut all = Vec::new();
        for _ in 0..100 {
            app.run_ticks(1);
            all.extend(things.iter().chain([&player]).map(|e| at(&app, *e)));
        }
        assert_eq!(origin(&app), start);
        let end = place(&app, player) - start;
        assert!(end.x > 10.0, "{end}");
        all
    };
    let middle = play(DVec3::ZERO);
    for far in FAR {
        // Not one bit is different.
        assert!(play(far) == middle, "{far} is different");
    }
}

#[test]
fn blocks_are_the_same_everywhere() {
    let play = |start: DVec3| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("blocks.toml"), BLOCKS).unwrap();
        let mut app = app();
        app.insert_resource(AssetRoot::folder(dir.path()));
        app.add_plugins(VoxelPlugin);
        let blocks = VoxelWorld {
            distance: 3,
            ..VoxelWorld::new("blocks.toml")
        };
        let blocks = app.world_mut().spawn((blocks, Transform::IDENTITY)).id();
        let player = app
            .world_mut()
            .spawn((
                Character::default(),
                Collider::capsule(0.3, 1.8),
                WorldPosition(start + DVec3::new(0.5, 0.95, 0.5)),
                MovingOrigin::default(),
                VoxelViewer::default(),
            ))
            .id();
        app.run_ticks(2);
        assert_eq!(origin(&app), start);
        let first = start.as_ivec3();
        let mut voxels = app.world_mut().get_mut::<Voxels>(blocks).unwrap();
        // A wall with a hole in it, which only blocks of the right place
        // make.
        voxels
            .fill(
                first + IVec3::new(5, 0, -4),
                first + IVec3::new(5, 3, 4),
                "stone",
            )
            .unwrap();
        voxels.remove(first + IVec3::new(5, 1, 0));
        voxels.remove(first + IVec3::new(5, 0, 0));
        let mut character = app.world_mut().get_mut::<Character>(player).unwrap();
        character.walk = Vec3::new(4.0, 0.0, 0.0);
        let mut all = Vec::new();
        for _ in 0..60 {
            app.run_ticks(1);
            all.push(at(&app, player));
        }
        assert!(all.last().unwrap().x > 10.0, "{:?}", all.last());
        // What is looked at.
        let space = CellSpace::of(app.world().get::<GlobalTransform>(blocks).unwrap());
        let voxels = app.world().get::<Voxels>(blocks).unwrap();
        let eye = Vec3::new(10.3, 1.6, 0.4);
        let hit = space.raycast(voxels, eye, Vec3::new(-1.0, 0.3, 0.0), 20.0, |b| b != 0);
        let hit = hit.unwrap();
        assert_eq!(hit.voxel - first, IVec3::new(5, 2, 0));
        assert_eq!(space.cell_at(eye) - first, IVec3::new(10, 1, 0));
        let back = space.corner_of(hit.voxel);
        assert_eq!(back, Vec3::new(5.0, 2.0, 0.0));
        (all, hit.t)
    };
    let middle = play(DVec3::ZERO);
    for far in FAR {
        assert!(play(far) == middle, "{far} is different");
    }
}

/// A long walk out and back.
#[test]
fn nothing_drifts_however_far_the_player_goes() {
    let mut app = app();
    body(&mut app, [60.0, 1.0, 60.0], DVec3::Y * -0.5, ());
    let tower: Vec<Entity> = (0..4)
        .map(|i| {
            let at = Transform::from_xyz(0.1, 0.45 + 0.9 * i as f32, 3.0);
            let shape = Collider::cuboid(0.9, 0.9, 0.9);
            app.world_mut().spawn((Body::default(), shape, at)).id()
        })
        .collect();
    let lamp = app
        .world_mut()
        .spawn((Transform::from_xyz(0.1, 0.2, 0.3), ChildOf(tower[3])))
        .id();
    app.run_ticks(80);
    let before: Vec<DVec3> = tower
        .iter()
        .chain([&lamp])
        .map(|e| place(&app, *e))
        .collect();
    let player = app
        .world_mut()
        .spawn((Transform::IDENTITY, MovingOrigin::default()))
        .id();
    let mut moved = 0;
    for step in [777.7f32, -777.7] {
        for _ in 0..3000 {
            let last = origin(&app);
            let mut t = app.world_mut().get_mut::<Transform>(player).unwrap();
            t.translation.x += step;
            t.translation.z -= step / 3.0;
            app.run_ticks(1);
            moved += u32::from(last != origin(&app));
            assert!(at(&app, player).abs().max_element() < 4000.0);
        }
        // Out there the tower is still where it was.
        for (e, was) in tower.iter().zip(&before) {
            let now = app.world().get::<WorldPosition>(*e).unwrap().0;
            assert!((now - was).length() < 1e-3, "{now} {was}");
        }
    }
    assert!(moved > 1000);
    assert!(
        place(&app, player).length() < 1.0,
        "{}",
        place(&app, player)
    );
    set_origin(app.world_mut(), InLevel::MAIN, DVec3::ZERO);
    app.run_ticks(1);
    for (e, was) in tower.iter().chain([&lamp]).zip(&before) {
        let now = place(&app, *e);
        assert!((now - was).length() < 1e-3, "{now} {was}");
    }
}

#[test]
fn who_walks_across_a_move_does_not_notice() {
    let mut app = app();
    body(&mut app, [80.0, 1.0, 80.0], DVec3::Y * -0.5, ());
    body(&mut app, [1.0, 2.0, 20.0], DVec3::new(0.0, 1.0, 0.0), ());
    let mut agent = Agent {
        stop_distance: 0.1,
        ..Default::default()
    };
    agent.go_to([8.0, 0.0, 0.0]);
    let walker = app
        .world_mut()
        .spawn((agent, Transform::from_xyz(-8.0, 0.0, 0.0)))
        .id();
    let smoke = ParticleEffect {
        rate: 20.0,
        life: [3.0; 2],
        ..Default::default()
    };
    let smoke = app
        .world_mut()
        .spawn((Particles::from(smoke), Transform::from_xyz(3.0, 1.0, 3.0)))
        .id();
    app.run_ticks(1);
    let mut last = place(&app, walker);
    for i in 0..600 {
        if i % 7 == 3 {
            // Never more than a few kilometres: that much a `Transform` of
            // someone nobody looks at must take.
            let to = DVec3::new(f64::from(i % 5) - 2.0, 0.0, f64::from(i % 3) - 1.0) * STEP;
            set_origin(app.world_mut(), InLevel::MAIN, to);
        }
        app.frame(Duration::from_millis(50));
        app.world_mut().run_schedule(Extract);
        let now = place(&app, walker);
        assert!((now - last).length() < 0.5, "tick {i}: {last} to {now}");
        last = now;
        let from = origin(&app);
        let state = app.world().get::<ParticleState>(smoke).unwrap();
        for p in state.0.clouds().iter().flat_map(|p| &p.live) {
            let from_smoke = from + p.at.as_dvec3() - DVec3::new(3.0, 1.0, 3.0);
            assert!(from_smoke.length() < 20.0, "tick {i}: {from_smoke}");
        }
        if app.world().get::<AgentState>(walker).unwrap().status == AgentStatus::Arrived {
            assert!((now - DVec3::new(8.0, 0.0, 0.0)).length() < 0.3, "{now}");
            assert!(i > 60);
            return;
        }
    }
    panic!("it is at {last}");
}

#[test]
fn games_that_do_not_use_it_have_none_of_it() {
    let mut app = app();
    let e = app
        .world_mut()
        .spawn(Transform::from_xyz(9e6, 0.0, 0.0))
        .id();
    app.run_ticks(5);
    assert_eq!(origin(&app), DVec3::ZERO);
    let world = app.world_mut();
    assert_eq!(world.query::<&WorldPosition>().iter(world).count(), 0);
    assert_eq!(world.query::<&Synced>().iter(world).count(), 0);
    assert_eq!(at(&app, e).x, 9e6);
}

#[test]
fn every_level_has_an_origin_of_its_own() {
    let mut app = app();
    let space = app.world_mut().spawn(Level::new("space")).id();
    let house = app
        .world_mut()
        .spawn(Transform::from_xyz(5.0, 0.0, 0.0))
        .id();
    let far = DVec3::new(4.0e8, 0.0, 0.0);
    let ship = app
        .world_mut()
        .spawn((WorldPosition(far), MovingOrigin::default(), ChildOf(space)))
        .id();
    app.run_ticks(2);
    let level = InLevel::new(space);
    assert!((app.world().resource::<Origins>().of(level) - far).length() < STEP);
    assert_eq!(place(&app, ship), far);
    assert_eq!(origin(&app), DVec3::ZERO);
    assert_eq!(at(&app, house), Vec3::new(5.0, 0.0, 0.0));

    // What gets on board of something counts from that, and is in the right
    // place when it leaves.
    let guest = Transform::from_xyz(0.0, 2.0, 0.0);
    let guest = app
        .world_mut()
        .spawn((guest, WorldPosition(far), ChildOf(ship)))
        .id();
    app.run_ticks(1);
    app.world_mut()
        .get_mut::<Transform>(guest)
        .unwrap()
        .translation = Vec3::Y * 2.0;
    app.run_ticks(1);
    assert_eq!(place(&app, guest), far + DVec3::Y * 2.0);
    let shown = app
        .world()
        .get::<GlobalTransform>(guest)
        .unwrap()
        .translation();
    app.world_mut()
        .entity_mut(guest)
        .insert((ChildOf(space), Transform::from_translation(shown)));
    app.run_ticks(1);
    assert_eq!(
        app.world().get::<WorldPosition>(guest).unwrap().0,
        far + DVec3::Y * 2.0
    );
}

#[test]
fn scenes_and_saves_say_where_things_are_in_the_world() {
    let folder = tempfile::tempdir().unwrap();
    let far = DVec3::new(3.0e8, 12.0, 0.25);
    let game = || {
        let mut app = app();
        app.add_plugins((ScenesPlugin::default(), SavesPlugin::new(folder.path())));
        let mut scenes = app.world_mut().resource_mut::<Scenes>();
        let station = Scene::builder("station")
            .node("player", |n| {
                n.component("WorldPosition", serde_json::json!([far.x, far.y, far.z]))
                    .component("MovingOrigin", serde_json::json!({}))
                    .component("Persistent", serde_json::json!(null))
            })
            .node("home", |n| {
                n.component(
                    "Transform",
                    serde_json::json!({"translation": [1.0, 2.0, 3.0]}),
                )
            });
        scenes.define("station", station.build());
        scenes.define("menu", Scene::builder("menu").build());
        app
    };
    let mut app = game();
    open_now(app.world_mut(), "station").unwrap();
    app.run_ticks(2);
    let find = |app: &mut App| {
        let world = app.world_mut();
        let mut all = world.query_filtered::<Entity, With<MovingOrigin>>();
        all.single(world).unwrap()
    };
    let player = find(&mut app);
    assert!(at(&app, player).length() < STEP as f32);
    assert_eq!(place(&app, player), far);
    // It walks on, and drops something.
    app.world_mut()
        .get_mut::<Transform>(player)
        .unwrap()
        .translation
        .y += 0.5;
    let mut walker = Agent::default();
    walker.go_to((at(&app, player) + Vec3::X * 7.0).to_array());
    let near = Transform::from_translation(at(&app, player) + Vec3::X);
    app.world_mut()
        .spawn((Persistent, Name::new("drop"), near, walker));
    app.run_ticks(1);
    app.world_mut()
        .resource_mut::<quasar_systems::saves::Saves>()
        .start("one", "One");
    save_now(app.world_mut()).unwrap();
    drop(app);

    let mut app = game();
    // Being somewhere else first makes no difference.
    let spawned = app
        .world_mut()
        .spawn((WorldPosition(DVec3::splat(-7.0e8)), MovingOrigin::default()))
        .id();
    app.run_ticks(2);
    app.world_mut().despawn(spawned);
    load_now(app.world_mut(), "one").unwrap();
    app.run_ticks(1);
    let player = find(&mut app);
    assert_eq!(place(&app, player), far + DVec3::Y * 0.5);
    let world = app.world_mut();
    let mut dropped = world.query::<(Entity, &Agent, &Name)>();
    let (dropped, agent, _) = dropped.single(world).unwrap();
    let AgentTarget::Place { at: to } = agent.target else {
        panic!("{agent:?}");
    };
    assert_eq!(place(&app, dropped), far + DVec3::new(1.0, 0.5, 0.0));
    let to = app
        .world()
        .resource::<Origins>()
        .to_world(InLevel::MAIN, to.into());
    assert_eq!(to, far + DVec3::new(7.0, 0.5, 0.0));

    // The next game starts where its scene says.
    open_now(app.world_mut(), "menu").unwrap();
    assert_eq!(origin(&app), DVec3::ZERO);
}

/// Levels of one name are one place to saves: what was in any of them comes
/// back into the first, however they are grouped by then.
#[test]
fn groups_of_a_place_are_saved_as_one() {
    let folder = tempfile::tempdir().unwrap();
    let game = |beyond: Option<f32>| {
        let mut app = app();
        app.add_plugins((ScenesPlugin::default(), SavesPlugin::new(folder.path())));
        app.world_mut()
            .resource_mut::<quasar_systems::saves::Sleepers>()
            .beyond = beyond;
        let sea = Scene::builder("world").node("sea", |n| {
            n.component("Transform", serde_json::json!({}))
                .component("Level", serde_json::json!({"name": "sea"}))
        });
        let mut scenes = app.world_mut().resource_mut::<Scenes>();
        scenes.define("world", sea.build());
        app
    };
    let level = |app: &mut App, name: &str, order: i32, x: f64| {
        let level = Level::new(name).with_order(order);
        let level = InLevel::new(app.world_mut().spawn(level).id());
        set_origin(app.world_mut(), level, DVec3::new(x, 0.0, 0.0));
        level
    };
    let the_sea = |app: &mut App| {
        let sea = first_called(app.world_mut(), "sea").unwrap();
        InLevel::new(sea)
    };
    let named = |app: &mut App| {
        let world = app.world_mut();
        let mut all = world.query::<(Entity, &Name, &InLevel)>();
        let all = all.iter(world);
        let mut all: Vec<_> = all.map(|(e, n, l)| (n.to_string(), e, *l)).collect();
        all.sort();
        let of = |(n, e, l): (String, Entity, InLevel)| (n, place(app, e).x, l);
        all.into_iter().map(of).collect::<Vec<_>>()
    };
    for beyond in [None, Some(200.0)] {
        let mut app = game(beyond);
        open_now(app.world_mut(), "world").unwrap();
        let sea = the_sea(&mut app);
        let main_group = level(&mut app, "", 1, 9000.0);
        let group = level(&mut app, "sea", 1, 5000.0);
        let mut put = |name: &'static str, level: InLevel, x: f32| {
            let thing = (
                Name::new(name),
                Persistent,
                Transform::from_xyz(x, 0.0, 0.0),
            );
            let mut thing = app.world_mut().spawn(thing);
            if let Some(level) = level.entity() {
                thing.insert(ChildOf(level));
            }
        };
        put("a", InLevel::MAIN, 1.0);
        put("b", main_group, 2.0);
        put("c", sea, 3.0);
        put("d", group, 4.0);
        app.world_mut()
            .resource_mut::<quasar_systems::saves::Saves>()
            .start("one", "One");
        app.run_ticks(2);
        let sleep = named(&mut app).is_empty();
        assert_eq!(sleep, beyond.is_some());
        save_now(app.world_mut()).unwrap();
        drop(app);

        let mut app = game(beyond);
        load_now(app.world_mut(), "one").unwrap();
        let sea = the_sea(&mut app);
        app.run_ticks(1);
        if beyond.is_some() {
            assert!(named(&mut app).is_empty());
            // Someone looks at each from a group of their own.
            for (name, x) in [("", 9000.0), ("sea", 5000.0), ("sea", 0.0), ("", 0.0)] {
                let group = level(&mut app, name, 5, x + 64.0);
                let eye = (VoxelViewer::default(), ChildOf(group.entity().unwrap()));
                let eye = (eye, Transform::from_xyz(-64.0, 0.0, 0.0));
                app.world_mut().spawn(eye);
            }
            app.run_ticks(3);
        }
        let main = InLevel::MAIN;
        let expected = [
            ("a", 1.0, main),
            ("b", 9002.0, main),
            ("c", 3.0, sea),
            ("d", 5004.0, sea),
        ];
        let expected = expected.map(|(n, x, l)| (n.to_owned(), x, l));
        assert_eq!(named(&mut app), expected, "{beyond:?}");
    }
}
