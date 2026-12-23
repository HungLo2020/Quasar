//! What floats, swims and drifts in water.
use quasar_components::physics::{Body, Character, Collider, Velocity};
use quasar_components::{
    AssetRoot, ComponentsPlugin, Floats, InLiquid, Mesh, Shape, Sprite, Transform,
};
use quasar_math::{Quat, Vec3};
use quasar_runtime::prelude::*;
use quasar_systems::physics::PhysicsPlugin;
use quasar_systems::water::*;
use std::time::Duration;

fn app(water: Water) -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d()));
    app.world_mut().spawn((water, Transform::default()));
    app.startup();
    app
}

fn run(app: &mut App, seconds: f32) {
    for _ in 0..(seconds * 20.0) as u32 {
        app.frame(Duration::from_millis(50));
    }
}

fn place(app: &App, e: Entity) -> Transform {
    *app.world().get::<Transform>(e).unwrap()
}

#[test]
fn a_crate_floats_level_and_a_stone_sinks() {
    let mut app = app(Water::lake([40.0; 2]));
    let mut thing = |density: f32, x: f32| {
        let mut at = Transform::from_xyz(x, 3.0, 0.0);
        at.rotation = Quat::from_rotation_z(0.5) * Quat::from_rotation_x(0.3);
        let shape = Collider::cuboid(2.0, 1.0, 2.0);
        app.world_mut()
            .spawn((Body::default(), shape, Floats::new(density), at))
            .id()
    };
    let (wood, stone) = (thing(0.5, 0.0), thing(2.5, 8.0));
    run(&mut app, 12.0);
    let at = place(&app, wood);
    assert!(at.translation.y.abs() < 0.12, "{at:?}");
    assert!((at.rotation * Vec3::Y).y > 0.99, "{at:?}");
    assert!(place(&app, stone).translation.y < -10.0);
    let state = app.world().get::<InLiquid>(wood).unwrap();
    assert!(state.liquid == "water" && (state.depth - 0.5).abs() < 0.12);
}

#[test]
fn things_ride_the_waves_and_rivers_carry_them() {
    let mut water = Water::sea();
    (water.waves, water.wave_length) = (0.8, 30.0);
    let mut sea = app(water);
    let cork = (
        Body::default(),
        Collider::cuboid(0.5, 0.5, 0.5),
        Floats::new(0.4),
        Transform::default(),
    );
    let e = sea.world_mut().spawn(cork.clone()).id();
    let (mut least, mut most) = (0.0f32, 0.0f32);
    for _ in 0..300 {
        run(&mut sea, 0.05);
        let y = place(&sea, e).translation.y;
        (least, most) = (least.min(y), most.max(y));
    }
    assert!(least < -0.15 && most > 0.25, "{least} {most}");

    let points = vec![[0.0, 0.0, 0.0, 8.0], [60.0, -3.0, 0.0, 8.0]];
    let mut river = app(Water::river(points, 2.5));
    let e = river.world_mut().spawn(cork).id();
    run(&mut river, 10.0);
    let at = place(&river, e).translation;
    assert!((12.0..27.0).contains(&at.x) && at.y < -0.3, "{at}");
    let speed = river.world().get::<Velocity>(e).unwrap().linear;
    assert!(speed.x > 1.5);
}

#[test]
fn a_character_swims() {
    let mut app = app(Water::lake([100.0; 2]));
    let hero = app
        .world_mut()
        .spawn((
            Character::default(),
            Collider::capsule(0.4, 1.8),
            Floats::default(),
            Transform::from_xyz(0.0, 0.5, 0.0),
        ))
        .id();
    let set = |app: &mut App, swim: f32, walk: f32| {
        let mut c = app.world_mut().get_mut::<Character>(hero).unwrap();
        (c.swim, c.walk) = (swim, Vec3::X * walk);
    };
    set(&mut app, -2.0, 0.0);
    run(&mut app, 3.0);
    let deep = place(&app, hero).translation.y;
    assert!((-7.0..-4.0).contains(&deep), "{deep}");
    set(&mut app, 2.0, 3.0);
    run(&mut app, 8.0);
    // At the surface, and it stays there.
    let at = place(&app, hero).translation;
    assert!((-0.9..0.3).contains(&at.y) && at.x > 8.0, "{at}");
    let y = at.y;
    run(&mut app, 1.0);
    assert!((place(&app, hero).translation.y - y).abs() < 0.15);
}

#[test]
fn a_thing_is_as_large_as_it_looks() {
    let mut app = app(Water::lake([40.0; 2]));
    let dir = tempfile::tempdir().unwrap();
    // A slope from -3 up to 3, 2 deep.
    let mut bytes = Vec::new();
    for p in [[0.0_f32, -3.0, -1.0], [0.0, -3.0, 1.0], [1.0, 3.0, 0.0]] {
        p.iter().for_each(|x| bytes.extend(x.to_le_bytes()));
    }
    std::fs::write(dir.path().join("boat.bin"), &bytes).unwrap();
    std::fs::write(
        dir.path().join("boat.gltf"),
        r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,-3,-1],"max":[1,3,1]}],
        "bufferViews":[{"buffer":0,"byteLength":36}],"buffers":[{"uri":"boat.bin","byteLength":36}]}"#,
    )
    .unwrap();
    app.insert_resource(AssetRoot::folder(dir.path()));
    let world = app.world_mut();
    let boat = Mesh {
        shape: Shape::Model("boat.gltf".into()),
        ..Mesh::default()
    };
    let sprite = Sprite {
        size: [2.0, 6.0],
        ..Sprite::default()
    };
    let told = Floats::new(0.0);
    let at = Transform::from_xyz(0.0, -1.5, 0.0);
    let boat = world.spawn((boat, Collider::default(), told, at)).id();
    let sprite = world.spawn((sprite, told, at)).id();
    run(&mut app, 0.1);
    for e in [boat, sprite] {
        let depth = app.world().get::<InLiquid>(e).unwrap().depth;
        assert!((depth - 0.75).abs() < 0.01, "{depth}");
    }
}
