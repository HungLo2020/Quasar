//! Bodies and characters in block worlds.
use quasar_components::{
    AssetRoot, ComponentsPlugin, InLevel, Level, MovingOrigin, Origins, Transform, WorldPosition,
    level::move_to_level, position::set_origin,
};
use quasar_ecs::prelude::*;
use quasar_math::{DVec3, IVec3, Quat, Vec3};
use quasar_runtime::{App, PostTick, TickEnd, TimeSource};
use quasar_systems::physics::*;
use quasar_systems::voxel::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

const BLOCKS: &str = r##"
[[block]]
name = "stone"
color = "#808080"
[[block]]
name = "dirt"
color = "#604020"
[[block]]
name = "ice"
color = "#a0d0ff"
friction = 0.03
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
    app.insert_resource(AssetRoot::folder(dir.path()));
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

#[cfg(feature = "vehicles")]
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

/// Blocks that the game keeps itself: 0 is air, 1 stone, 2 a stair up to
/// the east.
#[derive(Default)]
struct Own(RwLock<HashMap<IVec3, u8>>);

impl Own {
    fn floor() -> Arc<Self> {
        let floor = (-32..32).flat_map(|x| (-32..32).map(move |z| (IVec3::new(x, -1, z), 1)));
        Arc::new(Self(RwLock::new(floor.collect())))
    }

    fn set(&self, cell: IVec3, block: u8) {
        self.0.write().unwrap().insert(cell, block);
    }
}

impl BlockSource for Own {
    fn layers(&self) -> std::ops::Range<i32> {
        -2..2
    }
    fn is_loaded(&self, chunk: IVec3) -> bool {
        (-2..2).contains(&chunk.x) && (-2..2).contains(&chunk.z)
    }
    fn chunk(&self, chunk: IVec3) -> Solid {
        Solid::of(|at| self.cell(chunk * 16 + at))
    }
    fn cell(&self, cell: IVec3) -> Cell {
        match self.0.read().unwrap().get(&cell).copied().unwrap_or(0) {
            0 => Cell::Open,
            1 => Cell::Full,
            _ => Cell::Parts(Arc::new([
                [Vec3::ZERO, Vec3::new(1.0, 0.5, 1.0)],
                [Vec3::new(0.5, 0.5, 0.0), Vec3::ONE],
            ])),
        }
    }
}

/// A game with ground of its own. Its `world` is that ground.
fn own(blocks: Arc<dyn BlockSource>) -> Game {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blocks.toml"), BLOCKS).unwrap();
    let mut app = App::new();
    app.set_time_source(TimeSource::Fixed(Duration::from_millis(50)));
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins((VoxelPlugin, PhysicsPlugin::three_d()));
    let world = app.world_mut().spawn(SolidBlocks::new(blocks)).id();
    app.startup();
    Game {
        app,
        world,
        _dir: dir,
    }
}

#[test]
fn a_game_keeps_the_blocks_that_things_and_ships_land_on() {
    let blocks = Own::floor();
    let mut game = own(blocks.clone());
    let cube = game.cube(0.5, 3.0, 0.5);
    let ship = (
        VoxelWorld::grid("blocks.toml"),
        Body::default(),
        Transform::from_xyz(-20.0, 4.0, -20.0),
    );
    let ship = game.app.world_mut().spawn(ship).id();
    load_now(game.app.world_mut());
    let mut hull = game.app.world_mut().get_mut::<Voxels>(ship).unwrap();
    hull.fill(IVec3::ZERO, IVec3::new(9, 1, 9), "stone")
        .unwrap();
    // Nothing is loaded there, so it waits.
    let waits = game.cube(100.0, 3.0, 0.0);
    game.app.run_ticks(80);
    near(game.at(cube).y, 0.4, 0.02);
    near(game.at(ship).y, 0.0, 0.02);
    assert_eq!(game.at(waits).y, 3.0);

    let (from, down) = (Vec3::new(20.0, 9.0, 20.0), Vec3::NEG_Y);
    let hit = game.physics().cast_ray(from, down, 50.0).unwrap();
    assert_eq!((hit.entity, hit.distance), (game.world, 9.0));
    let touching = game.app.world().get::<Touching>(cube).unwrap();
    assert_eq!(touching.0, [game.world]);

    // It sleeps by now, and wakes when told that its ground is gone.
    game.app.run_ticks(60);
    blocks.set(IVec3::new(0, -1, 0), 0);
    blocks.set(IVec3::new(0, -5, 0), 1);
    game.app.run_ticks(5);
    near(game.at(cube).y, 0.4, 0.02);
    let ground = game.app.world().get::<SolidBlocks>(game.world).unwrap();
    ground.changed(IVec3::new(0, -1, 0));
    game.app.run_ticks(60);
    near(game.at(cube).y, -3.6, 0.02);

    // Other blocks take the place of these.
    let other = Own::floor();
    for x in -22..-8 {
        for z in -22..-8 {
            other.set(IVec3::new(x, -1, z), 0);
            other.set(IVec3::new(x, -9, z), 1);
        }
    }
    let mut world = game.app.world_mut().entity_mut(game.world);
    world.insert(SolidBlocks::new(other));
    game.app.run_ticks(80);
    near(game.at(ship).y, -8.0, 0.02);

    game.app.world_mut().despawn(game.world);
    game.app.run_ticks(20);
    assert!(game.at(ship).y < -10.0);
}

#[test]
fn a_character_walks_up_stairs_of_several_boxes() {
    let blocks = Own::floor();
    for (x, y) in [(3, 0), (4, 1), (5, 2)] {
        blocks.set(IVec3::new(x, y, 0), 2);
        for z in [-1, 1] {
            blocks.set(IVec3::new(x, y, z), 2);
        }
    }
    let mut game = own(blocks);
    let walker = game.walker(0.5, 1.0, 0.5);
    let mut settings = game.app.world_mut().get_mut::<Character>(walker).unwrap();
    settings.step_height = 0.6;
    game.app.run_ticks(20);
    let mut top = 0.0f32;
    game.walk(walker, Vec3::X * 2.0);
    for _ in 0..60 {
        game.app.run_ticks(1);
        top = top.max(game.at(walker).y);
    }
    // Its middle is 0.9 above its feet.
    near(top, 3.9, 0.15);
}

/// A floor that is loaded from chunk -2 up to another one.
struct Half(AtomicI32);

impl BlockSource for Half {
    fn layers(&self) -> std::ops::Range<i32> {
        -2..6
    }
    fn is_loaded(&self, chunk: IVec3) -> bool {
        (-2..self.0.load(Ordering::Relaxed)).contains(&chunk.x)
    }
    fn chunk(&self, chunk: IVec3) -> Solid {
        if chunk.y < 0 {
            Solid::FULL
        } else {
            Solid::OPEN
        }
    }
    fn cell(&self, cell: IVec3) -> Cell {
        match cell.y < 0 && self.is_loaded(cell.div_euclid(IVec3::splat(16))) {
            true => Cell::Full,
            false => Cell::Open,
        }
    }
}

/// What flies towards chunks that are not loaded yet waits at their edge, and
/// then goes on as fast as before.
#[test]
fn a_plane_waits_for_the_land_ahead_and_keeps_its_speed() {
    for (speed, fast) in [(48.0, true), (48.0, false), (5.0, true)] {
        let ground = Arc::new(Half(AtomicI32::new(2)));
        let mut game = own(ground.clone());
        let world = game.app.world_mut();
        world.resource_mut::<PhysicsSettings>().gravity = Vec3::ZERO;
        let body = Body {
            fast,
            ..Body::default()
        };
        let at = Transform::from_xyz(20.0 - speed * 0.25, 20.3, 0.0);
        let plane = world
            .spawn((VoxelWorld::grid("blocks.toml"), body, at))
            .id();
        // Something tied to it waits with it.
        let tail = (
            Transform::from_xyz(-1.0, 3.0, 2.0),
            Collider::cuboid(1.0, 1.0, 1.0),
            Body::default(),
            Joint::default(),
            ChildOf(plane),
        );
        let tail = world.spawn(tail).id();
        load_now(world);
        let mut blocks = world.get_mut::<Voxels>(plane).unwrap();
        let wings = IVec3::new(6, 0, 9);
        blocks.fill(IVec3::ZERO, wings, "stone").unwrap();
        game.app.run_ticks(2);
        for e in [plane, tail] {
            let mut velocity = game.app.world_mut().get_mut::<Velocity>(e).unwrap();
            velocity.linear = Vec3::X * speed;
        }
        game.app.run_ticks(40);
        let front = game.at(plane).x + 7.0;
        assert!(
            (32.0 - speed * 0.05 - 0.1..32.05).contains(&front),
            "{front}"
        );
        ground.0.store(6, Ordering::Relaxed);
        let world = game.app.world_mut();
        let blocks = world.get::<SolidBlocks>(game.world).unwrap();
        for (x, y, z) in
            (2..6).flat_map(|x| (-2..6).flat_map(move |y| (-2..4).map(move |z| (x, y, z))))
        {
            blocks.changed(IVec3::new(x, y, z));
        }
        game.app.run_ticks(10);
        let now = game.at(plane);
        near(now.x + 7.0, front + speed * 0.5, speed * 0.06);
        near(now.y, 20.3, 0.05);
    }
}

/// A ship with an arm 6 long that turns towards the end of the loaded ground,
/// and the degrees it has turned.
fn turning_arm(x: f32) -> (Game, Entity, impl Fn(&Game) -> f32) {
    let mut game = own(Arc::new(Half(AtomicI32::new(2))));
    let world = game.app.world_mut();
    world.resource_mut::<PhysicsSettings>().gravity = Vec3::ZERO;
    let grid = |at: Vec3| {
        let at = Transform::from_translation(at);
        (VoxelWorld::grid("blocks.toml"), Body::default(), at)
    };
    let ship = world.spawn(grid(Vec3::new(x, 20.0, 0.0))).id();
    let hinge = Joint {
        joint: JointKind::Hinge {
            axis: [0.0, 0.0, -1.0],
            limits: [-180.0, 180.0],
        },
        motor_speed: 90.0,
        motor_force: 50_000.0,
        ..Joint::default()
    };
    let arm = grid(Vec3::new(10.5, 2.0, 0.0));
    let arm = world.spawn((arm, hinge, ChildOf(ship))).id();
    load_now(world);
    for (e, to) in [(ship, IVec3::new(9, 1, 9)), (arm, IVec3::new(0, 5, 0))] {
        let mut blocks = world.get_mut::<Voxels>(e).unwrap();
        blocks.fill(IVec3::ZERO, to, "stone").unwrap();
    }
    let angle = move |game: &Game| {
        let turn = game.app.world().get::<Transform>(arm).unwrap().rotation;
        let way = turn * Vec3::Y;
        way.x.atan2(way.y).to_degrees()
    };
    (game, arm, angle)
}

/// An arm of a ship that turns beside chunks that are not loaded, but never
/// reaches them: the ground ends at 32.
#[test]
fn a_part_that_only_comes_near_what_is_not_loaded_goes_on() {
    let (mut game, _, angle) = turning_arm(15.0);
    let mut last = 0.0;
    for tick in 0..30 {
        game.app.run_ticks(1);
        let now = angle(&game);
        assert!(tick < 3 || now > last + 2.0, "it stops at {now}");
        last = now;
    }
}

/// It bumps into them, which must not hold the ship for good.
#[test]
fn a_part_that_turns_into_what_is_not_loaded_can_turn_back() {
    let (mut game, arm, angle) = turning_arm(18.0);
    game.app.run_ticks(40);
    let furthest = angle(&game);
    assert!(furthest > 20.0, "{furthest}");
    let mut joint = game.app.world_mut().get_mut::<Joint>(arm).unwrap();
    joint.motor_speed = -90.0;
    game.app.run_ticks(15);
    let back = angle(&game);
    assert!(back < furthest - 20.0, "{furthest} {back}");
}

/// A ship over chunks that are not loaded was inside walls: it got pushed
/// about, and that took very long.
#[test]
fn a_ship_waits_until_the_ground_under_all_of_it_is_there() {
    let ground = Arc::new(Half(AtomicI32::new(2)));
    let mut game = own(ground.clone());
    let ship = (
        VoxelWorld::grid("blocks.toml"),
        Body::default(),
        Transform::from_xyz(-20.0, 20.0, 0.0),
        Velocity {
            linear: Vec3::Z * 4.0,
            ..Velocity::default()
        },
    );
    let ship = game.app.world_mut().spawn(ship).id();
    load_now(game.app.world_mut());
    let mut hull = game.app.world_mut().get_mut::<Voxels>(ship).unwrap();
    hull.fill(IVec3::ZERO, IVec3::new(79, 2, 19), "stone")
        .unwrap();
    // Its blocks are only known after the first tick.
    game.app.run_ticks(2);
    let start = game.at(ship);
    game.app.run_ticks(20);
    assert_eq!(game.at(ship), start);

    // It goes on as it was moving, and lands on the floor.
    ground.0.store(5, Ordering::Relaxed);
    let world = game.app.world_mut();
    let blocks = world.get::<SolidBlocks>(game.world).unwrap();
    for (x, y, z) in (2..5).flat_map(|x| (-2..6).flat_map(move |y| (-2..4).map(move |z| (x, y, z))))
    {
        blocks.changed(IVec3::new(x, y, z));
    }
    game.app.run_ticks(10);
    let at = game.at(ship);
    assert!((at.z - start.z - 2.0).abs() < 0.3, "{at}");
    assert!(
        (at.x - start.x).abs() < 0.01 && at.y < start.y - 0.5,
        "{at}"
    );
    game.app.run_ticks(150);
    near(game.at(ship).y, 0.0, 0.05);
}

/// One block world as the ground of several levels.
struct Shared(RwLock<Voxels>);

impl BlockSource for Shared {
    fn layers(&self) -> std::ops::Range<i32> {
        self.0.read().unwrap().layers()
    }
    fn is_loaded(&self, chunk: IVec3) -> bool {
        !self.0.read().unwrap().is_missing(chunk.x, chunk.z)
    }
    fn chunk(&self, chunk: IVec3) -> Solid {
        solid_chunk(&self.0.read().unwrap(), chunk)
    }
    fn cell(&self, cell: IVec3) -> Cell {
        solid_cell(&self.0.read().unwrap(), cell)
    }
    fn has_tall_cells(&self) -> bool {
        true
    }
}

#[test]
fn far_groups_are_exact_with_a_level_for_each_over_the_same_ground() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blocks.toml"), BLOCKS).unwrap();
    let mut app = App::new();
    app.set_time_source(TimeSource::Fixed(Duration::from_millis(50)));
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins((ComponentsPlugin, VoxelPlugin, PhysicsPlugin::three_d()));
    // One block world of the game's own, that every level asks.
    let ground = Shared(RwLock::new({
        let blocks = BlockSet::from_toml(BLOCKS).unwrap();
        let by_hand = VoxelsConfig {
            by_hand: true,
            own_light: true,
            bottom: -16,
            height: 32,
            ..VoxelsConfig::default()
        };
        Voxels::new(VoxelSetup::new(blocks), by_hand)
    }));
    let load = |ground: &Shared, around: DVec3| {
        let mut ground = ground.0.write().unwrap();
        let schema = ground.volume().schema().clone();
        let mut chunk = quasar_voxel::Chunk::new(&schema);
        chunk.write_all(&schema, ground.channels().block, &[1u16; 4096]);
        let middle = (around / 16.0).floor().as_ivec3();
        for (x, z) in (-3..=3).flat_map(|x| (-3..=3).map(move |z| (x, z))) {
            let column = [(-1, chunk.clone())];
            ground
                .insert_column(middle.x + x, middle.z + z, column)
                .unwrap();
        }
    };
    let ground = Arc::new(ground);
    let places = [DVec3::ZERO, DVec3::new(29_000_000.25, 0.0, -1_000_000.0)];
    let groups = places.map(|at| {
        load(&ground, at);
        let level = app.world_mut().spawn(Level::new("group")).id();
        let world = app.world_mut();
        world.spawn((
            SolidBlocks::new(ground.clone()),
            WorldPosition(DVec3::ZERO),
            ChildOf(level),
        ));
        world.spawn((WorldPosition(at), MovingOrigin::default(), ChildOf(level)));
        let ship = (
            VoxelWorld::grid("blocks.toml"),
            Body::default(),
            WorldPosition(at + DVec3::Y * 4.0),
            ChildOf(level),
        );
        let ship = world.spawn(ship).id();
        (InLevel::new(level), ship)
    });
    app.startup();
    load_now(app.world_mut());
    for (_, ship) in groups {
        let mut hull = app.world_mut().get_mut::<Voxels>(ship).unwrap();
        hull.fill(IVec3::ZERO, IVec3::new(9, 1, 9), "stone")
            .unwrap();
    }
    let place = |app: &App, ship| app.world().get::<WorldPosition>(ship).unwrap().0;
    app.run_ticks(80);
    for ((_, ship), at) in groups.into_iter().zip(places) {
        let off = place(&app, ship) - at;
        assert!(off.abs().max_element() < 0.03, "{off} from {at}");
    }

    // One flies off, and on into the level of a group near by.
    load(&ground, places[1] + DVec3::X * 900.0);
    let shapes = |app: &App, level: InLevel| -> Vec<*const ()> {
        let physics = app.world().resource::<Physics>().level(level).unwrap();
        let raw = physics.dim3().unwrap().raw();
        let bodies = raw.bodies.iter().flat_map(|(_, body)| body.colliders());
        bodies
            .map(|c| Arc::as_ptr(&raw.colliders[*c].shared_shape().0).cast())
            .collect()
    };
    let near_by = app.world_mut().spawn(Level::new("group")).id();
    let start = places[1] + DVec3::X * 900.0;
    let world = app.world_mut();
    // Without anything to follow, the game says where a level's zero is.
    set_origin(world, InLevel::new(near_by), start);
    let ship = groups[1].1;
    let speed = DVec3::new(20.0, 8.0, 0.0);
    world.entity_mut(ship).insert(Velocity {
        linear: speed.as_vec3(),
        ..Velocity::default()
    });
    app.run_ticks(1);
    let mut before = place(&app, ship);
    for tick in 0..6 {
        if tick == 3 {
            let (to, at) = (InLevel::new(near_by), app.world().get::<Transform>(ship));
            let mut at = *at.unwrap();
            at.translation = app.world().resource::<Origins>().to_local(to, before);
            let before = shapes(&app, groups[1].0);
            move_to_level(app.world_mut(), ship, to, at);
            app.run_ticks(1);
            // The finished shapes come along.
            assert!(!before.is_empty() && shapes(&app, groups[1].0).is_empty());
            assert_eq!(before, shapes(&app, to));
        } else {
            app.run_ticks(1);
        }
        let (now, fall) = (place(&app, ship), 9.81 * 0.05 * f64::from(tick + 2));
        let off = now - before - (speed - DVec3::Y * fall) * 0.05;
        assert!(off.abs().max_element() < 0.02, "tick {tick}: {off}");
        before = now;
    }
}

#[test]
fn things_stand_on_stairs_and_wait_for_columns_put_in_by_hand() {
    let stair = "[[block]]\nname = \"stair\"\ncolor = \"#888888\"\n\
        boxes = [[[0, 0, 0], [1, 0.5, 1]], [[0.5, 0.5, 0], [1, 1, 1]]]\n";
    let blocks = BlockSet::from_toml(stair).unwrap();
    let by_hand = VoxelsConfig {
        by_hand: true,
        own_light: true,
        bottom: -16,
        height: 32,
        ..VoxelsConfig::default()
    };
    let mut voxels = Voxels::new(VoxelSetup::new(blocks), by_hand);
    let schema = voxels.volume().schema().clone();
    let floor = |of: &Voxels| {
        let mut chunk = quasar_voxel::Chunk::new(&schema);
        chunk.write_all(&schema, of.channels().block, &[1u16; 4096]);
        [(-1, chunk)]
    };
    // The top of the floor goes up and down in steps, all to the east.
    voxels.insert_column(0, 0, floor(&voxels)).unwrap();
    let mut game = own(Own::floor());
    game.app.world_mut().despawn(game.world);
    game.world = game
        .app
        .world_mut()
        .spawn((voxels, Transform::IDENTITY))
        .id();
    let cube = |game: &mut Game, x| {
        let at = Transform::from_xyz(x, 3.0, 4.5);
        let shape = Collider::cuboid(0.3, 0.3, 0.3);
        game.app
            .world_mut()
            .spawn((Body::default(), shape, at))
            .id()
    };
    let (low, high, waits) = (
        cube(&mut game, 4.25),
        cube(&mut game, 6.75),
        cube(&mut game, 20.75),
    );
    game.app.run_ticks(60);
    near(game.at(low).y, -0.35, 0.02);
    near(game.at(high).y, 0.15, 0.02);
    assert_eq!(game.at(waits).y, 3.0);
    let mut voxels = game.blocks();
    let more = floor(&voxels);
    voxels.insert_column(1, 0, more).unwrap();
    voxels.remove_column(0, 0);
    game.app.run_ticks(60);
    near(game.at(waits).y, 0.15, 0.02);
    // Those over nothing wait where they are, for the ground to come back.
    near(game.at(low).y, -0.35, 0.02);
}

#[test]
fn a_fence_is_solid_higher_than_its_block() {
    let fence = "[[block]]\nname = \"fence\"\ncolor = \"#888888\"\n\
        box = [[0, 0, 0.4], [1, 1, 0.6]]\nsolid_boxes = [[[0, 0, 0.4], [1, 1.5, 0.6]]]\n";
    let fenced = || {
        let blocks = BlockSet::from_toml(fence).unwrap();
        let by_hand = VoxelsConfig {
            by_hand: true,
            bottom: -16,
            height: 32,
            ..VoxelsConfig::default()
        };
        let mut voxels = Voxels::new(VoxelSetup::new(blocks), by_hand);
        voxels.insert_column(0, 0, []).unwrap();
        // In the highest row of its chunk, so that it reaches into the next.
        for x in 0..16 {
            voxels.set(IVec3::new(x, -1, 4), "fence").unwrap();
        }
        voxels
    };
    let voxels = fenced();
    let blocked = |y: f32| {
        let low = Vec3::new(3.2, y, 4.45);
        voxels.is_blocked(low, low + 0.1)
    };
    assert_eq!((blocked(0.35), blocked(0.55)), (true, false));

    // As a world of Quasar's, and as one that physics asks.
    for is_own in [true, false] {
        let mut game = own(Arc::new(Shared(RwLock::new(fenced()))));
        if is_own {
            let world = game.app.world_mut();
            world.despawn(game.world);
            world.spawn((fenced(), Transform::IDENTITY));
        }
        let shape = Collider::cuboid(0.6, 0.6, 0.6);
        let at = Transform::from_xyz(5.5, 2.0, 4.5);
        let body = Body {
            lock_turn: [true; 3],
            ..Body::default()
        };
        let cube = game.app.world_mut().spawn((body, shape, at)).id();
        game.app.run_ticks(60);
        near(game.at(cube).y, 0.8, 0.02);
        let physics = game.app.world().resource::<Physics>();
        // The second one passes where physics has made nothing.
        for (x, y, hits) in [(3.5, 0.4, true), (12.5, 0.4, true), (12.5, 0.6, false)] {
            let hit = physics.cast_ray(Vec3::new(x, y, 1.0), Vec3::Z, 9.0);
            assert_eq!(hit.map(|h| h.normal), hits.then_some(Vec3::NEG_Z));
            if let Some(hit) = hit {
                near(hit.distance, 3.4, 1e-3);
            }
        }
        let low = physics.within(Vec3::new(12.5, 0.55, 4.5), 0.1);
        let high = physics.within(Vec3::new(12.5, 0.65, 4.5), 0.1);
        assert_eq!((low.len(), high.len()), (1, 0), "{is_own}");
    }
}

/// A game that has nothing for physics to do, or stops it, turns `PostTick`
/// off.
#[test]
fn physics_goes_on_after_its_schedule_was_off() {
    #[derive(Resource)]
    struct InUse(bool);

    let mut game = own(Own::floor());
    game.app
        .insert_resource(InUse(true))
        .add_schedule_condition(PostTick, |used: Res<InUse>| used.0)
        .add_schedule_condition(TickEnd, |used: Res<InUse>| used.0);
    let (cube, gone) = (game.cube(0.5, 6.0, 0.5), game.cube(4.5, 0.4, 0.5));
    game.app.run_ticks(5);
    game.app.world_mut().resource_mut::<InUse>().0 = false;
    let at = game.at(cube);
    // Frames forget what was removed.
    game.app.world_mut().despawn(gone);
    for _ in 0..20 {
        game.app.update();
    }
    assert_eq!(game.at(cube), at);
    let new = game.cube(4.5, 6.0, 0.5);
    game.app.world_mut().resource_mut::<InUse>().0 = true;
    game.app.run_ticks(80);
    // The one that is gone isn't in the way.
    near(game.at(cube).y, 0.4, 0.02);
    near(game.at(new).y, 0.4, 0.02);
}

#[test]
fn things_slide_further_on_slippery_blocks() {
    let mut game = flat();
    game.app.run_ticks(60);
    // Ice to the east, as deep as a whole chunk.
    let (a, b) = (IVec3::new(4, -20, -20), IVec3::new(12, -1, 30));
    game.blocks().fill(a, b, "ice").unwrap();
    let push = |game: &mut Game, x| {
        let slide = Velocity {
            linear: Vec3::new(0.0, 0.0, 3.0),
            ..Velocity::default()
        };
        let one = game.cube(x, 0.41, -10.0);
        game.app.world_mut().entity_mut(one).insert(slide);
        one
    };
    let (stone, ice) = (push(&mut game, -8.0), push(&mut game, 8.0));
    game.app.run_ticks(40);
    // v² / 2 µ g is 0.9 on stone. On ice it still goes after two seconds.
    near(game.at(stone).z, -9.1, 0.3);
    assert!(game.at(ice).z > -5.0, "{}", game.at(ice));
    // It stops soon where the ice is replaced.
    game.blocks().fill(a, b, "stone").unwrap();
    game.app.run_ticks(3);
    let from = game.at(ice).z;
    game.app.run_ticks(60);
    near(game.at(ice).z, from, 1.0);
}
