use quasar_components::*;
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};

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
fn what_is_drawn_has_a_place() {
    let mut world = World::new();
    let drawn = [
        world.spawn(Mesh::default()).id(),
        world.spawn(Camera::default()).id(),
        world.spawn(Light::default()).id(),
        world.spawn(Sprite::default()).id(),
        world.spawn(Text::default()).id(),
        world.spawn(TileMap::default()).id(),
        world.spawn(Light2d::default()).id(),
    ];
    for entity in drawn {
        assert!(world.get::<GlobalTransform>(entity).is_some());
    }
}
