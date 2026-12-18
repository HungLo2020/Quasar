//! Bit-exact ports of HotSpot's x86-64 math intrinsics, for games that must
//! reproduce a Java program's floating-point results exactly.
//!
//! **License: GPL-2.0-only.** This crate ports Intel's LIBM routines as
//! shipped in OpenJDK's HotSpot (`stubGenerator_x86_64_log.cpp`,
//! Copyright (c) 2016, 2021, Intel Corporation; Copyright (C) 2021,
//! Tencent), which are GPL-2.0-only. The rest of Quasar is MIT; linking
//! this crate brings GPL-2.0 terms to the program that uses it.
//!
//! * [`hotspot_log`]: `java.lang.Math.log` as HotSpot computes it on
//!   x86-64 (the `libmLog` stub that both the interpreter and compiled code
//!   call). It differs from `StrictMath.log` (fdlibm) in the last bit for a
//!   few percent of arguments. Minecraft's `MarsagliaPolarGaussian` uses it.
//!
//! Other JVMs and CPU architectures (for example HotSpot on AArch64) use
//! different routines, so even Java itself is not consistent across them.
//! Checked against values recorded from OpenJDK 21 on x86-64
//! (`tests/data/LogGen.java`).

/// `-log(B)` table: pairs of (high, low) parts, 129 entries, indexed by the
/// reciprocal approximation's top bits.
static L_TBL: [u64; 258] = [
    0x3fe62e42fefa3800,
    0x3d2ef35793c76730,
    0x3fe5ee82aa241800,
    0x3d2202380cda46be,
    0x3fe5af405c364800,
    0x3d2dfa63ac10c9fb,
    0x3fe5707a26bb8c00,
    0x3d09980bff3303dd,
    0x3fe5322e26867800,
    0x3d05ccc45d257531,
    0x3fe4f45a835a5000,
    0xbd2e6c516d93b8fb,
    0x3fe4b6fd6f970c00,
    0x3cef7115ed4c541c,
    0x3fe47a1527e8a400,
    0xbd22cb6af94d60aa,
    0x3fe43d9ff2f92400,
    0xbcfd984f481051f7,
    0x3fe4019c2125cc00,
    0xbd26ce7930f0c74c,
    0x3fe3c6080c36c000,
    0xbd02b7367cfe13c2,
    0x3fe38ae217197800,
    0xbd218b7abb5569a4,
    0x3fe35028ad9d8c00,
    0x3d10b83f9527e6ac,
    0x3fe315da44340800,
    0xbd274e93c5a0ed9c,
    0x3fe2dbf557b0e000,
    0xbd17a6e507b9dc11,
    0x3fe2a2786d0ec000,
    0x3d206d2be797882d,
    0x3fe269621134dc00,
    0xbd0b61f105226250,
    0x3fe230b0d8bebc00,
    0x3d12fc066e48667b,
    0x3fe1f8635fc61800,
    0xbd2a7242c9fe81d3,
    0x3fe1c07849ae6000,
    0x3cccacdeed70e667,
    0x3fe188ee40f23c00,
    0x3d14cc4ef8ab4650,
    0x3fe151c3f6f29800,
    0xbd2edd97a293ae49,
    0x3fe11af823c75c00,
    0xbd258647bb9ddcb2,
    0x3fe0e4898611cc00,
    0x3d1c299807801742,
    0x3fe0ae76e2d05400,
    0x3d1f486b887e7e27,
    0x3fe078bf0533c400,
    0x3d26812241edf5fd,
    0x3fe04360be760400,
    0xbd04c45fe79539e0,
    0x3fe00e5ae5b20800,
    0xbd053ba3b1727b1c,
    0x3fdfb358af7a4800,
    0x3d0085fa3c164935,
    0x3fdf4aa7ee031800,
    0x3d12cde56f014a8b,
    0x3fdee2a156b41000,
    0x3d2f27f45a470251,
    0x3fde7b42c3ddb000,
    0xbd2465505372bd08,
    0x3fde148a1a272800,
    0xbd1326b207322938,
    0x3fddae75484c9800,
    0xbd1ea42d60dc616a,
    0x3fdd490246def800,
    0x3d235bafe9a767a8,
    0x3fdce42f18064800,
    0xbd0797c33ec7a6b0,
    0x3fdc7ff9c7455800,
    0xbd29b6ddc15249ae,
    0x3fdc1c60693fa000,
    0x3d2cec807fe8e180,
    0x3fdbb9611b80e000,
    0x3d27d85bf40a666d,
    0x3fdb56fa04462800,
    0x3d1095252d841995,
    0x3fdaf5295248d000,
    0xbd217cc552774458,
    0x3fda93ed3c8ad800,
    0x3d1e36f2bea77a5d,
    0x3fda33440224f800,
    0x3d23c6457f9d79f5,
    0x3fd9d32bea15f000,
    0xbd26279e10d0c0b0,
    0x3fd973a343135800,
    0xbd152313a502d9f0,
    0x3fd914a8635bf800,
    0xbd1766b52ee6307d,
    0x3fd8b639a88b3000,
    0xbd205ae1e5e70470,
    0x3fd85855776dc800,
    0x3d2fd56f3333778a,
    0x3fd7fafa3bd81800,
    0xbd272090c812566a,
    0x3fd79e26687cf800,
    0x3d29ec7d2efd1778,
    0x3fd741d876c67800,
    0x3d2d8b0949dc60b3,
    0x3fd6e60ee6af1800,
    0x3d1721657c222d87,
    0x3fd68ac83e9c6800,
    0x3d20a0d32756eba0,
    0x3fd630030b3ab000,
    0xbd2db623e731ae00,
    0x3fd5d5bddf596000,
    0xbd0a0b2a08a465dc,
    0x3fd57bf753c8d000,
    0x3d1fadedee5d40ef,
    0x3fd522ae0738a000,
    0x3d2ebe708164c759,
    0x3fd4c9e09e173000,
    0xbd2e20891b0ad8a4,
    0x3fd4718dc271c800,
    0xbd2f27ce0967d675,
    0x3fd419b423d5e800,
    0x3d08e436ec90e09d,
    0x3fd3c25277333000,
    0x3d183b54b606bd5c,
    0x3fd36b6776be1000,
    0x3d116ecdb0f177c8,
    0x3fd314f1e1d36000,
    0xbd28e27ad3213cb8,
    0x3fd2bef07cdc9000,
    0x3d2a9cfa4a5004f4,
    0x3fd269621134d800,
    0x3d2c93c1df5bb3b6,
    0x3fd214456d0eb800,
    0x3d0a87deba46baea,
    0x3fd1bf99635a6800,
    0x3d2ca6ed5147bdb7,
    0x3fd16b5ccbacf800,
    0x3d2b9acdf7a51681,
    0x3fd1178e8227e800,
    0xbd2c210e63a5f01c,
    0x3fd0c42d67616000,
    0x3d27188b163ceae9,
    0x3fd07138604d5800,
    0x3cf89cdb16ed4e91,
    0x3fd01eae5626c800,
    0xbd16f08c1485e94a,
    0x3fcf991c6cb3b000,
    0x3d1bcbecca0cdf30,
    0x3fcef5ade4dd0000,
    0xbcca211565bb8e11,
    0x3fce530effe71000,
    0x3cc212276041f430,
    0x3fcdb13db0d49000,
    0xbd2aff2af715b035,
    0x3fcd1037f2656000,
    0xbd084a7e75b6f6e4,
    0x3fcc6ffbc6f01000,
    0xbcf1ec72c5962bd2,
    0x3fcbd087383be000,
    0xbd2d4bc4595412b6,
    0x3fcb31d8575bd000,
    0xbd0c358d4eace1aa,
    0x3fca93ed3c8ae000,
    0xbd28724350562169,
    0x3fc9f6c407089000,
    0x3d29904d6865817a,
    0x3fc95a5adcf70000,
    0x3d07f22858a0ff6f,
    0x3fc8beafeb390000,
    0xbd073d54aae92cd1,
    0x3fc823c16551a000,
    0x3d1e0ddb9a631e83,
    0x3fc7898d85445000,
    0xbd1c661070914305,
    0x3fc6f0128b757000,
    0xbd25118de59c21e1,
    0x3fc6574ebe8c1000,
    0x3d19cf8b2c3c2e78,
    0x3fc5bf406b544000,
    0xbd127023eb68981c,
    0x3fc527e5e4a1b000,
    0x3d2633e8e5697dc7,
    0x3fc4913d8333b000,
    0x3d25837954fdb678,
    0x3fc3fb45a5993000,
    0xbd2cd1d87e6a354d,
    0x3fc365fcb0159000,
    0x3cc62fa8234b7289,
    0x3fc2d1610c868000,
    0x3d039d6ccb81b4a1,
    0x3fc23d712a49c000,
    0x3d100d238fd3df5c,
    0x3fc1aa2b7e23f000,
    0x3d2ca78e44389934,
    0x3fc1178e8227e000,
    0x3d21ef78ce2d07f2,
    0x3fc08598b59e4000,
    0xbd27e5dd7009902c,
    0x3fbfe89139dbe000,
    0xbd2534d64fa10afd,
    0x3fbec739830a2000,
    0xbd2dc068afe645e0,
    0x3fbda72763844000,
    0x3d1a89401fa71733,
    0x3fbc885801bc4000,
    0x3d2646d1c65aacd3,
    0x3fbb6ac88dad6000,
    0xbd1390802bf768e5,
    0x3fba4e7640b1c000,
    0xbd0e42b6b94407c8,
    0x3fb9335e5d594000,
    0x3d23115c3abd47da,
    0x3fb8197e2f40e000,
    0x3d0f80dcf96ffdf7,
    0x3fb700d30aeac000,
    0x3cec1e8da99ded32,
    0x3fb5e95a4d97a000,
    0xbd2c69063c5d1d1e,
    0x3fb4d3115d208000,
    0xbcf53a2582f4e1ef,
    0x3fb3bdf5a7d1e000,
    0x3d2cc85ea5db4ed7,
    0x3fb2aa04a4472000,
    0xbd20b6e8ae9c697d,
    0x3fb1973bd1466000,
    0xbd25325d560d9e9b,
    0x3fb08598b59e4000,
    0xbd17e5dd7009902c,
    0x3faeea31c006c000,
    0xbd0e113e4fc93b7b,
    0x3faccb73cdddc000,
    0xbd1a68f247d82807,
    0x3faaaef2d0fb0000,
    0x3d20fc1a353bb42e,
    0x3fa894aa149fc000,
    0xbd197995d05a267d,
    0x3fa67c94f2d4c000,
    0xbd029efbec19afa2,
    0x3fa466aed42e0000,
    0xbd2c167375bdfd28,
    0x3fa252f32f8d0000,
    0x3d283e9ae021b67b,
    0x3fa0415d89e74000,
    0x3d0111c05cf1d753,
    0x3f9c63d2ec148000,
    0x3d2578c63f9eb2f3,
    0x3f98492528c90000,
    0xbd2aa0ba325a0c34,
    0x3f9432a925980000,
    0x3d098139928637fe,
    0x3f90205658938000,
    0xbd23dc5b06e2f7d2,
    0x3f882448a3890000,
    0xbd275577da74f640,
    0x3f80101575890000,
    0xbd10c76b999d2be8,
    0x3f70080559580000,
    0x3d2166afcb31c67b,
    0x0000000000000000,
    0x8000000000000000,
];
/// `ln(2)/16` as high and low parts.
const LOG2: [u64; 2] = [0x3fa6_2e42_fefa_3800, 0x3cee_f357_93c7_6730];
/// Polynomial coefficients, in the stub's register pairs.
const COEFF: [u64; 6] = [
    0x3fc2_4924_9249_2492,
    0xbfd0_0000_0000_0000,
    0xbfc5_555e_3d6f_b175,
    0x3fd5_5555_5555_5555,
    0x3fc9_9999_9999_999a,
    0xbfe0_0000_0000_0000,
];

fn f(bits: u64) -> f64 {
    f64::from_bits(bits)
}

/// Where Intel's `rcpps` result, rounded to 8 significant bits as the stub
/// rounds it, steps down: for an input `1.m` (23 mantissa bits), the
/// rounded reciprocal is `0x3f80 - n` (float bits >> 16) where `n` counts
/// the thresholds at or below `m >> 12`. Intel's `rcpps` reads only the top
/// 12 mantissa bits, and its result is monotonic, so 128 thresholds
/// describe it exactly. Measured over all 2^23 inputs on an Intel Xeon
/// (the exactly rounded reciprocal disagrees for 166,248 of them). AMD
/// processors implement `rcpps` differently, so `Math.log` on AMD can
/// differ from this in rare last-bit cases.
static RCP_STEPS: [u16; 128] = [
    4, 12, 20, 29, 37, 45, 53, 62, 70, 79, 88, 96, 105, 114, 123, 132, 141, 150, 160, 169, 178,
    188, 197, 207, 217, 227, 237, 247, 257, 267, 277, 288, 298, 309, 319, 330, 341, 352, 363, 374,
    385, 396, 408, 419, 431, 443, 455, 467, 479, 491, 503, 516, 529, 541, 554, 567, 580, 593, 607,
    620, 634, 648, 662, 676, 690, 704, 719, 734, 748, 763, 779, 794, 809, 825, 841, 857, 873, 889,
    906, 923, 940, 957, 974, 992, 1009, 1027, 1045, 1064, 1082, 1101, 1120, 1139, 1159, 1179, 1199,
    1219, 1239, 1260, 1281, 1302, 1324, 1346, 1368, 1390, 1413, 1436, 1459, 1483, 1507, 1531, 1556,
    1581, 1606, 1632, 1658, 1684, 1711, 1738, 1765, 1793, 1822, 1851, 1880, 1909, 1939, 1970, 2001,
    2033,
];

/// The stub's rounded `rcpps` of `1.m`, as float bits with the low 16 bits
/// clear.
fn rounded_rcp(mantissa: u32) -> u32 {
    let top = (mantissa >> 12) as u16;
    let n = RCP_STEPS.partition_point(|&step| step <= top) as u32;
    (0x3f80 - n) << 16
}

/// `Math.log(x)` exactly as HotSpot's x86-64 `libmLog` stub computes it.
pub fn hotspot_log(x: f64) -> f64 {
    let bits = x.to_bits();
    let top = (bits >> 48) as u32;
    if top.wrapping_sub(16) >= 32736 {
        return special(x, bits, top);
    }
    core(bits, top - 16, 16352)
}

/// The main path. `bits` is the (possibly pre-scaled) argument, `top` its
/// top 16 bits (minus 16 on the unscaled path, as the stub leaves it),
/// `bias` the exponent bias times 16 (0x3fe0, or 0x47f0 after
/// scaling a subnormal by 2^128).
fn core(bits: u64, top: u32, bias: u32) -> f64 {
    // rcpps of 1.m (the top 23 mantissa bits), rounded to 8 significant
    // bits by adding 0x8000 to its float bits.
    let lane = rounded_rcp((bits >> 29) as u32 & 0x007f_ffff);
    // B: the reciprocal rounded to 8 significant bits, in double layout
    // with a float-sized exponent (matched by the scaled mantissa below).
    let b = f((u64::from(lane) << 29) & 0xffff_e000_0000_0000);
    // The mantissa scaled by 2^896, split into a high part of 8 significant
    // bits and an exact low part.
    let m = f((bits & 0x000f_ffff_ffff_ffff) | 0x77f0_0000_0000_0000);
    let m_hi = f(m.to_bits() & 0xffff_e000_0000_0000);
    let m_lo = m - m_hi;
    let k = f64::from(((top & 32752) as i32) - bias as i32);
    let index = ((lane & 0x00ff_0000) >> 16) as usize;
    let t_hi = f(L_TBL[index * 2]);
    let t_lo = f(L_TBL[index * 2 + 1]);
    let [c0, c1, c2, c3, c4, c5] = COEFF.map(f);

    let x1 = m_lo * b;
    let x5 = m_hi * b - 1.0;
    let r = x1 + x5;
    let khi = k * f(LOG2[0]);
    let klo = k * f(LOG2[1]);
    let a = t_hi + khi;
    let r2 = r * r;
    let s = a + r;
    let e = a - s;
    // Lane 0 and lane 1 of the packed polynomial.
    let p0 = (c2 * r + c4) * r + c0 * r * r2;
    let p1 = (c3 * r + c5) + c1 * r2;
    let r4 = r2 * r2;
    let mut y = r + e;
    y += klo + t_lo;
    y += p0 * r4;
    y += p1 * r2;
    s + y
}

fn special(x: f64, bits: u64, top: u32) -> f64 {
    if top >= 32768 {
        // Negative: NaN, except -0 which gives -infinity.
        if bits << 1 == 0 {
            return f64::NEG_INFINITY;
        }
        if x.is_nan() {
            return x + x;
        }
        return f64::NAN;
    }
    if top < 16 {
        // Zero or subnormal.
        if bits == 0 {
            return f64::NEG_INFINITY;
        }
        let scaled = x * f(0x47f0_0000_0000_0000);
        let sb = scaled.to_bits();
        return core(sb, (sb >> 48) as u32, 18416);
    }
    // +infinity or NaN.
    x + x
}

#[cfg(test)]
mod tests {
    use super::hotspot_log;

    #[test]
    fn special_values() {
        assert_eq!(hotspot_log(1.0), 0.0);
        assert_eq!(hotspot_log(0.0), f64::NEG_INFINITY);
        assert_eq!(hotspot_log(-0.0), f64::NEG_INFINITY);
        assert!(hotspot_log(-1.0).is_nan());
        assert!(hotspot_log(f64::NAN).is_nan());
        assert_eq!(hotspot_log(f64::INFINITY), f64::INFINITY);
        assert!(hotspot_log(f64::NEG_INFINITY).is_nan());
        assert!((hotspot_log(std::f64::consts::E) - 1.0).abs() < 1e-15);
        assert!(
            (hotspot_log(f64::MIN_POSITIVE / 8.0) - (f64::MIN_POSITIVE / 8.0).ln()).abs() < 1e-12
        );
    }
}
