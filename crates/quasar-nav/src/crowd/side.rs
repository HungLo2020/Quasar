//! Ways through a world seen from the side: on foot, with jumps, by letting
//! go of a ledge and along ladders.
//!
//! The world is cut into upright strips. What is known of each is where an
//! agent of one size has room in it, and what it can stand on there. How an
//! agent moves between them follows the same rules as its
//! [`Walker`](quasar_physics::dim2::Walker): a jump is
//! played through before it becomes part of a way.

use super::links::{Hops, Links};
use super::map::{Fit, Ground};
use crate::{Graph, Neighbor, SearchOptions, astar_toward};
use quasar_core::FxHashMap;
use quasar_math::Vec2;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// From one height to another.
pub(super) type Span = [f32; 2];

/// Something to stand on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Stand {
    pub y: f32,
    /// It is under the agent's middle, not only under its edge.
    pub firm: bool,
    /// It can be dropped through.
    pub platform: bool,
}

/// What is in a strip of the world as wide as an agent.
#[derive(Clone, Debug, Default)]
pub(super) struct Column {
    /// Where there is no room.
    pub solid: Vec<Span>,
    /// What can be stood on, but passed from below.
    pub platforms: Vec<Span>,
    /// What is under an agent a little to each side of its middle.
    pub firm: [Vec<Span>; 2],
    pub ladders: Vec<Span>,
    /// Where an agent has room, lowest first.
    rooms: Vec<Span>,
    /// Lowest first.
    stands: Vec<Stand>,
}

fn merge(spans: &mut Vec<Span>, near: f32) {
    spans.sort_unstable_by(|a, b| a[0].total_cmp(&b[0]));
    spans.dedup_by(|next, last| {
        let joined = next[0] <= last[1] + near;
        if joined {
            last[1] = last[1].max(next[1]);
        }
        joined
    });
}

impl Column {
    /// Works out the rest from the spans that were put in.
    pub fn finish(&mut self, fit: &Fit) {
        let near = fit.radius * 0.02;
        merge(&mut self.solid, near);
        merge(&mut self.ladders, near);
        let ends = self.solid.iter().map(|s| s[0]).chain([f32::INFINITY]);
        let starts = [f32::NEG_INFINITY].into_iter();
        let starts = starts.chain(self.solid.iter().map(|s| s[1]));
        self.rooms.extend(starts.zip(ends).map(|(a, b)| [a, b]));
        self.rooms.retain(|[a, b]| b - a >= fit.height);
        // On a slope its middle is lower than its uphill edge.
        let low = fit.step.max(fit.radius * 0.5) + near;
        let under = |spans: &Vec<Span>, y: f32| spans.iter().any(|s| (s[1] - y).abs() <= low);
        let firm = |y: f32| self.firm.iter().all(|side| under(side, y));
        let floors = self.rooms.iter().filter(|r| r[0].is_finite());
        self.stands.extend(floors.map(|r| Stand {
            y: r[0],
            firm: firm(r[0]),
            platform: false,
        }));
        for [_, top] in &self.platforms {
            let has_room = |r: &Span| r[0] + near < *top && top + fit.height <= r[1];
            if self.rooms.iter().any(has_room) {
                self.stands.push(Stand {
                    y: *top,
                    firm: firm(*top),
                    platform: true,
                });
            }
        }
        self.stands.sort_unstable_by(|a, b| a.y.total_cmp(&b.y));
        self.stands.dedup_by(|a, b| a.y == b.y);
        self.solid = Vec::new();
        self.platforms = Vec::new();
        self.firm = Default::default();
    }

    /// The room that holds these heights of an agent's feet.
    fn room(&self, low: f32, high: f32, tall: f32) -> Option<Span> {
        let i = self.rooms.partition_point(|r| r[0] <= low);
        let room = *self.rooms.get(i.checked_sub(1)?)?;
        (high + tall <= room[1]).then_some(room)
    }

    /// What is over the room at this height.
    fn above(&self, y: f32) -> Option<f32> {
        let i = self.rooms.partition_point(|r| r[0] <= y);
        let room = self.rooms.get(i.checked_sub(1)?)?;
        (y < room[1]).then_some(room[1])
    }

    /// The highest stand at or below a height.
    fn below(&self, y: f32) -> Option<&Stand> {
        let i = self.stands.partition_point(|s| s.y <= y);
        self.stands.get(i.checked_sub(1)?)
    }
}

/// Everything about an agent that says where it can get to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Able {
    pub fit: Fit,
    pub speed: f32,
    /// How fast it takes off.
    pub jump: f32,
    pub gravity: f32,
    /// The deepest it falls.
    pub drop: f32,
    /// How fast it climbs.
    pub climb: f32,
    /// How many seconds physics moves it at a time.
    pub step: f32,
    /// The kinds of links it can take.
    pub links: u32,
}

/// See [`Able::key`].
pub(super) type AbleKey = [u32; 14];

impl Able {
    /// To look it up by.
    pub fn key(&self) -> AbleKey {
        let mut key = [0; 14];
        key[..7].copy_from_slice(&self.fit.key());
        let own = [
            self.speed,
            self.jump,
            self.gravity,
            self.drop,
            self.climb,
            self.step,
        ];
        key[7..13].copy_from_slice(&own.map(f32::to_bits));
        key[13] = self.links;
        key
    }
}

/// How to get from one place to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum How {
    Walk,
    /// Walk off and fall.
    Fall,
    /// Let itself fall through the platform it is on.
    Drop,
    /// Take off at this speed.
    Jump(f32),
    Climb,
    /// Step onto a ladder and hold on.
    Grab,
    /// Over the link with this number, and whether it waits for the game.
    Cross(u64, bool),
}

/// A part of a way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Leg {
    pub how: How,
    /// Where the feet are at its start and end.
    pub from: Vec2,
    pub to: Vec2,
    /// About how many seconds it takes.
    pub time: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SideRoute {
    pub start: Vec2,
    pub legs: Vec<Leg>,
    /// Whether it gets there, or only as near as possible.
    pub reached: bool,
}

/// A place an agent can be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct Spot {
    column: i32,
    /// The bits of the height.
    height: u32,
    /// On a ladder instead of on its feet.
    hangs: bool,
}

impl Spot {
    fn y(self) -> f32 {
        f32::from_bits(self.height)
    }
}

struct Link {
    to: Spot,
    how: How,
    time: f32,
}

/// The places an agent of one kind can be.
pub(super) struct Side {
    ground: Arc<dyn Ground>,
    pub able: Able,
    /// How far apart the strips are, and where the first one is.
    pub cell: f32,
    origin: f32,
    columns: Mutex<FxHashMap<i32, Arc<Column>>>,
    links: Arc<Links>,
    /// Found when a search first needs them.
    hops: OnceLock<Hops<Spot>>,
}

/// The strips that fit an agent, given [`Ground::tiles`] and what was set for
/// how wide they are.
pub(super) fn strips(tiles: Option<[f32; 2]>, fit: &Fit, wanted: f32) -> [f32; 2] {
    let origin = tiles.map_or(0.0, |t| t[1]);
    if wanted.is_finite() && wanted > 0.0 {
        return [wanted.max(fit.radius * 0.05), origin];
    }
    match tiles {
        // One in the middle of every tile and one between any two, so that
        // it finds shafts just as wide as it is.
        Some([size, _]) => [size / (2.0 * (size / (fit.radius * 1.2)).ceil()), origin],
        None => [fit.radius * 0.5, 0.0],
    }
}

/// Nothing is planned further than this many strips in one jump.
const FAR: usize = 256;

impl Side {
    pub fn new(
        ground: Arc<dyn Ground>,
        links: Arc<Links>,
        able: Able,
        [cell, origin]: [f32; 2],
    ) -> Self {
        Self {
            ground,
            able,
            cell,
            origin,
            columns: Mutex::default(),
            links,
            hops: OnceLock::new(),
        }
    }

    pub fn strips(&self) -> [f32; 2] {
        [self.cell, self.origin]
    }

    /// The same for a changed world: keeps what is known of it outside of
    /// the `changed` areas (least and most).
    pub fn renewed(
        &self,
        ground: Arc<dyn Ground>,
        links: Arc<Links>,
        changed: &[[[f32; 2]; 2]],
    ) -> Self {
        let room = self.able.fit.radius + self.cell;
        let known = self.columns.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = known.iter().filter(|(at, _)| {
            let x = self.middle(**at);
            !changed
                .iter()
                .any(|[a, b]| a[0] <= x + room && b[0] >= x - room)
        });
        Self {
            columns: Mutex::new(kept.map(|(at, c)| (*at, c.clone())).collect()),
            ..Self::new(ground, links, self.able, self.strips())
        }
    }

    fn middle(&self, column: i32) -> f32 {
        self.origin + column as f32 * self.cell
    }

    fn nearest(&self, x: f32) -> i32 {
        ((x - self.origin) / self.cell).round() as i32
    }

    fn column(&self, at: i32) -> Arc<Column> {
        let known = || self.columns.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(column) = known().get(&at) {
            return column.clone();
        }
        // Without the lock: two searches may both do it, with one outcome.
        let column = Arc::new(self.ground.column(&self.able.fit, self.middle(at)));
        known().entry(at).or_insert(column).clone()
    }

    /// Where the links are for this agent. `None` when there are none.
    fn hops(&self) -> Option<&Hops<Spot>> {
        if self.links.is_empty() {
            return None;
        }
        Some(self.hops.get_or_init(|| {
            let view = View {
                side: self,
                columns: RefCell::default(),
                hops: None,
            };
            Hops::new(&self.links, |at| {
                let spot = view.near(at.truncate(), 4.0)?;
                ((spot.y() - at.y).abs() <= self.able.fit.height).then_some(spot)
            })
        }))
    }

    /// From where to where links are shorter than they look.
    pub fn cuts(&self) -> impl Iterator<Item = [Vec2; 2]> {
        self.links.cuts(self.able.links, |p| [p.x, p.y])
    }

    /// Whether there still is this link.
    pub fn has(&self, link: u64) -> bool {
        self.links.has(link)
    }

    /// The way from one place of the feet to another. `None` when `from` is
    /// nowhere an agent can be.
    pub fn route(&self, from: Vec2, to: Vec2, hangs: bool, most: usize) -> Option<SideRoute> {
        let view = View {
            side: self,
            columns: RefCell::default(),
            hops: self.hops(),
        };
        let start = if hangs {
            Spot {
                column: self.nearest(from.x),
                height: from.y.to_bits(),
                hangs: true,
            }
        } else {
            view.near(from, 2.0)?
        };
        let goal = view.near(to, 4.0);
        let end = goal.map_or(to, |g| Vec2::new(self.middle(g.column), g.y()));
        let able = &self.able;
        let quickest = able.jump.max(able.climb).max(able.speed).max(1e-3);
        let place = |s: Spot| Vec2::new(self.middle(s.column), s.y());
        let between = |from: Vec2, to: Vec2| {
            let x = (from.x - to.x).abs() / able.speed.max(1e-3);
            // Something has to be said for being at the right height, or it
            // would wait right under what it can't reach.
            x + (from.y - to.y).abs() * 0.5 / quickest
        };
        // As far as it goes in that time, which is what links are counted in.
        let across = |from, to| between(from, to) * able.speed;
        let cuts = view.hops.map_or_else(Vec::new, |hops| {
            hops.shortcuts(
                able.links,
                |spot| across(place(spot), end),
                |from, to| across(place(from), place(to)),
            )
        });
        let left = |spot: Spot| {
            let at = place(spot);
            let ways = cuts
                .iter()
                .map(|(from, left)| between(at, place(*from)) + left / able.speed.max(1e-3));
            ways.fold(between(at, end), f32::min)
        };
        let options = SearchOptions {
            // Without a goal it only looks for a place nearer than here.
            max_visited: if goal.is_some() { most } else { most / 8 },
            ..Default::default()
        };
        let found = astar_toward(&view, start, goal, left, options)?;
        let mut legs: Vec<Leg> = Vec::new();
        let mut links = Vec::new();
        for pair in found.path.nodes.windows(2) {
            links.clear();
            view.links(pair[0], &mut links);
            let link = links
                .iter()
                .filter(|l| l.to == pair[1])
                .min_by(|a, b| a.time.total_cmp(&b.time))?;
            let (from, to) = (place(pair[0]), place(pair[1]));
            match legs.last_mut() {
                Some(last)
                    if last.how == How::Walk
                        && link.how == How::Walk
                        && (last.to.x - last.from.x) * (to.x - from.x) > 0.0
                        && last.to.y == to.y =>
                {
                    last.to = to;
                    last.time += link.time;
                }
                _ => legs.push(Leg {
                    how: link.how,
                    from,
                    to,
                    time: link.time,
                }),
            }
        }
        // To the very place, not to the middle of its strip.
        if found.reached
            && let Some(last) = legs.last_mut()
            && last.how == How::Walk
            && goal.is_some_and(|g| g.column == self.nearest(to.x))
            && (to.x - last.from.x) * (last.to.x - last.from.x) >= 0.0
        {
            last.to.x = to.x;
        }
        Some(SideRoute {
            start: place(start),
            legs,
            reached: found.reached,
        })
    }
}

/// A look at the world that remembers the strips it saw.
struct View<'a> {
    side: &'a Side,
    columns: RefCell<FxHashMap<i32, Arc<Column>>>,
    hops: Option<&'a Hops<Spot>>,
}

fn stand(column: i32, stand: &Stand) -> Spot {
    Spot {
        column,
        height: stand.y.to_bits(),
        hangs: false,
    }
}

impl View<'_> {
    fn column(&self, at: i32) -> Arc<Column> {
        let mut columns = self.columns.borrow_mut();
        columns
            .entry(at)
            .or_insert_with(|| self.side.column(at))
            .clone()
    }

    /// The place to stand under `at`, or beside that, up to `reach` times
    /// the agent's radius away.
    fn near(&self, at: Vec2, reach: f32) -> Option<Spot> {
        let side = self.side;
        let middle = side.nearest(at.x);
        let most = at.y + side.able.fit.step.max(side.able.fit.height * 0.1);
        let rings = (side.able.fit.radius * reach / side.cell).ceil() as i32;
        let deepest = side.able.fit.height;
        let mut lower: Option<Spot> = None;
        let mut loose = None;
        for ring in 0..=rings {
            for column in [middle - ring, middle + ring] {
                let found = self.column(column).below(most).copied();
                let Some(found) = found else { continue };
                if !found.firm {
                    if at.y - found.y <= deepest {
                        loose.get_or_insert(stand(column, &found));
                    }
                    continue;
                }
                // Beside a ledge rather than at the bottom of the abyss.
                if at.y - found.y <= deepest {
                    return Some(stand(column, &found));
                }
                lower.get_or_insert(stand(column, &found));
            }
        }
        loose.or(lower)
    }

    /// Where something ends up that goes straight up at `speed` and falls
    /// back, and how long that takes.
    fn settle(&self, column: &Column, from: f32, speed: f32) -> Option<(Stand, f32)> {
        let able = &self.side.able;
        let room = column.room(from, from, able.fit.height)?;
        let speed = speed.max(0.0);
        let most = (from + speed * speed / (2.0 * able.gravity)).min(room[1] - able.fit.height);
        // Not what it only just gets to.
        let found = *column.below(if speed > 0.0 {
            (most - self.margin()).max(from)
        } else {
            from
        })?;
        let close = |s: &Stand| (s.y - most).abs() < 2.0 * self.margin();
        if found.y < room[0] || (speed > 0.0 && column.stands.iter().any(close)) {
            return None;
        }
        // Up to where it bumps its head, if it does.
        let slowed = (speed * speed - 2.0 * able.gravity * (most - from)).max(0.0);
        let rise = (speed - slowed.sqrt()) / able.gravity;
        let fall = (2.0 * (most - found.y).max(0.0) / able.gravity).sqrt();
        Some((found, rise + fall))
    }

    /// How much room a jump needs around it.
    fn margin(&self) -> f32 {
        self.side.able.fit.radius * 0.1
    }

    /// Plays a jump through that presses to one side, and links every place
    /// where it could come down by letting go of that.
    fn jump(&self, from: Spot, way: i32, speed: f32, out: &mut Vec<Link>) {
        let able = &self.side.able;
        let (tall, margin) = (able.fit.height, self.margin());
        let step = self.side.cell / able.speed;
        let start = from.y();
        // Gravity pulls after a step, not during it, which adds up.
        let rises = speed + able.gravity * able.step / 2.0;
        let (mut at, mut y, mut rise) = (from.column, start, rises);
        let mut column = self.column(at);
        let mut time = 0.0;
        // How much sooner or later than here it may really happen.
        let mut unsure = able.step + 0.02;
        let sooner = |rise: f32| able.fit.radius * 0.5 / rise.abs().max(able.speed * 0.5);
        let mut entered = true;
        let mut waited = false;
        for _ in 0..FAR * 4 {
            if entered
                && let Some((down, more)) = self.settle(&column, y, rise)
                && down.firm
                && start - down.y <= able.drop
                && (at, down.y) != (from.column, start)
            {
                out.push(Link {
                    to: stand(at, &down),
                    how: How::Jump(speed),
                    // Better on foot, if it takes about as long.
                    time: time + more + 0.15,
                });
            }
            if way == 0 {
                return;
            }
            let after = |t: f32| y + rise * t - able.gravity * t * t / 2.0;
            let next = after(step);
            let top = after((rise / able.gravity).clamp(0.0, step));
            let low = y.min(next);
            let beside = self.column(at + way);
            // The room beside it may start higher than it falls to: then it
            // lands there.
            let slop = margin + rise.abs() * unsure;
            // Round feet still roll onto an edge that is a little higher.
            let over = slop + able.fit.radius * 0.5;
            let onto = beside
                .below(y + over)
                .filter(|s| rise <= 0.0 && s.y >= low - slop);
            let onto = match onto.copied() {
                // Too close to call.
                Some(s) if s.y > y - slop => return,
                // It may touch the end of it, or miss.
                Some(s) if s.y < low => {
                    let on = self.column(at + way * 2);
                    if !on.stands.iter().any(|o| o.y == s.y) {
                        return;
                    }
                    None
                }
                onto => onto,
            };
            let lowest = onto.map_or(low - margin, |s| s.y);
            // Whether its head goes under an edge or bumps into the side of
            // it must not be down to luck, and heads are round.
            if rise > 0.0
                && let Some(edge) = beside.above(lowest)
                && column.above(y).is_some_and(|own| edge < own)
                && edge > y + tall - able.fit.radius
                && edge < top + tall + margin + able.fit.radius * 0.5
            {
                return;
            }
            // The same where a ceiling ends.
            let head = y + tall;
            let near_miss = margin + able.fit.radius * 0.5 + rise * unsure;
            if rise > 0.0
                && let Some(edge) = column.above(y)
                && beside.above(lowest).is_some_and(|next| next > edge)
                && edge < head + near_miss
            {
                return;
            }
            entered = beside
                .room(lowest, top + margin, tall)
                .is_some_and(|room| room[0] <= lowest);
            if entered {
                if std::mem::take(&mut waited) {
                    // Round feet and heads get around a corner sooner.
                    unsure += sooner(rise);
                }
                time += step;
                at += way;
                column = beside;
                if let Some(onto) = onto {
                    if onto.firm && start - onto.y <= able.drop {
                        out.push(Link {
                            to: stand(at, &onto),
                            how: How::Jump(speed),
                            time: time + 0.15,
                        });
                    }
                    return;
                }
                y = next;
                rise -= able.gravity * step;
            } else {
                // It slides up or down along the wall, until it has room.
                let part = step / 4.0;
                waited |= time > 0.0;
                time += part;
                let next = after(part);
                if rise <= 0.0 && column.below(y).is_some_and(|s| s.y >= next) {
                    return;
                }
                let most = column.room(y, y, tall).map_or(y, |r| r[1] - tall - margin);
                if rise > 0.0 && next > most {
                    // Near the end of a ceiling a round head slips past it.
                    let far = able.fit.radius + able.speed * (unsure + sooner(rise));
                    let end = self.column(at + way * (far / self.side.cell).ceil() as i32);
                    if end.above(y).is_some_and(|up| Some(up) != column.above(y)) {
                        return;
                    }
                    y = y.max(most);
                    rise = 0.0;
                } else {
                    y = next;
                    rise -= able.gravity * part;
                }
            }
            if start - y > able.drop + tall {
                return;
            }
        }
    }

    fn climb(&self, from: Spot, out: &mut Vec<Link>) {
        let able = &self.side.able;
        let tall = able.fit.height;
        let y = from.y();
        let column = self.column(from.column);
        let reach = |l: &&Span| l[0] - tall / 2.0 <= y && y <= l[1] + self.margin();
        let (Some(ladder), Some(room)) =
            (column.ladders.iter().find(reach), column.room(y, y, tall))
        else {
            return;
        };
        let (low, high) = (ladder[0] - tall / 2.0, ladder[1] + self.margin());
        let time = |to: f32| (to - y).abs() / able.climb + 0.1;
        let on = |s: &&Stand| s.y >= room[0] && s.y + tall <= room[1] && s.y != y;
        let up = column.stands.iter().filter(on).find(|s| s.y > y);
        let down = column.stands.iter().rev().filter(on).find(|s| s.y < y);
        for to in up.filter(|s| s.y <= high).into_iter().chain(down) {
            if !to.firm {
                continue;
            }
            // From its end it falls.
            let fall = (low - to.y).max(0.0);
            if fall <= able.drop {
                let falls = (2.0 * fall / able.gravity).sqrt();
                out.push(Link {
                    to: stand(from.column, to),
                    how: How::Climb,
                    time: time(to.y + fall) + falls,
                });
            }
        }
        if able.speed <= 0.0 {
            return;
        }
        for way in [-1, 1] {
            // The heights at which nothing was in the way so far.
            let mut open = vec![[low.max(room[0]), high.min(room[1] - tall)]];
            for steps in 1..=self.width() {
                let at = from.column + way * steps;
                let beside = self.column(at);
                for to in beside.stands.iter().filter(|s| s.firm && on(s)) {
                    if open.iter().any(|o| (o[0]..=o[1]).contains(&to.y)) {
                        out.push(Link {
                            to: stand(at, to),
                            how: How::Climb,
                            time: time(to.y) + self.side.cell / able.speed * steps as f32,
                        });
                    }
                }
                let before = std::mem::take(&mut open);
                for r in &beside.rooms {
                    let both = before
                        .iter()
                        .map(|o| [o[0].max(r[0]), o[1].min(r[1] - tall)]);
                    open.extend(both.filter(|b| b[0] <= b[1]));
                }
            }
        }
    }

    /// How many strips an agent takes up, and one more.
    fn width(&self) -> i32 {
        (2.0 * self.side.able.fit.radius / self.side.cell).ceil() as i32 + 1
    }

    /// Steps over onto a ladder beside it, which it holds on to.
    fn grab(&self, from: Spot, way: i32, near: f32, out: &mut Vec<Link>) {
        let able = &self.side.able;
        let (y, tall) = (from.y(), able.fit.height);
        let mut found = None;
        for steps in 1..=self.width() {
            let at = from.column + way * steps;
            let beside = self.column(at);
            if beside.room(y, y, tall).is_none() {
                break;
            }
            let floor = |s: &Stand| s.firm && (s.y - y).abs() <= able.fit.step + near;
            if beside.stands.iter().any(floor) {
                break;
            }
            let holds = |l: &Span| l[0] <= y + tall / 2.0 && y <= l[1];
            // Where it hangs clear of the ledge it comes from.
            let clear = !beside.stands.iter().any(|s| (s.y - y).abs() <= near);
            if !beside.ladders.iter().any(holds) || !clear {
                continue;
            }
            // One further, if there is one, so that it doesn't scrape along.
            let first = found.is_none();
            found = Some(Link {
                to: Spot {
                    column: at,
                    hangs: true,
                    ..from
                },
                how: How::Grab,
                time: self.side.cell / able.speed * steps as f32 + 0.05,
            });
            if from.hangs || !first {
                break;
            }
        }
        out.extend(found);
    }

    /// Walks to the next place to one side where it can stop, or falls from
    /// the edge that comes before it.
    fn step_off(&self, from: Spot, way: i32, near: f32, out: &mut Vec<Link>) {
        let able = &self.side.able;
        let (y, tall) = (from.y(), able.fit.height);
        for steps in 1..=self.width() {
            let at = from.column + way * steps;
            let beside = self.column(at);
            let Some(to) = beside.stands.iter().rev().find(|s| {
                // Nothing is stepped up onto from below what it can pass.
                let step = if s.platform {
                    near
                } else {
                    able.fit.step + near
                };
                s.y <= y + step
            }) else {
                return;
            };
            if beside.room(to.y, to.y.max(y), tall).is_none() {
                return;
            }
            let depth = y - to.y;
            let falls = depth > able.fit.step.max(near);
            if to.firm {
                // Round feet sink into a gap.
                let gap = self.side.cell * (steps - 1) as f32;
                if !falls && (gap > able.fit.radius || (to.platform && gap > 0.0)) {
                    return;
                }
                if !falls || depth <= able.drop {
                    let fall = (2.0 * depth.max(0.0) / able.gravity).sqrt();
                    out.push(Link {
                        to: stand(at, to),
                        how: if falls { How::Fall } else { How::Walk },
                        time: self.side.cell / able.speed * steps as f32
                            + if falls { fall } else { 0.0 },
                    });
                }
                return;
            }
        }
    }

    fn links(&self, from: Spot, out: &mut Vec<Link>) {
        let able = &self.side.able;
        let tall = able.fit.height;
        let y = from.y();
        let column = self.column(from.column);
        if let Some(hops) = self.hops {
            out.extend(hops.at(from, able.links).map(|hop| Link {
                to: hop.to,
                how: How::Cross(hop.link, hop.waits),
                time: hop.cost / able.speed.max(1e-3),
            }));
        }
        if able.climb > 0.0 {
            self.climb(from, out);
        }
        let falls = |depth: f32| (2.0 * depth.max(0.0) / able.gravity).sqrt();
        let own = column.stands.iter().find(|s| s.y == y);
        if from.hangs || own.is_some_and(|s| s.platform) {
            let under = if from.hangs { y } else { y - self.margin() };
            if let Some(to) = column.below(under)
                && to.firm
                && y - to.y <= able.drop
                && column.room(to.y, y, tall).is_some()
            {
                out.push(Link {
                    to: stand(from.column, to),
                    how: How::Drop,
                    time: falls(y - to.y) + 0.1,
                });
            }
        }
        if able.speed <= 0.0 {
            return;
        }
        let near = 1e-3 * y.abs().max(1.0) + self.margin() * 0.1;
        for way in [-1, 1] {
            if able.climb > 0.0 {
                self.grab(from, way, near, out);
            }
            if from.hangs {
                continue;
            }
            self.step_off(from, way, near, out);
        }
        if able.jump > 0.0 && own.is_some_and(|s| s.firm) {
            for speed in [able.jump, able.jump * 0.7] {
                self.jump(from, 0, speed, out);
                self.jump(from, -1, speed, out);
                self.jump(from, 1, speed, out);
            }
        }
    }
}

impl Graph for View<'_> {
    type Node = Spot;

    fn neighbors(&self, node: Spot, output: &mut Vec<Neighbor<Spot>>) {
        let mut links = Vec::new();
        self.links(node, &mut links);
        output.extend(links.iter().map(|l| Neighbor::new(l.to, l.time)));
    }
}
