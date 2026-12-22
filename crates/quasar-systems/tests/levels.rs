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
    app.add_plugins((
        ComponentsPlugin::default(),
        PhysicsPlugin::three_d(),
        NavigationPlugin,
    ));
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
    let way = paths.find_path(&Agent::default(), [5.0, 0.0, 0.0], [-5.0, 0.0, 0.0]);
    assert_eq!(way.unwrap().0.len(), 2);
    let outside = app.world().resource::<Navigation>();
    let way = outside.find_path(&Agent::default(), [5.0, 0.0, 0.0], [-5.0, 0.0, 0.0]);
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
    app.insert_resource(AssetRoot(dir.path().to_owned()));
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
    app.insert_resource(AssetRoot(dir.path().to_owned()));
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
