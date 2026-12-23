//! Things that are there but not to be seen ([`Hidden`]).
use quasar_ecs::entity::EntityHashSet;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Doesn't draw this entity, nor anything below it. Everything else goes on:
/// it still moves, collides and makes sounds.
///
/// ```json
/// {"id": "saddle", "parent": "horse", "components": {"Hidden": {}, "Mesh": {}, "Transform": {}}}
/// ```
///
/// Remove the component to show it again. The [UI](crate::ui) has
/// [`UiPlace::hidden`](crate::ui::UiPlace::hidden) instead.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hidden {}

/// This entity or one above it is [`Hidden`]: renderers leave it out. Set by
/// the engine before a frame is drawn.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutOfSight;

/// `Extract`: keeps [`OutOfSight`] on what is hidden, and only there.
pub(crate) fn hide(world: &mut World) {
    let mut hidden = world.query_filtered::<Entity, With<Hidden>>();
    let mut stack: Vec<Entity> = hidden.iter(world).collect();
    let mut marked = world.query_filtered::<Entity, With<OutOfSight>>();
    let mut marked: EntityHashSet = marked.iter(world).collect();
    if stack.is_empty() && marked.is_empty() {
        return;
    }
    let mut seen = EntityHashSet::default();
    while let Some(entity) = stack.pop() {
        if seen.insert(entity) {
            stack.extend(world.get::<Children>(entity).into_iter().flatten());
            if !marked.remove(&entity) {
                world.entity_mut(entity).insert(OutOfSight);
            }
        }
    }
    for entity in marked {
        world.entity_mut(entity).remove::<OutOfSight>();
    }
}
