//! A running block world (feature `live`): [`Voxels`] loads, lights, meshes
//! and edits the chunks around whoever looks at them.
//!
//! Every step has a part a game can swap, all given in [`VoxelSetup`]:
//!
//! | Step | Part | Without one |
//! |---|---|---|
//! | what blocks there are | [`BlockSet`], from a TOML file or code | |
//! | terrain | any [`VoxelSource`](quasar_voxel::VoxelSource), or [`VoxelSetup::with_hills`] | empty |
//! | light | [`VoxelLight`] | the block set's |
//! | geometry | [`VoxelMesher`] | cubes, boxes, crosses and models |
//! | more data in each cell | [`VoxelSetup::schema`] | |
//!
//! It knows nothing of entities, windows or the GPU. As the `VoxelWorld`
//! component (`quasar-systems`, feature `voxel`) it runs by itself in a
//! game; a game with a loop of its own can also call it directly:
//!
//! ```
//! use quasar_math::{IVec3, Vec3};
//! use quasar_voxel_world::live::{BlockSet, Viewer, VoxelSetup, Voxels, VoxelsConfig};
//!
//! let blocks = BlockSet::from_toml(
//!     r##"
//!     [[block]]
//!     name = "stone"
//!     color = "#8a8a8a"
//!     [[block]]
//!     name = "lamp"
//!     color = "#ffe0a0"
//!     light = 14
//!     "##,
//! )
//! .unwrap();
//! let mut voxels = Voxels::new(VoxelSetup::new(blocks), VoxelsConfig::default());
//! voxels.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
//! voxels.settle();
//! let at = IVec3::new(3, 4, 5);
//! voxels.set(at, "lamp").unwrap();
//! assert_eq!(voxels.name(at), "lamp");
//! assert_eq!(voxels.light(at + IVec3::X).block, 13);
//! ```
mod blocks;
mod changes;
mod check;
mod ground;
mod light;
mod mesh;
mod versions;
mod voxels;

pub use blocks::{BlockSet, Tile, TileImage};
pub use changes::{VoxelChanges, VoxelSnapshot};
pub use check::{Mismatch, Mismatches};
pub use light::{Fall, VoxelLight};
pub use mesh::{BlockMesher, MeshFeed, MeshInput, MeshReader, MeshUpdate, VoxelMesher};
pub use quasar_voxel_view::Viewer;
pub use voxels::{
    CellLight, ChunkState, EDGE, FarGround, VoxelChannels, VoxelSetup, VoxelStats, VoxelTimings,
    Voxels, VoxelsConfig,
};
