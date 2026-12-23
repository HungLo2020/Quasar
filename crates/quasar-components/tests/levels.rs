use quasar_components::level::{Rests, move_to_level, running_levels};
use quasar_components::*;
use quasar_ecs::query::Allow;
use quasar_runtime::prelude::*;
use std::time::Duration;

fn game() -> App {
    let mut app = App::new();
    app.add_plugins(ComponentsPlugin);
    app
}

fn level_of(app: &App, entity: Entity) -> InLevel {
    *app.world().get::<InLevel>(entity).unwrap()
}

#[test]
fn children_are_in_the_level_of_their_parents() {
    let mut app = game();
    let world = app.world_mut();
    let one = world.spawn(Level::new("one")).id();
    let two = world.spawn(Level::new("two")).id();
    let horse = world.spawn((Transform::IDENTITY, ChildOf(one))).id();
    // Built first, then put on the horse.
    let rider = world.spawn(Transform::IDENTITY).id();
    let hat = world.spawn((Transform::IDENTITY, ChildOf(rider))).id();
    assert_eq!(level_of(&app, hat), InLevel::MAIN);
    let world = app.world_mut();
    world.entity_mut(rider).insert(ChildOf(horse));
    for e in [horse, rider, hat] {
        assert_eq!(level_of(&app, e), InLevel::new(one));
    }
    move_to_level(
        app.world_mut(),
        horse,
        InLevel::new(two),
        Transform::from_xyz(1.0, 2.0, 3.0),
    );
    for e in [horse, rider, hat] {
        assert_eq!(level_of(&app, e), InLevel::new(two));
    }
    app.world_mut().entity_mut(rider).remove::<ChildOf>();
    assert_eq!(level_of(&app, hat), InLevel::MAIN);
    assert_eq!(level_of(&app, horse), InLevel::new(two));
    // A level that is gone takes along what is in it.
    app.world_mut().entity_mut(two).despawn();
    assert!(app.world().get_entity(horse).is_err());
    move_to_level(
        app.world_mut(),
        rider,
        InLevel::new(two),
        Transform::IDENTITY,
    );
    assert_eq!(level_of(&app, rider), InLevel::MAIN);
}

#[test]
fn a_level_can_be_inside_another() {
    let mut app = game();
    let world = app.world_mut();
    let planet = world.spawn(Level::new("planet")).id();
    let ship = world.spawn(ChildOf(planet)).id();
    let inside = world.spawn((Level::new("inside"), ChildOf(ship))).id();
    let chair = world.spawn((Transform::IDENTITY, ChildOf(inside))).id();
    assert_eq!(level_of(&app, chair), InLevel::new(inside));
    move_to_level(app.world_mut(), ship, InLevel::MAIN, Transform::IDENTITY);
    assert_eq!(level_of(&app, ship), InLevel::MAIN);
    assert_eq!(level_of(&app, chair), InLevel::new(inside));
    app.world_mut().entity_mut(inside).remove::<Level>();
    assert_eq!(level_of(&app, chair), InLevel::MAIN);
    app.world_mut().entity_mut(ship).insert(Level::new("ship"));
    assert_eq!(level_of(&app, chair), InLevel::new(ship));
}

#[test]
fn systems_find_levels_and_put_things_in_them() {
    #[derive(Component)]
    struct Gun;
    #[derive(Component)]
    struct Bullet;
    let mut app = game();
    app.add_systems(
        FixedTick,
        |guns: Query<Entity, With<Gun>>, levels: Levels, mut commands: Commands| {
            let names: Vec<_> = levels.iter().map(|(_, l)| l.name.clone()).collect();
            assert_eq!(names, ["sky", "cave", "cellar"]);
            assert_eq!(levels.find("attic"), None);
            for gun in &guns {
                commands
                    .spawn((Bullet, Transform::IDENTITY))
                    .in_level_of(gun);
            }
        },
    );
    let world = app.world_mut();
    let sky = world.spawn(Level::new("sky").with_order(-1)).id();
    world.spawn(Level::new("cellar"));
    world.spawn(Level::new("cave"));
    world.spawn((Gun, Transform::IDENTITY, ChildOf(sky)));
    app.run_ticks(1);
    let world = app.world_mut();
    let mut bullets = world.query_filtered::<&InLevel, With<Bullet>>();
    assert_eq!(*bullets.single(world).unwrap(), InLevel::new(sky));
    assert_eq!(running_levels(world).len(), 4);
}

#[test]
fn an_empty_level_rests_and_wakes() {
    #[derive(Component, Default)]
    struct Age(u32);
    let mut app = game();
    app.add_systems(FixedTick, |mut all: Query<&mut Age>| {
        for mut age in &mut all {
            age.0 += 1;
        }
    });
    let world = app.world_mut();
    let level = world.spawn(Level::new("moon").resting()).id();
    let rock = world
        .spawn((Age(0), Transform::IDENTITY, ChildOf(level)))
        .id();
    let visitor = world.spawn((KeepsAwake, Transform::IDENTITY)).id();
    let age = |app: &App, e| app.world().get::<Age>(e).unwrap().0;
    app.run_ticks(3);
    assert_eq!(age(&app, rock), 0);
    // What comes to a level that rests, rests.
    let world = app.world_mut();
    let late = world
        .spawn((Age(0), Transform::IDENTITY, ChildOf(level)))
        .id();
    assert!(world.get::<Resting>(late).is_some() && world.get::<Rests>(level).is_some());
    let mut all = world.query_filtered::<&Age, Allow<Resting>>();
    assert_eq!(all.iter(world).count(), 2);
    app.run_ticks(1);
    assert_eq!(age(&app, late), 0);

    move_to_level(
        app.world_mut(),
        visitor,
        InLevel::new(level),
        Transform::IDENTITY,
    );
    app.run_ticks(2);
    // Someone who comes is awake from the next tick on, like all the rest.
    assert_eq!((age(&app, rock), age(&app, late)), (2, 2));
    assert!(app.world().get::<Resting>(visitor).is_none());
    move_to_level(app.world_mut(), visitor, InLevel::MAIN, Transform::IDENTITY);
    app.run_ticks(5);
    assert_eq!(age(&app, rock), 2);
    // Leaving a level that rests wakes too.
    move_to_level(app.world_mut(), rock, InLevel::MAIN, Transform::IDENTITY);
    app.run_ticks(1);
    assert_eq!((age(&app, rock), age(&app, late)), (3, 2));
}

#[test]
fn the_camera_decides_what_is_seen() {
    let mut app = game();
    let world = app.world_mut();
    let level = world.spawn(Level::new("cave")).id();
    let camera = world.spawn((Camera::default(), Transform::IDENTITY)).id();
    app.frame(Duration::from_millis(16));
    let view = *app.world().resource::<ViewedLevel>();
    assert_eq!(view.level(), InLevel::MAIN);
    assert!(view.shows(None) && !view.shows(Some(&InLevel::new(level))));
    move_to_level(
        app.world_mut(),
        camera,
        InLevel::new(level),
        Transform::IDENTITY,
    );
    app.frame(Duration::from_millis(16));
    let view = *app.world().resource::<ViewedLevel>();
    assert_eq!(view.level(), InLevel::new(level));
    assert!(view.shows(None) && !view.shows(Some(&InLevel::MAIN)));
}

#[test]
fn a_level_is_readable_in_a_file() {
    let level: Level =
        serde_json::from_str(r#"{"name": "moon", "gravity": [0, -1.6, 0], "rests": true}"#)
            .unwrap();
    assert_eq!(
        level,
        Level::new("moon").with_gravity([0.0, -1.6, 0.0]).resting()
    );
}

#[test]
fn all_agree_on_the_camera_that_is_looked_through() {
    let mut app = game();
    let world = app.world_mut();
    let level = InLevel::new(world.spawn(Level::new("cave")).id());
    let mut camera = |order, active| {
        let camera = Camera {
            order,
            active,
            ..Camera::default()
        };
        world.spawn((camera, Transform::IDENTITY)).id()
    };
    let (guest, _off, second, first, _same) = (
        camera(0, true),
        camera(0, false),
        camera(2, true),
        camera(1, true),
        camera(1, true),
    );
    world.entity_mut(guest).insert(Elsewhere);
    move_to_level(world, second, level, Transform::IDENTITY);
    app.frame(Duration::from_millis(16));
    let seen = move |view: Viewpoint| {
        let entity = |level| view.camera_in(level).map(|c| c.entity);
        assert_eq!(view.camera().map(|c| c.entity), entity(view.level()));
        (view.level(), entity(InLevel::MAIN), entity(level))
    };
    let seen = app.world_mut().register_system(seen);
    let seen = app.world_mut().run_system(seen).unwrap();
    assert_eq!(seen, (InLevel::MAIN, Some(first), Some(second)));
}
