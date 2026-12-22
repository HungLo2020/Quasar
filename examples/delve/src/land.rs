//! Makes the world, one chunk at a time: hills with trees, caves, ore, lakes
//! of water and lava, and old mine shafts.
//!
//! Every tile follows from its place and the seed alone, so chunks can be
//! made in any order and on any thread.
use quasar::core::noise::{Fractal, Noise, hash2, unit_f32};
use quasar::prelude::*;

/// Where the ground is about.
const GROUND: i32 = 220;
/// There is a mine shaft in every stretch this wide.
const STRETCH: i32 = 512;
/// The lakes lie in boxes this big, one in each at most.
const LAKES: (i32, i32) = (96, 72);
/// Rows between the floors of a shaft.
const FLOOR: i32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Open,
    Grass,
    Dirt,
    Stone,
    Copper,
    Crystal,
    Deep,
    Water,
    Lava,
}

impl Tile {
    pub fn is_solid(self) -> bool {
        !matches!(self, Self::Open | Self::Water | Self::Lava)
    }
}

struct Lake {
    middle: (i32, i32),
    size: (f32, f32),
    lava: bool,
}

/// A shaft with a ladder, and a gallery at its end.
#[derive(Clone, Copy, Debug)]
pub struct Shaft {
    pub x: i32,
    pub top: i32,
    pub bottom: i32,
}

/// The whole world, as a function.
#[derive(Clone, Copy, Debug)]
pub struct Land {
    seed: u32,
    hills: Noise,
    caves: Noise,
    halls: Noise,
    ore: Noise,
    edges: Noise,
}

impl Land {
    pub fn new(seed: u64) -> Self {
        let noise = Noise::new(seed);
        Self {
            seed: seed as u32,
            hills: noise.derive(1),
            caves: noise.derive(2),
            halls: noise.derive(3),
            ore: noise.derive(4),
            edges: noise.derive(5),
        }
    }

    fn chance(&self, what: u32, x: i32, y: i32) -> f32 {
        unit_f32(hash2(self.seed ^ what.wrapping_mul(0x9e37_79b9), x, y))
    }

    fn hill(&self, x: i32) -> i32 {
        let high = self.hills.fbm2(x as f32, 0.5, Fractal::new(1.0 / 180.0, 4));
        GROUND + (high * 70.0) as i32
    }

    /// The shaft in the stretch that `x` is in.
    pub fn shaft(&self, x: i32) -> Shaft {
        let stretch = x.div_euclid(STRETCH);
        let x = stretch * STRETCH + 128;
        let floors = 6 + (self.chance(1, stretch, 0) * 10.0) as i32;
        let top = self.hill(x);
        Shaft {
            x,
            top,
            bottom: top + floors * FLOOR,
        }
    }

    /// The row of the grass.
    pub fn surface(&self, x: i32) -> i32 {
        let shaft = self.shaft(x);
        if (x - shaft.x).abs() < 7 {
            return shaft.top;
        }
        self.hill(x)
    }

    fn lake(&self, x: i32, y: i32) -> Option<Lake> {
        let (w, h) = LAKES;
        let (cx, cy) = (x.div_euclid(w), y.div_euclid(h));
        if self.chance(2, cx, cy) > 0.5 {
            return None;
        }
        // Small enough to stay in its box, shore and all.
        let part = |what, least: i32, most: i32| {
            least + (self.chance(what, cx, cy) * (most - least) as f32) as i32
        };
        let middle = (cx * w + part(3, 24, 72), cy * h + part(4, 13, 59));
        let shaft = self.shaft(middle.0);
        let near = (middle.0 - shaft.x).abs() < 56 && middle.1 < shaft.bottom + 24;
        if near || middle.1 < self.surface(middle.0) + 40 {
            return None;
        }
        Some(Lake {
            middle,
            size: (part(5, 8, 20) as f32, part(6, 5, 9) as f32),
            lava: self.chance(7, cx, cy) < (middle.1 - 700) as f32 / 900.0,
        })
    }

    /// What is at a place, trees and mines aside. `surface` is that of its
    /// column.
    pub fn tile(&self, x: i32, y: i32, surface: i32) -> Tile {
        if y < surface {
            return Tile::Open;
        }
        let (fx, fy) = (x as f32, y as f32);
        let down = y - surface;
        let mut shore = false;
        if down > 20
            && let Some(lake) = self.lake(x, y)
        {
            let (dx, dy) = (x - lake.middle.0, y - lake.middle.1);
            let away = |more: f32| {
                (dx as f32 / (lake.size.0 + more)).powi(2)
                    + (dy as f32 / (lake.size.1 + more)).powi(2)
            };
            if away(0.0) <= 1.0 {
                return match (dy >= 0, lake.lava) {
                    (false, _) => Tile::Open,
                    (true, false) => Tile::Water,
                    (true, true) => Tile::Lava,
                };
            }
            // No cave lets the lake run out.
            shore = dy >= 0 && away(3.0) <= 1.0;
        }
        if !shore {
            // Winding tunnels, narrow near the top, and halls deeper down.
            let wind = self.caves.fbm2(fx / 46.0, fy / 30.0, Fractal::new(1.0, 3));
            let width = 0.035 + 0.05 * (down as f32 / 120.0).min(1.0);
            let tunnel = wind.abs() < width && (down > 7 || self.chance(8, x >> 6, 0) < 0.3);
            let hall =
                down > 40 && self.halls.fbm2(fx / 70.0, fy / 38.0, Fractal::new(1.0, 2)) > 0.34;
            if tunnel || hall {
                return Tile::Open;
            }
        }
        let rough = (self.edges.perlin2(fx / 9.0, fy / 9.0) * 14.0) as i32;
        if down == 0 {
            Tile::Grass
        } else if down < 18 + rough {
            Tile::Dirt
        } else {
            let ore = self.ore.perlin2(fx / 6.3, fy / 6.3);
            if ore > 0.66 {
                Tile::Copper
            } else if ore < -0.68 && down > 40 {
                Tile::Crystal
            } else if y > 1500 + rough * 3 {
                Tile::Deep
            } else {
                Tile::Stone
            }
        }
    }
}

/// The generator that the scene calls `delve`.
pub fn delve(world: &TileWorld) -> impl TileGenerator + use<> {
    let land = Land::new(world.seed);
    move |chunk: &mut TileChunk| fill(&land, chunk)
}

fn fill(land: &Land, chunk: &mut TileChunk) {
    let layer = |name| chunk.layer(name).expect("the map's layers");
    let (walls, things, blocks) = (layer("walls"), layer("things"), layer("blocks"));
    let terrain = |name| chunk.terrain(name).expect("the map's terrains");
    let solid = ["grass", "dirt", "stone", "copper", "crystal", "deep"].map(terrain);
    let wall = ["dirt wall", "stone wall", "deep wall"].map(terrain);
    let thing = |n| chunk.gid("things", n).expect("the map's things");
    let [
        platform,
        ladder,
        torch,
        trunk,
        leaves,
        mushroom,
        water,
        lava,
    ] = [0, 1, 2, 3, 4, 5, 6, 7].map(thing);

    let mut column = (i32::MIN, 0);
    let places: Vec<_> = chunk.places().collect();
    // Column by column, as much of the work is the same for all of one.
    let Some(&(left, top)) = places.first() else {
        return;
    };
    let (right, bottom) = *places.last().expect("not empty");
    for x in left..=right {
        if column.0 != x {
            column = (x, land.surface(x));
        }
        let surface = column.1;
        let mut below = land.tile(x, bottom + 1, surface);
        for y in (top..=bottom).rev() {
            let tile = land.tile(x, y, surface);
            let gid = match tile {
                Tile::Open => 0,
                Tile::Water => water,
                Tile::Lava => lava,
                _ => solid[tile as usize - 1],
            };
            chunk.set(blocks, x, y, gid);
            let down = y - surface;
            if down > 0 {
                let kind = if y > 1500 { 2 } else { usize::from(down > 16) };
                chunk.set(walls, x, y, wall[kind]);
            }
            if tile == Tile::Open && below.is_solid() && down > 24 && land.chance(9, x, y) < 0.06 {
                chunk.set(things, x, y, mushroom);
            }
            below = tile;
        }
    }

    // Trees, whole into every chunk that they touch.
    let near = |x: i32| (x - land.shaft(x).x).abs() < 9;
    for spot in (left - 4).div_euclid(7)..=(right + 4).div_euclid(7) {
        let x = spot * 7 + (land.chance(10, spot, 0) * 4.0) as i32;
        let ground = land.surface(x);
        if land.chance(11, spot, 0) > 0.55
            || near(x)
            || !land.tile(x, ground, ground).is_solid()
            || ground - 16 > bottom
            || ground < top
        {
            continue;
        }
        let high = 5 + (land.chance(12, spot, 0) * 5.0) as i32;
        for dy in -3..=2i32 {
            for dx in -3..=3i32 {
                if dx * dx + dy * dy <= 6 {
                    chunk.set(things, x + dx, ground - high + dy, leaves);
                }
            }
        }
        for y in ground - high + 1..ground {
            chunk.set(things, x, y, trunk);
        }
    }

    // The old mine.
    for x in [left, right + 1] {
        let shaft = land.shaft(x);
        for y in shaft.top..=shaft.bottom {
            let floor = (y - shaft.top) % FLOOR == 0;
            for x in shaft.x - 2..=shaft.x + 2 {
                chunk.set(blocks, x, y, 0);
                let mut what = if floor { platform } else { 0 };
                if x == shaft.x {
                    what = ladder;
                } else if (y - shaft.top) % FLOOR == 4
                    && x == shaft.x
                        + if (y - shaft.top) / FLOOR % 2 == 0 {
                            2
                        } else {
                            -2
                        }
                {
                    what = torch;
                }
                chunk.set(things, x, y, what);
            }
        }
        // The gallery: level ground, four high.
        for x in shaft.x - 28..=shaft.x + 28 {
            for y in shaft.bottom - 3..=shaft.bottom {
                chunk.set(blocks, x, y, 0);
                if (x - shaft.x).abs() > 2 {
                    let light = (x - shaft.x) % 12 == 6 && y == shaft.bottom - 2;
                    chunk.set(things, x, y, if light { torch } else { 0 });
                }
            }
            chunk.set(blocks, x, shaft.bottom + 1, solid[Tile::Stone as usize - 1]);
        }
    }
    chunk.join();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Water that starts moving by itself would keep every new place busy.
    #[test]
    fn no_lake_runs_out() {
        let land = Land::new(5);
        let (mut wet, mut hot) = (0, 0);
        for x in 3000..4500 {
            let surface = land.surface(x);
            for y in 200..2000 {
                let tile = land.tile(x, y, surface);
                if !matches!(tile, Tile::Water | Tile::Lava) {
                    continue;
                }
                for (x, y) in [(x - 1, y), (x + 1, y), (x, y + 1)] {
                    let beside = land.tile(x, y, land.surface(x));
                    assert!(beside == tile || beside.is_solid(), "{x}, {y}");
                }
                *(if tile == Tile::Water {
                    &mut wet
                } else {
                    &mut hot
                }) += 1;
            }
        }
        assert!(wet > 5000 && hot > 5000, "{wet} {hot}");
    }
}
