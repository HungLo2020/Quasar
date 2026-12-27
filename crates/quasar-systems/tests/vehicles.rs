//! Things with wheels, who sits in them, and the camera behind them.
use quasar_components::physics::{Body, Character, CharacterState, Collider, Joint, Velocity};
use quasar_components::vehicle::*;
use quasar_components::{ComponentsPlugin, GlobalTransform, Seat, Sitting, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use quasar_runtime::prelude::*;
use quasar_systems::physics::{Physics, PhysicsPlugin};
use std::time::Duration;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d()));
    app
}

fn run(app: &mut App, ticks: u32) {
    for _ in 0..ticks {
        app.frame(Duration::from_millis(50));
    }
}

/// A road with its top at 0.
fn road(app: &mut App) -> Entity {
    let road = (
        Collider::cuboid(4000.0, 1.0, 4000.0),
        Body {
            kind: quasar_components::physics::BodyKind::Static,
            ..Body::default()
        },
    );
    let at = Transform::from_xyz(0.0, -0.5, 0.0);
    app.world_mut().spawn((road, at)).id()
}

const WHEELS: [Vec3; 4] = [
    Vec3::new(-0.9, -0.4, -1.4),
    Vec3::new(0.9, -0.4, -1.4),
    Vec3::new(-0.9, -0.4, 1.4),
    Vec3::new(0.9, -0.4, 1.4),
];

/// Its middle is 0.8 above the road.
fn rover(app: &mut App, at: Transform) -> Entity {
    let world = app.world_mut();
    let body = Body {
        mass: 1200.0,
        ..Body::default()
    };
    let rover = (
        Vehicle::default(),
        body,
        Collider::cuboid(1.6, 0.6, 3.6),
        at,
    );
    let rover = world.spawn(rover).id();
    for (i, wheel) in WHEELS.into_iter().enumerate() {
        let steers = if i < 2 { 32.0 } else { 0.0 };
        let wheel = (
            Wheel {
                steers,
                ..Wheel::default()
            },
            Transform::from_translation(wheel),
        );
        world.spawn((wheel, ChildOf(rover)));
    }
    rover
}

fn place(app: &App, e: Entity) -> Transform {
    *app.world().get::<Transform>(e).unwrap()
}

fn set(app: &mut App, rover: Entity, throttle: f32, steer: f32, brake: f32) {
    let mut vehicle = app.world_mut().get_mut::<Vehicle>(rover).unwrap();
    (vehicle.throttle, vehicle.steer, vehicle.brake) = (throttle, steer, brake);
}

fn speed(app: &App, rover: Entity) -> f32 {
    app.world().get::<VehicleState>(rover).unwrap().speed
}

fn is_upright(app: &App, rover: Entity) -> bool {
    (place(app, rover).rotation * Vec3::Y).y > 0.9
}

#[test]
fn it_stands_as_it_was_put_and_falls_asleep() {
    let mut app = app();
    road(&mut app);
    let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
    run(&mut app, 100);
    let at = place(&app, rover);
    assert!(
        at.translation.distance(Vec3::new(0.0, 0.8, 0.0)) < 0.02,
        "{at:?}"
    );
    assert!(at.rotation.angle_between(Quat::IDENTITY) < 0.01);
    assert_eq!(app.world().get::<VehicleState>(rover).unwrap().on_ground, 4);
    run(&mut app, 100);
    assert_eq!(place(&app, rover), at, "it doesn't creep");
}

#[test]
fn it_drives_brakes_and_goes_back() {
    let mut app = app();
    let road = road(&mut app);
    let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
    run(&mut app, 20);
    set(&mut app, rover, 1.0, 0.0, 0.0);
    run(&mut app, 20);
    let early = speed(&app, rover);
    assert!((5.0..8.5).contains(&early), "{early}");
    run(&mut app, 200);
    let fast = speed(&app, rover);
    assert!((17.0..20.5).contains(&fast), "{fast}");
    let at = place(&app, rover);
    assert!(
        at.translation.z < -150.0 && at.translation.x.abs() < 0.5,
        "{at:?}"
    );
    // The wheels roll as fast as the ground goes by.
    let world = app.world_mut();
    let mut wheels = world.query::<&WheelState>();
    for wheel in wheels.iter(world) {
        assert_eq!(wheel.ground, Some(road));
        assert!((wheel.turning.to_radians() * 0.4 - fast).abs() < 0.5);
        assert!(wheel.slip < 1.0);
    }
    set(&mut app, rover, 0.0, 0.0, 1.0);
    run(&mut app, 60);
    assert!(speed(&app, rover).abs() < 0.05);
    let stopped = place(&app, rover).translation.z;
    assert!(stopped > at.translation.z - 30.0);
    // Backwards.
    set(&mut app, rover, -1.0, 0.0, 0.0);
    run(&mut app, 100);
    let back = speed(&app, rover);
    assert!((-6.5..-4.5).contains(&back), "{back}");
    assert!(is_upright(&app, rover));
}

/// A load on a `Joint` weighs on the wheels and is pulled like the rest of it.
#[test]
fn it_carries_what_is_joined_to_it() {
    let drive = |load: Option<f32>| {
        let mut app = app();
        road(&mut app);
        let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
        if let Some(mass) = load {
            let body = Body {
                mass,
                ..Body::default()
            };
            let cube = Collider::cuboid(0.8, 0.8, 0.8);
            let at = Transform::from_xyz(0.0, 0.8, 0.0);
            let load = (body, cube, Joint::default(), at, ChildOf(rover));
            app.world_mut().spawn(load);
        }
        run(&mut app, 40);
        let high = place(&app, rover).translation.y;
        set(&mut app, rover, 1.0, 0.0, 0.0);
        run(&mut app, 20);
        (high, speed(&app, rover))
    };
    let (alone, loaded) = (drive(None), drive(Some(1200.0)));
    assert!((alone.0 - loaded.0).abs() < 0.02, "{alone:?} {loaded:?}");
    assert!((alone.1 - loaded.1).abs() < 0.3, "{alone:?} {loaded:?}");
}

#[test]
fn it_turns_right_without_tipping_over() {
    let mut app = app();
    road(&mut app);
    let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
    set(&mut app, rover, 1.0, 0.0, 0.0);
    run(&mut app, 100);
    // At full speed, as sharp as it goes, this way and that.
    for (steer, ticks) in [(1.0, 20), (-1.0, 60), (1.0, 60)] {
        let before = place(&app, rover).rotation * Vec3::NEG_Z;
        set(&mut app, rover, 1.0, steer, 0.0);
        run(&mut app, 12);
        let now = place(&app, rover).rotation * Vec3::NEG_Z;
        let right = before.cross(Vec3::Y).dot(now);
        assert!(ticks > 0 && right * steer > 0.0 || steer < 0.0, "{right}");
        for _ in 0..ticks {
            run(&mut app, 1);
            assert!(is_upright(&app, rover), "{:?}", place(&app, rover));
        }
    }
    let now = place(&app, rover);
    assert!((0.5..1.1).contains(&now.translation.y), "{now:?}");
}

#[test]
fn it_is_faster_in_a_turn_where_its_grip_is_not_shared() {
    let after = |shared_grip| {
        let mut app = app();
        road(&mut app);
        let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
        let mut vehicle = app.world_mut().get_mut::<Vehicle>(rover).unwrap();
        (vehicle.shared_grip, vehicle.acceleration) = (shared_grip, 12.0);
        run(&mut app, 20);
        set(&mut app, rover, 1.0, 1.0, 0.0);
        run(&mut app, 60);
        speed(&app, rover)
    };
    let (shared, apart) = (after(1.0), after(0.0));
    assert!(apart > shared + 0.2, "{shared} {apart}");
}

#[test]
fn it_rights_itself_as_much_as_it_says() {
    let falls = |righting| {
        let mut app = app();
        let nose_down =
            Transform::from_xyz(0.0, 90.0, 0.0).with_rotation(Quat::from_rotation_x(-1.5));
        let rover = rover(&mut app, nose_down);
        let mut vehicle = app.world_mut().get_mut::<Vehicle>(rover).unwrap();
        vehicle.righting = righting;
        run(&mut app, 90);
        (place(&app, rover).rotation * Vec3::Y).y
    };
    let (helped, free) = (falls(0.6), falls(0.0));
    assert!(helped > 0.7 && free < 0.2, "{helped} {free}");
}

#[test]
fn a_loaded_front_changes_its_turns_as_much_as_it_says() {
    let turned = |load_grip| {
        let mut app = app();
        road(&mut app);
        let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
        let mut vehicle = app.world_mut().get_mut::<Vehicle>(rover).unwrap();
        (vehicle.load_grip, vehicle.acceleration) = (load_grip, 12.0);
        let load = Collider {
            density: 4000.0,
            ..Collider::cuboid(0.8, 0.4, 0.4)
        };
        let ahead = Transform::from_xyz(0.0, 0.0, -1.2);
        app.world_mut().spawn((load, ahead, ChildOf(rover)));
        run(&mut app, 20);
        set(&mut app, rover, 1.0, 1.0, 0.0);
        run(&mut app, 60);
        place(&app, rover).translation
    };
    let (by_load, even) = (turned(1.0), turned(0.0));
    assert!(by_load.distance(even) > 0.3, "{by_load} {even}");
}

#[test]
fn its_tyres_give_as_much_as_it_says() {
    let sideways = |slip_angle| {
        let mut app = app();
        road(&mut app);
        let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
        let mut wheels = app.world_mut().query::<&mut Wheel>();
        for mut wheel in wheels.iter_mut(app.world_mut()) {
            wheel.slip_angle = slip_angle;
        }
        set(&mut app, rover, 0.5, 0.3, 0.0);
        run(&mut app, 60);
        let goes = app.world().get::<Velocity>(rover).unwrap().linear;
        let own = place(&app, rover).rotation.inverse() * goes;
        (own.x / own.z).atan().abs().to_degrees()
    };
    let (stiff, gives) = (sideways(0.0), sideways(10.0));
    assert!((gives - stiff).abs() > 0.5, "{stiff} {gives}");
}

#[test]
fn its_brakes_hold_it_on_a_slope() {
    let mut app = app();
    let tilt = Quat::from_rotation_x(20f32.to_radians());
    let slope = Transform {
        rotation: tilt,
        ..Transform::IDENTITY
    };
    app.world_mut()
        .spawn((Collider::cuboid(100.0, 1.0, 400.0), slope));
    let at = tilt * Vec3::new(0.0, 1.3, 0.0);
    let rover = rover(
        &mut app,
        Transform {
            translation: at,
            ..slope
        },
    );
    set(&mut app, rover, 0.0, 0.0, 1.0);
    run(&mut app, 30);
    let before = place(&app, rover).translation;
    run(&mut app, 200);
    let after = place(&app, rover).translation;
    assert!(before.distance(after) < 0.05, "{before} {after}");
    // Let go it rolls, and the engine gets it up.
    set(&mut app, rover, 0.0, 0.0, 0.0);
    run(&mut app, 60);
    assert!(place(&app, rover).translation.distance(after) > 5.0);
    let low = place(&app, rover).translation.y;
    set(&mut app, rover, 1.0, 0.0, 0.0);
    run(&mut app, 100);
    let high = place(&app, rover).translation.y;
    assert!(high > low + 5.0, "{low} {high}");
}

/// Boards across the road, stones, and a drop.
#[test]
fn rough_ground_does_not_throw_it_about() {
    let mut app = app();
    road(&mut app);
    let mut some = 7u32;
    let mut random = || {
        some = some.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (some >> 16) as f32 / 65535.0
    };
    for i in 0..300 {
        let high = 0.05 + random() * 0.2;
        let size = Collider::cuboid(0.5 + random() * 2.0, high, 0.5 + random());
        let at = Transform {
            translation: Vec3::new(random() * 8.0 - 4.0, high / 2.0, -10.0 - i as f32),
            rotation: Quat::from_rotation_y(random() * 3.0),
            ..Transform::IDENTITY
        };
        app.world_mut().spawn((size, at));
    }
    let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
    let (mut most, mut shake, mut turning) = (0f32, 0f32, 0f32);
    for _ in 0..400 {
        let at = place(&app, rover);
        let ahead = at.rotation * Vec3::NEG_Z;
        // Somebody who holds the middle of the road.
        let steer = (-at.translation.x * 0.1 - ahead.x * 1.5).clamp(-1.0, 1.0);
        let slow = if speed(&app, rover) > 10.0 { 0.0 } else { 1.0 };
        set(&mut app, rover, slow, steer, 0.0);
        run(&mut app, 1);
        let v = app.world().get::<Velocity>(rover).unwrap();
        most = most.max(place(&app, rover).translation.y);
        shake = shake.max(v.linear.y.abs());
        turning = turning.max(v.angular.x.abs().max(v.angular.z.abs()));
        assert!(is_upright(&app, rover), "{at:?}");
    }
    let at = place(&app, rover);
    assert!(at.translation.z < -120.0, "it got through: {at:?}");
    assert!(
        most < 1.5 && shake < 3.0 && turning < 150.0,
        "{most} {shake} {turning}"
    );
}

/// It is as steady with few steps a second as with many.
#[test]
fn a_hard_spring_is_steady() {
    for spring in [0.8, 6.0, 20.0] {
        let mut app = app();
        road(&mut app);
        let rover = rover(&mut app, Transform::from_xyz(0.0, 3.0, 0.0));
        let world = app.world_mut();
        let mut wheels = world.query::<&mut Wheel>();
        for mut wheel in wheels.iter_mut(world) {
            wheel.spring = spring;
        }
        let mut highest = 0f32;
        for i in 0..160 {
            run(&mut app, 1);
            if i > 20 {
                highest = highest.max(place(&app, rover).translation.y);
            }
        }
        let y = place(&app, rover).translation.y;
        assert!((y - 0.8).abs() < 0.03, "{spring}: {y}");
        assert!(highest < 2.0, "{spring}: {highest}");
    }
}

fn driver(app: &mut App, at: Vec3) -> Entity {
    let world = app.world_mut();
    let who = (Character::default(), Collider::capsule(0.35, 1.8));
    world.spawn((who, Transform::from_translation(at))).id()
}

#[test]
fn getting_in_and_out() {
    let mut app = app();
    road(&mut app);
    let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
    let seat = (Seat::default(), Transform::from_xyz(-0.3, 0.6, 0.0));
    let seat = app.world_mut().spawn((seat, ChildOf(rover))).id();
    let who = driver(&mut app, Vec3::new(-3.0, 0.9, 0.0));
    run(&mut app, 20);
    let still = place(&app, rover);
    app.world_mut().entity_mut(who).insert(Sitting(seat));
    run(&mut app, 20);
    assert!(place(&app, rover).translation.distance(still.translation) < 0.01);
    set(&mut app, rover, 1.0, 0.0, 0.0);
    run(&mut app, 60);
    let at = place(&app, who).translation;
    let car = place(&app, rover);
    assert!(at.distance(car.affine().transform_point3(Vec3::new(-0.3, 0.6, 0.0))) < 0.01);
    assert!(at.z < -10.0);
    set(&mut app, rover, 0.0, 0.0, 1.0);
    run(&mut app, 60);
    let car = place(&app, rover).translation;
    // A wall on the side where they get out: they use the other.
    let wall = Transform::from_translation(car + Vec3::new(-2.0, 0.0, 0.0));
    app.world_mut()
        .spawn((Collider::cuboid(0.5, 5.0, 9.0), wall));
    run(&mut app, 2);
    app.world_mut().entity_mut(who).remove::<Sitting>();
    run(&mut app, 20);
    let out = place(&app, who).translation;
    assert!((out.x - car.x - 1.5).abs() < 0.2, "{out} {car}");
    assert!((out.y - 0.9).abs() < 0.1, "{out}");
    assert!(app.world().get::<CharacterState>(who).unwrap().on_ground);
    let hit = app
        .world()
        .resource::<Physics>()
        .cast_ray(out + Vec3::Y * 3.0, Vec3::NEG_Y, 9.0);
    assert_eq!(hit.unwrap().entity, who, "it is in the way again");
    // Whoever sits in what goes away is left where they are.
    app.world_mut().entity_mut(who).insert(Sitting(seat));
    run(&mut app, 5);
    app.world_mut().entity_mut(rover).despawn();
    run(&mut app, 20);
    assert!(app.world().get::<Sitting>(who).is_none());
    let left = place(&app, who).translation;
    assert!((left.y - 0.9).abs() < 0.1, "{left}");
}

#[test]
fn the_camera_stays_behind_and_out_of_walls() {
    let mut app = app();
    road(&mut app);
    let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
    let camera = (ChaseCamera::default(), ChildOf(rover));
    let camera = app.world_mut().spawn(camera).id();
    run(&mut app, 5);
    let eye = |app: &App| app.world().get::<GlobalTransform>(camera).unwrap().0;
    let from = |app: &App| Vec3::from(eye(app).translation) - place(app, rover).translation;
    assert!(
        from(&app).distance(Vec3::new(0.0, 2.8, 7.0)) < 0.1,
        "{}",
        from(&app)
    );
    let looks = eye(&app).transform_vector3(Vec3::NEG_Z);
    assert!(looks.z < -0.9 && looks.y < -0.1, "{looks}");
    set(&mut app, rover, 1.0, 1.0, 0.0);
    run(&mut app, 60);
    let back = place(&app, rover).rotation * Vec3::Z;
    let behind = from(&app).normalize();
    assert!(behind.dot(back) > 0.6, "{behind} {back}");
    // A wall right behind it.
    set(&mut app, rover, 0.0, 0.0, 1.0);
    run(&mut app, 80);
    let (at, back) = (place(&app, rover), place(&app, rover).rotation * Vec3::Z);
    let wall = Transform {
        translation: at.translation + back * 4.0,
        ..at
    };
    app.world_mut()
        .spawn((Collider::cuboid(20.0, 20.0, 0.5), wall));
    run(&mut app, 5);
    let away = from(&app).dot(back);
    assert!((2.0..3.8).contains(&away), "{away}");
}

#[test]
fn on_tracks_it_turns_on_the_spot_and_bends_at_speed() {
    let mut app = app();
    road(&mut app);
    let tank = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
    let mut vehicle = app.world_mut().get_mut::<Vehicle>(tank).unwrap();
    vehicle.tracks = true;
    run(&mut app, 20);
    let heading = |app: &App| {
        let ahead = place(app, tank).rotation * Vec3::NEG_Z;
        ahead.x.atan2(-ahead.z).to_degrees()
    };
    set(&mut app, tank, 0.0, 0.7, 0.0);
    run(&mut app, 15);
    let turned = heading(&app);
    assert!((20.0..179.0).contains(&turned), "to the right: {turned}");
    let at = place(&app, tank).translation;
    assert!(at.distance(Vec3::new(0.0, 0.8, 0.0)) < 0.5, "{at}");
    let world = app.world_mut();
    let mut wheels = world.query::<&WheelState>();
    let wheels: Vec<_> = wheels.iter(world).map(|w| (w.turning, w.steered)).collect();
    assert!(wheels.iter().all(|w| w.1 == 0.0), "{wheels:?}");
    assert_eq!(wheels.iter().filter(|w| w.0 > 0.0).count(), 2);

    // Fast, it takes a bend without spinning around or falling over.
    set(&mut app, tank, 1.0, 0.0, 0.0);
    run(&mut app, 100);
    assert!(speed(&app, tank) > 15.0, "{}", speed(&app, tank));
    let before = heading(&app);
    set(&mut app, tank, 1.0, 1.0, 0.0);
    run(&mut app, 20);
    let turned = (heading(&app) - before).rem_euclid(360.0);
    assert!((5.0..120.0).contains(&turned), "{turned}");
    assert!(speed(&app, tank) > 8.0, "{}", speed(&app, tank));
    assert!(is_upright(&app, tank));
}

/// A step as high as its wheels, one block ahead.
#[test]
fn on_tracks_it_climbs_what_wheels_cannot() {
    let gets = |tracks, track_climb| {
        let mut app = app();
        road(&mut app);
        let step = (
            Collider::cuboid(20.0, 0.8, 40.0),
            Body {
                kind: quasar_components::physics::BodyKind::Static,
                ..Body::default()
            },
            Transform::from_xyz(0.0, 0.4, -23.5),
        );
        app.world_mut().spawn(step);
        let tank = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
        let mut vehicle = app.world_mut().get_mut::<Vehicle>(tank).unwrap();
        vehicle.tracks = tracks;
        vehicle.track_climb = track_climb;
        set(&mut app, tank, 1.0, 0.0, 0.0);
        run(&mut app, 60);
        let at = place(&app, tank).translation;
        at.z < -8.0 && at.y > 1.4 && is_upright(&app, tank)
    };
    assert!(gets(true, 1.0));
    assert!(!gets(true, 0.0));
    assert!(!gets(false, 1.0));
}

#[test]
fn wheels_weigh_where_they_were_put() {
    let mut app = app();
    road(&mut app);
    let rover = rover(&mut app, Transform::from_xyz(0.0, 0.8, 0.0));
    app.world_mut().get_mut::<Body>(rover).unwrap().mass = 0.0;
    run(&mut app, 5);
    let weighs = |app: &App| {
        let physics = app.world().resource::<Physics>().dim3().unwrap();
        let mut bodies = physics.raw().bodies.iter();
        let body = bodies.find(|(_, b)| b.is_dynamic()).unwrap().1;
        (body.mass(), body.local_center_of_mass())
    };
    // 1.6 by 0.6 by 3.6.
    let (own, middle) = weighs(&app);
    assert!((own - 3.456).abs() < 1e-3 && middle.length() < 1e-4);
    let world = app.world_mut();
    for (i, mut wheel) in world.query::<&mut Wheel>().iter_mut(world).enumerate() {
        wheel.mass = if i < 2 { 1.0 } else { 3.0 };
    }
    run(&mut app, 100);
    let (mass, middle) = weighs(&app);
    assert!((mass - own - 8.0).abs() < 1e-3, "{mass}");
    let at = Vec3::new(0.0, -0.4 * 8.0, 1.4 * 4.0) / mass;
    assert!(middle.distance(at) < 0.01, "{middle} {at}");
    // It still stands as it was put, and rests.
    let now = place(&app, rover);
    assert!(
        now.translation.distance(Vec3::new(0.0, 0.8, 0.0)) < 0.03,
        "{now:?}"
    );
    run(&mut app, 50);
    assert_eq!(place(&app, rover), now);

    app.world_mut().entity_mut(rover).remove::<Vehicle>();
    run(&mut app, 1);
    assert!((weighs(&app).0 - own).abs() < 1e-3);
}
