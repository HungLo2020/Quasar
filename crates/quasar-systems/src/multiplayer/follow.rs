//! Smooth movement out of news that come now and then, late, or not at all.
use super::wire::Moved;
use super::{host::is_in_the_open, level_of};
use quasar_components::{Motion, Origins, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{DVec3, Quat, Vec3};
use std::collections::VecDeque;

/// Which tick of the host the others are shown at: a little in its past, so
/// that there is news from before and after.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clock {
    /// Our own ticks.
    local: f64,
    newest: Option<u32>,
    /// How far the host's ticks are ahead of ours, as they arrive.
    ahead: f64,
    jitter: f64,
    /// Ticks from one piece of news to the next.
    period: f64,
    shown: Option<f64>,
}

impl Clock {
    pub fn hear(&mut self, tick: u32) {
        let ahead = f64::from(tick) - self.local;
        let Some(newest) = self.newest else {
            self.newest = Some(tick);
            self.ahead = ahead;
            self.period = 3.0;
            self.jitter = 1.0;
            return;
        };
        if tick <= newest {
            return;
        }
        let since = f64::from(tick - newest).min(30.0);
        self.newest = Some(tick);
        // Lost ones don't make it slower for long.
        self.period += (since - self.period) * 0.05;
        let off = ahead - self.ahead;
        self.ahead += off * 0.1;
        self.jitter += (off.abs() - self.jitter) * 0.1;
    }

    /// One tick on.
    pub fn tick(&mut self) -> Option<f64> {
        self.local += 1.0;
        self.newest?;
        let late = 1.5 * self.period + 2.0 * self.jitter + 1.0;
        let wanted = self.local + self.ahead - late;
        let shown = match self.shown.map(|s| s + 1.0) {
            // Nobody sees a clock that is a little fast or slow.
            Some(next) if (wanted - next).abs() < 30.0 => {
                next + ((wanted - next) * 0.05).clamp(-0.5, 0.5)
            }
            _ => wanted,
        };
        self.shown = Some(shown);
        self.shown
    }
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    tick: f64,
    place: DVec3,
    rotation: Quat,
    scale: Vec3,
    jumps: u8,
}

/// Where a copy is going (on every one that the host said something about).
#[derive(Component, Debug, Default)]
pub struct Following {
    seen: VecDeque<Seen>,
    jumps: Option<u8>,
}

/// Where a copy is at some moment.
#[derive(Clone, Copy, Debug)]
pub struct At {
    pub place: DVec3,
    pub rotation: Quat,
    pub scale: Vec3,
    /// It wasn't on its way there, but is there at once.
    pub jumped: bool,
}

/// After so many ticks without news something was standing still.
const STILL: f64 = 12.0;
/// What it is then taken to have moved in.
const START: f64 = 3.0;

impl Following {
    /// What came before is about another place.
    pub fn start_over(&mut self) {
        self.seen.clear();
        self.jumps = None;
    }

    pub fn hear(&mut self, tick: u32, place: DVec3, moved: &Moved) {
        let new = Seen {
            tick: f64::from(tick),
            place,
            rotation: moved.at.rotation,
            scale: moved.at.scale,
            jumps: moved.jumps,
        };
        let after = self.seen.iter().rposition(|s| s.tick <= new.tick);
        if let Some(i) = after
            && self.seen[i].tick == new.tick
        {
            return;
        }
        let i = after.map_or(0, |i| i + 1);
        if let Some(before) = after.map(|i| self.seen[i])
            && i == self.seen.len()
            && new.tick - before.tick > STILL
        {
            self.seen.push_back(Seen {
                tick: new.tick - START,
                ..before
            });
            self.seen.push_back(new);
        } else {
            self.seen.insert(i, new);
        }
        if self.seen.len() > 64 {
            self.seen.pop_front();
        }
    }

    /// Where it is at the host's tick `now`. `None` before the first news.
    pub fn at(&mut self, now: f64) -> Option<At> {
        while self.seen.len() > 1 && self.seen[1].tick <= now {
            self.seen.pop_front();
        }
        let from = *self.seen.front()?;
        let jumped = self.jumps.is_some_and(|j| j != from.jumps);
        self.jumps = Some(from.jumps);
        let mut at = At {
            place: from.place,
            rotation: from.rotation,
            scale: from.scale,
            jumped,
        };
        if let Some(to) = self.seen.get(1).filter(|to| to.jumps == from.jumps) {
            let part = ((now - from.tick) / (to.tick - from.tick)).clamp(0.0, 1.0);
            at.place = from.place.lerp(to.place, part);
            at.rotation = from.rotation.slerp(to.rotation, part as f32);
            at.scale = from.scale.lerp(to.scale, part as f32);
        }
        Some(at)
    }
}

/// Our own player, who doesn't wait for the host.
#[derive(Component, Debug, Default)]
pub struct Predicted {
    /// Where it was after each of our ticks that the host has yet to see.
    been: VecDeque<(u32, DVec3)>,
    jumps: Option<u8>,
}

impl Predicted {
    pub fn start_over(&mut self) {
        self.been.clear();
        self.jumps = None;
    }
}

/// Further off than this many units, it goes there at once.
const FAR: f64 = 4.0;
/// How much of a mistake is made good with every piece of news.
const SHARE: f64 = 0.2;

fn place_of(world: &World, entity: Entity) -> Option<DVec3> {
    let at = world.get::<Transform>(entity)?.translation;
    Some(match world.get_resource::<Origins>() {
        Some(origins) if is_in_the_open(world, entity) => {
            origins.to_world(level_of(world, entity), at)
        }
        _ => at.as_dvec3(),
    })
}

/// Notes where our player got in `tick`.
pub fn note(world: &mut World, entity: Entity, tick: u32) {
    let place = place_of(world, entity);
    if let (Some(place), Some(mut own)) = (place, world.get_mut::<Predicted>(entity)) {
        own.been.push_back((tick, place));
        if own.been.len() > 256 {
            own.been.pop_front();
        }
    }
}

/// The host has our player at `place`, after our input of the tick `used`.
pub fn correct(world: &mut World, entity: Entity, used: u32, place: DVec3, moved: &Moved) {
    let Some(mut own) = world.get_mut::<Predicted>(entity) else {
        return;
    };
    while own.been.front().is_some_and(|(tick, _)| *tick < used) {
        own.been.pop_front();
    }
    let jumped = own.jumps.is_some_and(|j| j != moved.jumps);
    let was = own.been.front().filter(|(tick, _)| *tick == used);
    let Some(off) = was.map(|(_, was)| place - *was) else {
        return;
    };
    own.jumps = Some(moved.jumps);
    if jumped || off.length() > FAR {
        own.been.clear();
        let origins = world.get_resource::<Origins>();
        let translation = match origins {
            Some(origins) if is_in_the_open(world, entity) => {
                origins.to_local(level_of(world, entity), place)
            }
            _ => place.as_vec3(),
        };
        if let Some(mut at) = world.get_mut::<Transform>(entity) {
            *at = Transform {
                translation,
                ..moved.at
            };
        }
        jump(world, entity);
    } else if off.length_squared() > 1e-8 {
        let step = off * SHARE;
        own.been.iter_mut().for_each(|(_, p)| *p += step);
        if let Some(mut at) = world.get_mut::<Transform>(entity) {
            at.translation += step.as_vec3();
        }
    }
}

pub fn jump(world: &mut World, entity: Entity) {
    if let Some(mut motion) = world.get_mut::<Motion>(entity) {
        motion.jump();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_ecs::prelude::NetworkId;

    fn moved(jumps: u8) -> Moved {
        Moved {
            id: NetworkId(1),
            at: Transform::IDENTITY,
            jumps,
        }
    }

    #[test]
    fn the_way_between_news_is_smooth_even_if_some_are_late_or_lost() {
        let mut clock = Clock::default();
        let mut following = Following::default();
        let mut shown = Vec::new();
        // The host moves it by 1 a tick and says so every third one. News
        // take 5 to 9 ticks, and every fifth is lost.
        let mut line: Vec<(u32, u32)> = Vec::new();
        for now in 0..600u32 {
            let host = now + 1000;
            if host.is_multiple_of(3) && !host.is_multiple_of(15) {
                line.push((now + 5 + host * 7 % 5, host));
            }
            for (_, tick) in line.extract_if(.., |(at, _)| *at <= now) {
                clock.hear(tick);
                following.hear(tick, DVec3::X * f64::from(tick), &moved(0));
            }
            if let Some(at) = clock.tick().and_then(|t| following.at(t)) {
                shown.push((f64::from(host) - at.place.x, at.place.x));
            }
        }
        for pair in shown[60..].windows(2) {
            let step = pair[1].1 - pair[0].1;
            assert!((0.7..1.3).contains(&step), "{step}");
            assert!((8.0..22.0).contains(&pair[0].0), "{} late", pair[0].0);
        }
    }

    #[test]
    fn standing_still_and_jumping_are_no_slides() {
        let mut it = Following::default();
        it.hear(100, DVec3::ZERO, &moved(0));
        it.hear(400, DVec3::X, &moved(0));
        assert_eq!(it.at(390.0).unwrap().place, DVec3::ZERO);
        assert!((it.at(398.5).unwrap().place.x - 0.5).abs() < 1e-6);
        it.hear(403, DVec3::X * 90.0, &moved(1));
        let before = it.at(402.9).unwrap();
        assert_eq!((before.place.x, before.jumped), (1.0, false));
        let after = it.at(403.0).unwrap();
        assert_eq!((after.place.x, after.jumped), (90.0, true));
        assert!(!it.at(404.0).unwrap().jumped);
        // Too late to be of use, or told twice.
        it.hear(300, DVec3::Y, &moved(0));
        it.hear(403, DVec3::Y, &moved(1));
        assert_eq!(it.at(405.0).unwrap().place.x, 90.0);
    }
}
