//! Pluggable random numbers for deterministic simulations: Quasar's
//! [`Rng`](crate::Rng), or a game's own generator.
//!
//! Rust never fuses or reorders floating-point operations on its own (no
//! fast-math), so plain IEEE `f32`/`f64` code is reproducible on one
//! platform; deterministic code must still avoid `mul_add` and
//! platform-dependent intrinsics.

/// A source of random bits. Algorithms that need a specific derivation of
/// bounded integers or floats (for example Java's `nextInt(bound)`) provide
/// it on their own type; this trait is the common denominator that streams
/// and hashing use.
pub trait RandomSource: Send + Sync + 'static {
    /// The next 32 random bits.
    fn next_u32(&mut self) -> u32;
    /// The next 64 random bits.
    fn next_u64(&mut self) -> u64;
    /// The generator's full state, for state hashing and snapshots.
    fn state_words(&self) -> Vec<u64>;
}

impl RandomSource for crate::Rng {
    fn next_u32(&mut self) -> u32 {
        crate::Rng::next_u32(self)
    }
    fn next_u64(&mut self) -> u64 {
        crate::Rng::next_u64(self)
    }
    fn state_words(&self) -> Vec<u64> {
        self.state().to_vec()
    }
}
