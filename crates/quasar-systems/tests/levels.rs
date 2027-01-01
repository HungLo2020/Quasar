//! Several levels at once: what is in one never meets what is in another.
use quasar_components::level::move_to_level;
use quasar_components::{
    AssetRoot, Camera, ComponentsPlugin, InLevel, KeepsAwake, Level, LevelCommands, Levels,
    Transform, VoxelWorld,
};
use quasar_math::{IVec3, Vec3};
use quasar_runtime::prelude::*;
use quasar_systems::navigation::{Agent, AgentTarget, Navigation, NavigationPlugin};
use quasar_systems::physics::*;
use quasar_systems::voxel::{VoxelPlugin, Voxels};
use std::time::Duration;

fn at(x: f32, y: f32, z: f32) -> Transform {
    Transform::from_xyz(x, y, z)
}

fn game() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d(), NavigationPlugin));
    app
}

fn level(app: &mut App, level: Level) -> InLevel {
    InLevel::new(app.world_mut().spawn(level).id())
}

fn spawn(app: &mut App, level: InLevel, what: impl Bundle) -> Entity {
    let mut entity = app.world_mut().spawn(what);
    if let Some(level) = level.entity() {
        entity.insert(ChildOf(level));
    }
    entity.id()
}

fn floor(app: &mut App, level: InLevel, height: f32) -> Entity {
    let floor = Collider::cuboid(40.0, 1.0, 40.0);
    spawn(app, level, (floor, at(0.0, height - 0.5, 0.0)))
}

fn place(app: &App, e: Entity) -> Vec3 {
    app.world().get::<Transform>(e).unwrap().translation
}

fn cube() -> (Body, Collider) {
    (Body::default(), Collider::cuboid(1.0, 1.0, 1.0))
}

#[test]
fn things_at_the_same_place_in_different_levels_never_touch() {
    let mut app = game();
    let moon = level(&mut app, Level::new("moon").with_gravity([0.0, -1.6, 0.0]));
    let ground = floor(&mut app, InLevel::MAIN, 0.0);
    let dust = floor(&mut app, moon, -3.0);
    let here = spawn(&mut app, InLevel::MAIN, (cube(), at(0.0, 0.5, 0.0)));
    let there = spawn(&mut app, moon, (cube(), at(0.0, 0.5, 0.0)));
    app.run_ticks(10);
    // Half a second of the moon's gravity.
    let fallen = 0.5 - place(&app, there).y;
    assert!((fallen - 0.2).abs() < 0.03, "{fallen}");
    app.run_ticks(100);
    assert!((place(&app, here).y - 0.5).abs() < 0.02);
    assert!((place(&app, there).y + 2.5).abs() < 0.02);

    let world = app.world();
    let touching = |e| world.get::<Touching>(e).unwrap().0.clone();
    assert_eq!(
        (touching(here), touching(there)),
        (vec![ground], vec![dust])
    );
    let physics = world.resource::<Physics>();
    let down = |physics: &Physics| {
        let hit = physics.cast_ray([5.0, 9.0, 0.0].into(), Vec3::NEG_Y, 50.0);
        hit.unwrap().entity
    };
    assert_eq!(down(physics), ground);
    assert_eq!(down(physics.level(moon).unwrap()), dust);
    let all = physics.level(moon).unwrap().within(Vec3::ZERO, 10.0);
    assert!(all.contains(&there) && !all.contains(&here));
}

#[test]
fn what_moves_to_another_level_keeps_its_speed_and_what_it_carries() {
    let mut app = game();
    let cellar = level(&mut app, Level::new("cellar").with_gravity(Vec3::ZERO));
    let ground = floor(&mut app, InLevel::MAIN, 0.0);
    let cart = spawn(&mut app, InLevel::MAIN, (cube(), at(0.0, 0.5, 0.0)));
    // A crate on the cart, as part of it.
    let load = app
        .world_mut()
        .spawn((
            Collider::cuboid(1.0, 1.0, 1.0),
            at(0.0, 1.0, 0.0),
            ChildOf(cart),
        ))
        .id();
    app.run_ticks(5);
    let push = Velocity {
        linear: Vec3::X * 2.0,
        angular: Vec3::ZERO,
    };
    app.world_mut().entity_mut(cart).insert(push);
    move_to_level(app.world_mut(), cart, cellar, at(7.0, 20.0, 0.0));
    app.run_ticks(20);
    let now = place(&app, cart);
    assert!(now.abs_diff_eq(Vec3::new(9.0, 20.0, 0.0), 0.02), "{now}");
    let physics = app.world().resource::<Physics>();
    let hit = |physics: &Physics| {
        let from = Vec3::new(9.0, 30.0, 0.0);
        physics.cast_ray(from, Vec3::NEG_Y, 50.0).unwrap().collider
    };
    assert_eq!(hit(physics.level(cellar).unwrap()), load);
    assert_eq!(hit(physics), ground);
    assert_eq!(app.world().get::<Touching>(cart).unwrap().0, []);
    // And the bodies are only there once.
    let bodies = |p: &Physics| p.dim3().unwrap().raw().bodies.len();
    assert_eq!(bodies(physics) + bodies(physics.level(cellar).unwrap()), 1);

    // A level that is gone takes its physics along.
    app.world_mut().despawn(cellar.entity().unwrap());
    app.run_ticks(1);
    assert!(app.world().resource::<Physics>().level(cellar).is_none());
}

/// A creature finds its own way to a door, and on to a place behind it.
#[test]
fn a_creature_walks_through_a_doorway_into_another_level() {
    #[derive(Component)]
    struct Door {
        to: &'static str,
        at: Vec3,
    }
    let mut app = game();
    app.add_systems(
        FixedTick,
        |mut touches: MessageReader<Touch>,
         doors: Query<&Door>,
         mut agents: Query<&mut Agent>,
         levels: Levels,
         mut commands: Commands| {
            for touch in touches.read().filter(|t| t.started) {
                for door in touch.entities {
                    let (Ok(way), Some(who)) = (doors.get(door), touch.other(door)) else {
                        continue;
                    };
                    let to = levels.find(way.to).unwrap();
                    commands
                        .entity(who)
                        .move_to_level(to, Transform::from_translation(way.at));
                    agents.get_mut(who).unwrap().target = AgentTarget::Place {
                        at: [-6.0, 0.0, 6.0],
                    };
                }
            }
        },
    );
    let house = level(&mut app, Level::new("house"));
    floor(&mut app, InLevel::MAIN, 0.0);
    floor(&mut app, house, 0.0);
    // Only outside is there a wall in the way.
    spawn(
        &mut app,
        InLevel::MAIN,
        (Collider::cuboid(1.0, 3.0, 12.0), at(0.0, 1.5, 3.0)),
    );
    let door = Door {
        to: "house",
        at: Vec3::new(8.0, 0.9, 0.0),
    };
    let area = Collider {
        trigger: true,
        ..Collider::cuboid(1.0, 2.0, 2.0)
    };
    spawn(&mut app, InLevel::MAIN, (door, area, at(8.0, 1.0, 0.0)));
    let creature = (
        Character::default(),
        Collider::capsule(0.4, 1.8),
        Agent {
            target: AgentTarget::Place {
                at: [8.0, 0.0, 0.0],
            },
            ..Agent::default()
        },
        at(-8.0, 0.9, 0.0),
    );
    let creature = spawn(&mut app, InLevel::MAIN, creature);
    let mut ticks = 0;
    let level_of = |app: &App| *app.world().get::<InLevel>(creature).unwrap();
    while level_of(&app) != house {
        app.run_ticks(1);
        ticks += 1;
        assert!(ticks < 600, "it is at {}", place(&app, creature));
    }
    // In the house nothing is in the way of the straight line.
    app.run_ticks(200);
    assert_eq!(level_of(&app), house);
    let now = place(&app, creature);
    assert!(now.distance(Vec3::new(-6.0, now.y, 6.0)) < 1.0, "{now}");
    let paths = app.world().resource::<Navigation>().level(house).unwrap();
    let way = paths.find_path(&Agent::default(), None, [5.0, 0.0, 0.0], [-5.0, 0.0, 0.0]);
    assert_eq!(way.unwrap().0.len(), 2);
    let outside = app.world().resource::<Navigation>();
    let way = outside.find_path(&Agent::default(), None, [5.0, 0.0, 0.0], [-5.0, 0.0, 0.0]);
    assert!(way.unwrap().0.len() > 2);
}

#[test]
fn a_level_that_rests_stands_still_and_goes_on() {
    let mut app = game();
    let cave = level(&mut app, Level::new("cave").resting());
    let falling = spawn(&mut app, cave, (cube(), at(0.0, 100.0, 0.0)));
    let doomed = spawn(&mut app, cave, (cube(), at(0.0, 2.0, 0.0)));
    let guest = spawn(&mut app, cave, (KeepsAwake, Transform::IDENTITY));
    app.run_ticks(10);
    let before = place(&app, falling);
    assert!(before.y < 99.0);
    move_to_level(app.world_mut(), guest, InLevel::MAIN, Transform::IDENTITY);
    app.run_ticks(10);
    assert_eq!(place(&app, falling), before);
    // What went while nobody looked is gone when it wakes.
    app.world_mut().despawn(doomed);
    let late = spawn(&mut app, cave, (cube(), at(9.0, 50.0, 0.0)));
    move_to_level(app.world_mut(), guest, cave, Transform::IDENTITY);
    app.run_ticks(10);
    // It falls on, faster than before.
    assert!(place(&app, falling).y < before.y - 3.0);
    assert!(place(&app, late).y < 49.0);
    let physics = app.world().resource::<Physics>().level(cave).unwrap();
    assert_eq!(physics.dim3().unwrap().raw().bodies.len(), 2);
}

#[test]
fn each_level_has_its_own_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let blocks = "[[block]]\nname = \"stone\"\ncolor = \"#808080\"\n";
    std::fs::write(dir.path().join("blocks.toml"), blocks).unwrap();
    let mut app = game();
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins(VoxelPlugin);
    let other = level(&mut app, Level::new("other"));
    let ground = VoxelWorld {
        distance: 2,
        ..VoxelWorld::new("blocks.toml")
    };
    let one = spawn(&mut app, InLevel::MAIN, (ground.clone(), at(0.0, 0.0, 0.0)));
    let two = spawn(&mut app, other, (ground, at(0.0, -5.0, 0.0)));
    let eyes = (Camera::default(), at(0.0, 5.0, 0.0));
    let camera = spawn(&mut app, InLevel::MAIN, eyes);
    let here = spawn(&mut app, InLevel::MAIN, (cube(), at(0.5, 3.0, 0.5)));
    app.run_ticks(60);
    assert!((place(&app, here).y - 0.5).abs() < 0.03);
    let loaded = |app: &App, e| {
        let voxels = app.world().get::<Voxels>(e).unwrap();
        voxels.stats().columns
    };
    // Blocks load where someone is.
    assert!(loaded(&app, one) > 0);
    assert_eq!(loaded(&app, two), 0);
    move_to_level(app.world_mut(), camera, other, at(0.0, 5.0, 0.0));
    move_to_level(app.world_mut(), here, other, at(0.5, 3.0, 0.5));
    app.run_ticks(80);
    assert!(loaded(&app, two) > 0);
    assert!(
        (place(&app, here).y + 4.5).abs() < 0.03,
        "{}",
        place(&app, here)
    );
    let mut far = app.world_mut().get_mut::<Voxels>(two).unwrap();
    far.set(IVec3::new(0, -1, 0), "air").unwrap();
    // Back where nothing was dug.
    move_to_level(app.world_mut(), camera, InLevel::MAIN, at(0.0, 5.0, 0.0));
    app.run_ticks(2);
    let near = app.world().get::<Voxels>(one).unwrap();
    assert_eq!(near.name(IVec3::new(0, -1, 0)), "stone");
}

#[test]
fn only_the_level_of_the_camera_is_heard() {
    use quasar_systems::sound::{Sound, SoundPlugin, Sounds};
    let dir = tempfile::tempdir().unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut file = hound::WavWriter::create(dir.path().join("hum.wav"), spec).unwrap();
    for i in 0..8000 {
        file.write_sample(if i / 20 % 2 == 0 { 9000i16 } else { -9000 })
            .unwrap();
    }
    file.finalize().unwrap();
    let mut app = game();
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins(SoundPlugin);
    let other = level(&mut app, Level::new("other"));
    let hum = Sound {
        looping: true,
        ..Sound::new("hum.wav")
    };
    spawn(&mut app, other, (hum, Transform::IDENTITY));
    let eyes = (Camera::default(), Transform::IDENTITY);
    let camera = spawn(&mut app, InLevel::MAIN, eyes);
    let peak = |app: &mut App| {
        // What was loud a moment ago fades out first.
        for _ in 0..10 {
            app.frame(Duration::from_millis(50));
        }
        app.world_mut().resource_mut::<Sounds>().take_peak();
        for _ in 0..5 {
            app.frame(Duration::from_millis(50));
        }
        let [left, right] = app.world_mut().resource_mut::<Sounds>().take_peak();
        left.max(right)
    };
    assert_eq!(peak(&mut app), 0.0);
    move_to_level(app.world_mut(), camera, other, Transform::IDENTITY);
    assert!(peak(&mut app) > 0.05);
    move_to_level(app.world_mut(), camera, InLevel::MAIN, Transform::IDENTITY);
    assert_eq!(peak(&mut app), 0.0);
}

/// Moves everything that `parts` names to `to`, `by` further.
fn move_all(app: &mut App, parts: &[Entity], to: InLevel, by: Vec3) {
    for part in parts {
        let mut at = *app.world().get::<Transform>(*part).unwrap();
        at.translation += by;
        move_to_level(app.world_mut(), *part, to, at);
    }
}

#[test]
fn a_tie_holds_when_both_are_in_the_same_level() {
    let mut app = game();
    app.world_mut().resource_mut::<PhysicsSettings>().gravity = Vec3::ZERO;
    let there = Level {
        gravity: Some(Vec3::ZERO),
        ..Level::new("there")
    };
    let there = level(&mut app, there);
    let a = spawn(&mut app, InLevel::MAIN, (cube(), at(0.0, 0.0, 0.0)));
    let b = (cube(), at(4.0, 0.0, 0.0), Tie::new(a));
    let b = spawn(&mut app, InLevel::MAIN, b);
    app.run_ticks(2);
    let push = |app: &mut App, e: Entity, x: f32| {
        app.world_mut().get_mut::<Velocity>(e).unwrap().linear = Vec3::X * x;
        app.run_ticks(20);
        let x = |e| app.world().get::<Transform>(e).unwrap().translation.x;
        x(b) - x(a)
    };
    move_all(&mut app, &[a, b], there, Vec3::X * 100.0);
    assert!((push(&mut app, a, 2.0) - 4.0).abs() < 0.05);
    // Alone in the other level it goes its way.
    move_all(&mut app, &[a], InLevel::MAIN, Vec3::ZERO);
    let apart = push(&mut app, b, 2.0);
    assert!(apart > 4.5, "{apart}");
    move_all(&mut app, &[b], InLevel::MAIN, Vec3::ZERO);
    app.run_ticks(2);
    let apart = push(&mut app, a, 0.0);
    assert!((push(&mut app, a, 5.0) - apart).abs() < 0.05);
}

#[test]
fn what_is_tied_together_goes_to_another_level_without_a_jolt() {
    let by = Vec3::new(8.0, 0.0, -4.0);
    let run = |moves: bool| {
        let mut app = game();
        // Another layer comes first in each, so they number them differently.
        let there = level(&mut app, Level::new("there"));
        spawn(&mut app, there, (Collider::default(), at(0.0, -50.0, 0.0)));
        floor(&mut app, InLevel::MAIN, 0.0);
        floor(&mut app, there, 0.0);
        // Two that are stacked and slide, with one on a hinge, and a rider.
        let push = Velocity {
            linear: Vec3::X * 3.0,
            angular: Vec3::ZERO,
        };
        let slides = Collider {
            friction: 0.05,
            ..Collider::cuboid(4.0, 1.0, 4.0)
        };
        let low = (Body::default(), slides, push, at(0.0, 0.5, 0.0));
        let low = spawn(&mut app, InLevel::MAIN, low);
        let high = (cube(), push, at(-1.0, 1.5, 0.0));
        let high = spawn(&mut app, InLevel::MAIN, high);
        let hinge = JointKind::Hinge {
            axis: [0.0, 0.0, 1.0],
            limits: [0.0; 2],
        };
        let swings = Joint {
            joint: hinge,
            anchor: [0.0, 1.0, 0.0],
            ..Joint::default()
        };
        let swings = (cube(), swings, at(3.0, 1.0, 0.0), ChildOf(low));
        let swings = app.world_mut().spawn(swings).id();
        let rider = (
            Character::default(),
            Collider::capsule(0.3, 1.2),
            at(1.0, 1.7, 1.0),
        );
        let rider = spawn(&mut app, InLevel::MAIN, rider);
        app.run_ticks(20);
        let mut touches = Messages::<Touch>::default();
        std::mem::swap(
            &mut touches,
            &mut *app.world_mut().resource_mut::<Messages<Touch>>(),
        );
        if moves {
            move_all(&mut app, &[low, high, rider], there, by);
        }
        let mut path = Vec::new();
        for tick in 0..30 {
            app.run_ticks(1);
            if tick == 0 {
                let told = app.world().resource::<Messages<Touch>>();
                let told: Vec<Touch> = told.iter_current_update_messages().copied().collect();
                let both = [low, high, rider];
                let inner = |t: &Touch| t.entities.iter().all(|e| both.contains(e));
                assert!(!told.iter().any(inner), "{told:?}");
            }
            for e in [low, high, swings, rider] {
                let global = app.world().get::<quasar_components::GlobalTransform>(e);
                path.push(global.unwrap().translation());
            }
        }
        path
    };
    let (stays, goes) = (run(false), run(true));
    for (i, (a, b)) in stays.into_iter().zip(goes).enumerate() {
        let off = (b - by - a).abs().max_element();
        assert!(off < 0.01, "tick {}, thing {}: {off}", i / 4, i % 4);
    }
}

#[test]
fn what_slept_sleeps_again_in_another_level_unless_it_falls() {
    let mut app = game();
    let there = level(&mut app, Level::new("there"));
    floor(&mut app, InLevel::MAIN, 0.0);
    floor(&mut app, there, 0.0);
    let low = spawn(&mut app, InLevel::MAIN, (cube(), at(0.0, 0.5, 0.0)));
    let high = spawn(&mut app, InLevel::MAIN, (cube(), at(0.0, 1.5, 0.0)));
    let falls = spawn(&mut app, InLevel::MAIN, (cube(), at(9.0, 0.5, 0.0)));
    app.run_ticks(200);
    let awake = |app: &App, level: InLevel| {
        let physics = app.world().resource::<Physics>().level(level).unwrap();
        let raw = physics.dim3().unwrap().raw();
        raw.bodies.iter().filter(|(_, b)| !b.is_sleeping()).count()
    };
    assert_eq!(awake(&app, InLevel::MAIN), 0);
    let before = [low, high].map(|e| place(&app, e));
    move_all(&mut app, &[low, high], there, Vec3::ZERO);
    move_all(&mut app, &[falls], there, Vec3::Y * 9.0);
    app.run_ticks(35);
    assert_eq!(awake(&app, there), 1);
    assert!(place(&app, falls).y < 8.5);
    let moved = [low, high].map(|e| place(&app, e));
    for (a, b) in before.into_iter().zip(moved) {
        assert!(a.abs_diff_eq(b, 1e-3), "{a} {b}");
    }
}
