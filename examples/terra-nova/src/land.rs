//! The shape of the planet: plains, ridges, basins that a sea fills, and
//! craters.
use quasar::core::noise::{Fractal, Noise, hash2, unit_f32};
use quasar::terrain::TerrainShape;

/// The side of a square that may have a crater, in units.
const CRATERS: f32 = 900.0;

#[derive(Clone, Copy)]
pub struct Planet {
    seed: u64,
    noise: Noise,
    ranges: Noise,
}

impl Planet {
    pub fn new(seed: u64) -> Self {
        let noise = Noise::new(seed);
        Self {
            seed,
            noise,
            ranges: noise.derive(1),
        }
    }

    /// How much a crater adds: a bowl with a rim.
    fn craters(&self, x: f32, z: f32) -> f32 {
        let square = |v: f32| (v / CRATERS).floor() as i32;
        let mut sum = 0.0;
        for i in square(x) - 1..=square(x) + 1 {
            for j in square(z) - 1..=square(z) + 1 {
                let random = |n: u32| unit_f32(hash2(self.seed as u32 ^ n, i, j));
                if random(1) > 0.45 {
                    continue;
                }
                let radius = 60.0 + 200.0 * random(2).powi(2);
                let middle = |cell: i32, n| (cell as f32 + 0.2 + 0.6 * random(n)) * CRATERS;
                let away = (x - middle(i, 3)).hypot(z - middle(j, 4)) / radius;
                if away < 2.0 {
                    let bowl = (away * away - 1.0).min(0.0) * 0.28;
                    let rim = 0.09 * (-((away - 1.0) / 0.22).powi(2)).exp();
                    sum += (bowl + rim) * radius;
                }
            }
        }
        sum
    }
}

impl TerrainShape for Planet {
    fn height(&self, x: f32, z: f32) -> f32 {
        // Where it is land and where a sea can be.
        let wide = self.noise.fbm2(x + 700.0, z, Fractal::new(1.0 / 3200.0, 3));
        let plain = 26.0 + wide * 190.0;
        let dunes = self.noise.fbm2(x, z, Fractal::new(1.0 / 260.0, 4)) * 22.0;
        let mountains = ((wide - 0.06) * 5.0).clamp(0.0, 1.0);
        let ridge = if mountains > 0.0 {
            let fold = self.ranges.fbm2(x, z, Fractal::new(1.0 / 900.0, 6));
            (1.0 - fold.abs() * 2.4).max(0.0).powi(2) * mountains * mountains * 420.0
        } else {
            0.0
        };
        plain + dunes + ridge + self.craters(x, z)
    }
}
