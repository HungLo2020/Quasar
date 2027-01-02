//! Turrets look at their targets, also from a ship that rolls, and their shots
//! hit what moves.
use quasar_components::{
    AimAt, AimBarrel, AimMount, Aimed, ComponentsPlugin, GlobalTransform, InLevel, Level, Motion,
    Transform,
};
use quasar_math::{Quat, Shot, Vec3};
use quasar_runtime::prelude::*;
use quasar_systems::aim::AimPlugin;
use quasar_systems::physics::{Body, BodyKind, Collider, PhysicsPlugin, Velocity};
use std::time::Duration;

const TICK: f32 = 0.05;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, AimPlugin));
    app
}

fn tick(app: &mut App) {
    app.frame(Duration::from_millis(50));
}

/// A turret on `base`, and its barrel, half a unit in front of it and one up.
fn turret(app: &mut App, base: Entity) -> (Entity, Entity) {
    let world = app.world_mut();
    let mount = AimMount(quasar_math::AimMount {
        yaw_speed: 3.0,
        pitch_speed: 3.0,
        tolerance: 0.002,
        ..Default::default()
    });
    let on = Transform::from_xyz(0.0, 2.0, 0.0);
    let turret = world.spawn((mount, on, ChildOf(base))).id();
    let case = world.spawn((Transform::IDENTITY, ChildOf(turret))).id();
    let on = Transform::from_xyz(0.3, 1.0, -0.5);
    let barrel = world.spawn((AimBarrel, on, ChildOf(case))).id();
    (turret, barrel)
}

/// How far the line along the barrel passes by `point`.
fn beside(app: &App, barrel: Entity, point: Vec3) -> f32 {
    let barrel = app.world().get::<GlobalTransform>(barrel).unwrap();
    let way = point - barrel.translation();
    way.reject_from_normalized(barrel.forward()).length()
}

fn aimed(app: &App, turret: Entity) -> Aimed {
    *app.world().get::<Aimed>(turret).unwrap()
}

#[test]
fn a_turret_on_a_rolling_ship_stays_on_what_moves() {
    let mut app = app();
    let world = app.world_mut();
    let ship = world.spawn(Transform::IDENTITY).id();
    let plane = world.spawn(Transform::IDENTITY).id();
    let (turret, barrel) = turret(&mut app, ship);
    app.world_mut()
        .entity_mut(turret)
        .insert(AimAt::entity(plane));
    for i in 0..300 {
        let t = i as f32 * TICK;
        let world = app.world_mut();
        *world.get_mut::<Transform>(ship).unwrap() = Transform::from_xyz(t * 4.0, t.sin(), 0.0)
            .with_rotation(Quat::from_rotation_y(t * 0.3) * Quat::from_rotation_z(0.4 * t.sin()));
        let at = Vec3::new(40.0 * (t * 0.2).sin(), 25.0, -60.0);
        world.get_mut::<Transform>(plane).unwrap().translation = at;
        tick(&mut app);
        if i > 60 {
            let off = beside(&app, barrel, at);
            assert!(aimed(&app, turret).on_target, "{i}: {off}");
            assert!(off < 0.15, "{i}: {off}");
        }
    }
    // The mount only turns left and right, the barrel only up and down.
    let turned = |e| app.world().get::<Transform>(e).unwrap().rotation;
    assert_eq!((turned(turret).x, turned(turret).z), (0.0, 0.0));
    assert_eq!((turned(barrel).y, turned(barrel).z), (0.0, 0.0));
}

#[test]
fn without_a_target_it_stays_as_it_is() {
    let mut app = app();
    let world = app.world_mut();
    let ship = world.spawn(Transform::IDENTITY).id();
    let place = world.spawn(Level::new("cave")).id();
    let (turret, barrel) = turret(&mut app, ship);
    let way = |app: &App| {
        let at = |e| app.world().get::<Transform>(e).unwrap().rotation;
        (at(turret), at(barrel))
    };
    let by_hand = Quat::from_rotation_z(0.5);
    app.world_mut()
        .get_mut::<Transform>(turret)
        .unwrap()
        .rotation = by_hand;
    tick(&mut app);
    assert_eq!(way(&app), (by_hand, Quat::IDENTITY));

    let point = Vec3::new(-20.0, 3.0, 0.0);
    app.world_mut()
        .entity_mut(turret)
        .insert(AimAt::point(point));
    (0..40).for_each(|_| tick(&mut app));
    assert!(aimed(&app, turret).on_target && beside(&app, barrel, point) < 0.05);
    let before = way(&app);

    // A target that is gone, and one in another level.
    let gone = app.world_mut().spawn(Transform::IDENTITY).id();
    app.world_mut().despawn(gone);
    let away = app
        .world_mut()
        .spawn((Transform::from_xyz(0.0, 0.0, 9.0), ChildOf(place)))
        .id();
    for target in [gone, away] {
        app.world_mut()
            .entity_mut(turret)
            .insert(AimAt::entity(target));
        tick(&mut app);
        assert_eq!(aimed(&app, turret), Aimed::default());
        assert_eq!(way(&app), before);
    }
    assert_ne!(
        app.world().get::<InLevel>(away),
        app.world().get::<InLevel>(turret)
    );

    app.world_mut()
        .entity_mut(turret)
        .insert(AimAt::direction(Vec3::Z));
    (0..40).for_each(|_| tick(&mut app));
    assert!(aimed(&app, turret).on_target);
    app.world_mut().entity_mut(turret).remove::<AimAt>();
    tick(&mut app);
    assert!(!aimed(&app, turret).on_target);
}

#[test]
fn a_searchlight_of_one_part_turns_both_ways_on_a_wall() {
    let mut app = app();
    let world = app.world_mut();
    // On a wall that looks to +X: "up" for it is away from the wall.
    let wall = world
        .spawn(Transform::from_xyz(1.0, 5.0, 0.0).with_rotation(Quat::from_rotation_z(-1.57)))
        .id();
    let light = world
        .spawn((AimMount::default(), Transform::IDENTITY, ChildOf(wall)))
        .id();
    let point = Vec3::new(9.0, 0.0, 4.0);
    world.entity_mut(light).insert(AimAt::point(point));
    (0..60).for_each(|_| tick(&mut app));
    assert!(aimed(&app, light).on_target);
    assert!(beside(&app, light, point) < 0.1);
}

#[test]
fn led_shots_of_a_moving_ship_hit_a_moving_target() {
    let gravity = Vec3::new(0.0, -9.81, 0.0);
    let mut app = app();
    app.add_plugins(PhysicsPlugin::three_d());
    let world = app.world_mut();
    let moves = |by: [f32; 3]| {
        let body = Body {
            kind: BodyKind::Kinematic,
            ..Body::default()
        };
        (
            body,
            Velocity {
                linear: by.into(),
                ..Velocity::default()
            },
        )
    };
    let ship = world
        .spawn((Transform::IDENTITY, moves([6.0, 0.0, -3.0])))
        .id();
    let plane = world
        .spawn((
            Transform::from_xyz(50.0, 30.0, -70.0),
            moves([-25.0, 2.0, 5.0]),
        ))
        .id();
    let (turret, barrel) = turret(&mut app, ship);
    let shot = Shot {
        speed: 90.0,
        gravity,
        barrel: 2.0,
        ..Shot::default()
    };
    app.world_mut()
        .entity_mut(turret)
        .insert(AimAt::entity(plane).leading(shot));
    (0..40).for_each(|_| tick(&mut app));
    let aim = aimed(&app, turret);
    assert!(aim.on_target && aim.reachable);

    // Fire: a falling ball that starts with the speed of the ship.
    let place = *app.world().get::<GlobalTransform>(barrel).unwrap();
    let muzzle = place.transform_point(Vec3::new(0.0, 0.0, -2.0));
    let speed = place.forward() * shot.speed + Vec3::new(6.0, 0.0, -3.0);
    let ball = app
        .world_mut()
        .spawn((
            Transform::from_translation(muzzle),
            Collider::sphere(0.1),
            Body::default(),
            Velocity {
                linear: speed,
                ..Velocity::default()
            },
        ))
        .id();
    let apart = |app: &App| {
        let at = |e| app.world().get::<GlobalTransform>(e).unwrap().translation();
        at(ball).distance(at(plane))
    };
    let mut nearest = f32::MAX;
    for _ in 0..(aim.time.unwrap() / TICK).ceil() as usize + 1 {
        tick(&mut app);
        nearest = nearest.min(apart(&app));
    }
    // Between two ticks they come 5 units closer, so they are within half
    // of that in one of them.
    assert!(nearest < 2.8, "{nearest}");

    // Out of range: it looks at the target, and says so.
    let weak = Shot {
        speed: 15.0,
        ..shot
    };
    app.world_mut()
        .entity_mut(turret)
        .insert(AimAt::entity(plane).leading(weak));
    tick(&mut app);
    let aim = aimed(&app, turret);
    assert!(!aim.reachable && !aim.on_target && aim.time.is_none());
}

#[test]
fn a_jump_is_not_taken_for_speed() {
    let mut app = app();
    let world = app.world_mut();
    let ship = world.spawn(Transform::IDENTITY).id();
    let target = world.spawn(Transform::from_xyz(0.0, 2.0, -50.0)).id();
    let (turret, _) = turret(&mut app, ship);
    app.world_mut()
        .entity_mut(turret)
        .insert(AimAt::entity(target).leading(Shot::default()));
    (0..20).for_each(|_| tick(&mut app));
    let world = app.world_mut();
    world.get_mut::<Transform>(ship).unwrap().translation.z = -20.0;
    world.get_mut::<Motion>(ship).unwrap().jump();
    tick(&mut app);
    let time = aimed(&app, turret).time.unwrap();
    assert!((time - 0.6).abs() < 0.02, "{time}");
}
