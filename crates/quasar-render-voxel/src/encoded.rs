//! Quads already encoded in a game's [`VoxelVertexFormat`], and
//! face-direction groups ([`VoxelRenderer::upload_encoded`]).
//!
//! A game whose meshing workers write final vertex words builds
//! [`EncodedLayer`]s there (by hand, or with
//! [`VoxelVertexFormat::encode_layer`]) and hands them to the render thread,
//! which only copies them into the geometry pages.

use crate::{VoxelRenderer, VoxelVertexFormat};
use quasar_math::Vec3;
use quasar_voxel::{Face, Layer};
use quasar_voxel_mesh::{MeshBuffers, Quad, SortKey};

/// Group order inside a layer: `-X, +X, -Y, +Y, -Z, +Z`, then quads facing
/// any other way.
pub(crate) const GROUPS: usize = 7;

pub(crate) fn group_index(facing: Option<Face>) -> usize {
    facing.map_or(6, Face::index)
}

pub(crate) fn group_facing(index: usize) -> Option<Face> {
    Face::from_index(index)
}

/// Quads bucketed by face direction ([`Quad::facing`]) in group order,
/// stable within a group. With `grouped` false (translucent layers, whose
/// order is the draw order) every quad stays in the last group in emission
/// order.
pub(crate) fn face_buckets<'q>(
    quads: impl IntoIterator<Item = &'q Quad>,
    grouped: bool,
) -> [Vec<&'q Quad>; GROUPS] {
    let mut buckets: [Vec<&Quad>; GROUPS] = Default::default();
    for quad in quads {
        let index = if grouped {
            group_index(quad.facing())
        } else {
            6
        };
        buckets[index].push(quad);
    }
    buckets
}

/// One face-direction group of an [`EncodedLayer`]: a run of consecutive
/// quads that all face `facing` (`None`: any way), with their bounds in
/// chunk-local voxel units (the space of [`Quad::positions`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceGroup {
    pub facing: Option<Face>,
    pub quads: u32,
    pub min: Vec3,
    pub max: Vec3,
}

/// One layer of a chunk as quads already encoded in the renderer's
/// [`VoxelVertexFormat`] (`words_per_quad` words each), for
/// [`VoxelRenderer::upload_encoded`]. Build it anywhere (a meshing worker),
/// by hand or with [`VoxelVertexFormat::encode_layer`].
#[derive(Clone, Debug, PartialEq)]
pub struct EncodedLayer {
    pub layer: Layer,
    /// The game's class of this geometry within its layer, such as a material
    /// or program variant (0 by default). A pass can give each variant its own
    /// program ([`VoxelGeometryPass::variants`]) and place in the draw order
    /// ([`VoxelGeometryPass::sequence`]). A chunk has at most one encoded layer
    /// per layer and variant.
    ///
    /// [`VoxelGeometryPass::variants`]: crate::VoxelGeometryPass::variants
    /// [`VoxelGeometryPass::sequence`]: crate::VoxelGeometryPass::sequence
    pub variant: u8,
    /// Anything that all of its quads share, for the game's own shaders: they
    /// read it as `instances[instance].user`, 0 by default. It is the same for
    /// a whole draw, so the GPU can look up what it names once instead of for
    /// each vertex. Layers of a chunk with different values are never one
    /// draw, and each value takes 32 bytes per chunk.
    pub user: u32,
    pub words: Vec<u32>,
    /// The quads of `words` in runs, in order; the counts add up to the
    /// layer's quads. A direction appears at most once per layer. Opaque
    /// and cutout groups with a `facing` are drawn only when they can face
    /// the camera ([`VoxelPassOptions::face_groups`]); translucent layers
    /// are drawn as one range whatever their groups say.
    ///
    /// [`VoxelPassOptions::face_groups`]: crate::VoxelPassOptions::face_groups
    pub groups: Vec<FaceGroup>,
    /// Translucent layers: one [`SortKey`] per quad, in `words` order, so
    /// the renderer can sort back to front. Empty: never sorted
    /// automatically (drawn in upload order or as set by
    /// [`VoxelRenderer::set_translucent_order`]). Ignored for other layers.
    pub sort_keys: Vec<SortKey>,
}

impl EncodedLayer {
    /// `quads` encoded quads facing any way, within `min..max`
    /// (chunk-local voxel units); no face groups, no sort keys.
    pub fn new(layer: Layer, words: Vec<u32>, quads: u32, min: Vec3, max: Vec3) -> Self {
        Self {
            layer,
            variant: 0,
            user: 0,
            words,
            groups: vec![FaceGroup {
                facing: None,
                quads,
                min,
                max,
            }],
            sort_keys: Vec::new(),
        }
    }

    /// The same layer with `variant`.
    pub fn with_variant(self, variant: u8) -> Self {
        Self { variant, ..self }
    }

    /// The same layer with this [`user`](Self::user) value.
    pub fn with_user(self, user: u32) -> Self {
        Self { user, ..self }
    }

    /// Makes the layer one run facing any way (no face groups).
    pub fn merge_groups(&mut self) {
        let quads = self.quad_count();
        let (min, max) = self.groups.iter().filter(|g| g.quads > 0).fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), g| (lo.min(g.min), hi.max(g.max)),
        );
        self.groups = vec![FaceGroup {
            facing: None,
            quads,
            min,
            max,
        }];
    }

    /// Quads in the layer (the sum of the group counts).
    pub fn quad_count(&self) -> u32 {
        self.groups.iter().map(|g| g.quads).sum()
    }
}

impl VoxelVertexFormat {
    /// Encodes one layer's quads with [`Self::encode`] into an
    /// [`EncodedLayer`]: opaque and cutout quads grouped by
    /// [`Quad::facing`], translucent quads in emission order with their
    /// [`SortKey`]s. Runs on any thread (the format is `Send + Sync`).
    pub fn encode_layer(&self, layer: Layer, quads: &[Quad]) -> EncodedLayer {
        let translucent = layer == Layer::Translucent;
        let buckets = face_buckets(quads, !translucent);
        let mut words = Vec::with_capacity(quads.len() * self.words_per_quad as usize);
        let mut groups = Vec::new();
        for (index, bucket) in buckets.iter().enumerate() {
            if bucket.is_empty() {
                continue;
            }
            let mut min = Vec3::splat(f32::INFINITY);
            let mut max = Vec3::splat(f32::NEG_INFINITY);
            for quad in bucket {
                VoxelRenderer::encode_custom(self, quad, &mut words);
                for p in quad.positions {
                    min = min.min(p);
                    max = max.max(p);
                }
            }
            groups.push(FaceGroup {
                facing: group_facing(index),
                quads: bucket.len() as u32,
                min,
                max,
            });
        }
        EncodedLayer {
            layer,
            variant: 0,
            user: 0,
            words,
            groups,
            sort_keys: if translucent {
                quads.iter().map(SortKey::of).collect()
            } else {
                Vec::new()
            },
        }
    }

    /// [`Self::encode_layer`] for every layer of `mesh` that has quads
    /// (smooth geometry is not part of the custom format).
    pub fn encode_mesh(&self, mesh: &MeshBuffers) -> Vec<EncodedLayer> {
        mesh.layers
            .iter()
            .filter(|(_, buffers)| !buffers.quads.is_empty())
            .map(|(layer, buffers)| self.encode_layer(*layer, &buffers.quads))
            .collect()
    }
}
