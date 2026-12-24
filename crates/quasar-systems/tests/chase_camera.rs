//! A camera that the player turns around a character.
use quasar_components::vehicle::{ChaseCamera, Seat, Sitting};
use quasar_components::{ComponentsPlugin, GlobalTransform, Transform};
use quasar_math::Vec3;
use quasar_runtime::prelude::*;
use quasar_systems::physics::*;
use std::time::Duration;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d()));
    let floor = Transform::from_xyz(0.0, -0.5, 0.0);
    app.world_mut()
        .spawn((Collider::cuboid(100.0, 1.0, 100.0), floor));
    app
}

fn run(app: &mut App, ticks: u32) {
    for _ in 0..ticks {
        app.frame(Duration::from_millis(50));
    }
}

fn someone(app: &mut App, camera: ChaseCamera) -> (Entity, Entity) {
    let w = app.world_mut();
    let body = (Character::default(), Collider::capsule(0.4, 1.8));
    let me = w.spawn((body, Transform::from_xyz(0.0, 0.9, 0.0))).id();
    // Not right below it, as when there is a model in between.
    let model = w.spawn((Transform::default(), ChildOf(me))).id();
    (me, w.spawn((camera, ChildOf(model))).id())
}

fn sees(app: &App, camera: Entity) -> (Vec3, Vec3) {
    let place = app.world().get::<GlobalTransform>(camera).unwrap();
    let ahead = place.0.transform_vector3(Vec3::NEG_Z);
    (place.translation(), ahead)
}

#[test]
fn the_player_turns_it_and_walls_stop_it() {
    let mut app = app();
    let camera = ChaseCamera {
        distance: 4.0,
        turn: Some(0.0),
        ..Default::default()
    };
    let (me, camera) = someone(&mut app, camera);
    run(&mut app, 10);
    let (eye, ahead) = sees(&app, camera);
    let head = app.world().get::<Transform>(me).unwrap().translation + Vec3::Y;
    assert!((eye - head).distance(Vec3::Z * 4.0) < 0.05, "{eye}");
    assert!(ahead.distance(Vec3::NEG_Z) < 1e-3, "{ahead}");

    // To the left, and down from above. At once, and whatever way the
    // character faces.
    let look = |app: &mut App, change: &dyn Fn(&mut ChaseCamera)| {
        change(&mut app.world_mut().get_mut(camera).unwrap());
        run(app, 1);
        sees(app, camera)
    };
    let (eye, ahead) = look(&mut app, &|c| c.look_around(90.0, -30.0));
    let (sin, cos) = 30f32.to_radians().sin_cos();
    assert!(ahead.distance(Vec3::new(-cos, -sin, 0.0)) < 1e-3, "{ahead}");
    let way = Vec3::new(cos, sin, 0.0) * 4.0;
    assert!((eye - head).distance(way) < 0.05, "{eye}");
    // Never over the top.
    let (_, ahead) = look(&mut app, &|c| c.look_around(0.0, -500.0));
    assert!(ahead.y < -0.99 && ahead.x < 0.0, "{ahead}");

    // Over the right shoulder, looking along -X: that is to -Z.
    let (eye, _) = look(&mut app, &|c| (c.tilt, c.side) = (0.0, 0.5));
    assert!((eye - head).distance(Vec3::new(4.0, 0.0, -0.5)) < 0.05);
    let wall = Transform::from_xyz(2.0, 2.0, 0.0);
    app.world_mut()
        .spawn((Collider::cuboid(0.2, 4.0, 4.0), wall));
    run(&mut app, 2);
    let (eye, ahead) = sees(&app, camera);
    assert!((1.2..1.8).contains(&eye.x), "{eye}");
    assert!(ahead.distance(Vec3::NEG_X) < 1e-3, "{ahead}");
}

#[test]
fn what_one_rides_is_not_in_the_way() {
    let mut app = app();
    let camera = ChaseCamera {
        distance: 4.0,
        look_up: 0.0,
        turn: Some(0.0),
        ..Default::default()
    };
    let (me, camera) = someone(&mut app, camera);
    let w = app.world_mut();
    let beast = (Character::default(), Collider::cuboid(2.0, 2.0, 5.0));
    let beast = w.spawn((beast, Transform::from_xyz(5.0, 1.0, 0.0))).id();
    let seat = Transform::from_xyz(0.0, 0.5, 0.0);
    let seat = w.spawn((Seat::default(), seat, ChildOf(beast))).id();
    w.entity_mut(me).insert(Sitting(seat));
    run(&mut app, 30);
    let rider = app.world().get::<GlobalTransform>(me).unwrap();
    let (eye, _) = sees(&app, camera);
    let off = (eye - rider.translation()).length();
    assert!((off - 4.0).abs() < 0.2, "{eye} {}", rider.translation());
}
