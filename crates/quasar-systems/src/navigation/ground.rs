// What stands in the world, shared by `two` and `three`. Each defines
// `rapier`, `PhysicsWorld`, `Pose` and how to look for floors, then includes
// this file.

use super::map::{Fit, Ground, Tile};
use quasar_components::navigation::Agent;
use quasar_components::physics::Character;
use quasar_ecs::prelude::*;
use rapier::dynamics::RigidBodyType;
use rapier::geometry::{ColliderHandle, SharedShape};
use std::collections::HashMap;
use std::sync::Arc;

/// Areas on the ground plane, least and most.
type Areas = Vec<[[f32; 2]; 2]>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Solid,
    /// Things pass it from below.
    Platform,
    Ladder,
}

/// A collider that stands still.
#[derive(Clone)]
struct Part {
    kind: Kind,
    pose: Pose,
    shape: SharedShape,
    layers: [u32; 2],
    area: [[f32; 2]; 2],
}

impl Part {
    fn touches(&self, least: [f32; 2], most: [f32; 2]) -> bool {
        (0..2).all(|i| self.area[0][i] <= most[i] && self.area[1][i] >= least[i])
    }

    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shape.0, &other.shape.0)
            && (self.kind, self.layers) == (other.kind, other.layers)
            && still(&self.pose, &other.pose)
    }
}

/// Everything that stands still, as it was at one moment.
struct Parts(Vec<Part>);

impl Parts {
    /// Those that this agent bumps into and that touch an area.
    fn in_area<'a>(
        &'a self,
        fit: &'a Fit,
        least: [f32; 2],
        most: [f32; 2],
    ) -> impl Iterator<Item = &'a Part> {
        self.0
            .iter()
            .filter(move |p| in_the_way(p.kind) && fit.meets(p.layers) && p.touches(least, most))
    }
}

/// Looks for what changed in the physics world.
#[derive(Default)]
pub struct Watch {
    looked: bool,
    parts: HashMap<ColliderHandle, Part>,
    /// Where bodies that can move were.
    poses: HashMap<ColliderHandle, Pose>,
    /// The layers of agents that have a collider.
    pub agents: HashMap<Entity, [u32; 2]>,
    /// How far an agent's origin is above its feet.
    pub lifts: HashMap<Entity, f32>,
    #[cfg(feature = "tilemap")]
    tiles: HashMap<ColliderHandle, super::Tiles>,
}

impl Watch {
    /// The world as it is now and the areas that changed, or `None` when
    /// nothing did since the last time.
    pub fn look(&mut self, physics: &PhysicsWorld, world: &World) -> Option<(Arc<dyn Ground>, Areas)> {
        let mut parts = HashMap::with_capacity(self.parts.len());
        let mut poses = HashMap::with_capacity(self.poses.len());
        let mut changed = Areas::new();
        self.agents.clear();
        self.lifts.clear();
        #[cfg(feature = "tilemap")]
        let mut tiles = HashMap::new();
        for (handle, collider) in physics.colliders.iter() {
            let ladder = is_ladder(collider.user_data);
            if collider.is_sensor() != ladder || !collider.is_enabled() {
                continue;
            }
            let own = |data: u128| Entity::try_from_bits(data as u64);
            let agent = |e: &Entity| world.get::<Agent>(*e).is_some();
            let groups = collider.collision_groups();
            let layers = [groups.memberships.bits(), groups.filter.bits()];
            let entity = own(collider.user_data);
            if let Some(entity) = entity.filter(agent) {
                self.agents.insert(entity, layers);
                let place = collider.parent().and_then(|b| physics.bodies.get(b));
                let at = place.map_or(*collider.position(), |b| *b.position());
                let feet = collider.compute_aabb().mins.y;
                self.lifts.insert(entity, at.translation.y - feet);
                continue;
            }
            let pose = *collider.position();
            let body = collider.parent().and_then(|b| physics.bodies.get(b));
            if let Some(body) = body
                && body.body_type() != RigidBodyType::Fixed
            {
                let mover = own(body.user_data);
                // Agents go around each other in another way.
                if let Some(mover) = mover.filter(agent) {
                    self.agents.entry(mover).or_insert(layers);
                    let feet = collider.compute_aabb().mins.y;
                    let lift = self.lifts.entry(mover).or_insert(f32::MIN);
                    *lift = lift.max(body.position().translation.y - feet);
                    continue;
                }
                // Players and falling things have moved on by the time an
                // agent gets there.
                let walks = mover.is_some_and(|e| world.get::<Character>(e).is_some());
                let before = self.poses.get(&handle);
                poses.insert(handle, pose);
                let rests = match before {
                    Some(before) => still(before, &pose),
                    None => body.linvel().length_squared() < 1e-4,
                };
                if walks || !rests {
                    continue;
                }
            }
            let part = Part {
                kind: if ladder {
                    Kind::Ladder
                } else if collider.active_hooks().contains(ONE_WAY) {
                    Kind::Platform
                } else {
                    Kind::Solid
                },
                pose,
                shape: collider.shared_shape().clone(),
                layers,
                area: area(&collider.compute_aabb()),
            };
            #[cfg(feature = "tilemap")]
            if let Some(entity) = entity
                && collider.shape().as_voxels().is_some()
                && let Some(now) = super::Tiles::of(world, entity)
            {
                // Only the chunks that were dug in.
                if let (Some(old), Some(before)) =
                    (self.parts.get(&handle), self.tiles.get(&handle))
                    && still(&old.pose, &part.pose)
                    && (old.kind, old.layers) == (part.kind, part.layers)
                    && let Some(dug) = now.since(before, world, entity, FLAT)
                {
                    changed.extend(dug);
                    self.parts.remove(&handle);
                    tiles.insert(handle, now);
                    parts.insert(handle, part);
                    continue;
                }
                tiles.insert(handle, now);
            }
            match self.parts.remove(&handle) {
                // The old one, or it could creep away unnoticed.
                Some(old) if old.same(&part) => {
                    parts.insert(handle, old);
                }
                old => {
                    changed.extend(old.map(|p| p.area));
                    changed.push(part.area);
                    parts.insert(handle, part);
                }
            }
        }
        changed.extend(self.parts.values().map(|p| p.area));
        self.parts = parts;
        self.poses = poses;
        #[cfg(feature = "tilemap")]
        {
            self.tiles = tiles;
        }
        if changed.is_empty() && self.looked {
            return None;
        }
        self.looked = true;
        let ground = Parts(self.parts.values().cloned().collect());
        Some((Arc::new(ground), changed))
    }
}
