//! Distance and height fog.
use super::lighting::positive_rgb;
use quasar_outdoors::{SkyNow, Sunward};

/// Fog shared by meshes and voxels: distance fog towards the eye, optional
/// exponential height fog, and optional light scattering. Colours are
/// linear; distances are metres from the camera position the lighting was
/// encoded with.
///
/// - Distance fog blends from `start` to `end` metres (`end` infinite turns
///   it off, for height-only fog).
/// - [`HeightFog`] adds haze whose density falls off with world height, so
///   it pools on floors and thins over high ground. It is integrated
///   analytically along each view ray, so it shows from a top-down camera
///   where distance fog cannot.
/// - `scattering` (0 = off) adds light scattered by the fog: point and
///   spot lights glow through it (their cones and cookies included) and
///   directional lights brighten it. It is single scattering with an
///   isotropic phase function, proportional to the local fog density, so 1
///   is physically plausible and larger values stylise. `shafts` > 0
///   ray-marches that many shadow-map samples along each view ray for
///   directional lights, so light through openings forms volumetric
///   shafts. Positional lights are taken from the fragment's light cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    /// Linear RGB.
    pub color: [f32; 3],
    /// Another colour toward the sun: far things fade into the sky that is
    /// behind them.
    pub sunward: Option<Sunward>,
    pub start: f32,
    pub end: f32,
    pub height: Option<HeightFog>,
    pub scattering: f32,
    pub shafts: u32,
}

/// Exponential height fog: `density` (per metre) at world height `base`,
/// multiplied by `exp(-falloff * metres above base)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeightFog {
    pub base: f32,
    pub density: f32,
    pub falloff: f32,
}

impl Fog {
    /// Plain distance fog.
    pub const fn distance(color: [f32; 3], start: f32, end: f32) -> Self {
        Self {
            color,
            sunward: None,
            start,
            end,
            height: None,
            scattering: 0.,
            shafts: 0,
        }
    }
    /// Height fog only (no distance fog).
    pub const fn height(color: [f32; 3], height: HeightFog) -> Self {
        Self {
            color,
            sunward: None,
            start: 0.,
            end: f32::INFINITY,
            height: Some(height),
            scattering: 0.,
            shafts: 0,
        }
    }
    pub const fn with_height(mut self, height: HeightFog) -> Self {
        self.height = Some(height);
        self
    }
    /// Another colour toward the sun.
    pub const fn with_sunward(mut self, sunward: Sunward) -> Self {
        self.sunward = Some(sunward);
        self
    }
    /// Light scattering strength (1 = physically plausible).
    pub const fn with_scattering(mut self, scattering: f32) -> Self {
        self.scattering = scattering;
        self
    }
    /// Shadow-map samples per view ray for directional-light shafts
    /// (8 to 24 is typical; 0 = off). Needs scattering.
    pub const fn with_shafts(mut self, steps: u32) -> Self {
        self.shafts = steps;
        self
    }
    /// Rebased for camera-relative positions (for example voxel rendering
    /// around `origin`): the height base moves with the camera height.
    pub fn rebased(mut self, origin_height: f32) -> Self {
        if let Some(height) = &mut self.height {
            height.base -= origin_height;
        }
        self
    }
    pub(crate) fn valid(&self) -> bool {
        let height_ok = self.height.is_none_or(|h| {
            h.base.is_finite()
                && h.density.is_finite()
                && h.density >= 0.
                && h.falloff.is_finite()
                && h.falloff >= 0.
        });
        let sunward_ok = self.sunward.is_none_or(|s| {
            positive_rgb(s.color) && s.direction.is_finite() && s.sharpness.is_finite()
        });
        positive_rgb(self.color)
            && sunward_ok
            && self.start.is_finite()
            && !self.end.is_nan()
            && self.start >= 0.
            && self.end > self.start
            && height_ok
            && self.scattering.is_finite()
            && self.scattering >= 0.
            && self.shafts <= 64
    }
}

impl Fog {
    /// The haze of a sky that hides what is far away.
    pub fn haze(sky: &SkyNow) -> Option<Self> {
        (sky.sight > 0.0).then_some(Self {
            color: sky.haze,
            sunward: sky.sunward,
            start: sky.sight * 0.02,
            end: sky.sight,
            height: None,
            scattering: 0.0,
            shafts: 0,
        })
    }
}
