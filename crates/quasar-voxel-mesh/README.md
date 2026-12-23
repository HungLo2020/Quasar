# quasar-voxel-mesh

Renderer-neutral voxel extraction.

Extractors read padded `quasar_voxel::Snapshot`s and write into a
`MeshSink` in deterministic order:

* `CulledModelExtractor`: per-block model quads with injectable
  `ModelSource`, `FacePolicy`, `ShadeSource`, `LayerRouter` and
  `IterationOrder`, neighbour-aware models (`quads_in` with a
  `CellContext`), per-cell `CellEmitter`s in the same walk (`FluidCells`),
  and per-vertex colours and a game payload on each quad. The path for
  games that must reproduce a reference mesher exactly.
* `GreedyExtractor`: binary greedy meshing of full cubes.
* `SurfaceNetsExtractor`: smooth density surfaces with material blending
  and LOD seam skirts.
* `BevelExtractor` (feature `bevel`): full cubes with chamfered edges and
  chipped corners.
* `FluidExtractor`: fluid surfaces from a kind and a level per cell,
  with sloped tops that flow downhill.
* `HeightfieldMesher`: coarse blocky heightfields for far terrain
  beyond the loaded area.
* `LayeredMesher`: far terrain from columns with several solid spans
  (overhangs, caves, floating islands), split into packable slices.

Output encodes to compact GPU formats (`PackedQuad`, `ModelVertex`,
`PackedSmoothVertex`) with matching WGSL decoders in `WGSL_FORMATS`;
translucent quads sort with a `TranslucentSorter`.

## Using it

```toml
[dependencies]
quasar-voxel-mesh = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `voxel-mesh` feature (`quasar::voxel_mesh`).

Guide: [Voxels](../../docs/voxel.md). All crates: [docs/crates.md](../../docs/crates.md).
