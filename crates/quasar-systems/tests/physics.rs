//! The physics components in a running game, in 2D and 3D.
use quasar_components::render::{Mesh, Shape, Sprite};
use quasar_components::{
    AssetRoot, ComponentsPlugin, Floats, GlobalTransform, InLiquid, Transform,
};
use quasar_math::{Quat, Vec3};
use quasar_runtime::prelude::*;
use quasar_systems::physics::*;
use std::time::Duration;

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

fn at(x: f32, y: f32, z: f32) -> Transform {
    Transform::from_xyz(x, y, z)
}

fn app(plugin: PhysicsPlugin) -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, plugin));
    app
}

/// Runs `f` in 2D and in 3D.
fn both(f: impl Fn(App, &str)) {
    f(app(PhysicsPlugin::two_d()), "2D");
    f(app(PhysicsPlugin::three_d()), "3D");
}

fn ticks(app: &mut App, n: u32) {
    for _ in 0..n {
        app.frame(Duration::from_millis(50));
    }
}

fn place(app: &App, e: Entity) -> Vec3 {
    app.world().get::<Transform>(e).unwrap().translation
}

fn get<C: Component + Clone>(app: &App, e: Entity) -> C {
    app.world().get::<C>(e).unwrap().clone()
}

fn floor(app: &mut App) -> Entity {
    app.world_mut()
        .spawn((Collider::cuboid(100.0, 1.0, 100.0), at(0.0, -0.5, 0.0)))
        .id()
}

#[track_caller]
fn near(a: f32, b: f32, room: f32, what: &str) {
    assert!((a - b).abs() <= room, "{what}: {a} is not {b}");
}

#[test]
fn bodies_fall_rest_and_keep_their_drawing_order() {
    both(|mut app, d| {
        floor(&mut app);
        let e = app
            .world_mut()
            .spawn((
                Body::default(),
                Collider::cuboid(1.0, 1.0, 1.0),
                at(0.0, 5.0, 3.0),
            ))
            .id();
        ticks(&mut app, 10);
        // Half a second of falling: 1.2 m, at 4.9 m/s.
        near(place(&app, e).y, 5.0 - 1.226, 0.1, d);
        near(get::<Velocity>(&app, e).linear.y, -4.9, 0.2, d);
        ticks(&mut app, 60);
        near(place(&app, e).y, 0.5, 0.01, d);
        near(place(&app, e).z, 3.0, 0.05, d);
        near(get::<Velocity>(&app, e).linear.length(), 0.0, 0.01, d);
        assert!(app.world().resource::<Physics>().problems().is_empty());
    });
}

#[test]
fn a_body_can_become_heavier() {
    both(|mut app, d| {
        app.world_mut().resource_mut::<PhysicsSettings>().gravity = Vec3::ZERO;
        let push = Force {
            push: v(4.0, 0.0, 0.0),
            turn: Vec3::ZERO,
        };
        let body = Body {
            mass: 2.0,
            ..Body::default()
        };
        let thing = (body, Collider::sphere(0.5), push, Transform::IDENTITY);
        let thing = app.world_mut().spawn(thing).id();
        ticks(&mut app, 20);
        near(get::<Velocity>(&app, thing).linear.x, 2.0, 0.02, d);
        app.world_mut().get_mut::<Body>(thing).unwrap().mass = 8.0;
        ticks(&mut app, 20);
        near(get::<Velocity>(&app, thing).linear.x, 2.5, 0.02, d);
    });
}

/// Whether nothing of it is worked out any more.
fn sleeps(app: &App, e: Entity) -> bool {
    let physics = app.world().resource::<Physics>();
    let id = u128::from(e.to_bits());
    match physics.dim3() {
        Some(deep) => {
            let mut bodies = deep.raw().bodies.iter();
            bodies.any(|(_, b)| b.user_data == id && b.is_sleeping())
        }
        None => {
            let mut bodies = physics.dim2().unwrap().raw().bodies.iter();
            bodies.any(|(_, b)| b.user_data == id && b.is_sleeping())
        }
    }
}

#[test]
fn a_steady_force_lets_a_body_sleep() {
    both(|mut app, d| {
        floor(&mut app);
        let weight = -app.world().resource::<PhysicsSettings>().gravity * 2.0;
        let body = Body {
            mass: 2.0,
            ..Body::default()
        };
        let mut spawn = |x: f32, y: f32, push: Vec3| {
            let force = Force {
                push,
                turn: Vec3::ZERO,
            };
            let thing = (body, Collider::cuboid(1.0, 1.0, 1.0), force, at(x, y, 0.0));
            app.world_mut().spawn(thing).id()
        };
        let hovers = spawn(-4.0, 5.0, weight);
        let heavy = spawn(0.0, 0.5, weight * 0.9);
        let leans = spawn(4.0, 0.5, v(1.0, 0.0, 0.0));
        let all = [hovers, heavy, leans];
        ticks(&mut app, 60);
        assert_eq!(all.map(|e| sleeps(&app, e)), [true; 3], "{d}");

        // A ten-thousandth more is as good as the same.
        for e in all {
            app.world_mut().get_mut::<Force>(e).unwrap().push *= 1.0001;
        }
        ticks(&mut app, 2);
        assert_eq!(all.map(|e| sleeps(&app, e)), [true; 3], "{d}");
        // A little more each tick adds up.
        for _ in 0..200 {
            app.world_mut().get_mut::<Force>(heavy).unwrap().push *= 1.001;
            ticks(&mut app, 1);
        }
        assert!(place(&app, heavy).y > 1.0, "{d}: {}", place(&app, heavy));

        app.world_mut().get_mut::<Force>(leans).unwrap().push.x = 30.0;
        app.world_mut().entity_mut(hovers).remove::<Force>();
        ticks(&mut app, 20);
        assert!(place(&app, leans).x > 5.0, "{d}: {}", place(&app, leans));
        assert!(place(&app, hovers).y < 2.0, "{d}: {}", place(&app, hovers));
    });
}

#[test]
fn what_held_a_body_still_can_change() {
    both(|mut app, d| {
        let gravity = app.world().resource::<PhysicsSettings>().gravity;
        let mut spawn = |x: f32| {
            let body = Body {
                mass: 2.0,
                ..Body::default()
            };
            let force = Force {
                push: gravity * -2.0,
                turn: Vec3::ZERO,
            };
            let thing = (body, Collider::sphere(0.5), force, at(x, 0.0, 0.0));
            app.world_mut().spawn(thing).id()
        };
        let (lighter, other) = (spawn(0.0), spawn(5.0));
        ticks(&mut app, 60);
        assert!(sleeps(&app, lighter) && sleeps(&app, other), "{d}");
        app.world_mut().get_mut::<Body>(lighter).unwrap().mass = 1.0;
        ticks(&mut app, 20);
        assert!(place(&app, lighter).y > 1.0, "{d}");
        assert!(sleeps(&app, other), "{d}");
        app.world_mut().resource_mut::<PhysicsSettings>().gravity = Vec3::ZERO;
        ticks(&mut app, 20);
        assert!(place(&app, other).y > 1.0, "{d}");
    });
}

#[test]
fn sleeping_bodies_feel_another_gravity() {
    both(|mut app, d| {
        let gravity = |app: &mut App, to: Vec3| {
            app.world_mut().resource_mut::<PhysicsSettings>().gravity = to;
        };
        gravity(&mut app, Vec3::ZERO);
        let mut spawn = |body: Body, x: f32| {
            let thing = (body, Collider::sphere(0.5), at(x, 5.0, 0.0));
            app.world_mut().spawn(thing).id()
        };
        let ball = spawn(Body::default(), 0.0);
        let balloon = Body {
            gravity: 0.0,
            ..Body::default()
        };
        let balloon = spawn(balloon, 5.0);
        ticks(&mut app, 60);
        assert!(sleeps(&app, ball) && sleeps(&app, balloon), "{d}");
        floor(&mut app);
        gravity(&mut app, v(0.0, -9.81, 0.0));
        ticks(&mut app, 100);
        near(place(&app, ball).y, 0.5, 0.01, d);
        assert!(sleeps(&app, ball), "{d}: gravity that stays wakes nothing");
        assert!(sleeps(&app, balloon), "{d}");
        gravity(&mut app, v(0.0, 9.81, 0.0));
        ticks(&mut app, 10);
        assert!(place(&app, ball).y > 1.0, "{d}: {}", place(&app, ball));
        near(place(&app, balloon).y, 5.0, 1e-4, d);
    });
}

#[test]
fn sleeping_bodies_feel_changes_of_the_liquid() {
    both(|mut app, d| {
        let water = InLiquid {
            liquid: "water".into(),
            depth: 1.0,
            density: 1.0,
            drag: 2.0,
            ..InLiquid::default()
        };
        let float = |app: &mut App| {
            let body = Body {
                mass: 2.0,
                ..Body::default()
            };
            let thing = (body, Collider::cuboid(1.0, 1.0, 1.0), at(0.0, 5.0, 0.0));
            let wet = (Floats::new(1.0), water.clone());
            let e = app.world_mut().spawn((thing, wet)).id();
            ticks(app, 100);
            assert!(sleeps(app, e), "{d}: still water lets it sleep");
            (e, place(app, e))
        };
        let change = |app: &mut App, to: InLiquid| {
            let (e, from) = float(app);
            *app.world_mut().get_mut::<InLiquid>(e).unwrap() = to;
            ticks(app, 20);
            let turned = get::<Transform>(app, e).rotation;
            let moved = place(app, e) - from;
            app.world_mut().despawn(e);
            (moved, turned)
        };
        let gone = change(&mut app, InLiquid::default()).0;
        assert!(gone.y < -3.0, "{d}: {gone}");
        let flows = InLiquid {
            flow: v(2.0, 0.0, 0.0),
            ..water.clone()
        };
        let carried = change(&mut app, flows).0;
        assert!(carried.x > 0.8, "{d}: {carried}");
        let tips = InLiquid {
            lever: v(0.2, 0.0, 0.0),
            ..water.clone()
        };
        let (moved, turned) = change(&mut app, tips);
        assert!(moved.length() < 0.1, "{d}: {moved}");
        assert!(turned.angle_between(Quat::IDENTITY) > 0.3, "{d}: {turned}");
        // It can't float any more.
        let (e, from) = float(&mut app);
        app.world_mut().entity_mut(e).remove::<Floats>();
        ticks(&mut app, 20);
        assert!(place(&app, e).y < from.y - 3.0, "{d}");
    });
}

#[test]
fn a_weak_force_goes_on_speeding_a_body_up() {
    both(|mut app, d| {
        app.world_mut().resource_mut::<PhysicsSettings>().gravity = Vec3::ZERO;
        let force = Force {
            push: v(0.002, 0.0, 0.0),
            turn: v(0.0, 0.0, 0.0004),
        };
        let body = Body {
            mass: 1.0,
            turn_drag: 0.0,
            ..Body::default()
        };
        let thing = (body, Collider::sphere(0.5), force, Transform::IDENTITY);
        let thing = app.world_mut().spawn(thing).id();
        ticks(&mut app, 200);
        let velocity = get::<Velocity>(&app, thing);
        near(velocity.linear.x, 0.02, 0.001, d);
        assert!(velocity.angular.z > 1.0, "{d}: {velocity:?}");
    });
}

#[test]
fn velocity_force_mass_and_locks_steer_a_body() {
    both(|mut app, d| {
        app.world_mut().resource_mut::<PhysicsSettings>().gravity = Vec3::ZERO;
        let mut spawn = |body: Body, y: f32| {
            app.world_mut()
                .spawn((body, Collider::sphere(0.5), at(0.0, y, 0.0)))
                .id()
        };
        let free = Body {
            turn_drag: 0.0,
            ..Body::default()
        };
        let coasting = spawn(free, 0.0);
        let pushed = spawn(Body { mass: 2.0, ..free }, 5.0);
        let locked = spawn(
            Body {
                lock_move: [true, false, false],
                lock_turn: [true; 3],
                ..free
            },
            10.0,
        );
        let world = app.world_mut();
        for e in [coasting, locked] {
            *world.get_mut::<Velocity>(e).unwrap() = Velocity {
                linear: v(2.0, 1.0, 0.0),
                angular: v(0.0, 0.0, 90.0),
            };
        }
        world.entity_mut(pushed).insert(Force {
            push: v(4.0, 0.0, 0.0),
            turn: Vec3::ZERO,
        });
        ticks(&mut app, 20);
        assert!(
            place(&app, coasting).abs_diff_eq(v(2.0, 1.0, 0.0), 0.01),
            "{d}: {}",
            place(&app, coasting)
        );
        let turned = get::<Transform>(&app, coasting).rotation * Vec3::X;
        assert!(turned.abs_diff_eq(Vec3::Y, 0.01), "{d}: {turned}");
        // 4 N on 2 kg for a second.
        near(get::<Velocity>(&app, pushed).linear.x, 2.0, 0.02, d);
        assert!(
            place(&app, locked).abs_diff_eq(v(0.0, 11.0, 0.0), 0.01),
            "{d}: {}",
            place(&app, locked)
        );
        assert_eq!(get::<Transform>(&app, locked).rotation, Quat::IDENTITY);
        // Without the force it keeps its speed.
        app.world_mut().entity_mut(pushed).remove::<Force>();
        ticks(&mut app, 10);
        near(get::<Velocity>(&app, pushed).linear.x, 2.0, 0.02, d);
    });
}

#[test]
fn bouncing_layers_and_fast_bodies() {
    both(|mut app, d| {
        floor(&mut app);
        let ball = |bounce: f32| Collider {
            bounce,
            ..Collider::sphere(0.5)
        };
        let bouncy = app
            .world_mut()
            .spawn((Body::default(), ball(1.0), at(0.0, 3.0, 0.0)))
            .id();
        let ghost = app
            .world_mut()
            .spawn((
                Body::default(),
                ball(0.0).ignoring("").in_layer("ghost"),
                at(4.0, 3.0, 0.0),
            ))
            .id();
        app.world_mut()
            .spawn((Collider::cuboid(0.05, 4.0, 4.0), at(-10.0, 2.0, 0.0)));
        let bullet = app
            .world_mut()
            .spawn((
                Body {
                    fast: true,
                    gravity: 0.0,
                    ..Body::default()
                },
                Velocity {
                    linear: v(-900.0, 0.0, 0.0),
                    ..Velocity::default()
                },
                Collider::sphere(0.05),
                at(-5.0, 2.0, 0.0),
            ))
            .id();
        let mut top: f32 = 0.0;
        let mut landed = false;
        for _ in 0..40 {
            ticks(&mut app, 1);
            landed |= get::<Velocity>(&app, bouncy).linear.y > 0.0;
            if landed {
                top = top.max(place(&app, bouncy).y);
            }
        }
        assert!(top > 2.0, "{d}: bounced to {top}");
        assert!(place(&app, ghost).y < -5.0, "{d}");
        assert!(
            place(&app, bullet).x > -10.0,
            "{d}: {}",
            place(&app, bullet)
        );
    });
}

#[derive(Resource, Default)]
struct Seen(Vec<Touch>);

fn note(mut touches: MessageReader<Touch>, mut seen: ResMut<Seen>) {
    seen.0.extend(touches.read().copied());
}

#[test]
fn triggers_and_touches() {
    both(|mut app, d| {
        app.init_resource::<Seen>().add_systems(FixedTick, note);
        let ground = floor(&mut app);
        let coin = app
            .world_mut()
            .spawn((Collider::sphere(0.5).as_trigger(), at(0.0, 2.0, 0.0)))
            .id();
        let ball = app
            .world_mut()
            .spawn((Body::default(), Collider::sphere(0.25), at(0.0, 4.0, 0.0)))
            .id();
        let mut inside = 0;
        for _ in 0..40 {
            ticks(&mut app, 1);
            if get::<Touching>(&app, coin).contains(&ball) {
                assert!(get::<Touching>(&app, ball).contains(&coin));
                inside += 1;
            }
        }
        assert!(inside > 1, "{d}: {inside}");
        // It fell through and lies on the floor.
        near(place(&app, ball).y, 0.25, 0.01, d);
        assert_eq!(get::<Touching>(&app, ball).0, vec![ground], "{d}");
        ticks(&mut app, 1);
        let seen = std::mem::take(&mut app.world_mut().resource_mut::<Seen>().0);
        let about = |e: Entity| {
            seen.iter()
                .filter(|t| t.other(ball) == Some(e))
                .map(|t| (t.started, t.trigger))
                .collect::<Vec<_>>()
        };
        assert_eq!(about(coin), [(true, true), (false, true)], "{d}");
        assert_eq!(about(ground), [(true, false)], "{d}");
        // Despawning ends the touching.
        app.world_mut().despawn(ball);
        ticks(&mut app, 2);
        assert!(get::<Touching>(&app, ground).is_empty(), "{d}");
        let seen = &app.world().resource::<Seen>().0;
        assert_eq!(seen.len(), 1, "{d}: {seen:?}");
        assert!(!seen[0].started && seen[0].other(ball) == Some(ground));
    });
}

#[test]
fn the_game_can_move_scale_and_change_things() {
    both(|mut app, d| {
        let ground = floor(&mut app);
        let e = app
            .world_mut()
            .spawn((
                Body::default(),
                Collider::cuboid(1.0, 1.0, 1.0),
                at(0.0, 0.5, 0.0),
            ))
            .id();
        ticks(&mut app, 60);
        // Long asleep, then moved up: it falls again.
        app.world_mut().get_mut::<Transform>(e).unwrap().translation = v(3.0, 4.0, 0.0);
        ticks(&mut app, 1);
        assert!(place(&app, e).y > 3.9 && place(&app, e).x == 3.0, "{d}");
        ticks(&mut app, 40);
        near(place(&app, e).y, 0.5, 0.01, d);
        // Twice as big: it rests higher.
        app.world_mut().get_mut::<Transform>(e).unwrap().scale = Vec3::splat(2.0);
        app.world_mut()
            .get_mut::<Transform>(e)
            .unwrap()
            .translation
            .y = 1.5;
        ticks(&mut app, 60);
        near(place(&app, e).y, 1.0, 0.02, d);
        // Without its floor it falls.
        app.world_mut().despawn(ground);
        ticks(&mut app, 20);
        assert!(place(&app, e).y < -3.0, "{d}: {}", place(&app, e));
        // A static body stays put.
        app.world_mut().get_mut::<Body>(e).unwrap().kind = BodyKind::Static;
        let y = place(&app, e).y;
        ticks(&mut app, 10);
        assert_eq!(place(&app, e).y, y, "{d}");
        // Without a collider nothing is there.
        app.world_mut().entity_mut(e).remove::<Collider>();
        ticks(&mut app, 1);
        let physics = app.world().resource::<Physics>();
        assert_eq!(physics.cast_ray(v(3.0, 50.0, 0.0), -Vec3::Y, 100.0), None);
    });
}

#[test]
fn children_are_part_of_their_body() {
    both(|mut app, d| {
        floor(&mut app);
        let parent = app.world_mut().spawn(at(10.0, 2.0, 0.0)).id();
        // A body below something that is no body, with a long second part.
        let body = app
            .world_mut()
            .spawn((
                Body::upright(),
                Collider::cuboid(1.0, 1.0, 1.0),
                at(0.0, 1.0, 0.0),
                ChildOf(parent),
            ))
            .id();
        let leg = app
            .world_mut()
            .spawn((
                Collider::cuboid(0.2, 2.0, 0.2),
                at(0.0, -1.0, 0.0),
                ChildOf(body),
            ))
            .id();
        ticks(&mut app, 60);
        // The leg's foot is 2 below the middle of the body.
        near(place(&app, body).y + 2.0, 2.0, 0.02, d);
        assert_eq!(place(&app, leg), v(0.0, -1.0, 0.0));
        let hit = app
            .world()
            .resource::<Physics>()
            .cast_ray(v(0.0, 0.5, 0.0), Vec3::X, 100.0)
            .unwrap();
        assert_eq!((hit.entity, hit.collider), (body, leg), "{d}");
        near(hit.distance, 9.9, 0.02, d);
        // Off the body it stands alone, and the body drops.
        app.world_mut().entity_mut(leg).remove::<ChildOf>();
        *app.world_mut().get_mut::<Transform>(leg).unwrap() = at(0.0, 1.0, 0.0);
        ticks(&mut app, 60);
        near(place(&app, body).y + 2.0, 0.5, 0.02, d);
        let hit = app
            .world()
            .resource::<Physics>()
            .cast_ray(v(-5.0, 1.5, 0.0), Vec3::X, 100.0)
            .unwrap();
        assert_eq!((hit.entity, hit.collider), (leg, leg), "{d}");
        // Taking the body away leaves its collider.
        app.world_mut().entity_mut(body).remove::<Body>();
        app.world_mut()
            .get_mut::<Transform>(body)
            .unwrap()
            .translation
            .y = 5.0;
        ticks(&mut app, 10);
        assert_eq!(place(&app, body).y, 5.0, "{d}");
        assert_eq!(
            app.world()
                .resource::<Physics>()
                .within(v(10.0, 7.0, 0.0), 0.4),
            [body],
            "{d}"
        );
    });
}

#[test]
fn characters_walk_climb_jump_and_push() {
    both(|mut app, d| {
        floor(&mut app);
        let world = app.world_mut();
        // A step, then a wall, going right; a box to push, going left.
        world.spawn((Collider::cuboid(4.0, 0.25, 4.0), at(5.0, 0.125, 0.0)));
        world.spawn((Collider::cuboid(1.0, 4.0, 4.0), at(6.5, 2.0, 0.0)));
        let crate_ = world
            .spawn((
                Body::default(),
                Collider::cuboid(1.0, 1.0, 1.0),
                at(-4.0, 0.5, 0.0),
            ))
            .id();
        let player = world
            .spawn((
                Character::default(),
                Collider::capsule(0.4, 1.8),
                at(0.0, 1.5, 0.0),
            ))
            .id();
        ticks(&mut app, 20);
        let state: CharacterState = get(&app, player);
        assert!(state.on_ground, "{d}");
        near(place(&app, player).y, 0.9, 0.03, d);
        assert_eq!(get::<Touching>(&app, player).len(), 1, "{d}");

        // Jumping: v² / 2g high.
        app.world_mut().get_mut::<Character>(player).unwrap().jump = 6.0;
        let mut top: f32 = 0.0;
        for _ in 0..40 {
            ticks(&mut app, 1);
            top = top.max(place(&app, player).y);
        }
        near(top - 0.9, 1.83, 0.1, d);
        assert!(get::<CharacterState>(&app, player).on_ground, "{d}");
        assert_eq!(get::<Character>(&app, player).jump, 0.0);

        app.world_mut().get_mut::<Character>(player).unwrap().walk = v(3.0, 0.0, 0.0);
        ticks(&mut app, 10);
        near(place(&app, player).x, 1.5, 0.05, d);
        near(get::<CharacterState>(&app, player).velocity.x, 3.0, 0.05, d);
        ticks(&mut app, 50);
        // Up the step and against the wall.
        near(place(&app, player).x, 5.6, 0.05, d);
        near(place(&app, player).y, 1.15, 0.03, d);
        near(get::<CharacterState>(&app, player).velocity.x, 0.0, 0.05, d);
        assert_eq!(get::<Touching>(&app, player).len(), 2, "{d}");

        app.world_mut().get_mut::<Character>(player).unwrap().walk = v(-3.0, 0.0, 0.0);
        ticks(&mut app, 80);
        assert!(place(&app, crate_).x < -4.5, "{d}: {}", place(&app, crate_));
        assert!(place(&app, player).x > place(&app, crate_).x + 0.8, "{d}");
    });
}

/// Wherever they land on it, and however large it is.
#[test]
fn characters_stand_on_a_very_large_floor() {
    both(|mut app, d| {
        for (i, size) in [600.0, 1000.0, 4000.0].into_iter().enumerate() {
            let y = i as f32 * 100.0;
            let floor = Collider::cuboid(size, 1.0, size);
            app.world_mut().spawn((floor, at(0.0, y - 0.5, 0.0)));
            let players: Vec<Entity> = (0..150)
                .map(|i| {
                    let from = (i as f32 / 150.0 - 0.5) * 0.9 * size;
                    let place = at(from, y + 1.2 + (i % 60) as f32 * 0.07, from * -0.53);
                    let player = (Character::default(), Collider::capsule(0.35, 1.8), place);
                    app.world_mut().spawn(player).id()
                })
                .collect();
            ticks(&mut app, 40);
            for player in players {
                near(place(&app, player).y, y + 0.9, 0.03, d);
            }
        }
    });
}

#[test]
fn characters_climb_slopes_that_are_not_too_steep() {
    for (degrees, climbs) in [(30.0_f32, true), (60.0, false)] {
        both(|mut app, d| {
            floor(&mut app);
            app.world_mut().spawn((
                Collider::cuboid(10.0, 1.0, 10.0),
                at(5.0, 0.0, 0.0).with_rotation(Quat::from_rotation_z(degrees.to_radians())),
            ));
            let player = app
                .world_mut()
                .spawn((
                    Character {
                        walk: v(3.0, 0.0, 0.0),
                        ..Character::default()
                    },
                    Collider::capsule(0.4, 1.8),
                    at(-2.0, 1.0, 0.0),
                ))
                .id();
            ticks(&mut app, 60);
            let y = place(&app, player).y;
            assert_eq!(y > 2.0, climbs, "{d}: {degrees} degrees, {y}");
        });
    }
}

#[test]
fn lifts_carry_and_push() {
    both(|mut app, d| {
        app.world_mut()
            .resource_mut::<PhysicsSettings>()
            .steps_per_second = 60.0;
        // One moved by its velocity, one by the game.
        let ferry = app
            .world_mut()
            .spawn((
                Body::kinematic(),
                Velocity {
                    linear: v(1.0, 0.5, 0.0),
                    ..Velocity::default()
                },
                Collider::cuboid(4.0, 0.5, 4.0),
                at(0.0, 0.0, 0.0),
            ))
            .id();
        let lift = app
            .world_mut()
            .spawn((
                Body::kinematic(),
                Collider::cuboid(4.0, 0.5, 4.0),
                at(20.0, 0.0, 0.0),
            ))
            .id();
        app.add_systems(FixedTick, move |mut q: Query<&mut Transform>| {
            q.get_mut(lift).unwrap().translation.y += 0.05;
        });
        let mut ride = |x: f32| {
            app.world_mut()
                .spawn((
                    Character::default(),
                    Collider::capsule(0.4, 1.8),
                    at(x, 1.17, 0.0),
                ))
                .id()
        };
        let (sailor, rider) = (ride(0.0), ride(20.0));
        let parcel = app
            .world_mut()
            .spawn((
                Body::default(),
                Collider::cuboid(0.5, 0.5, 0.5),
                at(21.5, 0.5, 0.0),
            ))
            .id();
        ticks(&mut app, 60);
        assert!(
            place(&app, ferry).abs_diff_eq(v(3.0, 1.5, 0.0), 0.01),
            "{d}"
        );
        near(place(&app, sailor).x, 3.0, 0.1, d);
        near(place(&app, sailor).y, 1.5 + 1.15, 0.05, d);
        assert!(get::<CharacterState>(&app, sailor).on_ground, "{d}");
        near(place(&app, lift).y, 3.0, 0.001, d);
        near(place(&app, rider).y, 4.15, 0.05, d);
        near(place(&app, parcel).y, 3.5, 0.05, d);
        near(
            get::<CharacterState>(&app, rider).velocity.length(),
            0.0,
            0.3,
            d,
        );
    });
}

#[test]
fn a_tie_holds_any_two_bodies_while_both_are_there() {
    both(|mut app, d| {
        let floating = |x: f32, y: f32| {
            let body = Body {
                gravity: 0.0,
                ..Body::default()
            };
            (body, Collider::cuboid(1.0, 1.0, 1.0), at(x, y, 0.0))
        };
        let pushed = |x: f32| Velocity {
            linear: v(x, 0.0, 0.0),
            angular: Vec3::ZERO,
        };
        let world = app.world_mut();
        let a = world.spawn(floating(0.0, 0.0)).id();
        let b = world.spawn((floating(3.0, 0.0), pushed(4.0))).id();
        world.entity_mut(b).insert(Tie::new(a));
        let gap = |app: &App, a, b| place(app, b) - place(app, a);
        app.run_ticks(40);
        near(gap(&app, a, b).distance(v(3.0, 0.0, 0.0)), 0.0, 0.05, d);
        assert!(place(&app, a).x > 1.5, "{}", place(&app, a));
        // Neither became the other's child, and nothing falls with gravity.
        assert!(app.world().get::<ChildOf>(b).is_none());

        // What it is tied to goes: it is free, and not held where it is.
        let before = place(&app, b).x;
        app.world_mut().entity_mut(a).despawn();
        app.run_ticks(20);
        assert!(place(&app, b).x > before + 1.0, "it flies on");

        // To one that gets its body later, from where they are then.
        let world = app.world_mut();
        let c = world.spawn(at(0.0, 5.0, 0.0)).id();
        world.entity_mut(b).insert((Tie::new(c), pushed(1.0)));
        app.run_ticks(10);
        let here = gap(&app, c, b);
        app.world_mut().entity_mut(c).insert(floating(0.0, 5.0));
        app.run_ticks(40);
        near(gap(&app, c, b).length(), here.length(), 0.1, d);
        assert!(place(&app, c).x > 0.3, "{}", place(&app, c));

        // To a wall that has no body of its own.
        let wall = (Collider::cuboid(1.0, 1.0, 1.0), at(-20.0, 0.0, 0.0));
        let world = app.world_mut();
        let wall = world.spawn(wall).id();
        let hung = (floating(-20.0, -3.0), pushed(5.0), Tie::new(wall));
        let hung = world.spawn(hung).id();
        app.run_ticks(20);
        near(
            place(&app, hung).distance(v(-20.0, -3.0, 0.0)),
            0.0,
            0.05,
            d,
        );
    });
}

/// A truck with two hooks, each with a trailer on a rope, and a joint to
/// what is above it besides.
#[test]
fn ties_on_children_tie_their_body_to_several() {
    both(|mut app, _| {
        let light = |x: f32, y: f32| {
            let body = Body {
                gravity: 0.0,
                ..Body::default()
            };
            (body, Collider::cuboid(1.0, 1.0, 1.0), at(x, y, 0.0))
        };
        let world = app.world_mut();
        let post = world.spawn((Collider::cuboid(0.2, 0.2, 0.2), at(0.0, 9.0, 0.0)));
        let post = post.id();
        // It slides along x only.
        let slides = Joint {
            joint: JointKind::Slider {
                axis: [1.0, 0.0, 0.0],
                limits: [0.0; 2],
            },
            ..Joint::default()
        };
        let truck = world.spawn((light(0.0, -9.0), slides, ChildOf(post))).id();
        let trailers = [2.0, -2.0].map(|y| world.spawn(light(-3.0, y)).id());
        let hooks = [(0.5, trailers[0]), (-0.5, trailers[1])].map(|(y, to)| {
            let rope = Joint {
                joint: JointKind::Rope { length: 3.0 },
                parent_anchor: [0.5, 0.0, 0.0],
                ..Joint::default()
            };
            let hook = (at(-0.5, y, 0.0), Tie::with(to, rope), ChildOf(truck));
            world.spawn(hook).id()
        });
        app.run_ticks(5);
        app.world_mut().get_mut::<Velocity>(truck).unwrap().linear = v(6.0, 0.0, 0.0);
        app.run_ticks(60);
        let truck_at = place(&app, truck);
        assert!(truck_at.x > 4.0 && truck_at.y == -9.0, "{truck_at}");
        for (trailer, hook) in trailers.into_iter().zip(hooks) {
            assert!(place(&app, trailer).x > -2.0, "it is pulled along");
            let hook = app.world().get::<GlobalTransform>(hook).unwrap();
            let trailer = app.world().get::<GlobalTransform>(trailer).unwrap();
            let end = trailer.0.transform_point3(v(0.5, 0.0, 0.0));
            let length = end.distance(hook.translation());
            assert!(length < 3.1, "{length}");
        }
        // Without one hook, the other still holds.
        app.world_mut().entity_mut(hooks[0]).despawn();
        app.run_ticks(2);
        let count = |app: &App| {
            let physics = app.world().resource::<Physics>();
            match physics.dimensions() {
                Dimensions::Two => physics.dim2().unwrap().raw().impulse_joints.len(),
                Dimensions::Three => physics.dim3().unwrap().raw().impulse_joints.len(),
            }
        };
        assert_eq!(count(&app), 2, "a slider and a rope");
        // Changing the joint keeps it one; another end replaces it.
        let mut tie = app.world_mut().get_mut::<Tie>(hooks[1]).unwrap();
        tie.to = trailers[0];
        tie.joint.collide = true;
        app.run_ticks(2);
        assert_eq!(count(&app), 2);
        app.world_mut().get_mut::<Tie>(hooks[1]).unwrap().to = truck;
        app.run_ticks(2);
        assert_eq!(count(&app), 1, "nothing is tied to itself");
    });
}

#[test]
fn joints_hold_swing_turn_and_slide() {
    both(|mut app, d| {
        let world = app.world_mut();
        // A door hung on a wall by its left edge, pushed: it stops at 60°.
        let wall = world
            .spawn((Collider::cuboid(0.2, 0.2, 0.2), at(5.0, 5.0, 0.0)))
            .id();
        let axis = [0.0, 0.0, 1.0];
        let door = world
            .spawn((
                Body {
                    gravity: 0.0,
                    ..Body::default()
                },
                Collider::cuboid(1.0, 0.1, 0.1),
                at(0.5, 0.0, 0.0),
                Velocity {
                    linear: Vec3::ZERO,
                    angular: v(0.0, 0.0, 200.0),
                },
                Joint {
                    joint: JointKind::Hinge {
                        axis,
                        limits: [-10.0, 60.0],
                    },
                    anchor: [-0.5, 0.0, 0.0],
                    ..Joint::default()
                },
                ChildOf(wall),
            ))
            .id();
        // A wheel with a motor, tied to the spot it is at.
        let wheel = world
            .spawn((
                Body::default(),
                Collider::sphere(0.5),
                at(-5.0, 0.0, 0.0),
                Joint {
                    joint: JointKind::Hinge {
                        axis,
                        limits: [0.0; 2],
                    },
                    motor_speed: 180.0,
                    motor_force: 100.0,
                    ..Joint::default()
                },
            ))
            .id();
        // A weight on a rope, and one on a slider that ends below.
        let weight = world
            .spawn((
                Body::default(),
                Collider::sphere(0.2),
                at(0.0, 0.0, 0.0),
                Joint {
                    joint: JointKind::Rope { length: 2.0 },
                    ..Joint::default()
                },
            ))
            .id();
        let slider = world
            .spawn((
                Body::default(),
                Collider::sphere(0.2),
                at(10.0, 0.0, 0.0),
                Joint {
                    joint: JointKind::Slider {
                        axis: [0.0, 1.0, 0.0],
                        limits: [-1.0, 1.0],
                    },
                    ..Joint::default()
                },
            ))
            .id();
        let mut widest: f32 = 0.0;
        for _ in 0..40 {
            ticks(&mut app, 1);
            let t: Transform = get(&app, door);
            let arm = t.rotation * Vec3::X;
            widest = widest.max(arm.y.atan2(arm.x).to_degrees());
            // Its edge stays on the wall.
            near((t.translation - arm * 0.5).length(), 0.0, 0.01, d);
        }
        near(widest, 60.0, 0.5, d);
        near(get::<Velocity>(&app, wheel).angular.z, 180.0, 5.0, d);
        near(place(&app, wheel).y, 0.0, 0.01, d);
        near(place(&app, weight).y, -2.0, 0.05, d);
        near(place(&app, slider).y, -1.0, 0.05, d);
        // The motor changes speed without losing its place.
        app.world_mut().get_mut::<Joint>(wheel).unwrap().motor_speed = -90.0;
        ticks(&mut app, 20);
        near(get::<Velocity>(&app, wheel).angular.z, -90.0, 5.0, d);
        near(place(&app, wheel).x, -5.0, 0.01, d);
        // Untied, it falls.
        app.world_mut().entity_mut(wheel).remove::<Joint>();
        ticks(&mut app, 20);
        assert!(place(&app, wheel).y < -3.0, "{d}");
    });
}

#[test]
fn chains_hang_together() {
    both(|mut app, d| {
        // Each link is a child of the one above it; the first hangs from a
        // moving hook.
        let hook = app
            .world_mut()
            .spawn((Body::kinematic(), Collider::sphere(0.1), at(0.0, 10.0, 0.0)))
            .id();
        app.add_systems(FixedTick, move |mut q: Query<&mut Transform>| {
            q.get_mut(hook).unwrap().translation.x += 0.1;
        });
        let mut links = vec![hook];
        for _ in 0..6 {
            let link = app
                .world_mut()
                .spawn((
                    Body {
                        drag: 0.5,
                        ..Body::default()
                    },
                    Collider::capsule(0.1, 0.8),
                    at(0.0, -1.0, 0.0),
                    Joint {
                        joint: JointKind::BALL,
                        anchor: [0.0, 0.5, 0.0],
                        ..Joint::default()
                    },
                    ChildOf(*links.last().unwrap()),
                ))
                .id();
            links.push(link);
        }
        ticks(&mut app, 100);
        quasar_components::propagate_transforms(app.world_mut());
        let global = |e: Entity| {
            app.world()
                .get::<quasar_components::GlobalTransform>(e)
                .unwrap()
                .0
        };
        near(global(hook).translation.x, 10.0, 0.01, d);
        for pair in links.windows(2) {
            let top = global(pair[1]).transform_point3(v(0.0, 0.5, 0.0));
            let below = if pair[0] == hook { 0.0 } else { -0.5 };
            let tied = global(pair[0]).transform_point3(v(0.0, below, 0.0));
            // The first is tied half a unit under the hook's centre.
            let room = if pair[0] == hook { 0.52 } else { 0.03 };
            assert!(top.distance(tied) < room, "{d}: {top} {tied}");
        }
        let last = global(links[6]).translation;
        assert!(last.x < 10.0 && last.x > 4.0 && last.y < 6.0, "{d}: {last}");
    });
}

/// `cargo test --release -p quasar-physics --features components,dim3 --test
/// ecs -- --ignored --nocapture` prints what big scenes cost.
#[test]
#[ignore = "prints timings"]
fn cost() {
    both(|mut app, d| {
        floor(&mut app);
        for i in 0..20_000 {
            let (x, z) = ((i % 200) as f32 * 3.0, (i / 200) as f32 * 3.0);
            app.world_mut()
                .spawn((Collider::cuboid(1.0, 1.0, 1.0), at(x + 60.0, z, z)));
        }
        for i in 0..1000 {
            let (x, y) = ((i % 25) as f32 * 1.5 - 20.0, (i / 25) as f32 * 1.2);
            app.world_mut().spawn((
                Body::default(),
                Collider::cuboid(1.0, 1.0, 1.0),
                at(x, y + 1.0, 0.0),
            ));
        }
        for part in ["first", "falling", "piled", "asleep"] {
            let n = if part == "first" { 1 } else { 100 };
            let start = std::time::Instant::now();
            ticks(&mut app, n);
            let ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            println!("{d} {part}: {ms:.2} ms a tick");
        }
    });
}

#[test]
fn colliders_take_the_shape_that_is_drawn() {
    let dir = std::env::temp_dir().join(format!("quasar-physics-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = app(PhysicsPlugin::three_d());
    app.insert_resource(AssetRoot::folder(dir.clone()));
    let mut spawn = |x: f32, shape: Shape, scale: f32| {
        app.world_mut()
            .spawn((
                Mesh {
                    shape,
                    ..Mesh::default()
                },
                Collider::default(),
                at(x, 0.0, 0.0).with_scale(Vec3::splat(scale)),
            ))
            .id()
    };
    spawn(0.0, Shape::Cube, 2.0);
    spawn(10.0, Shape::Sphere, 3.0);
    spawn(20.0, Shape::Plane, 4.0);
    let model = spawn(30.0, Shape::Model("wedge.gltf".into()), 1.0);
    app.world_mut()
        .spawn((Sprite::default(), Collider::default(), at(40.0, 0.0, 0.0)));
    ticks(&mut app, 1);
    let top = |app: &App, x: f32| {
        app.world()
            .resource::<Physics>()
            .cast_ray(v(x, 50.0, 0.0), -Vec3::Y, 100.0)
            .map(|h| (h.point.y * 1000.0).round() / 1000.0)
    };
    assert_eq!(top(&app, 0.9), Some(1.0));
    assert_eq!(top(&app, 10.0), Some(1.5));
    assert_eq!(top(&app, 21.9), Some(0.0));
    assert_eq!(top(&app, 40.0), Some(0.5));
    assert_eq!(top(&app, 30.0), None);
    let problems = app.world().resource::<Physics>().problems();
    assert!(
        problems.len() == 1 && problems[0].contains("wedge.gltf"),
        "{problems:?}"
    );
    // The file arrives: a slope from (0, 0) up to (1, 1), 2 deep.
    let mut bytes = Vec::new();
    for p in [[0.0_f32, 0.0, -1.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0]] {
        p.iter().for_each(|x| bytes.extend(x.to_le_bytes()));
    }
    std::fs::write(dir.join("wedge.bin"), &bytes).unwrap();
    std::fs::write(
        dir.join("wedge.gltf"),
        r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,-1],"max":[1,1,1]}],
        "bufferViews":[{"buffer":0,"byteLength":36}],"buffers":[{"uri":"wedge.bin","byteLength":36}]}"#,
    )
    .unwrap();
    // Files are looked at once a second.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    ticks(&mut app, 1);
    assert!(app.world().resource::<Physics>().problems().is_empty());
    assert_eq!(top(&app, 30.5), Some(0.5));
    // Bigger: the slope is where it is drawn.
    app.world_mut().get_mut::<Transform>(model).unwrap().scale = Vec3::splat(2.0);
    ticks(&mut app, 1);
    assert_eq!(top(&app, 31.5), Some(1.5));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn games_repeat_exactly() {
    both(|_, d| {
        let run = || {
            let mut app = app(if d == "2D" {
                PhysicsPlugin::two_d()
            } else {
                PhysicsPlugin::three_d()
            });
            floor(&mut app);
            let bodies: Vec<Entity> = (0..60)
                .map(|i| {
                    let i = i as f32;
                    app.world_mut()
                        .spawn((
                            Body::default(),
                            Collider::cuboid(0.8, 0.5, 0.8),
                            at((i * 0.37).sin(), 1.0 + i * 0.6, (i * 0.71).cos()),
                        ))
                        .id()
                })
                .collect();
            ticks(&mut app, 80);
            bodies
                .into_iter()
                .map(|e| get::<Transform>(&app, e))
                .collect::<Vec<_>>()
        };
        assert_eq!(run(), run(), "{d}");
    });
}

#[test]
fn scenes_can_leave_out_what_is_usual() {
    let mut app = app(PhysicsPlugin::two_d());
    let world = app.world_mut();
    let registry = world.resource::<quasar_reflect::TypeRegistry>().clone();
    for name in [
        "Body",
        "Velocity",
        "Force",
        "Collider",
        "Character",
        "Joint",
    ] {
        assert!(
            registry.get(name).unwrap().default_value().is_some(),
            "{name}"
        );
    }
    let e = world.spawn_empty().id();
    for (name, value) in [
        ("Body", r#"{"kind": "kinematic"}"#),
        (
            "Collider",
            r#"{"shape": {"kind": "capsule", "height": 3}, "layer": "enemy"}"#,
        ),
        (
            "Joint",
            r#"{"joint": {"kind": "hinge", "limits": [0, 90]}}"#,
        ),
    ] {
        quasar_reflect::reflect_set(world, e, name, serde_json::from_str(value).unwrap()).unwrap();
    }
    assert_eq!(world.get::<Body>(e).unwrap().kind, BodyKind::Kinematic);
    assert_eq!(
        world.get::<Collider>(e).unwrap(),
        &Collider::capsule(0.5, 3.0).in_layer("enemy")
    );
    assert!(world.get::<Touching>(e).is_some() && world.get::<Velocity>(e).is_some());
}

/// Rounding grows far from the origin, but not to what a game can see.
#[test]
fn small_moves_count_far_from_the_origin() {
    both(|mut app, d| {
        app.world_mut().resource_mut::<PhysicsSettings>().gravity = Vec3::ZERO;
        let far = 1000.0;
        let body = (Body::default(), Collider::cuboid(1.0, 1.0, 1.0));
        let body = app.world_mut().spawn((body, at(far, 5.0, 0.0))).id();
        let wall = (Collider::cuboid(1.0, 1.0, 1.0), at(far, 0.0, 0.0));
        let wall = app.world_mut().spawn(wall).id();
        ticks(&mut app, 2);
        for _ in 0..10 {
            for e in [body, wall] {
                let mut place = app.world_mut().get_mut::<Transform>(e).unwrap();
                place.translation.x += 0.04;
            }
            ticks(&mut app, 1);
        }
        near(place(&app, body).x, far + 0.4, 0.01, d);
        let physics = app.world().resource::<Physics>();
        let hit = physics.cast_ray(v(far - 10.0, 0.0, 0.0), Vec3::X, 20.0);
        near(hit.unwrap().point.x, far - 0.1, 0.01, d);
    });
}

#[test]
fn a_fall_is_the_same_at_every_speed() {
    both(|_, d| {
        let fall = |speed: f64| {
            let mut app = app(if d == "2D" {
                PhysicsPlugin::two_d()
            } else {
                PhysicsPlugin::three_d()
            });
            floor(&mut app);
            app.world_mut().resource_mut::<Clock>().set_speed(speed);
            let at = Transform::from_xyz(0.0, 4.0, 0.0);
            let thing = (Body::default(), Collider::default(), at);
            let thing = app.world_mut().spawn(thing).id();
            let mut places = Vec::new();
            while places.len() < 20 {
                let before = app.world().resource::<Clock>().tick();
                app.frame(Duration::from_millis(10));
                if app.world().resource::<Clock>().tick() > before {
                    places.push(*app.world().get::<Transform>(thing).unwrap());
                }
            }
            (places, app.world().resource::<FrameTime>().elapsed)
        };
        let (places, time) = fall(1.0);
        assert!(places[19].translation.y < 3.0, "{d}");
        assert_eq!(fall(0.5), (places.clone(), time * 2), "{d}");
        assert_eq!(fall(2.0).0, places, "{d}");
    });
}

#[test]
fn ball_joints_stay_in_their_cone_and_can_start_bent() {
    both(|mut app, d| {
        let world = app.world_mut();
        // Two rods that stand on posts, and fall over as far as they may. The
        // second one starts bent by 20 degrees.
        let mut rod = |x: f32, rest: f32| {
            let post = world
                .spawn((Collider::cuboid(0.1, 0.1, 0.1), at(x, 5.0, 0.0)))
                .id();
            let start = Quat::from_rotation_z(0.05 + rest.to_radians());
            let joint = Joint {
                joint: JointKind::Ball {
                    axis: [0.0, 1.0, 0.0],
                    swing: Some(50.0),
                    twist: Some(10.0),
                },
                anchor: [0.0, -0.5, 0.0],
                rest: Some(Quat::IDENTITY),
                ..Joint::default()
            };
            let place = Transform {
                translation: start * v(0.0, 0.5, 0.0),
                rotation: start,
                ..Transform::IDENTITY
            };
            let spin = Velocity {
                angular: v(0.0, if d == "3D" { 200.0 } else { 0.0 }, 0.0),
                ..Velocity::default()
            };
            let shape = Collider::cuboid(0.1, 1.0, 0.2);
            world
                .spawn((Body::default(), shape, joint, place, spin, ChildOf(post)))
                .id()
        };
        let rods = [rod(0.0, 0.0), rod(5.0, 20.0)];
        ticks(&mut app, 100);
        for rod in rods {
            let t: Transform = get(&app, rod);
            let up = t.rotation * Vec3::Y;
            near(up.angle_between(Vec3::Y).to_degrees(), 50.0, 1.5, d);
            // The joint is still where it was.
            near((t.translation - up * 0.5).length(), 0.0, 0.01, d);
            let swing = Quat::from_rotation_arc(Vec3::Y, up);
            let twist = (swing.inverse() * t.rotation).to_scaled_axis().y;
            assert!(twist.to_degrees().abs() < 12.0, "{twist}");
        }
    });
}

/// Code-owned liquid state is supported by InLiquid, independently of a tile or water plugin.
fn neutral_float(app: &mut App) -> Entity {
    use quasar_components::{Floats, InLiquid};
    app.world_mut()
        .spawn((
            Body {
                mass: 2.0,
                ..Body::default()
            },
            Collider::sphere(0.5),
            Floats::new(1.0),
            InLiquid {
                liquid: "water".into(),
                depth: 1.0,
                density: 1.0,
                drag: 2.0,
                ..InLiquid::default()
            },
            at(0.0, 5.0, 0.0),
        ))
        .id()
}

#[test]
fn liquid_depth_change_wakes_a_sleeping_float() {
    both(|mut app, d| {
        let e = neutral_float(&mut app);
        ticks(&mut app, 100);
        assert!(sleeps(&app, e), "{d}: neutral float must first sleep");
        let before = place(&app, e).y;
        assert!((4.5..=5.1).contains(&before), "{d}: {before}");
        app.world_mut()
            .get_mut::<quasar_components::InLiquid>(e)
            .unwrap()
            .depth = 0.5;
        ticks(&mut app, 20);
        assert!(
            place(&app, e).y < before - 1.0,
            "{d}: {:?} from {before}",
            place(&app, e)
        );
    });
}

#[test]
fn changing_only_torque_wakes_a_steady_hovering_body() {
    both(|mut app, d| {
        let weight = -app.world().resource::<PhysicsSettings>().gravity * 2.0;
        let mut spawn = |x| {
            app.world_mut()
                .spawn((
                    Body {
                        mass: 2.0,
                        turn_drag: 0.0,
                        ..Body::default()
                    },
                    Collider::sphere(0.5),
                    Force {
                        push: weight,
                        turn: Vec3::ZERO,
                    },
                    at(x, 5.0, 0.0),
                ))
                .id()
        };
        let (changed, unchanged) = (spawn(0.0), spawn(5.0));
        ticks(&mut app, 100);
        assert!(sleeps(&app, changed) && sleeps(&app, unchanged), "{d}");
        app.world_mut().get_mut::<Force>(changed).unwrap().turn.z = 1.0;
        ticks(&mut app, 10);
        assert!(!sleeps(&app, changed), "{d}");
        assert!(get::<Velocity>(&app, changed).angular.z > 1.0, "{d}");
        assert!(sleeps(&app, unchanged), "{d}");
        near(place(&app, changed).y, 5.0, 0.01, d);
    });
}
