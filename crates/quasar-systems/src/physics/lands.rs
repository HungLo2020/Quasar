//! Landscapes as something to collide with, in 3D. Colliders are only made
//! near things that can move; rays ask the land itself.
use super::RayHit;
use super::near::{Mover, Style};
use crate::foliage::{Foliage, TerrainPlants};
use crate::terrain::{Area, TerrainLand};
use quasar_components::{GlobalTransform, InLevel, Terrain};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use quasar_physics::dim3::{PhysicsWorld, Pose};
use quasar_physics::rapier3d::geometry::{ColliderHandle, SharedShape};
use quasar_physics::rapier3d::parry::shape::{
    HeightField, HeightFieldCellStatus, HeightFieldFlags,
};
use quasar_physics::rapier3d::parry::utils::Array2;
use std::collections::{BTreeMap, BTreeSet};

/// Cells along a side of a collider.
const PART: i32 = 32;
/// Ticks that a collider stays when nothing is near it any more.
const LINGER: u32 = 120;
/// Colliders are made so many units ahead of what moves.
const AHEAD: f32 = 2.0;
/// How far away rays hit trunks.
const TRUNKS: f32 = 200.0;
/// The most colliders one thing gets to each side.
const WIDEST: i32 = 8;

struct Part {
    handle: Option<ColliderHandle>,
    trunks: Vec<ColliderHandle>,
    /// The trunks are not as they should be.
    bare: bool,
    idle: u32,
    stale: bool,
}

struct Ground {
    id: u64,
    version: u64,
    at: Vec3,
    /// A copy for rays, which shares everything with the game's.
    land: quasar_terrain::Land,
    parts: BTreeMap<(i32, i32), Part>,
    plants: Option<Planted>,
}

/// What stands on it.
struct Planted {
    id: u64,
    version: u64,
    plants: quasar_terrain::Plants,
    /// How much of each kind there was when its trunks were made.
    amounts: Vec<f32>,
}

/// How much an amount may change before trunks are made anew.
const AMOUNT_STEP: f32 = 0.02;

/// The land from one point to 32 further on, as triangles.
fn shape(land: &quasar_terrain::Land, (x, z): (i32, i32)) -> Option<SharedShape> {
    let from = (x * PART, z * PART);
    let points = PART as usize + 1;
    let wide = PART as f32 * land.spacing();
    // Columns are along X there, and rows along Z.
    let mut heights = Array2::zeros(points, points);
    for i in 0..=PART {
        for j in 0..=PART {
            heights[(j as usize, i as usize)] = land.point(from.0 + i, from.1 + j);
        }
    }
    let mut field = HeightField::with_flags(
        heights,
        Vec3::new(wide, 1.0, wide),
        HeightFieldFlags::FIX_INTERNAL_EDGES,
    );
    let mut any = false;
    for i in 0..PART {
        for j in 0..PART {
            // Split along the same corners as it is drawn.
            let mut status = HeightFieldCellStatus::ZIGZAG_SUBDIVISION;
            if land.is_hole(from.0 + i, from.1 + j) {
                status |= HeightFieldCellStatus::CELL_REMOVED;
            } else {
                any = true;
            }
            field.set_cell_status(j as usize, i as usize, status);
        }
    }
    any.then(|| SharedShape::new(field))
}

/// The trunks in a square of ground, and where their middles are.
fn trunks(
    land: &quasar_terrain::Land,
    plants: Option<&quasar_terrain::Plants>,
    from: [f32; 2],
    wide: f32,
) -> Vec<(SharedShape, (Vec3, Quat))> {
    let Some(plants) = plants else {
        return Vec::new();
    };
    let there = plants.trunks(land, from, from.map(|v| v + wide));
    there
        .into_iter()
        .map(|(plant, [radius, height])| {
            // A bit into the ground, so that nothing gets under it.
            let half = height / 2.0;
            let shape = SharedShape::cylinder(half * 1.1, radius);
            let middle = plant.at + plant.turn * Vec3::Y * half * 0.9;
            (shape, (middle, plant.turn))
        })
        .collect()
}

impl Ground {
    /// Whether a trunk reaches into a box with round edges.
    fn trunk_in(&self, center: Vec3, half: Vec3, turn: Quat, round: f32) -> bool {
        let Some(plants) = &self.plants else {
            return false;
        };
        let center = center - self.at;
        let past = (half.length() + round + 1.0).min(TRUNKS);
        let (from, to) = (center - past, center + past);
        let found = plants
            .plants
            .trunks(&self.land, [from.x, from.z], [to.x, to.z]);
        found.into_iter().any(|(plant, [radius, height])| {
            const STEPS: u8 = 16;
            (0..=STEPS).any(|i| {
                let up = plant.turn * Vec3::Y * height * f32::from(i) / f32::from(STEPS);
                let from = turn.inverse() * (plant.at + up - center);
                let outside = (from.abs() - half).max(Vec3::ZERO);
                let gap = height / f32::from(STEPS) / 2.0;
                outside.length() < round + radius.hypot(gap)
            })
        })
    }

    fn build(&mut self, entity: Entity, sim: &mut PhysicsWorld, style: &Style, movers: &[Mover]) {
        let wide = PART as f32 * self.land.spacing();
        let part = |v: f32| (v / wide).floor() as i32;
        let mut wanted = BTreeSet::new();
        for mover in movers {
            let around = mover.reach + AHEAD;
            let (min, max) = (mover.min - self.at - around, mover.max - self.at + around);
            if !min.is_finite() || !max.is_finite() {
                continue;
            }
            let (x, z) = (part(min.x), part(min.z));
            for z in z..=part(max.z).min(z + WIDEST) {
                for x in x..=part(max.x).min(x + WIDEST) {
                    wanted.insert((x, z));
                }
            }
        }
        for at in &wanted {
            let new = || Part {
                handle: None,
                trunks: Vec::new(),
                bare: true,
                idle: 0,
                stale: true,
            };
            self.parts.entry(*at).or_insert_with(new).idle = 0;
        }
        let middle = wide / 2.0;
        let (land, origin) = (&self.land, self.at);
        let plants = self.plants.as_ref().map(|p| &p.plants);
        self.parts.retain(|at, part| {
            if !wanted.contains(at) {
                part.idle += 1;
                if part.idle > LINGER {
                    for handle in part.handle.into_iter().chain(part.trunks.drain(..)) {
                        sim.remove_collider(handle);
                    }
                    return false;
                }
            }
            if std::mem::take(&mut part.stale) {
                let raw = sim.raw_mut();
                let old = part.handle.and_then(|h| raw.colliders.get_mut(h));
                match (shape(land, *at), old) {
                    // Kept, so that what stands on it never misses it.
                    (Some(shape), Some(collider)) => collider.set_shape(shape),
                    (Some(shape), None) => {
                        let corner = Vec3::new(at.0 as f32 * wide, 0.0, at.1 as f32 * wide);
                        let place = origin + corner + Vec3::new(middle, 0.0, middle);
                        let built = style
                            .collider(shape, entity)
                            .position(Pose::from_translation(place));
                        part.handle = Some(raw.insert_collider(built, None));
                    }
                    (None, _) => {
                        if let Some(handle) = part.handle.take() {
                            raw.remove_collider(handle);
                        }
                    }
                }
            }
            if std::mem::take(&mut part.bare) {
                for handle in part.trunks.drain(..) {
                    sim.remove_collider(handle);
                }
                let corner = [at.0 as f32 * wide, at.1 as f32 * wide];
                for (shape, place) in trunks(land, plants, corner, wide) {
                    let place = Pose::from_parts(origin + place.0, place.1);
                    let built = style.collider(shape, entity).position(place);
                    part.trunks.push(sim.raw_mut().insert_collider(built, None));
                }
            }
            true
        });
    }

    fn changed(&mut self, area: &Area) {
        for (at, part) in &mut self.parts {
            let own = Area {
                from: (at.0 * PART, at.1 * PART),
                to: ((at.0 + 1) * PART, (at.1 + 1) * PART),
            };
            let touches = own.touches(&area.grown(1));
            part.stale |= touches;
            part.bare |= touches;
        }
    }

    fn clear(&mut self, sim: &mut PhysicsWorld) {
        for part in std::mem::take(&mut self.parts).into_values() {
            for handle in part.handle.into_iter().chain(part.trunks) {
                sim.remove_collider(handle);
            }
        }
    }

    /// Takes in what was planted, felled or has grown.
    fn plant(&mut self, now: Option<&TerrainPlants>) {
        let Some(now) = now else {
            if self.plants.take().is_some() {
                self.parts.values_mut().for_each(|p| p.bare = true);
            }
            return;
        };
        let kinds = &now.kinds().plants;
        let solid = |k: &usize| kinds[*k].trunk[0] > 0.0;
        let amounts: Vec<f32> = (0..kinds.len())
            .map(|k| now.amount(k) * now.ground_amount(&self.land, k))
            .collect();
        let whole = |parts: &mut BTreeMap<_, Part>| {
            parts.values_mut().for_each(|p| p.bare = true);
        };
        let Some(old) = self.plants.as_mut().filter(|p| p.id == now.id()) else {
            whole(&mut self.parts);
            self.plants = Some(Planted {
                id: now.id(),
                version: now.version(),
                plants: (**now).clone(),
                amounts,
            });
            return;
        };
        let grown = (0..kinds.len()).filter(solid).any(|k| {
            let away = (old.amounts[k] - amounts[k]).abs();
            away > AMOUNT_STEP || (away > 0.0 && (amounts[k] == 0.0 || amounts[k] == 1.0))
        });
        if grown {
            whole(&mut self.parts);
        } else if old.version == now.version() {
            return;
        } else if let Some(changed) = now.changed_since(old.version) {
            let wide = PART as f32 * self.land.spacing();
            for square in changed.iter().filter(|s| solid(&s.kind)) {
                for (at, part) in &mut self.parts {
                    let own = quasar_terrain::PlantSquare {
                        kind: square.kind,
                        from: [at.0 as f32 * wide, at.1 as f32 * wide],
                        to: [(at.0 + 1) as f32 * wide, (at.1 + 1) as f32 * wide],
                    };
                    part.bare |= own.touches(square);
                }
            }
        } else {
            whole(&mut self.parts);
        }
        old.version = now.version();
        old.plants = (**now).clone();
        if grown {
            old.amounts = amounts;
        }
    }

    /// Whether the ground under a point is higher than it, but not by so
    /// much that the point is in a cave below.
    fn reaches(&self, point: Vec3, below: f32) -> bool {
        let p = point - self.at;
        let ground = self.land.height(p.x, p.z);
        ground.is_some_and(|h| (0.0..=2.0 * below).contains(&(h - (p.y - below))))
    }
}

/// All landscapes.
#[derive(Default)]
pub(super) struct Lands(BTreeMap<Entity, Ground>);

impl Lands {
    pub fn is_needed(&self, world: &mut World) -> bool {
        !self.0.is_empty()
            || world
                .query_filtered::<(), With<TerrainLand>>()
                .iter(world)
                .next()
                .is_some()
    }

    /// All numbers of the world got smaller by `by`, those of the colliders
    /// too.
    pub fn shift(&mut self, by: Vec3) {
        for ground in self.0.values_mut() {
            ground.at -= by;
        }
    }

    pub fn follow(
        &mut self,
        world: &mut World,
        level: InLevel,
        sim: &mut PhysicsWorld,
        style: &Style,
        movers: &[Mover],
    ) {
        let mut query = world.query::<(
            Entity,
            &Terrain,
            &TerrainLand,
            &GlobalTransform,
            &InLevel,
            Option<(&Foliage, &TerrainPlants)>,
        )>();
        let here: BTreeMap<_, _> = query
            .iter(world)
            .filter(|(.., l, _)| **l == level)
            .filter(|(_, t, _, at, ..)| t.solid && at.translation().is_finite())
            .map(|(e, _, land, at, _, plants)| {
                let plants = plants.filter(|(f, _)| f.solid).map(|(_, p)| p);
                (e, (land, at.translation(), plants))
            })
            .collect();
        self.0.retain(|entity, ground| {
            let stays = here
                .get(entity)
                .is_some_and(|(land, at, _)| land.id() == ground.id && *at == ground.at);
            if !stays {
                ground.clear(sim);
            }
            stays
        });
        for (entity, (land, at, plants)) in here {
            let ground = self.0.entry(entity).or_insert_with(|| Ground {
                id: land.id(),
                version: land.version(),
                at,
                land: (**land).clone(),
                parts: BTreeMap::new(),
                plants: None,
            });
            if ground.version != land.version() {
                match land.changed_since(ground.version) {
                    Some(areas) => areas.iter().for_each(|a| ground.changed(a)),
                    None => ground
                        .parts
                        .values_mut()
                        .for_each(|p| (p.stale, p.bare) = (true, true)),
                }
                ground.version = land.version();
                ground.land = (**land).clone();
            }
            ground.plant(plants);
            ground.build(entity, sim, style, movers);
        }
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.0.contains_key(&entity)
    }

    pub fn cast_ray(
        &self,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        wanted: &dyn Fn(Entity) -> bool,
    ) -> Option<RayHit> {
        if !from.is_finite() || !direction.is_finite() || distance.is_nan() {
            return None;
        }
        let distance = distance.min(1e5);
        let grounds = self.0.iter().filter(|(e, _)| wanted(**e));
        grounds
            .filter_map(|(entity, ground)| {
                let from = from - ground.at;
                let hit = ground.land.cast_ray(from, direction, distance);
                let near = hit.map_or(distance, |h| h.distance);
                let plants = ground.plants.as_ref().map(|p| &p.plants);
                let trunk = plants
                    .and_then(|p| p.cast_ray(&ground.land, from, direction, near.min(TRUNKS)));
                let (distance, point, normal) = match (trunk, hit) {
                    (Some((plant, t)), _) => {
                        let point = from + direction.normalize_or(Vec3::NEG_Y) * t;
                        let side = plant.turn.inverse() * (point - plant.at);
                        let side = Vec3::new(side.x, 0.0, side.z).normalize_or(Vec3::Y);
                        (t, point, plant.turn * side)
                    }
                    (None, Some(hit)) => (hit.distance, hit.point, hit.normal),
                    (None, None) => return None,
                };
                Some(RayHit {
                    entity: *entity,
                    collider: *entity,
                    distance,
                    point: point + ground.at,
                    normal,
                })
            })
            .min_by(|a, b| a.distance.total_cmp(&b.distance))
    }

    pub fn within(&self, center: Vec3, radius: f32) -> impl Iterator<Item = Entity> + '_ {
        self.0
            .iter()
            .filter(move |(_, g)| {
                g.reaches(center, radius) || g.trunk_in(center, Vec3::ZERO, Quat::IDENTITY, radius)
            })
            .map(|(e, _)| *e)
    }

    pub fn within_box(
        &self,
        center: Vec3,
        half: Vec3,
        turn: Quat,
    ) -> impl Iterator<Item = Entity> + '_ {
        let corners = (0..8).map(move |i| {
            let sign = |bit: u32| if i >> bit & 1 == 0 { -1.0 } else { 1.0 };
            center + turn * (half * Vec3::new(sign(0), sign(1), sign(2)))
        });
        let lowest = corners.min_by(|a, b| a.y.total_cmp(&b.y)).unwrap_or(center);
        let (point, below) = ((lowest + center) / 2.0, (center.y - lowest.y) / 2.0);
        self.0
            .iter()
            .filter(move |(_, g)| {
                g.reaches(point, below)
                    || g.reaches(center, center.y - lowest.y)
                    || g.trunk_in(center, half, turn, 0.0)
            })
            .map(|(e, _)| *e)
    }
}
