use quasar_components::*;
use quasar_ecs::prelude::*;
use quasar_math::{DVec3, IVec3, Quat, Vec3};
use quasar_reflect::TypeRegistry;
use quasar_runtime::prelude::*;

fn close(a: Vec3, b: Vec3) -> bool {
    (a - b).length() < 1e-4
}

#[test]
fn transforms_propagate_down_the_hierarchy() {
    let mut world = World::new();
    let root = world
        .spawn(
            Transform::from_xyz(10.0, 0.0, 0.0)
                .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)),
        )
        .id();
    let child = world
        .spawn((Transform::from_xyz(0.0, 0.0, -1.0), ChildOf(root)))
        .id();
    let grandchild = world
        .spawn((
            Transform::from_xyz(0.0, 2.0, 0.0).with_scale(Vec3::splat(2.0)),
            ChildOf(child),
        ))
        .id();
    // No transform on this parent: the child is a root.
    let plain = world.spawn_empty().id();
    let orphan = world
        .spawn((Transform::from_xyz(1.0, 1.0, 1.0), ChildOf(plain)))
        .id();
    propagate_transforms(&mut world);
    let at = |e| world.get::<GlobalTransform>(e).unwrap().translation();
    assert!(close(at(root), Vec3::new(10.0, 0.0, 0.0)));
    // Rotating +90 degrees about Y turns -Z into -X.
    assert!(close(at(child), Vec3::new(9.0, 0.0, 0.0)), "{}", at(child));
    assert!(close(at(grandchild), Vec3::new(9.0, 2.0, 0.0)));
    assert!(close(at(orphan), Vec3::new(1.0, 1.0, 1.0)));
    // Moving the root moves the whole subtree.
    world.get_mut::<Transform>(root).unwrap().translation.x = 0.0;
    propagate_transforms(&mut world);
    assert!(close(
        world
            .get::<GlobalTransform>(grandchild)
            .unwrap()
            .translation(),
        Vec3::new(-1.0, 2.0, 0.0)
    ));
    // Reparenting takes effect on the next propagation.
    world.entity_mut(grandchild).insert(ChildOf(root));
    propagate_transforms(&mut world);
    assert!(close(
        world
            .get::<GlobalTransform>(grandchild)
            .unwrap()
            .translation(),
        Vec3::new(0.0, 2.0, 0.0)
    ));
}

fn sections_world() -> World {
    let mut world = World::new();
    world.insert_resource(Sections::new(16.0));
    world
}

#[test]
fn range_queries_follow_section_key_then_insertion_order() {
    let mut world = sections_world();
    let a = world.spawn_empty().id();
    let b = world.spawn_empty().id();
    let c = world.spawn_empty().id();
    let d = world.spawn_empty().id();
    Sections::place(&mut world, a, DVec3::new(20.0, 5.0, 5.0)); // section (1,0,0)
    Sections::place(&mut world, b, DVec3::new(5.0, 5.0, 5.0)); // (0,0,0)
    Sections::place(&mut world, c, DVec3::new(6.0, 5.0, 5.0)); // (0,0,0)
    Sections::place(&mut world, d, DVec3::new(5.0, 5.0, 20.0)); // (0,0,1)
    let s = world.resource::<Sections>();
    let all = s.query(DVec3::splat(-100.0), DVec3::splat(100.0));
    // Minecraft key order: x, then z, then y. (0,0,0) < (0,0,1) < (1,0,0).
    assert_eq!(all, [b, c, d, a]);
    assert_eq!(
        s.query(DVec3::new(0.0, 0.0, 0.0), DVec3::new(5.5, 10.0, 10.0)),
        [b]
    );
    // Moving within a section keeps the place; moving out appends elsewhere.
    Sections::place(&mut world, b, DVec3::new(7.0, 5.0, 5.0));
    assert_eq!(world.resource::<Sections>().in_section(IVec3::ZERO), [b, c]);
    Sections::place(&mut world, b, DVec3::new(25.0, 5.0, 5.0));
    assert_eq!(world.resource::<Sections>().in_section(IVec3::X), [a, b]);
    assert_eq!(world.get::<SectionMember>(b).unwrap().section, IVec3::X);
    // Despawning removes the entity; empty sections disappear.
    world.despawn(c);
    assert_eq!(
        world.resource::<Sections>().in_section(IVec3::ZERO),
        Vec::<Entity>::new()
    );
    assert_eq!(
        world.resource::<Sections>().non_empty(),
        [IVec3::Z, IVec3::X]
    );
    assert_eq!(world.resource::<Sections>().len(), 3);
    // Negative coordinates floor into negative sections.
    let e = world.spawn_empty().id();
    Sections::place(&mut world, e, DVec3::new(-0.5, -0.5, -0.5));
    assert_eq!(
        world.get::<SectionMember>(e).unwrap().section,
        IVec3::splat(-1)
    );
}

#[test]
fn section_membership_is_deterministic_on_the_runtime() {
    let run = || {
        let mut app = App::new();
        app.add_plugins(ComponentsPlugin::default())
            .add_systems(Startup, |mut c: Commands| {
                for i in 0..200 {
                    let x = ((i * 37) % 101) as f32 - 50.0;
                    let z = ((i * 53) % 97) as f32 - 48.0;
                    c.spawn((Transform::from_xyz(x, 64.0, z), Sectioned));
                }
            })
            .add_systems(
                FixedTick,
                |mut q: Query<&mut Transform, With<Sectioned>>| {
                    for mut t in &mut q {
                        t.translation.x += 3.0;
                    }
                },
            );
        app.run_ticks(10);
        let world = app.world_mut();
        let order = world
            .resource::<Sections>()
            .query(DVec3::splat(-1000.0), DVec3::splat(1000.0));
        order.iter().map(|e| e.to_bits()).collect::<Vec<_>>()
    };
    let a = run();
    assert_eq!(a.len(), 200);
    assert_eq!(a, run());
}

#[test]
fn synched_data_packs_dirty_slots_in_id_order() {
    let mut data = SynchedData::default();
    data.define(0, DataValue::Byte(0))
        .define(1, DataValue::Int(300))
        .define(5, DataValue::String("Zombie".into()));
    assert!(!data.is_dirty());
    data.set(5, DataValue::String("Bob".into()));
    data.set(0, DataValue::Byte(0)); // unchanged: not dirty
    data.set(1, DataValue::Int(299));
    assert_eq!(
        data.pack_dirty(),
        [
            (1, DataValue::Int(299)),
            (5, DataValue::String("Bob".into()))
        ]
    );
    assert!(data.pack_dirty().is_empty());
    assert_eq!(data.pack_all().len(), 3);
    let mut viewers = TrackedBy::default();
    let mut w = World::new();
    let (v1, v2) = (w.spawn_empty().id(), w.spawn_empty().id());
    assert!(viewers.add(v2) && viewers.add(v1) && !viewers.add(v2));
    assert_eq!(viewers.viewers(), [v2, v1]);
    assert!(viewers.remove(v2));
    assert_eq!(viewers.viewers(), [v1]);
}

#[test]
fn save_and_load_round_trip_by_game_id() {
    let mut app = App::new();
    app.add_plugins(ComponentsPlugin::default())
        .init_resource::<NetworkIds>();
    let world = app.world_mut();
    for (i, x) in [(3u32, 1.0f32), (1, 2.0), (2, 3.0)] {
        let mut data = SynchedData::default();
        data.define(0, DataValue::Float(x));
        world.spawn((
            NetworkId(i),
            Transform::from_xyz(x, 0.0, 0.0),
            Replicated::default(),
            data,
            Persistent,
        ));
    }
    world.spawn((NetworkId(9), Transform::default())); // not persistent
    let saved = save_entities(world, &["Replicated"]);
    assert_eq!(saved.len(), 3);
    let ids: Vec<_> = saved
        .iter()
        .map(|s| s.components["NetworkId"].clone())
        .collect();
    assert_eq!(ids, [1, 2, 3].map(serde_json::Value::from));
    assert!(!saved[0].components.contains_key("Replicated"));
    let text = serde_json::to_string(&saved).unwrap();

    let mut other = App::new();
    other
        .add_plugins(ComponentsPlugin::default())
        .init_resource::<NetworkIds>();
    let world = other.world_mut();
    let back: Vec<SavedEntity> = serde_json::from_str(&text).unwrap();
    let spawned = load_entities(world, &back).unwrap();
    assert_eq!(spawned.len(), 3);
    assert_eq!(
        world.get::<Transform>(spawned[0]).unwrap().translation.x,
        2.0
    );
    assert_eq!(
        world.get::<SynchedData>(spawned[2]).unwrap().get(0),
        Some(&DataValue::Float(1.0))
    );
    assert!(
        world.get::<GlobalTransform>(spawned[0]).is_some(),
        "required component added"
    );
    assert_eq!(save_entities(world, &["Replicated"]), saved);
    assert!(world.resource::<TypeRegistry>().get("Transform").is_some());
}
