//! Camera shake for hits and explosions. It knows nothing of renderers: feed
//! it the seconds of a frame and add what it returns to the camera.
//!
//! ```
//! use quasar_core::feel::{Trauma, TraumaSettings};
//!
//! let mut shake = Trauma::new(TraumaSettings::default(), 7);
//! shake.add(0.6);
//! shake.update(1.0 / 60.0);
//! let offset = shake.offset();         // add to the camera target / eye
//! assert!(offset.iter().any(|v| *v != 0.0));
//! ```
use crate::noise::Noise;

/// Settings for [`Trauma`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TraumaSettings {
    /// Trauma lost per second.
    pub decay: f32,
    /// Upper bound on accumulated trauma.
    pub max_trauma: f32,
    /// Shake = trauma^exponent; 2 keeps small bumps subtle while big hits
    /// clearly jolt the view.
    pub exponent: f32,
    /// World-space offset at shake 1, per axis.
    pub amplitude: [f32; 3],
    /// Angular shake at 1 (radians: yaw, pitch, roll).
    pub angles: [f32; 3],
    /// Noise frequency in Hz.
    pub frequency: f32,
}

impl Default for TraumaSettings {
    fn default() -> Self {
        Self {
            decay: 1.2,
            max_trauma: 1.0,
            exponent: 2.0,
            amplitude: [0.4, 0.25, 0.4],
            angles: [0.02, 0.02, 0.03],
            frequency: 18.0,
        }
    }
}

/// Trauma camera shake (Eiserloh's model): events add trauma, trauma decays
/// linearly, and the shake is smooth noise scaled by `trauma^exponent`.
#[derive(Clone, Debug, PartialEq)]
pub struct Trauma {
    settings: TraumaSettings,
    trauma: f32,
    time: f32,
    noise: Noise,
    scale: f32,
}

impl Trauma {
    pub fn new(settings: TraumaSettings, seed: u64) -> Self {
        Self {
            settings,
            trauma: 0.0,
            time: 0.0,
            noise: Noise::new(seed),
            scale: 1.0,
        }
    }
    pub fn settings(&self) -> TraumaSettings {
        self.settings
    }
    pub fn set_settings(&mut self, settings: TraumaSettings) {
        self.settings = settings;
        self.trauma = self.trauma.min(settings.max_trauma);
    }
    /// Multiplies the final shake (0 disables it, for example from options).
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale.max(0.0);
    }
    /// Adds trauma (clamped to `max_trauma`).
    pub fn add(&mut self, amount: f32) {
        if amount > 0.0 {
            self.trauma = (self.trauma + amount).min(self.settings.max_trauma);
        }
    }
    /// Raises trauma to at least `amount`.
    pub fn at_least(&mut self, amount: f32) {
        self.trauma = self.trauma.max(amount.min(self.settings.max_trauma));
    }
    pub fn trauma(&self) -> f32 {
        self.trauma
    }
    /// Current shake strength, `trauma^exponent * scale`.
    pub fn shake(&self) -> f32 {
        self.trauma.max(0.0).powf(self.settings.exponent) * self.scale
    }
    pub fn update(&mut self, dt: f32) {
        let dt = dt.max(0.0);
        self.time += dt;
        // Keep the noise coordinate small so f32 precision never coarsens
        // the motion during long sessions.
        if self.time > 4096.0 {
            self.time -= 4096.0;
        }
        self.trauma = (self.trauma - self.settings.decay * dt).max(0.0);
    }
    fn channel(&self, index: u32) -> f32 {
        let t = self.time * self.settings.frequency;
        self.noise.derive(index).perlin2(t, index as f32 * 7.31)
    }
    /// World-space offset for the camera target and eye.
    pub fn offset(&self) -> [f32; 3] {
        let s = self.shake();
        if s == 0.0 {
            return [0.0; 3];
        }
        let a = self.settings.amplitude;
        [
            self.channel(0) * a[0] * s,
            self.channel(1) * a[1] * s,
            self.channel(2) * a[2] * s,
        ]
    }
    /// Rotation offsets in radians (yaw, pitch, roll).
    pub fn angles(&self) -> [f32; 3] {
        let s = self.shake();
        if s == 0.0 {
            return [0.0; 3];
        }
        let a = self.settings.angles;
        [
            self.channel(3) * a[0] * s,
            self.channel(4) * a[1] * s,
            self.channel(5) * a[2] * s,
        ]
    }
    pub fn clear(&mut self) {
        self.trauma = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trauma_decays_and_shake_grows_faster_than_trauma() {
        let mut shake = Trauma::new(TraumaSettings::default(), 3);
        assert_eq!(shake.offset(), [0.0; 3]);
        shake.add(0.5);
        let half = shake.shake();
        shake.add(0.5);
        assert!(shake.shake() > half * 3.0);
        shake.add(5.0);
        assert_eq!(shake.trauma(), 1.0);
        let mut moved = false;
        let mut last = shake.offset();
        for _ in 0..30 {
            shake.update(1.0 / 60.0);
            let now = shake.offset();
            moved |= now != last;
            for (n, l) in now.iter().zip(last) {
                assert!((n - l).abs() < 0.2, "smooth motion");
            }
            last = now;
        }
        assert!(moved);
        shake.update(10.0);
        assert_eq!(shake.trauma(), 0.0);
        assert_eq!(shake.offset(), [0.0; 3]);
        assert_eq!(shake.angles(), [0.0; 3]);
    }

    #[test]
    fn trauma_scale_disables_shake() {
        let mut shake = Trauma::new(TraumaSettings::default(), 3);
        shake.add(1.0);
        shake.update(0.01);
        shake.set_scale(0.0);
        assert_eq!(shake.offset(), [0.0; 3]);
    }
}
