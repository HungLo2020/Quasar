//! Pluggable random-number and math policies for deterministic simulations.
//!
//! Parity ports must reproduce an original game's random draws and math
//! exactly. Core Quasar code takes these as policies: [`RandomSource`] for
//! generators (Quasar's [`Rng`](crate::Rng) by default, Java's `Random` or a
//! game's own generator through `quasar-compat-java` or the game) and
//! [`MathPolicy`] for functions an original computed with tables or its own
//! approximations.
//!
//! Rust never fuses or reorders floating-point operations on its own (no
//! fast-math), so plain IEEE `f32`/`f64` code is reproducible on one
//! platform; deterministic code must still avoid `mul_add` and
//! platform-dependent intrinsics unless the original used them.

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

/// Math functions whose exact results a simulation depends on.
pub trait MathPolicy: Send + Sync + 'static {
    /// Sine of `radians`.
    fn sin(&self, radians: f32) -> f32;
    /// Cosine of `radians`.
    fn cos(&self, radians: f32) -> f32;
    /// Square root.
    fn sqrt(&self, value: f32) -> f32 {
        value.sqrt()
    }
    /// Two-argument arctangent.
    fn atan2(&self, y: f64, x: f64) -> f64 {
        y.atan2(x)
    }
}

/// The standard library's functions.
#[derive(Clone, Copy, Debug, Default)]
pub struct StdMath;

impl MathPolicy for StdMath {
    fn sin(&self, radians: f32) -> f32 {
        radians.sin()
    }
    fn cos(&self, radians: f32) -> f32 {
        radians.cos()
    }
}
