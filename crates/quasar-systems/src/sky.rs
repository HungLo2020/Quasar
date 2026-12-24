//! Days and nights: [`SkyPlugin`] moves the [`DayTime`] on, lets the wind of
//! the [`Atmosphere`] blow, and works out what the [`Sky`] looks like
//! ([`SkyNow`]) for the standard renderer.
//!
//! ```
//! use quasar_components::{Atmosphere, DayTime, Sky};
//! use quasar_runtime::prelude::*;
//! use quasar_systems::sky::SkyPlugin;
//!
//! let mut app = App::new();
//! app.add_plugins(SkyPlugin);
//! // A day of twenty minutes that begins in the morning, in the rain.
//! let mut rain = Atmosphere::default();
//! (rain.clouds, rain.gloom, rain.rain) = (1.0, 0.6, 0.5);
//! app.world_mut()
//!     .spawn((Sky::default(), DayTime::new(7.0, 1200.0), rain));
//! ```
use quasar_components::{InLevel, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_runtime::{App, Clock, Extract, FrameTime, Plugin, PreTick};
use std::time::Duration;

pub use quasar_components::{Atmosphere, DayTime, Sky, SkyBody, SkyColors, Wind};
pub use quasar_outdoors::{BodyNow, MAX_BODIES, SkyLight};

fn pass_time(clock: Res<Clock>, mut times: Query<&mut DayTime>) {
    let step = clock.step_duration().as_secs_f32();
    for mut time in &mut times {
        if time.day_length > 0.0 {
            time.pass(step);
        }
    }
}

/// The wind of each level is that of its first [`Atmosphere`].
fn blow(mut wind: ResMut<Wind>, all: Query<(Entity, &InLevel, &Atmosphere)>) {
    let mut all: Vec<_> = all.iter().collect();
    // The first comes last, and stays.
    all.sort_by_key(|(e, ..)| std::cmp::Reverse(*e));
    let mut now = wind.clone();
    for (_, level, air) in all {
        match *level {
            InLevel::MAIN => now.velocity = air.wind,
            level => _ = now.others.insert(level, air.wind),
        }
    }
    wind.set_if_neq(now);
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
    clock: Res<Clock>,
    time: Res<FrameTime>,
    wind: Res<Wind>,
    mut moved: ResMut<Moved>,
    mut out: ResMut<SkyNow>,
    skies: Query<(Entity, &InLevel, &Sky, &DayTime)>,
    airs: Query<(Entity, &InLevel, &Atmosphere)>,
    viewed: Option<Res<ViewedLevel>>,
) {
    let passed = time.elapsed.saturating_sub(moved.elapsed);
    moved.elapsed = time.elapsed;
    let dt = clock.shown(passed).as_secs_f64().min(1.0);
    moved.time += dt;
    let level = viewed.map_or(InLevel::MAIN, |v| v.level());
    let air = airs.iter().filter(|(_, l, _)| **l == level);
    let air = air.min_by_key(|(e, ..)| *e).map(|(_, _, air)| &air.0);
    let sky = skies.iter().filter(|(_, l, ..)| **l == level);
    let sky = sky.min_by_key(|(e, ..)| *e);
    let velocity = air.map_or_else(|| wind.level(level), |a| a.wind);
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
            quasar_outdoors::SkyNow::at(sky, hour, air)
        }
        None => quasar_outdoors::SkyNow {
            air: air.cloned(),
            roofs: air.is_none_or(|a| a.roofs),
            ..Default::default()
        },
    };
    now.wind = velocity;
    now.time = moved.time;
    now.drifted = moved.drifted.map(|d| d as f32);
    out.set_if_neq(SkyNow(now));
}

fn begun(time: &FrameTime) -> bool {
    time.frame > 0
}

/// The systems that work out [`SkyNow`], in `Extract`, and those that move the
/// time and the wind on, in `PreTick`. A game's own weather changes the
/// [`Atmosphere`] before them.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SkySystems;

/// Runs [`Sky`], [`DayTime`] and [`Atmosphere`]. The standard render plugin
/// adds it; a server without one adds it itself.
pub struct SkyPlugin;

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SkyNow>()
            .init_resource::<Moved>()
            .init_resource::<Wind>()
            .add_systems(PreTick, (pass_time, blow).chain().in_set(SkySystems))
            .add_systems(Extract, look_up.in_set(SkySystems));
    }
}
