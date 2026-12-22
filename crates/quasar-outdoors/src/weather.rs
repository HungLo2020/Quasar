//! Weather that changes into other weather.
use crate::sky::smooth;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What the weather is. Changing [`kind`](Self::kind) blends into the new
/// one. The kinds `clear`, `cloudy`, `rain`, `storm`, `snow`, `fog` and
/// `dust` are built in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    /// Where the wind of some weather blows to, along X and Z.
    pub fn wind(&self, now: &WeatherKind) -> [f32; 2] {
        let from = self.wind_from.to_radians();
        [-from.sin() * now.wind, from.cos() * now.wind]
    }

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

/// The kinds of a weather file by name. A kind that has the name of a
/// built-in one only needs to say what is different.
pub fn read_weather(json: &str) -> Result<BTreeMap<String, WeatherKind>, String> {
    let given: BTreeMap<String, serde_json::Map<String, serde_json::Value>> =
        serde_json::from_str(json).map_err(|e| e.to_string())?;
    type Given = (String, serde_json::Map<String, serde_json::Value>);
    let kind = |(name, values): Given| {
        let start = WeatherKind::built_in(&name).unwrap_or_default();
        let mut all = serde_json::to_value(start).map_err(|e| e.to_string())?;
        for (key, value) in values {
            all[key] = value;
        }
        let kind = serde_json::from_value(all).map_err(|e| format!("{name}: {e}"))?;
        Ok((name, kind))
    };
    given.into_iter().map(kind).collect()
}

/// What a [`Weather`] is like right now, between two kinds while it changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeatherNow {
    pub now: WeatherKind,
    /// How bright lightning is at this moment, from 0 to 1.
    pub flash: f32,
    /// How many times it has struck.
    pub strikes: u32,
}

/// How long lightning is seen.
const FLASH: f32 = 0.35;

/// How far a [`Weather`] is on its way to another, and what turns up in it.
#[derive(Clone, Debug)]
pub struct WeatherRun {
    from: WeatherKind,
    to: WeatherKind,
    kind: String,
    /// Seconds since it began to change.
    passed: f32,
    /// How far it has changed.
    part: f32,
    /// Seconds until the next random one.
    left: f32,
    random: u64,
    /// Seconds until each thunder is heard.
    thunder: Vec<f32>,
}

impl WeatherRun {
    /// It begins as it is; only what comes after blends. `kind` is what the
    /// weather's own is like.
    pub fn new(weather: &Weather, kind: WeatherKind) -> Self {
        let mut run = Self {
            from: kind.clone(),
            to: kind,
            kind: weather.kind.clone(),
            passed: f32::INFINITY,
            part: 1.0,
            left: 0.0,
            random: weather.seed ^ 0x5eed,
            thunder: Vec::new(),
        };
        run.left = run.lasts(weather);
        run
    }

    fn lasts(&mut self, weather: &Weather) -> f32 {
        let [least, most] = weather.lasts;
        least + (most - least) * next(&mut self.random)
    }

    /// The kind that a weather with [`Weather::random`] ones becomes now, if
    /// it does: set [`Weather::kind`] to it. Call it before
    /// [`advance`](Self::advance).
    pub fn turn(&mut self, weather: &Weather, seconds: f32) -> Option<String> {
        if weather.random.is_empty() {
            return None;
        }
        self.left -= seconds;
        if self.left > 0.0 {
            return None;
        }
        self.left = self.lasts(weather).max(seconds);
        let which = next(&mut self.random) * weather.random.len() as f32;
        let kind = &weather.random[which as usize % weather.random.len()];
        (*kind != weather.kind).then(|| kind.clone())
    }

    /// Moves `now` on by some seconds. `kind` is what [`Weather::kind`] is
    /// like. Gives how loud each thunder is that is heard now.
    pub fn advance(
        &mut self,
        weather: &Weather,
        kind: WeatherKind,
        now: &mut WeatherNow,
        seconds: f32,
    ) -> Vec<f32> {
        if self.kind != weather.kind {
            self.from = now.now.clone();
            self.kind.clone_from(&weather.kind);
            self.passed = 0.0;
        }
        self.to = kind;
        self.passed += seconds;
        self.part = if weather.change > 0.0 {
            smooth(0.0, 1.0, self.passed / weather.change)
        } else {
            1.0
        };
        now.now = if self.part >= 1.0 {
            self.to.clone()
        } else {
            self.from.mix(&self.to, self.part)
        };
        // Lightning: a bright moment that flickers out.
        now.flash = (now.flash - seconds / FLASH).max(0.0);
        let lightning = now.now.lightning;
        if lightning > 0.0 && next(&mut self.random) < lightning / 60.0 * seconds {
            now.flash = 1.0;
            now.strikes = now.strikes.wrapping_add(1);
            if !now.now.thunder.is_empty() {
                self.thunder.push(0.4 + next(&mut self.random) * 3.0);
            }
        }
        let mut heard = Vec::new();
        self.thunder.retain_mut(|left| {
            *left -= seconds;
            if *left <= 0.0 {
                heard.push(0.5 + 0.5 * next(&mut self.random));
            }
            *left > 0.0
        });
        heard
    }

    /// Every sound of what goes and what comes, as loud as its part.
    pub fn sounds(&self) -> Vec<(&str, f32)> {
        let mut wanted: Vec<(&str, f32)> = Vec::new();
        for (kind, part) in [(&self.from, 1.0 - self.part), (&self.to, self.part)] {
            if !kind.sound.is_empty() && part > 0.0 {
                match wanted.iter_mut().find(|(s, _)| *s == kind.sound) {
                    Some((_, v)) => *v += kind.volume * part,
                    None => wanted.push((&kind.sound, kind.volume * part)),
                }
            }
        }
        wanted
    }
}

fn next(random: &mut u64) -> f32 {
    *random = random.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *random;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_changes_takes_turns_and_thunders() {
        let mut weather = Weather {
            change: 2.0,
            random: vec!["storm".into(), "snow".into()],
            lasts: [5.0, 5.0],
            ..Weather::new("rain")
        };
        let of = |name: &str| {
            let sound = format!("{name}.ogg");
            WeatherKind {
                thunder: "boom.ogg".into(),
                sound,
                ..WeatherKind::built_in(name).unwrap()
            }
        };
        let mut now = WeatherNow::default();
        let mut run = WeatherRun::new(&weather, of("rain"));
        let (mut seen, mut thunders) = (Vec::new(), 0);
        for _ in 0..4000 {
            if let Some(kind) = run.turn(&weather, 0.05) {
                seen.push(kind.clone());
                weather.kind = kind;
            }
            let before = now.now.clouds;
            let kind = of(&weather.kind);
            thunders += run.advance(&weather, kind, &mut now, 0.05).len();
            assert!(before == 0.0 || (now.now.clouds - before).abs() < 0.05);
            let loud: f32 = run.sounds().iter().map(|(_, v)| v).sum();
            assert!((loud - 1.0).abs() < 1e-4);
        }
        assert!(seen.len() > 5 && now.strikes > 3, "{seen:?} {now:?}");
        assert!(thunders as u32 <= now.strikes && thunders + 4 > now.strikes as usize);
        assert!(read_weather(r#"{"x": {"rian": 1}}"#).is_err());
        assert_eq!(read_weather(r#"{"rain": {}}"#).unwrap()["rain"].rain, 0.55);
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
