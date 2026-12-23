#![doc = include_str!("../README.md")]
mod geometry;
mod grid;
#[cfg(feature = "math")]
mod math;

pub use geometry::{Aabb, ClipDepth, Frustum, Plane, Ray};
pub use grid::{
    GridConfig, GridMemory, Neighbor, RayHit, SpatialError, SpatialGrid, SpatialResult,
};

/// Convenience alias for a two-dimensional AABB.
pub type Aabb2 = Aabb<2>;
/// Convenience alias for a three-dimensional AABB.
pub type Aabb3 = Aabb<3>;
/// Convenience alias for a two-dimensional ray.
pub type Ray2 = Ray<2>;
/// Convenience alias for a three-dimensional ray.
pub type Ray3 = Ray<3>;
/// Convenience alias for a two-dimensional frustum.
pub type Frustum2 = Frustum<2>;
/// Convenience alias for a three-dimensional frustum.
pub type Frustum3 = Frustum<3>;
/// Convenience alias for a two-dimensional grid.
pub type SpatialGrid2<T> = SpatialGrid<2, T>;
/// Convenience alias for a three-dimensional grid.
pub type SpatialGrid3<T> = SpatialGrid<3, T>;
