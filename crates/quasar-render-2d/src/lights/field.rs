//! How light spreads through tiles, worked out on the CPU for the part of
//! them that can be seen.
use quasar_math::{Affine2, Affine3A, Mat4, Vec2, Vec3};
use std::collections::BTreeMap;

/// How many open tiles' worth of light a solid tile takes.
const SOLID_COST: f32 = 3.5;
const DIAGONAL: f32 = std::f32::consts::SQRT_2;
/// Most tiles that are lit, along each side.
pub(super) const MAX_TILES: i32 = 384;
/// Tiles around the view whose light can shine into it.
pub(super) const MARGIN: i32 = 24;

/// Some of a world's tiles: left, top, and one past the right and bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Region {
    pub least: [i32; 2],
    pub most: [i32; 2],
}

impl Region {
    /// The tiles that can be seen or whose light can. `to_clip` leads from
    /// the world to the screen and `into` from the world into tiles, where
    /// each tile is 1 wide and high. `None` if the camera doesn't look at them.
    /// It has 24 tiles more than the view on each side, but no more than 384
    /// from one side to the other: around the middle, if the view is larger.
    pub fn seen(to_clip: Mat4, into: Affine3A) -> Option<Self> {
        let back = Mat4::from(into) * to_clip.inverse();
        let mut least = Vec2::INFINITY;
        let mut most = Vec2::NEG_INFINITY;
        for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            // Where the line of sight meets the plane of the map.
            let near = back.project_point3(Vec3::new(x, y, 0.0));
            let far = back.project_point3(Vec3::new(x, y, 1.0));
            let part = near.z / (near.z - far.z);
            let at = near + (far - near) * part;
            if !at.is_finite() || !(0.0..=1.0).contains(&part) {
                return None;
            }
            least = least.min(at.truncate());
            most = most.max(at.truncate());
        }
        // In steps, so that not every move of the camera changes it.
        let step = 8.0;
        let ends = [0, 1].map(|i| {
            let from = (least[i] / step).floor() * step;
            let to = (most[i] / step).ceil() * step;
            let from = (from.clamp(-1e9, 1e9) as i32).saturating_sub(MARGIN);
            let to = (to.clamp(-1e9, 1e9) as i32).saturating_add(MARGIN);
            let extra = (to - from - MAX_TILES).max(0) / 2;
            [from + extra, to - extra]
        });
        Some(Self {
            least: ends.map(|e| e[0]),
            most: ends.map(|e| e[1]),
        })
    }

    pub fn size(&self) -> [usize; 2] {
        [0, 1].map(|i| (self.most[i] - self.least[i]).max(0) as usize)
    }

    fn overlap(&self, other: &Self) -> Self {
        let least = [0, 1].map(|i| self.least[i].max(other.least[i]));
        let most = [0, 1].map(|i| self.most[i].min(other.most[i]).max(least[i]));
        Self { least, most }
    }
}

/// What a tile does to light. The default is an open place.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TileLight {
    /// What it gives off, as linear RGB.
    pub light: [f32; 3],
    /// Keeps the sky out, as a wall in the background does.
    pub covers: bool,
    /// Takes away much of the light that enters it, and throws shadows.
    pub solid: bool,
}

/// A part of a world of tiles as light sees it.
///
/// A game reads its tiles into it with [`read`](Self::read), for the
/// [`Region`] that can be seen, and only when that or a tile in it changed.
#[derive(Default)]
pub struct LightTiles {
    region: Region,
    /// What it takes to go into each place, in tiles.
    cost: Vec<f32>,
    /// Places that give off light, and how much.
    lit: Vec<(usize, [f32; 3])>,
    /// Places that nothing covers.
    open: Vec<bool>,
    /// Daylight and the light of tiles, and what it was worked out for.
    glow: Vec<[f32; 4]>,
    glow_of: Option<([f32; 3], i32, f32)>,
}

/// Takes the tiles of a [`LightTiles`].
pub struct TileReader<'a> {
    region: Region,
    wide: usize,
    cost: &'a mut [f32],
    open: &'a mut [bool],
    light: BTreeMap<usize, [f32; 3]>,
}

impl TileReader<'_> {
    /// Adds the tile at `x`, `y` to what is there already: worlds can have
    /// several layers. Tiles outside of the region are left out.
    #[inline]
    pub fn add(&mut self, x: i32, y: i32, tile: TileLight) {
        let Region { least, most } = self.region;
        if x < least[0] || y < least[1] || x >= most[0] || y >= most[1] {
            return;
        }
        let i = (y - least[1]) as usize * self.wide + (x - least[0]) as usize;
        self.open[i] &= !tile.covers;
        if tile.solid {
            self.cost[i] = SOLID_COST;
        }
        if tile.light != [0.0; 3] {
            let sum = self.light.entry(i).or_default();
            *sum = [0, 1, 2].map(|c| sum[c].max(tile.light[c]));
        }
    }
}

impl LightTiles {
    /// The part of the world that was read last.
    pub fn region(&self) -> Region {
        self.region
    }

    /// Forgets the tiles and reads those of `region`: `tiles` adds each one
    /// that isn't an open place. Returns whether that makes a difference to
    /// the light.
    pub fn read(&mut self, region: Region, tiles: impl FnOnce(&mut TileReader<'_>)) -> bool {
        let moved = std::mem::replace(&mut self.region, region) != region;
        let [wide, high] = region.size();
        let cost = std::mem::replace(&mut self.cost, vec![1.0; wide * high]);
        let open = std::mem::replace(&mut self.open, vec![true; wide * high]);
        let mut reader = TileReader {
            region,
            wide,
            cost: &mut self.cost,
            open: &mut self.open,
            light: BTreeMap::new(),
        };
        tiles(&mut reader);
        let light = reader.light.into_iter().collect();
        let lit = std::mem::replace(&mut self.lit, light);
        // Often only something moved that light doesn't care for.
        let changed = moved || cost != self.cost || open != self.open || lit != self.lit;
        if changed {
            self.glow_of = None;
        }
        changed
    }

    /// The light of the sky and of the tiles in every place, row by row. The
    /// sky is seen down to the row `deepest`; what light is left after
    /// `reach` open tiles is too little to see.
    pub(super) fn glow(&mut self, sky: [f32; 3], deepest: i32, reach: f32) -> &[[f32; 4]] {
        let glow_of = Some((sky, deepest, reach));
        if self.glow_of != glow_of {
            let mut glow = std::mem::take(&mut self.glow);
            self.spread_glow(sky, deepest, reach, &mut glow);
            self.glow = glow;
            self.glow_of = glow_of;
        }
        &self.glow
    }

    /// Whether light can't pass a place.
    pub(super) fn stops(&self, x: i32, y: i32) -> bool {
        let [wide, high] = self.region.size();
        let (x, y) = (x - self.region.least[0], y - self.region.least[1]);
        x >= 0
            && y >= 0
            && (x as usize) < wide
            && (y as usize) < high
            && self.cost[y as usize * wide + x as usize] > 1.0
    }

    fn spread_glow(&self, sky: [f32; 3], deepest: i32, reach: f32, out: &mut Vec<[f32; 4]>) {
        let [wide, high] = self.region.size();
        out.clear();
        out.resize(wide * high, [0.0; 4]);
        let sky = sky.map(|v| v.max(0.0));
        let rows = (deepest.saturating_sub(self.region.least[1])).clamp(0, high as i32) as usize;
        let mut any = !self.lit.is_empty();
        if sky != [0.0; 3] {
            for (place, _) in out[..rows * wide]
                .iter_mut()
                .zip(&self.open)
                .filter(|p| *p.1)
            {
                *place = [sky[0], sky[1], sky[2], 0.0];
                any = true;
            }
        }
        for &(i, light) in &self.lit {
            out[i] = [0, 1, 2, 3].map(|c| out[i][c].max(*light.get(c).unwrap_or(&0.0)));
        }
        if !any {
            return;
        }
        let keep = 0.05f32.powf(1.0 / reach.max(0.5));
        let factors = |cost: f32| [keep.powf(cost), keep.powf(cost * DIAGONAL)];
        let [open, solid] = [factors(1.0), factors(SOLID_COST)];
        let cost = &self.cost;
        sweep(wide, high, |i, from, diagonal| {
            let by = if cost[i] > 1.0 { solid } else { open }[usize::from(diagonal)];
            let (old, other) = (out[i], out[from]);
            let new: [f32; 4] = std::array::from_fn(|c| old[c].max(other[c] * by));
            out[i] = new;
            // Too little to see is not worth another round.
            (0..3).any(|c| new[c] > old[c] + 2e-3)
        });
    }

    /// Adds a light at `at` (in tiles) that goes around walls, as far as
    /// `range` tiles, to `out`, which is as large as the region.
    pub(super) fn spread(&self, at: [f32; 2], range: f32, light: [f32; 3], out: &mut [[f32; 4]]) {
        let reach = range.ceil() as i32 + 1;
        let middle = at.map(|v| v.floor() as i32);
        let window = self.region.overlap(&Region {
            least: middle.map(|v| v - reach),
            most: middle.map(|v| v + reach + 1),
        });
        let [wide, high] = window.size();
        let across = self.region.size()[0];
        if wide * high == 0 || range <= 0.0 {
            return;
        }
        let place = |x: usize, y: usize| {
            let row = (window.least[1] - self.region.least[1]) as usize + y;
            row * across + (window.least[0] - self.region.least[0]) as usize + x
        };
        let mut far = vec![f32::INFINITY; wide * high];
        let cost: Vec<f32> = (0..high)
            .flat_map(|y| {
                let start = place(0, y);
                self.cost[start..start + wide].iter().copied()
            })
            .collect();
        // The way there if there were no walls, to tell how much longer they
        // make it.
        let mut starts = Vec::with_capacity(9);
        // From the light itself to the places beside it, so that a light
        // that moves does so smoothly.
        for (x, y) in (-1..=1).flat_map(|y| (-1..=1).map(move |x| (middle[0] + x, middle[1] + y))) {
            let (wx, wy) = (x - window.least[0], y - window.least[1]);
            if wx < 0 || wy < 0 || wx as usize >= wide || wy as usize >= high {
                continue;
            }
            let i = wy as usize * wide + wx as usize;
            let away = (x as f32 + 0.5 - at[0]).hypot(y as f32 + 0.5 - at[1]);
            starts.push((x, y, away));
            far[i] = away * if [x, y] == middle { 1.0 } else { cost[i] };
        }
        sweep(wide, high, |i, from, diagonal| {
            let step = cost[i] * if diagonal { DIAGONAL } else { 1.0 };
            let new = far[from] + step;
            let nearer = new < far[i] - 1e-3;
            if nearer {
                far[i] = new;
            }
            nearer && new < range * 1.1
        });
        for y in 0..high {
            let start = place(0, y);
            let row = out[start..start + wide].iter_mut().zip(&far[y * wide..]);
            for (x, (out, far)) in row.enumerate() {
                if *far >= range * 1.1 {
                    continue;
                }
                // Steps to the side and across make an eight-sided light;
                // this makes it round.
                let (x, y) = (window.least[0] + x as i32, window.least[1] + y as i32);
                let open = starts.iter().map(|&(sx, sy, away)| {
                    let (dx, dy) = ((x - sx).abs() as f32, (y - sy).abs() as f32);
                    away + dx.max(dy) + dx.min(dy) * (DIAGONAL - 1.0)
                });
                let open = open.fold(f32::INFINITY, f32::min).max(1e-3);
                let straight = (x as f32 + 0.5 - at[0]).hypot(y as f32 + 0.5 - at[1]);
                let by = fade(straight * (far / open).max(1.0) / range);
                for (sum, light) in out.iter_mut().zip(light) {
                    *sum += light * by;
                }
            }
        }
    }
}

/// How much of a light is left at a part of its range.
pub(super) fn fade(part: f32) -> f32 {
    let left = (1.0 - part * part).clamp(0.0, 1.0);
    if part.is_finite() { left * left } else { 0.0 }
}

/// Goes over a field to and fro until nothing changes. `step(to, from,
/// diagonal)` brings what is in a place to the one beside it.
fn sweep(wide: usize, high: usize, mut step: impl FnMut(usize, usize, bool) -> bool) {
    // Every round gets around one more corner, near enough.
    for _ in 0..12 {
        let mut changed = false;
        for y in 0..high {
            for x in 0..wide {
                let i = y * wide + x;
                if x > 0 {
                    changed |= step(i, i - 1, false);
                }
                if y > 0 {
                    changed |= step(i, i - wide, false);
                    if x > 0 {
                        changed |= step(i, i - wide - 1, true);
                    }
                    if x + 1 < wide {
                        changed |= step(i, i - wide + 1, true);
                    }
                }
            }
            for x in (0..wide.saturating_sub(1)).rev() {
                changed |= step(y * wide + x, y * wide + x + 1, false);
            }
        }
        for y in (0..high).rev() {
            for x in (0..wide).rev() {
                let i = y * wide + x;
                if x + 1 < wide {
                    changed |= step(i, i + 1, false);
                }
                if y + 1 < high {
                    changed |= step(i, i + wide, false);
                    if x > 0 {
                        changed |= step(i, i + wide - 1, true);
                    }
                    if x + 1 < wide {
                        changed |= step(i, i + wide + 1, true);
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
}

/// A box that throws a shadow, as a way from the world into it, where it
/// goes from -0.5 to 0.5.
pub(super) type Blocker = Affine2;

/// How far light gets from `at` in the direction `toward`, both in the
/// world, before a tile or a box stops it.
pub(super) fn ray(
    at: Vec2,
    toward: Vec2,
    range: f32,
    tiles: Option<(&LightTiles, Affine2)>,
    boxes: &[Blocker],
) -> f32 {
    let mut far = range;
    for into in boxes {
        let (p, d) = (into.transform_point2(at), into.transform_vector2(toward));
        if p.abs().max_element() < 0.5 {
            // A lamp doesn't stand in its own way.
            continue;
        }
        let (a, b) = ((-0.5 - p) / d, (0.5 - p) / d);
        let (near, beyond) = (a.min(b).max_element(), a.max(b).min_element());
        if near <= beyond && beyond > 0.0 && near < far {
            far = near.max(0.0);
        }
    }
    let Some((cells, into)) = tiles else {
        return far;
    };
    let (p, d) = (into.transform_point2(at), into.transform_vector2(toward));
    let mut tile = [p.x.floor() as i32, p.y.floor() as i32];
    let side = |v: f32| if v > 0.0 { 1 } else { -1 };
    let step = [side(d.x), side(d.y)];
    // How far it is to the next edge between tiles, and from one to the
    // next, along X and Y.
    let next = |p: f32, d: f32| {
        let edge = if d > 0.0 {
            p.floor() + 1.0 - p
        } else {
            p - p.floor()
        };
        if d == 0.0 {
            f32::INFINITY
        } else {
            edge / d.abs()
        }
    };
    let mut edge = [next(p.x, d.x), next(p.y, d.y)];
    let every = [1.0 / d.x.abs(), 1.0 / d.y.abs()];
    // From inside a wall it first has to get out.
    let mut inside = cells.stops(tile[0], tile[1]);
    loop {
        let i = usize::from(edge[1] < edge[0]);
        let gone = edge[i];
        if gone >= far {
            return far;
        }
        tile[i] += step[i];
        edge[i] += every[i];
        match cells.stops(tile[0], tile[1]) {
            true if !inside => return gone,
            true => {}
            false => inside = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOLID: TileLight = TileLight {
        light: [0.0; 3],
        covers: true,
        solid: true,
    };
    const WALL: TileLight = TileLight {
        solid: false,
        ..SOLID
    };

    /// `#` is a solid tile, `w` a wall behind, `*` lava, anything else is
    /// open.
    fn cells(rows: &[&str]) -> LightTiles {
        let region = Region {
            least: [0, 0],
            most: [rows[0].len() as i32, rows.len() as i32],
        };
        let mut tiles = LightTiles::default();
        let read = |reader: &mut TileReader<'_>| {
            for (y, row) in (0..).zip(rows) {
                for (x, tile) in (0..).zip(row.bytes()) {
                    let tile = match tile {
                        b'#' => SOLID,
                        b'w' => WALL,
                        b'*' => TileLight {
                            light: [0.5, 0.0, 0.0],
                            ..WALL
                        },
                        _ => continue,
                    };
                    reader.add(x, y, tile);
                }
            }
        };
        assert!(tiles.read(region, read) && !tiles.read(region, read));
        tiles
    }

    #[test]
    fn layers_add_up_and_tiles_outside_are_left_out() {
        let mut tiles = LightTiles::default();
        let region = Region {
            least: [-2, 5],
            most: [0, 7],
        };
        let lamp = |light| TileLight {
            light,
            ..Default::default()
        };
        assert!(tiles.read(region, |r| {
            r.add(-1, 5, WALL);
            r.add(-1, 5, lamp([0.5, 0.0, 0.1]));
            r.add(-1, 5, lamp([0.2, 0.3, 0.0]));
            for (x, y) in [(-3, 5), (0, 5), (-1, 4), (-1, 7)] {
                r.add(x, y, SOLID);
            }
        }));
        assert_eq!(tiles.open, [true, false, true, true]);
        assert_eq!(tiles.cost, [1.0; 4]);
        assert_eq!(tiles.lit, [(1, [0.5, 0.3, 0.1])]);
    }

    #[test]
    fn daylight_falls_where_nothing_is_and_shines_a_little_way_in() {
        let mut cells = cells(&["......", "###w##", "###w##", "###w##", "......"]);
        let out = cells.glow([1.0; 3], 100, 8.0).to_vec();
        let at = |x: usize, y: usize| out[y * 6 + x][0];
        assert_eq!((at(0, 0), at(5, 4)), (1.0, 1.0));
        assert!(at(3, 1) > at(3, 2) && at(3, 2) > 0.3, "{}", at(3, 2));
        assert!(at(0, 1) < at(3, 1) && at(0, 1) > 0.0);
        // Underground.
        let out = cells.glow([1.0; 3], 4, 8.0).to_vec();
        assert!(out[4 * 6][0] < 0.5);
    }

    #[test]
    fn tiles_can_give_light() {
        let mut cells = cells(&["wwwww", "ww*ww", "wwwww"]);
        let out = cells.glow([1.0; 3], 100, 8.0).to_vec();
        assert_eq!(out[7][..3], [0.5, 0.0, 0.0]);
        assert!(out[6][0] > 0.3 && out[6][0] < 0.5 && out[5][0] < out[6][0]);
    }

    #[test]
    fn light_goes_around_a_wall_but_not_through_it() {
        let cells = cells(&[
            "wwwwwww", "wwwwwww", "www#www", "www#www", "www#www", "www#www", "www#www",
        ]);
        let mut out = vec![[0.0; 4]; 49];
        cells.spread([1.5, 5.5], 9.0, [1.0, 0.5, 0.0], &mut out);
        let at = |x: usize, y: usize| out[y * 7 + x][0];
        assert_eq!(at(1, 5), 1.0);
        assert_eq!(out[5 * 7 + 1][1], 0.5);
        assert!(at(1, 1) > 0.6);
        assert!(at(5, 5) > 0.0 && at(5, 5) < 0.5 * fade(4.0 / 9.0));
        // The same light once more doubles it.
        let before = at(2, 2);
        cells.spread([1.5, 5.5], 9.0, [1.0, 0.5, 0.0], &mut out);
        assert!((out[2 * 7 + 2][0] - before * 2.0).abs() < 1e-5);
    }

    #[test]
    fn a_light_that_moves_a_little_changes_a_little() {
        let row = "w".repeat(20);
        let cells = cells(&vec![row.as_str(); 20]);
        let light = |x: f32| {
            let mut out = vec![[0.0; 4]; 400];
            cells.spread([x, 10.3], 6.0, [1.0; 3], &mut out);
            out
        };
        let mut before = light(9.0);
        for i in 1..=40 {
            let now = light(9.0 + i as f32 * 0.05);
            let most = before.iter().zip(&now).map(|(a, b)| (a[0] - b[0]).abs());
            let most = most.fold(0.0, f32::max);
            assert!(most < 0.05, "{i}: {most}");
            before = now;
        }
    }

    #[test]
    fn rays_stop_at_tiles_and_boxes() {
        let cells = cells(&["......", "....#.", "......"]);
        // Tiles of 2 units, with Y up in the world.
        let into = Affine2::from_scale(Vec2::new(0.5, -0.5));
        let tiles = Some((&cells, into));
        let at = Vec2::new(1.0, -3.0);
        assert!((ray(at, Vec2::X, 20.0, tiles, &[]) - 7.0).abs() < 1e-4);
        assert_eq!(ray(at, Vec2::NEG_X, 20.0, tiles, &[]), 20.0);
        assert_eq!(ray(at, Vec2::X, 5.0, tiles, &[]), 5.0);
        // From inside the wall.
        assert_eq!(ray(Vec2::new(9.0, -3.0), Vec2::X, 20.0, tiles, &[]), 20.0);
        let crate_ =
            Affine2::from_scale_angle_translation(Vec2::splat(2.0), 0.3, Vec2::new(4.0, -3.0));
        let boxes = [crate_.inverse()];
        let far = ray(at, Vec2::X, 20.0, tiles, &boxes);
        assert!(far > 1.8 && far < 2.2, "{far}");
        assert_eq!(
            ray(Vec2::new(4.0, -3.0), Vec2::Y, 20.0, tiles, &boxes),
            20.0
        );
    }

    /// Prints what a large screen costs. Run with `--release --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "measures"]
    fn a_large_screen() {
        let rows: Vec<String> = (0..132)
            .map(|y| {
                let tile = |x: i32| {
                    let cave = ((x as f32 * 0.13).sin() + (y as f32 * 0.17).cos()) > -0.2;
                    if (x * 7 + y * 13) % 97 == 0 {
                        '*'
                    } else if cave {
                        'w'
                    } else {
                        '#'
                    }
                };
                (0..184).map(tile).collect()
            })
            .collect();
        let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
        let mut cells = cells(&rows);
        let start = std::time::Instant::now();
        for _ in 0..50 {
            cells.glow_of = None;
            cells.glow([1.0; 3], 20, 16.0);
        }
        let mut out = cells.glow.clone();
        println!("glow {:.3} ms", start.elapsed().as_secs_f64() * 20.0);
        let start = std::time::Instant::now();
        for i in 0..50 {
            cells.spread([90.5 + i as f32 * 0.1, 60.0], 12.0, [1.0; 3], &mut out);
        }
        println!("one torch {:.3} ms", start.elapsed().as_secs_f64() * 20.0);
    }

    #[test]
    fn the_region_is_what_the_camera_sees_and_a_margin() {
        let view = Mat4::from_translation(Vec3::new(-100.0, 50.0, -10.0));
        let projection = quasar_math::orthographic(-20.0, 20.0, -10.0, 10.0, 0.0, 100.0);
        let to_clip = projection.unwrap() * view;
        // Tiles of 2 units, Y down.
        let into = Affine3A::from_scale(Vec3::new(0.5, -0.5, 1.0));
        let region = Region::seen(to_clip, into).unwrap();
        assert_eq!(region.least, [40 - MARGIN, 16 - MARGIN]);
        assert_eq!(region.most, [64 + MARGIN, 32 + MARGIN]);
    }
}
