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
    /// Whether it has a target.
    pub active: bool,
}

/// How long until two circles touch: `p` is from one to the other, `v` how
/// fast they near each other, `r` both radii.
fn touch(p: Vec2, v: Vec2, r: f32) -> Option<f32> {
    let gap = p.length_squared() - r * r;
    let nearing = p.dot(v);
    if nearing <= 0.0 {
        return None;
    }
    if gap <= 0.0 {
        return Some(0.0);
    }
    let speed = v.length_squared();
    let root = nearing * nearing - speed * gap;
    (root > 0.0).then(|| (nearing - root.sqrt()) / speed)
}

/// The velocity each should take. `open` tells whether the agent can go
/// straight to a place.
pub(super) fn steer(plans: &[Plan], open: impl Fn(usize, Vec2) -> bool) -> Vec<Vec2> {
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
    let mut near = Vec::new();
    (0..plans.len())
        .map(|i| {
            let own = &plans[i];
            if !own.avoid || own.wanted == Vec2::ZERO {
                return own.wanted;
            }
            near.clear();
            let (x, y) = cell(own.at);
            for (dx, dy) in (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (dx, dy))) {
                let others = cells.get(&(x + dx, y + dy)).into_iter().flatten();
                near.extend(others.copied().filter(|j| {
                    let other = &plans[*j];
                    let room = own.radius + other.radius + (own.speed + other.speed) * AHEAD;
                    *j != i
                        && (own.height - other.height).abs() < own.tall.max(other.tall)
                        && own.at.distance_squared(other.at) < room * room
                }));
            }
            pick(own, near.iter().map(|j| &plans[*j]), |to| open(i, to))
        })
        .collect()
}

fn pick<'a>(
    own: &Plan,
    others: impl Iterator<Item = &'a Plan> + Clone,
    open: impl Fn(Vec2) -> bool,
) -> Vec2 {
    let cost = |v: Vec2| {
        let soonest = others
            .clone()
            .filter_map(|other| {
                let nearing = if other.wanted == Vec2::ZERO {
                    v
                } else {
                    // It will do its half of getting out of the way.
                    v * 2.0 - own.before - other.before
                };
                touch(other.at - own.at, nearing, own.radius + other.radius)
            })
            .fold(f32::MAX, f32::min);
        let danger = if soonest < AHEAD {
            (AHEAD / (soonest + 0.1)).min(15.0) * 0.4
        } else {
            0.0
        };
        danger + v.distance(own.wanted) / own.speed.max(1e-3)
    };
    let alone = cost(own.wanted);
    if alone <= 0.0 {
        return own.wanted;
    }
    let way = own.wanted.normalize_or_zero();
    let mut best = (alone, own.wanted);
    for i in 0..32 {
        // To the right first, so that two who meet both step to their right.
        let turn = (i / 2 + 1) as f32 * if i % 2 == 0 { -1.0 } else { 1.0 };
        let angle = turn * std::f32::consts::PI / 16.0;
        let way = Vec2::from_angle(angle).rotate(way);
        for part in [1.0, 0.5] {
            let v = way * own.speed * part;
            let cost = cost(v) + 0.01 * (i % 2) as f32;
            if cost < best.0 - 1e-4 && open(own.at + way * (own.radius + own.speed * 0.2)) {
                best = (cost, v);
            }
        }
    }
    let wait = cost(Vec2::ZERO);
    if wait < best.0 { Vec2::ZERO } else { best.1 }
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
            active: true,
        }
    }

    #[test]
    fn those_who_meet_step_to_the_same_hand() {
        let plans = [plan(0.0, 2.0), plan(3.0, -2.0)];
        let v = steer(&plans, |_, _| true);
        assert!(v[0].y < -0.1 && v[1].y > 0.1, "{v:?}");
        assert!(v[0].x > 0.0 && v[1].x < 0.0, "{v:?}");
    }

    #[test]
    fn nobody_in_the_way_changes_nothing() {
        let mut far = plan(0.5, 2.0);
        far.height = 3.0;
        let v = steer(&[plan(0.0, 2.0), far, plan(-40.0, 2.0)], |_, _| true);
        assert!(v.iter().all(|v| *v == Vec2::new(2.0, 0.0)), "{v:?}");
    }

    #[test]
    fn it_waits_where_there_is_no_way_past() {
        let v = steer(&[plan(0.0, 2.0), plan(1.05, 0.0)], |_, _| false);
        assert_eq!(v[0], Vec2::ZERO);
    }
}
