//! Spatial-section membership.
//!
//! Space is cut into cubic sections. Each section lists its entities in
//! insertion order; an entity that moves to another section is appended to
//! that section's list. Range queries visit sections in ascending
//! [`SectionKey`] order (by default [`packed_section_key`]: x, then z, then
//! y) and entities in each section in list order. A parity port can match
//! another engine's entity order by passing its own key to
//! [`Sections::with_order`]. Each [`Level`](crate::Level) has sections of
//! its own.

use crate::level::InLevel;
use quasar_ecs::component::{Immutable, StorageType};
use quasar_ecs::lifecycle::{ComponentHook, HookContext};
use quasar_ecs::prelude::*;
use quasar_ecs::world::DeferredWorld;
use quasar_math::{DVec3, IVec3};
use std::collections::BTreeMap;

/// Orders sections; smaller keys are visited first.
pub type SectionKey = i64;

/// Packs section coordinates into one signed key: x in the top 22 bits, z in
/// the next 22, y in the low 20, so sections sort by x, then z, then y. This
/// is the same packing as Minecraft's `SectionPos.asLong`.
pub fn packed_section_key(pos: IVec3) -> SectionKey {
    ((i64::from(pos.x) & 0x3F_FFFF) << 42)
        | (i64::from(pos.y) & 0xF_FFFF)
        | ((i64::from(pos.z) & 0x3F_FFFF) << 20)
}

/// Marks an entity whose [`crate::Transform`] translation decides its section
/// (updated after every tick by the plugin). Games with their own position
/// type call [`Sections::place`] directly.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Sectioned;

/// The entity's current section (a component, kept by [`Sections`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionMember {
    /// The level the entity was in when it was placed.
    pub level: InLevel,
    /// Section coordinates.
    pub section: IVec3,
}

fn on_remove(mut world: DeferredWorld, ctx: HookContext) {
    let member = world.get::<SectionMember>(ctx.entity).copied();
    if let (Some(member), Some(mut sections)) = (member, world.get_resource_mut::<Sections>()) {
        sections.detach(ctx.entity, member);
    }
}

impl Component for SectionMember {
    const STORAGE_TYPE: StorageType = StorageType::Table;
    type Mutability = Immutable;

    fn on_remove() -> Option<ComponentHook> {
        Some(on_remove)
    }
}

/// One section's members, in insertion order, with their positions.
#[derive(Clone, Debug, Default)]
struct Section {
    pos: IVec3,
    members: Vec<(Entity, DVec3)>,
}

/// The section index (a resource).
#[derive(Resource, Clone, Debug)]
pub struct Sections {
    size: f64,
    key: fn(IVec3) -> SectionKey,
    sections: BTreeMap<(InLevel, SectionKey), Section>,
}

impl Sections {
    /// Sections of edge `size`, ordered by [`packed_section_key`].
    pub fn new(size: f64) -> Self {
        Self::with_order(size, packed_section_key)
    }

    /// Sections ordered by a custom key.
    pub fn with_order(size: f64, key: fn(IVec3) -> SectionKey) -> Self {
        assert!(size > 0.0, "section size must be positive");
        Self {
            size,
            key,
            sections: BTreeMap::new(),
        }
    }

    /// The section containing `position`.
    pub fn section_of(&self, position: DVec3) -> IVec3 {
        (position / self.size).floor().as_ivec3()
    }

    fn detach(&mut self, entity: Entity, member: SectionMember) {
        let key = (member.level, (self.key)(member.section));
        if let Some(s) = self.sections.get_mut(&key) {
            s.members.retain(|(e, _)| *e != entity);
            if s.members.is_empty() {
                self.sections.remove(&key);
            }
        }
    }

    /// Records `entity` at `position`: within its section it keeps its
    /// place; moving to another section appends it there. Updates the
    /// entity's [`SectionMember`].
    pub fn place(world: &mut World, entity: Entity, position: DVec3) {
        let old = world.get::<SectionMember>(entity).copied();
        let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
        let mut sections = world.resource_mut::<Sections>();
        let new = SectionMember {
            level,
            section: sections.section_of(position),
        };
        let key = (level, (sections.key)(new.section));
        if old == Some(new) {
            if let Some(slot) = sections
                .sections
                .get_mut(&key)
                .and_then(|s| s.members.iter_mut().find(|(e, _)| *e == entity))
            {
                slot.1 = position;
            }
            return;
        }
        if let Some(old) = old {
            sections.detach(entity, old);
        }
        sections
            .sections
            .entry(key)
            .or_insert_with(|| Section {
                pos: new.section,
                members: Vec::new(),
            })
            .members
            .push((entity, position));
        // Replace the marker without running the removal hook's detach on
        // the new section: the hook reads the old value, already detached.
        world.entity_mut(entity).insert(new);
    }

    /// Removes `entity` from the index.
    pub fn remove(world: &mut World, entity: Entity) {
        if let Ok(mut e) = world.get_entity_mut(entity) {
            e.remove::<SectionMember>();
        }
    }

    /// Entities of the main level whose recorded position lies in `[min, max]`, sections in
    /// key order, entities in section order.
    pub fn query(&self, min: DVec3, max: DVec3) -> Vec<Entity> {
        self.query_in(InLevel::MAIN, min, max)
    }

    /// [`query`](Self::query) in another level than the main one.
    pub fn query_in(&self, level: InLevel, min: DVec3, max: DVec3) -> Vec<Entity> {
        let lo = self.section_of(min);
        let hi = self.section_of(max);
        let mut keys = Vec::new();
        for (key, s) in self.of(level) {
            if s.pos.cmpge(lo).all() && s.pos.cmple(hi).all() {
                keys.push(*key);
            }
        }
        let mut out = Vec::new();
        for key in keys {
            for (e, p) in &self.sections[&key].members {
                if p.cmpge(min).all() && p.cmple(max).all() {
                    out.push(*e);
                }
            }
        }
        out
    }

    fn of(&self, level: InLevel) -> impl Iterator<Item = (&(InLevel, SectionKey), &Section)> {
        self.sections
            .range((level, SectionKey::MIN)..=(level, SectionKey::MAX))
    }

    /// Entities in one section of the main level, in order.
    pub fn in_section(&self, section: IVec3) -> Vec<Entity> {
        self.sections
            .get(&(InLevel::MAIN, (self.key)(section)))
            .map(|s| s.members.iter().map(|(e, _)| *e).collect())
            .unwrap_or_default()
    }

    /// Non-empty sections of the main level in key order.
    pub fn non_empty(&self) -> Vec<IVec3> {
        self.of(InLevel::MAIN).map(|(_, s)| s.pos).collect()
    }

    /// Number of indexed entities.
    pub fn len(&self) -> usize {
        self.sections.values().map(|s| s.members.len()).sum()
    }

    /// Whether no entity is indexed.
    pub fn is_empty(&self) -> bool {
        self.sections.is_empty()
    }
}

/// Places every [`Sectioned`] entity by its transform translation, or its
/// [`WorldPosition`](crate::WorldPosition), in entity
/// order (deterministic), after each tick.
pub fn update_sections(world: &mut World) {
    let mut q = world.query_filtered::<(
        Entity,
        &crate::Transform,
        &InLevel,
        Option<&crate::WorldPosition>,
    ), With<Sectioned>>();
    let origins = world.get_resource::<crate::Origins>().cloned();
    let origins = origins.unwrap_or_default();
    let mut rows: Vec<(Entity, DVec3)> = q
        .iter(world)
        .map(|(e, t, level, place)| {
            let place = place.map(|p| p.0);
            (
                e,
                place.unwrap_or_else(|| origins.to_world(*level, t.translation)),
            )
        })
        .collect();
    rows.sort_by_key(|(e, _)| e.to_bits());
    for (entity, position) in rows {
        Sections::place(world, entity, position);
    }
}
