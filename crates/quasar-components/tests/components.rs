use quasar_components::*;
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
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

#[test]
fn viewers_keep_their_order() {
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
    app.add_plugins(ComponentsPlugin)
        .init_resource::<NetworkIds>();
    let world = app.world_mut();
    for (i, x) in [(3u32, 1.0f32), (1, 2.0), (2, 3.0)] {
        world.spawn((
            NetworkId(i),
            Transform::from_xyz(x, 0.0, 0.0),
            Replicated::default(),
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
        .add_plugins(ComponentsPlugin)
        .init_resource::<NetworkIds>();
    let world = other.world_mut();
    let back: Vec<SavedEntity> = serde_json::from_str(&text).unwrap();
    let spawned = load_entities(world, &back).unwrap();
    assert_eq!(spawned.len(), 3);
    assert_eq!(
        world.get::<Transform>(spawned[0]).unwrap().translation.x,
        2.0
    );
    assert!(
        world.get::<GlobalTransform>(spawned[0]).is_some(),
        "required component added"
    );
    assert_eq!(save_entities(world, &["Replicated"]), saved);
    assert!(world.resource::<TypeRegistry>().get("Transform").is_some());
}
