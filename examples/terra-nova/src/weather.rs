//! Weather that takes turns by itself: one kind after the other, each
//! blending into the next.
//!
//! The kinds are in `assets/weather.json`, with the fields of Quasar's
//! `Atmosphere`. That component is what is seen of them: every tick
//! [`change`] writes there what the air is like by now.
use quasar::outdoors::Atmosphere as Air;
use quasar::prelude::*;
use quasar::systems::sky::SkySystems;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// How many seconds lightning is seen.
const FLASH: f32 = 0.35;

/// The weather of the sky it is on.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Atmosphere, Dice)]
#[serde(default)]
pub struct Weather {
    /// One of the kinds in the file. Set it to change the weather.
    pub kind: String,
    /// How many seconds it takes to become another.
    pub change: f32,
    /// Those that take turns; one that is listed twice comes twice as often.
    pub random: Vec<String>,
    /// How many seconds one of them lasts: at least and at most.
    pub lasts: [f32; 2],
    /// Seconds until the next.
    pub left: f32,
}

impl Default for Weather {
    fn default() -> Self {
        Self {
            kind: "clear".into(),
            change: 20.0,
            random: Vec::new(),
            lasts: [120.0, 300.0],
            left: 60.0,
        }
    }
}

/// One kind of weather.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Kind {
    #[serde(flatten)]
    pub air: Air,
    /// How many times a minute there is lightning.
    pub lightning: f32,
}

/// All kinds by name (a resource).
#[derive(Resource, Clone, Debug, Default, PartialEq, Deserialize)]
pub struct WeatherKinds(pub BTreeMap<String, Kind>);

impl WeatherKinds {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string());
        text.and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// What the air was like when the weather began to change.
#[derive(Component, Default)]
struct Before {
    kind: String,
    air: Air,
    passed: f32,
}

/// Between two kinds of air.
pub fn mix(a: &Air, b: &Air, part: f32) -> Air {
    let mix = |a: f32, b: f32| a + (b - a) * part;
    let colors = |a: [f32; 4], b: [f32; 4]| std::array::from_fn(|i| mix(a[i], b[i]));
    // What there is none of on one side has the color of the other.
    let color = |a: f32, ac, b: f32, bc| match (a > 0.0, b > 0.0) {
        (false, _) => bc,
        (_, false) => ac,
        _ => colors(ac, bc),
    };
    // How far one sees goes by how thick the air is.
    let thick = |sight: f32| if sight > 0.0 { 1.0 / sight } else { 0.0 };
    let air = mix(thick(a.sight), thick(b.sight));
    let [red, green, blue, _] = color(a.haze[3], a.haze, b.haze[3], b.haze);
    Air {
        clouds: mix(a.clouds, b.clouds),
        gloom: mix(a.gloom, b.gloom),
        sun: mix(a.sun, b.sun),
        sight: thick(air),
        haze: [red, green, blue, mix(a.haze[3], b.haze[3])],
        rain: mix(a.rain, b.rain),
        snow: mix(a.snow, b.snow),
        dust: mix(a.dust, b.dust),
        rain_color: color(a.rain, a.rain_color, b.rain, b.rain_color),
        snow_color: color(a.snow, a.snow_color, b.snow, b.snow_color),
        dust_color: color(a.dust, a.dust_color, b.dust, b.dust_color),
        roofs: b.roofs,
        wind: [mix(a.wind[0], b.wind[0]), mix(a.wind[1], b.wind[1])],
        flash: a.flash,
    }
}

/// `PreTick`: picks the next weather when it is time, and moves the air on.
fn change(
    clock: Res<Clock>,
    kinds: Res<WeatherKinds>,
    mut all: Query<(&mut Weather, &mut Dice, &mut Atmosphere, &mut Before)>,
) {
    let step = clock.step_duration().as_secs_f32();
    for (mut weather, mut dice, mut air, mut before) in &mut all {
        if !weather.random.is_empty() {
            weather.left -= step;
            if weather.left <= 0.0 {
                let [least, most] = weather.lasts;
                weather.left = least + (most - least) * dice.next_f32();
                let next = dice.range_usize(0..weather.random.len());
                weather.kind = weather.random[next].clone();
            }
        }
        let Some(kind) = kinds.0.get(&weather.kind) else {
            continue;
        };
        if before.kind != weather.kind {
            *before = Before {
                kind: weather.kind.clone(),
                air: air.0.clone(),
                passed: 0.0,
            };
        }
        before.passed += step;
        let part = (before.passed / weather.change.max(step)).min(1.0);
        let mut now = mix(&before.air, &kind.air, part * part * (3.0 - 2.0 * part));
        now.flash = (air.flash - step / FLASH).max(0.0);
        if kind.lightning > 0.0 && dice.next_f32() < kind.lightning * part / 60.0 * step {
            now.flash = 1.0;
        }
        air.set_if_neq(Atmosphere(now));
    }
}

/// Runs [`Weather`]. The game inserts its [`WeatherKinds`].
pub struct WeatherPlugin;

impl Plugin for WeatherPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreTick, change.before(SkySystems));
        let world = app.world_mut();
        world.register_required_components::<Weather, Before>();
        world
            .resource_mut::<TypeRegistry>()
            .register_component::<Weather>()
            .with_default::<Weather>();
    }
}
