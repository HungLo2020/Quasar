//! A brush for blocks. [`sculpt`] works out what a stroke changes; it knows
//! nothing of where the blocks are kept, so it works on worlds,
//! [structures](crate::structure) and anything else.
//!
//! ```
//! use quasar_math::{IVec3, Vec3};
//! use quasar_voxel_world::sculpt::{Brush, Mode, sculpt};
//!
//! let ground = |cell: IVec3| (cell.y < 0).then_some("grass");
//! let brush = Brush { radius: 1.0, ..Brush::default() };
//! let hill = sculpt(&brush, &[Vec3::new(0.5, 0.5, 0.5)], Some("stone"), ground);
//! // The cell in the middle, and those next to it that were empty.
//! assert_eq!(hill.len(), 6);
//!
//! let paint = Brush { mode: Mode::Paint, ..brush };
//! let painted = sculpt(&paint, &[Vec3::new(0.5, 0.5, 0.5)], Some("stone"), ground);
//! assert_eq!(painted, [(IVec3::new(0, -1, 0), Some("stone"))]);
//! ```
use quasar_math::{IVec3, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The largest radius of a [`Brush`].
pub const MAX_RADIUS: f32 = 32.0;

/// What a [`Brush`] does to the cells in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Fills empty cells.
    #[default]
    Add,
    /// Empties cells.
    Remove,
    /// Changes the block of cells that have one.
    Paint,
    /// Takes away what sticks out and fills what is hollow.
    Smooth,
}

/// A brush: a ball, or a box.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brush {
    pub mode: Mode,
    /// In blocks, from 0.5 to [`MAX_RADIUS`].
    pub radius: f32,
    /// A box instead of a ball.
    pub cube: bool,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            mode: Mode::Add,
            radius: 2.0,
            cube: false,
        }
    }
}

impl Brush {
    /// The first and last cell that a stamp at `center` may change.
    pub fn reach(&self, center: Vec3) -> (IVec3, IVec3) {
        let r = self.radius.clamp(0.5, MAX_RADIUS);
        (
            (center - r).floor().as_ivec3(),
            (center + r).ceil().as_ivec3(),
        )
    }

    fn covers(&self, from_center: Vec3) -> bool {
        let r = self.radius.clamp(0.5, MAX_RADIUS);
        if self.cube {
            from_center.abs().max_element() <= r
        } else {
            from_center.length_squared() <= r * r
        }
    }
}

/// The cells a stroke of `brush` changes and what is in them then, in order.
///
/// `get` tells what is in a cell, `None` for nothing. Each stamp of the
/// stroke sees the blocks as they were before it, so the order of `centers`
/// makes no difference. `block` is what [`Mode::Add`] and [`Mode::Paint`]
/// put there.
pub fn sculpt<T: Copy + Ord>(
    brush: &Brush,
    centers: &[Vec3],
    block: Option<T>,
    get: impl Fn(IVec3) -> Option<T>,
) -> Vec<(IVec3, Option<T>)> {
    let mut seen: BTreeMap<[i32; 3], Option<Option<T>>> = BTreeMap::new();
    for center in centers {
        let (lo, hi) = brush.reach(*center);
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    let cell = IVec3::new(x, y, z);
                    if !brush.covers(cell.as_vec3() + 0.5 - *center) {
                        continue;
                    }
                    seen.entry(cell.to_array()).or_insert_with(|| {
                        let now = get(cell);
                        match brush.mode {
                            Mode::Add => (now.is_none() && block.is_some()).then_some(block),
                            Mode::Remove => now.is_some().then_some(None),
                            Mode::Paint => {
                                (now.is_some() && block.is_some() && now != block).then_some(block)
                            }
                            Mode::Smooth => smoothed(now, cell, &get),
                        }
                    });
                }
            }
        }
    }
    let changed = |(cell, new): ([i32; 3], Option<_>)| Some((IVec3::from(cell), new?));
    seen.into_iter().filter_map(changed).collect()
}

/// Filled cells with fewer than 9 filled cells among the 26 around them
/// become empty, and empty ones with at least 18 take the most common block
/// of those.
fn smoothed<T: Copy + Ord>(
    now: Option<T>,
    cell: IVec3,
    get: &impl Fn(IVec3) -> Option<T>,
) -> Option<Option<T>> {
    let mut around = Vec::with_capacity(26);
    for i in (0..27).filter(|i| *i != 13) {
        let side = IVec3::new(i / 9, i / 3 % 3, i % 3) - 1;
        around.extend(get(cell + side));
    }
    match now {
        Some(_) if around.len() < 9 => Some(None),
        None if around.len() >= 18 => {
            around.sort_unstable();
            let groups = around.chunk_by(|a, b| a == b);
            // The first of the largest.
            let best = groups.rev().max_by_key(|g| g.len())?;
            Some(Some(best[0]))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stroke_is_the_same_in_any_order() {
        let bumpy = |c: IVec3| (c.y < (c.x * 7 + c.z * 5) % 3).then_some((c.x & 1) as u16);
        let path = [Vec3::new(0.5, 0.0, 0.0), Vec3::new(3.0, 1.0, 0.5)];
        let back = [path[1], path[0]];
        for mode in [Mode::Add, Mode::Remove, Mode::Paint, Mode::Smooth] {
            let brush = Brush {
                mode,
                radius: 3.0,
                cube: mode == Mode::Smooth,
            };
            let there = sculpt(&brush, &path, Some(1), bumpy);
            assert!(!there.is_empty(), "{mode:?}");
            assert_eq!(there, sculpt(&brush, &back, Some(1), bumpy), "{mode:?}");
        }
    }

    #[test]
    fn smoothing_takes_the_most_common_block_and_the_first_of_equals() {
        let around = |c: IVec3| (c != IVec3::ZERO).then_some(if c.x > 0 { "b" } else { "a" });
        assert_eq!(smoothed(None, IVec3::ZERO, &around), Some(Some("a")));
        let half = |c: IVec3| {
            let n = c.x + 3 * c.y + 9 * c.z;
            (n != 0).then_some(if n > 0 { "b" } else { "a" })
        };
        assert_eq!(smoothed(None, IVec3::ZERO, &half), Some(Some("a")));
        assert_eq!(smoothed(Some("c"), IVec3::ZERO, &|_| None), Some(None));
    }
}
