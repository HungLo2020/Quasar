//! One order in each level.
use quasar_components::level::{InLevel, KeepsAwake, Level, Resting, move_to_level, rest_now};
use quasar_components::level_order::{LevelOrders, run_in_order_of};
use quasar_components::{ComponentsPlugin, Transform};
use quasar_ecs::prelude::*;
use quasar_runtime::App;

struct Ticking;
type Marker = InOrder<Ticking>;

const AT: Transform = Transform::IDENTITY;

fn list(world: &World, level: InLevel) -> Vec<Entity> {
    let orders = world.resource::<LevelOrders<Ticking>>();
    orders.get(level).map_or(Vec::new(), EntityOrder::to_vec)
}

fn game() -> App {
    let mut app = App::new();
    app.add_plugins(ComponentsPlugin);
    LevelOrders::<Ticking>::start(app.world_mut());
    app
}

/// Comes, goes and changes level at random, next to a model of plain lists.
#[test]
fn each_level_keeps_its_own_order() {
    let mut app = game();
    let world = app.world_mut();
    let mut levels = vec![InLevel::MAIN];
    levels.extend((0..3).map(|_| InLevel::new(world.spawn(Level::default()).id())));
    let mut model: Vec<Vec<Entity>> = vec![Vec::new(); levels.len()];
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    for _ in 0..4000 {
        let at = random(levels.len());
        let some = model[at].len();
        match random(5) {
            0 | 1 => {
                let entity = match levels[at].entity() {
                    Some(level) => world.spawn((AT, Marker::new(), ChildOf(level))),
                    None => world.spawn((AT, Marker::new())),
                };
                model[at].push(entity.id());
            }
            2 if some > 0 => {
                let entity = model[at].remove(random(some));
                world.despawn(entity);
            }
            3 if some > 0 => {
                let entity = model[at].remove(random(some));
                let to = random(levels.len());
                if to == at {
                    // It never left.
                    let place = list(world, levels[at]);
                    let place = place.iter().position(|e| *e == entity).unwrap();
                    model[at].insert(place, entity);
                } else {
                    model[to].push(entity);
                }
                move_to_level(world, entity, levels[to], AT);
            }
            4 if some > 0 => {
                // The marker taken off and put on again is a new start.
                let entity = model[at].remove(random(some));
                world.entity_mut(entity).remove::<Marker>();
                world.entity_mut(entity).insert(Marker::new());
                model[at].push(entity);
            }
            _ => {}
        }
        for (level, model) in levels.iter().zip(&model) {
            assert_eq!(list(world, *level), *model);
        }
    }
    let all: usize = model.iter().map(Vec::len).sum();
    assert_eq!(world.resource::<EntityOrder<Ticking>>().len(), all);
}

#[test]
fn a_walk_goes_by_the_rules_when_things_change_level() {
    let mut app = game();
    let world = app.world_mut();
    let [one, two] = [(); 2].map(|()| world.spawn(Level::default()).id());
    let new = |world: &mut World, level| world.spawn((AT, Marker::new(), ChildOf(level))).id();
    let there = [(); 4].map(|()| new(world, one));
    let other = new(world, two);
    let mut seen = Vec::new();
    let count = run_in_order_of::<Ticking>(world, InLevel::new(one), |world, entity| {
        seen.push(entity);
        if entity == there[0] {
            move_to_level(world, there[1], InLevel::new(two), AT);
            move_to_level(world, other, InLevel::new(one), AT);
            // Away and back again.
            move_to_level(world, there[2], InLevel::new(two), AT);
            move_to_level(world, there[2], InLevel::new(one), AT);
        }
    });
    assert_eq!((seen, count), (vec![there[0], there[3]], 2));
    let expected = [there[0], there[3], other, there[2]];
    assert_eq!(list(world, InLevel::new(one)), expected);
    assert_eq!(list(world, InLevel::new(two)), [there[1]]);

    // The level itself goes in the middle.
    let count = run_in_order_of::<Ticking>(world, InLevel::new(one), |world, _| {
        world.despawn(one);
    });
    assert_eq!(count, 1);
    assert_eq!(list(world, InLevel::new(one)), []);
    assert_eq!(
        run_in_order_of::<Ticking>(world, InLevel::new(one), |_, _| ()),
        0
    );
    // What was in a level that is none any more is in the main one.
    world.entity_mut(two).remove::<Level>();
    assert_eq!(list(world, InLevel::MAIN), [there[1]]);
}

#[test]
fn a_walk_ends_when_its_level_starts_over() {
    let mut app = game();
    let world = app.world_mut();
    let level = world.spawn(Level::default()).id();
    let new = |world: &mut World| world.spawn((AT, Marker::new(), ChildOf(level))).id();
    let old = [(); 3].map(|()| new(world));
    let mut others = Vec::new();
    let count = run_in_order_of::<Ticking>(world, InLevel::new(level), |world, _| {
        for entity in old {
            world.despawn(entity);
        }
        world.entity_mut(level).remove::<Level>();
        world.entity_mut(level).insert(Level::default());
        others = (0..3).map(|_| new(world)).collect();
    });
    assert_eq!(count, 1);
    assert_eq!(list(world, InLevel::new(level)), others);
}

#[test]
fn a_rest_changes_no_places_and_old_entities_count_too() {
    let mut app = App::new();
    app.add_plugins(ComponentsPlugin);
    let world = app.world_mut();
    world.init_resource::<EntityOrder<Ticking>>();
    let level = world.spawn(Level::new("cave").resting()).id();
    let there = [(); 5].map(|()| world.spawn((AT, Marker::new(), ChildOf(level))).id());
    // Without a place it is in the main level.
    let rule = world.spawn(Marker::new()).id();
    world.despawn(there[1]);
    LevelOrders::<Ticking>::start(world);
    LevelOrders::<Ticking>::start(world);
    let expected = [there[0], there[2], there[3], there[4]];
    rest_now(world);
    assert!(world.get::<Resting>(there[0]).is_some());
    assert_eq!(list(world, InLevel::new(level)), expected);
    world.spawn((AT, KeepsAwake, ChildOf(level)));
    rest_now(world);
    assert!(world.get::<Resting>(there[0]).is_none());
    assert_eq!(list(world, InLevel::new(level)), expected);
    assert_eq!(list(world, InLevel::MAIN), [rule]);
    // Something that rests and is moved away.
    move_to_level(world, there[2], InLevel::MAIN, AT);
    assert_eq!(list(world, InLevel::MAIN), [rule, there[2]]);
}
