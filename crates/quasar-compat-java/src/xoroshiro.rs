use crate::minecraft::{
    DOUBLE_UNIT, FLOAT_UNIT, LogFn, MarsagliaPolarGaussian, MinecraftRandomSource,
    XoroshiroPositionalRandomFactory,
};
use quasar_core::RandomSource;

/// Minecraft's `XoroshiroRandomSource`: xoroshiro128++ seeded through
/// `RandomSupport.upgradeSeedTo128bit`, with Minecraft's derivations of
/// bounded ints, floats, doubles and Gaussians.
///
/// Checked against a real Minecraft 1.21.10 run
/// (`tests/data/MinecraftGen.java`).
#[derive(Clone, Debug, PartialEq)]
pub struct Xoroshiro128PlusPlus {
    lo: u64,
    hi: u64,
    gaussian: MarsagliaPolarGaussian,
}

fn mix_stafford13(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

impl Xoroshiro128PlusPlus {
    /// `new XoroshiroRandomSource(lo, hi)`: from a 128-bit state. An
    /// all-zero state is replaced as Minecraft does.
    pub fn from_state(lo: u64, hi: u64) -> Self {
        if lo == 0 && hi == 0 {
            Self::from_raw(0x9E37_79B9_7F4A_7C15, 0x6A09_E667_F3BC_C909)
        } else {
            Self::from_raw(lo, hi)
        }
    }

    /// Continues from a raw state exactly as given, including all-zero
    /// (for handing a running generator's [`state`](Self::state) across a
    /// boundary and back). No Gaussian is cached.
    pub const fn from_raw(lo: u64, hi: u64) -> Self {
        Self {
            lo,
            hi,
            gaussian: MarsagliaPolarGaussian::new(),
        }
    }

    /// `new XoroshiroRandomSource(long seed)`.
    pub fn new(seed: i64) -> Self {
        let lo = (seed as u64) ^ 0x6A09_E667_F3BC_C909;
        let hi = lo.wrapping_add(0x9E37_79B9_7F4A_7C15);
        Self::from_state(mix_stafford13(lo), mix_stafford13(hi))
    }

    /// The state `(lo, hi)`.
    #[inline]
    pub fn state(&self) -> (u64, u64) {
        (self.lo, self.hi)
    }

    /// The cached second Gaussian, if any.
    pub fn cached_gaussian(&self) -> Option<f64> {
        self.gaussian.cached()
    }

    /// Restores a cached Gaussian (with [`from_raw`](Self::from_raw)).
    pub fn with_cached_gaussian(mut self, cached: Option<f64>) -> Self {
        self.gaussian = MarsagliaPolarGaussian::with_cached(cached);
        self
    }

    /// `setSeed(seed)`: reseeds and drops a cached Gaussian.
    pub fn set_seed(&mut self, seed: i64) {
        *self = Self::new(seed);
    }

    /// `nextLong()`.
    #[inline]
    pub fn next_long(&mut self) -> i64 {
        let l = self.lo;
        let mut m = self.hi;
        let n = l.wrapping_add(m).rotate_left(17).wrapping_add(l);
        m ^= l;
        self.lo = l.rotate_left(49) ^ m ^ (m << 21);
        self.hi = m.rotate_left(28);
        n as i64
    }

    /// `nextBits(bits)`: the top `bits` of `nextLong()`.
    #[inline]
    pub fn next_bits(&mut self, bits: u32) -> u64 {
        (self.next_long() as u64) >> (64 - bits)
    }

    /// `nextInt()`.
    #[inline]
    pub fn next_int(&mut self) -> i32 {
        self.next_long() as i32
    }

    /// `nextInt(bound)` (Lemire's method, as Minecraft implements it).
    #[inline]
    pub fn next_int_bounded(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "Bound must be positive");
        let bound64 = bound as u64;
        let mut l = u64::from(self.next_int() as u32);
        let mut m = l.wrapping_mul(bound64);
        let mut n = m & 0xFFFF_FFFF;
        if n < bound64 {
            let i = (!(bound as u32)).wrapping_add(1) % (bound as u32);
            while n < u64::from(i) {
                l = u64::from(self.next_int() as u32);
                m = l.wrapping_mul(bound64);
                n = m & 0xFFFF_FFFF;
            }
        }
        (m >> 32) as i32
    }

    /// `nextBoolean()`.
    #[inline]
    pub fn next_boolean(&mut self) -> bool {
        self.next_long() & 1 != 0
    }

    /// `nextFloat()`.
    #[inline]
    pub fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * FLOAT_UNIT
    }

    /// `nextDouble()`: `nextBits(53) * 2^-53` in double precision, as
    /// Minecraft's bytecode computes it: the source's float literal
    /// `1.110223E-16F` is widened to double (`l2d; dmul`). Checked against
    /// draws recorded from Minecraft 1.21.10.
    #[inline]
    pub fn next_double(&mut self) -> f64 {
        self.next_bits(53) as f64 * DOUBLE_UNIT
    }

    /// `nextGaussian()`, with `log` standing in for `Math.log` (see
    /// [`LogFn`]).
    pub fn next_gaussian(&mut self, log: LogFn) -> f64 {
        let mut gaussian = self.gaussian;
        let g = gaussian.next(|| self.next_double(), log);
        self.gaussian = gaussian;
        g
    }

    /// `consumeCount(count)`.
    pub fn consume_count(&mut self, count: i32) {
        for _ in 0..count {
            self.next_long();
        }
    }

    /// `fork()`.
    pub fn fork(&mut self) -> Self {
        let lo = self.next_long();
        let hi = self.next_long();
        Self::from_state(lo as u64, hi as u64)
    }

    /// `forkPositional()`.
    pub fn fork_positional(&mut self) -> XoroshiroPositionalRandomFactory {
        let lo = self.next_long();
        let hi = self.next_long();
        XoroshiroPositionalRandomFactory::new(lo, hi)
    }
}

impl MinecraftRandomSource for Xoroshiro128PlusPlus {
    fn set_seed(&mut self, seed: i64) {
        Xoroshiro128PlusPlus::set_seed(self, seed);
    }
    #[inline]
    fn next_int(&mut self) -> i32 {
        Xoroshiro128PlusPlus::next_int(self)
    }
    #[inline]
    fn next_int_bounded(&mut self, bound: i32) -> i32 {
        Xoroshiro128PlusPlus::next_int_bounded(self, bound)
    }
    #[inline]
    fn next_long(&mut self) -> i64 {
        Xoroshiro128PlusPlus::next_long(self)
    }
    #[inline]
    fn next_boolean(&mut self) -> bool {
        Xoroshiro128PlusPlus::next_boolean(self)
    }
    #[inline]
    fn next_float(&mut self) -> f32 {
        Xoroshiro128PlusPlus::next_float(self)
    }
    #[inline]
    fn next_double(&mut self) -> f64 {
        Xoroshiro128PlusPlus::next_double(self)
    }
    fn next_gaussian(&mut self, log: LogFn) -> f64 {
        Xoroshiro128PlusPlus::next_gaussian(self, log)
    }
    fn consume_count(&mut self, count: i32) {
        Xoroshiro128PlusPlus::consume_count(self, count);
    }
}

impl RandomSource for Xoroshiro128PlusPlus {
    fn next_u32(&mut self) -> u32 {
        self.next_int() as u32
    }
    fn next_u64(&mut self) -> u64 {
        self.next_long() as u64
    }
    fn state_words(&self) -> Vec<u64> {
        vec![self.lo, self.hi]
    }
}
