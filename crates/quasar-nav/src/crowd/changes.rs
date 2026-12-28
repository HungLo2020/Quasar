//! What changed in the level lately.

use super::Areas;
use quasar_math::Vec2;
use std::collections::VecDeque;

/// How many looks that found something are remembered.
const KEPT: usize = 64;

/// How many times longer than usual an agent that can't get to its goal
/// waits before it looks again, after something changed far away.
const LATER: u64 = 60;

/// What changes of the level mean to an agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum News {
    /// Its way is as good as it was.
    #[default]
    None,
    /// There may be a way now where there was none, but not close by.
    Far,
    /// Its way may be closed, or there may be a better one.
    Near,
}

impl News {
    /// Whether to look for another way, `since` ticks after the last look.
    pub fn is_due(self, since: u64, every: u64) -> bool {
        self == Self::Near || (self == Self::Far && since >= every * LATER)
    }
}

/// The way an agent has.
pub(super) struct Way {
    /// How long it goes on.
    pub length: f32,
    /// How much of it is next to its corners.
    pub room: f32,
    /// From where to where the agent can take links that are shorter than they
    /// look.
    pub cuts: Vec<[Vec2; 2]>,
}

/// The latest changes of the level, which are numbered.
#[derive(Default)]
pub(super) struct Changes {
    /// The number of the latest one.
    pub version: u64,
    latest: VecDeque<Areas>,
}

impl Changes {
    pub fn add(&mut self, areas: Areas) {
        self.version += 1;
        self.latest.push_back(areas);
        if self.latest.len() > KEPT {
            self.latest.pop_front();
        }
    }

    /// Everything may be different, and somewhere else.
    pub fn forget(&mut self) {
        self.version += 1;
        self.latest.clear();
    }

    /// The areas that changed after `version`, or `None` when that is too long
    /// ago to tell.
    fn since(&self, version: u64) -> Option<impl Iterator<Item = &[[f32; 2]; 2]>> {
        let count = usize::try_from(self.version - version).ok()?;
        let first = self.latest.len().checked_sub(count)?;
        Some(self.latest.range(first..).flatten())
    }

    /// What the changes after `version` mean to an agent. `stuck` is whether its
    /// way doesn't get it to its goal.
    pub fn news(&self, version: u64, [at, goal]: [Vec2; 2], way: &Way, stuck: bool) -> News {
        if version == self.version {
            return News::None;
        }
        let Some(mut areas) = self.since(version) else {
            return if stuck { News::Far } else { News::Near };
        };
        // A way through an area is at least as long as straight there and on to
        // the goal. If that is longer than the way it has, the area doesn't
        // matter. All that its own way touches is nearer.
        let mut most = way.length;
        if stuck {
            most = most.max(at.distance(goal) * 2.0 + way.room * 25.0);
        }
        let most = most + 2.0 * way.room;
        let off = |p: Vec2, [least, most]: &[[f32; 2]; 2]| {
            p.distance(p.clamp(Vec2::from_array(*least), Vec2::from_array(*most)))
        };
        // Over links it is at least as far as to the nearest one, and on from the
        // nearest one's end.
        let least = |far: &dyn Fn([Vec2; 2]) -> f32| {
            let all = way.cuts.iter().map(|cut| far(*cut));
            all.fold(f32::INFINITY, f32::min)
        };
        let to_link = least(&|[from, _]| at.distance(from));
        let from_link = least(&|[_, to]| goal.distance(to));
        let near = |area: &[[f32; 2]; 2]| {
            let there = to_link + least(&|[_, to]| off(to, area));
            let on = from_link + least(&|[from, _]| off(from, area));
            off(at, area).min(there) + off(goal, area).min(on) <= most
        };
        if areas.any(near) {
            News::Near
        } else {
            // It may still open a way for one that has none.
            if stuck { News::Far } else { News::None }
        }
    }
}

#[cfg(all(test, feature = "crowd3d"))]
mod tests {
    use super::super::level::{Level, RADIUS};
    use super::super::*;

    #[test]
    fn a_change_elsewhere_leaves_agents_on_their_way() {
        let mut level = Level::new(100.0);
        level.block(Vec2::ZERO, Vec2::new(0.5, 4.0));
        level.agent(Vec2::new(-20.0, 0.0), Vec2::new(20.0, 0.0));
        (0..10).for_each(|_| level.tick());
        let asked = level.asked(0);
        for i in 0..8 {
            if i % 2 == 0 {
                level.block(Vec2::new(0.0, 30.0), Vec2::ONE);
            } else {
                level.remove(1);
            }
            (0..10).for_each(|_| level.tick());
        }
        assert_eq!(level.asked(0), asked);
        // In front of it, one matters at once.
        let at = level.at(0);
        level.block(at + Vec2::X * 4.0, Vec2::new(0.5, 2.0));
        (0..6).for_each(|_| level.tick());
        assert!(level.asked(0) > asked);
    }

    #[test]
    fn a_door_lets_out_who_waits_however_far_away() {
        // It is shut in, and the door is on the far side from where it goes.
        for size in [4.0, 60.0] {
            let mut level = Level::new(300.0);
            for (at, half) in [
                (Vec2::X * size, Vec2::new(0.5, size)),
                (Vec2::Y * size, Vec2::new(size, 0.5)),
                (Vec2::NEG_Y * size, Vec2::new(size, 0.5)),
                (Vec2::NEG_X * size, Vec2::new(0.5, size)),
            ] {
                level.block(at, half);
            }
            let to = Vec2::new(size + 3.0, 0.0);
            level.agent(Vec2::new(size - 3.0, 0.0), to);
            (0..400).for_each(|_| level.tick());
            assert_eq!(level.status[0], Status::Unreachable, "{size}");
            level.remove(3);
            (0..10).for_each(|_| level.tick());
            assert_eq!(level.status[0], Status::Moving, "{size}");
            let ticks = (0..4000).take_while(|_| {
                level.tick();
                level.status[0] != Status::Arrived
            });
            assert!(ticks.count() < 4000, "{size}: {}", level.at(0));
        }
    }

    /// Blocks come and go everywhere while many walk among them.
    #[test]
    fn nobody_walks_into_what_was_built_or_misses_a_way() {
        let mut level = Level::new(60.0);
        let mut seed = 5u32;
        let mut next = move |most: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * most
        };
        let mut place = move || Vec2::new(next(54.0) - 27.0, next(54.0) - 27.0);
        let free = |level: &Level, at: Vec2, room: f32| {
            let off =
                |[middle, half]: [Vec2; 2]| ((at - middle).abs() - half).max(Vec2::ZERO).length();
            level.blocks.iter().all(|(_, area)| off(*area) > room)
        };
        for _ in 0..60 {
            let half = (place() / 27.0).abs() * 2.0 + 0.3;
            level.block(place(), half);
        }
        while level.agents.len() < 25 {
            let (at, to) = (place(), place());
            if free(&level, at, 1.0) && free(&level, to, 1.0) {
                level.agent(at, to);
            }
        }
        // Others can push it anywhere within a cell that is free: half the
        // diagonal of a cell of half a radius.
        let room = RADIUS * 0.64;
        for round in 0..150 {
            let (at, half) = (place(), (place() / 27.0).abs() * 2.0 + 0.3);
            let clear = |p: Vec2| ((p - at).abs() - half).max_element() > 1.5;
            if round % 2 == 0 {
                level.remove(round * 7 % 40);
            } else if (0..25).all(|i| clear(level.at(i))) {
                level.block(at, half);
            }
            for _ in 0..12 {
                level.tick();
                for i in 0..25 {
                    let at = level.at(i);
                    assert!(free(&level, at, room), "{round}: {i} at {at}");
                }
            }
            for i in 0..25 {
                if level.status[i] == Status::Arrived {
                    let to = place();
                    level.agents[i].goal = Some(Vec3::new(to.x, 0.0, to.y));
                }
            }
        }
        (0..900).for_each(|_| level.tick());
        // One that sees the level for the first time knows of no more ways.
        let old = level.status.clone();
        level.crowd = Crowd::default();
        (0..900).for_each(|_| level.tick());
        assert_eq!(old, level.status);
        assert!(old.iter().filter(|s| **s == Status::Arrived).count() > 12);
    }
}
