//! Particle effects in a running game: [`ParticlePlugin`] reads effect
//! files and moves the particles of every [`Particles`]. The standard
//! renderer adds it and draws them.
//!
//! Particles are only for show. They move once a frame, before it is drawn,
//! so a server that draws nothing spends no time on them; only
//! [`Particles::despawn`] works there too.
pub use quasar_components::particles::{ParticleEffect, Particles};

use quasar_components::{AssetRoot, DrawnTransforms, GlobalTransform, MotionSystems};
use quasar_core::Rng;
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Quat, Vec3};
use quasar_runtime::{App, Clock, Extract, FrameTime, Plugin, PostTick};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// How long a file is trusted before it is looked at again.
const RECHECK: Duration = Duration::from_secs(1);

/// The most particles one effect has at a time.
pub const MOST: usize = 20_000;

/// The longest step they are moved by at once.
const STEP: f32 = 1.0 / 30.0;

/// The most time made up for when nothing was drawn for a while.
const LONGEST: f32 = 5.0;

/// The particles of the [`Particles`] on the same entity, one part for each
/// effect in its file.
#[derive(Component, Clone, Debug, Default)]
pub struct ParticleState {
    parts: Vec<Part>,
    playing: bool,
    /// Where the entity was in the last frame.
    before: Option<Affine3A>,
}

/// The particles of one effect.
#[derive(Clone, Debug)]
pub struct Part {
    pub effect: Arc<ParticleEffect>,
    pub live: Vec<Particle>,
    /// What places and sizes are measured in: the entity's space for an
    /// effect that follows it.
    pub space: Affine3A,
    /// Since the start, or since it last repeated.
    time: f32,
    /// Parts of particles that are due.
    owed: f32,
    burst: bool,
    rng: Rng,
}

/// One particle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    pub at: Vec3,
    pub velocity: Vec3,
    /// Seconds since it appeared, and how many it lives.
    pub age: f32,
    pub life: f32,
    /// In radians.
    pub angle: f32,
    spin: f32,
    /// Times the effect's size.
    pub scale: f32,
}

impl Part {
    fn new(effect: Arc<ParticleEffect>, seed: u64) -> Self {
        Self {
            effect,
            live: Vec::new(),
            space: Affine3A::IDENTITY,
            time: 0.0,
            owed: 0.0,
            burst: false,
            rng: Rng::seed_from_u64(seed),
        }
    }

    /// Moves on by `dt` seconds, while the entity goes from `before` to
    /// `now`.
    fn advance(&mut self, dt: f32, before: &Affine3A, now: &Affine3A, playing: bool) {
        let effect = self.effect.clone();
        let pull = Vec3::from_array(effect.pull);
        // What pulls them does so along the world's axes.
        let pull = if effect.follow {
            turn_of(now).inverse() * pull
        } else {
            pull
        };
        self.space = if effect.follow {
            *now
        } else {
            Affine3A::IDENTITY
        };
        for particle in &mut self.live {
            particle.step(&effect, pull, dt);
        }
        if playing {
            self.let_out(&effect, pull, dt, before, now);
        }
        self.live.retain(|p| p.age < p.life);
    }

    fn let_out(
        &mut self,
        effect: &ParticleEffect,
        pull: Vec3,
        dt: f32,
        before: &Affine3A,
        now: &Affine3A,
    ) {
        let start = self.time;
        self.time += dt;
        let begin = effect.delay.max(0.0);
        if self.time <= begin {
            return;
        }
        if !self.burst {
            self.burst = true;
            for _ in 0..effect.burst.min(MOST as u32) {
                self.appear(effect, pull, (self.time - begin).min(dt), now);
            }
        }
        let end = if effect.duration > 0.0 {
            begin + effect.duration
        } else {
            f32::MAX
        };
        let (from, to) = (start.max(begin), self.time.min(end));
        if effect.rate > 0.0 && to > from {
            // Spread over the step, and over the way the entity went.
            let rate = effect.rate.min(1e6);
            let due = self.owed + (to - from) * rate;
            let count = due.floor();
            for i in 0..(count as usize).min(MOST) {
                let born = from + (i as f32 + 1.0 - self.owed) / rate;
                let part = ((born - start) / dt).clamp(0.0, 1.0);
                let place = Affine3A {
                    translation: before.translation.lerp(now.translation, part),
                    ..*now
                };
                self.appear(effect, pull, (self.time - born).max(0.0), &place);
            }
            self.owed = due - count;
        }
        if self.time >= end && effect.repeat {
            self.time = begin;
            self.burst = false;
        }
    }

    /// Adds one that appeared `ago` seconds ago.
    fn appear(&mut self, effect: &ParticleEffect, pull: Vec3, ago: f32, place: &Affine3A) {
        if self.live.len() >= MOST {
            return;
        }
        let rng = &mut self.rng;
        let mut between = |[a, b]: [f32; 2]| a + (b - a) * rng.next_f32();
        let mut at = Vec3::from_array(effect.area.map(|size| between([-size / 2.0, size / 2.0])));
        let ahead = Vec3::from_array(effect.direction).normalize_or(Vec3::Y);
        let spread = effect.spread.clamp(0.0, 180.0).to_radians();
        let mut way = if effect.flat {
            at.z = 0.0;
            Quat::from_rotation_z(between([-spread, spread])) * ahead
        } else {
            // Evenly over the cap of a sphere.
            let up = between([spread.cos(), 1.0]).clamp(-1.0, 1.0);
            let side = (1.0 - up * up).sqrt();
            let around = between([0.0, std::f32::consts::TAU]);
            Quat::from_rotation_arc(Vec3::Y, ahead)
                * Vec3::new(side * around.cos(), up, side * around.sin())
        } * between(effect.speed);
        let mut scale = 1.0 + between([-1.0, 1.0]) * effect.size_varies.clamp(0.0, 1.0);
        if !effect.follow {
            at = place.transform_point3(at);
            way = turn_of(place) * way;
            scale *= size_of(place);
        }
        let spin = between(effect.spin).to_radians();
        let angle = if effect.spin == [0.0; 2] {
            0.0
        } else {
            between([0.0, std::f32::consts::TAU])
        };
        let mut particle = Particle {
            at,
            velocity: way,
            age: 0.0,
            life: between(effect.life),
            angle,
            spin,
            scale,
        };
        if !(at.is_finite() && way.is_finite() && scale.is_finite()) {
            return;
        }
        particle.step(effect, pull, ago);
        self.live.push(particle);
    }

    /// Whether there is nothing more to come.
    fn over(&self) -> bool {
        self.live.is_empty() && self.effect.length().is_some_and(|l| self.time >= l)
    }
}

impl Particle {
    /// One that hangs in the air.
    pub fn still(at: Vec3, life: f32) -> Self {
        Self {
            at,
            velocity: Vec3::ZERO,
            age: 0.0,
            life,
            angle: 0.0,
            spin: 0.0,
            scale: 1.0,
        }
    }

    fn step(&mut self, effect: &ParticleEffect, pull: Vec3, dt: f32) {
        self.velocity += pull * dt;
        self.velocity *= (-effect.drag.max(0.0) * dt).exp();
        self.at += self.velocity * dt;
        if effect.sway != 0.0 {
            // Each in its own time, from what it was born with.
            let own = self.life * 97.0 + self.scale * 31.0;
            let t = self.age * 2.5 + own;
            let sway = Vec3::new(t.sin(), 0.0, (t * 0.8 + 1.7).cos());
            let flat = if effect.flat { 0.0 } else { 1.0 };
            self.at += sway * Vec3::new(1.0, 1.0, flat) * effect.sway * dt;
        }
        self.angle += self.spin * dt;
        self.age += dt;
    }
}

fn turn_of(place: &Affine3A) -> Quat {
    place.to_scale_rotation_translation().1
}

/// How large something is made by a transform, on average.
pub fn size_of(place: &Affine3A) -> f32 {
    place.matrix3.determinant().abs().cbrt()
}

impl ParticleState {
    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// Whether every effect ended and every particle is gone.
    pub fn over(&self) -> bool {
        self.parts.iter().all(Part::over)
    }

    fn advance(&mut self, dt: f32, now: &Affine3A, playing: bool) {
        let start = self.before.unwrap_or(*now);
        let steps = (dt / STEP).ceil().clamp(1.0, 1000.0);
        let mut from = start;
        for i in 1..=steps as u32 {
            let mut to = *now;
            to.translation = start.translation.lerp(now.translation, i as f32 / steps);
            for part in &mut self.parts {
                part.advance(dt / steps, &from, &to, playing);
            }
            from = to;
        }
        self.before = Some(*now);
    }
}

type Effects = Arc<[Arc<ParticleEffect>]>;

struct File {
    changed: Option<SystemTime>,
    looked: Instant,
    effects: Result<Effects, String>,
}

/// The effect files that were read (a resource).
#[derive(Resource, Default)]
pub struct ParticleFiles {
    files: HashMap<String, File>,
}

/// Reads an effect file: one effect or a list of them.
pub fn read_effects(json: &str) -> Result<Vec<ParticleEffect>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let effects = if value.is_array() {
        serde_json::from_value(value)
    } else {
        serde_json::from_value(value).map(|effect| vec![effect])
    };
    effects.map_err(|e| e.to_string())
}

impl ParticleFiles {
    fn get(&mut self, root: &Path, name: &str) -> Option<Effects> {
        let now = Instant::now();
        let path = root.join(name);
        let old = self.files.get(name);
        if old.is_none_or(|f| now - f.looked >= RECHECK) {
            let changed = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            let same = old.is_some_and(|f| f.changed == changed && changed.is_some());
            if same {
                self.files
                    .entry(name.to_owned())
                    .and_modify(|f| f.looked = now);
            } else {
                let effects = std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|json| read_effects(&json))
                    .map(|effects| effects.into_iter().map(Arc::new).collect());
                if let Err(e) = &effects
                    && old.is_none_or(|f| f.effects.as_ref().err() != Some(e))
                {
                    eprintln!("particles: {name}: {e}");
                }
                let file = File {
                    changed,
                    looked: now,
                    effects,
                };
                self.files.insert(name.to_owned(), file);
            }
        }
        self.files[name].effects.as_ref().ok().cloned()
    }

    /// Why files could not be used, by file.
    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.files
            .iter()
            .filter_map(|(name, f)| Some((name.as_str(), f.effects.as_ref().err()?.as_str())))
    }
}

/// Moves particles. The standard render plugin adds it.
pub struct ParticlePlugin;

impl ParticlePlugin {
    /// Adds it, unless the app has it already.
    pub fn ensure(app: &mut App) {
        if !app.world().contains_resource::<ParticleFiles>() {
            app.add_plugins(Self);
        }
    }
}

/// The system that moves particles, in `Extract`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParticleSystems;

impl Plugin for ParticlePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AssetRoot>()
            .init_resource::<ParticleFiles>()
            .init_resource::<Shown>()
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

/// How long an entity with [`Particles::despawn`] has been there.
#[derive(Component, Default)]
struct Lasted(f32);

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
            commands.entity(entity).insert(Lasted(dt));
            continue;
        };
        lasted.0 += dt;
        let over = |effect: &ParticleEffect| {
            // One that never ends does when it is stopped.
            let most = effect.life[0].max(effect.life[1]);
            let length = effect.length();
            length.map_or(!particles.playing && lasted.0 > most, |l| lasted.0 > l)
        };
        let done = if particles.file.is_empty() {
            over(&particles.effect)
        } else {
            let effects = files.get(&root.0, &particles.file);
            effects.is_none_or(|all| all.iter().all(|e| over(e)))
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
                    state.parts.iter().map(|p| p.effect.clone()).collect()
                }
                _ => [Arc::new(particles.effect.clone())].into(),
            }
        } else {
            files.get(&root.0, &particles.file).unwrap_or_default()
        };
        let mut new = None;
        let mut old = state;
        let state = match &mut old {
            Some(state) => &mut **state,
            None => new.insert(ParticleState::default()),
        };
        let restart = particles.playing && !state.playing;
        state.playing = particles.playing;
        let fresh = state.parts.is_empty();
        let same = state.parts.len() == effects.len();
        for (i, effect) in effects.iter().enumerate() {
            let start = |shown: &mut Shown| {
                shown.seed += 1;
                Part::new(effect.clone(), shown.seed)
            };
            match state.parts.get_mut(i) {
                Some(part) if same => {
                    // The ones in the air go on as they are.
                    part.effect = effect.clone();
                    if restart {
                        let live = std::mem::take(&mut part.live);
                        *part = Part {
                            live,
                            ..start(&mut shown)
                        };
                    }
                }
                Some(part) => *part = start(&mut shown),
                None => state.parts.push(start(&mut shown)),
            }
        }
        state.parts.truncate(effects.len());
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
        state.advance(dt + ahead, &now, particles.playing);
        if preview && state.over() {
            state.parts.clear();
        }
        if let Some(new) = new {
            commands.entity(entity).insert(new);
        }
    }
}
