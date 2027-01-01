#![cfg(feature = "voxel")]
use quasar_math::{IVec3, Quat, Vec3};
use quasar_physics::StepConfig;
use quasar_physics::dim3::{CollisionWorld, Mover, PhysicsWorld, WorldConfig3};
use quasar_physics::rapier3d::prelude::*;
use quasar_physics::voxel3::*;
use quasar_voxel::{
    Brush, BrushOp, BrushShape, Cube16, EditBatch, EditOptions, Schema, Snapshot, StorageKind,
    Volume,
};
use quasar_voxel_mesh::{MeshBuffers, SmoothOptions, SurfaceNetsExtractor};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn terrain() -> (Volume<Cube16>, quasar_voxel::ChannelId<u16>) {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u16);
    let mut volume = Volume::new(schema);
    let mut rng = quasar_core::Rng::seed_from_u64(3);
    for x in 0..16 {
        for z in 0..16 {
            let h = 2 + rng.range_i32(0..5);
            for y in 0..h {
                volume.set(block, IVec3::new(x, y, z), 1);
            }
        }
    }
    (volume, block)
}

/// Tells `grid` what is solid in a chunk of `volume`, and what it weighs.
fn tell(
    grid: &mut VoxelGrid<u32>,
    volume: &Volume<Cube16>,
    block: quasar_voxel::ChannelId<u16>,
    chunk: IVec3,
) {
    let cell = |at| match volume.get(block, chunk * EDGE + at) {
        0 => Cell::Open,
        _ => Cell::Full,
    };
    let mut weight = VoxelMass::default();
    weight.add_chunk(chunk, |at| (cell(at), 1.0));
    grid.set_chunk(chunk, Solid::of(cell), weight, false);
}

/// Something of size 1 at a place.
fn mover(at: Vec3) -> Mover<u32> {
    Mover {
        id: 7,
        body: None,
        is_box: false,
        way: Vec3::ZERO,
        center: at,
        min: at - Vec3::ONE,
        max: at + Vec3::ONE,
        reach: Vec3::ZERO,
        asleep: false,
    }
}

#[test]
fn ground_has_colliders_near_movers_and_rays_see_all_of_it() {
    let (mut volume, block) = terrain();
    let mut world = CollisionWorld::new();
    let mut ground = VoxelGrid::in_world(Vec3::splat(2.0), Pose::IDENTITY, IVec3::ZERO);
    tell(&mut ground, &volume, block, IVec3::ZERO);
    let top = (0..16)
        .rev()
        .find(|y| volume.get(block, IVec3::new(2, *y, 2)) != 0)
        .unwrap();
    let (from, down) = (Vec3::new(5.0, 40.0, 5.0), Vec3::NEG_Y);
    let (far, normal) = ground.cast(from, down, 100.0).unwrap();
    assert!((40.0 - far - (top + 1) as f32 * 2.0).abs() < 1e-3);
    assert_eq!(normal, Vec3::Y);

    let mut found = Followed::default();
    ground.follow(world.raw(), &[], 0..1, |_| false, &mut found);
    ground.build(world.raw_mut(), |_| false, ColliderBuilder::new);
    assert_eq!(world.raw().colliders.len(), 0, "nothing is near");
    ground.follow(
        world.raw(),
        &[mover(from.with_y(8.0))],
        0..1,
        |_| false,
        &mut found,
    );
    ground.build(world.raw_mut(), |_| false, ColliderBuilder::new);
    world.update();
    let hit = |world: &CollisionWorld| {
        let ray = world.raycast(from.to_array(), down.to_array(), 100.0, true);
        ray.map(|hit| hit.point[1])
    };
    assert!((hit(&world).unwrap() - (top + 1) as f32 * 2.0).abs() < 1e-3);

    // Dig the column out: who stands there wakes up, and the hole goes through.
    let mut batch = EditBatch::new();
    batch.fill(block, IVec3::new(2, 0, 2), IVec3::new(2, 15, 2), 0);
    for chunk in volume.apply(&batch, EditOptions::default()).dirty {
        tell(&mut ground, &volume, block, chunk);
    }
    ground.follow(
        world.raw(),
        &[mover(from.with_y(8.0))],
        0..1,
        |_| false,
        &mut found,
    );
    ground.build(world.raw_mut(), |_| false, ColliderBuilder::new);
    world.update();
    assert!(found.wake.contains(&7));
    assert_eq!(hit(&world), None);
    assert!(ground.cast(from, down, 100.0).is_none());

    // Where nothing is loaded, it has to wait.
    ground.follow(
        world.raw(),
        &[mover(from.with_y(8.0))],
        0..1,
        |_| true,
        &mut found,
    );
    assert!(found.held.contains(&7));
    ground.clear(world.raw_mut());
    assert_eq!(world.raw().colliders.len(), 0);
}

#[test]
fn a_ship_weighs_what_its_blocks_weigh_and_lands_on_the_ground() {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u16);
    let mut floor = Volume::<Cube16>::new(schema.clone());
    let mut batch = EditBatch::new();
    batch.fill(block, IVec3::ZERO, IVec3::new(15, 0, 15), 1);
    floor.apply(&batch, EditOptions::default());
    let mut world = PhysicsWorld::new(WorldConfig3::default()).unwrap();
    world.set_gravity([0.0, -9.81, 0.0]).unwrap();
    let mut ground = VoxelGrid::in_world(Vec3::ONE, Pose::IDENTITY, IVec3::ZERO);
    tell(&mut ground, &floor, block, IVec3::ZERO);

    let mut blocks = Volume::<Cube16>::new(schema);
    blocks.set(block, IVec3::ZERO, 1);
    blocks.set(block, IVec3::X, 1);
    let start = Vector::new(7.5, 6.0, 7.5);
    let raw = world.raw_mut();
    let body = raw.insert_body(RigidBodyBuilder::dynamic().translation(start));
    let mut ship = VoxelGrid::<u32>::on_body(Vec3::ONE, body, Pose::IDENTITY);
    tell(&mut ship, &blocks, block, IVec3::ZERO);
    ship.build(raw, |_| false, ColliderBuilder::new);
    set_weight(&mut raw.bodies[body], &raw.colliders, ship.weight());
    assert_eq!(raw.bodies[body].mass(), 2.0);
    let middle = raw.bodies[body].center_of_mass();
    assert!(middle.abs_diff_eq(start + Vector::new(1.0, 0.5, 0.5), 1e-5));

    world.set_step_config(StepConfig::default()).unwrap();
    for _ in 0..240 {
        let near = mover(world.raw().bodies[body].translation());
        let near = Mover {
            max: near.max + Vec3::X,
            ..near
        };
        ground.follow(
            world.raw(),
            &[near],
            0..1,
            |_| false,
            &mut Followed::default(),
        );
        ground.build(world.raw_mut(), |_| false, ColliderBuilder::new);
        world.step_fixed();
        ship.settle(&world.raw().bodies);
    }
    let at = world.raw().bodies[body].translation();
    assert!(at.abs_diff_eq(start.with_y(1.0), 0.05), "{at}");
    // Rays find it where it is now.
    let (far, _) = ship
        .cast(at + Vec3::new(0.5, 9.0, 0.5), Vec3::NEG_Y, 20.0)
        .unwrap();
    assert!((far - 8.0).abs() < 0.01, "{far}");
}

#[test]
fn smooth_chunks_become_trimesh_colliders() {
    let mut schema = Schema::new();
    let density = schema.channel("density", StorageKind::Dense, -127i8);
    let mut volume = Volume::<Cube16>::new(schema);
    let mut batch = EditBatch::new();
    batch.brush(Brush::new(
        BrushShape::Sphere {
            center: Vec3::splat(8.0),
            radius: 5.0,
        },
        BrushOp::Add,
        density,
    ));
    volume.apply(&batch, EditOptions::default());
    let mut snap = Snapshot::new();
    volume.snapshot(density, IVec3::ZERO, 1, &mut snap);
    let mut mesh = MeshBuffers::new();
    SurfaceNetsExtractor::new().extract::<u8>(&snap, None, SmoothOptions::default(), &mut mesh);
    let mut world = CollisionWorld::new();
    let shape = smooth_trimesh(&mesh, IVec3::ZERO, 1.0, 1.0).unwrap();
    let raw = world.raw_mut();
    raw.insert_collider(ColliderBuilder::new(shape), None);
    world.update();
    let hit = world
        .raycast([8.0, 30.0, 8.0], [0.0, -1.0, 0.0], 100.0, true)
        .unwrap();
    assert!((hit.point[1] - 13.0).abs() < 0.3, "{:?}", hit.point);
    assert!(smooth_trimesh(&MeshBuffers::new(), IVec3::ZERO, 1.0, 1.0).is_none());
}

/// Blocks as a game may keep them, with stairs among them.
#[derive(Default)]
struct Store {
    chunks: Mutex<HashMap<IVec3, Vec<u8>>>,
    asked: AtomicUsize,
}

impl Store {
    fn at(cell: IVec3) -> (IVec3, usize) {
        let local = cell.rem_euclid(IVec3::splat(EDGE));
        let index = local.x + local.z * EDGE + local.y * EDGE * EDGE;
        (cell.div_euclid(IVec3::splat(EDGE)), index as usize)
    }

    fn set(&self, cell: IVec3, block: u8) {
        let (chunk, index) = Self::at(cell);
        let mut chunks = self.chunks.lock().unwrap();
        chunks.entry(chunk).or_insert_with(|| vec![0; 4096])[index] = block;
    }
}

fn shape(block: u8) -> Cell {
    match block {
        0 => Cell::Open,
        1 => Cell::Full,
        2 => Cell::Part([Vec3::ZERO, Vec3::new(1.0, 0.5, 1.0)]),
        _ => Cell::Parts(Arc::new([
            [Vec3::ZERO, Vec3::new(1.0, 0.5, 1.0)],
            [Vec3::new(0.5, 0.5, 0.0), Vec3::ONE],
        ])),
    }
}

impl BlockSource for Store {
    fn layers(&self) -> std::ops::Range<i32> {
        -1..2
    }
    fn is_loaded(&self, chunk: IVec3) -> bool {
        self.chunks.lock().unwrap().contains_key(&chunk)
    }
    fn chunk(&self, chunk: IVec3) -> Solid {
        self.asked.fetch_add(1, Ordering::Relaxed);
        let chunks = self.chunks.lock().unwrap();
        let blocks = &chunks[&chunk];
        Solid::of(|at| shape(blocks[Store::at(at).1]))
    }
    fn cell(&self, cell: IVec3) -> Cell {
        let (chunk, index) = Self::at(cell);
        let chunks = self.chunks.lock().unwrap();
        chunks.get(&chunk).map_or(Cell::Open, |c| shape(c[index]))
    }
}

/// Rough ground of 6 x 6 chunks.
fn store() -> Arc<Store> {
    let store = Store::default();
    let mut rng = quasar_core::Rng::seed_from_u64(11);
    for x in -48..48 {
        for z in -48..48 {
            for y in [-16, 0, 16] {
                store.set(IVec3::new(x, y, z), 0);
            }
            let top = rng.range_i32(-3..3);
            for y in -16..top {
                store.set(IVec3::new(x, y, z), 1);
            }
            store.set(IVec3::new(x, top, z), rng.range_i32(0..4) as u8);
        }
    }
    Arc::new(store)
}

type Ground = VoxelGrid<u32>;

fn follow(ground: &mut Ground, store: &Store, world: &mut PhysicsWorld, movers: &[Mover<u32>]) {
    let missing = |c| !store.is_loaded(c);
    let mut found = Followed::default();
    ground.follow(world.raw(), movers, store.layers(), missing, &mut found);
    ground.build(world.raw_mut(), missing, ColliderBuilder::new);
}

#[test]
fn blocks_that_a_game_keeps_are_the_same_ground() {
    let store = store();
    let (scale, base) = (Vec3::new(1.0, 0.5, 1.0), IVec3::new(5, 0, -3));
    let place = Pose::from_parts(Vec3::new(3.0, 1.0, 2.0), Quat::from_rotation_y(0.4));
    let mut own = Ground::over(store.clone(), scale, place, base);
    let mut told = Ground::in_world(scale, place, base);
    let tell = |told: &mut Ground, chunk: IVec3| {
        let missing = !store.is_loaded(chunk);
        let solid = match missing {
            true => Solid::OPEN,
            false => store.chunk(chunk),
        };
        told.set_chunk(chunk, solid, VoxelMass::default(), missing);
    };
    let mut all: Vec<IVec3> = store.chunks.lock().unwrap().keys().copied().collect();
    all.sort_by_key(|c| c.to_array());
    for chunk in &all {
        tell(&mut told, *chunk);
    }
    let mut worlds = [(); 2].map(|()| PhysicsWorld::new(WorldConfig3::default()).unwrap());
    let mut rng = quasar_core::Rng::seed_from_u64(5);
    let mut near = |far: f32| (rng.next_f32() * 2.0 - 1.0) * far;
    for (round, gone) in all.into_iter().enumerate().take(30) {
        // Near something, and later elsewhere, with changes in between.
        let at = Vec3::new(near(30.0), near(3.0) + 2.0, near(30.0));
        for (grid, world) in [&mut own, &mut told].into_iter().zip(&mut worlds) {
            follow(grid, &store, world, &[mover(at)]);
            assert!(!world.raw().colliders.is_empty());
        }
        let boxes = worlds.each_ref().map(|w| {
            let each = w.raw().colliders.iter().map(|(_, c)| {
                let bounds = c.compute_aabb();
                let parts = c.shape().as_compound().map_or(0, |s| s.shapes().len());
                let cubes = c.shape().as_voxels().map_or(0, |v| v.voxels().count());
                format!("{:?} {:?} {parts} {cubes}", bounds.mins, bounds.maxs)
            });
            let mut each: Vec<_> = each.collect();
            each.sort();
            each
        });
        assert_eq!(boxes[0], boxes[1], "round {round}");
        for _ in 0..40 {
            let from = Vec3::new(near(45.0), near(12.0), near(45.0));
            let to = Vec3::new(near(1.0), near(1.0) - 0.3, near(1.0)).normalize();
            assert_eq!(own.cast(from, to, 60.0), told.cast(from, to, 60.0));
            let radius = near(2.0).abs();
            assert_eq!(own.is_near(from, radius), told.is_near(from, radius));
            let turn = Quat::from_axis_angle(to, near(3.0));
            let half = Vec3::new(near(3.0), near(1.0), near(2.0)).abs();
            assert_eq!(
                own.is_in_box(from, half, turn),
                told.is_in_box(from, half, turn)
            );
        }
        for _ in 0..4 {
            let cell = Vec3::new(near(40.0), near(8.0), near(40.0)).as_ivec3();
            store.set(cell, (near(2.0).abs() * 2.0) as u8);
            let chunk = cell.div_euclid(IVec3::splat(EDGE));
            own.changed(chunk);
            tell(&mut told, chunk);
        }
        if round % 7 == 3 {
            // One is gone, and comes back.
            let chunk = gone;
            let blocks = store.chunks.lock().unwrap().remove(&chunk).unwrap();
            for there in [false, true] {
                if there {
                    let mut chunks = store.chunks.lock().unwrap();
                    chunks.insert(chunk, blocks.clone());
                }
                own.changed(chunk);
                tell(&mut told, chunk);
                for (grid, world) in [&mut own, &mut told].into_iter().zip(&mut worlds) {
                    follow(grid, &store, world, &[mover(at)]);
                }
            }
        }
    }
}

#[test]
fn a_source_is_asked_only_about_what_is_near() {
    let store = store();
    let mut world = PhysicsWorld::new(WorldConfig3::default()).unwrap();
    let mut ground = Ground::over(store.clone(), Vec3::ONE, Pose::IDENTITY, IVec3::ZERO);
    let asked = || store.asked.swap(0, Ordering::Relaxed);
    follow(&mut ground, &store, &mut world, &[]);
    assert_eq!(asked(), 0);
    let middle = mover(Vec3::new(8.0, 8.0, 8.0));
    for _ in 0..200 {
        follow(&mut ground, &store, &mut world, &[middle]);
    }
    assert_eq!(asked(), 1);
    // Far away, nobody cares.
    ground.changed(IVec3::new(2, 0, 2));
    follow(&mut ground, &store, &mut world, &[middle]);
    assert_eq!(asked(), 0);
    ground.changed(IVec3::ZERO);
    assert_eq!(asked(), 1);
    // It is forgotten when nothing is near for a while.
    for _ in 0..200 {
        follow(&mut ground, &store, &mut world, &[]);
    }
    assert_eq!(world.raw().colliders.len(), 0);
    assert_eq!(ground.chunks().count(), 0);
}

#[test]
fn something_lies_on_the_lower_half_of_a_stair() {
    let store = Arc::new(Store::default());
    for x in -16..16 {
        for z in -16..16 {
            store.set(IVec3::new(x, -1, z), 1);
        }
    }
    // The upper half of the step is on the far side.
    store.set(IVec3::ZERO, 3);
    let mut ground = Ground::over(store.clone(), Vec3::ONE, Pose::IDENTITY, IVec3::ZERO);
    let down = |x| ground.cast(Vec3::new(x, 5.0, 0.5), Vec3::NEG_Y, 10.0);
    assert_eq!(down(0.25), Some((4.5, Vec3::Y)));
    assert_eq!(down(0.75), Some((4.0, Vec3::Y)));
    let along = ground.cast(Vec3::new(-2.0, 0.75, 0.5), Vec3::X, 10.0);
    assert_eq!(along, Some((2.5, Vec3::NEG_X)));

    let mut world = PhysicsWorld::new(WorldConfig3::default()).unwrap();
    world.set_gravity([0.0, -9.81, 0.0]).unwrap();
    world.set_step_config(StepConfig::default()).unwrap();
    let small = world
        .raw_mut()
        .insert_body(RigidBodyBuilder::dynamic().translation(Vec3::new(0.25, 2.0, 0.5)));
    world
        .raw_mut()
        .insert_collider(ColliderBuilder::cuboid(0.1, 0.1, 0.1), Some(small));
    for _ in 0..120 {
        follow(&mut ground, &store, &mut world, &[mover(Vec3::Y)]);
        world.step_fixed();
    }
    let y = world.raw().bodies[small].translation().y;
    assert!((y - 0.6).abs() < 0.02, "it lies on the lower half: {y}");
}

#[test]
fn chunks_know_which_of_their_blocks_can_be_touched() {
    use rapier3d::parry::shape::{VoxelType, Voxels};
    let mut rng = quasar_core::Rng::seed_from_u64(9);
    for solid in [4, 10, 60] {
        // Mostly solid, with holes across the edges of chunks.
        let mut cells = HashMap::new();
        for x in -20..20 {
            for (y, z) in (-20..20).flat_map(|y| (-20..20).map(move |z| (y, z))) {
                cells.insert(IVec3::new(x, y, z), rng.range_i32(0..solid) != 0);
            }
        }
        let full = |at: IVec3| cells.get(&at).copied().unwrap_or(false);
        let mut world = PhysicsWorld::new(WorldConfig3::default()).unwrap();
        let raw = world.raw_mut();
        let body = raw.insert_body(RigidBodyBuilder::dynamic());
        let mut grid = Ground::on_body(Vec3::ONE, body, Pose::IDENTITY);
        for i in 0..64 {
            let chunk = IVec3::new(i % 4, i / 4 % 4, i / 16) - 2;
            let cell = |at| match full(chunk * EDGE + at) {
                true => Cell::Full,
                false => Cell::Open,
            };
            grid.set_chunk(chunk, Solid::of(cell), VoxelMass::default(), false);
        }
        grid.build(raw, |_| false, ColliderBuilder::new);

        let all: Vec<IVec3> = cells.keys().copied().filter(|c| full(*c)).collect();
        let whole = Voxels::new(Vec3::ONE, &all);
        let mut touchable = whole
            .voxels()
            .filter(|v| v.state.voxel_type() != VoxelType::Empty)
            .filter(|v| v.state.voxel_type() != VoxelType::Interior)
            .count();
        for (_, collider) in raw.colliders.iter() {
            let corner = collider.position().translation.round().as_ivec3();
            for voxel in collider.shape().as_voxels().unwrap().voxels() {
                let state = whole.voxel_state(corner + voxel.grid_coords);
                let state = state.expect("a block that isn't there");
                match state.voxel_type() {
                    VoxelType::Interior => {}
                    _ if voxel.state.is_empty() => {}
                    _ => {
                        assert_eq!(voxel.state, state);
                        touchable -= 1;
                    }
                }
            }
        }
        assert_eq!(touchable, 0);
    }
}

/// A world that grows upwards while somebody stands in it.
#[test]
fn ground_stays_for_those_who_need_it_when_the_layers_change() {
    let (mut volume, block) = terrain();
    volume.set(block, IVec3::new(2, 20, 2), 1);
    let mut world = CollisionWorld::new();
    let mut ground = VoxelGrid::in_world(Vec3::ONE, Pose::IDENTITY, IVec3::ZERO);
    for y in 0..2 {
        tell(&mut ground, &volume, block, IVec3::Y * y);
    }
    let first = mover(Vec3::new(8.0, 16.0, 8.0));
    let second = Mover {
        id: 8,
        ..mover(Vec3::new(8.0, 24.0, 8.0))
    };
    let mut found = Followed::default();
    let mut follow = |ground: &mut VoxelGrid<u32>, movers: &[Mover<u32>], layers| {
        ground.follow(world.raw(), movers, layers, |_| false, &mut found);
        ground.build(world.raw_mut(), |_| false, ColliderBuilder::new);
        world.raw().colliders.len()
    };
    assert_eq!(follow(&mut ground, &[first], 0..1), 1);
    assert_eq!(follow(&mut ground, &[first], 0..2), 2);
    assert_eq!(follow(&mut ground, &[first, second], 0..2), 2);
    for _ in 0..500 {
        follow(&mut ground, &[second], 0..2);
    }
    assert_eq!(follow(&mut ground, &[second], 0..2), 1);
    for _ in 0..500 {
        follow(&mut ground, &[], 0..2);
    }
    assert_eq!(follow(&mut ground, &[], 0..2), 0);
}

/// What reaches into chunks that are not loaded waits until they are, instead
/// of being pushed out of a wall.
#[test]
fn what_is_partly_over_missing_chunks_is_held() {
    let mut ground = Ground::in_world(Vec3::ONE, Pose::IDENTITY, IVec3::ZERO);
    let mut held = |min: Vec3, max: Vec3, reach: f32, end: i32, asleep: bool| {
        let nothing = quasar_physics::rapier3d::pipeline::PhysicsWorld::default();
        let mover = Mover {
            id: 1,
            body: None,
            is_box: false,
            way: Vec3::ZERO,
            center: (min + max) / 2.0,
            min,
            max,
            reach: Vec3::splat(reach),
            asleep,
        };
        let mut found = Followed::default();
        ground.follow(&nothing, &[mover], 0..4, |c| c.x >= end, &mut found);
        !found.held.is_empty()
    };
    // A ship from 0 to 100, with loaded ground up to 48, 96, 99 or 112.
    let (from, to) = (Vec3::new(0.0, 8.0, 0.0), Vec3::new(100.0, 30.0, 40.0));
    assert!(held(from, to, 0.0, 3, false));
    assert!(held(from, to, 0.0, 6, false));
    assert!(!held(from, to, 30.0, 7, false), "it only may get there");
    // It rests, and its size isn't told again.
    let middle = (from + to) / 2.0;
    assert!(!held(middle, middle, 0.0, 7, true));
    assert!(held(middle, middle, 0.0, 6, true));
    assert!(held(from, to, 0.0, 6, true));
    assert!(!held(from, to, 0.0, 7, true));
    // Somebody who leans on the wall can go away again.
    let (from, to) = (Vec3::new(95.5, 8.0, 0.0), Vec3::new(96.1, 9.8, 0.6));
    assert!(!held(from, to, 2.0, 6, false));
    assert!(held(from + Vec3::X, to + Vec3::X, 0.0, 6, false));
    // Above all layers, nothing is missing.
    let up = Vec3::Y * 90.0;
    assert!(!held(from + up, to + up, 0.0, 0, false));
}

/// A voxel shape's padded broad-phase box must not hold a body at the edge
/// of loaded terrain, but a real block overlap beyond the cell margin must.
#[test]
fn missing_chunks_hold_actual_voxels_not_their_padded_bounds() {
    let held = |x: f32, with_body: bool, missing: bool| {
        let mut world = PhysicsWorld::new(WorldConfig3::default()).unwrap();
        let start = Vec3::new(x, 8.0, 8.0);
        let body = world
            .raw_mut()
            .insert_body(RigidBodyBuilder::dynamic().translation(start));
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, 0u16);
        let mut volume = Volume::<Cube16>::new(schema);
        for x in 0..6 {
            volume.set(block, IVec3::new(x, 0, 0), 1);
        }
        let mut ship = VoxelGrid::<u32>::on_body(Vec3::ONE, body, Pose::IDENTITY);
        tell(&mut ship, &volume, block, IVec3::ZERO);
        ship.build(world.raw_mut(), |_| false, ColliderBuilder::new);

        let raw = world.raw();
        let collider = &raw.colliders[raw.bodies[body].colliders()[0]];
        let padded = collider.compute_aabb();
        let exact = bounds(collider);
        assert!((exact.maxs.x - (x + 6.0)).abs() < 1e-4, "{exact:?}");
        // The Parry voxel shape claims two extra cells beyond the actual arm.
        assert!(padded.maxs.x >= exact.maxs.x + 1.9, "{padded:?}");
        let mover = Mover {
            id: 7,
            body: with_body.then_some(body),
            is_box: false,
            way: Vec3::ZERO,
            center: start,
            min: padded.mins,
            max: padded.maxs,
            reach: Vec3::ZERO,
            asleep: false,
        };
        let mut ground = Ground::in_world(Vec3::ONE, Pose::IDENTITY, IVec3::ZERO);
        let mut found = Followed::default();
        ground.follow(raw, &[mover], 0..1, |c| missing && c.x >= 1, &mut found);
        found.held.contains(&7)
    };

    // The padded box reaches two cells into missing ground, while the actual
    // arm ends exactly at the boundary (x = 16).
    assert!(held(10.0, false, true), "box-only control");
    assert!(!held(10.0, true, true), "no actual overlap");
    assert!(!held(10.5, true, true), "less than a cell of overlap");
    assert!(held(12.0, true, true), "actual overlap beyond the margin");
    assert!(!held(12.0, true, false), "ground has loaded");
}

/// A cell of the ground counts, also where it is longer on one axis, and
/// however the ground is turned.
#[test]
fn a_body_may_be_a_cell_deep_in_missing_chunks_of_any_shape() {
    use quasar_math::Quat;
    let turns = [
        Quat::IDENTITY,
        Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        Quat::from_rotation_y(0.7) * Quat::from_rotation_x(0.4),
    ];
    let scales = [
        Vec3::ONE,
        Vec3::new(2.0, 1.0, 1.0),
        Vec3::new(1.0, 2.0, 1.0),
        Vec3::new(1.0, 1.0, 3.0),
        Vec3::new(0.5, 1.0, 2.0),
    ];
    for (turn, scale, axis) in turns
        .into_iter()
        .flat_map(|t| scales.map(|s| (t, s)))
        .flat_map(|(t, s)| [0, 1, 2].map(|axis| (t, s, axis)))
    {
        let mut way = Vec3::ZERO;
        way[axis] = 1.0;
        let held = |cells: f32, missing: bool| {
            let mut world = PhysicsWorld::new(WorldConfig3::default()).unwrap();
            // An arm of 6 blocks along the axis, whose end is that deep.
            let end = (Vec3::splat(8.0) * (Vec3::ONE - way) + way * (16.0 + cells)) * scale;
            let at = turn * (end - way * 6.0);
            let along = turn * Quat::from_rotation_arc(Vec3::X, way);
            let pose = Pose::from_parts(at, along);
            let body = RigidBodyBuilder::dynamic().pose(pose);
            let body = world.raw_mut().insert_body(body);
            let mut schema = Schema::new();
            let block = schema.channel("block", StorageKind::Paletted, 0u16);
            let mut volume = Volume::<Cube16>::new(schema);
            for x in 0..6 {
                volume.set(block, IVec3::new(x, 0, 0), 1);
            }
            let mut arm = VoxelGrid::<u32>::on_body(Vec3::ONE, body, Pose::IDENTITY);
            tell(&mut arm, &volume, block, IVec3::ZERO);
            arm.build(world.raw_mut(), |_| false, ColliderBuilder::new);
            let raw = world.raw();
            let around = raw.colliders[raw.bodies[body].colliders()[0]].compute_aabb();
            let mover = Mover {
                body: Some(body),
                min: around.mins,
                max: around.maxs,
                ..mover(at)
            };
            let place = Pose::from_parts(Vec3::ZERO, turn);
            let mut ground = Ground::in_world(scale, place, IVec3::ZERO);
            let mut found = Followed::default();
            let missing = |c: IVec3| missing && c[axis] >= 1;
            ground.follow(raw, &[mover], 0..3, missing, &mut found);
            found.held.contains(&7)
        };
        for (cells, is_held) in [
            (-0.5, false),
            (0.0, false),
            (0.75, false),
            (1.0, false),
            (1.25, true),
            (1.75, true),
        ] {
            assert_eq!(held(cells, true), is_held, "{turn} {scale} {axis} {cells}");
            assert!(!held(cells, false));
        }
    }
}

/// Flat ground of 4 x 4 chunks, with a slab half as high on some cells.
/// `friction` is for each cell from above.
fn slippery(
    slab: impl Fn(IVec3) -> bool,
    friction: impl Fn(IVec3) -> Option<f32>,
) -> (Ground, PhysicsWorld) {
    let mut ground = Ground::in_world(Vec3::ONE, Pose::IDENTITY, IVec3::ZERO);
    for (x, z) in (-2..2).flat_map(|x| (-2..2).map(move |z| (x, z))) {
        let chunk = IVec3::new(x, -1, z);
        paint(&mut ground, chunk, &slab, &friction);
    }
    let mut world = PhysicsWorld::new(WorldConfig3::default()).unwrap();
    let mut found = Followed::default();
    let all = Mover {
        min: Vec3::new(-30.0, -1.0, -30.0),
        max: Vec3::new(30.0, 1.0, 30.0),
        ..mover(Vec3::ZERO)
    };
    ground.follow(world.raw(), &[all], -1..0, |_| false, &mut found);
    build(&mut ground, &mut world);
    (ground, world)
}

fn paint(
    ground: &mut Ground,
    chunk: IVec3,
    slab: impl Fn(IVec3) -> bool,
    friction: impl Fn(IVec3) -> Option<f32>,
) {
    let cell = |at: IVec3| match slab(chunk * EDGE + at) && at.y == EDGE - 1 {
        true => shape(2),
        false => Cell::Full,
    };
    let solid = Solid::of(cell).with_friction(|at| friction(chunk * EDGE + at));
    ground.set_chunk(chunk, solid, VoxelMass::default(), false);
}

fn build(ground: &mut Ground, world: &mut PhysicsWorld) {
    ground.build(
        world.raw_mut(),
        |_| false,
        |shape| ColliderBuilder::new(shape).friction_combine_rule(CoefficientCombineRule::Min),
    );
}

/// A box that slides over the ground. Returns where it is each step.
fn slide(world: &mut PhysicsWorld, at: Vec3, speed: Vec3, friction: f32) -> Vec<Vec3> {
    let body = RigidBodyBuilder::dynamic().translation(at).linvel(speed);
    let cube = ColliderBuilder::cuboid(0.4, 0.4, 0.4).friction(friction);
    let (body, _) = world.insert(body, cube);
    let steps = (0..240).map(|_| {
        world.step();
        world.raw().bodies[body].translation()
    });
    steps.collect()
}

#[test]
fn cells_can_be_slippery() {
    // Ice to the east, full cells and slabs, and usual ground to the west.
    let ice = |cell: IVec3| (cell.x >= 0).then_some(0.05);
    let (mut ground, mut world) = slippery(|cell| cell.z >= 0, ice);
    let speed = Vec3::new(0.0, 0.0, 4.0);
    let far = |world: &mut _, x| {
        let from = Vec3::new(x, 0.41, -20.0);
        slide(world, from, speed, 0.5)[239].z - from.z
    };
    // v² / 2 µ g is 1.6 on the usual one, and 16 on ice.
    let usual = far(&mut world, -10.5);
    assert!((1.4..1.8).contains(&usual), "{usual}");
    let on_ice = far(&mut world, 10.5);
    assert!((10.0..16.5).contains(&on_ice), "{on_ice}");
    // Slabs are slippery too.
    for (x, friction) in [(-10.5, 0.5), (10.5, 0.05)] {
        let above = Vec3::new(x, -0.4, 10.5);
        let hits = world.raw().colliders.iter().filter(|(_, c)| {
            let is_parts = c.shape().as_compound().is_some();
            is_parts && c.shape().distance_to_point(c.position(), above, true) < 0.2
        });
        let hits: Vec<f32> = hits.map(|(_, c)| c.friction()).collect();
        assert_eq!(hits, [friction]);
    }
    // The ice melts, with the same shape.
    let before = world.raw().colliders.len();
    for (x, z) in [(0, -2), (0, -1), (1, -2), (1, -1)] {
        paint(&mut ground, IVec3::new(x, -1, z), |_| false, |_| None);
    }
    let mut found = Followed::default();
    let near = Mover {
        min: Vec3::new(-30.0, -1.0, -30.0),
        max: Vec3::new(30.0, 1.0, 30.0),
        ..mover(Vec3::ZERO)
    };
    ground.follow(world.raw(), &[near], -1..0, |_| false, &mut found);
    assert!(found.wake.contains(&7), "who rested on it feels it");
    build(&mut ground, &mut world);
    assert_eq!(world.raw().colliders.len(), before);
    let melted = far(&mut world, 20.5);
    assert!((1.4..1.8).contains(&melted), "{melted}");
}

#[test]
fn nothing_catches_where_slippery_cells_begin() {
    let mixed = |cell: IVec3| match (cell.x + 2 * cell.z).rem_euclid(5) {
        0 | 1 => Some(0.02),
        2 => Some(0.2),
        _ => None,
    };
    for speed in [Vec3::new(9.0, 0.0, 1.3), Vec3::new(-2.0, 0.0, -9.0)] {
        let (_, mut world) = slippery(|_| false, mixed);
        let from = (speed * -2.0).with_y(0.41);
        let way = slide(&mut world, from, speed, 0.0);
        let highest = way.iter().map(|at| at.y).fold(0.0, f32::max);
        assert!(highest < 0.415, "{highest}");
        let end = from + speed * 4.0;
        assert!(way[239].distance(end) < 0.4, "{} is not {end}", way[239]);
    }
}

#[test]
#[cfg(feature = "vehicles")]
fn a_car_takes_as_much_longer_to_stop_as_the_ground_holds_less() {
    use quasar_physics::vehicle3::{Controls, Setup, Vehicle, Wheel};
    let stops = |hold: f32| {
        let (_, mut world) = slippery(|_| false, |_| (hold < 1.0).then_some(0.5 * hold));
        // The faster it is, the less the rest of the way it stands counts.
        let speed = Vec3::new(0.0, 0.0, -15.0 * hold.sqrt());
        let at = Vec3::new(0.5, 0.9, 25.0);
        let body = RigidBodyBuilder::dynamic().translation(at).linvel(speed);
        let hull = ColliderBuilder::cuboid(1.2, 0.35, 2.2).mass(1000.0);
        let (body, _) = world.insert(body, hull);
        let places = [(-1.2, -1.6), (1.2, -1.6), (-1.2, 1.6), (1.2, 1.6)];
        let wheels = places.map(|(x, z)| Wheel {
            at: Vec3::new(x, -0.4, z),
            grip: 1.1,
            ..Wheel::default()
        });
        let mut car = Vehicle::new(Setup::default(), wheels.to_vec());
        for _ in 0..600 {
            let h = world.config().step.fixed_dt;
            let filter = QueryFilter::default();
            let brake = Controls::wheels(0.0, 0.0, 1.0);
            car.drive(world.raw_mut(), body, brake, filter, h);
            world.step();
        }
        let body = &world.raw().bodies[body];
        assert!(body.linvel().length() < 0.1, "{hold}: {}", body.linvel());
        at.z - body.translation().z
    };
    let usual = stops(1.0);
    for hold in [0.5, 0.05, 0.03] {
        // With this speed it should be the same way.
        let way = stops(hold);
        assert!((way / usual - 1.0).abs() < 0.2, "{hold}: {way} not {usual}");
    }
}
