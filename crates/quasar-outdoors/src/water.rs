//! Seas, lakes and rivers.
use quasar_math::{DVec3, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Water with waves: a sea without an end, a lake, or a river along points.
///
/// Its surface is at the height of the place it is put, and level.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Water {
    /// How wide (X) and deep (Z) a lake is, with its place in the middle. 0
    /// is a sea without an end.
    pub size: [f32; 2],
    /// Makes it a river instead: places on its way down, from its place,
    /// each with the river's width there as the fourth number.
    pub points: Vec<[f32; 4]>,
    /// How far down it goes. 0 has no bottom.
    pub depth: f32,
    /// What it colors things in it with.
    pub color: [f32; 3],
    /// The color of the water itself, where one can't see the ground.
    pub deep: [f32; 3],
    /// How far one can see into it.
    pub clear: f32,
    /// How high its waves are.
    pub waves: f32,
    /// How much higher they are for each unit a second of wind.
    pub wind: f32,
    /// From one crest to the next, for the longest waves.
    pub wave_length: f32,
    /// 1 is as fast as real waves of that length.
    pub wave_speed: f32,
    /// Where the waves go, and still water flows, in degrees: 0 is +X, 90 is
    /// +Z.
    pub direction: f32,
    /// How fast it flows, in units a second: along a river, or in
    /// `direction`. It carries what is in it.
    pub flow: f32,
    /// How much foam there is on shores and crests, from 0 to 1.
    pub foam: f32,
    /// What it is called.
    pub kind: String,
    /// How heavy it is. Water is 1.
    pub density: f32,
    /// How much it slows things down, a second.
    pub drag: f32,
}

impl Default for Water {
    fn default() -> Self {
        Self {
            size: [0.0; 2],
            points: Vec::new(),
            depth: 0.0,
            color: [0.55, 0.85, 0.85],
            deep: [0.015, 0.09, 0.13],
            clear: 9.0,
            waves: 0.12,
            wind: 0.03,
            wave_length: 14.0,
            wave_speed: 1.0,
            direction: 25.0,
            flow: 0.0,
            foam: 0.5,
            kind: "water".into(),
            density: 1.0,
            drag: 2.0,
        }
    }
}

impl Water {
    /// A sea without an end.
    pub fn sea() -> Self {
        Self::default()
    }

    /// A lake `size` units wide and deep, with small waves.
    pub fn lake(size: [f32; 2]) -> Self {
        Self {
            size,
            waves: 0.03,
            wind: 0.01,
            wave_length: 5.0,
            foam: 0.3,
            ..Self::default()
        }
    }

    /// A river along `points`: X, Y and Z from its place, and the width.
    pub fn river(points: Vec<[f32; 4]>, flow: f32) -> Self {
        Self {
            points,
            flow,
            depth: 4.0,
            clear: 4.0,
            waves: 0.03,
            wind: 0.0,
            wave_length: 3.0,
            foam: 0.6,
            ..Self::default()
        }
    }
}

/// Each wave: how long and high it is next to the longest and to all of
/// them, and how far it turns from the direction, in radians.
const WAVES: [[f32; 3]; 4] = [
    [1.0, 0.5, 0.0],
    [0.62, 0.26, 0.55],
    [0.37, 0.16, -0.7],
    [0.21, 0.08, 1.3],
];
/// How high waves are on average, before this is taken away.
const MEAN: f32 = 0.9316;
/// How far apart the points of a river are, next to its width.
const RIVER_STEP: f32 = 0.35;

/// A point in the middle of a river.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiverPoint {
    /// From the water's place.
    pub at: Vec3,
    pub width: f32,
    /// The way it flows there, flat, one unit long.
    pub along: Vec3,
}

/// The surface of a [`Water`] at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct WaterSurface {
    pub place: Vec3,
    /// Half the size of a lake; 0 has no end.
    pub half: [f32; 2],
    pub river: Arc<[RiverPoint]>,
    pub depth: f32,
    /// Units a second, along a river.
    pub flow: f32,
    /// The way still water flows.
    pub direction: [f32; 2],
    /// Of each wave: its way along X and Z times how many radians a unit is,
    /// how high it is, and how far it has gone.
    pub waves: [[f32; 4]; 4],
}

impl WaterSurface {
    /// The surface after `time` seconds.
    pub fn new(water: &Water, place: Vec3, wind: [f32; 2], time: f64) -> Self {
        let mut surface = Self {
            place,
            half: water.size.map(|s| s.max(0.0) / 2.0),
            river: river(&water.points),
            depth: water.depth,
            flow: 0.0,
            direction: [1.0, 0.0],
            waves: [[0.0; 4]; 4],
        };
        surface.go_on(water, place, wind, time, DVec3::ZERO);
        surface
    }

    /// The same water at another time. `origin` is where the zero of its
    /// level is in the world, so that waves stay where they are when that
    /// moves.
    pub fn go_on(&mut self, water: &Water, place: Vec3, wind: [f32; 2], time: f64, origin: DVec3) {
        let direction = water.direction.to_radians();
        self.place = place;
        self.flow = water.flow;
        self.direction = [direction.cos(), direction.sin()];
        let blows = wind[0].hypot(wind[1]);
        let height = (water.waves + water.wind * blows).max(0.0);
        let longest = water.wave_length.max(0.01);
        for (wave, [length, part, turn]) in self.waves.iter_mut().zip(WAVES) {
            let k = std::f32::consts::TAU / (longest * length);
            let way = direction + turn;
            // Long waves are faster than short ones.
            let speed = f64::from((9.81 * k).sqrt() * water.wave_speed);
            let (x, z) = (way.cos() * k, way.sin() * k);
            let ahead = f64::from(x) * origin.x + f64::from(z) * origin.z;
            let gone = (speed * time - ahead).rem_euclid(std::f64::consts::TAU);
            // No steeper than waves can be.
            let height = (height * part).min(0.35 / k);
            *wave = [x, z, height, gone as f32];
        }
    }

    /// All numbers of its level got smaller by `by`.
    pub fn shift(&mut self, by: Vec3) {
        self.place -= by;
        for [kx, kz, _, gone] in &mut self.waves {
            let ahead = f64::from(*kx) * f64::from(by.x) + f64::from(*kz) * f64::from(by.z);
            *gone = (f64::from(*gone) - ahead).rem_euclid(std::f64::consts::TAU) as f32;
        }
    }

    /// How much higher than still water it is at a place, and how that
    /// rises along X and Z.
    pub fn wave(&self, x: f32, z: f32) -> [f32; 3] {
        let mut out = [0.0; 3];
        for [kx, kz, height, gone] in self.waves {
            // Whole turns are taken away first: far from the middle of the
            // world, little of a sine is left.
            let angle = f64::from(kx) * f64::from(x) + f64::from(kz) * f64::from(z);
            let angle = angle.rem_euclid(std::f64::consts::TAU) as f32 - gone;
            let crest = 2.0 * (angle.sin() - 1.0).exp();
            out[0] += height * (crest - MEAN);
            out[1] += height * crest * angle.cos() * kx;
            out[2] += height * crest * angle.cos() * kz;
        }
        out
    }

    /// How high still water is at a place and how fast it flows there, if
    /// there is any.
    pub fn still(&self, x: f32, z: f32) -> Option<(f32, Vec3)> {
        if self.river.is_empty() {
            let inside = |at: f32, half: f32| half <= 0.0 || at.abs() <= half;
            let flow = Vec3::new(self.direction[0], 0.0, self.direction[1]) * self.flow;
            return (inside(x - self.place.x, self.half[0])
                && inside(z - self.place.z, self.half[1]))
            .then_some((self.place.y, flow));
        }
        let p = Vec3::new(x, 0.0, z) - self.place;
        let mut best: Option<(f32, f32, Vec3)> = None;
        for pair in self.river.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
            let (from, way) = (flat(p - a.at), flat(b.at - a.at));
            let t = (from.dot(way) / way.length_squared().max(1e-9)).clamp(0.0, 1.0);
            let half = (a.width + (b.width - a.width) * t) / 2.0;
            let away = (from - way * t).length() / half.max(1e-6);
            if away <= 1.0 && best.is_none_or(|(least, ..)| away < least) {
                let slope = (b.at - a.at).normalize_or(a.along);
                // Slower at the banks.
                let flow = slope * self.flow * (1.0 - 0.6 * away * away);
                best = Some((away, a.at.y + (b.at.y - a.at.y) * t, flow));
            }
        }
        best.map(|(_, y, flow)| (self.place.y + y, flow))
    }

    /// How far under the surface a point is; nothing where there is no water
    /// above it.
    pub fn depth(&self, p: Vec3) -> f32 {
        self.under(p, || self.wave(p.x, p.z)[0])
    }

    /// The same without waves.
    pub fn still_depth(&self, p: Vec3) -> f32 {
        self.under(p, || 0.0)
    }

    fn under(&self, p: Vec3, wave: impl FnOnce() -> f32) -> f32 {
        let Some((level, _)) = self.still(p.x, p.z) else {
            return 0.0;
        };
        if self.depth > 0.0 && level - p.y > self.depth {
            return 0.0;
        }
        (level + wave() - p.y).max(0.0)
    }
}

/// How something is in water.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Soaked {
    /// How much of it is in, from 0 to 1.
    pub depth: f32,
    /// How the water flows around it.
    pub flow: Vec3,
    /// From its middle to the middle of the part that is in.
    pub lever: Vec3,
}

impl WaterSurface {
    /// How a box is in the water: its middle, which way it is turned, and half
    /// its size.
    pub fn soak(&self, middle: Vec3, turn: Quat, half: Vec3) -> Soaked {
        // Most things are nowhere near.
        let reach = half.length() + 2.0 * self.waves.iter().map(|w| w[2]).sum::<f32>();
        if self.river.is_empty() && middle.y - reach > self.place.y {
            return Soaked::default();
        }
        // Eight points in it that each stand for an eighth of it.
        let mut sum = 0.0;
        let mut lever = Vec3::ZERO;
        let mut flow = Vec3::ZERO;
        let up = turn.inverse() * Vec3::Y;
        let high = (up.abs().dot(half) / 2.0).max(1e-4);
        for i in 0..8 {
            let side = |bit: usize| if i >> bit & 1 == 0 { -0.5 } else { 0.5 };
            let from = turn * (Vec3::new(side(0), side(1), side(2)) * half);
            let p = middle + from;
            let Some((level, flows)) = self.still(p.x, p.z) else {
                continue;
            };
            if self.depth > 0.0 && level - p.y > self.depth {
                continue;
            }
            let deep = level + self.wave(p.x, p.z)[0] - p.y;
            let part = ((deep + high) / (2.0 * high)).clamp(0.0, 1.0);
            sum += part;
            lever += from * part;
            flow += flows * part;
        }
        if sum <= 0.0 {
            return Soaked::default();
        }
        Soaked {
            depth: sum / 8.0,
            flow: flow / sum,
            lever: lever / sum,
        }
    }
}

/// A smooth way through some points.
fn river(points: &[[f32; 4]]) -> Arc<[RiverPoint]> {
    if points.is_empty() {
        return Arc::new([]);
    }
    if points.len() < 2 || points.iter().flatten().any(|v| !v.is_finite()) {
        // Without any width there is no water. No points at all would make it
        // a lake or a sea.
        let dry = RiverPoint {
            at: Vec3::ZERO,
            width: 0.0,
            along: Vec3::X,
        };
        return Arc::new([dry; 2]);
    }
    let point = |i: isize| points[i.clamp(0, points.len() as isize - 1) as usize];
    let mut all = Vec::new();
    for i in 0..points.len() as isize - 1 {
        let [a, b, c, d] = [point(i - 1), point(i), point(i + 1), point(i + 2)];
        let long = (0..3).map(|k| (c[k] - b[k]).powi(2)).sum::<f32>().sqrt();
        let width = b[3].min(c[3]).max(0.1);
        let steps = (long / (width * RIVER_STEP)).ceil().clamp(1.0, 256.0) as usize;
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let curve = |k: usize| {
                let (p0, p1, p2, p3) = (a[k], b[k], c[k], d[k]);
                0.5 * (2.0 * p1
                    + (p2 - p0) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                    + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t * t * t)
            };
            // Straight down between two heights, so that it never flows up.
            let y = b[1] + (c[1] - b[1]) * t;
            all.push((Vec3::new(curve(0), y, curve(2)), b[3] + (c[3] - b[3]) * t));
        }
    }
    let last = points[points.len() - 1];
    all.push((Vec3::new(last[0], last[1], last[2]), last[3]));
    (0..all.len())
        .map(|i| {
            let (from, to) = (
                all[i.saturating_sub(1)].0,
                all[(i + 1).min(all.len() - 1)].0,
            );
            let way = Vec3::new(to.x - from.x, 0.0, to.z - from.z);
            RiverPoint {
                at: all[i].0,
                width: all[i].1.max(0.0),
                along: way.normalize_or(Vec3::X),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slopes_fit_the_waves_and_they_are_level_on_average() {
        let water = Water {
            waves: 0.5,
            ..Water::sea()
        };
        let surface = WaterSurface::new(&water, Vec3::ZERO, [0.0; 2], 1234.5);
        let mut sum = 0.0;
        for i in 0..4000 {
            let (x, z) = (i as f32 * 1.37, i as f32 * -0.83);
            let [y, dx, dz] = surface.wave(x, z);
            let e = 0.01;
            let near = |x: f32, z: f32| surface.wave(x, z)[0];
            assert!((dx - (near(x + e, z) - near(x - e, z)) / (2.0 * e)).abs() < 0.02);
            assert!((dz - (near(x, z + e) - near(x, z - e)) / (2.0 * e)).abs() < 0.02);
            sum += y;
        }
        assert!((sum / 4000.0f32).abs() < 0.02, "{}", sum / 4000.0);
    }

    #[test]
    fn a_river_that_is_not_finished_floods_nothing() {
        for points in [vec![[0.0, 0.0, 0.0, 5.0]], vec![[f32::NAN; 4]; 3]] {
            let water = Water::river(points, 1.0);
            let surface = WaterSurface::new(&water, Vec3::ZERO, [0.0; 2], 0.0);
            assert_eq!(surface.still(3.0, 0.0), None);
            assert_eq!(surface.depth(Vec3::new(3.0, -1.0, 0.0)), 0.0);
        }
    }

    #[test]
    fn rivers_run_down_along_their_points() {
        let points = vec![
            [0.0, 10.0, 0.0, 6.0],
            [40.0, 6.0, 0.0, 8.0],
            [60.0, 0.0, 30.0, 10.0],
        ];
        let water = Water::river(points, 2.0);
        let place = Vec3::new(100.0, 5.0, 0.0);
        let surface = WaterSurface::new(&water, place, [0.0; 2], 0.0);
        assert!(surface.river.windows(2).all(|p| p[1].at.y <= p[0].at.y));
        let (start, flow) = surface.still(100.5, 0.0).unwrap();
        assert!((start - 15.0).abs() < 0.2 && flow.x > 1.0 && flow.y < 0.0);
        assert!(surface.still(120.0, 0.0).is_some() && surface.still(120.0, 9.0).is_none());
        let (end, _) = surface.still(159.5, 29.0).unwrap();
        assert!((end - 5.0).abs() < 0.5, "{end}");
        assert_eq!(surface.depth(Vec3::new(120.0, -20.0, 0.0)), 0.0);
        assert!(surface.depth(Vec3::new(120.0, 11.0, 0.0)) > 1.0);
    }
}
