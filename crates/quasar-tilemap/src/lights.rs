//! Which tiles of a [`Grid`] give light and which stop it, for
//! [`quasar_render_2d::lights`].
use crate::*;
use quasar_render_2d::Color;
use quasar_render_2d::lights::{LightTiles, LitTiles, Region, TileLight};
use std::ops::Range;

/// A color as Tiled writes it, as linear RGB. How opaque it is doesn't count.
fn color(text: &str) -> Option<[f32; 3]> {
    let [r, g, b, _] = crate::io::color(text).ok()?;
    Some(Color([r, g, b, 255]).linear())
}

/// The light in the tiles of a map, kept from one picture to the next.
///
/// A tile gives light with the property `light`, a color such as `#ffaa55`,
/// and `light_strength` makes it brighter or dimmer. Solid tiles stop light.
/// All others only keep the sky out, unless they are a [`PLATFORM`], can be
/// [climbed](CLIMB) or have the property `see_through`. On a layer it counts
/// for all of its tiles.
#[derive(Default)]
pub struct GridLight {
    /// The grid it was made from.
    grid: Option<Grid>,
    /// By GID.
    kinds: Vec<TileLight>,
    tiles: LightTiles,
}

impl GridLight {
    /// The tiles of `grid` that can be seen, or whose light can. `to_clip`
    /// leads from the world to the screen, `into` from the world into tiles,
    /// where each is 1 wide and high, and `underground` is the first row
    /// without daylight. `None` if the camera doesn't look at them.
    pub fn see(
        &mut self,
        grid: &Grid,
        to_clip: quasar_math::Mat4,
        into: quasar_math::Affine3A,
        underground: i32,
    ) -> Option<LitTiles<'_>> {
        self.update(grid, Region::seen(to_clip, into)?);
        Some(LitTiles {
            tiles: &mut self.tiles,
            into,
            underground,
        })
    }

    fn kinds_of(grid: &Grid) -> Vec<TileLight> {
        let mut kinds = vec![TileLight::default(); grid.info.solid.len()];
        for set in grid.tilesets() {
            for id in 0..set.tile_count {
                let gid = (set.first_gid + id) as usize;
                let kind = &mut kinds[gid];
                kind.covers = true;
                let Some(info) = set.tiles.get(&id) else {
                    continue;
                };
                let get = |name| property(&info.properties, name);
                let truth = |name| get(name).and_then(serde_json::Value::as_bool) == Some(true);
                let solid = grid.info.solid[gid];
                // One doesn't have to say that a ladder is no wall.
                let thin = truth(PLATFORM) || truth(CLIMB);
                let through = truth("see_through") || (thin && !solid);
                kind.covers = !through;
                kind.solid = solid && !through;
                let strength = get("light_strength").and_then(serde_json::Value::as_f64);
                if let Some(light) = get("light").and_then(|v| color(v.as_str()?)) {
                    let strength = strength.unwrap_or(1.0).max(0.0) as f32;
                    kind.light = light.map(|v| v * strength);
                }
            }
        }
        kinds
    }

    /// Looks at the tiles again if they or the region changed; returns
    /// whether that makes a difference to the light.
    fn update(&mut self, grid: &Grid, region: Region) -> bool {
        let shining = liquid_lights(grid);
        let same_liquid = |g: &Grid| {
            shining.iter().all(|l| *l == [0.0; 3]) || g.liquid_version() == grid.liquid_version()
        };
        let same = |g: &Grid| g.same(grid) && same_liquid(g);
        if region == self.tiles.region() && self.grid.as_ref().is_some_and(same) {
            return false;
        }
        // Which tiles there are only changes when the map is loaded again.
        let known = |g: &Grid| g.tilesets() == grid.tilesets() && g.info.solid == grid.info.solid;
        if !self.grid.as_ref().is_some_and(known) {
            self.kinds = Self::kinds_of(grid);
        }
        self.grid = Some(grid.clone());
        let kinds = &self.kinds;
        self.tiles.read(region, |out| {
            for (index, layer) in grid.layers().iter().enumerate() {
                // Far mountains and near leaves are not in the way.
                if !layer.visible || layer.parallax != [1.0; 2] {
                    continue;
                }
                for (at, columns, rows) in chunks_in(region) {
                    let Some(chunk) = grid.chunk_tiles(index, at) else {
                        continue;
                    };
                    for y in rows {
                        for x in columns.clone() {
                            let cell = (y - at.1 * CHUNK_SIZE) * CHUNK_SIZE + x - at.0 * CHUNK_SIZE;
                            let gid = chunk[cell as usize] & GID_MASK;
                            if gid == 0 {
                                continue;
                            }
                            let mut kind = kinds.get(gid as usize).copied().unwrap_or_default();
                            if layer.see_through {
                                (kind.covers, kind.solid) = (false, false);
                            }
                            kind.solid |= layer.solid && kind.covers;
                            out.add(x, y, kind);
                        }
                    }
                }
            }
            if shining.iter().any(|l| *l != [0.0; 3]) {
                for y in region.least[1]..region.most[1] {
                    for x in region.least[0]..region.most[0] {
                        let liquid = grid.liquid(x, y);
                        let Some(own) = shining.get(usize::from(liquid.kind()).wrapping_sub(1))
                        else {
                            continue;
                        };
                        let part = liquid.part().sqrt();
                        let light = own.map(|v| v * part);
                        out.add(
                            x,
                            y,
                            TileLight {
                                light,
                                ..Default::default()
                            },
                        );
                    }
                }
            }
        })
    }
}

/// What each kind of liquid gives off.
fn liquid_lights(grid: &Grid) -> Vec<[f32; 3]> {
    grid.liquid_rules().map_or_else(Vec::new, |rules| {
        let light = |kind: &LiquidKind| {
            let light = kind.light().map_or([0.0; 3], |c| Color(c).linear());
            light.map(|v| v * kind.light_strength)
        };
        rules.kinds.values().map(light).collect()
    })
}

/// The chunks that `region` is in, with the columns and rows of each that are
/// part of it.
fn chunks_in(region: Region) -> impl Iterator<Item = ((i32, i32), Range<i32>, Range<i32>)> {
    let ends = move |i: usize| {
        let (least, most) = (region.least[i], region.most[i]);
        (least.div_euclid(CHUNK_SIZE)..=(most - 1).div_euclid(CHUNK_SIZE)).map(move |at| {
            let start = at * CHUNK_SIZE;
            (at, start.max(least)..(start + CHUNK_SIZE).min(most))
        })
    };
    ends(1)
        .flat_map(move |(y, rows)| ends(0).map(move |(x, columns)| ((x, y), columns, rows.clone())))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: i32 = 40;

    /// Two layers of 40 by 3: a wall behind in all of the first; in the
    /// second a row of rock, lava at 35, 1, a ladder that says it is solid
    /// at 1, 1 and a window at 2, 1.
    fn map() -> Map {
        let layer = |id: u32, cells: Vec<u32>, solid: bool| {
            serde_json::json!({"id": id, "name": id.to_string(),
                "properties": [{"name": "solid", "type": "bool", "value": solid}],
                "content": {"kind": "tiles", "chunks":
                    [{"x": 0, "y": 0, "width": WIDE, "height": 3, "cells": cells}]}})
        };
        let front = |i: i32| match (i % WIDE, i / WIDE) {
            (_, 2) => 1,
            (35, 1) => 3,
            (1, 1) => 4,
            (2, 1) => 5,
            _ => 0,
        };
        let yes = |name: &str| serde_json::json!({"name": name, "type": "bool", "value": true});
        serde_json::from_value(serde_json::json!({
            "quasar_version": 1, "tile_width": 8, "tile_height": 8, "width": WIDE, "height": 3,
            "tilesets": [{
                "first_gid": 1, "name": "t", "image": "t.png", "image_width": 40,
                "image_height": 8, "tile_width": 8, "tile_height": 8, "columns": 5,
                "tile_count": 5,
                "tiles": {
                    "0": {"properties": [yes("solid")]},
                    "2": {"properties": [
                        {"name": "light", "type": "color", "value": "#ffff0000"},
                        {"name": "light_strength", "type": "float", "value": 0.5}]},
                    "3": {"properties": [yes("climb")]},
                    "4": {"properties": [yes("solid"), yes("see_through")]}
                }
            }],
            "layers": [layer(1, vec![2; WIDE as usize * 3], false),
                layer(2, (0..WIDE * 3).map(front).collect(), false)]
        }))
        .unwrap()
    }

    fn all() -> Region {
        Region {
            least: [-3, -2],
            most: [WIDE + 4, 6],
        }
    }

    #[test]
    fn properties_say_what_a_tile_does_to_light() {
        let grid = Grid::new(&map(), "solid").unwrap();
        let tile = |light, covers, solid| TileLight {
            light,
            covers,
            solid,
        };
        let none = [0.0; 3];
        assert_eq!(
            GridLight::kinds_of(&grid),
            [
                tile(none, false, false),
                tile(none, true, true),
                tile(none, true, false),
                tile([0.5, 0.0, 0.0], true, false),
                tile(none, false, false),
                tile(none, false, false),
            ]
        );
        assert_eq!(color("#ffff00"), Some([1.0, 1.0, 0.0]));
        assert_eq!((color("red"), color("#ff")), (None, None));
    }

    #[test]
    fn a_layer_can_let_daylight_in() {
        let mut map = map();
        let mut light = GridLight::default();
        let mut changes = |map: &Map| light.update(&Grid::new(map, "solid").unwrap(), all());
        assert!(changes(&map));
        let property = serde_json::json!({"name": "see_through", "type": "bool", "value": true});
        let property = serde_json::from_value(property).unwrap();
        map.layers[0].properties.push(property);
        assert!(changes(&map));
        // For light the wall behind is now as good as gone.
        map.layers[0].visible = false;
        assert!(!changes(&map));
    }

    #[test]
    fn only_what_matters_to_light_is_a_change() {
        let mut grid = Grid::new(&map(), "solid").unwrap();
        let mut light = GridLight::default();
        assert!(light.update(&grid, all()));
        assert!(!light.update(&grid, all()));
        // A window in front of the wall changes nothing, rock does.
        grid.set_tile(1, 5, 0, 5).unwrap();
        assert!(!light.update(&grid, all()));
        grid.set_tile(1, 5, 0, 1).unwrap();
        assert!(light.update(&grid, all()));
        // Nor does what is taken away outside of the view.
        let left = Region {
            most: [10, 3],
            ..all()
        };
        assert!(light.update(&grid, left));
        grid.set_tile(1, 35, 1, 0).unwrap();
        assert!(!light.update(&grid, left));
    }

    #[test]
    fn chunks_are_cut_to_the_region() {
        let region = Region {
            least: [-1, 31],
            most: [33, 33],
        };
        let found: Vec<_> = chunks_in(region).collect();
        assert_eq!(
            found,
            [
                ((-1, 0), -1..0, 31..32),
                ((0, 0), 0..32, 31..32),
                ((1, 0), 32..33, 31..32),
                ((-1, 1), -1..0, 32..33),
                ((0, 1), 0..32, 32..33),
                ((1, 1), 32..33, 32..33),
            ]
        );
    }
}
