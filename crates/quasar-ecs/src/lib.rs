//! Quasar's entity component system.
//!
//! `quasar-ecs` is a thin facade over standalone [`bevy_ecs`] (pinned to an
//! exact version), the same way `vulkanic-gal` wraps wgpu: games write
//! `quasar_ecs::*` (or `quasar::ecs::*`) and never name `bevy_ecs`, so a Bevy
//! upgrade is one Quasar release. Bevy's world, queries, schedules, change
//! detection, observers, hooks and relationships are available unchanged
//! through the re-exported modules below.
//!
//! On top of that, Quasar adds what parity simulations need and no ECS keeps
//! on its own (see `docs/engine-layer.md`):
//!
//! * [`order`]: insertion-ordered entity lists that never reorder when other
//!   entities despawn, and an entity-major ordered walk
//!   ([`order::run_in_order`]) where each entity's whole update runs before
//!   the next entity's, as in Minecraft's `EntityTickList` or the IW engine's
//!   `G_RunFrame`.
//! * [`ids`]: game IDs (sequential network IDs, UUIDs) that are never
//!   recycled within a session, unlike ECS entity handles.
//! * [`slots`]: fixed-capacity slot pools with stable slot numbers and
//!   slot-order iteration, like Black Ops' `gentities`.
//! * [`states`]: what a game is doing (menu, playing, paused), one on top of
//!   another, with schedules for entering and leaving each.
//!
//! ```
//! use quasar_ecs::prelude::*;
//!
//! #[derive(Component)]
//! struct Health(u32);
//!
//! let mut world = World::new();
//! let e = world.spawn(Health(10)).id();
//! assert_eq!(world.get::<Health>(e).unwrap().0, 10);
//! ```

extern crate self as quasar_ecs;

#[doc(hidden)]
pub use bevy_ecs as __bevy;

pub use bevy_ecs::{
    archetype, batching, change_detection, children, entity_disabling, error, hierarchy, intern,
    label, lifecycle, name, never, observer, query, related, relationship, spawn, storage, system,
    template, traversal, world,
};

// Modules that hold one of Bevy's derive macros are wrapped so the derive of
// the same name is Quasar's (explicit imports shadow the glob's macro, and
// the trait of the same name still comes through the glob).

/// Bevy's `bundle` module.
pub mod bundle {
    pub use bevy_ecs::bundle::*;
}
/// Bevy's `component` module, with Quasar's `Component` derive.
pub mod component {
    pub use bevy_ecs::component::*;
    pub use quasar_ecs_macros::Component;
}
/// Bevy's `entity` module.
pub mod entity {
    pub use bevy_ecs::entity::*;
}
/// Bevy's `event` module, with Quasar's `Event` derive.
pub mod event {
    pub use bevy_ecs::event::*;
    pub use quasar_ecs_macros::Event;
}
/// Bevy's `message` module, with Quasar's `Message` derive.
pub mod message {
    pub use bevy_ecs::message::*;
    pub use quasar_ecs_macros::Message;
}
/// Bevy's `resource` module, with Quasar's `Resource` derive.
pub mod resource {
    pub use bevy_ecs::resource::*;
    pub use quasar_ecs_macros::Resource;
}
/// Bevy's `schedule` module, with Quasar's `ScheduleLabel` and `SystemSet`
/// derives.
pub mod schedule {
    pub use bevy_ecs::schedule::*;
    pub use quasar_ecs_macros::{ScheduleLabel, SystemSet};
}

#[cfg(feature = "reflect")]
pub use bevy_ecs::reflect;

/// Bevy's task pools, which run parallel schedules and `par_iter`.
pub use bevy_tasks as tasks;

/// Derive macros that target this crate instead of `bevy_ecs`.
pub mod derive {
    pub use quasar_ecs_macros::{
        Component, Event, Message, Resource, ScheduleLabel, States, SystemSet,
    };
}

pub mod ids;
pub mod order;
pub mod slots;
pub mod states;

/// Everything most games need: Bevy's prelude, Quasar's derives and the
/// ordering, ID and slot types.
pub mod prelude {
    pub use bevy_ecs::prelude::*;
    // Explicit imports shadow the glob's derive macros of the same names.
    pub use crate::derive::{Component, Event, Message, Resource, ScheduleLabel, SystemSet};
    pub use crate::ids::{GameUuid, NetworkId, NetworkIds, Uuids};
    pub use crate::order::{EntityOrder, InOrder, run_in_order};
    pub use crate::slots::{Slot, SlotPolicy, SlotPool, SlotsFull, spawn_at_slot, spawn_in_slot};
    pub use crate::states::{
        NextState, OnEnter, OnExit, OnlyIn, State, StateChanged, States, in_state, on_top,
    };
}
