//! Which meshes rest: they are copied out of the world once, not in every
//! frame.
use super::{MeshItem, matrix};
use quasar_components::render::Mesh;
use quasar_components::{GlobalTransform, Material};
use quasar_ecs::prelude::*;
use quasar_systems::models::PoseChanges;
use std::sync::Arc;

/// How many things a group has at most.
const GROUP: usize = 256;
/// For how many frames something has to stay as it is after it changed.
const REST: u8 = 20;

type Group = Vec<Arc<MeshItem>>;

/// Meshes that stay as they are for now. They are in groups that are the same
/// [`Arc`]s as in the last frame, unless something in them changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StillMeshes {
    groups: Vec<Arc<Group>>,
}

impl StillMeshes {
    pub fn iter(&self) -> impl Iterator<Item = &Arc<MeshItem>> {
        self.groups.iter().flat_map(|g| g.iter())
    }

    /// Some of these are empty.
    pub fn groups(&self) -> &[Arc<Vec<Arc<MeshItem>>>] {
        &self.groups
    }

    /// Whether they are surely the same as `other`.
    pub(super) fn is_same(&self, other: &Self) -> bool {
        let both = self.groups.iter().zip(&other.groups);
        self.groups.len() == other.groups.len() && both.into_iter().all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    /// Not seen before.
    #[default]
    New,
    /// For so many frames more, even if it stays as it is.
    Moves(u8),
    Rests {
        group: u32,
        at: u32,
    },
}

/// What is known of an entity.
#[derive(Clone, Copy, Debug)]
struct Slot {
    entity: Entity,
    state: State,
    /// The last frame that it was in.
    seen: u32,
    /// The last frame that something else moved it in.
    moved: u32,
    has_material: bool,
}

/// Finds out from frame to frame what rests.
#[derive(Default)]
pub struct Resting {
    /// By index of the entity.
    slots: Vec<Option<Slot>>,
    still: StillMeshes,
    /// How many rest.
    count: usize,
    /// Groups that have room.
    open: Vec<u32>,
    frame: u32,
    /// How many of those that rest were in this frame.
    seen: usize,
}

/// The components of an entity with a mesh.
pub(super) struct Found<'w> {
    pub entity: Entity,
    pub mesh: Ref<'w, Mesh>,
    pub place: Ref<'w, GlobalTransform>,
    pub material: Option<Ref<'w, Material>>,
}

impl Found<'_> {
    fn is_changed(&self) -> bool {
        let material = self.material.as_ref();
        self.mesh.is_changed()
            || self.place.is_changed()
            || material.is_some_and(|m| m.is_changed())
    }

    fn is(&self, item: &MeshItem) -> bool {
        item.world == matrix(&self.place)
            && item.mesh == *self.mesh
            && item.material.as_ref() == self.material.as_deref()
    }
}

impl Resting {
    /// Begins a frame in which `moving` are drawn elsewhere, or otherwise, than
    /// their components say.
    pub fn start(&mut self, moving: impl Iterator<Item = Entity>) {
        self.frame = self.frame.wrapping_add(1);
        self.seen = 0;
        for entity in moving {
            self.slot(entity).moved = self.frame;
        }
    }

    fn slot(&mut self, entity: Entity) -> &mut Slot {
        let index = entity.index_u32() as usize;
        if index >= self.slots.len() {
            self.slots.resize(index + 1, None);
        }
        if let Some(old) = self.slots[index]
            && old.entity != entity
        {
            self.leave(old);
            self.slots[index] = None;
        }
        self.slots[index].get_or_insert(Slot {
            entity,
            state: State::New,
            seen: self.frame.wrapping_sub(1),
            moved: self.frame.wrapping_sub(1),
            has_material: false,
        })
    }

    /// Whether `found` rested before and was not written to since.
    #[inline]
    pub(super) fn still_rests(&mut self, found: &Found<'_>) -> bool {
        let index = found.entity.index_u32() as usize;
        let Some(Some(slot)) = self.slots.get_mut(index) else {
            return false;
        };
        let rests = matches!(slot.state, State::Rests { .. })
            && slot.entity == found.entity
            && slot.moved != self.frame
            && slot.has_material == found.material.is_some()
            && !found.is_changed();
        if rests {
            slot.seen = self.frame;
            self.seen += 1;
        }
        rests
    }

    /// Whether `found` rests, if it isn't sure yet that it does. Otherwise it
    /// is to be drawn as one that moves.
    pub(super) fn rests(&mut self, found: &Found<'_>) -> bool {
        let frame = self.frame;
        let slot = *self.slot(found.entity);
        let moves = slot.moved == frame;
        let state = match slot.state {
            State::Rests { group, at } => {
                // Many things are written to without a change.
                if !moves && found.is(&self.still.groups[group as usize][at as usize]) {
                    self.seen += 1;
                    slot.state
                } else {
                    self.leave(slot);
                    State::Moves(REST)
                }
            }
            _ if moves => State::Moves(REST),
            State::New => self.settle(found),
            // It was away.
            State::Moves(_) if slot.seen != frame.wrapping_sub(1) => self.settle(found),
            State::Moves(_) if found.is_changed() => State::Moves(REST),
            State::Moves(0) => self.settle(found),
            State::Moves(left) => State::Moves(left - 1),
        };
        let slot = self.slot(found.entity);
        slot.state = state;
        slot.seen = frame;
        slot.has_material = found.material.is_some();
        matches!(state, State::Rests { .. })
    }

    /// Puts something among those that rest.
    fn settle(&mut self, found: &Found<'_>) -> State {
        let item = MeshItem {
            entity: found.entity,
            mesh: Mesh::clone(&found.mesh),
            world: matrix(&found.place),
            animation: None,
            changes: PoseChanges::default(),
            material: found.material.as_deref().cloned(),
        };
        let group = match self.open.last() {
            Some(group) => *group,
            None => {
                self.still.groups.push(Arc::default());
                self.open.push(self.still.groups.len() as u32 - 1);
                self.still.groups.len() as u32 - 1
            }
        };
        let items = Arc::make_mut(&mut self.still.groups[group as usize]);
        items.push(Arc::new(item));
        let at = items.len() as u32 - 1;
        if items.len() == GROUP {
            self.open.pop();
        }
        self.count += 1;
        self.seen += 1;
        State::Rests { group, at }
    }

    /// Takes something from those that rest, if it is one of them.
    fn leave(&mut self, slot: Slot) {
        let State::Rests { group, at } = slot.state else {
            return;
        };
        let items = Arc::make_mut(&mut self.still.groups[group as usize]);
        if items.len() == GROUP {
            self.open.push(group);
        }
        items.swap_remove(at as usize);
        self.count -= 1;
        // The last one is where it was.
        if let Some(other) = items.get(at as usize) {
            let index = other.entity.index_u32() as usize;
            if let Some(slot) = &mut self.slots[index] {
                slot.state = State::Rests { group, at };
            }
        }
    }

    /// Ends the frame: those that weren't in it are gone.
    pub fn end(&mut self) -> StillMeshes {
        if self.seen != self.count {
            let gone: Vec<Entity> = (self.still.iter())
                .map(|item| item.entity)
                .filter(|e| {
                    let slot = &self.slots[e.index_u32() as usize];
                    slot.is_none_or(|slot| slot.seen != self.frame)
                })
                .collect();
            for entity in gone {
                if let Some(slot) = self.slots[entity.index_u32() as usize].take() {
                    self.leave(slot);
                }
            }
        }
        self.still.clone()
    }
}
