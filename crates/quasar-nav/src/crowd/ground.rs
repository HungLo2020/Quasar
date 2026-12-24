// What stands in the world, shared by `two` and `three`. Each defines
// `rapier`, `PhysicsWorld`, `Pose` and how to look for floors, then includes
// this file.

use super::map::{Fit, Ground, Tile};
use super::{Areas, Scene, Thing};
use quasar_physics::same_place;
use rapier::dynamics::RigidBodyType;
use rapier::geometry::{ColliderHandle, SharedShape};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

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
        Arc::ptr_eq(&self.shape.0, &other.shape.0) && self.stands_like(other)
    }

    fn stands_like(&self, other: &Self) -> bool {
        (self.kind, self.layers) == (other.kind, other.layers) && still(&self.pose, &other.pose)
    }
}

/// Everything that stands still, as it was at one moment.
pub struct Parts(Vec<Part>);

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
pub(super) struct Watch<K> {
    looked: bool,
    parts: HashMap<ColliderHandle, Part>,
    /// Where bodies that can move were.
    poses: HashMap<ColliderHandle, Pose>,
    /// The layers of agents that have a collider.
    pub agents: BTreeMap<K, [u32; 2]>,
    /// How far an agent's origin is above its feet.
    pub lifts: BTreeMap<K, f32>,
}

impl<K> Default for Watch<K> {
    fn default() -> Self {
        Self {
            looked: false,
            parts: HashMap::new(),
            poses: HashMap::new(),
            agents: BTreeMap::new(),
            lifts: BTreeMap::new(),
        }
    }
}

impl<K: Copy + Ord> Watch<K> {
    /// Everything that stood still at the last look.
    pub fn parts(&self) -> Parts {
        Parts(self.parts.values().cloned().collect())
    }

    /// The areas that changed since the last time, or `None` when nothing
    /// did.
    pub fn look(&mut self, physics: &PhysicsWorld, scene: &impl Scene<K>) -> Option<Areas> {
        let mut parts = HashMap::with_capacity(self.parts.len());
        let mut poses = HashMap::with_capacity(self.poses.len());
        let mut changed = Areas::new();
        self.agents.clear();
        self.lifts.clear();
        for (handle, collider) in physics.colliders.iter() {
            let what = scene.what(collider.user_data);
            let ladder = matches!(what, Thing::Ladder);
            if matches!(what, Thing::Land)
                || collider.is_sensor() != ladder
                || !collider.is_enabled()
            {
                continue;
            }
            let groups = collider.collision_groups();
            let layers = [groups.memberships.bits(), groups.filter.bits()];
            if let Thing::Agent(agent) = what {
                self.agents.insert(agent, layers);
                let place = collider.parent().and_then(|b| physics.bodies.get(b));
                let at = place.map_or(*collider.position(), |b| *b.position());
                let feet = collider.compute_aabb().mins.y;
                self.lifts.insert(agent, at.translation.y - feet);
                continue;
            }
            let pose = *collider.position();
            let body = collider.parent().and_then(|b| physics.bodies.get(b));
            if let Some(body) = body
                && body.body_type() != RigidBodyType::Fixed
            {
                let mover = scene.what(body.user_data);
                // Agents go around each other in another way.
                if let Thing::Agent(mover) = mover {
                    self.agents.entry(mover).or_insert(layers);
                    let feet = collider.compute_aabb().mins.y;
                    let lift = self.lifts.entry(mover).or_insert(f32::MIN);
                    *lift = lift.max(body.position().translation.y - feet);
                    continue;
                }
                // Players and falling things have moved on by the time an
                // agent gets there.
                let before = self.poses.get(&handle);
                poses.insert(handle, pose);
                let rests = match before {
                    Some(before) => still(before, &pose),
                    None => body.linvel().length_squared() < 1e-4,
                };
                if matches!(mover, Thing::Walker) || !rests {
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
            match self.parts.remove(&handle) {
                // The old one, or it could creep away unnoticed.
                Some(old) if old.same(&part) => {
                    parts.insert(handle, old);
                }
                old => {
                    // Of ground made of cells, only where it was dug in.
                    let cells = old
                        .as_ref()
                        .filter(|old| part.shape.as_voxels().is_some() && old.stands_like(&part))
                        .and_then(|_| scene.changed(collider.user_data));
                    match cells {
                        Some(dug) => changed.extend(dug),
                        None => {
                            changed.extend(old.map(|p| p.area));
                            changed.push(part.area);
                        }
                    }
                    parts.insert(handle, part);
                }
            }
        }
        changed.extend(self.parts.values().map(|p| p.area));
        self.parts = parts;
        self.poses = poses;
        if changed.is_empty() && self.looked {
            return None;
        }
        self.looked = true;
        Some(changed)
    }
}
