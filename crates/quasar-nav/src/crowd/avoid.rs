//! Keeps agents from walking into each other: each picks the velocity that
//! is nearest to the one it wants and does not end in a collision soon.

use quasar_core::FxHashMap;
use quasar_math::Vec2;

/// How many seconds ahead it looks.
const AHEAD: f32 = 1.5;

/// An agent on the ground plane.
pub(super) struct Plan {
    pub at: Vec2,
    /// Where it is above the ground plane, and how tall.
    pub height: f32,
    pub tall: f32,
    pub radius: f32,
    pub speed: f32,
    pub wanted: Vec2,
    /// How fast it goes now.
    pub before: Vec2,
    pub avoid: bool,
    /// Others with less of it give way more.
    pub priority: f32,
    /// Decides the same between those of one priority, from 0 to 1.
    pub rank: f32,
    /// Nothing that it is told moves it, so others have to go around it.
    pub held: bool,
    /// Whether it has a target.
    pub active: bool,
    /// It is at its target, or right beside it.
    pub there: bool,
}

/// How many of the others an agent heeds, the nearest ones. As many as fit
/// around it.
const HEEDED: usize = 6;

/// How much less someone in front gives way than someone who comes from behind.
const FIRST: f32 = 16.0;

/// Which way to go comes first when two crowds meet in a narrow place, and how
/// much, among those of the same priority. If everyone decided on their own, no
/// side would get through.
const RIGHT_OF_WAY: Vec2 = Vec2::new(0.88, 0.47);
const SAME: f32 = 100.0;

/// How much less one of the highest rank gives way than one of the lowest.
const RANK: f32 = 64.0;

/// What another agent asks of a velocity: to be at least this fast to that side.
#[derive(Clone, Copy)]
struct Side {
    to: Vec2,
    least: f32,
}

impl Side {
    /// How far a velocity is on the wrong side.
    fn miss(&self, v: Vec2) -> f32 {
        self.least - self.to.dot(v)
    }
}

/// How an agent has to change its velocity so that it doesn't touch another one
/// for some time, if that one does its part. This is "optimal reciprocal
/// collision avoidance" by van den Berg, Guy, Lin and Manocha (2011).
fn give_way(own: &Plan, other: &Plan, dt: f32) -> Side {
    let apart = other.at - own.at;
    // One that stands makes way for where the other wants to go, before that one
    // has to push.
    let helps = other.avoid && !other.held;
    let aside = own.there && !other.there && !other.held;
    let coming = match other.held && other.active {
        true => Vec2::ZERO,
        false if aside => other.wanted,
        false => other.before,
    };
    let nearing = own.before - coming;
    let room = own.radius + other.radius;
    let gap = apart.length_squared() - room * room;
    // The smallest change of `nearing` that is enough.
    let (to, change) = if gap <= 0.0 {
        // They overlap. Get apart soon, but not with a jump.
        let away = nearing - apart / dt;
        let same = if own.rank < other.rank { -1.0 } else { 1.0 };
        let to = away.try_normalize().unwrap_or(Vec2::X * same);
        (to, room / dt - away.length())
    } else {
        let off = nearing - apart / AHEAD;
        let ahead = off.dot(apart);
        if !aside && ahead < 0.0 && ahead * ahead > room * room * off.length_squared() {
            let to = off.try_normalize().unwrap_or(Vec2::X);
            (to, room / AHEAD - off.length())
        } else {
            // Past it on the side that is nearer, and on the right when it is
            // straight ahead.
            let leg = gap.sqrt();
            let left = apart.perp_dot(off) > 1e-3 * room * off.length();
            let hand = if left { 1.0 } else { -1.0 };
            let along = (apart * leg + apart.perp() * room * hand) / apart.length_squared();
            let to = along.perp() * hand;
            (to, -nearing.dot(to))
        }
    };
    let share = if gap <= 0.0 && helps {
        // Those who touch have both gone too far.
        0.5
    } else if helps {
        // Who is in front goes first, so that a queue gets through a door.
        let toward = |plan: &Plan| plan.wanted.normalize_or_zero().dot(apart);
        let behind = (toward(own) + toward(other)) / apart.length().max(1e-3);
        let weight = |plan: &Plan| {
            if plan.there {
                // It only has to get back to its place.
                plan.priority * 0.1
            } else if own.priority == other.priority {
                let along = plan.wanted.normalize_or_zero().dot(RIGHT_OF_WAY);
                RANK.powf(plan.rank - 0.5) * SAME.powf(along)
            } else {
                plan.priority
            }
        };
        let weight_of_other = weight(other) * FIRST.powf(behind);
        weight_of_other / (weight(own) + weight_of_other)
    } else {
        1.0
    };
    Side {
        to,
        least: to.dot(own.before) + change * share,
    }
}

/// The velocity each should take. `open` tells whether the agent can go
/// straight to a place.
pub(super) fn steer(plans: &[Plan], dt: f32, open: impl Fn(usize, Vec2) -> bool) -> Vec<Vec2> {
    let reach = plans
        .iter()
        .map(|p| p.speed * AHEAD + p.radius)
        .fold(0.0, f32::max)
        .max(1e-3)
        * 2.0;
    let cell = |at: Vec2| {
        let c = (at / reach).floor();
        (c.x as i32, c.y as i32)
    };
    let mut cells: FxHashMap<(i32, i32), Vec<usize>> = FxHashMap::default();
    for (i, plan) in plans.iter().enumerate() {
        cells.entry(cell(plan.at)).or_default().push(i);
    }
    let mut near: Vec<(f32, usize)> = Vec::new();
    let mut sides = Vec::new();
    let mut ways = Vec::new();
    (0..plans.len())
        .map(|i| {
            let own = &plans[i];
            if !own.avoid || !own.active {
                return own.wanted;
            }
            near.clear();
            let (x, y) = cell(own.at);
            for (dx, dy) in (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (dx, dy))) {
                let others = cells.get(&(x + dx, y + dy)).into_iter().flatten();
                near.extend(others.filter_map(|j| {
                    let other = &plans[*j];
                    let room = own.radius + other.radius;
                    let far = own.at.distance_squared(other.at);
                    let most = room + (own.speed + other.speed) * AHEAD;
                    let beside = (own.height - other.height).abs() < own.tall.max(other.tall);
                    (*j != i && beside && far < most * most).then_some((far, *j))
                }));
            }
            if near.len() > HEEDED {
                near.select_nth_unstable_by(HEEDED, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                near.truncate(HEEDED);
            }
            sides.clear();
            sides.extend(near.iter().map(|(_, j)| give_way(own, &plans[*j], dt)));
            pick(own, &sides, &mut ways, dt, |to| open(i, to))
        })
        .collect()
}

/// The velocity nearest to the wanted one that is right for all `sides`, or
/// wrong by as little as possible.
fn pick(
    own: &Plan,
    sides: &[Side],
    ways: &mut Vec<(f32, Vec2)>,
    dt: f32,
    open: impl Fn(Vec2) -> bool,
) -> Vec2 {
    let miss = |v: Vec2| sides.iter().map(|side| side.miss(v)).fold(0.0, f32::max);
    if miss(own.wanted) <= 1e-4 {
        return own.wanted;
    }
    ways.clear();
    let mut add = |v: Vec2| {
        let v = v.clamp_length_max(own.speed);
        let miss = miss(v);
        // It rather stops than brush against someone, but where it can't help it
        // it pushes on.
        let cost = v.distance(own.wanted) + miss * 4.0 + miss.min(own.speed * 0.1) * 45.0;
        ways.push((cost, v));
    };
    add(own.wanted);
    add(Vec2::ZERO);
    for (i, side) in sides.iter().enumerate() {
        // The best is on the edge of one of them, or where two meet.
        add(own.wanted + side.to * side.miss(own.wanted));
        let along = side.to.perp();
        let rest = own.speed * own.speed - side.least * side.least;
        if rest > 0.0 {
            add(side.to * side.least + along * rest.sqrt());
            add(side.to * side.least - along * rest.sqrt());
        }
        for other in &sides[..i] {
            let turn = side.to.perp_dot(other.to);
            if turn.abs() > 1e-3 {
                let v = (side.to * other.least - other.to * side.least).perp() / turn;
                if v.length_squared() <= own.speed * own.speed {
                    add(v);
                }
            }
        }
    }
    // For when there are walls.
    let way = own.wanted.try_normalize().unwrap_or(Vec2::X);
    for i in 0..16 {
        let way = Vec2::from_angle(i as f32 * std::f32::consts::PI / 8.0).rotate(way);
        add(way * own.speed);
        add(way * own.speed * 0.4);
    }
    ways.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let look = (own.radius * 0.5 / own.speed.max(1e-3)).max(dt);
    let free = ways
        .iter()
        .find(|(_, v)| *v == Vec2::ZERO || open(own.at + *v * look));
    free.map_or(Vec2::ZERO, |(_, v)| *v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(x: f32, wanted: f32) -> Plan {
        Plan {
            at: Vec2::new(x, 0.0),
            height: 0.0,
            tall: 1.0,
            radius: 0.5,
            speed: 2.0,
            wanted: Vec2::new(wanted, 0.0),
            before: Vec2::new(wanted, 0.0),
            avoid: true,
            priority: 1.0,
            rank: 0.5,
            held: false,
            active: true,
            there: wanted == 0.0,
        }
    }

    #[test]
    fn those_who_meet_step_to_the_same_hand() {
        let plans = [plan(0.0, 2.0), plan(3.0, -2.0)];
        let v = steer(&plans, 0.05, |_, _| true);
        assert!(v[0].y < 0.0 && v[1].y > 0.0, "{v:?}");
        assert!(v[1].y - v[0].y > 0.5, "{v:?}");
        assert!(v[0].x > 0.0 && v[1].x < 0.0, "{v:?}");
    }

    #[test]
    fn nobody_in_the_way_changes_nothing() {
        let mut far = plan(0.5, 2.0);
        far.height = 3.0;
        let v = steer(&[plan(0.0, 2.0), far, plan(-40.0, 2.0)], 0.05, |_, _| true);
        assert!(v.iter().all(|v| *v == Vec2::new(2.0, 0.0)), "{v:?}");
    }

    #[test]
    fn who_matters_less_gives_way() {
        let mut plans = [plan(0.0, 2.0), plan(3.0, -2.0)];
        plans[0].priority = 50.0;
        let v = steer(&plans, 0.05, |_, _| true);
        let aside: Vec<f32> = v.iter().map(|v| v.y.abs()).collect();
        assert!(aside[0] < 0.05 && aside[1] > 0.3, "{v:?}");
        // One that has to get nowhere steps out of the way.
        let v = steer(&[plan(0.0, 2.0), plan(1.5, 0.0)], 0.05, |_, _| true);
        assert!(v[1].length() > 0.3, "{v:?}");
        // One that no one steers doesn't.
        let mut still = plan(1.5, 0.0);
        (still.active, still.held) = (false, true);
        let v = steer(&[plan(0.0, 2.0), still], 0.05, |_, _| true);
        assert!(v[1] == Vec2::ZERO && v[0].y.abs() > 0.3, "{v:?}");
    }

    /// Ten on each side of a door that is wide enough for one.
    #[cfg(feature = "crowd3d")]
    #[test]
    fn a_crowd_gets_through_a_door_both_ways() {
        use super::super::Status;
        use super::super::level::{Level, RADIUS};
        let mut level = Level::new(60.0);
        for side in [1.0, -1.0] {
            level.block(Vec2::new(0.0, side * 10.7), Vec2::new(0.25, 10.0));
        }
        for i in 0..20 {
            let side = if i % 2 == 0 { 1.0 } else { -1.0 };
            let row = Vec2::new((i / 10) as f32, (i / 2 % 5) as f32 - 2.0) * 1.7;
            let at = Vec2::new((4.0 + row.x) * side, row.y);
            level.agent(at, at * Vec2::new(-1.0, 1.0));
            level.agents[i].can.avoid = true;
        }
        let mut deepest = 0.0f32;
        for _ in 0..1200 {
            level.tick();
            for (i, j) in (0..20).flat_map(|i| (0..i).map(move |j| (i, j))) {
                deepest = deepest.max(2.0 * RADIUS - level.at(i).distance(level.at(j)));
            }
        }
        let there = level.status.iter().filter(|s| **s == Status::Arrived);
        assert_eq!(there.count(), 20);
        // They press on where it is narrow, but nobody walks through anyone.
        assert!(deepest < RADIUS * 0.6, "{deepest}");
    }

    #[test]
    fn it_waits_where_there_is_no_way_past() {
        let v = steer(&[plan(0.0, 2.0), plan(1.05, 0.0)], 0.05, |_, _| false);
        assert_eq!(v[0], Vec2::ZERO);
    }
}
