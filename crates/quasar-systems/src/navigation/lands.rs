//! Tells the crowd of a level about its landscapes.
use crate::foliage::{Foliage, TerrainPlants};
use crate::terrain::TerrainLand;
use quasar_components::{GlobalTransform, InLevel, Terrain};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_nav::crowd::{Areas, Crowd, Landscape};
use std::collections::BTreeMap;

/// How much an amount of plants may change before agents look at them anew.
const AMOUNT_STEP: f32 = 0.02;

/// The collision layers of a [`Collider`](crate::physics::Collider) with
/// nothing set, which landscapes have.
const LAYERS: [u32; 2] = [1, u32::MAX];

/// A landscape as the crowd knows it.
#[derive(Clone, PartialEq)]
struct Known {
    land: u64,
    version: u64,
    at: Vec3,
    /// Their id, their version, and how much there is of each kind.
    plants: Option<(u64, u64, Vec<f32>)>,
}

impl Known {
    fn new(land: &TerrainLand, at: Vec3, plants: Option<&TerrainPlants>) -> Self {
        let plants = plants.map(|p| {
            let kinds = 0..p.kinds().plants.len();
            let amounts = kinds.map(|k| p.amount(k) * p.ground_amount(land, k));
            (p.id(), p.version(), amounts.collect())
        });
        Self {
            land: land.id(),
            version: land.version(),
            at,
            plants,
        }
    }

    /// Where it changed since `self`, or `None` for everywhere.
    fn changed(
        &self,
        now: &Self,
        land: &TerrainLand,
        plants: Option<&TerrainPlants>,
    ) -> Option<Areas> {
        if (self.land, self.at) != (now.land, now.at) {
            return None;
        }
        let place = |[x, z]: [f32; 2]| [x + self.at.x, z + self.at.z];
        let mut areas = Areas::new();
        for area in land.changed_since(self.version)? {
            let area = area.grown(1);
            let point = |(i, j): (i32, i32)| [i as f32, j as f32].map(|v| v * land.spacing());
            areas.push([place(point(area.from)), place(point(area.to))]);
        }
        match (&self.plants, &now.plants, plants) {
            (Some((id, version, amounts)), Some((now_id, _, now)), Some(plants))
                if id == now_id =>
            {
                let solid = |kind: usize| plants.kinds().plants[kind].trunk[0] > 0.0;
                let grown = amounts.iter().zip(now).enumerate().any(|(kind, (a, b))| {
                    solid(kind) && a != b && ((a - b).abs() > AMOUNT_STEP || *b == 0.0 || *b == 1.0)
                });
                if grown {
                    return None;
                }
                let squares = plants.changed_since(*version)?.iter();
                let squares = squares.filter(|s| solid(s.kind));
                areas.extend(squares.map(|s| [place(s.from), place(s.to)]));
            }
            (None, None, _) => {}
            _ => return None,
        }
        Some(areas)
    }
}

/// Those of one level.
#[derive(Default)]
pub(super) struct Lands(BTreeMap<Entity, Known>);

impl Lands {
    /// Forgets them, so that the crowd is told again.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Tells the crowd what is new since the last time.
    pub fn look(&mut self, world: &mut World, level: InLevel, crowd: &mut Crowd<Entity>) {
        let mut lands = world.query::<(
            Entity,
            &Terrain,
            &TerrainLand,
            &GlobalTransform,
            &InLevel,
            Option<(&Foliage, &TerrainPlants)>,
        )>();
        let mut before = std::mem::take(&mut self.0);
        for (entity, terrain, land, at, own, plants) in lands.iter(world) {
            let at = at.translation();
            if *own != level || !terrain.solid || !at.is_finite() {
                continue;
            }
            let plants = plants.filter(|(f, _)| f.solid).map(|(_, p)| p);
            let mut now = Known::new(land, at, plants);
            let old = before.remove(&entity);
            let changed = old.as_ref().and_then(|o| o.changed(&now, land, plants));
            if old.as_ref() != Some(&now) {
                // What grows slowly adds up until it counts.
                if changed.is_some()
                    && let (Some(now), Some(old)) = (&mut now.plants, old.and_then(|o| o.plants))
                {
                    now.2 = old.2;
                }
                if changed.as_ref().is_none_or(|areas| !areas.is_empty()) {
                    let land = Landscape {
                        land: (**land).clone(),
                        plants: plants.map(|p| (**p).clone()),
                        at,
                        layers: LAYERS,
                    };
                    crowd.put_land(entity.to_bits(), land, changed);
                }
            }
            self.0.insert(entity, now);
        }
        for gone in before.into_keys() {
            crowd.remove_land(gone.to_bits());
        }
    }
}
