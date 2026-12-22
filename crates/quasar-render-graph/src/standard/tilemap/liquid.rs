//! The shapes of liquid in a chunk of a tile map.
use quasar_render_3d::Vertex;
use quasar_systems::tilemap::{Grid, Liquid};
use quasar_tilemap::CHUNK_SIZE;
use std::collections::BTreeMap;

/// How much of a tile the line on top of a liquid takes.
const LINE: f32 = 0.12;

/// Corners and the order they are drawn in.
#[derive(Default)]
pub(super) struct Shape {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl Shape {
    /// The area from `left` to `right` between a top and a bottom that are
    /// given for both ends. In tiles, down is up.
    fn add(&mut self, [left, right]: [f32; 2], top: [f32; 2], bottom: [f32; 2], size: [f32; 2]) {
        let first = self.vertices.len() as u32;
        let corners = [
            (left, top[0]),
            (right, top[1]),
            (right, bottom[1]),
            (left, bottom[0]),
        ];
        self.vertices.extend(corners.map(|(x, y)| Vertex {
            position: [x * size[0], -y * size[1], 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
        }));
        self.indices.extend([0, 2, 1, 0, 3, 2].map(|i| first + i));
    }
}

/// What a chunk's shapes depend on: its own liquid, and that beside it.
pub(super) fn versions(grid: &Grid, (x, y): (i32, i32)) -> [u64; 4] {
    [(x, y), (x, y - 1), (x - 1, y), (x + 1, y)]
        .map(|at| grid.liquid_chunk(at).map_or(0, |c| c.version()))
}

/// The shapes in a chunk by kind, each with the line on top of it. `size` is
/// that of a tile.
pub(super) fn shapes(grid: &Grid, at: (i32, i32), size: [f32; 2]) -> BTreeMap<u8, [Shape; 2]> {
    let mut out: BTreeMap<u8, [Shape; 2]> = BTreeMap::new();
    let (left, top) = (at.0 * CHUNK_SIZE, at.1 * CHUNK_SIZE);
    // How high the liquid stands in a place, and whether there is more above.
    let stands = |x: i32, y: i32, kind: u8| -> Option<(f32, bool)> {
        let own = grid.liquid(x, y);
        if own.is_none() || own.kind() != kind {
            return None;
        }
        let deep = grid.liquid(x, y - 1).kind() == kind;
        Some(if deep {
            (1.0, true)
        } else {
            (own.part(), false)
        })
    };
    for y in 0..CHUNK_SIZE {
        // A row of whole tiles is one shape.
        let mut whole: Option<(u8, i32)> = None;
        for x in 0..=CHUNK_SIZE {
            let liquid = if x < CHUNK_SIZE {
                grid.liquid(left + x, top + y)
            } else {
                Liquid::NONE
            };
            let kind = liquid.kind();
            let own = stands(left + x, top + y, kind).filter(|_| kind != 0);
            let is_whole = own.is_some_and(|(_, deep)| deep);
            if let Some((of, from)) = whole
                && !(is_whole && of == kind)
            {
                let y = y as f32;
                let shape = &mut out.entry(of).or_default()[0];
                shape.add([from as f32, x as f32], [y; 2], [y + 1.0; 2], size);
                whole = None;
            }
            let Some((high, deep)) = own else { continue };
            if deep {
                whole.get_or_insert((kind, x));
                continue;
            }
            // The surface goes over into that of the tiles beside it.
            let ends = [-1, 1].map(|side| match stands(left + x + side, top + y, kind) {
                Some((other, _)) => (high + other) / 2.0,
                None => high,
            });
            let (across, bottom) = ([x as f32, x as f32 + 1.0], y as f32 + 1.0);
            let top = ends.map(|high| bottom - high);
            let line = ends.map(|high| bottom - (high - LINE).max(0.0));
            let [body, surface] = out.entry(kind).or_default();
            body.add(across, line, [bottom; 2], size);
            surface.add(across, top, line, size);
        }
    }
    out
}
