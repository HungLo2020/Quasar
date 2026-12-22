//! What ticks move is drawn between them, and only that.
use quasar_components::{
    ComponentsPlugin, DrawnTransforms, GlobalTransform, Motion, SmoothMotion, Transform,
};
use quasar_math::{Quat, Vec3};
use quasar_runtime::prelude::*;
use std::time::Duration;

const MS: fn(u64) -> Duration = Duration::from_millis;

#[derive(Component)]
struct Walker;

/// An app at 10 ticks a second whose walker moves 1 unit along X a tick.
fn app() -> (App, Entity) {
    let mut app = App::new();
    app.set_clock(Clock::new(10.0, 10))
        .add_plugins(ComponentsPlugin::default())
        .add_systems(FixedTick, |mut q: Query<&mut Transform, With<Walker>>| {
            for mut t in &mut q {
                t.translation.x += 1.0;
            }
        });
    let e = app.world_mut().spawn((Transform::default(), Walker)).id();
    (app, e)
}

fn drawn(app: &App, e: Entity) -> Vec3 {
    let world = app.world();
    let global = world.get::<GlobalTransform>(e).unwrap();
    world
        .resource::<DrawnTransforms>()
        .get(e, global)
        .translation()
}

#[test]
fn movement_is_drawn_between_ticks_and_the_simulation_is_not_touched() {
    let (mut app, e) = app();
    let child = app
        .world_mut()
        .spawn((Transform::from_xyz(0.0, 2.0, 0.0), ChildOf(e)))
        .id();
    app.frame(MS(100));
    let mut last = drawn(&app, e).x;
    // 40 frames a second: a quarter unit each frame, never a step or a stop.
    for _ in 0..12 {
        app.frame(MS(25));
        let x = drawn(&app, e).x;
        assert!((x - last - 0.25).abs() < 1e-4, "{last} -> {x}");
        assert!(drawn(&app, child).abs_diff_eq(Vec3::new(x, 2.0, 0.0), 1e-4));
        last = x;
    }
    assert_eq!(app.world().get::<Transform>(e).unwrap().translation.x, 4.0);
}

#[test]
fn jumps_new_entities_and_pauses_are_drawn_where_they_are() {
    let (mut app, e) = app();
    app.frame(MS(150));
    assert!((drawn(&app, e).x - 0.5).abs() < 1e-4);
    // A teleport during a tick.
    app.add_systems(
        PostTick,
        |clock: Res<Clock>, mut q: Query<(&mut Transform, &mut Motion), With<Walker>>| {
            if clock.tick() == 2 {
                for (mut t, mut m) in &mut q {
                    t.translation.x = 100.0;
                    m.jump();
                }
            }
        },
    );
    app.frame(MS(50));
    app.frame(MS(20));
    assert_eq!(drawn(&app, e).x, 100.0);
    // The next tick is smooth again.
    app.frame(MS(130));
    app.frame(MS(100));
    assert!(
        (drawn(&app, e).x - 101.5).abs() < 1e-3,
        "{}",
        drawn(&app, e)
    );
    let new = app
        .world_mut()
        .spawn((Transform::from_xyz(7.0, 0.0, 0.0), Walker))
        .id();
    app.frame(MS(10));
    assert_eq!(drawn(&app, new).x, 7.0);
    // Paused: the last tick, not the one before.
    app.world_mut().resource_mut::<Clock>().freeze();
    app.frame(MS(10));
    let at = app.world().get::<Transform>(e).unwrap().translation;
    assert_eq!(drawn(&app, e), at);
}

#[test]
fn what_frames_move_is_drawn_at_once() {
    let (mut app, e) = app();
    // Looks around every frame while walking in ticks, and is followed.
    let camera = app.world_mut().spawn(Transform::default()).id();
    app.add_systems(
        Frame,
        move |drawn: Res<DrawnTransforms>,
              time: Res<FrameTime>,
              mut q: Query<(Entity, &mut Transform, &GlobalTransform)>| {
            let player = q.get(e).map(|(_, _, g)| drawn.get(e, g)).unwrap();
            for (id, mut t, _) in &mut q {
                if id == e {
                    t.rotation = Quat::from_rotation_y(time.frame as f32 * 0.1);
                } else {
                    t.translation = player.translation() + Vec3::Y;
                }
            }
        },
    );
    app.frame(MS(100));
    for frame in 2..14u64 {
        app.frame(MS(30));
        let world = app.world();
        let global = world.get::<GlobalTransform>(e).unwrap();
        let shown = world.resource::<DrawnTransforms>().get(e, global);
        let (_, rotation, _) = shown.0.to_scale_rotation_translation();
        assert!(rotation.angle_between(Quat::from_rotation_y(frame as f32 * 0.1)) < 1e-3);
        // Between ticks, not on one, and the camera moves with it.
        let alpha = world.resource::<Clock>().interpolation() as f32;
        let x = world.get::<Transform>(e).unwrap().translation.x;
        assert!((shown.translation().x - (x - 1.0 + alpha)).abs() < 1e-3);
        assert!(drawn(&app, camera).abs_diff_eq(shown.translation() + Vec3::Y, 1e-4));
    }
}

#[test]
fn smoothing_can_be_turned_off() {
    let (mut app, e) = app();
    app.insert_resource(SmoothMotion(false));
    app.frame(MS(250));
    assert_eq!(drawn(&app, e).x, 2.0);
}
