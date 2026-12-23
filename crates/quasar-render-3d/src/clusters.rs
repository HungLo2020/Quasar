//! Lists the lights that reach each cell of a grid around the camera.
use super::*;

/// World-space light clustering. Space around the camera is split into a
/// grid of cubic cells; every positional (point or spot) light is listed in
/// the cells its range touches, and each fragment shades only its cell's
/// lights plus every directional light. Fragments outside the grid shade
/// every light, so clustering never changes how surfaces are lit, only its cost.
/// The one difference: with [`Fog::scattering`], fog glows only from the
/// positional lights of the cell that the surface behind it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightClusters {
    /// Positional lights needed before clustering is used; with fewer,
    /// every fragment loops over all lights (cheaper for small counts).
    pub min_lights: usize,
    /// Cell edge length in metres.
    pub cell_size: f32,
    /// Cells per axis (X, Y, Z), centred on the camera.
    pub dims: [u32; 3],
}

impl Default for LightClusters {
    fn default() -> Self {
        Self {
            min_lights: 12,
            cell_size: 6.,
            dims: [24, 12, 24],
        }
    }
}

impl LightClusters {
    /// Never cluster: every fragment shades every light.
    pub const DISABLED: Self = Self {
        min_lights: usize::MAX,
        cell_size: 6.,
        dims: [1, 1, 1],
    };
    /// Upper bound on cells (`dims` product).
    pub const MAX_CELLS: u64 = 1 << 16;

    pub(crate) fn valid(&self) -> bool {
        self.cell_size.is_finite()
            && self.cell_size > 0.
            && self.dims.iter().all(|d| (1..=256).contains(d))
            && self.dims.iter().map(|&d| u64::from(d)).product::<u64>() <= Self::MAX_CELLS
    }
}

/// CPU light grid built by [`cluster_lights`]: the exact lists the shader
/// reads, for tests, tools and debug views.
#[derive(Clone, Debug, PartialEq)]
pub struct LightGrid {
    /// Minimum corner of the grid.
    pub origin: [f32; 3],
    pub cell_size: f32,
    pub dims: [u32; 3],
    /// Directional lights, shaded everywhere.
    pub globals: Vec<u32>,
    /// `(start, count)` into `indices` per cell, X fastest then Y then Z.
    pub cells: Vec<(u32, u32)>,
    pub indices: Vec<u32>,
}

impl LightGrid {
    /// The cell holding `point`, or `None` outside the grid.
    pub fn cell_of(&self, point: [f32; 3]) -> Option<usize> {
        let mut index = 0usize;
        let mut stride = 1usize;
        for ((p, origin), dim) in point.iter().zip(self.origin).zip(self.dims) {
            let cell = ((p - origin) / self.cell_size).floor();
            if !(cell >= 0. && cell < dim as f32) {
                return None;
            }
            index += cell as usize * stride;
            stride *= dim as usize;
        }
        Some(index)
    }
    /// Positional lights listed for `point` (directional lights excluded),
    /// or `None` outside the grid.
    pub fn lights_at(&self, point: [f32; 3]) -> Option<&[u32]> {
        let (start, count) = self.cells[self.cell_of(point)?];
        Some(&self.indices[start as usize..(start + count) as usize])
    }
}

/// Builds the world-space light grid centred on `center`, or `None` when
/// clustering is disabled for this light count. Light indices refer to
/// `lights` (shadow records keep referencing the same indices).
pub fn cluster_lights(
    lights: &[Light],
    center: [f32; 3],
    clusters: &LightClusters,
) -> GraphicsResult<Option<LightGrid>> {
    if !clusters.valid() || !center.iter().all(|v| v.is_finite()) {
        return Err(error("invalid light cluster settings"));
    }
    let positional = lights
        .iter()
        .filter(|l| !matches!(l, Light::Directional { .. }))
        .count();
    if positional < clusters.min_lights.max(1) {
        return Ok(None);
    }
    let size = clusters.cell_size;
    let dims = clusters.dims;
    let origin: [f32; 3] =
        std::array::from_fn(|a| (center[a] / size).floor() * size - (dims[a] / 2) as f32 * size);
    let cell_count = dims.iter().map(|&d| d as usize).product::<usize>();
    let mut lists: Vec<Vec<u32>> = vec![Vec::new(); cell_count];
    let mut globals = Vec::new();
    for (index, light) in lights.iter().enumerate() {
        let (position, range) = match *light {
            Light::Directional { .. } => {
                globals.push(index as u32);
                continue;
            }
            Light::Point {
                position, range, ..
            }
            | Light::Spot {
                position, range, ..
            } => (position, range),
        };
        let mut lo = [0usize; 3];
        let mut hi = [0usize; 3];
        let mut outside = false;
        for a in 0..3 {
            let min = ((position[a] - range - origin[a]) / size).floor();
            let max = ((position[a] + range - origin[a]) / size).floor();
            if max < 0. || min >= dims[a] as f32 {
                outside = true;
                break;
            }
            lo[a] = min.max(0.) as usize;
            hi[a] = (max as usize).min(dims[a] as usize - 1);
        }
        if outside {
            continue;
        }
        let range_squared = range * range;
        for z in lo[2]..=hi[2] {
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    // Sphere-box test: distance from the light to the cell.
                    let cell = [x, y, z];
                    let distance_squared: f32 = (0..3)
                        .map(|a| {
                            let min = origin[a] + cell[a] as f32 * size;
                            let d = (min - position[a]).max(position[a] - (min + size)).max(0.);
                            d * d
                        })
                        .sum();
                    if distance_squared < range_squared {
                        let flat = x + dims[0] as usize * (y + dims[1] as usize * z);
                        lists[flat].push(index as u32);
                    }
                }
            }
        }
    }
    let mut cells = Vec::with_capacity(cell_count);
    let mut indices = Vec::new();
    for list in lists {
        cells.push((indices.len() as u32, list.len() as u32));
        indices.extend(list);
    }
    Ok(Some(LightGrid {
        origin,
        cell_size: size,
        dims,
        globals,
        cells,
        indices,
    }))
}
