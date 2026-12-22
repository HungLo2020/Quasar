//! The sky, the time of day and the weather.
use crate::level::InLevel;
use quasar_ecs::prelude::*;
pub use quasar_outdoors::{SkyBody, SkyColors, WeatherKind};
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

/// The sky around the whole scene: it colors the background, and lights
/// everything with its sun and moon. The [`DayTime`] on the same entity
/// moves them, and a [`Weather`] brings clouds and rain.
///
/// The first of its bodies that is above the horizon and gives light casts
/// the shadows. A [level](crate::Level) has one sky; of several, the first
/// counts. While there is one, the camera's `clear_color` and `ambient` are not used.
///
/// Its fields are those of [`quasar_outdoors::Sky`].
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(DayTime, InLevel)]
#[serde(transparent)]
pub struct Sky(pub quasar_outdoors::Sky);

crate::is_like!(Sky, quasar_outdoors::Sky);

/// What the weather is. Changing [`kind`](quasar_outdoors::Weather::kind)
/// blends into the new one. The kinds `clear`, `cloudy`, `rain`, `storm`,
/// `snow`, `fog` and `dust` are built in.
///
/// Its fields are those of [`quasar_outdoors::Weather`].
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(WeatherNow, InLevel)]
#[serde(transparent)]
pub struct Weather(pub quasar_outdoors::Weather);

crate::is_like!(Weather, quasar_outdoors::Weather);

impl Weather {
    pub fn new(kind: impl Into<String>) -> Self {
        Self(quasar_outdoors::Weather::new(kind))
    }
}

/// What a [`Weather`] is like right now, between two kinds while it changes.
/// Its fields are those of [`quasar_outdoors::WeatherNow`].
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct WeatherNow(pub quasar_outdoors::WeatherNow);

crate::is_like!(WeatherNow, quasar_outdoors::WeatherNow);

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
}
