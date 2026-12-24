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
    ground.follow(&[], 0..1, |_| false, &mut found);
    ground.build(world.raw_mut(), |_| false, ColliderBuilder::new);
    assert_eq!(world.raw().colliders.len(), 0, "nothing is near");
    ground.follow(&[mover(from.with_y(8.0))], 0..1, |_| false, &mut found);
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
    ground.follow(&[mover(from.with_y(8.0))], 0..1, |_| false, &mut found);
    ground.build(world.raw_mut(), |_| false, ColliderBuilder::new);
    world.update();
    assert!(found.wake.contains(&7));
    assert_eq!(hit(&world), None);
    assert!(ground.cast(from, down, 100.0).is_none());

    // Where nothing is loaded, it has to wait.
    ground.follow(&[mover(from.with_y(8.0))], 0..1, |_| true, &mut found);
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
        ground.follow(&[near], 0..1, |_| false, &mut Followed::default());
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
    ground.follow(movers, store.layers(), missing, &mut found);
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
        ground.follow(movers, layers, |_| false, &mut found);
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
        let mover = Mover {
            id: 1,
            center: (min + max) / 2.0,
            min,
            max,
            reach: Vec3::splat(reach),
            asleep,
        };
        let mut found = Followed::default();
        ground.follow(&[mover], 0..4, |c| c.x >= end, &mut found);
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
