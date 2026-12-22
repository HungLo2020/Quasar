//! Where the heights come from.
use crate::grounds::{Grounds, Layers};
use crate::picture::HeightPicture;
use quasar_core::{Fractal, Noise};

/// The untouched land: how high it is at every place.
///
/// It is asked from other threads and in no fixed order, for places near and
/// far, so the answer may depend only on the place. `x` and `z` are in units
/// from the middle of the terrain.
pub trait TerrainShape: Send + Sync + 'static {
    fn height(&self, x: f32, z: f32) -> f32;

    /// Changes what the ground is made of by the rules, for roads and river
    /// beds. [`set_ground`](crate::set_ground) helps.
    fn cover(&self, x: f32, z: f32, grounds: &Grounds, layers: &mut Layers) {
        let _ = (x, z, grounds, layers);
    }

    /// Whether there is a hole in the ground, for the mouth of a cave.
    fn hole(&self, x: f32, z: f32) -> bool {
        let _ = (x, z);
        false
    }
}

impl<F: Fn(f32, f32) -> f32 + Send + Sync + 'static> TerrainShape for F {
    fn height(&self, x: f32, z: f32) -> f32 {
        self(x, z)
    }
}

/// Gentle hills with mountains among them, for trying things out.
#[derive(Clone, Copy, Debug)]
pub struct Hills {
    noise: Noise,
}

impl Hills {
    pub fn new(seed: u64) -> Self {
        Self {
            noise: Noise::new(seed),
        }
    }
}

impl TerrainShape for Hills {
    fn height(&self, x: f32, z: f32) -> f32 {
        let hills = self.noise.fbm2(x, z, Fractal::new(1.0 / 320.0, 5)) * 34.0;
        let ranges = self.noise.derive(100);
        let where_ = (ranges.perlin2(x / 1900.0, z / 1900.0) * 1.6 + 0.1).clamp(0.0, 1.0);
        if where_ == 0.0 {
            return hills;
        }
        let ridge = 1.0 - ranges.fbm2(x, z, Fractal::new(1.0 / 700.0, 6)).abs() * 2.2;
        hills + ridge.max(0.0).powi(2) * where_ * where_ * 330.0
    }
}

/// The heights of a picture spread over a terrain.
pub struct PictureShape {
    pub picture: HeightPicture,
    /// How many units wide and deep it is laid out.
    pub size: [f32; 2],
    /// The height of black and of white.
    pub range: [f32; 2],
}

impl TerrainShape for PictureShape {
    fn height(&self, x: f32, z: f32) -> f32 {
        let [low, high] = self.range;
        let (u, v) = (x / self.size[0] + 0.5, z / self.size[1] + 0.5);
        low + (high - low) * self.picture.sample(u, v)
    }
}
