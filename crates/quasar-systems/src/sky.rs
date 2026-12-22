//! Days, nights and weather: [`SkyPlugin`] moves the [`DayTime`] on, blends
//! one [`Weather`] into the next, and works out what the [`Sky`] looks like
//! ([`SkyNow`]) for the standard renderer.
//!
//! ```
//! use quasar_components::{DayTime, Sky, Weather};
//! use quasar_runtime::prelude::*;
//! use quasar_systems::sky::SkyPlugin;
//!
//! let mut app = App::new();
//! app.add_plugins(SkyPlugin);
//! // A day of twenty minutes that begins in the morning, in the rain.
//! app.world_mut()
//!     .spawn((Sky::default(), DayTime::new(7.0, 1200.0), Weather::new("rain")));
//! ```
use crate::files::Files;
use quasar_components::sound::Sound;
use quasar_components::{AssetRoot, InLevel, LevelCommands, Transform, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_runtime::{App, Clock, Extract, FrameTime, Plugin, PreTick};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

pub use quasar_components::{
    DayTime, Sky, SkyBody, SkyColors, Weather, WeatherKind, WeatherNow, Wind,
};

/// Most bodies of a [`Sky`] that are drawn.
pub const MAX_BODIES: usize = 6;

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

/// The weather files that were read (a resource).
#[derive(Resource, Default)]
pub struct WeatherFiles {
    files: Files<BTreeMap<String, WeatherKind>>,
}

impl WeatherFiles {
    /// The kind called `name`, of a file or built in; clear weather if there
    /// is no such kind.
    pub fn kind(&mut self, root: &Path, file: &str, name: &str) -> WeatherKind {
        let own = if file.is_empty() {
            None
        } else {
            let kinds = self.files.get(root, file, "weather", read_weather);
            kinds.and_then(|k| k.get(name)).cloned()
        };
        own.or_else(|| WeatherKind::built_in(name))
            .unwrap_or_default()
    }
}

/// How far a [`Weather`] is on its way to another.
#[derive(Component)]
struct Changing {
    from: WeatherKind,
    kind: String,
    /// Seconds since it began to change.
    passed: f32,
    /// Seconds until the next random one.
    left: f32,
    random: u64,
    sounds: Vec<(String, Entity)>,
    thunder: Vec<f32>,
}

fn next(random: &mut u64) -> f32 {
    *random = random.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *random;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

fn smooth(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn brightness(c: [f32; 3]) -> f32 {
    c[0] * 0.3 + c[1] * 0.6 + c[2] * 0.1
}

/// Where the weather's wind blows to.
fn wind_of(weather: &Weather, now: &WeatherKind) -> [f32; 2] {
    let from = weather.wind_from.to_radians();
    [-from.sin() * now.wind, from.cos() * now.wind]
}

fn pass_time(clock: Res<Clock>, mut times: Query<&mut DayTime>) {
    let step = clock.step_duration().as_secs_f32();
    for mut time in &mut times {
        if time.day_length > 0.0 {
            time.pass(step);
        }
    }
}

/// How long lightning is seen.
const FLASH: f32 = 0.35;

fn change_weather(
    clock: Res<Clock>,
    root: Res<AssetRoot>,
    mut files: ResMut<WeatherFiles>,
    mut wind: ResMut<Wind>,
    mut all: Query<(
        Entity,
        &InLevel,
        &mut Weather,
        &mut WeatherNow,
        Option<&mut Changing>,
    )>,
    mut sounds: Query<&mut Sound>,
    mut commands: Commands,
) {
    let step = clock.step_duration().as_secs_f32();
    let mut winds = BTreeMap::new();
    for (entity, level, mut weather, mut now, changing) in &mut all {
        let to = files.kind(&root.0, &weather.file, &weather.kind);
        let Some(mut changing) = changing else {
            // It begins as it is; only what comes after blends.
            now.now = to.clone();
            let mut random = weather.seed ^ 0x5eed;
            let part = next(&mut random);
            commands.entity(entity).insert(Changing {
                from: to,
                kind: weather.kind.clone(),
                passed: f32::INFINITY,
                left: weather.lasts[0] + (weather.lasts[1] - weather.lasts[0]) * part,
                random,
                sounds: Vec::new(),
                thunder: Vec::new(),
            });
            continue;
        };
        let changing = &mut *changing;
        if !weather.random.is_empty() {
            changing.left -= step;
            if changing.left <= 0.0 {
                let part = next(&mut changing.random);
                changing.left =
                    (weather.lasts[0] + (weather.lasts[1] - weather.lasts[0]) * part).max(step);
                let which = next(&mut changing.random) * weather.random.len() as f32;
                let kind = weather.random[which as usize % weather.random.len()].clone();
                if kind != weather.kind {
                    weather.kind = kind;
                    continue;
                }
            }
        }
        if changing.kind != weather.kind {
            changing.from = now.now.clone();
            changing.kind = weather.kind.clone();
            changing.passed = 0.0;
        }
        changing.passed += step;
        let part = if weather.change > 0.0 {
            smooth(0.0, 1.0, changing.passed / weather.change)
        } else {
            1.0
        };
        let mixed = if part >= 1.0 {
            to.clone()
        } else {
            changing.from.mix(&to, part)
        };
        // Lightning: a bright moment that flickers out.
        let mut flash = (now.flash - step / FLASH).max(0.0);
        if mixed.lightning > 0.0 && next(&mut changing.random) < mixed.lightning / 60.0 * step {
            flash = 1.0;
            now.strikes = now.strikes.wrapping_add(1);
            if !mixed.thunder.is_empty() {
                changing
                    .thunder
                    .push(0.4 + next(&mut changing.random) * 3.0);
            }
        }
        changing.thunder.retain_mut(|left| {
            *left -= step;
            if *left <= 0.0 {
                let volume = 0.5 + 0.5 * next(&mut changing.random);
                let mut sound = Sound::new(mixed.thunder.clone());
                (sound.volume, sound.despawn) = (volume, true);
                commands
                    .spawn((sound, Transform::default()))
                    .in_level_of(entity);
            }
            *left > 0.0
        });
        // Every sound of what goes and what comes, as loud as its part.
        let mut wanted: Vec<(&str, f32)> = Vec::new();
        let start = if part < 1.0 { 1.0 - part } else { 0.0 };
        for (kind, part) in [(&changing.from, start), (&to, part)] {
            if !kind.sound.is_empty() && part > 0.0 {
                match wanted.iter_mut().find(|(s, _)| *s == kind.sound) {
                    Some((_, v)) => *v += kind.volume * part,
                    None => wanted.push((&kind.sound, kind.volume * part)),
                }
            }
        }
        changing.sounds.retain(|(file, entity)| {
            let stays = wanted.iter().any(|(s, _)| s == file);
            if !stays && let Ok(mut old) = commands.get_entity(*entity) {
                old.despawn();
            }
            stays
        });
        for (file, volume) in wanted {
            match changing.sounds.iter().find(|(f, _)| f == file) {
                Some((_, entity)) => {
                    if let Ok(mut sound) = sounds.get_mut(*entity)
                        && sound.volume != volume
                    {
                        sound.volume = volume;
                    }
                }
                None => {
                    let mut sound = Sound::new(file);
                    (sound.volume, sound.looping) = (volume, true);
                    let mut sound = commands.spawn((sound, Transform::default()));
                    let sound = sound.in_level_of(entity).id();
                    changing.sounds.push((file.to_owned(), sound));
                }
            }
        }
        if now.now != mixed || now.flash != flash {
            (now.now, now.flash) = (mixed, flash);
        }
        winds
            .entry(*level)
            .or_insert_with(|| wind_of(&weather, &now.now));
    }
    let main = winds.remove(&InLevel::MAIN).unwrap_or(wind.velocity);
    // A game may have set some of the others.
    let same = winds.iter().all(|(l, v)| wind.others.get(l) == Some(v));
    if wind.velocity != main || !same {
        wind.velocity = main;
        wind.others.extend(winds);
    }
}

/// Ends the sounds of a weather that is gone.
fn end_sounds(gone: On<Remove<Changing>>, all: Query<&Changing>, mut commands: Commands) {
    if let Ok(changing) = all.get(gone.entity) {
        for (_, sound) in &changing.sounds {
            if let Ok(mut sound) = commands.get_entity(*sound) {
                sound.despawn();
            }
        }
    }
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

/// The sky in one moment (a resource): everything needed to draw it.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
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
    /// The weather, for what falls.
    pub weather: Option<WeatherKind>,
    pub roofs: bool,
    /// Where the wind blows to.
    pub wind: [f32; 2],
    /// Seconds that count for what moves: they stand still with the game.
    pub time: f64,
}

impl SkyNow {
    /// The sky at an hour, in some weather.
    pub fn at(sky: &Sky, hour: f32, weather: Option<&WeatherKind>, flash: f32) -> Self {
        let clear = WeatherKind::default();
        let w = weather.unwrap_or(&clear);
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
        let (top, horizon) = (blend(|c| c.top), blend(|c| c.horizon));
        let ambient = blend(|c| c.ambient);
        let clouds = (sky.clouds + w.clouds).clamp(0.0, 1.0);
        let gloom = w.gloom.clamp(0.0, 1.0);
        // Under a closed sky everything is greyer and darker.
        let closed = w.clouds.clamp(0.0, 1.0);
        let grey = |c: [f32; 3], less: f32| {
            let light = brightness(c) * (1.0 - gloom * less);
            mix3(c, [light * 0.95, light, light * 1.07], closed * 0.85)
        };
        let (top, horizon) = (grey(top, 0.6), grey(horizon, 0.6));
        let full = brightness(sky.day.horizon).max(1e-3);
        let light_now = brightness(horizon) / full;
        let mut haze = mix3(
            horizon,
            [0, 1, 2].map(|i| w.haze[i] * light_now.min(1.0)),
            w.haze[3].clamp(0.0, 1.0),
        );
        let thick = |d: f32| if d > 0.0 { 1.0 / d } else { 0.0 };
        let air = thick(sky.haze) + thick(w.sight);
        let flash = flash.clamp(0.0, 1.0);
        let bright = flash * flash * 0.8;
        let mut ambient = grey(ambient, 0.3).map(|c| c + bright * 0.6);
        haze = haze.map(|c| c + bright * 0.5);
        for c in &mut ambient {
            *c = c.max(0.0);
        }
        let mut light = None;
        let mut dark = 1.0;
        for (body, at) in sky.bodies.iter().zip(&places) {
            if body.light <= 0.0 {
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
        let bodies = sky.bodies.iter().zip(&places).map(|(body, at)| BodyNow {
            direction: *at,
            color: body.color,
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
            sight: if air > 0.0 { 1.0 / air } else { 0.0 },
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
            weather: weather.cloned(),
            roofs: true,
            wind: [0.0; 2],
            time: 0.0,
        }
    }
}

/// Up to when the clouds moved.
#[derive(Resource, Default)]
struct Moved {
    elapsed: Duration,
    time: f64,
    drifted: [f64; 2],
}

#[allow(clippy::too_many_arguments)]
fn look_up(
    root: Res<AssetRoot>,
    clock: Res<Clock>,
    time: Res<FrameTime>,
    wind: Res<Wind>,
    mut files: ResMut<WeatherFiles>,
    mut moved: ResMut<Moved>,
    mut out: ResMut<SkyNow>,
    skies: Query<(Entity, &InLevel, &Sky, &DayTime)>,
    weathers: Query<(Entity, &InLevel, &Weather, &WeatherNow, Has<Changing>)>,
    viewed: Option<Res<ViewedLevel>>,
) {
    let passed = time.elapsed.saturating_sub(moved.elapsed).as_secs_f64();
    moved.elapsed = time.elapsed;
    let dt = if clock.is_frozen() {
        0.0
    } else {
        passed.min(1.0)
    };
    moved.time += dt;
    let level = viewed.map_or(InLevel::MAIN, |v| v.level());
    let weather = weathers.iter().filter(|(_, l, ..)| **l == level);
    let weather = weather.min_by_key(|(e, ..)| *e);
    let sky = skies.iter().filter(|(_, l, ..)| **l == level);
    let sky = sky.min_by_key(|(e, ..)| *e);
    let mut velocity = wind.level(level);
    let mut roofs = true;
    let mut flash = 0.0;
    let kind = weather.map(|(_, _, weather, now, begun)| {
        roofs = weather.roofs;
        flash = now.flash;
        // In an editor's scene nothing has begun.
        let kind = if begun {
            now.now.clone()
        } else {
            files.kind(&root.0, &weather.file, &weather.kind)
        };
        velocity = wind_of(weather, &kind);
        kind
    });
    for (at, v) in moved.drifted.iter_mut().zip(velocity) {
        *at += f64::from(v) * dt;
    }
    let mut now = match sky {
        Some((_, _, sky, day)) => {
            let mut hour = day.hour;
            if day.day_length > 0.0 && begun(&time) {
                // Between the last two ticks, so that shadows glide.
                let step = clock.step_duration().as_secs_f32() / day.day_length * 24.0;
                hour -= step * (1.0 - clock.interpolation() as f32);
            }
            SkyNow::at(sky, hour, kind.as_ref(), flash)
        }
        None => SkyNow {
            weather: kind,
            ..SkyNow::default()
        },
    };
    now.roofs = roofs;
    now.wind = velocity;
    now.time = moved.time;
    now.drifted = moved.drifted.map(|d| d as f32);
    if *out != now {
        *out = now;
    }
}

fn begun(time: &FrameTime) -> bool {
    time.frame > 0
}

/// The systems that work out [`SkyNow`], in `Extract`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SkySystems;

/// Runs [`Sky`], [`DayTime`] and [`Weather`]. The standard render plugin
/// adds it; a server without one adds it itself.
pub struct SkyPlugin;

impl SkyPlugin {
    /// Adds it, unless the app has it already.
    pub fn ensure(app: &mut App) {
        if !app.world().contains_resource::<SkyNow>() {
            app.add_plugins(Self);
        }
    }
}

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AssetRoot>()
            .init_resource::<WeatherFiles>()
            .init_resource::<SkyNow>()
            .init_resource::<Moved>()
            .init_resource::<Wind>()
            .add_systems(PreTick, (pass_time, change_weather).chain())
            .add_systems(Extract, look_up.in_set(SkySystems));
        app.world_mut().add_observer(end_sounds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(app: &mut App, seconds: f32) {
        for _ in 0..(seconds * 20.0) as u32 {
            app.frame(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_whole_day_has_no_jumps() {
        let sky = Sky::default();
        let of = |hour: f32| {
            let now = SkyNow::at(&sky, hour, None, 0.0);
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
            ]
        };
        let mut before = of(0.0);
        for i in 1..=2400 {
            let next = of(i as f32 / 100.0);
            for (a, b) in before.iter().zip(next) {
                assert!((*a - b).length() < 0.04, "at {}: {a} {b}", i as f32 / 100.0);
            }
            before = next;
        }
        let noon = SkyNow::at(&sky, 12.0, None, 0.0);
        let midnight = SkyNow::at(&sky, 0.0, None, 0.0);
        let light = |s: &SkyNow| s.light.unwrap().intensity;
        assert!(light(&noon) > 1.3 && light(&midnight) < 0.3);
        assert!(noon.stars == 0.0 && midnight.stars > 0.5);
        assert!(noon.light.unwrap().direction.y < -0.8);
    }

    #[test]
    fn weather_changes_takes_turns_and_sounds() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("w.json"),
            r#"{"rain": {"sound": "rain.ogg"}, "acid": {"rain": 0.4, "sound": "acid.ogg",
                "lightning": 600, "thunder": "boom.ogg"}}"#,
        )
        .unwrap();
        let mut app = App::new();
        app.insert_resource(AssetRoot(folder.path().into()))
            .add_plugins(SkyPlugin);
        let weather = Weather {
            file: "w.json".into(),
            change: 2.0,
            ..Weather::new("rain")
        };
        let entity = app.world_mut().spawn((Sky::default(), weather)).id();
        step(&mut app, 0.2);
        let now = |app: &App| app.world().get::<WeatherNow>(entity).unwrap().clone();
        // As the built-in one where the file says nothing.
        assert_eq!(now(&app).now.rain, 0.55);
        let files = |app: &mut App| {
            let mut all = app.world_mut().query::<&Sound>();
            let mut all: Vec<_> = all
                .iter(app.world())
                .filter(|s| s.looping)
                .map(|s| (s.file.clone(), s.volume))
                .collect();
            all.sort_by(|a, b| a.0.cmp(&b.0));
            all
        };
        assert_eq!(files(&mut app), [("rain.ogg".into(), 1.0)]);
        app.world_mut().get_mut::<Weather>(entity).unwrap().kind = "acid".into();
        let mut before = now(&app).now.rain;
        for _ in 0..20 {
            step(&mut app, 0.05);
            let rain = now(&app).now.rain;
            assert!(rain <= before && before - rain < 0.02);
            before = rain;
        }
        let both = files(&mut app);
        assert!(both.len() == 2 && (both[0].1 + both[1].1 - 1.0).abs() < 1e-4);
        step(&mut app, 2.0);
        assert_eq!(files(&mut app), [("acid.ogg".into(), 1.0)]);
        assert!(now(&app).strikes > 5);
        app.world_mut().get_mut::<Weather>(entity).unwrap().random =
            vec!["clear".into(), "snow".into()];
        app.world_mut().get_mut::<Weather>(entity).unwrap().lasts = [1.0, 2.0];
        step(&mut app, 330.0);
        let kind = &app.world().get::<Weather>(entity).unwrap().kind;
        assert!(["clear", "snow"].contains(&kind.as_str()));
        app.world_mut().despawn(entity);
        step(&mut app, 0.1);
        assert!(files(&mut app).is_empty());
        assert!(read_weather(r#"{"x": {"rian": 1}}"#).is_err());
    }
}
