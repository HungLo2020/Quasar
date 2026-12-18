use crate::strict::strict_log;
use quasar_core::RandomSource;

const MULTIPLIER: i64 = 0x5_DEEC_E66D;
const ADDEND: i64 = 0xB;
const MASK: i64 = (1 << 48) - 1;

/// `java.util.Random`: a 48-bit linear congruential generator, bit-exact
/// with the JDK for every method below.
#[derive(Clone, Debug, PartialEq)]
pub struct JavaRandom {
    seed: i64,
    next_next_gaussian: Option<f64>,
}

impl JavaRandom {
    /// `new Random(seed)`.
    pub fn new(seed: i64) -> Self {
        Self {
            seed: (seed ^ MULTIPLIER) & MASK,
            next_next_gaussian: None,
        }
    }

    /// Continues from a raw (already scrambled) 48-bit state and a cached
    /// `nextNextGaussian`, as returned by [`state`](Self::state) and
    /// [`cached_gaussian`](Self::cached_gaussian).
    pub fn from_state(raw: i64, cached_gaussian: Option<f64>) -> Self {
        Self {
            seed: raw & MASK,
            next_next_gaussian: cached_gaussian,
        }
    }

    /// The cached `nextNextGaussian`, if any.
    pub fn cached_gaussian(&self) -> Option<f64> {
        self.next_next_gaussian
    }

    /// `setSeed(seed)`.
    pub fn set_seed(&mut self, seed: i64) {
        *self = Self::new(seed);
    }

    /// The internal 48-bit state (already scrambled).
    #[inline]
    pub fn state(&self) -> i64 {
        self.seed
    }

    /// `next(bits)`.
    #[inline]
    pub fn next_bits(&mut self, bits: u32) -> i32 {
        self.seed = (self.seed.wrapping_mul(MULTIPLIER).wrapping_add(ADDEND)) & MASK;
        (self.seed as u64 >> (48 - bits)) as i32
    }

    /// `nextInt()`.
    #[inline]
    pub fn next_int(&mut self) -> i32 {
        self.next_bits(32)
    }

    /// `nextInt(bound)`.
    ///
    /// # Panics
    /// If `bound <= 0`, like Java's `IllegalArgumentException`.
    #[inline]
    pub fn next_int_bounded(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "bound must be positive");
        let mut r = self.next_bits(31);
        let m = bound - 1;
        if bound & m == 0 {
            return ((i64::from(bound) * i64::from(r)) >> 31) as i32;
        }
        let mut u = r;
        loop {
            r = u % bound;
            if u.wrapping_sub(r).wrapping_add(m) >= 0 {
                return r;
            }
            u = self.next_bits(31);
        }
    }

    /// `nextLong()`.
    #[inline]
    pub fn next_long(&mut self) -> i64 {
        (i64::from(self.next_bits(32)) << 32).wrapping_add(i64::from(self.next_bits(32)))
    }

    /// `nextBoolean()`.
    #[inline]
    pub fn next_boolean(&mut self) -> bool {
        self.next_bits(1) != 0
    }

    /// `nextFloat()`.
    #[inline]
    pub fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 / (1 << 24) as f32
    }

    /// `nextDouble()`.
    #[inline]
    pub fn next_double(&mut self) -> f64 {
        ((i64::from(self.next_bits(26)) << 27) + i64::from(self.next_bits(27))) as f64
            * (1.0 / (1u64 << 53) as f64)
    }

    /// `nextGaussian()` (polar method with `StrictMath`).
    pub fn next_gaussian(&mut self) -> f64 {
        if let Some(g) = self.next_next_gaussian.take() {
            return g;
        }
        loop {
            let v1 = 2.0 * self.next_double() - 1.0;
            let v2 = 2.0 * self.next_double() - 1.0;
            let s = v1 * v1 + v2 * v2;
            if s < 1.0 && s != 0.0 {
                let multiplier = (-2.0 * strict_log(s) / s).sqrt();
                self.next_next_gaussian = Some(v2 * multiplier);
                return v1 * multiplier;
            }
        }
    }
}

impl RandomSource for JavaRandom {
    fn next_u32(&mut self) -> u32 {
        self.next_int() as u32
    }
    fn next_u64(&mut self) -> u64 {
        self.next_long() as u64
    }
    fn state_words(&self) -> Vec<u64> {
        vec![
            self.seed as u64,
            self.next_next_gaussian.map_or(u64::MAX, f64::to_bits),
        ]
    }
}
