//! Java-compatible algorithms for parity ports.
//!
//! An optional crate (decision 2 in `docs/engine-layer.md`): core Quasar
//! crates provide the mechanisms (RNG streams, ordered collections, math
//! policies) and this crate provides the Java-specific algorithms a
//! Minecraft port plugs into them, so Quasar's own voxel fixture can test
//! them.
//!
//! * [`JavaRandom`]: `java.util.Random`, bit-exact including
//!   `nextInt(bound)`, `nextDouble` and `nextGaussian`.
//! * [`strict_log`]: `StrictMath.log` (fdlibm), which `nextGaussian` uses.
//! * [`FastutilSet`]: insertion, removal, rehash and iteration order of
//!   fastutil's `IntOpenHashSet`, `LongOpenHashSet` and `ObjectOpenHashSet`.
//! * [`MthTable`]: Minecraft's `Mth.sin`/`Mth.cos` lookup table as a
//!   [`MathPolicy`](quasar_core::MathPolicy).
//! * [`Xoroshiro128PlusPlus`]: Minecraft's `XoroshiroRandomSource`.
//! * [`LegacyRandomSource`], [`WorldgenRandom`], the positional factories
//!   and [`mth_get_seed`]: Minecraft's other random sources, behind the
//!   [`MinecraftRandomSource`] trait.
//!
//! `JavaRandom`, `strict_log`, `FastutilSet` and the sine table are checked
//! against vectors produced by a real JVM and fastutil 8.5.12
//! (`tests/data/Gen.java`). The Minecraft sources are checked against a real
//! Minecraft 1.21.10 server jar (`tests/data/MinecraftGen.java`).

mod fastutil;
mod minecraft;
mod mth;
mod random;
mod strict;
mod xoroshiro;

pub use fastutil::{FastutilKey, FastutilSet, JavaObject, java_string_hash};
pub use minecraft::{
    LegacyPositionalRandomFactory, LegacyRandomSource, LogFn, MarsagliaPolarGaussian,
    MinecraftRandomSource, WorldgenRandom, XoroshiroPositionalRandomFactory, mth_get_seed,
    seed_slime_chunk,
};
pub use mth::MthTable;
#[cfg(feature = "hotspot")]
pub use quasar_compat_hotspot::hotspot_log;
pub use random::JavaRandom;
pub use strict::strict_log;
pub use xoroshiro::Xoroshiro128PlusPlus;
