//! Voxel backend for Quasar's world model.
//!
//! * [`policy`]: section policies; [`SectionPolicy::minecraft`] is
//!   Minecraft's paletted 16x16x16 sections with nibble light.
//! * [`light`]: block and sky light with Minecraft's rules and a
//!   reproducible propagation order, over `quasar-voxel`'s propagator.
//! * [`generate`]: a staged generation pipeline (status pyramid) that runs
//!   waves of tasks on the job pool with thread-count-independent results.
//! * [`codec`]: a chunk-column codec for `quasar-world` stores.
//! * [`conformance`]: the Minecraft-policy conformance kit that ports run
//!   against their own block registry.
//! * [`structure`]: named-block structures (prefabs) saved as JSON, which
//!   games stamp into their worlds and the editor's voxel tools edit.

pub mod codec;
pub mod conformance;
pub mod generate;
pub mod light;
pub mod policy;
pub mod structure;

pub use codec::{Column, ColumnCodec};
pub use generate::{Pipeline, Stage, StageCtx, minecraft_stages};
pub use light::{BlockLightRules, Height, LightEngine, LightProperties, LightStats, SkyLightRules};
pub use policy::{SectionChannels, SectionPolicy, words_for};
