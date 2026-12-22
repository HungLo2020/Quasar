//! The sky, the time of day and the weather.
use crate::level::InLevel;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The time of day. It goes on by itself, in ticks, so it is saved,
/// replicated and the same for all players.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DayTime {
    /// From 0 to 24. The sun is highest at 12.
    pub hour: f32,
    /// How many seconds a day takes. 0 stands still.
    pub day_length: f32,
    /// How many midnights have passed.
    pub day: u32,
}

impl Default for DayTime {
    fn default() -> Self {
        Self {
            hour: 10.0,
            day_length: 0.0,
            day: 0,
        }
    }
}

impl DayTime {
    pub fn new(hour: f32, day_length: f32) -> Self {
        Self {
            hour,
            day_length,
            day: 0,
        }
    }

    /// Goes on by some seconds. Negative ones go back.
    pub fn pass(&mut self, seconds: f32) {
        if self.day_length > 0.0 {
            self.skip(seconds / self.day_length * 24.0);
        }
    }

    /// Skips some hours, as sleeping does.
    pub fn skip(&mut self, hours: f32) {
        let hour = self.hour + hours;
        if hour.is_finite() {
            let days = (hour / 24.0).floor();
            self.day = self.day.saturating_add_signed(days as i32);
            self.hour = (hour - days * 24.0).clamp(0.0, 24.0 - 1e-5);
        }
    }

    /// Hours until it is `hour` again.
    pub fn until(&self, hour: f32) -> f32 {
        (hour - self.hour).rem_euclid(24.0)
    }

    /// Whether it is between two hours, also across midnight: `(20, 5)` is
    /// the night.
    pub fn is_between(&self, from: f32, to: f32) -> bool {
        if from <= to {
            (from..to).contains(&self.hour)
        } else {
            self.hour >= from || self.hour < to
        }
    }
}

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
/// everything with its sun and moon. The [`DayTime`] on the same entity
/// moves them, and a [`Weather`] brings clouds and rain.
///
/// The first of its bodies that is above the horizon and gives light casts
/// the shadows. A [level](crate::Level) has one sky; of several, the first
/// counts. While
/// there is one, the camera's `clear_color` and `ambient` are not used.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(DayTime, InLevel)]
#[serde(default)]
pub struct Sky {
    pub day: SkyColors,
    /// While the sun is low.
    pub sunset: SkyColors,
    pub night: SkyColors,
    /// The sun first: day and night come from where it is.
    pub bodies: Vec<SkyBody>,
    /// How many stars are seen at night, from 0 to 1.
    pub stars: f32,
    /// How much of it clouds cover, from 0 to 1. Weather adds to it.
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

/// What the weather is. Changing [`kind`](Self::kind) blends into the new
/// one. The kinds `clear`, `cloudy`, `rain`, `storm`, `snow`, `fog` and
/// `dust` are built in.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(WeatherNow, InLevel)]
#[serde(default)]
pub struct Weather {
    pub kind: String,
    /// How many seconds it takes to become another.
    pub change: f32,
    /// A `.json` in the asset folder with more kinds by name, or other
    /// numbers for the built-in ones: see [`WeatherKind`].
    pub file: String,
    /// Kinds that take turns by themselves; one that is listed twice comes
    /// twice as often. Empty stays as it is.
    pub random: Vec<String>,
    /// How many seconds one of those lasts: at least and at most.
    pub lasts: [f32; 2],
    /// Another seed is another order.
    pub seed: u64,
    /// Where the wind comes from, in degrees: 0 is -Z, 90 is +X.
    pub wind_from: f32,
    /// Whether roofs keep out rain and snow.
    pub roofs: bool,
}

impl Default for Weather {
    fn default() -> Self {
        Self {
            kind: "clear".into(),
            change: 20.0,
            file: String::new(),
            random: Vec::new(),
            lasts: [120.0, 300.0],
            seed: 0,
            wind_from: 250.0,
            roofs: true,
        }
    }
}

impl Weather {
    pub fn new(kind: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            ..Self::default()
        }
    }
}

/// One kind of [`Weather`], as its file has it. What is left out of a file
/// is as in clear weather, or as in the built-in kind of the same name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeatherKind {
    /// How much of the sky clouds cover, on top of the sky's own.
    pub clouds: f32,
    /// How dark they are, from 0 to 1.
    pub gloom: f32,
    /// How much of the sun's light comes through.
    pub sun: f32,
    /// How far one sees, where the sky's haze reaches further. 0 changes
    /// nothing.
    pub sight: f32,
    /// What the haze is colored with; how much is the fourth number.
    pub haze: [f32; 4],
    /// How hard it rains: 1 is a downpour.
    pub rain: f32,
    pub snow: f32,
    /// How much dust, sand or ash is blown about.
    pub dust: f32,
    /// The colors of those three.
    pub rain_color: [f32; 4],
    pub snow_color: [f32; 4],
    pub dust_color: [f32; 4],
    /// How fast the wind is, in units a second.
    pub wind: f32,
    /// How many times a minute there is lightning.
    pub lightning: f32,
    /// A sound that goes on in it, in the asset folder.
    pub sound: String,
    /// How loud that is.
    pub volume: f32,
    /// Played a little after lightning.
    pub thunder: String,
}

impl Default for WeatherKind {
    fn default() -> Self {
        Self {
            clouds: 0.0,
            gloom: 0.0,
            sun: 1.0,
            sight: 0.0,
            haze: [0.6, 0.6, 0.6, 0.0],
            rain: 0.0,
            snow: 0.0,
            dust: 0.0,
            rain_color: [0.72, 0.8, 0.9, 0.35],
            snow_color: [0.95, 0.97, 1.0, 0.9],
            dust_color: [0.72, 0.52, 0.34, 0.5],
            wind: 2.0,
            lightning: 0.0,
            sound: String::new(),
            volume: 1.0,
            thunder: String::new(),
        }
    }
}

impl WeatherKind {
    /// The built-in kinds.
    pub fn built_in(name: &str) -> Option<Self> {
        let clear = Self::default();
        Some(match name {
            "clear" => clear,
            "cloudy" => Self {
                clouds: 0.6,
                gloom: 0.25,
                sun: 0.55,
                wind: 4.0,
                ..clear
            },
            "rain" => Self {
                clouds: 1.0,
                gloom: 0.6,
                sun: 0.12,
                sight: 900.0,
                haze: [0.36, 0.42, 0.48, 0.8],
                rain: 0.55,
                wind: 5.0,
                ..clear
            },
            "storm" => Self {
                clouds: 1.0,
                gloom: 0.85,
                sun: 0.03,
                sight: 450.0,
                haze: [0.2, 0.24, 0.3, 0.9],
                rain: 1.0,
                wind: 14.0,
                lightning: 8.0,
                ..clear
            },
            "snow" => Self {
                clouds: 1.0,
                gloom: 0.2,
                sun: 0.2,
                sight: 400.0,
                haze: [0.72, 0.76, 0.82, 0.85],
                snow: 0.7,
                wind: 3.0,
                ..clear
            },
            "fog" => Self {
                clouds: 0.7,
                gloom: 0.15,
                sun: 0.2,
                sight: 90.0,
                haze: [0.66, 0.7, 0.73, 0.9],
                wind: 1.0,
                ..clear
            },
            "dust" => Self {
                clouds: 0.4,
                gloom: 0.3,
                sun: 0.3,
                sight: 160.0,
                haze: [0.62, 0.42, 0.25, 0.95],
                dust: 1.0,
                wind: 16.0,
                ..clear
            },
            _ => return None,
        })
    }

    /// Between this and another.
    pub fn mix(&self, other: &Self, part: f32) -> Self {
        let part = part.clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| a + (b - a) * part;
        let colors = |a: [f32; 4], b: [f32; 4]| std::array::from_fn(|i| mix(a[i], b[i]));
        // What there is none of on one side has the color of the other.
        let falling = |a: f32, ac: [f32; 4], b: f32, bc: [f32; 4]| {
            if a <= 0.0 {
                bc
            } else if b <= 0.0 {
                ac
            } else {
                colors(ac, bc)
            }
        };
        // Sight is mixed by how thick the air is.
        let thick = |sight: f32| if sight > 0.0 { 1.0 / sight } else { 0.0 };
        let air = mix(thick(self.sight), thick(other.sight));
        let text = |a: &String, b: &String| if part < 0.5 { a.clone() } else { b.clone() };
        let sound = text(&self.sound, &other.sound);
        let of = |k: &Self| if k.sound == sound { k.volume } else { 0.0 };
        Self {
            clouds: mix(self.clouds, other.clouds),
            gloom: mix(self.gloom, other.gloom),
            sun: mix(self.sun, other.sun),
            sight: if air > 0.0 { 1.0 / air } else { 0.0 },
            haze: {
                let (a, b) = (self.haze, other.haze);
                let color = falling(a[3], a, b[3], b);
                [color[0], color[1], color[2], mix(a[3], b[3])]
            },
            rain: mix(self.rain, other.rain),
            snow: mix(self.snow, other.snow),
            dust: mix(self.dust, other.dust),
            rain_color: falling(self.rain, self.rain_color, other.rain, other.rain_color),
            snow_color: falling(self.snow, self.snow_color, other.snow, other.snow_color),
            dust_color: falling(self.dust, self.dust_color, other.dust, other.dust_color),
            wind: mix(self.wind, other.wind),
            lightning: mix(self.lightning, other.lightning),
            volume: mix(of(self), of(other)),
            sound,
            thunder: if self.thunder.is_empty() {
                other.thunder.clone()
            } else {
                self.thunder.clone()
            },
        }
    }
}

/// What a [`Weather`] is like right now, between two kinds while it changes.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct WeatherNow {
    pub now: WeatherKind,
    /// How bright lightning is at this moment, from 0 to 1.
    pub flash: f32,
    /// How many times it has struck.
    pub strikes: u32,
}

/// The wind (a resource), which foliage, water and particles follow. The
/// [`Weather`] sets it; without one a game may.
#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wind {
    /// Where it blows to and how fast, along X and Z.
    pub velocity: [f32; 2],
    /// The same in other [levels](crate::Level). In those left out it is
    /// still.
    #[serde(skip)]
    pub others: BTreeMap<InLevel, [f32; 2]>,
}

impl Wind {
    /// The wind in a level.
    pub fn level(&self, level: InLevel) -> [f32; 2] {
        match level {
            InLevel::MAIN => self.velocity,
            level => self.others.get(&level).copied().unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_pass() {
        let mut time = DayTime::new(23.0, 240.0);
        time.pass(20.0);
        assert!((time.hour - 1.0).abs() < 1e-4 && time.day == 1);
        assert!((time.until(0.5) - 23.5).abs() < 1e-4);
        assert!(time.is_between(20.0, 5.0) && !time.is_between(5.0, 20.0));
        time.skip(-2.0);
        assert!((time.hour - 23.0).abs() < 1e-3 && time.day == 0);
        time.skip(f32::NAN);
        assert!((time.hour - 23.0).abs() < 1e-3);
    }

    #[test]
    fn weather_blends_without_a_jump() {
        let kinds = ["clear", "cloudy", "rain", "storm", "snow", "fog", "dust"];
        for a in kinds {
            for b in kinds {
                let a = WeatherKind::built_in(a).unwrap();
                let b = WeatherKind::built_in(b).unwrap();
                let start = a.mix(&b, 0.0);
                assert_eq!((start.sight, start.rain), (a.sight, a.rain));
                let mut before = a.mix(&b, 0.0);
                for i in 1..=100 {
                    let next = a.mix(&b, i as f32 / 100.0);
                    let air = |k: &WeatherKind| if k.sight > 0.0 { 1.0 / k.sight } else { 0.0 };
                    assert!((air(&next) - air(&before)).abs() < 0.001);
                    assert!((next.clouds - before.clouds).abs() < 0.011);
                    before = next;
                }
            }
        }
    }
}
