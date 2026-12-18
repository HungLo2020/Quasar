//! Brush world backend for map-based games (Black Ops-shaped).
//!
//! * [`map`]: convex brushes with content flags, convex cells joined by
//!   portals, static props, and a versioned JSON map format with
//!   validation.
//! * [`tree`]: the collision tree (axis-aligned splits over brush bounds).
//! * [`trace`]: box and ray traces with Quake/Call of Duty clip semantics
//!   (enter/leave fractions, surface epsilon, start-solid and all-solid).
//! * [`vis`]: portal visibility: cells and props seen from an eye.
//!
//! Every query visits solids, cells and portals in index order, so results
//! are reproducible. Props group into `quasar-world` cells for region
//! streaming ([`BrushMap::prop_regions`]).

pub mod geom;
pub mod map;
pub mod trace;
pub mod tree;
pub mod vis;

pub use geom::{Aabb, Plane};
pub use map::{Brush, BrushMap, Cell, MapError, MapFile, Portal, Shape, StaticProp, contents};
pub use trace::Trace;
pub use vis::{Frustum, frustum};
