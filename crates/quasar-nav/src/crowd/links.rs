//! Ways that can't be seen in the ground: over a gap, up a ladder, through a
//! door or a portal.

use super::Areas;
use crate::Neighbor;
use quasar_core::FxHashMap;
use quasar_math::{Vec2, Vec3};
use std::hash::Hash;

/// A way between two places that agents would not find by themselves, such as a
/// jump, a ladder, a door or a portal.
///
/// Both ends have to be where an agent can stand, or close to that. An agent too
/// large for one of them doesn't take the link.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Link {
    /// Where it starts, on the ground.
    pub from: Vec3,
    /// Where it ends, on the ground.
    pub to: Vec3,
    /// Whether it can also be taken from its end to its start.
    pub both_ways: bool,
    /// How many times its length it counts as. One with 10 is only taken when
    /// there is nothing much better, and 0 suits a portal.
    pub cost: f32,
    /// Only agents with all of these bits in [`Abilities::links`] take it. 0
    /// is for everyone.
    ///
    /// [`Abilities::links`]: super::Abilities::links
    pub kinds: u32,
    /// Agents stop at its start, and the game takes them across: see
    /// [`Told::crossing`](super::Told::crossing). Without it they walk straight
    /// to the other end.
    pub waits: bool,
}

impl Default for Link {
    fn default() -> Self {
        Self {
            from: Vec3::ZERO,
            to: Vec3::ZERO,
            both_ways: true,
            cost: 1.0,
            kinds: 0,
            waits: false,
        }
    }
}

/// An agent on its way over a [`Link`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crossing {
    /// The number of the link.
    pub link: u64,
    /// Where it got on, on the ground.
    pub from: Vec3,
    /// Where it gets off.
    pub to: Vec3,
    /// It stands there until the game has moved it to `to`, or tells it to walk
    /// on with [`Crowd::cross`](super::Crowd::cross).
    pub waits: bool,
}

impl Crossing {
    /// All numbers got smaller by `by`.
    pub(super) fn shift(&mut self, by: Vec3) {
        self.from -= by;
        self.to -= by;
    }
}

/// All links, by their numbers.
#[derive(Default)]
pub(super) struct Links(Vec<(u64, Link)>);

impl Links {
    pub fn new(links: impl IntoIterator<Item = (u64, Link)>) -> Self {
        let sound = |link: &Link| link.from.is_finite() && link.to.is_finite();
        let mut links: Vec<_> = links.into_iter().filter(|(_, l)| sound(l)).collect();
        links.sort_unstable_by_key(|(id, _)| *id);
        links.dedup_by_key(|(id, _)| *id);
        Self(links)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn has(&self, id: u64) -> bool {
        self.0.binary_search_by_key(&id, |(id, _)| *id).is_ok()
    }

    /// From where to where these agents get quicker than straight ahead.
    pub fn cuts(
        &self,
        kinds: u32,
        plane: impl Fn(Vec3) -> [f32; 2],
    ) -> impl Iterator<Item = [Vec2; 2]> {
        let usable = move |link: &Link| link.kinds & !kinds == 0 && link.cost < 0.99;
        let links = self.0.iter().filter(move |(_, link)| usable(link));
        links.flat_map(move |(_, link)| {
            let ends = [link.from, link.to].map(|p| Vec2::from_array(plane(p)));
            let back = link.both_ways.then_some([ends[1], ends[0]]);
            [ends].into_iter().chain(back)
        })
    }

    /// The places at which something is different in `other`.
    pub fn since(&self, other: &Self, plane: impl Fn(Vec3) -> [f32; 2]) -> Areas {
        let mut areas = Areas::new();
        for (one, two) in [(self, other), (other, self)] {
            let changed = one.0.iter().filter(|link| {
                let found = two.0.binary_search_by_key(&link.0, |(id, _)| *id);
                found.is_ok_and(|i| two.0[i].1 != link.1) || found.is_err()
            });
            areas.extend(changed.flat_map(|(_, link)| [link.from, link.to].map(|p| [plane(p); 2])));
        }
        areas
    }
}

/// How much of the way straight ahead a link has to save before a search is told
/// of it. Such ways are taken to be a little too long, and go in steps to eight
/// sides, which a link need not.
const SHORTER: f32 = 0.8;

fn cost(link: &Link) -> f32 {
    let times = if link.cost.is_finite() {
        link.cost
    } else {
        1.0
    };
    link.from.distance(link.to) * times.max(0.0)
}

/// A link in one direction, for agents of one size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hop<S> {
    pub link: u64,
    pub to: S,
    pub cost: f32,
    kinds: u32,
    pub waits: bool,
    /// The exact places.
    pub ends: [Vec3; 2],
}

/// The links as agents of one size can take them. `S` is a place they can be.
pub(super) struct Hops<S>(FxHashMap<S, Vec<Hop<S>>>);

impl<S: Copy + Eq + Hash + Ord> Hops<S> {
    /// `place` finds where such an agent stands at the end of a link.
    pub fn new(links: &Links, place: impl Fn(Vec3) -> Option<S>) -> Self {
        let mut hops: FxHashMap<S, Vec<Hop<S>>> = FxHashMap::default();
        for (id, link) in &links.0 {
            let (Some(from), Some(to)) = (place(link.from), place(link.to)) else {
                continue;
            };
            if from == to {
                continue;
            }
            let hop = Hop {
                link: *id,
                to,
                cost: cost(link),
                kinds: link.kinds,
                waits: link.waits,
                ends: [link.from, link.to],
            };
            hops.entry(from).or_default().push(hop);
            if link.both_ways {
                let ends = [link.to, link.from];
                let back = Hop {
                    to: from,
                    ends,
                    ..hop
                };
                hops.entry(to).or_default().push(back);
            }
        }
        Self(hops)
    }

    /// Those that agents of these kinds can take from a place.
    pub fn at(&self, from: S, kinds: u32) -> impl Iterator<Item = &Hop<S>> {
        let hops = self.0.get(&from).into_iter().flatten();
        hops.filter(move |hop| hop.kinds & !kinds == 0)
    }

    pub fn neighbors(&self, from: S, kinds: u32, output: &mut Vec<Neighbor<S>>) {
        output.extend(
            self.at(from, kinds)
                .map(|hop| Neighbor::new(hop.to, hop.cost)),
        );
    }

    /// All places where one starts or ends.
    pub fn ends(&self) -> impl Iterator<Item = S> {
        let hops = self.0.iter();
        hops.flat_map(|(from, hops)| [*from].into_iter().chain(hops.iter().map(|hop| hop.to)))
    }

    /// Which steps of a way are links, and which links. `walk` says where one
    /// can go without them.
    pub fn taken(
        &self,
        way: &[S],
        kinds: u32,
        walk: impl Fn(S, &mut Vec<Neighbor<S>>),
    ) -> Vec<(usize, Hop<S>)> {
        let mut taken = Vec::new();
        let mut near = Vec::new();
        for (i, pair) in way.windows(2).enumerate() {
            let hops = self.at(pair[0], kinds).filter(|hop| hop.to == pair[1]);
            let Some(hop) = hops.min_by(|a, b| a.cost.total_cmp(&b.cost)) else {
                continue;
            };
            near.clear();
            walk(pair[0], &mut near);
            if !near.iter().any(|n| n.node == pair[1] && n.cost <= hop.cost) {
                taken.push((i, *hop));
            }
        }
        taken
    }

    /// Where the links start that are shorter than the way straight ahead, and
    /// how far it is from there. `direct` is how far it is to the goal without
    /// links, and `across` how far from one place to another.
    pub fn shortcuts(
        &self,
        kinds: u32,
        direct: impl Fn(S) -> f32,
        across: impl Fn(S, S) -> f32,
    ) -> Vec<(S, f32)> {
        let all = self
            .0
            .keys()
            .flat_map(|from| self.at(*from, kinds).map(|hop| (*from, hop)));
        let mut cuts: Vec<_> = all
            .filter(|(from, hop)| hop.cost < across(*from, hop.to) * SHORTER)
            .map(|(from, hop)| (from, hop, hop.cost + direct(hop.to)))
            .collect();
        // One may lead to the next.
        cuts.sort_unstable_by_key(|(from, hop, _)| (*from, hop.link));
        for _ in 0..cuts.len() {
            let mut better = false;
            for i in 0..cuts.len() {
                let (_, hop, left) = cuts[i];
                let on = cuts
                    .iter()
                    .map(|(from, _, left)| across(hop.to, *from) + left);
                let least = hop.cost + on.fold(f32::INFINITY, f32::min);
                if least < left - 1e-3 {
                    (cuts[i].2, better) = (least, true);
                }
            }
            if !better {
                break;
            }
        }
        cuts.into_iter()
            .map(|(from, _, left)| (from, left))
            .collect()
    }
}

#[cfg(all(test, feature = "crowd3d"))]
mod tests {
    use super::super::level::Level;
    use super::super::*;

    /// Two floors, the second one 3 higher and 6 further along X.
    fn floors() -> Level {
        let mut level = Level::new(20.0);
        level.floor(Vec3::new(26.0, 3.0, 0.0), 20.0);
        level.agent(Vec2::new(0.0, 4.0), Vec2::ZERO);
        level.agents[0].goal = Some(Vec3::new(30.0, 3.0, -4.0));
        level
    }

    fn bridge() -> Link {
        Link {
            from: Vec3::new(9.0, 0.0, 0.0),
            to: Vec3::new(17.0, 3.0, 0.0),
            ..Default::default()
        }
    }

    /// Runs until the agent arrived or knows that it can't.
    fn run(level: &mut Level) -> Status {
        (0..10).for_each(|_| level.tick());
        for _ in 0..600 {
            level.tick();
            if matches!(level.status[0], Status::Arrived | Status::Unreachable) {
                break;
            }
        }
        level.status[0]
    }

    #[test]
    fn a_link_leads_to_another_floor() {
        let mut level = floors();
        assert_eq!(run(&mut level), Status::Unreachable);
        level.crowd.set_links([(7, bridge())]);
        let mut on = false;
        for _ in 0..600 {
            level.tick();
            if let Some(crossing) = level.told[0].crossing {
                on = true;
                assert_eq!(crossing.link, 7);
                // Straight over, not along the ground.
                let at = level.agents[0].at;
                let y = (at.x - 9.0) / 8.0 * 3.0;
                assert!((at.y - y).abs() < 0.2, "{at}");
            }
        }
        assert!(on);
        assert_eq!(level.status[0], Status::Arrived);
        assert!((level.agents[0].at.y - 3.0).abs() < 0.05);
        // And back, unless it leads one way only.
        level.agents[0].goal = Some(Vec3::ZERO);
        assert_eq!(run(&mut level), Status::Arrived);
        level.agents[0].goal = Some(Vec3::new(30.0, 3.0, 0.0));
        assert_eq!(run(&mut level), Status::Arrived);
        level.agents[0].goal = Some(Vec3::ZERO);
        let one_way = Link {
            both_ways: false,
            ..bridge()
        };
        level.crowd.set_links([(7, one_way)]);
        assert_eq!(run(&mut level), Status::Unreachable);
    }

    #[test]
    fn only_those_who_can_take_a_link() {
        let mut level = floors();
        let link = Link {
            kinds: 0b110,
            ..bridge()
        };
        level.crowd.set_links([(1, link)]);
        for (can, status) in [
            (0, Status::Unreachable),
            (0b1010, Status::Unreachable),
            (0b1110, Status::Arrived),
        ] {
            level.agents[0].can.links = can;
            assert_eq!(run(&mut level), status, "{can:b}");
        }
        // One end is under a low roof.
        let mut level = floors();
        level.crowd.set_links([(1, bridge())]);
        level.agents[0].can.height = 60.0;
        level.floor(Vec3::new(26.0, 50.0, 0.0), 20.0);
        assert_eq!(run(&mut level), Status::Unreachable);
    }

    #[test]
    fn a_link_that_closes_sends_agents_elsewhere() {
        let mut level = floors();
        let other = Link {
            from: Vec3::new(9.0, 0.0, 9.0),
            to: Vec3::new(17.0, 3.0, 9.0),
            ..bridge()
        };
        level.crowd.set_links([(1, bridge()), (2, other)]);
        (0..40).for_each(|_| level.tick());
        assert!(level.at(0).x > 2.0 && level.at(0).y < 4.0);
        level.crowd.set_links([(2, other)]);
        let mut taken = Vec::new();
        for _ in 0..600 {
            level.tick();
            taken.extend(level.told[0].crossing.map(|on| on.link));
        }
        taken.dedup();
        assert_eq!((level.status[0], taken), (Status::Arrived, vec![2]));
    }

    #[test]
    fn the_game_takes_who_waits_across() {
        for walks in [true, false] {
            let mut level = floors();
            let link = Link {
                waits: true,
                ..bridge()
            };
            level.crowd.set_links([(1, link)]);
            (0..300).for_each(|_| level.tick());
            let told = &level.told[0];
            assert!(told.crossing.is_some_and(|on| on.waits) && !told.steers);
            assert_eq!(told.status, Status::Moving);
            assert!(level.at(0).distance(Vec2::new(9.0, 0.0)) < 0.2);
            if walks {
                level.crowd.cross(0);
            } else {
                // In a high arc.
                for i in 1..=20 {
                    let part = i as f32 / 20.0;
                    let up = Vec3::Y * 8.0 * part * (1.0 - part);
                    level.agents[0].at = link.from.lerp(link.to, part) + up;
                    level.tick();
                }
            }
            assert_eq!(run(&mut level), Status::Arrived);
        }
        // When the door is locked it goes away again.
        let mut level = floors();
        let link = Link {
            waits: true,
            ..bridge()
        };
        level.crowd.set_links([(1, link)]);
        (0..300).for_each(|_| level.tick());
        level.crowd.set_links([]);
        assert_eq!(run(&mut level), Status::Unreachable);
        assert_eq!(level.told[0].crossing, None);
    }

    #[test]
    fn a_ladder_can_go_straight_up() {
        let mut level = Level::new(20.0);
        level.floor(Vec3::new(5.0, 4.0, 0.0), 5.0);
        level.agent(Vec2::new(-5.0, 0.0), Vec2::ZERO);
        level.agents[0].goal = Some(Vec3::new(3.0, 4.0, 0.0));
        let ladder = Link {
            from: Vec3::new(2.0, 0.0, 0.0),
            to: Vec3::new(3.0, 4.0, 0.0),
            ..Default::default()
        };
        level.crowd.set_links([(1, ladder)]);
        assert_eq!(run(&mut level), Status::Arrived);
        assert!((level.agents[0].at.y - 4.0).abs() < 0.1);
    }

    #[test]
    fn a_change_matters_at_either_end_of_a_portal() {
        let mut level = Level::new(400.0);
        let link = Link {
            from: Vec3::new(-150.0, 0.0, 0.0),
            to: Vec3::new(150.0, 0.0, 0.0),
            cost: 0.0,
            waits: true,
            ..Default::default()
        };
        level.crowd.set_links([(1, link)]);
        level.agent(Vec2::new(-180.0, 0.0), Vec2::new(180.0, 0.0));
        (0..10).for_each(|_| level.tick());
        let asked = level.asked(0);
        // In the middle, where it would come by without the portal.
        level.block(Vec2::ZERO, Vec2::ONE);
        level.block(Vec2::new(0.0, 100.0), Vec2::ONE);
        (0..10).for_each(|_| level.tick());
        assert_eq!(level.asked(0), asked);
        level.block(Vec2::new(165.0, 0.0), Vec2::new(1.0, 5.0));
        (0..10).for_each(|_| level.tick());
        assert_ne!(level.asked(0), asked);
    }

    #[test]
    fn a_portal_is_taken_when_it_is_shorter() {
        for size in [60.0, 600.0] {
            let half = size / 2.0 - 5.0;
            let portal = |from: Vec2, to: Vec2, cost| Link {
                from: Vec3::new(from.x, 0.0, from.y),
                to: Vec3::new(to.x, 0.0, to.y),
                cost,
                ..Default::default()
            };
            // Two of them in turn, and the first is on the other side from the goal.
            let (a, b) = (Vec2::new(-half, 0.0), Vec2::new(half * 0.2, half));
            let links = |cost| {
                [
                    (1, portal(a, b, cost)),
                    (2, portal(b + Vec2::X * 3.0, Vec2::new(half, 0.0), cost)),
                ]
            };
            for (cost, taken) in [(0.0, true), (9.0, false)] {
                let mut level = Level::new(size);
                level.agent(a + Vec2::X * 6.0, Vec2::new(half - 3.0, 0.0));
                level.crowd.set_links(links(cost));
                (0..10).for_each(|_| level.tick());
                let route = level.crowd.walkers[&0].route.as_ref().unwrap();
                assert_eq!(route.links.len(), if taken { 2 } else { 0 }, "{size}");
                assert!(route.reached);
            }
        }
    }
}
