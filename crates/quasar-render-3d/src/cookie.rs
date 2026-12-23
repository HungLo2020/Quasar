//! Patterns that spot lights project.

/// A procedural pattern projected by a spot light (a "cookie"), for
/// headlamps with rings, grates, star flares and dappled light. Animate it
/// by changing `rotation` or the light's intensity each frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LightCookie {
    pub pattern: CookiePattern,
    /// Rings, bars or spokes across the cone (1 to 255), or the dapple
    /// noise frequency.
    pub count: u8,
    /// 0 (no pattern) to 1 (pattern fully dark between features).
    pub contrast: f32,
    /// Pattern rotation about the spot axis, in radians.
    pub rotation: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CookiePattern {
    #[default]
    None,
    /// Concentric rings (a reflector headlamp).
    Rings,
    /// Parallel bars (a grate or window).
    Bars,
    /// Radial spokes (a star flare).
    Spokes,
    /// Smooth noise (light through leaves).
    Dapple,
}

impl LightCookie {
    pub const NONE: Self = Self {
        pattern: CookiePattern::None,
        count: 0,
        contrast: 0.,
        rotation: 0.,
    };
    pub const fn new(pattern: CookiePattern, count: u8, contrast: f32) -> Self {
        Self {
            pattern,
            count,
            contrast,
            rotation: 0.,
        }
    }
    pub const fn with_rotation(mut self, rotation: f32) -> Self {
        self.rotation = rotation;
        self
    }
    pub(crate) fn valid(&self) -> bool {
        self.contrast.is_finite()
            && (0. ..=1.).contains(&self.contrast)
            && self.rotation.is_finite()
    }
    /// Packed into the light record: pattern (4 bits), count (8), contrast
    /// (8), rotation (12).
    pub(crate) fn packed(&self) -> u32 {
        let pattern = match self.pattern {
            CookiePattern::None => return 0,
            CookiePattern::Rings => 1,
            CookiePattern::Bars => 2,
            CookiePattern::Spokes => 3,
            CookiePattern::Dapple => 4,
        };
        if self.contrast <= 0. {
            return 0;
        }
        let contrast = (self.contrast * 255.).round() as u32;
        let turns = self.rotation.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        let rotation = ((turns * 4096.) as u32).min(4095);
        pattern | u32::from(self.count) << 4 | contrast << 12 | rotation << 20
    }
    /// The cookie's light multiplier at `uv` (the cone's cross-section,
    /// `[-1, 1]` from axis to edge), matching the shader.
    pub fn sample(&self, uv: [f32; 2]) -> f32 {
        let packed = self.packed();
        if packed == 0 {
            return 1.;
        }
        let count = f32::from(self.count);
        let contrast = ((packed >> 12) & 255) as f32 / 255.;
        let angle = (packed >> 20) as f32 / 4096. * std::f32::consts::TAU;
        let (s, c) = angle.sin_cos();
        let uv = [uv[0] * c - uv[1] * s, uv[0] * s + uv[1] * c];
        let tau = std::f32::consts::TAU;
        let pattern = match packed & 15 {
            1 => 0.5 + 0.5 * ((uv[0] * uv[0] + uv[1] * uv[1]).sqrt() * count * tau).cos(),
            2 => 0.5 + 0.5 * (uv[0] * count * std::f32::consts::PI).cos(),
            3 => 0.5 + 0.5 * (uv[1].atan2(uv[0]) * count).cos(),
            _ => dapple([uv[0] * count, uv[1] * count]),
        };
        1. - contrast + contrast * pattern
    }
}

fn dapple(p: [f32; 2]) -> f32 {
    let hash = |x: f32, y: f32| {
        let h = (x * 127.1 + y * 311.7).sin() * 43_758.547;
        h - h.floor()
    };
    let (ix, iy) = (p[0].floor(), p[1].floor());
    let (fx, fy) = (p[0] - ix, p[1] - iy);
    let (sx, sy) = (fx * fx * (3. - 2. * fx), fy * fy * (3. - 2. * fy));
    let a = hash(ix, iy);
    let b = hash(ix + 1., iy);
    let c = hash(ix, iy + 1.);
    let d = hash(ix + 1., iy + 1.);
    let top = a + (b - a) * sx;
    top + (c + (d - c) * sx - top) * sy
}
