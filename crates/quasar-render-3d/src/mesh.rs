//! Geometry on the GPU, and what a model matrix must be to draw it.
use super::*;
use quasar_math::Mat4;

#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MeshFacePolicy {
    #[default]
    Legacy,
    SingleSided,
    DoubleSided,
}
/// Geometry on the GPU. Clones share the same buffers.
#[derive(Clone)]
pub struct Mesh {
    pub(crate) vertices: Option<Buffer>,
    pub(crate) indices: Option<Buffer>,
    pub(crate) count: u32,
    pub(crate) face_policy: MeshFacePolicy,
    pub(crate) opaque_alpha: bool,
    pub(crate) bounds: ([f32; 3], [f32; 3]),
    /// First vertex of this mesh in `vertices` (non-zero for meshes that
    /// share one buffer, such as [`SkinnedCrowd`] instances). Draws of
    /// meshes sharing buffers merge into one instanced draw.
    pub(crate) vertex_base: u32,
}
impl Mesh {
    pub fn upload(gpu: &Gpu, vertices: &[Vertex], indices: &[u32]) -> GraphicsResult<Self> {
        Self::upload_with_usage(gpu, vertices, indices, BufferUsages::empty())
    }
    /// [`Self::upload`] with one linear RGBA colour per vertex, multiplied
    /// into the material's texture and tint by every 3D pass. Colours are
    /// stored at 8 bits per channel.
    pub fn upload_colored(
        gpu: &Gpu,
        vertices: &[Vertex],
        colors: &[[f32; 4]],
        indices: &[u32],
    ) -> GraphicsResult<Self> {
        if colors.len() != vertices.len() || colors.iter().flatten().any(|c| !c.is_finite()) {
            return Err(error(
                "vertex colours need one finite RGBA value per vertex",
            ));
        }
        Self::upload_encoded(gpu, vertices, Some(colors), indices, BufferUsages::empty())
    }
    /// [`Self::upload`] with extra vertex-buffer usages (the buffer is always
    /// `STORAGE`), e.g. `COPY_SRC` for readback or compute-written meshes.
    pub(crate) fn upload_with_usage(
        gpu: &Gpu,
        vertices: &[Vertex],
        indices: &[u32],
        extra: BufferUsages,
    ) -> GraphicsResult<Self> {
        Self::upload_encoded(gpu, vertices, None, indices, extra)
    }
    pub(crate) fn upload_encoded(
        gpu: &Gpu,
        vertices: &[Vertex],
        colors: Option<&[[f32; 4]]>,
        indices: &[u32],
        extra: BufferUsages,
    ) -> GraphicsResult<Self> {
        if vertices.is_empty()
            || indices.is_empty()
            || !indices.len().is_multiple_of(3)
            || indices.len() > u32::MAX as usize
            || indices.iter().any(|i| *i as usize >= vertices.len())
            || vertices.iter().any(|v| {
                v.position
                    .iter()
                    .chain(&v.normal)
                    .chain(&v.uv)
                    .any(|v| !v.is_finite())
            })
        {
            return Err(error("invalid indexed triangle mesh"));
        }
        if (vertices.len() as u64).saturating_mul(48)
            > gpu.device.limits().max_storage_buffer_binding_size
            || (vertices.len() as u64).saturating_mul(48) > gpu.device.limits().max_buffer_size
            || (indices.len() as u64).saturating_mul(4) > gpu.device.limits().max_buffer_size
        {
            return Err(error("mesh exceeds storage buffer binding limit"));
        }
        let encoded: Vec<_> = vertices
            .iter()
            .enumerate()
            .flat_map(|(i, v)| {
                let (packed, alpha) = colors.map_or((0., 0.), |c| pack_vertex_color(c[i]));
                [
                    v.position[0],
                    v.position[1],
                    v.position[2],
                    1.,
                    v.normal[0],
                    v.normal[1],
                    v.normal[2],
                    0.,
                    v.uv[0],
                    v.uv[1],
                    packed,
                    alpha,
                ]
            })
            .flat_map(f32::to_ne_bytes)
            .collect();
        let index_data: Vec<_> = indices.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let vertex = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("mesh vertices"),
            contents: &encoded,
            usage: BufferUsages::STORAGE | extra,
        });
        let index = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("mesh indices"),
            contents: &index_data,
            usage: BufferUsages::INDEX,
        });
        Ok(Self {
            vertices: Some(vertex),
            indices: Some(index),
            count: indices.len() as u32,
            face_policy: MeshFacePolicy::Legacy,
            opaque_alpha: false,
            vertex_base: 0,
            bounds: (
                std::array::from_fn(|a| {
                    vertices
                        .iter()
                        .map(|v| v.position[a])
                        .fold(f32::INFINITY, f32::min)
                }),
                std::array::from_fn(|a| {
                    vertices
                        .iter()
                        .map(|v| v.position[a])
                        .fold(f32::NEG_INFINITY, f32::max)
                }),
            ),
        })
    }
    /// The same mesh with other triangles, made of the same vertices: a
    /// simpler version of it, for example.
    pub fn with_indices(&self, gpu: &Gpu, indices: &[u32]) -> GraphicsResult<Self> {
        let count = self.vertices.as_ref().map_or(0, |v| v.size() / 48);
        if indices.is_empty()
            || !indices.len().is_multiple_of(3)
            || indices.len() > u32::MAX as usize
            || (indices.len() as u64) * 4 > gpu.device.limits().max_buffer_size
            || indices
                .iter()
                .any(|i| u64::from(*i) + u64::from(self.vertex_base) >= count)
        {
            return Err(error("invalid triangles for this mesh"));
        }
        let data: Vec<_> = indices.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let index = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("mesh indices"),
            contents: &data,
            usage: BufferUsages::INDEX,
        });
        Ok(Self {
            indices: Some(index),
            count: indices.len() as u32,
            ..self.clone()
        })
    }
    /// This mesh with the triangles of `other`, which has the same vertices or
    /// other poses of them ([`SkinnedCrowd`]).
    pub fn with_triangles_of(&self, other: &Mesh) -> Self {
        Self {
            indices: other.indices.clone(),
            count: other.count,
            ..self.clone()
        }
    }
    /// How many triangles it has.
    pub fn triangles(&self) -> usize {
        self.count as usize / 3
    }
    /// Whether `other` is this mesh, or a version of it with other triangles.
    pub fn has_same_vertices(&self, other: &Mesh) -> bool {
        self.vertices.is_some()
            && self.vertices == other.vertices
            && self.vertex_base == other.vertex_base
    }
    pub fn set_opaque_alpha(&mut self, value: bool) {
        self.opaque_alpha = value;
    }
    /// Which sides of it are seen.
    pub fn face_policy(&self) -> MeshFacePolicy {
        self.face_policy
    }

    pub fn set_face_policy(&mut self, policy: MeshFacePolicy) {
        self.face_policy = policy;
    }
    /// The same with bounds that lie `further` out on every side, for a
    /// shader that moves its vertices so far
    /// ([`MaterialShader::reach`](crate::MaterialShader::reach)).
    pub fn reaching(&self, further: f32) -> Self {
        let mut mesh = self.clone();
        let (min, max) = self.bounds;
        mesh.bounds = (min.map(|v| v - further), max.map(|v| v + further));
        mesh
    }
    pub fn local_bounds(&self) -> ([f32; 3], [f32; 3]) {
        self.bounds
    }
    /// Whether `other` is a clone of it.
    pub fn is_same(&self, other: &Mesh) -> bool {
        self.vertices.is_some()
            && self.shares_buffers(other)
            && self.vertex_base == other.vertex_base
    }
    /// Whether two meshes draw the same geometry buffers, so their draws can
    /// share one instanced draw call.
    pub(crate) fn shares_buffers(&self, other: &Mesh) -> bool {
        std::ptr::eq(self, other)
            || (self.vertices == other.vertices
                && self.indices == other.indices
                && self.count == other.count
                && self.face_policy == other.face_policy
                && self.opaque_alpha == other.opaque_alpha)
    }
    /// Drops this owner's references. Commands that were recorded keep their own.
    pub fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.vertices = None;
        self.indices = None;
        Ok(())
    }
}

/// Packs a linear RGBA vertex colour into the spare `uv.zw` vertex slots:
/// RGB as an exact 24-bit integer float and alpha + 1 (0 marks "no colour").
pub(crate) fn pack_vertex_color(color: [f32; 4]) -> (f32, f32) {
    let channel = |v: f32| (v.clamp(0., 1.) * 255. + 0.5) as u32;
    let rgb = channel(color[0]) | channel(color[1]) << 8 | channel(color[2]) << 16;
    (rgb as f32, 1. + color[3].clamp(0., 1.))
}

/// Whether it turns front faces into back faces.
pub(crate) fn mirrored(m: Mat4) -> bool {
    quasar_math::Mat3::from_mat4(m).determinant() < 0.
}

pub(crate) fn invertible_affine(m: Mat4) -> bool {
    let a = m.to_cols_array_2d();
    let determinant = a[0][0] * (a[1][1] * a[2][2] - a[2][1] * a[1][2])
        - a[1][0] * (a[0][1] * a[2][2] - a[2][1] * a[0][2])
        + a[2][0] * (a[0][1] * a[1][2] - a[1][1] * a[0][2]);
    m.is_finite()
        && determinant.is_finite()
        && determinant != 0.0
        && determinant.recip().is_finite()
        && a[0][3] == 0.
        && a[1][3] == 0.
        && a[2][3] == 0.
        && a[3][3] == 1.
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_math::Vec3;
    #[test]
    fn normal_transform_requires_invertible_affine_model() {
        assert!(invertible_affine(Mat4::from_scale(Vec3::new(2., 0.5, -3.))));
        assert!(invertible_affine(Mat4::from_scale(Vec3::new(
            0.0001, 0.0001, 0.0001
        ))));
        assert!(!invertible_affine(Mat4::from_scale(Vec3::new(1., 0., 1.))));
        assert!(!invertible_affine(
            quasar_math::perspective(1., 1., 0.1, 10.).unwrap()
        ));
    }
}
