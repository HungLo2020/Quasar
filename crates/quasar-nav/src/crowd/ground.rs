// What stands in the world, shared by `two` and `three`. Each defines
// `rapier`, `PhysicsWorld`, `Pose` and how to look for floors, then includes
// this file.

use super::map::{Fit, Ground, Tile};
use super::{Areas, Scene, Thing};
use quasar_physics::same_place;
use rapier::dynamics::RigidBodyType;
use rapier::geometry::{ColliderHandle, SharedShape};
use quasar_core::FxHashMap;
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

    fn stands_like(&self, kind: Kind, pose: &Pose, layers: [u32; 2]) -> bool {
        (self.kind, self.layers) == (kind, layers) && still(&self.pose, pose)
    }
}

/// Everything that stands still, as it was at one moment.
///
/// Parts lie in squares by their size, each in the few squares it touches.
/// Copies share the squares in which nothing changed.
#[derive(Clone, Default)]
pub struct Parts(BTreeMap<i32, Squares>);

type Squares = FxHashMap<(i32, i32), Arc<Vec<Arc<Part>>>>;

/// The squares from the least to the most of an area. `size` is how many
/// times their sides were made four times as long.
fn squares(size: i32, least: [f32; 2], most: [f32; 2]) -> [(i32, i32); 2] {
    let at = |v: f32| (v * 4.0f32.powi(-size)).floor() as i32;
    [least, most].map(|v| (at(v[0]), at(v[1])))
}

impl Part {
    /// How large the squares are that it lies in.
    fn size(&self) -> i32 {
        let wide = |i: usize| self.area[1][i] - self.area[0][i];
        // One that never ends touches everything.
        let wide = wide(0).max(wide(1)).max(1e-3);
        if wide.is_finite() {
            (wide.log2() / 2.0).ceil() as i32
        } else {
            i32::MAX
        }
    }

    fn squares(&self) -> impl Iterator<Item = (i32, i32)> + use<> {
        let [from, to] = squares(self.size(), self.area[0], self.area[1]);
        (from.1..=to.1).flat_map(move |z| (from.0..=to.0).map(move |x| (x, z)))
    }
}

impl Parts {
    fn put(&mut self, part: &Arc<Part>) {
        let known = self.0.entry(part.size()).or_default();
        for at in part.squares() {
            Arc::make_mut(known.entry(at).or_default()).push(part.clone());
        }
    }

    fn take(&mut self, part: &Arc<Part>) {
        let size = part.size();
        let Some(known) = self.0.get_mut(&size) else {
            return;
        };
        for at in part.squares() {
            if let Some(square) = known.get_mut(&at) {
                Arc::make_mut(square).retain(|p| !Arc::ptr_eq(p, part));
                if square.is_empty() {
                    known.remove(&at);
                }
            }
        }
        if known.is_empty() {
            self.0.remove(&size);
        }
    }

    /// The area of each, some of them more than once.
    #[cfg(all(feature = "crowd3d", feature = "navmesh"))]
    pub fn all_areas(&self) -> impl Iterator<Item = [[f32; 2]; 2]> {
        let squares = self.0.values().flat_map(|known| known.values());
        squares.flat_map(|parts| parts.iter().map(|part| part.area))
    }

    /// Those that touch an area.
    fn within<'a>(&'a self, least: [f32; 2], most: [f32; 2]) -> Vec<&'a Part> {
        let mut found = Vec::new();
        for (size, known) in &self.0 {
            let [from, to] = squares(*size, least, most);
            let mut look = |at: (i32, i32), square: &'a [Arc<Part>]| {
                for part in square.iter().filter(|p| p.touches(least, most)) {
                    // One in several squares counts in the first of them.
                    let [first, _] = squares(*size, part.area[0], part.area[1]);
                    if (first.0.max(from.0), first.1.max(from.1)) == at {
                        found.push(&**part);
                    }
                }
            };
            let side = |from: i32, to: i32| (i64::from(to) - i64::from(from) + 1) as f64;
            if side(from.0, to.0) * side(from.1, to.1) > known.len() as f64 {
                let inside = |at: &(i32, i32)| {
                    (from.0..=to.0).contains(&at.0) && (from.1..=to.1).contains(&at.1)
                };
                let squares = known.iter().filter(|(at, _)| inside(at));
                squares.for_each(|(at, square)| look(*at, square));
            } else {
                for at in (from.0..=to.0).flat_map(|x| (from.1..=to.1).map(move |z| (x, z))) {
                    if let Some(square) = known.get(&at) {
                        look(at, square);
                    }
                }
            }
        }
        found
    }

    /// Those that this agent bumps into and that touch an area.
    fn in_area<'a>(
        &'a self,
        fit: &'a Fit,
        least: [f32; 2],
        most: [f32; 2],
    ) -> impl Iterator<Item = &'a Part> {
        let near = self.within(least, most).into_iter();
        near.filter(|p| in_the_way(p.kind) && fit.meets(p.layers))
    }
}

/// Looks for what changed in the physics world.
pub(super) struct Watch<K> {
    /// How many looks there were.
    looks: u64,
    /// Each with the last look that found it.
    known: FxHashMap<ColliderHandle, (u64, Arc<Part>)>,
    parts: Parts,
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
            looks: 0,
            known: FxHashMap::default(),
            parts: Parts::default(),
            poses: HashMap::new(),
            agents: BTreeMap::new(),
            lifts: BTreeMap::new(),
        }
    }
}

impl<K: Copy + Ord> Watch<K> {
    /// Everything that stood still at the last look.
    pub fn parts(&self) -> Parts {
        self.parts.clone()
    }

    /// The areas that changed since the last time, or `None` when nothing
    /// did.
    pub fn look(&mut self, physics: &PhysicsWorld, scene: &impl Scene<K>) -> Option<Areas> {
        self.looks += 1;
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
            let kind = if ladder {
                Kind::Ladder
            } else if collider.active_hooks().contains(ONE_WAY) {
                Kind::Platform
            } else {
                Kind::Solid
            };
            let old = self.known.get_mut(&handle);
            // It is compared with where it was first, or it could creep away
            // unnoticed.
            if let Some((seen, old)) = old
                && Arc::ptr_eq(&old.shape.0, &collider.shared_shape().0)
                && old.stands_like(kind, &pose, layers)
            {
                *seen = self.looks;
                continue;
            }
            let part = Arc::new(Part {
                kind,
                pose,
                shape: collider.shared_shape().clone(),
                layers,
                area: area(&collider.compute_aabb()),
            });
            self.parts.put(&part);
            let old = self.known.insert(handle, (self.looks, part.clone()));
            let old = old.map(|(_, old)| old);
            if let Some(old) = &old {
                self.parts.take(old);
            }
            // Of ground made of cells, only where it was dug in.
            let cells = old
                .as_ref()
                .filter(|old| {
                    part.shape.as_voxels().is_some() && old.stands_like(kind, &pose, layers)
                })
                .and_then(|_| scene.changed(collider.user_data));
            match cells {
                Some(dug) => changed.extend(dug),
                None => {
                    changed.extend(old.map(|p| p.area));
                    changed.push(part.area);
                }
            }
        }
        let gone = self.known.extract_if(|_, (seen, _)| *seen != self.looks);
        for (_, (_, part)) in gone {
            self.parts.take(&part);
            changed.push(part.area);
        }
        self.poses = poses;
        (self.looks == 1 || !changed.is_empty()).then_some(changed)
    }
}
