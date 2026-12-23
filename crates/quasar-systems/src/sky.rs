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
use crate::files::text;
use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::sound::Sound;
use quasar_components::{AssetRoot, InLevel, LevelCommands, Transform, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_runtime::{App, Clock, Extract, FrameTime, Plugin, PreTick};
use std::collections::BTreeMap;
use std::time::Duration;

pub use quasar_components::{
    DayTime, Sky, SkyBody, SkyColors, Weather, WeatherKind, WeatherNow, Wind,
};
pub use quasar_outdoors::{BodyNow, MAX_BODIES, SkyLight, WeatherRun, read_weather};

/// The weather files that were read (a resource).
#[derive(Resource, Default)]
pub struct WeatherFiles {
    files: AssetCache<BTreeMap<String, WeatherKind>>,
}

impl WeatherFiles {
    /// The kind called `name`, of a file or built in; clear weather if there
    /// is no such kind.
    pub fn kind(&mut self, files: &AssetFiles, file: &str, name: &str) -> WeatherKind {
        let own = if file.is_empty() {
            None
        } else {
            let kinds = text(&mut self.files, files, file, "weather", |_, t| {
                read_weather(t)
            });
            kinds.and_then(|k| k.get(name)).cloned()
        };
        own.or_else(|| WeatherKind::built_in(name))
            .unwrap_or_default()
    }
}

/// How a [`Weather`] goes on, and its sounds.
#[derive(Component)]
struct Changing {
    run: WeatherRun,
    sounds: Vec<(String, Entity)>,
}

fn pass_time(clock: Res<Clock>, mut times: Query<&mut DayTime>) {
    let step = clock.step_duration().as_secs_f32();
    for mut time in &mut times {
        if time.day_length > 0.0 {
            time.pass(step);
        }
    }
}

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
        let Some(mut changing) = changing else {
            let kind = files.kind(&root.0, &weather.file, &weather.kind);
            now.now = kind.clone();
            commands.entity(entity).insert(Changing {
                run: WeatherRun::new(&weather, kind),
                sounds: Vec::new(),
            });
            continue;
        };
        let changing = &mut *changing;
        if let Some(kind) = changing.run.turn(&weather, step) {
            weather.kind = kind;
        }
        let kind = files.kind(&root.0, &weather.file, &weather.kind);
        let mut next = now.clone();
        for volume in changing.run.advance(&weather, kind, &mut next, step) {
            let mut sound = Sound::new(next.now.thunder.clone());
            (sound.volume, sound.despawn) = (volume, true);
            commands
                .spawn((sound, Transform::default()))
                .in_level_of(entity);
        }
        now.set_if_neq(next);
        let wanted = changing.run.sounds();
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
        winds
            .entry(*level)
            .or_insert_with(|| weather.wind(&now.now));
    }
    let main = winds.remove(&InLevel::MAIN).unwrap_or(wind.velocity);
    // A game may have set some of the others.
    let same = winds.iter().all(|(l, v)| wind.others.get(l) == Some(v));
    if wind.velocity != main || !same {
        wind.velocity = main;
        wind.others.extend(winds);
    }
}

/// Forgets a weather that is gone, though its entity stays.
fn end_weather(gone: On<Remove<Weather>>, mut commands: Commands) {
    commands.entity(gone.entity).try_remove::<Changing>();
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

/// The sky in one moment (a resource): everything needed to draw it.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct SkyNow(pub quasar_outdoors::SkyNow);

impl std::ops::Deref for SkyNow {
    type Target = quasar_outdoors::SkyNow;
    fn deref(&self) -> &Self::Target {
        &self.0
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
        velocity = weather.wind(&kind);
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
            quasar_outdoors::SkyNow::at(sky, hour, kind.as_ref(), flash)
        }
        None => quasar_outdoors::SkyNow {
            weather: kind,
            ..Default::default()
        },
    };
    now.roofs = roofs;
    now.wind = velocity;
    now.time = moved.time;
    now.drifted = moved.drifted.map(|d| d as f32);
    out.set_if_neq(SkyNow(now));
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

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AssetRoot>()
            .init_resource::<WeatherFiles>()
            .init_resource::<SkyNow>()
            .init_resource::<Moved>()
            .init_resource::<Wind>()
            .add_systems(PreTick, (pass_time, change_weather).chain())
            .add_systems(Extract, look_up.in_set(SkySystems));
        app.world_mut().add_observer(end_weather);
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
    fn weather_changes_takes_turns_and_sounds() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("w.json"),
            r#"{"rain": {"sound": "rain.ogg"}, "acid": {"rain": 0.4, "sound": "acid.ogg",
                "lightning": 600, "thunder": "boom.ogg"}}"#,
        )
        .unwrap();
        let mut app = App::new();
        app.insert_resource(AssetRoot::folder(folder.path()))
            .add_plugins(SkyPlugin);
        let weather = quasar_outdoors::Weather {
            file: "w.json".into(),
            change: 2.0,
            ..quasar_outdoors::Weather::new("rain")
        };
        let entity = app
            .world_mut()
            .spawn((Sky::default(), Weather(weather)))
            .id();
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
        let rain = Weather(quasar_outdoors::Weather {
            file: "w.json".into(),
            ..quasar_outdoors::Weather::new("rain")
        });
        // Whether only the weather goes, or all of it.
        for whole in [false, true] {
            app.world_mut().entity_mut(entity).insert(rain.clone());
            step(&mut app, 0.2);
            assert_eq!(files(&mut app).len(), 1);
            if whole {
                app.world_mut().despawn(entity);
            } else {
                app.world_mut().entity_mut(entity).remove::<Weather>();
            }
            step(&mut app, 0.1);
            assert!(files(&mut app).is_empty());
        }
    }
}
