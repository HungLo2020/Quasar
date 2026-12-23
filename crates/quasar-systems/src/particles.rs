//! Particle effects in a running game: [`ParticlePlugin`] reads effect
//! files and moves the particles of every [`Particles`]. The standard
//! renderer adds it and draws them.
//!
//! Particles are only for show. They move once a frame, before it is drawn,
//! so a server that draws nothing spends no time on them; only
//! [`Particles::despawn`] works there too.
pub use quasar_components::particles::{ParticleEffect, Particles};
pub use quasar_particles::{Cloud, Clouds, MOST, MOST_MANY, Particle, read_effects, size_of};

use crate::files::text;
use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::{AssetRoot, DrawnTransforms, GlobalTransform, MotionSystems, OriginAppExt};
use quasar_ecs::prelude::*;
use quasar_runtime::{App, Clock, Extract, FrameTime, Plugin, PostTick};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The most time made up for when nothing was drawn for a while.
const LONGEST: f32 = 5.0;

/// The particles of the [`Particles`] on the same entity, a [`Cloud`] for
/// each effect in its file.
#[derive(Component, Clone, Debug, Default)]
pub struct ParticleState(pub Clouds);

type Effects = Arc<[Arc<ParticleEffect>]>;

/// The effect files that were read (a resource).
#[derive(Resource, Default)]
pub struct ParticleFiles {
    files: AssetCache<Effects>,
}

impl ParticleFiles {
    fn get(&mut self, files: &AssetFiles, name: &str) -> Option<Effects> {
        let read = |_: &AssetFiles, json: &str| {
            Ok(read_effects(json)?.into_iter().map(Arc::new).collect())
        };
        text(&mut self.files, files, name, "particles", read).cloned()
    }

    /// Why files could not be used, by file.
    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.files.problems()
    }
}

/// Moves particles. The standard render plugin adds it.
pub struct ParticlePlugin;

/// The system that moves particles, in `Extract`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParticleSystems;

impl Plugin for ParticlePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AssetRoot>()
            .init_resource::<ParticleFiles>()
            .init_resource::<Shown>()
            .follow_origin(|state: &mut ParticleState, by| state.0.shift(by))
            .add_systems(PostTick, end_effects)
            .add_systems(
                Extract,
                move_particles.in_set(ParticleSystems).after(MotionSystems),
            );
    }
}

/// Up to when particles were moved.
#[derive(Resource, Default)]
struct Shown {
    elapsed: Duration,
    /// When a scene that is shown but not played was last drawn.
    at: Option<Instant>,
    seed: u64,
}

/// How long an entity with [`Particles::despawn`] has let out particles, and
/// for how long it was stopped since.
#[derive(Component, Default)]
struct Lasted {
    played: f32,
    stopped: Option<f32>,
}

impl Lasted {
    fn pass(&mut self, playing: bool, dt: f32) {
        match (playing, &mut self.stopped) {
            (true, None) => self.played += dt,
            // It starts over.
            (true, Some(_)) => (self.played, self.stopped) = (dt, None),
            // It has yet to begin.
            (false, None) if self.played == 0.0 => {}
            (false, stopped) => *stopped.get_or_insert(0.0) += dt,
        }
    }

    /// Whether the last particle is gone.
    fn is_over(&self, effect: &ParticleEffect) -> bool {
        let stopped = self.stopped.is_some_and(|s| s > effect.longest_life());
        let all = self.played + self.stopped.unwrap_or(0.0);
        stopped || effect.length().is_some_and(|l| all > l)
    }
}

/// Despawns what was only there for its particles.
fn end_effects(
    clock: Res<Clock>,
    root: Res<AssetRoot>,
    mut files: ResMut<ParticleFiles>,
    mut entities: Query<(Entity, &Particles, Option<&mut Lasted>)>,
    mut commands: Commands,
) {
    let dt = clock.step_duration().as_secs_f32();
    for (entity, particles, lasted) in &mut entities {
        if !particles.despawn {
            continue;
        }
        let Some(mut lasted) = lasted else {
            let mut lasted = Lasted::default();
            lasted.pass(particles.playing, dt);
            commands.entity(entity).insert(lasted);
            continue;
        };
        lasted.pass(particles.playing, dt);
        if lasted.played == 0.0 {
            continue;
        }
        let done = if particles.file.is_empty() {
            lasted.is_over(&particles.effect)
        } else {
            let effects = files.get(&root.0, &particles.file);
            effects.is_none_or(|all| all.iter().all(|e| lasted.is_over(e)))
        };
        if done {
            commands.entity(entity).despawn();
        }
    }
}

/// Moves every particle on to the frame about to be drawn.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn move_particles(
    root: Res<AssetRoot>,
    clock: Res<Clock>,
    time: Res<FrameTime>,
    drawn: Option<Res<DrawnTransforms>>,
    mut shown: ResMut<Shown>,
    mut files: ResMut<ParticleFiles>,
    mut entities: Query<(
        Entity,
        Ref<Particles>,
        &GlobalTransform,
        Option<&mut ParticleState>,
    )>,
    orphans: Query<Entity, (With<ParticleState>, Without<Particles>)>,
    mut commands: Commands,
) {
    for entity in &orphans {
        commands.entity(entity).remove::<ParticleState>();
    }
    // A scene in the editor is shown but never played. There, effects run
    // by themselves, over and over.
    let preview = time.frame == 0;
    let passed = if preview {
        let now = Instant::now();
        shown
            .at
            .replace(now)
            .map_or(0.0, |at| (now - at).as_secs_f32())
    } else {
        time.elapsed.saturating_sub(shown.elapsed).as_secs_f32()
    };
    shown.elapsed = time.elapsed;
    let dt = if clock.is_frozen() && !preview {
        0.0
    } else {
        passed.min(LONGEST)
    };
    for (entity, particles, place, state) in &mut entities {
        let now = drawn.as_ref().map_or(*place, |d| d.get(entity, place)).0;
        let effects: Effects = if particles.file.is_empty() {
            match &state {
                Some(state) if !particles.is_changed() => {
                    state.0.clouds().iter().map(|c| c.effect.clone()).collect()
                }
                _ => [Arc::new(particles.effect.clone())].into(),
            }
        } else {
            files.get(&root.0, &particles.file).unwrap_or_default()
        };
        let mut new = None;
        let mut old = state;
        let clouds = match &mut old {
            Some(state) => &mut state.0,
            None => &mut new.insert(ParticleState::default()).0,
        };
        let fresh = clouds.clouds().is_empty();
        clouds.play(effects.iter().cloned(), particles.playing, || {
            shown.seed += 1;
            shown.seed
        });
        let ahead = if preview && fresh {
            // As it looks once it is going.
            let end = effects.iter().filter_map(|e| Some(e.length()? * 0.3));
            end.fold(0.0f32, f32::max)
                .max(if effects.iter().any(|e| e.length().is_none()) {
                    2.0
                } else {
                    0.0
                })
        } else {
            0.0
        };
        clouds.advance(dt + ahead, &now);
        if preview && clouds.over() {
            clouds.clear();
        }
        if let Some(new) = new {
            commands.entity(entity).insert(new);
        }
    }
}
