//! The colors that sunlight gets on its way through the air of a planet.
//!
//! After Hillaire, "A Scalable and Production Ready Sky and Atmosphere
//! Rendering Technique" (2020), on the processor: tables of what comes through
//! and of light that is scattered many times are made once for each [`Air`],
//! and an [`AirView`] for each place of the sun.
use quasar_math::Vec3;
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::{Arc, Mutex};

/// The air of a planet, for a [`Sky`](crate::Sky) whose colors come from how it
/// scatters sunlight. The usual values are those of the earth. Lengths are in
/// kilometers.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Air {
    /// How much of red, green and blue light the air itself scatters on each
    /// kilometer at sea level. More of one color makes a sky of it, and a
    /// sunset of the others.
    pub scatter: [f32; 3],
    /// How far up there is a third as much air as at sea level.
    pub height: f32,
    /// How much light dust and mist scatter on each kilometer at sea level.
    /// They make the horizon white and the sun shine in a wide ring: 0.004 is
    /// a clear day and 0.05 a hazy one.
    pub dust: f32,
    /// How much light they swallow.
    pub dust_dark: f32,
    /// How far up there is a third as much dust.
    pub dust_height: f32,
    /// How much of it goes on toward where it was going, from 0 to 0.95.
    pub dust_forward: f32,
    /// What ozone, high up, swallows on each kilometer. It keeps the sky blue
    /// after sunset.
    pub ozone: [f32; 3],
    /// How large the planet is, from its middle to the ground, and how far up
    /// its air reaches.
    pub radius: f32,
    pub thickness: f32,
    /// How much light the ground gives back to the air.
    pub ground: [f32; 3],
    /// How far above sea level the scene is. The sky gets darker further up,
    /// and the horizon lower.
    pub altitude: f32,
    /// How bright the sky is next to the sun's light. 1 is as it is, 2 as
    /// photos and films show it.
    pub brightness: f32,
    /// How much eyes get used to less light: at 0 a sunset is as dark as it
    /// is, at 1 as bright as noon.
    pub adapt: f32,
}

impl Default for Air {
    fn default() -> Self {
        Self {
            scatter: [0.005_802, 0.013_558, 0.033_1],
            height: 8.0,
            dust: 0.004,
            dust_dark: 0.000_44,
            dust_height: 1.2,
            dust_forward: 0.8,
            ozone: [0.000_65, 0.001_881, 0.000_085],
            radius: 6360.0,
            thickness: 100.0,
            ground: [0.3; 3],
            altitude: 0.0,
            brightness: 2.0,
            adapt: 0.35,
        }
    }
}

impl Air {
    /// With numbers that can be worked with, whatever is in it.
    fn sound(&self) -> Self {
        let usual = Self::default();
        let within = |v: f32, least: f32, most: f32, other: f32| {
            if v.is_finite() {
                v.clamp(least, most)
            } else {
                other
            }
        };
        let each = |v: [f32; 3], most: f32, other: [f32; 3]| {
            std::array::from_fn(|i| within(v[i], 0.0, most, other[i]))
        };
        let radius = within(self.radius, 1.0, 1.0e6, usual.radius);
        let thickness = within(self.thickness, 0.1, radius, usual.thickness);
        Self {
            scatter: each(self.scatter, 10.0, usual.scatter),
            height: within(self.height, 0.01, 1.0e4, usual.height),
            dust: within(self.dust, 0.0, 10.0, usual.dust),
            dust_dark: within(self.dust_dark, 0.0, 10.0, usual.dust_dark),
            dust_height: within(self.dust_height, 0.01, 1.0e4, usual.dust_height),
            dust_forward: within(self.dust_forward, 0.0, 0.95, usual.dust_forward),
            ozone: each(self.ozone, 10.0, usual.ozone),
            radius,
            thickness,
            ground: each(self.ground, 1.0, usual.ground),
            altitude: within(self.altitude, 0.0, thickness * 0.98, 0.0).max(0.001),
            brightness: within(self.brightness, 0.0, 100.0, usual.brightness),
            adapt: within(self.adapt, 0.0, 1.0, usual.adapt),
        }
    }

    /// Whether the tables of both are the same.
    fn is_like(&self, other: &Self) -> bool {
        let same = |a: &Self| Self {
            altitude: 0.0,
            dust_forward: 0.0,
            brightness: 1.0,
            adapt: 0.0,
            ..*a
        };
        same(self) == same(other)
    }

    /// What there is `up` kilometers up: how much the air scatters, how much
    /// dust does, and how much is lost in all.
    fn at(&self, up: f32) -> (Vec3, f32, Vec3) {
        let air = Vec3::from(self.scatter) * (-up / self.height).exp();
        let dust = (-up / self.dust_height).exp();
        // Ozone lies in a layer around a quarter of the way up.
        let layer = self.thickness * 0.25;
        let ozone = (1.0 - (up - layer).abs() / (layer * 0.6)).max(0.0);
        let lost = air + (self.dust + self.dust_dark) * dust + Vec3::from(self.ozone) * ozone;
        (air, self.dust * dust, lost)
    }

    /// How far it is from `far` off the middle of the planet, along a way with
    /// the cosine `rise` to straight up, to a ball of `radius`.
    fn way_to(far: f32, rise: f32, radius: f32) -> Option<f32> {
        let half = far * rise;
        let root = half * half - far * far + radius * radius;
        if root < 0.0 {
            return None;
        }
        let root = root.sqrt();
        let (first, second) = (-half - root, -half + root);
        if first > 0.0 {
            Some(first)
        } else {
            (second > 0.0).then_some(second)
        }
    }

    fn top(&self) -> f32 {
        self.radius + self.thickness
    }

    /// How far below straight ahead the horizon is, in radians.
    fn dip(&self, up: f32) -> f32 {
        (self.radius / (self.radius + up)).clamp(0.0, 1.0).acos()
    }
}

/// How many heights and directions there are in the tables.
const THROUGH: [usize; 2] = [64, 32];
const MANY: [usize; 2] = [24, 16];

/// What is the same for all places of the sun.
struct Tables {
    air: Air,
    /// How much light gets from outside to a height, for each direction.
    through: Vec<Vec3>,
    /// Light that was scattered more than once, for each height of the sun
    /// and height above the ground.
    many: Vec<Vec3>,
    /// How bright something white on the ground is, with the sun straight
    /// above it.
    noon: f32,
    /// The last few views, to not make them again while nothing moves.
    views: Mutex<Vec<([f32; 4], Arc<AirView>)>>,
}

fn between(table: &[Vec3], [w, h]: [usize; 2], x: f32, y: f32) -> Vec3 {
    let (x, y) = (
        x.clamp(0.0, 1.0) * (w - 1) as f32,
        y.clamp(0.0, 1.0) * (h - 1) as f32,
    );
    let (i, j) = ((x as usize).min(w - 2), (y as usize).min(h - 2));
    let (u, v) = (x - i as f32, y - j as f32);
    let row = |j: usize| table[j * w + i].lerp(table[j * w + i + 1], u);
    row(j).lerp(row(j + 1), v)
}

impl Tables {
    fn new(air: Air) -> Self {
        let mut tables = Self {
            air,
            through: Vec::new(),
            many: Vec::new(),
            noon: 1.0,
            views: Mutex::default(),
        };
        let [w, h] = THROUGH;
        tables.through = (0..w * h)
            .map(|i| {
                let across = (i % w) as f32 / (w - 1) as f32;
                let up = tables.up_at((i / w) as f32 / (h - 1) as f32);
                // From the horizon to straight up, most of them low.
                let low = -(air.dip(up)).sin();
                let rise = low + (1.0 - low) * across * across;
                tables.pass(up, rise)
            })
            .collect();
        let [w, h] = MANY;
        tables.many = (0..w * h)
            .map(|i| {
                let sun = (i % w) as f32 / (w - 1) as f32 * 2.0 - 1.0;
                let up = tables.up_at((i / w) as f32 / (h - 1) as f32);
                tables.bounced(up, sun)
            })
            .collect();
        let low = Air {
            altitude: 0.001,
            ..air
        };
        tables.noon = AirView::new(&tables, &low, 1.0).on_ground(1.0);
        tables
    }

    /// The height of a row; most are low.
    fn up_at(&self, row: f32) -> f32 {
        (self.air.thickness * row * row).clamp(0.001, self.air.thickness * 0.999)
    }

    fn row_of(&self, up: f32) -> f32 {
        (up / self.air.thickness).max(0.0).sqrt()
    }

    /// What is left of light from outside.
    fn pass(&self, up: f32, rise: f32) -> Vec3 {
        const STEPS: usize = 40;
        let air = &self.air;
        let far = air.radius + up;
        let Some(whole) = Air::way_to(far, rise, air.top()) else {
            return Vec3::ONE;
        };
        let step = whole / STEPS as f32;
        let lost = (0..STEPS).fold(Vec3::ZERO, |sum, i| {
            let t = (i as f32 + 0.5) * step;
            let there = (far * far + t * t + 2.0 * far * t * rise).sqrt();
            sum + air.at((there - air.radius).max(0.0)).2 * step
        });
        (-lost).exp()
    }

    /// The same from the table; nothing where the planet is in the way.
    /// `size` is how wide the sun is, half of it and in radians: it sets
    /// bit by bit.
    fn through(&self, up: f32, rise: f32) -> Vec3 {
        const SIZE: f32 = 0.005;
        let low = -(self.air.dip(up)).sin();
        let seen = crate::sky::smooth(-SIZE, SIZE, rise - low);
        if seen <= 0.0 {
            return Vec3::ZERO;
        }
        let across = ((rise - low) / (1.0 - low)).max(0.0).sqrt();
        between(&self.through, THROUGH, across, self.row_of(up)) * seen
    }

    /// Light that was scattered twice or more often, coming from everywhere,
    /// for a sun as bright as 1.
    fn bounced(&self, up: f32, sun: f32) -> Vec3 {
        const WAYS: usize = 48;
        const STEPS: usize = 16;
        let air = &self.air;
        let far = air.radius + up;
        let sun_side = (1.0 - sun * sun).max(0.0).sqrt();
        let (mut second, mut again) = (Vec3::ZERO, Vec3::ZERO);
        for i in 0..WAYS {
            let rise = 1.0 - (2.0 * i as f32 + 1.0) / WAYS as f32;
            let side = (1.0 - rise * rise).sqrt() * (i as f32 * 2.399_963_2).cos();
            let ground = Air::way_to(far, rise, air.radius).filter(|_| rise < 0.0);
            let whole = ground
                .or_else(|| Air::way_to(far, rise, air.top()))
                .unwrap_or(0.0);
            let step = whole / STEPS as f32;
            let toward_sun = rise * sun + side * sun_side;
            let mut left = Vec3::ONE;
            for k in 0..STEPS {
                let t = (k as f32 + 0.5) * step;
                let there = (far * far + t * t + 2.0 * far * t * rise).sqrt();
                let (thin, dust, lost) = air.at((there - air.radius).max(0.0));
                let scattered = thin + dust;
                let passes = (-lost * step).exp();
                let share = (Vec3::ONE - passes) / lost.max(Vec3::splat(1e-9));
                let sun_there = (far * sun + t * toward_sun) / there;
                let light = self.through(there - air.radius, sun_there);
                second += left * scattered * share * light / (4.0 * PI);
                again += left * scattered * share;
                left *= passes;
            }
            if ground.is_some() {
                let sun_there = (far * sun + whole * toward_sun) / air.radius;
                let light = self.through(0.001, sun_there) * sun_there.max(0.0);
                second += left * light * Vec3::from(air.ground) / PI;
            }
        }
        let ways = WAYS as f32;
        (second / ways) / (Vec3::ONE - (again / ways).min(Vec3::splat(0.98)))
    }

    /// The light along a way: what the air scatters evenly, and what dust
    /// does, still without how much of that goes on ahead.
    fn along(&self, up: f32, rise: f32, side: f32, sun: f32) -> [Vec3; 2] {
        const STEPS: usize = 28;
        let air = &self.air;
        let far = air.radius + up;
        let sun_side = (1.0 - sun * sun).max(0.0).sqrt();
        let toward_sun = rise * sun + side * sun_side;
        let ground = Air::way_to(far, rise, air.radius).filter(|_| rise < 0.0);
        let whole = ground
            .or_else(|| Air::way_to(far, rise, air.top()))
            .unwrap_or(0.0);
        let even = 3.0 / (16.0 * PI) * (1.0 + toward_sun * toward_sun);
        let (mut thin_light, mut dust_light) = (Vec3::ZERO, Vec3::ZERO);
        let mut left = Vec3::ONE;
        let mut before = 0.0;
        for k in 0..STEPS {
            // Short steps first: most of what is seen is near.
            let end = whole * ((k + 1) as f32 / STEPS as f32).powi(2);
            let step = end - before;
            let t = before + step * 0.5;
            before = end;
            let there = (far * far + t * t + 2.0 * far * t * rise).sqrt();
            let height = (there - air.radius).max(0.0);
            let (thin, dust, lost) = air.at(height);
            let passes = (-lost * step).exp();
            let share = left * (Vec3::ONE - passes) / lost.max(Vec3::splat(1e-9));
            let sun_there = (far * sun + t * toward_sun) / there;
            let light = self.through(height, sun_there);
            let row = self.row_of(height);
            let many = between(&self.many, MANY, sun_there * 0.5 + 0.5, row);
            thin_light += share * (thin * light * even + (thin + dust) * many);
            dust_light += share * dust * light;
            left *= passes;
        }
        if ground.is_some() {
            let sun_there = (far * sun + whole * toward_sun) / air.radius;
            let light = self.through(0.001, sun_there) * sun_there.max(0.0);
            let many = between(&self.many, MANY, sun_there * 0.5 + 0.5, 0.0);
            thin_light += left * Vec3::from(air.ground) * (light / PI + many);
        }
        [thin_light, dust_light]
    }
}

/// How many directions an [`AirView`] knows: around, from the sun to the
/// other side, and from below to straight up.
pub const AIR_AROUND: usize = 16;
pub const AIR_UP: usize = 32;
/// How many of those are below the horizon.
const BELOW: usize = 8;

/// How bright a light looks.
fn brightness(light: Vec3) -> f32 {
    light.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// The color of the air in every direction, for one place of the sun. Colors
/// are light, for a sun whose light is 1 before it gets into the air.
#[derive(Clone, Debug, PartialEq)]
pub struct AirView {
    /// For each direction, [`AIR_AROUND`] from the sun away and as often as
    /// [`AIR_UP`]: light that the air scatters, and light that dust does,
    /// before [`dust_ahead`](Self::dust_ahead).
    pub table: Vec<[[f32; 3]; 2]>,
    /// How far below straight ahead the horizon is, in radians.
    pub dip: f32,
    /// How much light of dust goes on ahead.
    pub forward: f32,
    /// What is left of the sun's light.
    pub sun: [f32; 3],
    /// What comes from all of the sky onto the ground, as an even light.
    pub ambient: [f32; 3],
    /// How much brighter eyes see it all that got used to it
    /// ([`Air::adapt`]).
    pub adapted: f32,
}

impl AirView {
    /// `sun` is how high the sun is, the sine of its angle.
    fn new(tables: &Tables, air: &Air, sun: f32) -> Self {
        let up = air.altitude;
        let dip = air.dip(up);
        let table = (0..AIR_AROUND * AIR_UP)
            .map(|i| {
                let around = (i % AIR_AROUND) as f32 / (AIR_AROUND - 1) as f32 * PI;
                let angle = Self::angle(i / AIR_AROUND, dip);
                let side = angle.cos() * around.cos();
                tables
                    .along(up, angle.sin(), side, sun)
                    .map(|v| v.to_array())
            })
            .collect();
        let mut view = Self {
            table,
            dip,
            forward: air.dust_forward,
            sun: tables.through(up, sun).to_array(),
            ambient: [0.0; 3],
            adapted: 1.0,
        };
        let (mut sum, mut total) = (Vec3::ZERO, 0.0);
        for i in 0..12 {
            // Evenly over half of all around.
            let rise = (i as f32 + 0.5) / 12.0;
            for k in 0..12 {
                let around = (k as f32 + 0.5) / 12.0 * PI;
                sum += Vec3::from(view.color(rise, around, sun)) * rise;
                total += rise;
            }
        }
        view.ambient = (sum / total).to_array();
        // The glow around a low sun keeps eyes from getting used to the dark
        // of the ground.
        let rise = (sun.max(0.0) + 0.1).min(1.0);
        let glow = brightness(view.color(rise, 0.25, sun).into());
        let now = (view.on_ground(sun).max(glow * 0.3)).max(tables.noon * 0.005);
        view.adapted = (tables.noon / now).max(1.0).powf(air.adapt);
        view
    }

    fn between(&self, other: &Self, part: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * part;
        let mix3 = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| mix(a[i], b[i]));
        let both = self.table.iter().zip(&other.table);
        Self {
            table: both
                .map(|(a, b)| [mix3(a[0], b[0]), mix3(a[1], b[1])])
                .collect(),
            sun: mix3(self.sun, other.sun),
            ambient: mix3(self.ambient, other.ambient),
            adapted: mix(self.adapted, other.adapted),
            ..*self
        }
    }

    /// How bright something white that lies on the ground is.
    fn on_ground(&self, sun: f32) -> f32 {
        let light = Vec3::from(self.sun) * sun.max(0.0) / PI + Vec3::from(self.ambient);
        brightness(light)
    }

    /// The angle above straight ahead that a row is for.
    fn angle(row: usize, dip: f32) -> f32 {
        if row >= BELOW {
            let t = (row - BELOW) as f32 / (AIR_UP - BELOW - 1) as f32;
            -dip + 1e-4 + (FRAC_PI_2 + dip) * t * t
        } else {
            let t = (BELOW - 1 - row) as f32 / (BELOW - 1) as f32;
            -dip - 1e-3 - (FRAC_PI_2 - dip) * t * t
        }
    }

    /// How much of its light dust sends on at an angle to where it was going,
    /// given as its cosine.
    pub fn dust_ahead(&self, toward: f32) -> f32 {
        let g = self.forward;
        let part = (1.0 + g * g - 2.0 * g * toward).max(1e-4);
        3.0 * (1.0 - g * g) * (1.0 + toward * toward)
            / (8.0 * PI * (2.0 + g * g) * part * part.sqrt())
    }

    /// The color where the sine of the angle above straight ahead is `rise`,
    /// `around` radians from the sun, that is `sun` high.
    pub fn color(&self, rise: f32, around: f32, sun: f32) -> [f32; 3] {
        let angle = rise.clamp(-1.0, 1.0).asin();
        let above = angle + self.dip;
        let row = if above >= 0.0 {
            let last = (AIR_UP - BELOW - 1) as f32;
            BELOW as f32 + (above / (FRAC_PI_2 + self.dip)).clamp(0.0, 1.0).sqrt() * last
        } else {
            let last = (BELOW - 1) as f32;
            last - (-above / (FRAC_PI_2 - self.dip)).clamp(0.0, 1.0).sqrt() * last
        };
        let from = if above >= 0.0 { BELOW } else { 0 };
        let to = if above >= 0.0 { AIR_UP - 2 } else { BELOW - 2 };
        let i = (row as usize).clamp(from, to);
        let across = (around.abs() / PI).clamp(0.0, 1.0) * (AIR_AROUND - 1) as f32;
        let k = (across as usize).min(AIR_AROUND - 2);
        let (u, v) = (across - k as f32, row - i as f32);
        let mix = |part: usize| {
            let at = |i: usize, k: usize| Vec3::from(self.table[i * AIR_AROUND + k][part]);
            let line = |i: usize| at(i, k).lerp(at(i, k + 1), u);
            line(i).lerp(line(i + 1), v)
        };
        let side = (1.0 - rise * rise).max(0.0).sqrt() * around.cos();
        let toward = rise * sun + side * (1.0 - sun * sun).max(0.0).sqrt();
        (mix(0) + mix(1) * self.dust_ahead(toward)).to_array()
    }
}

/// How far apart, as sines, places of the sun are that get views of their own.
/// Between two, the view is between theirs.
const FINE: f32 = 0.004;
/// How many kinds of air, and views of each, are kept.
const KEPT: usize = 4;

/// The view of `air` for a sun as high as `sun`, the sine of its angle. It takes
/// a moment for a sun that has moved on by a quarter of a degree, and next to
/// nothing in between.
pub fn air_view(air: &Air, sun: f32) -> Arc<AirView> {
    static ALL: Mutex<Vec<Arc<Tables>>> = Mutex::new(Vec::new());
    let air = air.sound();
    let sun = if sun.is_finite() { sun } else { 0.0 }.clamp(-1.0, 1.0) / FINE;
    let tables = {
        // Whoever failed in between left nothing half done.
        let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        let found = all.iter().position(|t| t.air.is_like(&air));
        let tables = match found {
            Some(i) => all.remove(i),
            None => Arc::new(Tables::new(air)),
        };
        all.insert(0, tables.clone());
        all.truncate(KEPT);
        tables
    };
    let mut views = tables.views.lock().unwrap_or_else(|e| e.into_inner());
    let mut one = |step: f32| {
        let sun = (step * FINE).clamp(-1.0, 1.0);
        let key = [sun, air.altitude, air.dust_forward, air.adapt];
        let view = match views.iter().position(|(k, _)| *k == key) {
            Some(i) => views.remove(i).1,
            None => Arc::new(AirView::new(&tables, &air, sun)),
        };
        views.insert(0, (key, view.clone()));
        views.truncate(KEPT);
        view
    };
    let (below, part) = (one(sun.floor()), sun - sun.floor());
    if part < 1e-3 {
        return below;
    }
    Arc::new(below.between(&one(sun.floor() + 1.0), part))
}

/// The air of a sky in one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct AirNow {
    pub view: Arc<AirView>,
    /// Toward the sun, also when it has set.
    pub sun: Vec3,
    /// The sun's light before it gets into the air: the colors of `view` are
    /// for 1.
    pub light: [f32; 3],
    /// What a sky has at night by itself, straight up and at the horizon.
    pub night: [[f32; 3]; 2],
    /// How far clouds have taken the color out of it, and what is left of its
    /// light.
    pub grey: f32,
    pub bright: f32,
}

impl AirNow {
    /// The light from a direction, without the sun itself, its night and what
    /// covers it.
    pub fn color(&self, toward: Vec3) -> [f32; 3] {
        let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z).normalize_or_zero();
        let around = flat(toward).dot(flat(self.sun)).clamp(-1.0, 1.0).acos();
        let color = self.view.color(toward.y, around, self.sun.y);
        std::array::from_fn(|i| color[i] * self.light[i])
    }
}

/// Light of the sky as the color that shows it on a screen. The glow around a
/// low sun is many times as bright as a screen: it gets close to that, and
/// keeps its color.
pub(crate) fn on_screen(light: [f32; 3]) -> [f32; 3] {
    let most = light.iter().fold(1e-6f32, |a, b| a.max(*b));
    let shown = if most > 0.5 {
        1.0 - 0.5 * (1.0 - most * 2.0).exp()
    } else {
        most
    };
    light.map(|c| {
        let c = c.max(0.0) * shown / most;
        if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn high(degrees: f32) -> f32 {
        degrees.to_radians().sin()
    }

    fn at(air: Air, degrees: f32) -> Arc<AirView> {
        air_view(&air, high(degrees))
    }

    fn light(color: [f32; 3]) -> f32 {
        brightness(color.into())
    }

    #[test]
    fn noon_is_blue_and_whiter_at_the_horizon() {
        let view = at(Air::default(), 60.0);
        let [r, g, b] = view.color(1.0, 0.0, high(60.0));
        assert!(b > g * 1.5 && g > r * 1.5, "{r} {g} {b}");
        let low = view.color(0.02, 2.0, high(60.0));
        assert!(low[2] / low[0] < b / r * 0.6, "{low:?}");
        assert!(light(low) > light([r, g, b]) * 1.5);
        // Most light of the sun comes through.
        assert!(view.sun.iter().all(|c| (0.6..1.0).contains(c)));
    }

    #[test]
    fn a_low_sun_is_red_and_the_sky_across_from_it_is_not() {
        let sun = high(2.0);
        let view = at(Air::default(), 2.0);
        assert!(view.sun[0] > view.sun[2] * 5.0, "{:?}", view.sun);
        let toward = view.color(0.04, 0.2, sun);
        let away = view.color(0.04, 3.0, sun);
        assert!(toward[0] > toward[2] * 1.5, "{toward:?}");
        assert!(light(toward) > light(away) * 2.0, "{toward:?} {away:?}");
        // Ozone keeps it blue above.
        let up = |air| {
            let c = at(air, 2.0).color(1.0, 0.0, sun);
            c[2] / c[1]
        };
        let without = Air {
            ozone: [0.0; 3],
            ..Air::default()
        };
        assert!(up(Air::default()) > up(without) * 1.1);
    }

    #[test]
    fn it_gets_dark_and_stays_so() {
        let mut last = f32::MAX;
        for degrees in [30.0, 5.0, 0.0, -3.0, -6.0, -12.0, -30.0, -90.0] {
            let now = light(at(Air::default(), degrees).ambient);
            assert!(now <= last && now >= 0.0, "{degrees}: {now} after {last}");
            last = now;
        }
        assert!(last < 1e-6);
        let dusk = at(Air::default(), -4.0);
        assert_eq!(dusk.sun, [0.0; 3]);
        assert!(light(dusk.ambient) > 0.0);
    }

    #[test]
    fn higher_up_it_is_darker_and_the_horizon_lower() {
        let ground = at(Air::default(), 40.0);
        let above = |altitude| {
            let air = Air {
                altitude,
                ..Air::default()
            };
            at(air, 40.0)
        };
        let (plane, space) = (above(12.0), above(95.0));
        let up = |view: &AirView| light(view.color(1.0, 0.0, high(40.0)));
        assert!(up(&plane) < up(&ground) * 0.5);
        assert!(up(&space) < up(&ground) * 0.01);
        // As far down as a planet of this size has it.
        assert!((plane.dip.to_degrees() - 3.5).abs() < 0.1);
        assert!((space.dip.to_degrees() - 9.8).abs() < 0.2);
        // There the air is a bright line along the edge of the planet.
        let low = -(space.dip - 0.01).sin();
        assert!(light(space.color(low, 1.0, high(40.0))) > up(&space) * 50.0);
    }

    #[test]
    fn dust_makes_the_sun_shine_in_a_ring() {
        let ring = |dust| {
            let air = Air {
                dust,
                ..Air::default()
            };
            let view = at(air, 30.0);
            let of = |around| light(view.color(0.5, around, high(30.0)));
            of(0.1) / of(1.5)
        };
        assert!(ring(0.02) > ring(0.002) * 2.0);
        // All of what it sends on is what came to it.
        let view = at(Air::default(), 30.0);
        let steps = 20_000;
        let all: f32 = (0..steps)
            .map(|i| view.dust_ahead((i as f32 + 0.5) / steps as f32 * 2.0 - 1.0))
            .sum();
        let all = all * 2.0 / steps as f32 * 2.0 * PI;
        assert!((all - 1.0).abs() < 0.01, "{all}");
    }

    #[test]
    fn eyes_get_used_to_a_sunset_as_far_as_they_are_let() {
        let adapted = |adapt, degrees| {
            let air = Air {
                adapt,
                ..Air::default()
            };
            at(air, degrees).adapted
        };
        assert_eq!(adapted(0.0, 3.0), 1.0);
        assert!(adapted(0.35, 3.0) > 1.5);
        assert!(adapted(1.0, 3.0) > adapted(0.35, 3.0));
        assert!(adapted(1.0, -40.0) <= 201.0);
    }

    /// Whatever is in a file, nothing of it reaches the screen as a number
    /// that is none.
    #[test]
    fn strange_numbers_are_put_right() {
        let far = [f32::NAN, f32::INFINITY, -1.0, 0.0, 1e30];
        for v in far {
            let air = Air {
                scatter: [v; 3],
                height: v,
                dust: v,
                dust_dark: v,
                dust_height: v,
                dust_forward: v,
                ozone: [v; 3],
                radius: v,
                thickness: v,
                ground: [v; 3],
                altitude: v,
                brightness: v,
                adapt: v,
            };
            for sun in [1.0, 0.0, -0.5] {
                let view = air_view(&air, sun);
                let sound = |c: &f32| c.is_finite() && *c >= 0.0;
                assert!(view.table.iter().flatten().flatten().all(sound), "{v}");
                assert!(view.sun.iter().chain(&view.ambient).all(sound), "{v}");
                assert!(view.adapted.is_finite() && view.dip.is_finite());
            }
        }
    }
}
