//! One insertion order in each level.
use crate::level::{InLevel, Level, Resting};
use quasar_ecs::entity::EntityHashMap;
use quasar_ecs::order::walk_order;
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use std::collections::HashMap;

/// The entities with [`InOrder<M>`], in one [`EntityOrder`] for each
/// [`Level`] and one for the main level (a resource). For simulations that
/// must repeat exactly and run one level after the other.
///
/// An entity that comes to another level goes to the end there, however it
/// got there. One that stays in its level never changes places, also when the
/// level rests. The `EntityOrder<M>` resource goes on with all of them in one
/// order.
///
/// ```
/// use quasar_components::level::{InLevel, Level, move_to_level, running_levels};
/// use quasar_components::level_order::{LevelOrders, run_in_order_of};
/// use quasar_components::{ComponentsPlugin, Transform};
/// use quasar_runtime::prelude::*;
///
/// /// Names the order.
/// struct Creatures;
///
/// let mut app = App::new();
/// app.add_plugins(ComponentsPlugin);
/// let world = app.world_mut();
/// LevelOrders::<Creatures>::start(world);
/// let cellar = world.spawn(Level::new("cellar")).id();
/// let at = Transform::IDENTITY;
/// let cat = world.spawn((at, InOrder::<Creatures>::new())).id();
/// let mouse = world.spawn((at, InOrder::<Creatures>::new(), ChildOf(cellar))).id();
/// move_to_level(world, cat, InLevel::new(cellar), at);
///
/// let mut seen = Vec::new();
/// for level in running_levels(world) {
///     run_in_order_of::<Creatures>(world, level, |_, creature| seen.push(creature));
/// }
/// assert_eq!(seen, [mouse, cat]);
/// ```
#[derive(Resource)]
pub struct LevelOrders<M: Send + Sync + 'static> {
    orders: HashMap<InLevel, EntityOrder<M>>,
    /// Which order each entity is in.
    of: EntityHashMap<InLevel>,
}

impl<M: Send + Sync + 'static> LevelOrders<M> {
    /// Keeps the orders from now on. Entities that have the marker already
    /// come in the order they got it. Doing it again changes nothing.
    pub fn start(world: &mut World) {
        if world.contains_resource::<Self>() {
            return;
        }
        world.insert_resource(Self {
            orders: HashMap::new(),
            of: EntityHashMap::default(),
        });
        world.add_observer(on_marker::<M>);
        world.add_observer(on_no_marker::<M>);
        world.add_observer(on_place::<M>);
        world.add_observer(on_no_level::<M>);
        for entity in world.get_resource_or_init::<EntityOrder<M>>().to_vec() {
            let level = world.get(entity).copied().unwrap_or_default();
            world.resource_mut::<Self>().put(entity, level);
        }
    }

    /// The order of one level. `None` if nothing with the marker was ever in
    /// it, or it is gone.
    pub fn get(&self, level: InLevel) -> Option<&EntityOrder<M>> {
        self.orders.get(&level)
    }

    fn put(&mut self, entity: Entity, level: InLevel) {
        let before = self.of.insert(entity, level);
        if before == Some(level) {
            return;
        }
        if let Some(old) = before.and_then(|l| self.orders.get_mut(&l)) {
            old.remove(entity);
        }
        self.orders.entry(level).or_default().push(entity);
    }
}

fn on_marker<M: Send + Sync + 'static>(
    t: On<Insert<InOrder<M>>>,
    places: Query<&InLevel, Allow<Resting>>,
    mut orders: ResMut<LevelOrders<M>>,
) {
    let level = places.get(t.entity).copied().unwrap_or_default();
    orders.put(t.entity, level);
}

fn on_no_marker<M: Send + Sync + 'static>(
    t: On<Remove<InOrder<M>>>,
    mut orders: ResMut<LevelOrders<M>>,
) {
    let level = orders.of.remove(&t.entity);
    if let Some(order) = level.and_then(|l| orders.orders.get_mut(&l)) {
        order.remove(t.entity);
    }
}

fn on_place<M: Send + Sync + 'static>(
    t: On<Insert<InLevel>>,
    marked: Query<&InLevel, (With<InOrder<M>>, Allow<Resting>)>,
    mut orders: ResMut<LevelOrders<M>>,
) {
    if let Ok(level) = marked.get(t.entity) {
        orders.put(t.entity, *level);
    }
}

fn on_no_level<M: Send + Sync + 'static>(t: On<Remove<Level>>, mut orders: ResMut<LevelOrders<M>>) {
    orders.orders.remove(&InLevel::new(t.entity));
}

/// [`run_in_order`] for the entities of one level: each entity sees what
/// those before it did. Entities that come to the level meanwhile wait for
/// the next walk, and those that leave it before their turn are left out.
/// Returns how many there were.
///
/// # Panics
/// Without [`LevelOrders::start`].
pub fn run_in_order_of<M: Send + Sync + 'static>(
    world: &mut World,
    level: InLevel,
    tick: impl FnMut(&mut World, Entity),
) -> usize {
    walk_order(
        world,
        |world| {
            let orders = world.resource_mut::<LevelOrders<M>>();
            orders.filter_map_unchanged(|o| o.orders.get_mut(&level))
        },
        tick,
    )
}
