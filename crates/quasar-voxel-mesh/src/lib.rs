//! Renderer-neutral voxel extraction.
//!
//! Extractors read padded [`quasar_voxel::Snapshot`]s and write into a
//! [`MeshSink`] in deterministic order:
//!
//! * [`CulledModelExtractor`]: per-block model quads with injectable
//!   [`ModelSource`], [`FacePolicy`], [`ShadeSource`], [`LayerRouter`] and
//!   [`IterationOrder`]. The path for games that must reproduce a reference
//!   mesher exactly.
//! * [`GreedyExtractor`]: binary greedy meshing of full cubes.
//! * [`SurfaceNetsExtractor`]: smooth density surfaces with material blending
//!   and LOD seam skirts.
//! * `BevelExtractor` (feature `bevel`): full cubes with chamfered edges and
//!   chipped corners.
//! * [`FluidExtractor`]: fluid surfaces from a kind and a level per cell,
//!   with sloped tops that flow downhill.
//! * [`HeightfieldMesher`]: coarse blocky heightfields for far terrain
//!   beyond the loaded area.
//! * [`LayeredMesher`]: far terrain from columns with several solid spans
//!   (overhangs, caves, floating islands), split into packable slices.
//!
//! Output encodes to compact GPU formats ([`PackedQuad`], [`ModelVertex`],
//! [`PackedSmoothVertex`]) with matching WGSL decoders in [`WGSL_FORMATS`];
//! translucent quads sort with a [`TranslucentSorter`].
#[cfg(feature = "bevel")]
mod bevel;
mod culled;
mod fluid;
mod format;
mod greedy;
mod heightfield;
mod layered;
mod quad;
#[cfg(feature = "jobs")]
mod queue;
mod smooth;
mod sort;

#[cfg(feature = "bevel")]
pub use bevel::{BevelExtractor, BevelInput, BevelOptions};
pub use culled::{
    CatalogFaces, CatalogLayers, CatalogModels, CellContext, CellEmitter, CellInfo, CulledInput,
    CulledModelExtractor, ExtractStats, FacePolicy, IterationOrder, LayerRouter, ModelLibrary,
    ModelQuad, ModelSource, ShadeInput, ShadeSource, VariantModels, VertexShade, box_quads,
    cube_face, cube_quad, opaque_table, position_hash,
};
pub use fluid::{FluidCells, FluidExtractor, FluidInput, FluidOptions, FluidStyle};
pub use format::{
    GpuLayer, MAX_MATERIAL, ModelVertex, POSITION_BIAS, POSITION_SCALE, PackError, PackedQuad,
    PackedSmoothVertex, UV_SCALE, WGSL_FORMATS, canonical_corners, canonical_swaps, oct_decode,
    oct_encode, packed_uv,
};
pub use greedy::{
    CatalogGreedy, GREEDY_MAX_MATERIAL, GreedyExtractor, GreedyMaterials, GreedyOptions,
};
pub use heightfield::{Column, ColumnSampler, HeightfieldMesher};
pub use layered::{LAYER_SLICE, LayerSampler, LayeredMesher, LayeredSlice, LayeredTile, Segment};
pub use quad::{
    CountingSink, FineShade, LayerBuffers, MeshBuffers, MeshSink, Quad, SmoothVertex, record_mesh,
};
#[cfg(feature = "jobs")]
pub use queue::{RemeshQueue, Remeshed};
pub use smooth::{SmoothOptions, SmoothStats, SurfaceNetsExtractor};
pub use sort::{CentroidSorter, PlaneSorter, SortKey, TranslucentSorter};
