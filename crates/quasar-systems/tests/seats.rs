//! Seats in worlds that stand still, on ships of blocks and in 2D.
use quasar_components::physics::*;
use quasar_components::seat::{Seat, Sitting};
use quasar_components::{
    AssetRoot, ComponentsPlugin, GlobalTransform, InLevel, Level, Transform, level::move_to_level,
};
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Vec3};
use quasar_runtime::{App, TimeSource};
use quasar_systems::physics::{PhysicsPlugin, PhysicsSettings};
use quasar_systems::voxel::*;
use std::time::Duration;

const BLOCKS: &str = r##"
[[block]]
name = "stone"
color = "#808080"
[[block]]
name = "cushion"
color = "#a02020"
height = 0.5
"##;

/// How high the middle of someone is who sits on a cushion.
const SITS: f32 = 0.9;

struct Game {
    app: App,
    ground: Entity,
    _dir: tempfile::TempDir,
}

/// Endless stone with its top at 0.
fn game() -> Game {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blocks.toml"), BLOCKS).unwrap();
    let mut app = App::new();
    app.set_time_source(TimeSource::Fixed(Duration::from_millis(50)));
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins((VoxelPlugin, PhysicsPlugin::three_d()));
    let ground = VoxelWorld {
        distance: 3,
        ..VoxelWorld::new("blocks.toml")
    };
    let ground = app.world_mut().spawn(ground).id();
    app.world_mut().spawn(VoxelViewer::default());
    app.startup();
    app.run_ticks(2);
    let _dir = dir;
    Game { app, ground, _dir }
}

impl Game {
    fn fill(&mut self, grid: Entity, a: [i32; 3], b: [i32; 3], block: &str) {
        let mut blocks = self.app.world_mut().get_mut::<Voxels>(grid).unwrap();
        let (a, b) = (IVec3::from_array(a), IVec3::from_array(b));
        blocks.fill(a, b, block).unwrap();
    }

    /// A cushion at the start of the world, someone on it and a tick gone by.
    fn cushion(&mut self) -> (Entity, Entity) {
        self.fill(self.ground, [0, 0, 0], [0, 0, 0], "cushion");
        let seat = (Seat::default(), Transform::from_xyz(0.5, SITS, 0.5));
        let seat = self.app.world_mut().spawn(seat).id();
        let who = self.sitter(seat);
        (seat, who)
    }

    fn sitter(&mut self, seat: Entity) -> Entity {
        let who = (Character::default(), Collider::capsule(0.3, 1.8));
        let at = Transform::from_xyz(6.0, 0.9, 6.0);
        let who = self.app.world_mut().spawn((who, at)).id();
        self.app.run_ticks(3);
        self.app.world_mut().entity_mut(who).insert(Sitting(seat));
        self.app.run_ticks(3);
        who
    }

    fn get_out(&mut self, who: Entity) -> Vec3 {
        self.app.world_mut().entity_mut(who).remove::<Sitting>();
        self.at(who)
    }

    fn at(&self, e: Entity) -> Vec3 {
        self.app.world().get::<Transform>(e).unwrap().translation
    }

    fn global(&self, e: Entity) -> GlobalTransform {
        *self.app.world().get::<GlobalTransform>(e).unwrap()
    }

    fn state(&self, who: Entity) -> CharacterState {
        *self.app.world().get::<CharacterState>(who).unwrap()
    }

    /// 20 blocks wide and long, with walls and a roof.
    fn ship(&mut self, at: Transform) -> Entity {
        let world = self.app.world_mut();
        let ship = world.spawn((VoxelWorld::grid("blocks.toml"), at)).id();
        load_now(world);
        self.fill(ship, [-10, 0, -10], [9, 4, 9], "stone");
        self.fill(ship, [-9, 1, -9], [8, 3, 8], "air");
        self.app
            .world_mut()
            .entity_mut(ship)
            .insert(Body::default());
        ship
    }

    fn weightless(&mut self) {
        let mut settings = self.app.world_mut().resource_mut::<PhysicsSettings>();
        settings.gravity = Vec3::ZERO;
    }

    fn seat_on(&mut self, ship: Entity, at: Vec3) -> Entity {
        let seat = (Seat::default(), Transform::from_translation(at));
        self.app.world_mut().spawn((seat, ChildOf(ship))).id()
    }
}

#[track_caller]
fn near(a: Vec3, b: Vec3, room: f32) {
    assert!(a.abs_diff_eq(b, room), "{a} is not {b}");
}

#[test]
fn a_cushion_in_a_world_of_blocks() {
    let mut game = game();
    let (seat, who) = game.cushion();
    let world = game.app.world_mut();
    world.get_mut::<Character>(who).unwrap().walk = Vec3::X * 5.0;
    game.app.run_ticks(20);
    near(game.at(who), game.at(seat), 1e-3);
    game.app.world_mut().get_mut::<Character>(who).unwrap().walk = Vec3::ZERO;
    let out = game.get_out(who);
    near(out, Vec3::new(-1.3, 0.95, 0.5), 0.01);
    game.app.run_ticks(5);
    near(game.at(who), Vec3::new(-1.3, 0.9, 0.5), 0.05);
    assert!(game.state(who).on_ground);
}

#[test]
fn nobody_gets_out_through_a_wall() {
    let mut game = game();
    let (seat, who) = game.cushion();
    // There is room behind the wall.
    let exit = [-2.3, 0.0, 0.0];
    game.app.world_mut().entity_mut(seat).insert(Seat { exit });
    game.fill(game.ground, [-1, 0, -4], [-1, 3, 4], "stone");
    game.app.run_ticks(2);
    near(game.get_out(who), Vec3::new(2.8, 0.95, 0.5), 0.01);
}

#[test]
fn a_room_of_three_blocks() {
    let mut game = game();
    let (_, who) = game.cushion();
    game.fill(game.ground, [-4, 0, -4], [4, 5, 4], "stone");
    game.fill(game.ground, [-1, 0, -1], [1, 2, 1], "air");
    game.fill(game.ground, [0, 0, 0], [0, 0, 0], "cushion");
    game.app.run_ticks(2);
    let out = game.get_out(who);
    assert!((-0.7..-0.2).contains(&out.x), "{out}");
    game.app.run_ticks(10);
    let at = game.at(who);
    assert!((at.y - 0.9).abs() < 0.05, "{at}");
    assert!(game.state(who).on_ground);
}

#[test]
fn a_nook_as_wide_as_the_cushion() {
    let mut game = game();
    let (_, who) = game.cushion();
    game.fill(game.ground, [-4, 0, -4], [4, 5, 4], "stone");
    game.fill(game.ground, [0, 0, 0], [0, 2, 0], "air");
    game.fill(game.ground, [0, 0, 0], [0, 0, 0], "cushion");
    game.app.run_ticks(2);
    game.get_out(who);
    game.app.run_ticks(10);
    // On the cushion.
    near(game.at(who), Vec3::new(0.5, 1.4, 0.5), 0.16);
}

#[test]
fn a_cushion_that_breaks_leaves_nobody_in_the_ground() {
    let mut game = game();
    let (seat, who) = game.cushion();
    // Lower than someone's middle.
    let low = Transform::from_xyz(0.5, 0.4, 0.5);
    game.app.world_mut().entity_mut(seat).insert(low);
    game.app.run_ticks(2);
    game.app.world_mut().entity_mut(seat).despawn();
    game.fill(game.ground, [0, 0, 0], [0, 0, 0], "air");
    game.app.run_ticks(10);
    assert!(game.app.world().get::<Sitting>(who).is_none());
    let at = game.at(who);
    assert!((at.y - 0.9).abs() < 0.05, "{at}");
    assert!(game.state(who).on_ground);
}

#[test]
fn a_seat_on_a_ship_that_flies_and_turns() {
    let mut game = game();
    game.weightless();
    let ship = game.ship(Transform::from_xyz(0.0, 60.0, 0.0));
    let seat = game.seat_on(ship, Vec3::new(0.0, 1.9, 0.0));
    let who = game.sitter(seat);
    let speed = Velocity {
        linear: Vec3::new(0.0, 0.0, -50.0),
        angular: Vec3::new(0.0, 40.0, 0.0),
    };
    game.app.world_mut().entity_mut(ship).insert(speed);
    for _ in 0..20 {
        game.app.run_ticks(1);
        let on = game.global(ship).transform_point(Vec3::new(0.0, 1.9, 0.0));
        near(game.global(who).translation(), on, 0.01);
    }
    assert!(game.at(who).z < -40.0);
    // Nobody pushes the ship from inside.
    let now = *game.app.world().get::<Velocity>(ship).unwrap();
    near(now.linear, speed.linear, 0.5);
}

#[test]
fn standing_up_on_a_ship_at_full_speed() {
    for (wall, weightless) in [(false, false), (true, false), (false, true)] {
        let mut game = game();
        if weightless {
            game.weightless();
        }
        let ship = game.ship(Transform::from_xyz(0.0, 60.0, 30.0));
        let body = Body {
            gravity: 0.0,
            ..Body::default()
        };
        let speed = Velocity {
            linear: Vec3::new(0.0, 0.0, -50.0),
            ..Velocity::default()
        };
        game.app.world_mut().entity_mut(ship).insert(body);
        let seat = game.seat_on(ship, Vec3::new(0.5, 1.9, 0.5));
        if wall {
            // Of the ship, next to the seat.
            game.fill(ship, [-1, 1, -4], [-1, 3, 4], "stone");
        }
        let who = game.sitter(seat);
        game.app.world_mut().entity_mut(ship).insert(speed);
        game.app.run_ticks(10);
        game.get_out(who);
        game.app.run_ticks(10);
        let on = game.global(ship).0.inverse();
        let on = on.transform_point3(game.at(who));
        let x = if wall { 2.3 } else { -1.3 };
        near(on, Vec3::new(x, 1.9, 0.5), 0.1);
        assert_eq!(game.state(who).on_ground, !weightless);
    }
}

#[test]
fn a_seat_that_goes_to_another_level_takes_them_along() {
    let mut game = game();
    game.weightless();
    let cave = game.app.world_mut().spawn(Level::new("cave")).id();
    let ship = game.ship(Transform::from_xyz(0.0, 60.0, 0.0));
    let seat = game.seat_on(ship, Vec3::new(0.0, 1.9, 0.0));
    let who = game.sitter(seat);
    let there = Transform::from_xyz(5.0, 20.0, 0.0);
    move_to_level(game.app.world_mut(), ship, InLevel::new(cave), there);
    game.app.run_ticks(3);
    let level = *game.app.world().get::<InLevel>(who).unwrap();
    assert_eq!(level, InLevel::new(cave));
    near(
        game.global(who).translation(),
        Vec3::new(5.0, 21.9, 0.0),
        0.01,
    );
    game.get_out(who);
    game.app.run_ticks(3);
    assert!(game.app.world().get::<CharacterState>(who).is_some());
}

#[test]
fn a_bench_in_2d() {
    let mut app = App::new();
    app.set_time_source(TimeSource::Fixed(Duration::from_millis(50)));
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::two_d()));
    let world = app.world_mut();
    let floor = Collider::rectangle(40.0, 1.0);
    world.spawn((floor, Transform::from_xyz(0.0, -0.5, 0.0)));
    let wall = Collider::rectangle(1.0, 9.0);
    world.spawn((wall, Transform::from_xyz(-1.5, 4.5, 0.0)));
    let bench = (Seat::default(), Transform::from_xyz(0.0, 1.2, 1.0));
    let bench = world.spawn(bench).id();
    let who = (Character::default(), Collider::capsule(0.3, 1.8));
    let who = (who, Transform::from_xyz(6.0, 0.9, 4.0), Sitting(bench));
    let who = world.spawn(who).id();
    app.run_ticks(5);
    let at = |app: &App| app.world().get::<Transform>(who).unwrap().translation;
    // Z is what is drawn in front, and stays.
    near(at(&app), Vec3::new(0.0, 1.2, 4.0), 1e-3);
    app.world_mut().entity_mut(who).remove::<Sitting>();
    app.run_ticks(5);
    near(at(&app), Vec3::new(1.8, 0.9, 4.0), 0.05);
}
