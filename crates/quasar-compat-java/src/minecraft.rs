//! Minecraft's own random sources (`net.minecraft.world.level.levelgen`):
//! `LegacyRandomSource`, the positional factories, `WorldgenRandom` and
//! `Mth.getSeed`, checked against a real Minecraft 1.21.10 run
//! (`tests/data/MinecraftGen.java`).

use crate::xoroshiro::Xoroshiro128PlusPlus;
use quasar_core::RandomSource;

const MULTIPLIER: i64 = 0x5_DEEC_E66D;
const ADDEND: i64 = 0xB;
const MASK: i64 = (1 << 48) - 1;

/// `BitRandomSource`'s and `XoroshiroRandomSource`'s double unit, 2^-53.
///
/// Minecraft writes it as the float literal `1.110223E-16F`, but every use
/// is `(double) bits * 1.110223E-16F`, which Java evaluates in double
/// arithmetic (the bytecode is `l2d; ldc2_w 1.1102230246251565E-16; dmul`),
/// so draws have full double precision.
pub(crate) const DOUBLE_UNIT: f64 = 1.110_223_024_625_156_5e-16;
/// `BitRandomSource.FLOAT_UNIT`, 2^-24.
pub(crate) const FLOAT_UNIT: f32 = 5.960_464_5e-8;

/// A natural logarithm for [`MarsagliaPolarGaussian`].
///
/// Minecraft calls `Math.log`, which HotSpot on x86-64 replaces with its
/// own hand-written routine. That routine differs from `StrictMath.log`
/// ([`strict_log`](crate::strict_log)) in the last bit for roughly 7% of
/// the arguments a Gaussian draw needs, so bit-exact Gaussians need a port
/// of HotSpot's routine: `quasar_compat_hotspot::hotspot_log`, re-exported
/// here with the `hotspot` feature. That crate is GPL-2.0-only (it ports
/// HotSpot's code), so it is opt-in. [`strict_log`] is a close, portable
/// stand-in when exact parity isn't needed.
///
/// [`strict_log`]: crate::strict_log
pub type LogFn = fn(f64) -> f64;

/// Minecraft's `RandomSource` interface, implemented by
/// [`LegacyRandomSource`], [`Xoroshiro128PlusPlus`] and [`WorldgenRandom`].
pub trait MinecraftRandomSource {
    /// `setSeed(seed)`. Also drops a cached Gaussian.
    fn set_seed(&mut self, seed: i64);
    /// `nextInt()`.
    fn next_int(&mut self) -> i32;
    /// `nextInt(bound)`.
    ///
    /// # Panics
    /// If `bound <= 0`, like Minecraft's `IllegalArgumentException`.
    fn next_int_bounded(&mut self, bound: i32) -> i32;
    /// `nextLong()`.
    fn next_long(&mut self) -> i64;
    /// `nextBoolean()`.
    fn next_boolean(&mut self) -> bool;
    /// `nextFloat()`.
    fn next_float(&mut self) -> f32;
    /// `nextDouble()`.
    fn next_double(&mut self) -> f64;
    /// `nextGaussian()`, with `log` standing in for `Math.log` (see
    /// [`LogFn`]).
    fn next_gaussian(&mut self, log: LogFn) -> f64;
    /// `nextGaussian()` exactly as Minecraft computes it on x86-64 HotSpot
    /// (Intel processors), using `hotspot_log`.
    #[cfg(feature = "hotspot")]
    fn next_gaussian_hotspot(&mut self) -> f64 {
        self.next_gaussian(quasar_compat_hotspot::hotspot_log)
    }
    /// `consumeCount(count)`: draws and drops `count` values.
    fn consume_count(&mut self, count: i32) {
        for _ in 0..count {
            self.next_int();
        }
    }
    /// The bits `WorldgenRandom.next(bits)` takes from this source: the top
    /// bits of `nextLong()`, except for a legacy source, whose own LCG step
    /// is used.
    #[doc(hidden)]
    fn worldgen_next(&mut self, bits: u32) -> i32 {
        ((self.next_long() as u64) >> (64 - bits)) as i32
    }
}

/// Minecraft's `MarsagliaPolarGaussian`: the polar method over a source's
/// `nextDouble`, with the second value cached until the next draw or reset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MarsagliaPolarGaussian {
    next: Option<f64>,
}

impl MarsagliaPolarGaussian {
    /// A gaussian with nothing cached.
    pub const fn new() -> Self {
        Self { next: None }
    }

    /// From a cached value (`None` for none).
    pub const fn with_cached(cached: Option<f64>) -> Self {
        Self { next: cached }
    }

    /// The cached second value, if any.
    pub fn cached(&self) -> Option<f64> {
        self.next
    }

    /// `reset()`: drops the cached value.
    #[inline]
    pub fn reset(&mut self) {
        self.next = None;
    }

    /// `nextGaussian()`, drawing doubles from `next_double`.
    pub fn next(&mut self, mut next_double: impl FnMut() -> f64, log: LogFn) -> f64 {
        if let Some(g) = self.next.take() {
            return g;
        }
        loop {
            let v1 = 2.0 * next_double() - 1.0;
            let v2 = 2.0 * next_double() - 1.0;
            let s = v1 * v1 + v2 * v2;
            if s < 1.0 && s != 0.0 {
                let multiplier = (-2.0 * log(s) / s).sqrt();
                self.next = Some(v2 * multiplier);
                return v1 * multiplier;
            }
        }
    }
}

/// `BitRandomSource`'s derivations from `next(bits)`.
#[inline]
fn bit_next_int_bounded(bound: i32, mut next: impl FnMut(u32) -> i32) -> i32 {
    assert!(bound > 0, "Bound must be positive");
    if bound & (bound - 1) == 0 {
        return ((i64::from(bound) * i64::from(next(31))) >> 31) as i32;
    }
    loop {
        let u = next(31);
        let r = u % bound;
        if u.wrapping_sub(r).wrapping_add(bound - 1) >= 0 {
            return r;
        }
    }
}

#[inline]
fn bit_next_long(mut next: impl FnMut(u32) -> i32) -> i64 {
    let hi = next(32);
    let lo = next(32);
    (i64::from(hi) << 32).wrapping_add(i64::from(lo))
}

#[inline]
fn bit_next_double(mut next: impl FnMut(u32) -> i32) -> f64 {
    let hi = next(26);
    let lo = next(27);
    ((i64::from(hi) << 27) + i64::from(lo)) as f64 * DOUBLE_UNIT
}

/// Minecraft's `LegacyRandomSource`: `java.util.Random`'s LCG with
/// Minecraft's own derivations (`BitRandomSource`) and Gaussian.
///
/// It differs from [`JavaRandom`](crate::JavaRandom) in `nextGaussian`,
/// which uses `Math.log` rather than `StrictMath.log` (see [`LogFn`]), and
/// in `setSeed`, which drops the cached Gaussian as `Random` does too.
/// Bounded ints, longs, floats and doubles draw the same values as
/// `java.util.Random`.
#[derive(Clone, Debug, PartialEq)]
pub struct LegacyRandomSource {
    seed: i64,
    gaussian: MarsagliaPolarGaussian,
}

impl LegacyRandomSource {
    /// `new LegacyRandomSource(seed)`.
    pub fn new(seed: i64) -> Self {
        Self {
            seed: (seed ^ MULTIPLIER) & MASK,
            gaussian: MarsagliaPolarGaussian::new(),
        }
    }

    /// Continues from a raw (already scrambled) 48-bit state and a cached
    /// Gaussian, as returned by [`state`](Self::state) and
    /// [`cached_gaussian`](Self::cached_gaussian).
    pub fn from_state(raw: i64, cached_gaussian: Option<f64>) -> Self {
        Self {
            seed: raw & MASK,
            gaussian: MarsagliaPolarGaussian::with_cached(cached_gaussian),
        }
    }

    /// The internal 48-bit state (already scrambled).
    #[inline]
    pub fn state(&self) -> i64 {
        self.seed
    }

    /// The cached second Gaussian, if any.
    pub fn cached_gaussian(&self) -> Option<f64> {
        self.gaussian.cached()
    }

    /// `next(bits)`: one LCG step.
    #[inline]
    pub fn next_bits(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(MULTIPLIER).wrapping_add(ADDEND) & MASK;
        (self.seed >> (48 - bits)) as i32
    }

    /// `fork()`.
    pub fn fork(&mut self) -> Self {
        Self::new(MinecraftRandomSource::next_long(self))
    }

    /// `forkPositional()`.
    pub fn fork_positional(&mut self) -> LegacyPositionalRandomFactory {
        LegacyPositionalRandomFactory::new(MinecraftRandomSource::next_long(self))
    }
}

impl MinecraftRandomSource for LegacyRandomSource {
    fn set_seed(&mut self, seed: i64) {
        self.seed = (seed ^ MULTIPLIER) & MASK;
        self.gaussian.reset();
    }
    #[inline]
    fn next_int(&mut self) -> i32 {
        self.next_bits(32)
    }
    #[inline]
    fn next_int_bounded(&mut self, bound: i32) -> i32 {
        bit_next_int_bounded(bound, |b| self.next_bits(b))
    }
    #[inline]
    fn next_long(&mut self) -> i64 {
        bit_next_long(|b| self.next_bits(b))
    }
    #[inline]
    fn next_boolean(&mut self) -> bool {
        self.next_bits(1) != 0
    }
    #[inline]
    fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * FLOAT_UNIT
    }
    #[inline]
    fn next_double(&mut self) -> f64 {
        bit_next_double(|b| self.next_bits(b))
    }
    fn next_gaussian(&mut self, log: LogFn) -> f64 {
        let mut gaussian = self.gaussian;
        let g = gaussian.next(|| MinecraftRandomSource::next_double(self), log);
        self.gaussian = gaussian;
        g
    }
    #[inline]
    fn worldgen_next(&mut self, bits: u32) -> i32 {
        self.next_bits(bits)
    }
}

impl RandomSource for LegacyRandomSource {
    fn next_u32(&mut self) -> u32 {
        MinecraftRandomSource::next_int(self) as u32
    }
    fn next_u64(&mut self) -> u64 {
        MinecraftRandomSource::next_long(self) as u64
    }
    fn state_words(&self) -> Vec<u64> {
        vec![
            self.seed as u64,
            self.gaussian.cached().map_or(u64::MAX, f64::to_bits),
        ]
    }
}

/// `Mth.getSeed(x, y, z)`: the position hash the positional factories use.
#[inline]
pub fn mth_get_seed(x: i32, y: i32, z: i32) -> i64 {
    let mut l = i64::from(x.wrapping_mul(3_129_871))
        ^ i64::from(z).wrapping_mul(116_129_781)
        ^ i64::from(y);
    l = l
        .wrapping_mul(l)
        .wrapping_mul(42_317_861)
        .wrapping_add(l.wrapping_mul(11));
    l >> 16
}

/// `LegacyRandomSource.LegacyPositionalRandomFactory`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LegacyPositionalRandomFactory {
    seed: i64,
}

impl LegacyPositionalRandomFactory {
    /// A factory over `seed` (what `forkPositional` draws).
    pub const fn new(seed: i64) -> Self {
        Self { seed }
    }

    /// The factory's seed.
    pub const fn seed(&self) -> i64 {
        self.seed
    }

    /// `at(x, y, z)`.
    pub fn at(&self, x: i32, y: i32, z: i32) -> LegacyRandomSource {
        LegacyRandomSource::new(mth_get_seed(x, y, z) ^ self.seed)
    }

    /// `fromHashOf(name)`: Java's `String.hashCode` mixed into the seed.
    pub fn from_hash_of(&self, name: &str) -> LegacyRandomSource {
        LegacyRandomSource::new(i64::from(crate::java_string_hash(name)) ^ self.seed)
    }

    /// `fromSeed(seed)`.
    pub fn from_seed(&self, seed: i64) -> LegacyRandomSource {
        LegacyRandomSource::new(seed)
    }
}

/// `XoroshiroRandomSource.XoroshiroPositionalRandomFactory`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct XoroshiroPositionalRandomFactory {
    seed_lo: i64,
    seed_hi: i64,
}

impl XoroshiroPositionalRandomFactory {
    /// A factory over `(seed_lo, seed_hi)` (what `forkPositional` draws).
    pub const fn new(seed_lo: i64, seed_hi: i64) -> Self {
        Self { seed_lo, seed_hi }
    }

    /// The factory's seeds `(lo, hi)`.
    pub const fn seeds(&self) -> (i64, i64) {
        (self.seed_lo, self.seed_hi)
    }

    /// `at(x, y, z)`.
    pub fn at(&self, x: i32, y: i32, z: i32) -> Xoroshiro128PlusPlus {
        Xoroshiro128PlusPlus::from_state(
            (mth_get_seed(x, y, z) ^ self.seed_lo) as u64,
            self.seed_hi as u64,
        )
    }

    /// `fromSeed(seed)`.
    pub fn from_seed(&self, seed: i64) -> Xoroshiro128PlusPlus {
        Xoroshiro128PlusPlus::from_state((seed ^ self.seed_lo) as u64, (seed ^ self.seed_hi) as u64)
    }
}

/// Minecraft's `WorldgenRandom`: a wrapper over another source with the
/// world-generation seeding helpers and a draw counter.
///
/// Like Minecraft, it keeps its own Gaussian cache over its own
/// `nextDouble`, and `set_seed` reseeds the wrapped source without
/// dropping that cache.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldgenRandom<R> {
    inner: R,
    count: i32,
    gaussian: MarsagliaPolarGaussian,
}

impl<R: MinecraftRandomSource> WorldgenRandom<R> {
    /// `new WorldgenRandom(source)`.
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            count: 0,
            gaussian: MarsagliaPolarGaussian::new(),
        }
    }

    /// The wrapped source.
    pub fn inner(&self) -> &R {
        &self.inner
    }

    /// The wrapped source, mutably (`fork`, `forkPositional` and raw draws
    /// go to it, as in Minecraft).
    pub fn inner_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Unwraps the source.
    pub fn into_inner(self) -> R {
        self.inner
    }

    /// `getCount()`: how many times `next(bits)` ran.
    pub fn count(&self) -> i32 {
        self.count
    }

    /// `next(bits)`.
    #[inline]
    pub fn next_bits(&mut self, bits: u32) -> i32 {
        self.count = self.count.wrapping_add(1);
        self.inner.worldgen_next(bits)
    }

    /// `setDecorationSeed(levelSeed, minChunkBlockX, minChunkBlockZ)`.
    pub fn set_decoration_seed(&mut self, level_seed: i64, x: i32, z: i32) -> i64 {
        self.set_seed(level_seed);
        let a = MinecraftRandomSource::next_long(self) | 1;
        let b = MinecraftRandomSource::next_long(self) | 1;
        let seed = i64::from(x)
            .wrapping_mul(a)
            .wrapping_add(i64::from(z).wrapping_mul(b))
            ^ level_seed;
        self.set_seed(seed);
        seed
    }

    /// `setFeatureSeed(decorationSeed, index, step)`.
    pub fn set_feature_seed(&mut self, decoration_seed: i64, index: i32, step: i32) {
        let seed = decoration_seed
            .wrapping_add(i64::from(index))
            .wrapping_add(i64::from(10_000i32.wrapping_mul(step)));
        self.set_seed(seed);
    }

    /// `setLargeFeatureSeed(levelSeed, chunkX, chunkZ)`.
    pub fn set_large_feature_seed(&mut self, level_seed: i64, chunk_x: i32, chunk_z: i32) {
        self.set_seed(level_seed);
        let a = MinecraftRandomSource::next_long(self);
        let b = MinecraftRandomSource::next_long(self);
        let seed =
            i64::from(chunk_x).wrapping_mul(a) ^ i64::from(chunk_z).wrapping_mul(b) ^ level_seed;
        self.set_seed(seed);
    }

    /// `setLargeFeatureWithSalt(levelSeed, x, z, salt)`.
    pub fn set_large_feature_with_salt(&mut self, level_seed: i64, x: i32, z: i32, salt: i32) {
        let seed = i64::from(x)
            .wrapping_mul(341_873_128_712)
            .wrapping_add(i64::from(z).wrapping_mul(132_897_987_541))
            .wrapping_add(level_seed)
            .wrapping_add(i64::from(salt));
        self.set_seed(seed);
    }
}

/// `WorldgenRandom.seedSlimeChunk(chunkX, chunkZ, levelSeed, salt)`.
pub fn seed_slime_chunk(
    chunk_x: i32,
    chunk_z: i32,
    level_seed: i64,
    salt: i64,
) -> LegacyRandomSource {
    let x = chunk_x;
    let z = chunk_z;
    let seed = level_seed
        .wrapping_add(i64::from(x.wrapping_mul(x).wrapping_mul(4_987_142)))
        .wrapping_add(i64::from(x.wrapping_mul(5_947_611)))
        .wrapping_add(i64::from(z.wrapping_mul(z)).wrapping_mul(4_392_871))
        .wrapping_add(i64::from(z.wrapping_mul(389_711)))
        ^ salt;
    LegacyRandomSource::new(seed)
}

impl<R: MinecraftRandomSource> MinecraftRandomSource for WorldgenRandom<R> {
    fn set_seed(&mut self, seed: i64) {
        self.inner.set_seed(seed);
    }
    #[inline]
    fn next_int(&mut self) -> i32 {
        self.next_bits(32)
    }
    #[inline]
    fn next_int_bounded(&mut self, bound: i32) -> i32 {
        bit_next_int_bounded(bound, |b| self.next_bits(b))
    }
    #[inline]
    fn next_long(&mut self) -> i64 {
        bit_next_long(|b| self.next_bits(b))
    }
    #[inline]
    fn next_boolean(&mut self) -> bool {
        self.next_bits(1) != 0
    }
    #[inline]
    fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * FLOAT_UNIT
    }
    #[inline]
    fn next_double(&mut self) -> f64 {
        bit_next_double(|b| self.next_bits(b))
    }
    fn next_gaussian(&mut self, log: LogFn) -> f64 {
        let mut gaussian = self.gaussian;
        let g = gaussian.next(|| MinecraftRandomSource::next_double(self), log);
        self.gaussian = gaussian;
        g
    }
}
