//! Seas, lakes and rivers that agents keep out of where they are deep.
use super::Areas;
use super::map::{Fit, Tile};
use quasar_outdoors::WaterSurface;
use std::sync::Arc;

/// How far water may rise, sink or drift before agents look at it anew.
const MOVED: f32 = 0.05;

/// The waters of a crowd, each with a number of its owner.
#[derive(Clone, Default)]
pub(super) struct Waters(Arc<Vec<(u64, WaterSurface)>>);

/// Whether nothing changed but the waves.
fn same(a: &WaterSurface, b: &WaterSurface) -> bool {
    let river = Arc::ptr_eq(&a.river, &b.river) || a.river == b.river;
    river
        && (a.half, a.depth) == (b.half, b.depth)
        && (a.place - b.place).abs().max_element() <= MOVED
}

fn area(of: &WaterSurface) -> [[f32; 2]; 2] {
    let middle = [of.place.x, of.place.z];
    if of.river.is_empty() {
        let half = of.half.map(|h| if h > 0.0 { h } else { f32::INFINITY });
        return [
            [middle[0] - half[0], middle[1] - half[1]],
            [middle[0] + half[0], middle[1] + half[1]],
        ];
    }
    let mut area = [[f32::INFINITY; 2], [f32::NEG_INFINITY; 2]];
    for point in of.river.iter() {
        let at = [point.at.x + middle[0], point.at.z + middle[1]];
        for i in 0..2 {
            area[0][i] = area[0][i].min(at[i] - point.width / 2.0);
            area[1][i] = area[1][i].max(at[i] + point.width / 2.0);
        }
    }
    area
}

impl Waters {
    /// Takes over all there are, and returns the areas that are not as they
    /// were.
    pub fn set<'a>(&mut self, now: impl IntoIterator<Item = (u64, &'a WaterSurface)>) -> Areas {
        let now: Vec<(u64, &WaterSurface)> = now.into_iter().collect();
        let find = |id: u64| now.iter().find(|(i, _)| *i == id).map(|(_, w)| *w);
        let mut changed = Areas::new();
        let mut kept = Vec::with_capacity(now.len());
        for (id, old) in self.0.iter() {
            match find(*id) {
                // The old one, or it could creep away unnoticed.
                Some(new) if same(old, new) => kept.push((*id, old.clone())),
                new => {
                    changed.push(area(old));
                    if let Some(new) = new {
                        changed.push(area(new));
                        kept.push((*id, new.clone()));
                    }
                }
            }
        }
        for (id, new) in now {
            if !self.0.iter().any(|(i, _)| *i == id) {
                changed.push(area(new));
                kept.push((id, new.clone()));
            }
        }
        if !changed.is_empty() {
            self.0 = Arc::new(kept);
        }
        changed
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Marks what is too deep for an agent in a tile.
    pub fn flood(&self, tile: &mut Tile, fit: &Fit, cell: f32, at: (i32, i32)) {
        let (least, most) = super::map::bounds(at, cell, 0.0);
        let near: Vec<&WaterSurface> = (self.0.iter().map(|(_, water)| water))
            .filter(|water| {
                let [from, to] = area(water);
                (0..2).all(|i| from[i] <= most[i] && to[i] >= least[i])
            })
            .collect();
        if !near.is_empty() {
            tile.flood(at, cell, |p| {
                near.iter().any(|water| water.still_depth(p) > fit.wade)
            });
        }
    }
}
