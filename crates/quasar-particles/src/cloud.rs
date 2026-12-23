//! Letting out particles and moving them.
use crate::{MOST, ParticleEffect};
use quasar_core::Rng;
use quasar_math::{Affine3A, Quat, Vec3, Vec3A};
use std::sync::Arc;

/// The longest step they are moved by at once.
const STEP: f32 = 1.0 / 30.0;
/// The shortest round of an effect that repeats, in seconds.
const SHORTEST: f64 = 1e-3;

/// One particle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    pub at: Vec3,
    pub velocity: Vec3,
    /// Seconds since it appeared, and how many it lives.
    pub age: f32,
    pub life: f32,
    /// In radians, and how many more each second.
    pub angle: f32,
    pub spin: f32,
    /// Times the effect's size.
    pub scale: f32,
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

    /// One that `effect` lets out at `place`. It is measured in the space of
    /// `place` for an effect that [follows](ParticleEffect::follow).
    pub fn new(effect: &ParticleEffect, place: &Affine3A, rng: &mut Rng) -> Self {
        let mut between = |[a, b]: [f32; 2]| a + (b - a) * rng.next_f32();
        let mut at = Vec3::from_array(effect.area.map(|size| between([-size / 2.0, size / 2.0])));
        let ahead = Vec3::from_array(effect.direction).normalize_or(Vec3::Y);
        let spread = effect.spread.clamp(0.0, 180.0).to_radians();
        let mut velocity = if effect.flat {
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
            velocity = turn_of(place) * velocity;
            scale *= size_of(place);
        }
        let spin = between(effect.spin).to_radians();
        let angle = if effect.spin == [0.0; 2] {
            0.0
        } else {
            between([0.0, std::f32::consts::TAU])
        };
        Self {
            at,
            velocity,
            age: 0.0,
            life: between(effect.life),
            angle,
            spin,
            scale,
        }
    }

    /// Moves on by `dt` seconds. `pull` is the effect's, in the space that
    /// the particle is measured in. `particles.wgsl` of `quasar-render-3d` has
    /// the same rules.
    pub fn step(&mut self, effect: &ParticleEffect, pull: Vec3, dt: f32) {
        self.velocity += pull * dt;
        self.velocity *= (-effect.drag.max(0.0) * dt).exp();
        self.at += self.velocity * dt;
        if effect.sway != 0.0 {
            // Each in its own time, from what it was born with.
            let own = self.life * 97.0 + self.scale * 31.0;
            let t = self.age * 2.5 + own;
            let flat = if effect.flat { 0.0 } else { 1.0 };
            let sway = Vec3::new(t.sin(), 0.0, (t * 0.8 + 1.7).cos() * flat);
            self.at += sway * effect.sway * dt;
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

/// The particles of one effect.
#[derive(Clone, Debug)]
pub struct Cloud {
    pub effect: Arc<ParticleEffect>,
    /// Those in the air. With [`ParticleEffect::many`], only those that
    /// appeared in the last [`Clouds::advance`]: the graphics card has the
    /// rest.
    pub live: Vec<Particle>,
    /// What places and sizes are measured in: the entity's space for an
    /// effect that follows it.
    pub space: Affine3A,
    /// The effect's, in that space.
    pub pull: Vec3,
    /// Where they are let out.
    place: Affine3A,
    playing: bool,
    /// Since the start, or since it last repeated.
    time: f64,
    /// How often it repeated.
    rounds: u32,
    /// Parts of particles that are due.
    owed: f32,
    burst: bool,
    /// Seconds since one last appeared.
    quiet: f32,
    rng: Rng,
}

impl Cloud {
    fn new(effect: Arc<ParticleEffect>, seed: u64) -> Self {
        Self {
            effect,
            live: Vec::new(),
            space: Affine3A::IDENTITY,
            pull: Vec3::ZERO,
            place: Affine3A::IDENTITY,
            playing: true,
            time: 0.0,
            rounds: 0,
            owed: 0.0,
            burst: false,
            quiet: f32::MAX,
            rng: Rng::seed_from_u64(seed),
        }
    }

    /// Moves on by `dt` seconds, while the place goes from `before` to
    /// `now`.
    fn advance(&mut self, dt: f32, before: &Affine3A, now: &Affine3A, playing: bool) {
        let effect = self.effect.clone();
        self.pull = Vec3::from_array(effect.pull);
        self.space = Affine3A::IDENTITY;
        (self.place, self.playing) = (*now, playing);
        if effect.follow {
            // What pulls them does so along the world's axes.
            self.pull = turn_of(now).inverse() * self.pull;
            self.space = *now;
        }
        for particle in &mut self.live {
            particle.step(&effect, self.pull, dt);
        }
        self.quiet += dt;
        if playing {
            self.let_out(&effect, dt, before, now);
        }
        self.live.retain(|p| p.age < p.life);
    }

    fn let_out(&mut self, effect: &ParticleEffect, dt: f32, before: &Affine3A, now: &Affine3A) {
        // When the step began; before 0 for a round that began within it.
        let mut start = self.time;
        self.time += f64::from(dt);
        let duration = f64::from(effect.duration).max(SHORTEST);
        let ends = effect.duration > 0.0;
        let end = f64::from(effect.delay.max(0.0)) + if ends { duration } else { f64::MAX };
        loop {
            self.let_out_round(effect, dt, [start, end], before, now);
            if !effect.repeat || self.time < end {
                break;
            }
            self.time -= duration;
            start -= duration;
            self.rounds = self.rounds.saturating_add(1);
            self.burst = false;
        }
    }

    /// What one round lets out from `start` to now, at most until its end.
    fn let_out_round(
        &mut self,
        effect: &ParticleEffect,
        dt: f32,
        [start, end]: [f64; 2],
        before: &Affine3A,
        now: &Affine3A,
    ) {
        let most = if effect.many { effect.most() } else { MOST };
        let begin = f64::from(effect.delay.max(0.0));
        if self.time <= begin {
            return;
        }
        if !self.burst {
            self.burst = true;
            for _ in 0..effect.burst.min(most as u32) {
                self.appear(effect, most, ((self.time - begin) as f32).min(dt), now);
            }
        }
        let (from, to) = (start.max(begin), self.time.min(end));
        if effect.rate > 0.0 && to > from {
            // Spread over the step, and over the way the place went.
            let rate = effect.rate.min(1e6);
            let due = self.owed + (to - from) as f32 * rate;
            let count = due.floor();
            for i in 0..(count as usize).min(most) {
                let born = from + f64::from((i as f32 + 1.0 - self.owed) / rate);
                let part = ((born - start) as f32 / dt).clamp(0.0, 1.0);
                let place = Affine3A {
                    translation: before.translation.lerp(now.translation, part),
                    ..*now
                };
                let ago = ((self.time - born) as f32).max(0.0);
                self.appear(effect, most, ago, &place);
            }
            self.owed = due - count;
        }
    }

    /// Adds one that appeared `ago` seconds ago.
    fn appear(&mut self, effect: &ParticleEffect, most: usize, ago: f32, place: &Affine3A) {
        if self.live.len() >= most {
            return;
        }
        let mut new = Particle::new(effect, place, &mut self.rng);
        if new.at.is_finite() && new.velocity.is_finite() && new.scale.is_finite() {
            new.step(effect, self.pull, ago);
            self.live.push(new);
            self.quiet = 0.0;
        }
    }

    /// Particles such as are in the air now, made anew: for a renderer that
    /// did not get them as they appeared ([`ParticleEffect::many`]).
    pub fn so_far(&self) -> Vec<Particle> {
        let effect = &self.effect;
        let life = effect.longest_life();
        let whole = effect.delay.max(0.0) + effect.duration.max(0.0) + life;
        // Earlier rounds may have left some in the air.
        let round = f64::from(effect.duration).max(SHORTEST);
        let rounds = (f64::from(life) / round).ceil().min(self.rounds.into());
        let time = if effect.repeat {
            self.time + rounds * round
        } else {
            self.time.min(whole.into())
        };
        let mut new = Self {
            rng: self.rng.clone(),
            ..Self::new(effect.clone(), 0)
        };
        let mut go = |seconds: f32, playing| {
            let steps = (seconds / STEP).ceil().clamp(1.0, 1000.0);
            for _ in 0..steps as u32 {
                new.advance(seconds / steps, &self.place, &self.place, playing);
            }
        };
        go(time as f32, true);
        if !self.playing {
            go(self.quiet.min(whole), false);
        }
        new.live
    }

    /// Whether there is nothing more to come, and nothing in the air.
    pub fn over(&self) -> bool {
        let gone =
            self.live.is_empty() && (!self.effect.many || self.quiet > self.effect.longest_life());
        gone && self.effect.length().is_some_and(|l| self.time >= l.into())
    }
}

/// The particles of one or more effects that belong together, such as the
/// smoke, flames and sparks of a fire.
#[derive(Clone, Debug, Default)]
pub struct Clouds {
    clouds: Vec<Cloud>,
    playing: bool,
    /// Where they were let out in the last frame.
    before: Option<Affine3A>,
    /// How [`advance`](Self::advance) went last.
    passed: (f32, u32),
    age: f64,
    shifted: Vec3,
}

impl Clouds {
    /// What is let out from now on. Playing again after a stop starts the
    /// effects over; the particles in the air go on as they are. With another
    /// number of effects than before, everything is taken away first. `seed`
    /// is called for each effect that starts.
    pub fn play(
        &mut self,
        effects: impl IntoIterator<Item = Arc<ParticleEffect>>,
        playing: bool,
        mut seed: impl FnMut() -> u64,
    ) {
        let restart = playing && !self.playing;
        self.playing = playing;
        let effects: Vec<_> = effects.into_iter().collect();
        if effects.len() != self.clouds.len() {
            let new = effects.into_iter().map(|e| Cloud::new(e, seed()));
            self.clouds = new.collect();
            self.age = 0.0;
            return;
        }
        for (cloud, effect) in self.clouds.iter_mut().zip(effects) {
            cloud.effect = effect.clone();
            if restart {
                let new = Cloud::new(effect, seed());
                let live = std::mem::take(&mut cloud.live);
                let quiet = cloud.quiet;
                *cloud = Cloud { live, quiet, ..new };
            }
        }
    }

    /// Moves on by `dt` seconds, in which the place where they are let out
    /// went to `now`.
    pub fn advance(&mut self, dt: f32, now: &Affine3A) {
        for cloud in self.clouds.iter_mut().filter(|c| c.effect.many) {
            cloud.live.clear();
        }
        let start = self.before.unwrap_or(*now);
        let steps = (dt / STEP).ceil().clamp(1.0, 1000.0);
        let mut from = start;
        for i in 1..=steps as u32 {
            let mut to = *now;
            to.translation = start.translation.lerp(now.translation, i as f32 / steps);
            for cloud in &mut self.clouds {
                cloud.advance(dt / steps, &from, &to, self.playing);
            }
            from = to;
        }
        self.before = Some(*now);
        self.passed = (dt / steps, steps as u32);
        self.age += f64::from(dt / steps) * steps as f64;
    }

    /// The last [`advance`](Self::advance) as steps on the graphics card:
    /// how many seconds each, and how many.
    pub fn steps(&self) -> (f32, u32) {
        self.passed
    }

    /// Seconds that these went on for, from 0 again after
    /// [`clear`](Self::clear).
    pub fn age(&self) -> f64 {
        self.age
    }

    pub fn clouds(&self) -> &[Cloud] {
        &self.clouds
    }

    /// Whether every effect ended and every particle is gone.
    pub fn over(&self) -> bool {
        self.clouds.iter().all(Cloud::over)
    }

    /// Takes everything away and starts over.
    pub fn clear(&mut self) {
        *self = Self {
            shifted: self.shifted,
            ..Self::default()
        };
    }

    /// All numbers got smaller by `by`; nothing moved.
    pub fn shift(&mut self, by: Vec3) {
        self.shifted += by;
        if let Some(before) = &mut self.before {
            before.translation -= Vec3A::from(by);
        }
        for cloud in &mut self.clouds {
            cloud.place.translation -= Vec3A::from(by);
            if cloud.effect.follow {
                cloud.space.translation -= Vec3A::from(by);
            } else {
                cloud.live.iter_mut().for_each(|p| p.at -= by);
            }
        }
    }

    /// By how much numbers have got smaller altogether ([`shift`](Self::shift)).
    pub fn shifted(&self) -> Vec3 {
        self.shifted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(effect: ParticleEffect) -> Clouds {
        let mut clouds = Clouds::default();
        clouds.play([Arc::new(effect)], true, || 1);
        clouds
    }

    #[test]
    fn many_are_let_out_as_others_are_and_handed_on() {
        let few = ParticleEffect {
            rate: 300.0,
            burst: 50,
            duration: 1.0,
            life: [0.5, 1.0],
            sway: 0.4,
            drag: 1.0,
            ..Default::default()
        };
        let many = ParticleEffect {
            many: true,
            ..few.clone()
        };
        let (mut a, mut b) = (play(few.clone()), play(many));
        // What the graphics card would have.
        let mut there: Vec<Particle> = Vec::new();
        for frame in 0..42 {
            let now = Affine3A::from_translation(Vec3::X * frame as f32);
            a.advance(0.05, &now);
            b.advance(0.05, &now);
            let (dt, steps) = b.steps();
            for p in &mut there {
                (0..steps).for_each(|_| p.step(&few, Vec3::ZERO, dt));
            }
            there.extend(&b.clouds()[0].live);
            there.retain(|p| p.age < p.life);
            assert_eq!(a.clouds()[0].live, there, "{frame}");
        }
        assert!(a.over() && b.over());
    }

    #[test]
    fn what_is_in_the_air_can_be_made_anew() {
        let effect = ParticleEffect {
            rate: 200.0,
            life: [0.5; 2],
            many: true,
            ..Default::default()
        };
        let mut clouds = play(effect);
        for _ in 0..40 {
            clouds.advance(0.05, &Affine3A::from_translation(Vec3::X));
        }
        let cloud = &clouds.clouds()[0];
        assert!(cloud.live.len() < 12);
        let all = cloud.so_far();
        assert!((98..=102).contains(&all.len()), "{}", all.len());
        assert!(all.iter().any(|p| p.age > 0.45));
        // After a stop they go one by one, and none is left at last.
        let effect = cloud.effect.clone();
        clouds.play([effect], false, || 1);
        clouds.advance(0.25, &Affine3A::IDENTITY);
        let left = clouds.clouds()[0].so_far().len();
        assert!((45..=55).contains(&left), "{left}");
        clouds.advance(0.5, &Affine3A::IDENTITY);
        assert!(clouds.clouds()[0].so_far().is_empty());
    }

    #[test]
    fn effects_repeat_as_often_at_any_frame_rate() {
        let effect = ParticleEffect {
            burst: 1,
            rate: 0.0,
            duration: 0.05,
            repeat: true,
            life: [100.0; 2],
            ..Default::default()
        };
        for fps in [7.0, 30.0, 100.0] {
            let mut clouds = play(effect.clone());
            for _ in 0..(10.0 * fps) as u32 {
                clouds.advance(1.0 / fps, &Affine3A::IDENTITY);
            }
            let count = clouds.clouds()[0].live.len();
            assert!((199..=201).contains(&count), "{fps}: {count}");
        }
    }

    #[test]
    fn rounds_before_the_last_are_made_anew_too() {
        let effect = ParticleEffect {
            rate: 100.0,
            duration: 1.0,
            repeat: true,
            life: [3.0; 2],
            many: true,
            ..Default::default()
        };
        let mut clouds = play(effect);
        for _ in 0..101 {
            clouds.advance(0.1, &Affine3A::IDENTITY);
        }
        let there = clouds.clouds()[0].so_far().len();
        assert!((290..=310).contains(&there), "{there}");
    }

    #[test]
    fn how_many_there_are_at_most() {
        let effect = ParticleEffect {
            rate: 100_000.0,
            life: [1.0, 2.0],
            burst: 10,
            ..Default::default()
        };
        assert_eq!(effect.most(), MOST);
        let many = ParticleEffect {
            many: true,
            ..effect
        };
        assert_eq!(many.most(), 200_010);
    }
}
