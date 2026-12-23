//! Extractor output: quads, smooth vertices and sinks.
use quasar_math::{Vec2, Vec3};
use quasar_voxel::{Face, Layer};

/// One emitted quad in chunk-local voxel units (voxel `v` spans `[v, v+1)`).
/// Vertices are counter-clockwise seen from the front; triangulate as
/// `0-1-2, 0-2-3`, or `1-2-3, 1-3-0` when [`Self::flipped`] (the AO-correct
/// diagonal).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub positions: [Vec3; 4],
    pub normal: Vec3,
    /// Axis face for axis-aligned quads (enables compact packing).
    pub face: Option<Face>,
    /// Texture coordinates in material-tile units (repeat across merged quads).
    pub uv: [Vec2; 4],
    pub material: u32,
    /// Ambient occlusion per vertex, 0 (darkest) ..= 3 (open).
    pub ao: [u8; 4],
    /// Light per vertex: block light in the low nibble, sky light in the high.
    pub light: [u8; 4],
    /// RGBA8 tint (`0xffffffff` = none).
    pub tint: u32,
    /// RGBA8 colour per vertex (baked model colours, blended biome tints),
    /// multiplied with [`tint`](Self::tint) by the vertex format that keeps
    /// it. `None`: no per-vertex colour (the compact path stays small).
    pub colors: Option<[u32; 4]>,
    /// The game's own data, carried unchanged from the [`ModelQuad`] (a
    /// block id for shader packs, material flags, a tint index). Quasar
    /// never reads it.
    ///
    /// [`ModelQuad`]: crate::ModelQuad
    pub user: u64,
    pub flipped: bool,
    /// Size in cells along the quad's two axes (1×1 for per-block faces).
    pub size: [u8; 2],
    /// Exact shading when the extractor computed more than the compact
    /// [`ao`](Self::ao) and [`light`](Self::light) fields hold (fractional
    /// light, colour channels, AO for inset faces). `None` means the compact
    /// fields are exact; read [`Self::fine_shade`] either way.
    pub fine: Option<FineShade>,
}

/// Per-vertex shading at full precision, for vertex formats that keep more
/// than [`Quad`]'s compact fields (see [`VertexShade::fine`](crate::VertexShade::fine)).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FineShade {
    /// Ambient light reaching each vertex: 0 fully occluded ..= 1 open.
    pub ao: [f32; 4],
    /// Light per vertex in levels (fractional): block light red, green and
    /// blue (all equal for white light), then sky light.
    pub light: [[f32; 4]; 4],
}

impl FineShade {
    /// The values the compact fields stand for.
    pub fn from_compact(ao: [u8; 4], light: [u8; 4]) -> Self {
        Self {
            ao: ao.map(|a| f32::from(a.min(3)) / 3.0),
            light: light.map(|l| {
                let b = f32::from(l & 15);
                [b, b, b, f32::from(l >> 4)]
            }),
        }
    }
}

impl Quad {
    /// Exact per-vertex shading: [`Self::fine`], or the compact fields.
    pub fn fine_shade(&self) -> FineShade {
        self.fine
            .unwrap_or_else(|| FineShade::from_compact(self.ao, self.light))
    }
    /// The axis direction the quad faces, from its corners (wound
    /// counter-clockwise seen from the front, as the rasteriser sees them):
    /// `Some` when all four corners lie in one axis plane, `None` for any
    /// other quad (tilted, or degenerate). A quad facing `+X` can only be
    /// seen from a camera with `x` greater than its plane, which is what
    /// face-direction groups skip on.
    pub fn facing(&self) -> Option<Face> {
        let [p0, p1, p2, p3] = self.positions;
        let mut n = (p1 - p0).cross(p2 - p0);
        if n.length_squared() <= f32::EPSILON {
            n = (p2 - p0).cross(p3 - p0);
        }
        let a = n.abs();
        let axis = if a.x > a.y && a.x > a.z {
            0
        } else if a.y > a.z {
            1
        } else {
            2
        };
        if a[axis] <= f32::EPSILON || self.positions.iter().any(|p| p[axis] != p0[axis]) {
            return None;
        }
        Face::from_index(axis * 2 + usize::from(n[axis] > 0.0))
    }
    pub fn centroid(&self) -> Vec3 {
        (self.positions[0] + self.positions[1] + self.positions[2] + self.positions[3]) * 0.25
    }
    /// Triangle vertex order honouring [`Self::flipped`].
    pub fn triangles(&self) -> [usize; 6] {
        if self.flipped {
            [1, 2, 3, 1, 3, 0]
        } else {
            [0, 1, 2, 0, 2, 3]
        }
    }
}

/// One vertex of a smooth (density) mesh in node-local voxel units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SmoothVertex {
    pub position: Vec3,
    pub normal: Vec3,
    /// Dominant and secondary material.
    pub materials: [u16; 2],
    /// Weight of the secondary material, 0..=255.
    pub blend: u8,
}

/// Receives extractor output in deterministic order.
pub trait MeshSink {
    fn quad(&mut self, layer: Layer, quad: &Quad);
    /// Smooth geometry: `indices` index into `vertices` (triangles).
    fn smooth(&mut self, layer: Layer, vertices: &[SmoothVertex], indices: &[u32]) {
        let _ = (layer, vertices, indices);
    }
}

/// Collects output per layer, in emission order.
#[derive(Clone, Debug, Default)]
pub struct MeshBuffers {
    pub layers: Vec<(Layer, LayerBuffers)>,
}

/// Output of one layer.
#[derive(Clone, Debug, Default)]
pub struct LayerBuffers {
    pub quads: Vec<Quad>,
    pub vertices: Vec<SmoothVertex>,
    pub indices: Vec<u32>,
}

impl MeshBuffers {
    pub fn new() -> Self {
        Self::default()
    }
    /// Empties every layer but keeps allocations.
    pub fn clear(&mut self) {
        for (_, layer) in &mut self.layers {
            layer.quads.clear();
            layer.vertices.clear();
            layer.indices.clear();
        }
    }
    pub fn layer_mut(&mut self, layer: Layer) -> &mut LayerBuffers {
        let index = match self.layers.iter().position(|(l, _)| *l == layer) {
            Some(i) => i,
            None => {
                self.layers.push((layer, LayerBuffers::default()));
                self.layers.sort_by_key(|(l, _)| *l);
                self.layers.iter().position(|(l, _)| *l == layer).unwrap()
            }
        };
        &mut self.layers[index].1
    }
    pub fn layer(&self, layer: Layer) -> Option<&LayerBuffers> {
        self.layers
            .iter()
            .find(|(l, _)| *l == layer)
            .map(|(_, b)| b)
    }
    pub fn quad_count(&self) -> usize {
        self.layers.iter().map(|(_, b)| b.quads.len()).sum()
    }
    pub fn triangle_count(&self) -> usize {
        self.layers
            .iter()
            .map(|(_, b)| b.quads.len() * 2 + b.indices.len() / 3)
            .sum()
    }
    pub fn is_empty(&self) -> bool {
        self.layers
            .iter()
            .all(|(_, b)| b.quads.is_empty() && b.indices.is_empty())
    }
}

impl MeshSink for MeshBuffers {
    fn quad(&mut self, layer: Layer, quad: &Quad) {
        self.layer_mut(layer).quads.push(*quad);
    }
    fn smooth(&mut self, layer: Layer, vertices: &[SmoothVertex], indices: &[u32]) {
        let buffer = self.layer_mut(layer);
        let base = buffer.vertices.len() as u32;
        buffer.vertices.extend_from_slice(vertices);
        buffer.indices.extend(indices.iter().map(|i| i + base));
    }
}

/// Counts output without storing it (benchmarks).
#[derive(Clone, Copy, Debug, Default)]
pub struct CountingSink {
    pub quads: usize,
    pub triangles: usize,
}

impl MeshSink for CountingSink {
    fn quad(&mut self, _: Layer, _: &Quad) {
        self.quads += 1;
        self.triangles += 2;
    }
    fn smooth(&mut self, _: Layer, _: &[SmoothVertex], indices: &[u32]) {
        self.triangles += indices.len() / 3;
    }
}

/// Deterministic bytes of extractor output in emission order (layers in
/// order, empty ones left out; every quad field; smooth vertices and indices) for the
/// `recording` tools of `quasar-test`.
pub fn record_mesh(mesh: &MeshBuffers) -> Vec<u8> {
    let mut out = Vec::new();
    let layer_tag = |layer: &Layer| -> u16 {
        match layer {
            Layer::Opaque => 0,
            Layer::Cutout => 1,
            Layer::Translucent => 2,
            Layer::Custom(c) => 3 + u16::from(*c),
        }
    };
    for (layer, buffers) in &mesh.layers {
        // Layers that `MeshBuffers::clear` left behind.
        if buffers.quads.is_empty() && buffers.vertices.is_empty() && buffers.indices.is_empty() {
            continue;
        }
        out.extend(layer_tag(layer).to_le_bytes());
        out.extend((buffers.quads.len() as u32).to_le_bytes());
        for q in &buffers.quads {
            for p in q.positions {
                out.extend(p.to_array().iter().flat_map(|v| v.to_bits().to_le_bytes()));
            }
            out.extend(
                q.normal
                    .to_array()
                    .iter()
                    .flat_map(|v| v.to_bits().to_le_bytes()),
            );
            out.push(q.face.map_or(255, |f| f as u8));
            for uv in q.uv {
                out.extend(uv.to_array().iter().flat_map(|v| v.to_bits().to_le_bytes()));
            }
            out.extend(q.material.to_le_bytes());
            out.extend(q.ao);
            out.extend(q.light);
            out.extend(q.tint.to_le_bytes());
            out.push(u8::from(q.flipped));
            out.extend(q.size);
            out.extend(q.user.to_le_bytes());
            out.push(u8::from(q.colors.is_some()));
            let colors = q.colors.iter().flatten();
            out.extend(colors.flat_map(|c| c.to_le_bytes()));
            out.push(u8::from(q.fine.is_some()));
            if let Some(fine) = &q.fine {
                let numbers = fine.ao.iter().chain(fine.light.iter().flatten());
                out.extend(numbers.flat_map(|v| v.to_bits().to_le_bytes()));
            }
        }
        out.extend((buffers.vertices.len() as u32).to_le_bytes());
        for v in &buffers.vertices {
            out.extend(
                v.position
                    .to_array()
                    .iter()
                    .chain(&v.normal.to_array())
                    .flat_map(|f| f.to_bits().to_le_bytes()),
            );
            out.extend(v.materials[0].to_le_bytes());
            out.extend(v.materials[1].to_le_bytes());
            out.push(v.blend);
        }
        out.extend((buffers.indices.len() as u32).to_le_bytes());
        out.extend(buffers.indices.iter().flat_map(|i| i.to_le_bytes()));
    }
    out
}
