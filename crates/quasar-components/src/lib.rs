//! Shared engine components: the data every game's entities have in common,
//! so tools, scenes, streaming and replication can work with any game.
//!
//! * [`transform`]: `Transform` and `GlobalTransform` with deterministic
//!   hierarchy propagation over `ChildOf`/`Children`.
//! * [`sections`]: spatial-section membership with range queries that visit
//!   sections in key order and entities in insertion order (Minecraft's
//!   entity-section rules).
//! * [`replication`]: tracking ranges and intervals, synched data with dirty
//!   tracking, and per-entity viewer sets, as data for `quasar-replicate`.
//! * [`save`]: save and load of registered components for persistent
//!   entities, keyed by stable game IDs.
//! * [`render`]: what entities look like (`Camera`, `Mesh`, `Sprite`,
//!   `Light`, `Text`), drawn by the standard render plugin in
//!   `quasar-render-graph`.
//!
//! [`ComponentsPlugin`] registers the types and adds transform propagation
//! and section updates.

pub mod render;
pub mod replication;
pub mod save;
pub mod sections;
pub mod transform;

pub use render::{Camera, Light, LightKind, Mesh, Projection, Shape, Sprite, Text};
pub use replication::{DataValue, Replicated, SynchedData, TrackedBy};
pub use save::{Persistent, SavedEntity, load_entities, save_entities};
pub use sections::{SectionKey, SectionMember, Sectioned, Sections};
pub use transform::{GlobalTransform, Transform, propagate_transforms};

use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, Frame, Plugin, PostTick};

/// Registers the shared components with the type registry, propagates
/// transforms at the end of every tick and frame, and keeps
/// [`Sectioned`] entities' section membership current after every tick.
pub struct ComponentsPlugin {
    /// Section edge length in world units (16 for Minecraft).
    pub section_size: f64,
}

impl Default for ComponentsPlugin {
    fn default() -> Self {
        Self { section_size: 16.0 }
    }
}

impl Plugin for ComponentsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TypeRegistry>()
            .insert_resource(Sections::new(self.section_size))
            .add_systems(PostTick, (propagate_transforms, sections::update_sections))
            .add_systems(Frame, propagate_transforms);
        let mut registry = app.world_mut().resource_mut::<TypeRegistry>();
        registry
            .register_component::<Transform>()
            .with_default::<Transform>()
            .register_component::<Replicated>()
            .register_component::<SynchedData>()
            .register_component::<Persistent>()
            .register_component::<Camera>()
            .with_default::<Camera>()
            .register_component::<Mesh>()
            .with_default::<Mesh>()
            .register_component::<Sprite>()
            .with_default::<Sprite>()
            .register_component::<Light>()
            .with_default::<Light>()
            .register_component::<Text>()
            .with_default::<Text>();
        quasar_reflect::register_engine_types(&mut registry);
    }
}
