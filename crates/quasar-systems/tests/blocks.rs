//! Bodies and characters in block worlds.
use quasar_components::{AssetRoot, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Quat, Vec3};
use quasar_runtime::{App, TimeSource};
use quasar_systems::physics::*;
use quasar_systems::voxel::*;
use std::time::Duration;

const BLOCKS: &str = r##"
[[block]]
name = "stone"
color = "#808080"
[[block]]
name = "dirt"
color = "#604020"
[[block]]
name = "slab"
color = "#a0a0a0"
box = [[0, 0, 0], [1, 0.5, 1]]
[[block]]
name = "grass"
color = "#50a040"
shape = "cross"
solid = false
"##;

struct Game {
    app: App,
    world: Entity,
    _dir: tempfile::TempDir,
}

fn game(world: VoxelWorld, at: Transform) -> Game {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blocks.toml"), BLOCKS).unwrap();
    let mut app = App::new();
    app.set_time_source(TimeSource::Fixed(Duration::from_millis(50)));
    app.insert_resource(AssetRoot(dir.path().to_owned()));
    app.add_plugins((VoxelPlugin, PhysicsPlugin::three_d()));
    let world = app.world_mut().spawn((world, at)).id();
    app.world_mut().spawn(VoxelViewer::default());
    app.startup();
    Game {
        app,
        world,
        _dir: dir,
    }
}

fn flat() -> Game {
    let world = VoxelWorld {
        distance: 3,
        ..VoxelWorld::new("blocks.toml")
    };
    game(world, Transform::IDENTITY)
}

impl Game {
    fn at(&self, e: Entity) -> Vec3 {
        self.app.world().get::<Transform>(e).unwrap().translation
    }

    fn cube(&mut self, x: f32, y: f32, z: f32) -> Entity {
        let cube = Collider::cuboid(0.8, 0.8, 0.8);
        let at = Transform::from_xyz(x, y, z);
        self.app.world_mut().spawn((Body::default(), cube, at)).id()
    }

    fn blocks(&mut self) -> Mut<'_, Voxels> {
        self.app.world_mut().get_mut::<Voxels>(self.world).unwrap()
    }

    fn walker(&mut self, x: f32, y: f32, z: f32) -> Entity {
        let shape = Collider::capsule(0.3, 1.8);
        let at = Transform::from_xyz(x, y, z);
        let one = (Character::default(), shape, at);
        self.app.world_mut().spawn(one).id()
    }

    fn walk(&mut self, e: Entity, way: Vec3) {
        let mut character = self.app.world_mut().get_mut::<Character>(e).unwrap();
        character.walk = way;
    }

    fn on_ground(&self, e: Entity) -> bool {
        self.app.world().get::<CharacterState>(e).unwrap().on_ground
    }

    fn physics(&self) -> &Physics {
        self.app.world().resource::<Physics>()
    }
}

#[track_caller]
fn near(a: f32, b: f32, room: f32) {
    assert!((a - b).abs() <= room, "{a} is not {b}");
}

#[test]
fn things_land_on_blocks_and_fall_when_those_are_dug_away() {
    let mut game = flat();
    let one = game.cube(0.0, 3.0, 0.0);
    let other = game.cube(20.5, 1.0, 5.5);
    game.app.run_ticks(60);
    near(game.at(one).y, 0.4, 0.02);
    near(game.at(other).y, 0.4, 0.02);
    // It sleeps by now.
    game.app.run_ticks(60);
    let (a, b) = (IVec3::new(-1, -4, -1), IVec3::new(0, -1, 0));
    game.blocks().fill(a, b, "air").unwrap();
    game.app.run_ticks(40);
    near(game.at(one).y, -3.6, 0.02);
    near(game.at(other).y, 0.4, 0.02);

    // Up again on slabs, and grass is nothing to stand on.
    for (cell, block) in [([10, 0, 10], "slab"), ([12, 0, 10], "grass")] {
        game.blocks().set(IVec3::from(cell), block).unwrap();
    }
    let slab = game.cube(10.5, 2.0, 10.5);
    let grass = game.cube(12.5, 2.0, 10.5);
    game.app.run_ticks(40);
    near(game.at(slab).y, 0.9, 0.02);
    near(game.at(grass).y, 0.4, 0.02);
    let touching = game.app.world().get::<Touching>(slab).unwrap();
    assert_eq!(touching.0, [game.world]);
}

#[test]
fn nothing_catches_on_the_seams_between_blocks() {
    let mut game = flat();
    let ice = Collider {
        friction: 0.0,
        ..Collider::cuboid(0.8, 0.8, 0.8)
    };
    let slide = Velocity {
        linear: Vec3::new(7.0, 0.0, 1.0),
        ..Velocity::default()
    };
    let at = Transform::from_xyz(-20.0, 0.41, 0.0);
    let body = Body::default();
    let one = game.app.world_mut().spawn((body, ice, slide, at)).id();
    let mut highest = 0.0f32;
    for _ in 0..100 {
        game.app.run_ticks(1);
        highest = highest.max(game.at(one).y);
    }
    // It went past 35 blocks and 3 chunks without a bump.
    near(game.at(one).x, 14.65, 0.2);
    near(game.at(one).z, 5.0, 0.2);
    assert!(highest < 0.42, "{highest}");
}

#[test]
fn characters_walk_over_blocks_and_stop_at_walls() {
    let mut game = flat();
    game.app.run_ticks(1);
    // Two steps of half a block, then a wall of two blocks.
    let set = |game: &mut Game, a: [i32; 3], b: [i32; 3], name| {
        game.blocks().fill(a.into(), b.into(), name).unwrap();
    };
    set(&mut game, [10, 0, -3], [10, 0, 3], "slab");
    set(&mut game, [11, 0, -3], [20, 0, 3], "stone");
    set(&mut game, [18, 1, -3], [18, 2, 3], "stone");
    let one = game.walker(-8.0, 0.95, 0.3);
    game.app
        .world_mut()
        .get_mut::<Character>(one)
        .unwrap()
        .step_height = 0.6;
    game.app.run_ticks(5);
    game.walk(one, Vec3::new(5.0, 0.0, 0.0));
    let mut airborne = 0;
    for _ in 0..90 {
        game.app.run_ticks(1);
        airborne += u32::from(!game.on_ground(one));
        // Digging elsewhere in the chunk doesn't shake the ground.
        let cell = IVec3::new(game.at(one).x as i32, -3, 6);
        game.blocks().remove(cell);
    }
    near(game.at(one).y, 1.9, 0.05);
    assert!(game.at(one).x > 11.0, "{}", game.at(one));
    game.app.run_ticks(80);
    near(game.at(one).x, 17.7, 0.05);
    near(game.at(one).y, 1.9, 0.05);
    assert_eq!(airborne, 0);
}

#[test]
fn what_is_not_loaded_holds_things_in_place() {
    let mut game = flat();
    // Far from the viewer.
    let one = game.cube(300.0, -10.0, 0.0);
    let two = game.walker(300.0, -20.0, 40.0);
    let above = game.cube(-300.0, 140.0, 0.0);
    game.app.run_ticks(100);
    near(game.at(one).y, -10.0, 1e-3);
    near(game.at(two).y, -20.0, 1e-3);
    // The world is 128 high here; it lies on top of what is not loaded.
    near(game.at(above).y, 128.4, 0.05);
    // Now someone comes, and it is air after all.
    game.blocks()
        .fill([296, -40, -4].into(), [303, -1, 3].into(), "air")
        .unwrap();
    let at = Transform::from_xyz(300.0, 0.0, 0.0);
    game.app.world_mut().spawn((VoxelViewer::default(), at));
    game.app.run_ticks(100);
    near(game.at(one).y, -39.6, 0.05);

    // Nothing waits in a world without ground.
    let empty = VoxelWorld::new("blocks.toml").with_terrain("", 0);
    let mut game = self::game(empty, Transform::IDENTITY);
    let one = game.cube(300.0, 20.0, 0.0);
    game.app.run_ticks(20);
    assert!(game.at(one).y < 16.0);
}

#[test]
fn rays_hit_blocks_near_and_far() {
    let mut game = flat();
    let one = game.cube(0.0, 0.4, 0.0);
    game.app.run_ticks(5);
    let cast = |game: &Game, from: [f32; 3], way: [f32; 3]| {
        game.physics().cast_ray(from.into(), way.into(), 200.0)
    };
    let hit = cast(&game, [40.5, 10.0, 30.5], [0.0, -2.0, 0.0]).unwrap();
    assert_eq!((hit.entity, hit.normal), (game.world, Vec3::Y));
    near(hit.distance, 10.0, 1e-4);
    game.blocks().set([40, 0, 30].into(), "slab").unwrap();
    game.app.run_ticks(1);
    let hit = cast(&game, [40.5, 10.0, 30.5], [0.0, -1.0, 0.0]).unwrap();
    near(hit.distance, 9.5, 1e-4);
    // Over the slab, into nothing.
    assert!(cast(&game, [35.0, 0.6, 30.5], [1.0, 0.0, 0.0]).is_none());
    let side = cast(&game, [35.0, 0.4, 30.5], [1.0, 0.0, 0.0]).unwrap();
    assert_eq!(side.normal, Vec3::NEG_X);
    near(side.distance, 5.0, 1e-4);
    // What is nearest counts.
    let hit = cast(&game, [0.0, 9.0, 0.0], [0.0, -1.0, 0.0]).unwrap();
    assert_eq!(hit.entity, one);
    let world = game.world;
    let hit = game
        .physics()
        .cast_ray_where([0.0, 9.0, 0.0].into(), Vec3::NEG_Y, 50.0, |e| e != one)
        .unwrap();
    assert_eq!(hit.entity, world);

    let within = |x: f32, y: f32, r: f32| game.physics().within(Vec3::new(x, y, 30.5), r);
    assert_eq!(within(20.5, 3.0, 2.9), []);
    assert_eq!(within(20.5, 3.0, 3.1), [world]);
    // The same for a box, which reaches further when it stands on an edge.
    let half = Vec3::splat(1.0);
    let boxed = |y: f32, turn: Quat| {
        let center = Vec3::new(20.5, y, 30.5);
        game.physics().within_box(center, half, turn)
    };
    let edge = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
    assert_eq!(boxed(1.1, Quat::IDENTITY), []);
    assert_eq!(boxed(0.9, Quat::IDENTITY), [world]);
    assert_eq!(boxed(1.3, edge), [world]);
    assert_eq!(boxed(1.5, edge), []);
}

#[test]
fn worlds_can_be_turned_moved_and_not_solid() {
    let turn = Quat::from_rotation_y(0.7) * Quat::from_rotation_z(std::f32::consts::PI);
    let world = VoxelWorld {
        distance: 3,
        ..VoxelWorld::new("blocks.toml")
    };
    // Upside down, its lowest blocks are on top; blocks of half a meter.
    let at = Transform {
        translation: Vec3::new(3.0, 0.0, 0.0),
        rotation: turn,
        scale: Vec3::splat(0.5),
    };
    let mut game = self::game(world, at);
    let one = game.cube(0.0, 35.0, 0.0);
    game.app.run_ticks(60);
    near(game.at(one).y, 32.4, 0.02);
    let down = game.physics().cast_ray(Vec3::Y * 50.0, Vec3::NEG_Y, 50.0);
    let hit = down.unwrap();
    assert_eq!(hit.entity, one);
    let hit = game
        .physics()
        .cast_ray([9.0, 50.0, 0.0].into(), Vec3::NEG_Y, 50.0)
        .unwrap();
    near(hit.distance, 18.0, 1e-3);
    assert!(hit.normal.distance(Vec3::Y) < 1e-3);

    let world = game.world;
    let mut moved = game.app.world_mut().get_mut::<Transform>(world).unwrap();
    moved.translation.y = -5.0;
    game.app.run_ticks(60);
    near(game.at(one).y, 27.4, 0.02);

    game.app
        .world_mut()
        .get_mut::<VoxelWorld>(world)
        .unwrap()
        .solid = false;
    game.app.run_ticks(60);
    assert!(game.at(one).y < 0.0);
    assert_eq!(game.physics().within(Vec3::ZERO, 10.0), []);
}

#[test]
fn a_car_drives_over_blocks_and_up_steps() {
    use quasar_components::vehicle::*;
    let mut game = flat();
    game.app.run_ticks(60);
    // Half a block up, and down again.
    for (x, z) in (-3..3).flat_map(|x| (-14..-10).map(move |z| (x, z))) {
        game.blocks().set(IVec3::new(x, 0, z), "slab").unwrap();
    }
    let car = (
        Vehicle::default(),
        Body {
            mass: 1200.0,
            ..Body::default()
        },
        Collider::cuboid(1.6, 0.6, 3.0),
        Transform::from_xyz(0.0, 1.0, 0.0),
    );
    let car = game.app.world_mut().spawn(car).id();
    for (x, z) in [(-0.9, -1.4), (0.9, -1.4), (-0.9, 1.4), (0.9, 1.4)] {
        let wheel = (Wheel::default(), Transform::from_xyz(x, -0.4, z));
        game.app.world_mut().spawn((wheel, ChildOf(car)));
    }
    game.app.run_ticks(30);
    let rests = game.at(car).y;
    let gas = |game: &mut Game, throttle, brake| {
        let mut v = game.app.world_mut().get_mut::<Vehicle>(car).unwrap();
        (v.throttle, v.brake) = (throttle, brake);
    };
    gas(&mut game, 0.35, 0.0);
    let mut highest = 0f32;
    for _ in 0..400 {
        game.app.run_ticks(1);
        let at = *game.app.world().get::<Transform>(car).unwrap();
        assert!((at.rotation * Vec3::Y).y > 0.8, "{at:?}");
        near(at.translation.x, 0.0, 0.3);
        highest = highest.max(at.translation.y);
        if at.translation.z < -20.0 {
            break;
        }
    }
    near(highest, rests + 0.5, 0.25);
    gas(&mut game, 0.0, 1.0);
    game.app.run_ticks(80);
    let at = game.at(car);
    assert!(at.z < -20.0, "{at}");
    near(at.y, rests, 0.05);

    // It sleeps there, till its ground is dug away.
    game.app.run_ticks(60);
    let under = at.floor().as_ivec3();
    let (a, b) = (
        IVec3::new(-4, -3, under.z - 5),
        IVec3::new(3, -1, under.z + 5),
    );
    game.blocks().fill(a, b, "air").unwrap();
    game.app.run_ticks(80);
    near(game.at(car).y, rests - 3.0, 0.1);
}
