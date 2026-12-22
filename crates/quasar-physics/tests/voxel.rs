#![cfg(feature = "voxel")]
use quasar_math::{IVec3, Vec3};
use quasar_physics::StepConfig;
use quasar_physics::dim3::{CollisionWorld, Mover, PhysicsWorld, WorldConfig3};
use quasar_physics::rapier3d::prelude::*;
use quasar_physics::voxel3::*;
use quasar_voxel::{
    Brush, BrushOp, BrushShape, Cube16, EditBatch, EditOptions, Schema, Snapshot, StorageKind,
    Volume,
};
use quasar_voxel_mesh::{MeshBuffers, SmoothOptions, SurfaceNetsExtractor};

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
