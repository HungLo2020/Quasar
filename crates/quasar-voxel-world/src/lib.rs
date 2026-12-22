//! Voxel backend for Quasar's world model.
//!
//! * [`policy`]: section policies: how chunks store blocks (palette widths,
//!   word packing) and light (nibbles or bytes).
//! * [`light`]: configurable light: levels, colour channels, a sky from any
//!   direction or none, blocks that stop light on some sides, optional
//!   bounds and a reproducible update order, over `quasar-voxel`'s
//!   propagator.
//! * [`grid_light`]: light between grids: ships and other moving grids get
//!   the light around them, and cast shadows and light in return.
//! * [`generate`]: a staged generation pipeline (status pyramid) that runs
//!   waves of tasks on the job pool with thread-count-independent results.
//! * [`codec`]: a chunk-column codec for `quasar-world` stores.
//! * [`conformance`]: a kit games run from their own tests to check their
//!   section policy and light rules against independent references.
//! * [`grids`]: saving moving grids and sharing them with other players.
//! * `live` (feature `live`): a running block world that loads, lights,
//!   meshes and edits the chunks around its viewers.
//! * [`sculpt`]: a round or square brush that adds, removes, paints and
//!   smooths blocks.
//! * [`structure`]: named-block structures (prefabs) saved as JSON, which
//!   games stamp into their worlds and the editor's voxel tools edit.

pub mod codec;
pub mod conformance;
mod covered;
pub mod generate;
pub mod grid_light;
pub mod grids;
pub mod light;
#[cfg(feature = "live")]
pub mod live;
pub mod policy;
pub mod sculpt;
pub mod structure;

pub use codec::{Column, ColumnCodec};
pub use covered::{CoveredCell, LightOverlay};
pub use generate::{Pipeline, Stage, StageCtx};
pub use grid_light::{
    GridLight, GridLightStats, GridPlace, LightHost, LitGrid, OpenSpace, light_grids,
};
pub use light::{
    Bounds, LightChannels, LightConfig, LightEngine, LightKind, LightProperties, LightRules,
    LightStats, Sky,
};
pub use policy::{SectionChannels, SectionPolicy, words_for};
/// Re-exported for [`Sky::up`].
pub use quasar_voxel::Up;
