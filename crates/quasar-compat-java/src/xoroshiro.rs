use quasar_core::RandomSource;

/// Minecraft's `XoroshiroRandomSource`: xoroshiro128++ seeded through
/// `RandomSupport.upgradeSeedTo128bit`, with Minecraft's derivations of
/// bounded ints and floats.
///
/// The generator core matches the published xoroshiro128++ algorithm; the
/// seeding and derivations follow Minecraft's source. It has not yet been
/// checked against a recorded Minecraft run (see #75).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Xoroshiro128PlusPlus {
    lo: u64,
    hi: u64,
}

fn mix_stafford13(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

impl Xoroshiro128PlusPlus {
    /// From a raw 128-bit state. A zero state is replaced as Minecraft does.
    pub fn from_state(lo: u64, hi: u64) -> Self {
        if lo == 0 && hi == 0 {
            Self {
                lo: 0x9E37_79B9_7F4A_7C15,
                hi: 0x6A09_E667_F3BC_C909,
            }
        } else {
            Self { lo, hi }
        }
    }

    /// `new XoroshiroRandomSource(long seed)`.
    pub fn new(seed: i64) -> Self {
        let lo = (seed as u64) ^ 0x6A09_E667_F3BC_C909;
        let hi = lo.wrapping_add(0x9E37_79B9_7F4A_7C15);
        Self::from_state(mix_stafford13(lo), mix_stafford13(hi))
    }

    /// The state `(lo, hi)`.
    pub fn state(&self) -> (u64, u64) {
        (self.lo, self.hi)
    }

    /// `nextLong()`.
    pub fn next_long(&mut self) -> i64 {
        let l = self.lo;
        let mut m = self.hi;
        let n = l.wrapping_add(m).rotate_left(17).wrapping_add(l);
        m ^= l;
        self.lo = l.rotate_left(49) ^ m ^ (m << 21);
        self.hi = m.rotate_left(28);
        n as i64
    }

    fn next_bits(&mut self, bits: u32) -> u64 {
        (self.next_long() as u64) >> (64 - bits)
    }

    /// `nextInt()`.
    pub fn next_int(&mut self) -> i32 {
        self.next_long() as i32
    }

    /// `nextInt(bound)` (Lemire's method, as Minecraft implements it).
    pub fn next_int_bounded(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "bound must be positive");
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
    pub fn next_boolean(&mut self) -> bool {
        self.next_long() & 1 != 0
    }

    /// `nextFloat()`.
    pub fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 * 5.960_464_5e-8
    }

    /// `nextDouble()`.
    pub fn next_double(&mut self) -> f64 {
        self.next_bits(53) as f64 * 1.110_223_024_625_156_5e-16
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
