//! Things made of blocks: ships, vehicles and what breaks off them.
use quasar_components::{
    AssetRoot, GlobalTransform, InLevel, MovingOrigin, Transform, WorldPosition,
};
use quasar_ecs::prelude::*;
use quasar_math::{DVec3, IVec3, Quat, Vec3};
use quasar_runtime::{App, TimeSource};
use quasar_systems::physics::*;
use quasar_systems::voxel::*;
use std::sync::Arc;
use std::time::Duration;

const BLOCKS: &str = r##"
[[block]]
name = "stone"
color = "#808080"
[[block]]
name = "lead"
color = "#404050"
density = 9.0
[[block]]
name = "sign"
color = "#ffffff"
solid = false
mass = 1.0
[[block]]
name = "flower"
color = "#ffffff"
solid = false
[[block]]
name = "beam"
color = "#a0a0a0"
height = 0.5
mass = 1.0
[[block]]
name = "slab"
color = "#a0a0a0"
height = 0.5
[[block]]
name = "pane"
color = "#a0a0a0"
height = 0.125
[[block]]
name = "lamp"
color = "#ffffff"
light = 14
"##;

struct Game {
    app: App,
    _dir: tempfile::TempDir,
}

/// The pieces that broke off, in order.
#[derive(Resource, Default)]
struct Pieces(Vec<VoxelSplit>);

fn space() -> Game {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blocks.toml"), BLOCKS).unwrap();
    let mut app = App::new();
    app.set_time_source(TimeSource::Fixed(Duration::from_millis(50)));
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins((VoxelPlugin, PhysicsPlugin::three_d()));
    app.init_resource::<Pieces>();
    app.world_mut()
        .add_observer(|split: On<VoxelSplit>, mut pieces: ResMut<Pieces>| {
            pieces.0.push(*split);
        });
    app.world_mut().spawn(VoxelViewer::default());
    app.startup();
    Game { app, _dir: dir }
}

fn no_gravity() -> Game {
    let mut game = space();
    let mut settings = game.app.world_mut().resource_mut::<PhysicsSettings>();
    settings.gravity = Vec3::ZERO;
    game
}

impl Game {
    fn ground(&mut self) -> Entity {
        let world = VoxelWorld {
            distance: 3,
            ..VoxelWorld::new("blocks.toml")
        };
        self.app.world_mut().spawn(world).id()
    }

    /// A box of stone of `size` blocks.
    fn grid(&mut self, size: IVec3, at: Transform) -> Entity {
        let grid = VoxelWorld::grid("blocks.toml");
        let e = self.app.world_mut().spawn((grid, at)).id();
        load_now(self.app.world_mut());
        self.blocks(e).fill(IVec3::ZERO, size - 1, "stone").unwrap();
        e
    }

    fn ship(&mut self, size: IVec3, at: Transform) -> Entity {
        let e = self.grid(size, at);
        self.app.world_mut().entity_mut(e).insert(Body::default());
        e
    }

    fn blocks(&mut self, e: Entity) -> Mut<'_, Voxels> {
        self.app.world_mut().get_mut::<Voxels>(e).unwrap()
    }

    fn get<C: Component + Clone>(&self, e: Entity) -> C {
        self.app.world().get::<C>(e).unwrap().clone()
    }

    fn at(&self, e: Entity) -> Vec3 {
        self.get::<Transform>(e).translation
    }

    fn physics(&self) -> &Physics {
        self.app.world().resource::<Physics>()
    }

    /// Its body in Rapier.
    fn body(&self, e: Entity) -> &quasar_physics::rapier3d::dynamics::RigidBody {
        let raw = self.physics().dim3().unwrap().raw();
        let all = raw.bodies.iter();
        let mut own = all.filter(|(_, b)| b.user_data == u128::from(e.to_bits()));
        own.next().unwrap().1
    }

    fn sleeps(&self, e: Entity) -> bool {
        self.body(e).is_sleeping()
    }

    fn pick(&self, from: Vec3, way: Vec3, reach: f32) -> Option<VoxelHit> {
        let world = self.app.world();
        let find = |e| Some((world.get::<Voxels>(e)?, world.get::<GlobalTransform>(e)?));
        let grids = world.resource::<VoxelGrids>();
        grids.pick(InLevel::MAIN, from, way, reach, find, |_, _| true)
    }
}

#[track_caller]
fn near(a: Vec3, b: Vec3, room: f32) {
    assert!(a.abs_diff_eq(b, room), "{a} is not {b}");
}

#[test]
fn a_ship_falls_lands_and_rests_on_the_world() {
    let mut game = space();
    game.ground();
    // Wider than a chunk, so that it has several.
    let ship = game.ship(IVec3::new(20, 3, 4), Transform::from_xyz(-10.0, 2.0, 0.3));
    game.app.run_ticks(60);
    near(game.at(ship), Vec3::new(-10.0, 0.0, 0.3), 0.03);
    let body = game.body(ship);
    assert!((body.mass() - 240.0).abs() < 0.01, "{}", body.mass());
    near(body.local_center_of_mass(), Vec3::new(10.0, 1.5, 2.0), 1e-3);
    // Like one box of the same size.
    let box_ = quasar_physics::rapier3d::geometry::SharedShape::cuboid(10.0, 1.5, 2.0);
    let inertia = box_.mass_properties(1.0).principal_inertia();
    let mut own = body
        .mass_properties()
        .local_mprops
        .principal_inertia()
        .to_array();
    let mut right = inertia.to_array();
    own.sort_by(f32::total_cmp);
    right.sort_by(f32::total_cmp);
    for (a, b) in own.into_iter().zip(right) {
        assert!((a / b - 1.0).abs() < 1e-3, "{a} {b}");
    }

    // Something small lies on it, and rays and spheres find it.
    let cube = (Body::default(), Collider::cuboid(0.8, 0.8, 0.8));
    let at = Transform::from_xyz(5.0, 4.0, 2.0);
    let cube = game.app.world_mut().spawn((cube, at)).id();
    game.app.run_ticks(60);
    near(game.at(cube), Vec3::new(5.0, 3.4, 2.0), 0.05);
    let hit = game
        .physics()
        .cast_ray(Vec3::new(0.5, 9.0, 1.5), Vec3::NEG_Y, 20.0);
    let hit = hit.unwrap();
    assert_eq!((hit.entity, hit.collider), (ship, ship));
    near(hit.point, Vec3::new(0.5, 3.0, 1.5), 0.05);
    assert_eq!(game.physics().within(Vec3::new(0.0, 1.5, 2.0), 0.2), [ship]);
}

#[test]
fn heavy_blocks_and_partial_ones_count_by_what_they_are() {
    let mut game = no_gravity();
    let half = Transform::IDENTITY.with_scale(Vec3::splat(0.5));
    let ship = game.ship(IVec3::new(2, 1, 1), half);
    game.blocks(ship).set(IVec3::new(2, 0, 0), "lead").unwrap();
    game.blocks(ship).set(IVec3::new(0, 1, 0), "slab").unwrap();
    game.app.run_ticks(1);
    let body = game.body(ship);
    assert!((body.mass() - 11.5 / 8.0).abs() < 1e-4, "{}", body.mass());
    let middle = Vec3::new(2.0 + 22.5 + 0.25, 1.0 + 4.5 + 0.625, 5.75) / 11.5;
    near(body.local_center_of_mass(), middle * 0.5, 1e-4);

    // With a weight of its own, the blocks share that.
    game.app.world_mut().get_mut::<Body>(ship).unwrap().mass = 20.0;
    game.app.world_mut().get_mut::<Body>(ship).unwrap().drag = 0.1;
    game.blocks(ship).set(IVec3::new(0, 1, 0), "air").unwrap();
    game.app.run_ticks(1);
    let body = game.body(ship);
    assert!((body.mass() - 20.0).abs() < 1e-3, "{}", body.mass());
}

#[test]
fn what_rests_costs_nothing_until_something_changes() {
    let mut game = space();
    let ground = game.ground();
    let ship = game.ship(IVec3::new(5, 2, 5), Transform::from_xyz(0.0, 0.5, 0.0));
    game.app.run_ticks(100);
    assert!(game.sleeps(ship));
    let before = game.get::<Transform>(ship);
    game.app.world_mut().clear_trackers();
    game.app.run_ticks(20);
    assert_eq!(game.get::<Transform>(ship), before);

    // Digging in another chunk leaves it alone.
    let dig = |game: &mut Game, a: IVec3, b: IVec3| {
        game.blocks(ground).fill(a, b, "air").unwrap();
        game.app.run_ticks(1);
    };
    dig(&mut game, IVec3::new(18, -1, 12), IVec3::new(19, -1, 13));
    assert!(game.sleeps(ship));
    // Its own blocks changed.
    game.blocks(ship).set(IVec3::new(2, 2, 2), "stone").unwrap();
    game.app.run_ticks(1);
    assert!(!game.sleeps(ship));
    game.app.run_ticks(100);
    assert!(game.sleeps(ship));
    // Something lands on it.
    let cube = (Body::default(), Collider::cuboid(0.8, 0.8, 0.8));
    let at = Transform::from_xyz(1.0, 6.0, 1.0);
    game.app.world_mut().spawn((cube, at));
    let mut woke = false;
    for _ in 0..40 {
        game.app.run_ticks(1);
        woke |= !game.sleeps(ship);
    }
    assert!(woke);
    game.app.run_ticks(100);
    assert!(game.sleeps(ship));
    // The ground goes away under it.
    dig(&mut game, IVec3::new(-3, -4, -3), IVec3::new(8, -1, 8));
    game.app.run_ticks(60);
    assert!((game.at(ship).y + 4.0).abs() < 0.03, "{}", game.at(ship).y);
}

#[test]
fn a_ship_sleeps_while_its_engines_push() {
    for share in [Vec3::new(0.1, 0.8, 0.0), Vec3::new(0.0, 0.3, -0.2)] {
        let mut game = space();
        let ground = game.ground();
        let ship = game.ship(IVec3::new(9, 4, 5), Transform::from_xyz(0.0, 0.5, 0.0));
        game.app.run_ticks(1);
        let weight = game.body(ship).mass() * 9.81;
        game.app.world_mut().entity_mut(ship).insert(Force {
            push: share * weight,
            turn: Vec3::new(0.0, 0.0, 0.2) * weight,
        });
        game.app.run_ticks(100);
        assert!(game.sleeps(ship));
        let before = game.at(ship);
        // The ground below it goes.
        let (from, to) = (IVec3::new(-4, -6, -4), IVec3::new(14, -1, 10));
        game.blocks(ground).fill(from, to, "air").unwrap();
        game.app.run_ticks(20);
        assert!(game.at(ship).y < before.y - 0.5, "{}", game.at(ship));
    }
}

#[test]
fn a_ship_cut_in_two_goes_on_as_two() {
    let mut game = no_gravity();
    let start = Transform::from_xyz(3.0, 5.0, -2.0).with_rotation(Quat::from_rotation_y(0.4));
    let ship = game.ship(IVec3::new(21, 1, 1), start);
    let speed = Velocity {
        linear: Vec3::new(1.0, 0.5, 0.0),
        angular: Vec3::new(0.0, 0.0, 40.0),
    };
    game.app.world_mut().entity_mut(ship).insert(speed);
    game.app.run_ticks(5);
    // Where two of its cells are, and how fast they go.
    let place = |game: &Game, e: Entity, cell: f32| {
        let at = Vec3::new(cell, 0.5, 0.5);
        game.get::<Transform>(e).affine().transform_point3(at)
    };
    let (a, b) = (place(&game, ship, 2.5), place(&game, ship, 14.0));
    let c = place(&game, ship, 5.5);
    game.app.run_ticks(1);
    let step = |now: Vec3, before: Vec3| now - before;
    let (da, db) = (
        step(place(&game, ship, 2.5), a),
        step(place(&game, ship, 14.0), b),
    );
    let dc = step(place(&game, ship, 5.5), c);
    let momentum = game.body(ship).mass() * game.get::<Velocity>(ship).linear;
    game.blocks(ship).set(IVec3::new(5, 0, 0), "air").unwrap();
    let (a, b) = (place(&game, ship, 2.5), place(&game, ship, 14.0));
    game.app.run_ticks(1);
    let pieces = &game.app.world().resource::<Pieces>().0;
    let [VoxelSplit { from, piece }] = pieces[..] else {
        panic!("{pieces:?}");
    };
    assert_eq!(from, ship);
    // The larger part stays, and both move on as they did.
    assert_eq!(
        game.blocks(piece).bounds(),
        Some((IVec3::ZERO, IVec3::splat(15)))
    );
    assert_eq!(game.blocks(piece).name(IVec3::new(4, 0, 0)), "stone");
    assert_eq!(game.blocks(piece).name(IVec3::new(6, 0, 0)), "air");
    assert_eq!(game.blocks(ship).name(IVec3::new(4, 0, 0)), "air");
    near(place(&game, piece, 2.5) - a, da, 0.012);
    near(place(&game, ship, 14.0) - b, db, 0.012);
    let part = |e: Entity| game.body(e).mass() * game.get::<Velocity>(e).linear;
    // What the block had that is gone.
    let lost = dc / 0.05;
    near(part(piece) + part(ship), momentum - lost, 0.6);
    let mass = game.body(piece).mass() + game.body(ship).mass();
    assert!((mass - 20.0).abs() < 1e-3, "{mass}");
    // They fly apart for good, and the piece can be cut again.
    game.app.run_ticks(20);
    assert!(place(&game, piece, 4.5).distance(place(&game, ship, 6.5)) > 2.1);
    game.blocks(piece).set(IVec3::new(2, 0, 0), "air").unwrap();
    game.app.run_ticks(1);
    assert_eq!(game.app.world().resource::<Pieces>().0.len(), 2);
    // All made of the same blocks, once.
    let (x, y) = (
        game.blocks(piece).blocks().clone(),
        game.blocks(ship).blocks().clone(),
    );
    assert!(Arc::ptr_eq(&x, &y));
}

#[test]
fn a_fixed_weight_is_shared_out_and_some_grids_never_split() {
    let mut game = no_gravity();
    let ship = game.ship(IVec3::new(9, 1, 1), Transform::IDENTITY);
    game.app.world_mut().get_mut::<Body>(ship).unwrap().mass = 80.0;
    game.app.run_ticks(1);
    let cells: Vec<IVec3> = (0..3).map(|x| IVec3::new(x, 0, 0)).collect();
    let piece = split_off(game.app.world_mut(), ship, &cells).unwrap();
    assert!(split_off(game.app.world_mut(), ship, &cells).is_none());
    game.app.run_ticks(1);
    assert!((game.body(piece).mass() - 80.0 / 3.0).abs() < 1e-3);
    assert!((game.body(ship).mass() - 160.0 / 3.0).abs() < 1e-3);

    let mut settings = game.app.world_mut().get_mut::<VoxelWorld>(ship).unwrap();
    settings.splits = false;
    game.blocks(ship).set(IVec3::new(5, 0, 0), "air").unwrap();
    game.app.run_ticks(2);
    assert_eq!(game.app.world().resource::<Pieces>().0.len(), 1);
}

#[test]
fn a_ray_finds_the_nearest_block_of_all_grids() {
    let mut game = no_gravity();
    let ground = game.ground();
    let mut ships = Vec::new();
    for i in 0..60 {
        let at = Transform::from_xyz(8.0 * i as f32, 20.0, 0.0)
            .with_rotation(Quat::from_rotation_z(0.1 * i as f32));
        ships.push(game.ship(IVec3::splat(2), at));
    }
    game.app.run_ticks(2);
    for (i, ship) in ships.iter().enumerate() {
        let at = game.get::<Transform>(*ship);
        let above = at.affine().transform_point3(Vec3::new(1.5, 5.0, 0.5));
        let down = at.rotation * Vec3::NEG_Y;
        let hit = game.pick(above, down, 100.0).unwrap();
        assert_eq!((hit.entity, hit.cell), (*ship, IVec3::new(1, 1, 0)), "{i}");
        assert_eq!(hit.face, Some(quasar_voxel::Face::PosY));
        assert!((hit.distance - 3.0).abs() < 1e-3, "{}", hit.distance);
    }
    let hit = game.pick(Vec3::new(4.0, 30.0, 0.5), Vec3::NEG_Y, 100.0);
    assert_eq!(hit.unwrap().entity, ground, "between two of them");
    assert_eq!(game.pick(Vec3::new(4.0, 30.0, 0.5), Vec3::Y, 1e6), None);
    // It knows where one went, and that it is gone.
    let mut at = game.app.world_mut().get_mut::<Transform>(ships[0]).unwrap();
    at.translation = Vec3::new(0.0, 60.0, 0.0);
    game.app.run_ticks(1);
    let ray = |game: &Game| game.pick(Vec3::new(1.0, 90.0, 1.0), Vec3::NEG_Y, 50.0);
    assert_eq!(ray(&game).unwrap().entity, ships[0]);
    game.app.world_mut().despawn(ships[0]);
    game.app.run_ticks(1);
    assert!(ray(&game).is_none());
}

#[test]
fn a_grid_without_a_body_is_where_its_transform_says() {
    let mut game = space();
    let lift = game.grid(IVec3::new(4, 1, 4), Transform::from_xyz(0.0, 10.0, 0.0));
    let cube = (Body::default(), Collider::cuboid(0.8, 0.8, 0.8));
    let at = Transform::from_xyz(2.0, 12.0, 2.0);
    let cube = game.app.world_mut().spawn((cube, at)).id();
    game.app.run_ticks(80);
    near(game.at(cube), Vec3::new(2.0, 11.4, 2.0), 0.03);
    assert!(game.sleeps(cube));
    assert_eq!(game.at(lift).y, 10.0);
    // What rests on it notices that it went.
    game.app
        .world_mut()
        .get_mut::<Transform>(lift)
        .unwrap()
        .translation
        .y = 7.0;
    game.app.run_ticks(40);
    near(game.at(cube), Vec3::new(2.0, 8.4, 2.0), 0.03);

    // Two grids on one body are one thing.
    let one = game.ship(IVec3::new(3, 1, 1), Transform::from_xyz(30.0, 5.0, 0.0));
    let other = game.grid(IVec3::ONE, Transform::from_xyz(3.0, 0.0, 0.0));
    game.app.world_mut().entity_mut(other).insert(ChildOf(one));
    game.app.run_ticks(2);
    let body = game.body(one);
    assert!((body.mass() - 4.0).abs() < 1e-3, "{}", body.mass());
    near(body.local_center_of_mass(), Vec3::new(2.0, 0.5, 0.5), 1e-3);
    let hit = game
        .physics()
        .cast_ray(Vec3::new(33.5, 9.0, 0.5), Vec3::NEG_Y, 20.0);
    let hit = hit.unwrap();
    assert_eq!((hit.entity, hit.collider), (one, other));
}

#[test]
fn a_ship_lands_far_away_as_well_as_near() {
    let mut game = space();
    let far = DVec3::new(3.0e8, 0.0, -2.0e8);
    let ground = game.grid(IVec3::new(12, 1, 12), Transform::IDENTITY);
    game.app
        .world_mut()
        .entity_mut(ground)
        .insert(WorldPosition(far));
    let ship = game.ship(IVec3::new(4, 2, 4), Transform::IDENTITY);
    let above = WorldPosition(far + DVec3::new(4.25, 2.0, 4.5));
    let near_it = (above, MovingOrigin::default());
    game.app.world_mut().entity_mut(ship).insert(near_it);
    game.app.run_ticks(80);
    let at = game.get::<WorldPosition>(ship).0 - far;
    assert!(at.abs_diff_eq(DVec3::new(4.25, 1.0, 4.5), 0.02), "{at}");
    assert!(game.sleeps(ship));
    // Cut in two, the piece is there too.
    let cells = [IVec3::ZERO];
    let piece = split_off(game.app.world_mut(), ship, &cells).unwrap();
    game.app.run_ticks(1);
    let at = game.get::<WorldPosition>(piece).0 - far;
    assert!(at.abs_diff_eq(DVec3::new(4.25, 1.0, 4.5), 0.05), "{at}");
}

#[test]
fn ships_collide_with_each_other() {
    let mut game = no_gravity();
    let one = game.ship(IVec3::new(4, 4, 4), Transform::IDENTITY);
    let other = game.ship(IVec3::new(4, 4, 4), Transform::from_xyz(10.0, 0.0, 0.0));
    let speed = Velocity {
        linear: Vec3::new(8.0, 0.0, 0.0),
        ..Velocity::default()
    };
    game.app.world_mut().entity_mut(one).insert(speed);
    game.app.run_ticks(60);
    let (a, b) = (game.at(one).x, game.at(other).x);
    assert!(b - a > 3.95 && b > 15.0, "{a} {b}");
    let speeds = [one, other].map(|e| game.get::<Velocity>(e).linear.x);
    assert!((speeds[0] + speeds[1] - 8.0).abs() < 0.1, "{speeds:?}");
}

/// Red light and sky light at a point.
fn light_here(game: &mut Game, point: Vec3) -> (u8, u8) {
    let world = game.app.world_mut();
    let mut grids = world.query::<(&Voxels, &GlobalTransform, Option<&VoxelLight>)>();
    let light = light_at(point, grids.iter(world));
    (light[0], light[3])
}

#[test]
fn ships_and_the_world_light_each_other() {
    let mut game = no_gravity();
    game.ground();
    // A closed room with a lamp on its roof, turned, over the ground.
    let turned = Transform::from_xyz(0.0, 4.0, 0.0).with_rotation(Quat::from_rotation_y(0.5));
    let ship = game.grid(IVec3::new(5, 4, 5), turned);
    let mut blocks = game.blocks(ship);
    blocks.fill(IVec3::ONE, IVec3::new(3, 2, 3), "air").unwrap();
    blocks.set(IVec3::new(2, 4, 2), "lamp").unwrap();
    game.app.run_ticks(2);
    let to = |game: &Game, cell: [f32; 3]| {
        let at = game.get::<GlobalTransform>(ship);
        at.0.transform_point3(Vec3::from(cell))
    };
    // Dark inside, bright on the roof, and light from the sides below.
    let (room, roof) = (to(&game, [2.5, 1.5, 2.5]), to(&game, [1.5, 4.5, 2.5]));
    assert_eq!(light_here(&mut game, room), (0, 0));
    assert_eq!(light_here(&mut game, roof), (13, 15));
    let below = to(&game, [2.5, -0.5, 2.5]);
    let shade = light_here(&mut game, below).1;
    assert!((8..15).contains(&shade), "{shade}");
    // The ground is in its shadow, and the lamp shines around it.
    let ground = to(&game, [2.5, -3.5, 2.5]);
    assert!(light_here(&mut game, ground).1 < 13);
    let beside = to(&game, [7.5, 4.5, 2.5]);
    assert_eq!(light_here(&mut game, beside), (9, 15));

    // A door: light comes in.
    let mut blocks = game.blocks(ship);
    blocks.set(IVec3::new(0, 1, 2), "air").unwrap();
    game.app.run_ticks(1);
    assert!(light_here(&mut game, room).1 > 5);

    // It goes, and its light with it, at once and without any work.
    let old = game.app.world().get::<VoxelLight>(ship).unwrap();
    let (_, around) = old.world().unwrap();
    let world = game.app.world_mut();
    world.get_mut::<Transform>(ship).unwrap().translation.x = 24.0;
    game.app.run_ticks(1);
    assert_eq!(light_here(&mut game, ground), (0, 15));
    assert_eq!(light_here(&mut game, beside), (0, 15));
    let there = to(&game, [7.5, 4.5, 2.5]);
    assert_eq!(light_here(&mut game, there), (9, 15));
    let new = game.app.world().get::<VoxelLight>(ship).unwrap();
    assert_ne!(new.world().unwrap().1, around);
    // On its side, the sky is on another side of it.
    let world = game.app.world_mut();
    let mut at = world.get_mut::<Transform>(ship).unwrap();
    at.rotation = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
    game.app.run_ticks(1);
    let up = game.app.world().get::<VoxelLight>(ship).unwrap().up();
    assert!(up.distance(Vec3::X) < 1e-3, "{up}");
    let under = to(&game, [-3.5, 1.5, 1.5]);
    assert!(light_here(&mut game, under).1 < 14);
    game.app.world_mut().despawn(ship);
    game.app.run_ticks(1);
    assert_eq!(light_here(&mut game, under), (0, 15));
}

#[test]
fn a_ship_keeps_its_light_when_worlds_come_and_go() {
    let mut game = no_gravity();
    let ship = game.grid(IVec3::new(3, 1, 3), Transform::from_xyz(0.0, 3.0, 0.0));
    game.blocks(ship).set(IVec3::Y, "lamp").unwrap();
    game.app.run_ticks(2);
    let (below, beside) = (Vec3::new(1.5, 2.5, 1.5), Vec3::new(1.5, 4.5, 0.5));
    let world_of = |game: &Game| game.app.world().get::<VoxelLight>(ship).unwrap().world();
    assert_eq!(world_of(&game), None);
    assert_eq!(light_here(&mut game, below).1, 13);
    assert_eq!(light_here(&mut game, beside), (13, 15));
    let ground = game.ground();
    game.app.run_ticks(3);
    assert_eq!(world_of(&game).unwrap().0, ground);
    assert_eq!(light_here(&mut game, beside), (13, 15));
    game.app.world_mut().despawn(ground);
    game.app.run_ticks(1);
    assert_eq!(world_of(&game), None);
    // Its blocks are read again.
    let mut settings = game.app.world_mut().get_mut::<VoxelWorld>(ship).unwrap();
    settings.seed = 7;
    game.app.run_ticks(3);
    game.blocks(ship).set(IVec3::Y, "lamp").unwrap();
    game.app.run_ticks(1);
    assert_eq!(light_here(&mut game, beside).0, 13);
    game.app.world_mut().resource_mut::<VoxelLighting>().on = false;
    game.app.run_ticks(2);
    assert!(game.app.world().get::<VoxelLight>(ship).is_none());
}

#[test]
fn a_large_ship_gets_its_light_from_another_thread() {
    let mut game = no_gravity();
    let size = IVec3::new(100, 10, 40);
    let ship = game.grid(size, Transform::IDENTITY);
    let deck = Vec3::new(50.5, -0.5, 20.5);
    for _ in 0..2000 {
        game.app.run_ticks(1);
        if light_here(&mut game, deck).1 == 0 {
            let light = game.app.world().get::<VoxelLight>(ship).unwrap();
            assert!(light.grid().is_some());
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("no light");
}

/// An arm of grids, each tied to the one before it and the first to the
/// spot it is at. Returns how far its end sank within 10 seconds.
fn sag(joint_steps: u8) -> f32 {
    let mut game = space();
    let mut above = None;
    for i in 0..8 {
        let at = if i == 0 {
            Vec3::Y * 100.0
        } else {
            Vec3::X * 6.0
        };
        let part = game.ship(IVec3::new(6, 1, 1), Transform::from_translation(at));
        let joint = Joint {
            anchor: [0.0, 0.5, 0.5],
            ..Joint::default()
        };
        let mut entity = game.app.world_mut().entity_mut(part);
        entity.insert((
            joint,
            Body {
                joint_steps,
                ..Body::default()
            },
        ));
        if let Some(above) = above {
            entity.insert(ChildOf(above));
        }
        above = Some(part);
    }
    game.app.run_ticks(200);
    let end = game.get::<GlobalTransform>(above.unwrap()).translation();
    (end - Vec3::new(42.0, 100.0, 0.0)).length()
}

#[test]
fn joints_tie_grids_and_more_steps_keep_a_long_arm_up() {
    let (few, many) = (sag(0), sag(16));
    assert!(few < 4.0, "{few}");
    assert!(many < 0.3, "{many}");
}

#[test]
fn a_door_of_blocks_turns_on_the_ship_it_is_tied_to() {
    let mut game = no_gravity();
    let ship = game.ship(IVec3::new(8, 4, 8), Transform::IDENTITY);
    let door = game.ship(IVec3::new(1, 3, 3), Transform::from_xyz(8.0, 0.0, 0.0));
    game.app.world_mut().entity_mut(door).insert((
        ChildOf(ship),
        Joint {
            joint: JointKind::Hinge {
                axis: [0.0, 1.0, 0.0],
                limits: [0.0, 90.0],
            },
            motor_speed: 90.0,
            motor_force: 1000.0,
            ..Joint::default()
        },
    ));
    game.app.run_ticks(60);
    let turned = game.get::<Transform>(door);
    let angle = turned.rotation.to_axis_angle();
    assert!((angle.1.to_degrees() - 90.0).abs() < 3.0, "{angle:?}");
    near(turned.translation, Vec3::new(8.0, 0.0, 0.0), 0.05);
}

/// Two arms of blocks in a row, held sideways by motors.
fn motor_arms(game: &mut Game, force: f32, target: [Option<f32>; 2]) -> [Entity; 2] {
    let mut above = None;
    let lengths = [3, 2];
    [0, 1].map(|i| {
        let at = [Vec3::Y * 100.0, Vec3::X * 3.0][i];
        let part = game.ship(
            IVec3::new(lengths[i], 1, 1),
            Transform::from_translation(at),
        );
        let mut entity = game.app.world_mut().entity_mut(part);
        entity.insert(Joint {
            joint: JointKind::Hinge {
                axis: [0.0, 0.0, 1.0],
                limits: [0.0; 2],
            },
            anchor: [0.0, 0.5, 0.5],
            motor_speed: if target[i].is_some() { 60.0 } else { 0.0 },
            motor_force: force,
            motor_target: target[i],
            ..Joint::default()
        });
        if let Some(above) = above {
            entity.insert(ChildOf(above));
        }
        above = Some(part);
        part
    })
}

/// In degrees.
fn hinge_angle(game: &Game, part: Entity) -> f32 {
    let (axis, angle) = game.get::<Transform>(part).rotation.to_axis_angle();
    angle.to_degrees() * axis.z.signum()
}

fn motors_hold(force: f32, target: [Option<f32>; 2]) -> [f32; 2] {
    let mut game = space();
    let parts = motor_arms(&mut game, force, target);
    game.app.run_ticks(100);
    parts.map(|part| hinge_angle(&game, part))
}

#[test]
fn an_arm_at_rest_feels_every_change_of_its_motor() {
    type Change = fn(&mut Joint);
    let changes: [(&str, Change, std::ops::Range<f32>); 5] = [
        (
            "weaker than its load",
            |j| j.motor_force = 14.7,
            -180.0..-30.0,
        ),
        ("off", |j| j.motor_force = 0.0, -180.0..-30.0),
        ("target", |j| j.motor_target = Some(30.0), 29.5..30.5),
        ("no target", |j| j.motor_target = None, 100.0..140.0),
        (
            "limits",
            |j| {
                j.joint = JointKind::Hinge {
                    axis: [0.0, 0.0, 1.0],
                    limits: [20.0, 60.0],
                };
            },
            19.5..20.5,
        ),
    ];
    for (name, change, expected) in changes {
        let mut game = space();
        let [_, outer] = motor_arms(&mut game, 1.0e6, [Some(0.0); 2]);
        game.app.run_ticks(200);
        let before = hinge_angle(&game, outer);
        assert!(before.abs() < 0.5, "{name}: {before}");
        change(&mut game.app.world_mut().get_mut::<Joint>(outer).unwrap());
        game.app.run_ticks(40);
        let after = hinge_angle(&game, outer);
        assert!(expected.contains(&after), "{name}: {after}");
    }
}

#[test]
fn motors_hold_an_arm_of_blocks_and_their_force_decides_whether() {
    let force = 1.0e6;
    let [inner, outer] = motors_hold(force, [Some(0.0); 2]);
    assert!(inner.abs() < 0.5 && outer.abs() < 0.5, "{inner} {outer}");
    let [inner, outer] = motors_hold(force, [Some(40.0), Some(-70.0)]);
    assert!((inner - 40.0).abs() < 0.5, "{inner}");
    assert!((outer + 70.0).abs() < 0.5, "{outer}");
    // Without a target they stand still where they are.
    let [inner, outer] = motors_hold(force, [None; 2]);
    assert!(inner.abs() < 2.0 && outer.abs() < 2.0, "{inner} {outer}");
    let [inner, _] = motors_hold(10.0, [Some(0.0); 2]);
    assert!(inner.abs() > 30.0, "{inner}");
}

#[test]
fn a_character_rides_a_ship_and_keeps_its_speed_when_it_jumps() {
    let mut game = no_gravity();
    // The ship hangs in the air, the character falls onto it.
    let mut settings = game.app.world_mut().resource_mut::<PhysicsSettings>();
    settings.gravity = Vec3::NEG_Y * 9.81;
    let ship = game.ship(IVec3::new(20, 1, 20), Transform::from_xyz(0.0, 50.0, 0.0));
    let mut body = game.app.world_mut().get_mut::<Body>(ship).unwrap();
    (body.gravity, body.turn_drag) = (0.0, 0.0);
    let hero = (
        Character::default(),
        Collider::capsule(0.3, 1.8),
        Transform::from_xyz(16.0, 52.0, 10.0),
    );
    let hero = game.app.world_mut().spawn(hero).id();
    game.app.run_ticks(20);
    let on_ship = |game: &Game| {
        let ship = game.get::<GlobalTransform>(ship).0;
        ship.inverse().transform_point3(game.at(hero))
    };
    let before = on_ship(&game);
    let mut velocity = game.app.world_mut().get_mut::<Velocity>(ship).unwrap();
    velocity.linear = Vec3::X * 50.0;
    velocity.angular = Vec3::Y * 45.0;
    let mut turned = 0.0;
    for _ in 0..40 {
        game.app.run_ticks(1);
        let state = game.get::<CharacterState>(hero);
        assert!(state.on_ground);
        turned += state.turned;
    }
    near(on_ship(&game), before, 0.1);
    assert!((turned - 90.0).abs() < 3.0, "{turned}");
    let level = game
        .get::<GlobalTransform>(ship)
        .0
        .transform_vector3(Vec3::Y);
    assert!(level.y > 0.999, "it tips over: {level}");

    // Up it goes, and on along with the ship.
    let mut velocity = game.app.world_mut().get_mut::<Velocity>(ship).unwrap();
    velocity.angular = Vec3::ZERO;
    game.app.run_ticks(2);
    let before = on_ship(&game);
    let mut character = game.app.world_mut().get_mut::<Character>(hero).unwrap();
    character.jump = 5.0;
    game.app.run_ticks(8);
    let after = on_ship(&game);
    assert!(after.y > before.y + 0.8, "{after}");
    assert!((after - before).with_y(0.0).length() < 0.2, "{after}");
    game.app.run_ticks(30);
    near(on_ship(&game), before, 0.3);
}

#[test]
fn a_block_can_weigh_something_whatever_its_shape() {
    let mut game = no_gravity();
    let ship = game.ship(IVec3::new(4, 1, 1), Transform::IDENTITY);
    let mut set = |at: [i32; 3], name| game.blocks(ship).set(IVec3::from(at), name).unwrap();
    // Walked through, but on board. The flower weighs nothing.
    set([3, 1, 0], "sign");
    set([0, 1, 0], "flower");
    // Half as high, and as heavy as the others.
    set([3, 0, 1], "beam");
    game.app.run_ticks(1);
    let body = game.body(ship);
    assert!((body.mass() - 6.0).abs() < 1e-4, "{}", body.mass());
    let middle = Vec3::new(8.0 + 3.5 + 3.5, 2.0 + 1.5 + 0.25, 2.0 + 0.5 + 1.5) / 6.0;
    near(body.local_center_of_mass(), middle, 1e-4);

    // Also where nothing else is, and until it is gone.
    game.blocks(ship)
        .fill(IVec3::new(16, 0, 0), IVec3::new(31, 15, 15), "sign")
        .unwrap();
    game.app.run_ticks(1);
    let mass = game.body(ship).mass();
    assert!((mass - 4102.0).abs() < 0.1, "{mass}");
    game.blocks(ship)
        .fill(IVec3::new(16, 0, 0), IVec3::new(31, 15, 15), "air")
        .unwrap();
    game.blocks(ship).set(IVec3::new(3, 1, 0), "air").unwrap();
    game.app.run_ticks(1);
    let mass = game.body(ship).mass();
    assert!((mass - 5.0).abs() < 1e-3, "{mass}");
}

#[cfg(feature = "vehicles")]
#[test]
fn wheels_weigh_beside_blocks() {
    use quasar_components::vehicle::{Vehicle, Wheel};
    let mut game = no_gravity();
    let ship = game.ship(IVec3::new(4, 1, 2), Transform::from_xyz(50.0, 9.0, 0.0));
    let world = game.app.world_mut();
    world.entity_mut(ship).insert(Vehicle::default());
    let wheel = |z: f32| {
        let mass = 4.0;
        let wheel = Wheel {
            mass,
            ..Wheel::default()
        };
        (wheel, Transform::from_xyz(0.5, -0.5, z), ChildOf(ship))
    };
    let wheels = [world.spawn(wheel(-3.0)).id(), world.spawn(wheel(5.0)).id()];
    game.app.run_ticks(2);
    let middle = Vec3::new(2.0 * 8.0 + 0.5 * 8.0, 0.5 * 8.0 - 0.5 * 8.0, 16.0) / 16.0;
    let body = game.body(ship);
    assert!((body.mass() - 16.0).abs() < 1e-3, "{}", body.mass());
    near(body.local_center_of_mass(), middle, 1e-3);

    // They have their share of a weight that is set.
    game.app.world_mut().get_mut::<Body>(ship).unwrap().mass = 100.0;
    game.app.run_ticks(1);
    let body = game.body(ship);
    assert!((body.mass() - 100.0).abs() < 1e-2, "{}", body.mass());
    near(body.local_center_of_mass(), middle, 1e-3);

    game.app.world_mut().get_mut::<Body>(ship).unwrap().mass = 0.0;
    game.app
        .world_mut()
        .get_mut::<Wheel>(wheels[0])
        .unwrap()
        .mass = 0.0;
    game.app.world_mut().despawn(wheels[1]);
    game.app.run_ticks(1);
    let mass = game.body(ship).mass();
    assert!((mass - 8.0).abs() < 1e-3, "{mass}");
}

impl Game {
    fn launch(&mut self, e: Entity, way: Vec3) {
        let mut ship = self.app.world_mut().entity_mut(e);
        ship.get_mut::<Body>().unwrap().fast = true;
        ship.get_mut::<Velocity>().unwrap().linear = way;
    }

    /// Where the middle of `other`, a box of `size`, is as `e` sees it.
    fn seen(&self, e: Entity, other: Entity, size: Vec3) -> Vec3 {
        let of = |e| self.app.world().get::<GlobalTransform>(e).unwrap().0;
        of(e)
            .inverse()
            .transform_point3(of(other).transform_point3(size / 2.0))
    }
}

/// Flies two plates at each other that are both `turn`ed a little, and says
/// how many of them went through the other one.
fn plates_through(thick: i32, speed: f32, turn: Quat) -> usize {
    let size = IVec3::new(5, 5, thick);
    let half = size.as_vec3() / 2.0;
    // All at once, far apart.
    let mut game = no_gravity();
    let pairs: Vec<_> = (0..8)
        .map(|i| {
            let at = Vec3::new(i as f32 * 60.0, 0.0, 0.0);
            let gap = 10.0 + i as f32 * 0.11;
            // Its middle a little beside that of the first.
            let there = at + half + Vec3::new(0.3, 0.2, gap) - turn * half;
            let there = Transform::from_translation(there);
            let one = game.ship(size, Transform::from_translation(at));
            (one, game.ship(size, there.with_rotation(turn)))
        })
        .collect();
    game.app.update();
    for (one, two) in &pairs {
        game.launch(*one, Vec3::Z * speed);
        game.launch(*two, Vec3::Z * -speed);
    }
    let mut gone = [false; 8];
    for _ in 0..15 {
        game.app.update();
        for (i, (one, two)) in pairs.iter().enumerate() {
            let at = game.seen(*one, *two, size.as_vec3()) - half;
            gone[i] |= at.z < 0.0 && at.truncate().abs().max_element() < 2.5;
        }
    }
    gone.iter().filter(|gone| **gone).count()
}

#[test]
fn fast_plates_never_go_through_each_other() {
    for turn in [
        Quat::IDENTITY,
        Quat::from_euler(quasar_math::EulerRot::XYZ, 0.3, 0.2, 0.7),
    ] {
        for (thick, speed) in [(1, 30.0), (1, 50.0), (2, 50.0), (3, 50.0), (1, 200.0)] {
            let through = plates_through(thick, speed, turn);
            assert_eq!(through, 0, "{thick} thick at {speed}, turned {turn}");
        }
    }
}

#[test]
fn a_fast_ship_never_goes_through_a_thin_floor() {
    for block in ["pane", "slab", "stone"] {
        for speed in [30.0, 50.0, 200.0] {
            let mut game = no_gravity();
            let mut ships = Vec::new();
            for i in 0..8 {
                let at = Vec3::new(i as f32 * 60.0, 0.0, 0.0);
                let ground = Transform::from_translation(at - Vec3::new(2.0, 0.0, 2.0));
                let floor = game.grid(IVec3::new(9, 1, 9), ground);
                let mut blocks = game.blocks(floor);
                blocks
                    .fill(IVec3::ZERO, IVec3::new(8, 0, 8), block)
                    .unwrap();
                let above = at + Vec3::Y * (10.0 + i as f32 * 0.11);
                let turn = Quat::from_rotation_x(i as f32 * 0.2);
                let place = Transform::from_translation(above).with_rotation(turn);
                ships.push(game.ship(IVec3::new(4, 1, 4), place));
            }
            game.app.update();
            for ship in &ships {
                game.launch(*ship, Vec3::Y * -speed);
            }
            for _ in 0..15 {
                game.app.update();
                for ship in &ships {
                    let middle = game.get::<GlobalTransform>(*ship).0;
                    let middle = middle.transform_point3(Vec3::new(2.0, 0.5, 2.0));
                    let (x, z) = (middle.x.rem_euclid(60.0), middle.z);
                    let over = (-2.0..7.0).contains(&x) && (-2.0..7.0).contains(&z);
                    assert!(!over || middle.y > 0.0, "{block} at {speed}: {middle}");
                }
            }
        }
    }
}

/// It isn't caught by the edges of the blocks it slides over.
#[test]
fn a_fast_ship_slides_over_a_floor_of_blocks() {
    let far = [false, true].map(|fast| {
        let mut game = space();
        let ground = Transform::from_xyz(-5.0, -1.0, -5.0);
        game.grid(IVec3::new(150, 1, 20), ground);
        let ship = game.ship(IVec3::new(8, 3, 8), Transform::from_xyz(0.0, 0.0, 0.0));
        for _ in 0..5 {
            game.app.update();
        }
        game.launch(ship, Vec3::X * 40.0);
        let mut world = game.app.world_mut().entity_mut(ship);
        world.get_mut::<Body>().unwrap().fast = fast;
        for _ in 0..40 {
            game.app.update();
        }
        game.at(ship).x
    });
    assert!(far[0] > 10.0 && (far[0] - far[1]).abs() < 0.5, "{far:?}");
}

/// Opens a ramp of blocks that is hinged to the edge of a ship, and says how
/// far it gets, in degrees.
fn ramp(collide_beyond: f32, wall: bool) -> f32 {
    let mut game = no_gravity();
    let ship = game.ship(IVec3::new(12, 1, 3), Transform::IDENTITY);
    let mut blocks = game.blocks(ship);
    let hinge = [IVec3::new(1, 1, 0), IVec3::new(1, 1, 2)];
    blocks.fill(hinge[0], hinge[1], "stone").unwrap();
    if wall {
        let wall = [IVec3::new(6, 1, 0), IVec3::new(6, 5, 2)];
        blocks.fill(wall[0], wall[1], "stone").unwrap();
    }
    let arm = game.ship(IVec3::new(1, 6, 1), Transform::from_xyz(1.0, 2.0, 1.0));
    let joint = Joint {
        joint: JointKind::Hinge {
            axis: [0.0, 0.0, 1.0],
            limits: [-90.0, 90.0],
        },
        anchor: [0.5, 0.0, 0.5],
        motor_speed: 60.0,
        motor_force: 5000.0,
        motor_target: Some(-80.0),
        collide: true,
        collide_beyond,
        ..Joint::default()
    };
    let mut arm_entity = game.app.world_mut().entity_mut(arm);
    arm_entity.insert((joint, ChildOf(ship)));
    for _ in 0..50 {
        game.app.update();
    }
    hinge_angle(&game, arm)
}

#[test]
fn a_hinge_between_blocks_turns_and_its_far_ends_still_touch() {
    let (jammed, open, stopped) = (ramp(0.0, false), ramp(0.75, false), ramp(0.75, true));
    assert!(jammed.abs() < 15.0, "{jammed}");
    assert!((open.abs() - 80.0).abs() < 1.0, "{open}");
    assert!((40.0..70.0).contains(&stopped.abs()), "{stopped}");
}

#[test]
fn what_is_tied_to_a_fast_ship_stops_with_it() {
    let mut game = no_gravity();
    let floor = Transform::from_xyz(-10.0, 0.0, -10.0);
    game.grid(IVec3::new(24, 1, 24), floor);
    let ship = game.ship(IVec3::new(4, 1, 4), Transform::from_xyz(0.0, 9.7, 0.0));
    let mast = game.ship(IVec3::new(1, 5, 1), Transform::from_xyz(1.0, 1.0, 1.0));
    let mut tied = game.app.world_mut().entity_mut(mast);
    tied.insert((Joint::default(), ChildOf(ship)));
    game.app.update();
    for e in [ship, mast] {
        let mut part = game.app.world_mut().entity_mut(e);
        part.get_mut::<Velocity>().unwrap().linear = Vec3::Y * -50.0;
    }
    game.launch(ship, Vec3::Y * -50.0);
    for _ in 0..20 {
        game.app.update();
        near(game.at(mast), Vec3::new(1.0, 1.0, 1.0), 0.3);
        assert!(game.at(ship).y > 0.3, "{}", game.at(ship));
    }
}

/// Where `b` is as seen from `a`.
fn from(game: &Game, a: Entity, b: Entity) -> Transform {
    let [a, b] = [a, b].map(|e| game.get::<GlobalTransform>(e).0);
    let (_, rotation, translation) = (a.inverse() * b).to_scale_rotation_translation();
    Transform {
        translation,
        rotation,
        ..Transform::IDENTITY
    }
}

/// Two ships that touch, one 20 or 200 times as heavy as the other, and
/// engines that push one of them.
#[test]
fn ships_of_very_different_weight_dock_and_part() {
    let turn = Quat::from_rotation_y(0.5);
    for size in [IVec3::new(8, 5, 8), IVec3::new(20, 8, 20)] {
        for (light_pushes, light_ties) in [(true, true), (true, false), (false, true)] {
            let mut game = no_gravity();
            let big = game.ship(size, Transform::IDENTITY.with_rotation(turn));
            let beside = Transform::from_translation(turn * Vec3::new(size.x as f32, 1.0, 2.0));
            let small = game.ship(IVec3::new(4, 1, 4), beside.with_rotation(turn));
            game.app.run_ticks(2);
            let start = from(&game, big, small);
            let (own, to) = if light_ties {
                (small, big)
            } else {
                (big, small)
            };
            let pushed = if light_pushes { small } else { big };
            let world = game.app.world_mut();
            world.entity_mut(own).insert(Tie::new(to));
            let push = Vec3::new(3.0, 1.0, 8.0) * size.element_product() as f32 / 10.0;
            world.entity_mut(pushed).insert(Force {
                push,
                ..Force::default()
            });
            for _ in 0..300 {
                game.app.run_ticks(1);
                let now = from(&game, big, small);
                near(now.translation, start.translation, 0.02);
                assert!(now.rotation.angle_between(start.rotation) < 0.01);
            }
            assert!(game.get::<Velocity>(big).linear.length() > 10.0);
            // Let go, the one with the engine flies off alone.
            let world = game.app.world_mut();
            world.entity_mut(own).remove::<Tie>();
            let mut force = world.get_mut::<Force>(pushed).unwrap();
            force.push = turn * Vec3::X * if light_pushes { 200.0 } else { -20000.0 };
            game.app.run_ticks(40);
            let gap = from(&game, big, small).translation.x - start.translation.x;
            assert!(gap > 1.0, "{gap}");
        }
    }
}

#[test]
fn a_ship_that_docked_waits_for_the_ground_of_both() {
    let mut game = space();
    game.ground();
    // One is over loaded ground and the other is not.
    for _ in 0..200 {
        game.app.update();
        std::thread::sleep(Duration::from_millis(2));
    }
    let far = game.ship(IVec3::new(2, 1, 2), Transform::from_xyz(400.0, 80.0, 0.0));
    let here = game.ship(IVec3::new(2, 1, 2), Transform::from_xyz(0.0, 80.0, 0.0));
    let free = game.ship(IVec3::new(2, 1, 2), Transform::from_xyz(8.0, 80.0, 0.0));
    (game.app.world_mut().entity_mut(here)).insert(Tie::new(far));
    for _ in 0..10 {
        game.app.update();
    }
    assert!(game.at(free).y < 79.5, "{}", game.at(free));
    near(game.at(far), Vec3::new(400.0, 80.0, 0.0), 0.05);
    near(game.at(here), Vec3::new(0.0, 80.0, 0.0), 0.05);
}

/// Two ships over ground that is never loaded, which already wait for it, and
/// some that fall.
fn waiting() -> (Game, [Entity; 2]) {
    let mut game = space();
    game.ground();
    for _ in 0..200 {
        game.app.update();
        std::thread::sleep(Duration::from_millis(2));
    }
    let at = [400.0, 402.0].map(|x| Transform::from_xyz(x, 80.0, 0.0));
    let ships = at.map(|at| game.ship(IVec3::new(2, 1, 2), at));
    for x in 0..8 {
        let at = Transform::from_xyz(x as f32 * 4.0, 80.0, 0.0);
        game.ship(IVec3::new(2, 1, 2), at);
    }
    game.app.run_ticks(2);
    assert!(ships.iter().all(|e| !game.body(*e).is_enabled()));
    (game, ships)
}

#[test]
fn ships_that_wait_for_the_ground_can_dock() {
    for kind in [BodyKind::Dynamic, BodyKind::Static] {
        let (mut game, [one, other]) = waiting();
        let station = Body {
            kind,
            ..Body::default()
        };
        let world = game.app.world_mut();
        world.entity_mut(other).insert(station);
        world.entity_mut(one).insert(Tie::new(other));
        game.app.run_ticks(5);
        near(game.at(one), Vec3::new(400.0, 80.0, 0.0), 0.05);
        // Out of the ground's world they move on together.
        let world = game.app.world_mut();
        let ground = world.query_filtered::<Entity, (With<VoxelWorld>, Without<Body>)>();
        let ground = { ground }.single(world).unwrap();
        world.despawn(ground);
        game.app.run_ticks(40);
        let (a, b) = (game.at(one), game.at(other));
        assert_eq!(a.y > 79.9, kind == BodyKind::Static, "{a}");
        near(b - a, Vec3::X * 2.0, 0.05);
    }
}

#[test]
fn a_ship_that_turns_static_while_it_waits_is_solid_and_falls_later() {
    let (mut game, [ship, _]) = waiting();
    let turn = |game: &mut Game, kind| {
        let body = Body {
            kind,
            ..Body::default()
        };
        game.app.world_mut().entity_mut(ship).insert(body);
        game.app.run_ticks(2);
    };
    turn(&mut game, BodyKind::Static);
    assert!(game.body(ship).is_enabled());
    turn(&mut game, BodyKind::Dynamic);
    assert!(!game.body(ship).is_enabled(), "it waits again");
    turn(&mut game, BodyKind::Static);
    let over = Transform::from_xyz(0.0, 60.0, 0.0);
    game.app.world_mut().entity_mut(ship).insert(over);
    turn(&mut game, BodyKind::Dynamic);
    game.app.run_ticks(20);
    assert!(game.body(ship).is_enabled());
    assert!(game.at(ship).y < 59.0, "{}", game.at(ship));
}

/// Out there the ground is never loaded.
#[test]
fn what_is_tied_to_a_ship_waits_for_the_ground_with_it() {
    let mut game = space();
    game.ground();
    let start = Transform::from_xyz(400.0, 80.0, 0.0);
    let ship = game.ship(IVec3::new(4, 1, 4), start);
    let mut above = ship;
    let mut arms = Vec::new();
    for _ in 0..2 {
        let e = game
            .app
            .world_mut()
            .spawn((
                Transform::from_xyz(0.0, 2.0, 0.0),
                Collider::cuboid(1.0, 1.0, 1.0),
                Body::default(),
                Joint::default(),
                ChildOf(above),
            ))
            .id();
        arms.push(e);
        above = e;
    }
    for _ in 0..20 {
        game.app.update();
    }
    near(game.at(ship), start.translation, 0.05);
    for arm in arms {
        near(game.at(arm), Vec3::Y * 2.0, 0.05);
    }
}

/// Moves a part of blocks that is tied to a ship, and says where it gets.
fn flush(ship: &[[IVec3; 2]], size: IVec3, at: Vec3, joint: Joint) -> (Vec3, f32) {
    let mut game = no_gravity();
    let hull = game.ship(IVec3::ONE, Transform::IDENTITY);
    for [from, to] in ship {
        game.blocks(hull).fill(*from, *to, "stone").unwrap();
    }
    let part = game.ship(size, Transform::from_translation(at));
    let mut entity = game.app.world_mut().entity_mut(part);
    entity.insert((joint, ChildOf(hull)));
    for _ in 0..60 {
        game.app.update();
    }
    (game.at(part) - at, hinge_angle(&game, part))
}

#[test]
fn a_part_that_fits_exactly_moves_with_slack() {
    // A plate over a shaft as wide as it is, which goes down two blocks.
    let shaft = [
        [IVec3::new(0, 0, 0), IVec3::new(4, 2, 0)],
        [IVec3::new(0, 0, 4), IVec3::new(4, 2, 4)],
        [IVec3::new(0, 0, 0), IVec3::new(0, 2, 4)],
        [IVec3::new(4, 0, 0), IVec3::new(4, 2, 4)],
    ];
    let bottom = [IVec3::new(0, 0, 0), IVec3::new(4, 0, 4)];
    let sink = |slack: f32, ship: &[[IVec3; 2]]| {
        let joint = Joint {
            joint: JointKind::Slider {
                axis: [0.0, 1.0, 0.0],
                limits: [-2.0, 2.0],
            },
            motor_speed: 2.0,
            motor_force: 5000.0,
            motor_target: Some(-2.0),
            collide: true,
            collide_slack: slack,
            ..Joint::default()
        };
        flush(ship, IVec3::new(3, 1, 3), Vec3::new(1.0, 3.0, 1.0), joint)
            .0
            .y
    };
    assert!(sink(0.0, &shaft) > -0.1, "it jams");
    let down = sink(0.1, &shaft);
    assert!((down + 2.0).abs() < 0.02, "{down}");
    // The ground of a shaft one block deeper stops it still.
    let closed: Vec<_> = shaft.into_iter().chain([bottom]).collect();
    let down = sink(
        0.1,
        &[&closed[..], &[[IVec3::ONE, IVec3::new(3, 1, 3)]]].concat(),
    );
    assert!((-1.2..-0.95).contains(&down), "{down}");

    // An arm that turns past a wall as far away as it is long.
    let turn = |slack: f32, wall: i32| {
        let joint = Joint {
            joint: JointKind::Hinge {
                axis: [0.0, 0.0, 1.0],
                limits: [-120.0, 120.0],
            },
            anchor: [0.5, 0.5, 0.5],
            motor_speed: 60.0,
            motor_force: 5000.0,
            motor_target: Some(-100.0),
            collide: true,
            collide_slack: slack,
            ..Joint::default()
        };
        let wall = [[IVec3::new(wall, 0, 0), IVec3::new(wall, 9, 2)]];
        flush(&wall, IVec3::new(1, 3, 1), Vec3::new(1.0, 5.0, 1.0), joint).1
    };
    let (stuck, past, stopped) = (turn(0.0, 4), turn(0.1, 4), turn(0.1, 3));
    assert!(stuck.abs() < 90.0, "{stuck}");
    assert!((past.abs() - 100.0).abs() < 1.0, "{past}");
    assert!((20.0..70.0).contains(&stopped.abs()), "{stopped}");
}
