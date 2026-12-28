//! What a sky looks like at any hour, with anything in the air.
use crate::air::{Air, AirNow, air_view, on_screen};
use crate::atmosphere::Atmosphere;
use quasar_math::Vec3;
use serde::{Deserialize, Deserializer, Serialize};

/// Most bodies of a [`Sky`] that are drawn.
pub const MAX_BODIES: usize = 6;

/// The colors of a [`Sky`] at one time of day.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkyColors {
    /// Straight up.
    pub top: [f32; 3],
    /// Where it meets the land. Distance [haze](Sky::haze) has it too.
    pub horizon: [f32; 3],
    /// The light that comes from everywhere, also in shadows.
    pub ambient: [f32; 3],
}

impl SkyColors {
    /// Reads some of the colors; the others are `self`'s.
    fn read<'de, D: Deserializer<'de>>(self, from: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Part {
            top: Option<[f32; 3]>,
            horizon: Option<[f32; 3]>,
            ambient: Option<[f32; 3]>,
        }
        let part = Part::deserialize(from)?;
        Ok(Self {
            top: part.top.unwrap_or(self.top),
            horizon: part.horizon.unwrap_or(self.horizon),
            ambient: part.ambient.unwrap_or(self.ambient),
        })
    }
}

fn read_day<'de, D: Deserializer<'de>>(from: D) -> Result<SkyColors, D::Error> {
    Sky::default().day.read(from)
}

fn read_sunset<'de, D: Deserializer<'de>>(from: D) -> Result<SkyColors, D::Error> {
    Sky::default().sunset.read(from)
}

fn read_night<'de, D: Deserializer<'de>>(from: D) -> Result<SkyColors, D::Error> {
    Sky::default().night.read(from)
}

/// The sun, a moon, or whatever crosses a [`Sky`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkyBody {
    pub color: [f32; 3],
    /// How strongly it lights the scene. 0 is only seen.
    pub light: f32,
    /// How wide it is, in degrees. The real sun is half a degree.
    pub size: f32,
    /// How far its shine reaches around it: 1 is a sun, 0 none.
    pub glow: f32,
    /// How many hours behind the sun it is: 12 rises when the sun sets.
    pub behind: f32,
    /// How far its way leans from straight above, in degrees.
    pub tilt: f32,
    /// How much of it is lit, from 0 to 1. Less than 1 is a crescent.
    pub phase: f32,
}

impl Default for SkyBody {
    fn default() -> Self {
        Self {
            color: [1.0, 0.95, 0.86],
            light: 1.4,
            size: 2.5,
            glow: 1.0,
            behind: 0.0,
            tilt: 35.0,
            phase: 1.0,
        }
    }
}

/// The sky around the whole scene: it colors the background, and lights
/// everything with its sun and moon. [`SkyNow::at`] tells what it looks like at
/// an hour, with something in the air.
///
/// The first of its bodies that is above the horizon and gives light casts
/// the shadows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sky {
    /// In a scene, colors that are left out stay the usual ones of that time.
    #[serde(deserialize_with = "read_day")]
    pub day: SkyColors,
    /// While the sun is low.
    #[serde(deserialize_with = "read_sunset")]
    pub sunset: SkyColors,
    #[serde(deserialize_with = "read_night")]
    pub night: SkyColors,
    /// Colors as sunlight gets them in the air of a planet, in place of `day`
    /// and `sunset`. Of `night`, the glow of a night sky stays.
    pub air: Option<Air>,
    /// The sun first: day and night come from where it is.
    pub bodies: Vec<SkyBody>,
    /// How many stars are seen at night, from 0 to 1.
    pub stars: f32,
    /// How much of it clouds cover, from 0 to 1. An [`Atmosphere`] adds to it.
    pub clouds: f32,
    /// The color of clouds in full light.
    pub cloud_color: [f32; 3],
    /// A picture in the asset folder that goes all around (twice as wide as
    /// high), instead of the colors above. They still color the light.
    pub picture: String,
    /// How far away the horizon's color hides everything. 0 is clear air.
    pub haze: f32,
    /// Turns the whole sky around, in degrees. At 0 the sun rises at +X.
    pub turn: f32,
    /// Whether what lights the scene casts shadows.
    pub shadows: bool,
    /// How far from the camera shadows are drawn. Shorter is sharper.
    pub shadow_distance: f32,
}

impl Default for Sky {
    fn default() -> Self {
        Self {
            day: SkyColors {
                top: [0.10, 0.28, 0.66],
                horizon: [0.50, 0.68, 0.86],
                ambient: [0.42, 0.47, 0.54],
            },
            sunset: SkyColors {
                top: [0.12, 0.16, 0.36],
                horizon: [0.86, 0.42, 0.20],
                ambient: [0.34, 0.28, 0.31],
            },
            night: SkyColors {
                top: [0.004, 0.007, 0.022],
                horizon: [0.018, 0.027, 0.06],
                ambient: [0.07, 0.09, 0.16],
            },
            air: None,
            bodies: vec![
                SkyBody::default(),
                SkyBody {
                    color: [0.62, 0.72, 1.0],
                    light: 0.28,
                    size: 2.0,
                    glow: 0.15,
                    behind: 12.0,
                    tilt: 25.0,
                    phase: 0.8,
                },
            ],
            stars: 0.6,
            clouds: 0.25,
            cloud_color: [1.0; 3],
            picture: String::new(),
            haze: 5000.0,
            turn: 0.0,
            shadows: true,
            shadow_distance: 150.0,
        }
    }
}

pub(crate) fn smooth(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn brightness(c: [f32; 3]) -> f32 {
    c[0] * 0.3 + c[1] * 0.6 + c[2] * 0.1
}

/// One body of the sky as it is seen now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BodyNow {
    /// Where it is seen, as a unit vector.
    pub direction: Vec3,
    pub color: [f32; 3],
    /// How far it reaches from its middle, in radians.
    pub radius: f32,
    pub glow: f32,
    pub phase: f32,
    /// How much of it comes through clouds and haze.
    pub clear: f32,
}

/// The light that a sky gives the scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyLight {
    /// The way the light travels.
    pub direction: Vec3,
    pub color: [f32; 3],
    pub intensity: f32,
}

/// How haze looks toward the sun.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sunward {
    pub color: [f32; 3],
    /// Toward the sun, straight ahead.
    pub direction: Vec3,
    /// How fast it turns into the other color away from there: the power of
    /// the cosine.
    pub sharpness: f32,
}

/// The sky in one moment: everything needed to draw it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkyNow {
    /// Whether there is a [`Sky`]. Without one the rest means nothing.
    pub is_there: bool,
    pub top: [f32; 3],
    pub horizon: [f32; 3],
    pub ambient: [f32; 3],
    /// The color of far away things, and how far away it hides them; 0 is
    /// never.
    pub haze: [f32; 3],
    pub sight: f32,
    /// The color of far away things toward the sun, where that differs.
    pub sunward: Option<Sunward>,
    /// Where the colors come from, if the sky has an [`Air`].
    pub scattered: Option<AirNow>,
    pub bodies: Vec<BodyNow>,
    /// What lights the scene, if anything does.
    pub light: Option<SkyLight>,
    pub shadows: bool,
    pub shadow_distance: f32,
    /// How bright stars are, and how far they have turned, in radians.
    pub stars: f32,
    pub stars_turned: f32,
    pub clouds: f32,
    /// In full light, and on the side away from it.
    pub cloud_colors: [[f32; 3]; 2],
    /// How far clouds have drifted.
    pub drifted: [f32; 2],
    pub flash: f32,
    pub picture: String,
    /// How bright the picture is.
    pub picture_light: f32,
    pub turn: f32,
    /// 1 at day and 0 at night.
    pub daylight: f32,
    /// What is in the air, for what falls.
    pub air: Option<Atmosphere>,
    pub roofs: bool,
    /// Where the wind blows to.
    pub wind: [f32; 2],
    /// Seconds that count for what moves: they stand still with the game.
    pub time: f64,
}

impl SkyNow {
    /// The sky at an hour, with what is in the air.
    pub fn at(sky: &Sky, hour: f32, air: Option<&Atmosphere>) -> Self {
        let clear = Atmosphere::default();
        let w = air.unwrap_or(&clear);
        let turn = sky.turn.to_radians();
        let places: Vec<Vec3> = sky
            .bodies
            .iter()
            .take(MAX_BODIES)
            .map(|body| {
                let angle = (hour - 6.0 - body.behind) / 24.0 * std::f32::consts::TAU;
                let tilt = body.tilt.to_radians();
                let up = angle.sin();
                let p = Vec3::new(angle.cos(), up * tilt.cos(), up * tilt.sin());
                Vec3::new(
                    p.x * turn.cos() + p.z * turn.sin(),
                    p.y,
                    p.z * turn.cos() - p.x * turn.sin(),
                )
            })
            .collect();
        // By how high the sun is.
        let height = places.first().map_or(1.0, |p| p.y);
        let day = smooth(0.02, 0.35, height);
        let night = smooth(-0.02, -0.28, height);
        let sunset = 1.0 - day - night;
        let blend = |of: fn(&SkyColors) -> [f32; 3]| -> [f32; 3] {
            let (a, b, c) = (of(&sky.day), of(&sky.sunset), of(&sky.night));
            std::array::from_fn(|i| a[i] * day + b[i] * sunset + c[i] * night)
        };
        let mut top = blend(|c| c.top);
        let mut horizon = blend(|c| c.horizon);
        let mut ambient = blend(|c| c.ambient);
        let clouds = (sky.clouds + w.clouds).clamp(0.0, 1.0);
        let gloom = w.gloom.clamp(0.0, 1.0);
        // Under a closed sky everything is greyer and darker.
        let closed = w.clouds.clamp(0.0, 1.0);
        let grey = |c: [f32; 3], less: f32| {
            let light = brightness(c) * (1.0 - gloom * less);
            mix3(c, [light * 0.95, light, light * 1.07], closed * 0.85)
        };
        let mut scattered = None;
        let mut sunward = None;
        if let (Some(air), Some(sun), Some(&at)) = (&sky.air, sky.bodies.first(), places.first()) {
            let view = air_view(air, at.y);
            // Something white in the sun is as bright as the sun's `light`,
            // and gets that from half of all around.
            let much = sun.light.max(0.0) * std::f32::consts::PI * air.brightness.max(0.0);
            let now = AirNow {
                sun: at,
                light: sun.color.map(|c| c.max(0.0) * much * view.adapted),
                night: [sky.night.top, sky.night.horizon].map(|c| grey(c.map(|c| c * night), 0.6)),
                grey: closed * 0.85,
                bright: 1.0 - gloom * 0.6,
                view,
            };
            let with = |light: [f32; 3], other: [f32; 3]| -> [f32; 3] {
                let light = on_screen(light);
                std::array::from_fn(|i| light[i] + other[i] * night)
            };
            let ahead = Vec3::new(at.x, 0.0, at.z).normalize_or(Vec3::X);
            // Beside a low sun, not in it, or the glare would be everywhere.
            let low = |around: f32| {
                let up = 0.05f32.max(-now.view.dip.sin() + 0.05);
                let side = Vec3::new(-ahead.z, 0.0, ahead.x);
                now.color(
                    (ahead * around.cos() + side * around.sin())
                        .with_y(up)
                        .normalize(),
                )
            };
            let [toward, half, away] = [0.12, 0.8, 2.4].map(low);
            let share = |c: [f32; 3]| (brightness(c) - brightness(away)).max(0.0);
            let sharpness =
                (share(half) / share(toward).max(1e-6)).max(1e-6).ln() / 0.8f32.cos().ln();
            top = with(now.color(Vec3::Y), sky.night.top);
            horizon = with(away, sky.night.horizon);
            ambient = with(
                std::array::from_fn(|i| now.view.ambient[i] * now.light[i]),
                sky.night.ambient,
            );
            sunward = Some(Sunward {
                color: with(toward, sky.night.horizon),
                direction: ahead,
                sharpness: sharpness.clamp(1.0, 32.0),
            });
            scattered = Some(now);
        }
        let (top, horizon) = (grey(top, 0.6), grey(horizon, 0.6));
        let full = match &scattered {
            // Its noon.
            Some(_) => 0.8,
            None => brightness(sky.day.horizon).max(1e-3),
        };
        let light_now = brightness(horizon) / full;
        let hidden = |color| {
            let of_air = [0, 1, 2].map(|i| w.haze[i] * light_now.min(1.0));
            mix3(color, of_air, w.haze[3].clamp(0.0, 1.0))
        };
        let mut haze = hidden(horizon);
        let thick = |d: f32| if d > 0.0 { 1.0 / d } else { 0.0 };
        let hazy = thick(sky.haze) + thick(w.sight);
        let flash = w.flash.clamp(0.0, 1.0);
        let bright = flash * flash * 0.8;
        let mut ambient = grey(ambient, 0.3).map(|c| c + bright * 0.6);
        haze = haze.map(|c| c + bright * 0.5);
        if let Some(sunward) = &mut sunward {
            sunward.color = hidden(grey(sunward.color, 0.6)).map(|c| c + bright * 0.5);
        }
        for c in &mut ambient {
            *c = c.max(0.0);
        }
        let mut light = None;
        let mut dark = 1.0;
        for (i, (body, at)) in sky.bodies.iter().zip(&places).enumerate() {
            if body.light <= 0.0 {
                continue;
            }
            // The air colors and hides the sun by itself.
            if let (0, Some(now)) = (i, &scattered) {
                let through = now.view.sun;
                let most = through.iter().fold(0.0f32, |a, b| a.max(*b));
                let intensity = body.light * most * now.view.adapted * w.sun.max(0.0);
                dark *= smooth(0.0, -0.14, at.y);
                if intensity > 1e-3 {
                    light = Some(SkyLight {
                        direction: -*at,
                        color: std::array::from_fn(|i| body.color[i] * through[i] / most),
                        intensity,
                    });
                }
                continue;
            }
            // Gone when it touches the horizon, so that nothing jumps when
            // another takes over.
            let intensity = body.light * smooth(0.0, 0.16, at.y) * dark * w.sun.max(0.0);
            dark *= smooth(0.0, -0.14, at.y);
            if intensity > 1e-4 && light.is_none() {
                let low = mix3([1.0, 0.42, 0.16], [1.0; 3], smooth(0.02, 0.4, at.y));
                light = Some(SkyLight {
                    direction: -*at,
                    color: std::array::from_fn(|i| body.color[i] * low[i]),
                    intensity,
                });
            }
        }
        let through = (1.0 - closed * (0.35 + 0.6 * gloom)).clamp(0.0, 1.0);
        // The sun in the color that is left of its light.
        let sun = scattered.as_ref().map(|now: &AirNow| {
            let left = now.view.sun.map(|c| (c * now.view.adapted).min(1.0));
            on_screen(left)
        });
        let bodies = (sky.bodies.iter().zip(&places).enumerate()).map(|(i, (body, at))| BodyNow {
            direction: *at,
            color: match sun {
                Some(sun) if i == 0 => std::array::from_fn(|i| body.color[i] * sun[i]),
                _ => body.color,
            },
            radius: (body.size.clamp(0.0, 90.0) / 2.0).to_radians(),
            glow: body.glow.max(0.0) * smooth(-0.2, 0.05, at.y),
            phase: body.phase.clamp(0.0, 1.0),
            clear: through,
        });
        let sunny = light.map_or([0.0; 3], |l: SkyLight| {
            l.color.map(|c| c * l.intensity * 0.45)
        });
        let cloud = |sun: f32, dim: f32| -> [f32; 3] {
            std::array::from_fn(|i| {
                sky.cloud_color[i]
                    * (sunny[i] * sun + horizon[i] * 0.55 + ambient[i] * 0.5)
                    * (1.0 - gloom * dim)
            })
        };
        Self {
            is_there: true,
            top: top.map(|c| c + bright * 0.4),
            horizon,
            ambient,
            haze,
            sight: if hazy > 0.0 { 1.0 / hazy } else { 0.0 },
            sunward,
            scattered,
            bodies: bodies.collect(),
            light,
            shadows: sky.shadows,
            shadow_distance: sky.shadow_distance,
            stars: sky.stars.max(0.0) * smooth(0.02, -0.25, height) * through,
            stars_turned: (hour - 6.0) / 24.0 * std::f32::consts::TAU,
            clouds,
            cloud_colors: [cloud(1.0, 0.45), cloud(0.25, 0.6)],
            drifted: [0.0; 2],
            flash,
            picture: sky.picture.clone(),
            picture_light: light_now.min(1.5),
            turn,
            daylight: day + sunset * 0.5,
            air: air.cloned(),
            roofs: w.roofs,
            wind: air.map_or([0.0; 2], |a| a.wind),
            time: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_that_are_left_out_stay_as_they_are() {
        let sky = r#"{"night": {"top": [0.1, 0.0, 0.2]}, "sunset": {}}"#;
        let sky: Sky = serde_json::from_str(sky).unwrap();
        let mut same = Sky::default();
        same.night.top = [0.1, 0.0, 0.2];
        assert_eq!(sky, same);
    }

    #[test]
    fn a_whole_day_has_no_jumps() {
        no_jumps(&Sky::default(), 0.04);
    }

    #[test]
    fn nor_has_one_with_the_colors_of_air() {
        let sky = Sky {
            air: Some(Air::default()),
            ..Sky::default()
        };
        no_jumps(&sky, 0.045);
        let noon = SkyNow::at(&sky, 12.0, None);
        let dusk = SkyNow::at(&sky, 17.8, None);
        let night = SkyNow::at(&sky, 0.0, None);
        let red = |c: [f32; 3]| c[0] / c[2];
        assert!(red(noon.top) < 0.7 && red(dusk.sunward.unwrap().color) > 1.5);
        // The sun's light is as red.
        assert!(red(dusk.light.unwrap().color) > 2.0);
        // At night only its own glow is left.
        let own = SkyNow::at(&Sky::default(), 0.0, None);
        let same = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 0.005);
        assert!(same(night.top, own.top) && same(night.ambient, own.ambient));
    }

    #[test]
    fn air_is_left_out_of_files_that_have_none() {
        let sky: Sky = serde_json::from_str(r#"{"air": {"dust": 0.02}}"#).unwrap();
        let air = sky.air.unwrap();
        assert_eq!((air.dust, air.height), (0.02, Air::default().height));
        assert_eq!(serde_json::from_str::<Sky>("{}").unwrap().air, None);
    }

    fn no_jumps(sky: &Sky, most: f32) {
        let of = |hour: f32| {
            let now = SkyNow::at(sky, hour, None);
            let light = now
                .light
                .map_or(Vec3::ZERO, |l| Vec3::from(l.color) * l.intensity);
            [
                Vec3::from(now.top),
                Vec3::from(now.horizon),
                Vec3::from(now.ambient),
                Vec3::from(now.haze),
                light,
                Vec3::new(now.stars, now.daylight, 0.0),
                now.sunward.map_or(Vec3::ZERO, |s| s.color.into()),
            ]
        };
        let mut before = of(0.0);
        for i in 1..=2400 {
            let next = of(i as f32 / 100.0);
            for (k, (a, b)) in before.iter().zip(next).enumerate() {
                // The sun itself rises within minutes.
                let most = if k == 4 { most * 6.0 } else { most };
                assert!((*a - b).length() < most, "at {}: {a} {b}", i as f32 / 100.0);
            }
            before = next;
        }
        let noon = SkyNow::at(sky, 12.0, None);
        let midnight = SkyNow::at(sky, 0.0, None);
        let light = |s: &SkyNow| s.light.unwrap().intensity;
        assert!(light(&noon) > 1.3 && light(&midnight) < 0.3);
        assert!(noon.stars == 0.0 && midnight.stars > 0.5);
        assert!(noon.light.unwrap().direction.y < -0.8);
    }
}
