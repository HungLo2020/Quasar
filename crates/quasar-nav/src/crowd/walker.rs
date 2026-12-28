//! Agents on their way through a world seen from the side.
use super::side::{AbleKey, How, Leg, Side, SideRoute, strips};
use super::*;

/// What an agent in a world seen from the side is up to.
#[derive(Default)]
pub(super) struct SideWalker {
    search: Option<Search<SideRoute>>,
    route: Option<SideRoute>,
    /// The leg it is on.
    next: usize,
    /// How long it has been on that leg.
    spent: f32,
    /// It took off, or let go.
    begun: bool,
    /// Where the target was when the route was looked for.
    goal: Vec3,
    /// The last change of the level it knows of, and what those since it
    /// looked for its route mean to it.
    seen: u64,
    news: News,
    /// What it could do then, as [`Able::key`].
    able: AbleKey,
    pub(super) asked: Option<u64>,
    lost: bool,
    /// It is not where the route says, so it needs another.
    astray: bool,
    arrived: bool,
    /// It was told to move, so it has to be told to stop.
    driven: bool,
    /// The link it is on.
    crossing: Option<Crossing>,
    /// How often it did not get where it meant to.
    #[cfg(test)]
    pub(super) strays: u32,
}

/// How an agent is this tick.
struct Now {
    feet: Vec2,
    on_ground: bool,
    climbing: bool,
}

/// What a character is told to do.
#[derive(Clone, Copy, Default)]
struct Order {
    walk: f32,
    jump: f32,
    drop: bool,
    climb: f32,
}

/// How many places one search may look at. They cost more than those of a map.
pub(super) fn most(settings: &CrowdSettings) -> usize {
    settings.search_limit as usize / 4
}

impl<K: Copy + Ord> Crowd<K> {
    pub(super) fn walk_sides(
        &mut self,
        movers: Vec<Mover<K>>,
        settings: &CrowdSettings,
        jobs: &JobPool,
        dt: f32,
        told: &mut Vec<Told<K>>,
    ) {
        self.side_walkers
            .retain(|id, _| movers.binary_search_by_key(id, |m| m.id).is_ok());
        let Some(ground) = self.ground.clone() else {
            return;
        };
        let mut used = Vec::new();
        for mover in movers {
            let Some(falls) = mover.falls else {
                continue;
            };
            let able = able(&mover.can, mover.fit, falls.gravity, settings.step);
            let key = able.key();
            used.push(key);
            let strips = strips(self.tiles, &able.fit, settings.cell_size);
            let make = || Arc::new(Side::new(ground.clone(), self.links.clone(), able, strips));
            let side = self.sides.entry(key).or_insert_with(make);
            if side.strips() != strips {
                *side = make();
            }
            let lift = match &self.watch {
                Some(Watch::Two(watch)) => watch.lifts.get(&mover.id).copied(),
                _ => None,
            };
            let lift = lift.unwrap_or(mover.fit.height / 2.0);
            let now = Now {
                feet: mover.at.truncate() - Vec2::Y * lift,
                on_ground: falls.on_ground,
                climbing: falls.climbing,
            };
            let walker = self.side_walkers.entry(mover.id).or_default();
            walker.take_route(&mover, side, &now, self.tick, settings);
            walker.look_for_route(&mover, side, &now, self.tick, &self.changes, settings, jobs);
            let order = walker.follow(&mover, side, &now, dt);
            let waits = walker.crossing.is_some_and(|on| on.waits);
            let active = mover.goal.is_some() && !waits;
            let steers = active || walker.driven;
            walker.driven = active;
            told.push(walker.told(&mover, side.cell, order, steers));
        }
        self.sides.retain(|key, _| used.contains(key));
    }
}

impl SideWalker {
    fn leg(&self) -> Option<&Leg> {
        self.route.as_ref()?.legs.get(self.next)
    }

    /// Whether it can change its mind now.
    fn free(&self, now: &Now) -> bool {
        (now.on_ground || now.climbing) && !self.begun
    }

    /// All numbers got smaller by `by`.
    pub(super) fn shift(&mut self, by: Vec3) {
        self.search = None;
        self.goal -= by;
        if let Some(crossing) = &mut self.crossing {
            crossing.shift(by);
        }
        let by = by.truncate();
        if let Some(route) = &mut self.route {
            route.start -= by;
            for leg in &mut route.legs {
                leg.from -= by;
                leg.to -= by;
            }
        }
    }

    fn take_route(
        &mut self,
        mover: &Mover<impl Copy>,
        side: &Side,
        now: &Now,
        tick: u64,
        settings: &CrowdSettings,
    ) {
        let free = self.free(now);
        let Some(search) = &self.search else {
            return;
        };
        let delay = u64::from(settings.fixed_delay);
        if !free || (delay > 0 && tick - search.since < delay) {
            return;
        }
        let result = if delay == 0 {
            search.job.try_take()
        } else {
            Some(search.job.wait())
        };
        let Some(result) = result else {
            return;
        };
        let Some(search) = self.search.take() else {
            return;
        };
        let Some(goal) = mover.goal else {
            return;
        };
        let route = result.ok().flatten();
        self.goal = search.goal;
        (self.seen, self.news) = (search.version, News::None);
        self.able = side.able.key();
        self.lost = route.is_none();
        self.astray = false;
        self.next = 0;
        self.spent = 0.0;
        self.arrived &= goal.distance(search.goal) <= mover.can.stop_distance;
        let Some(route) = route else {
            self.route = None;
            return;
        };
        // It went on while the search ran: skip what is behind it.
        let near = side.able.fit.step.max(side.able.fit.height * 0.1);
        for (i, leg) in route.legs.iter().enumerate() {
            let (a, b) = (leg.from.x.min(leg.to.x), leg.from.x.max(leg.to.x));
            let (low, high) = (leg.from.y.min(leg.to.y), leg.from.y.max(leg.to.y));
            if leg.how != How::Walk {
                break;
            }
            if (a..=b).contains(&now.feet.x) && (low - near..=high + near).contains(&now.feet.y) {
                self.next = i;
            }
        }
        let from = route.legs.get(self.next).map_or(route.start, |l| l.from);
        // Far from all of it, it has to look again.
        self.astray = (from.y - now.feet.y).abs() > near && !now.climbing;
        self.route = Some(route);
    }

    #[expect(clippy::too_many_arguments)]
    fn look_for_route(
        &mut self,
        mover: &Mover<impl Copy>,
        side: &Arc<Side>,
        now: &Now,
        tick: u64,
        changes: &Changes,
        settings: &CrowdSettings,
        jobs: &JobPool,
    ) {
        let Some(goal) = mover.goal else {
            *self = Self {
                driven: self.driven,
                #[cfg(test)]
                strays: self.strays,
                ..Self::default()
            };
            return;
        };
        if self.search.is_some() || !self.free(now) {
            return;
        }
        // Looking for what can't be reached takes longest.
        let hopeless = self.lost || self.route.as_ref().is_some_and(|r| !r.reached);
        if self.seen != changes.version {
            let news = self.judge(mover, side, now, hopeless, changes);
            (self.seen, self.news) = (changes.version, self.news.max(news));
        }
        let every = every(settings);
        let since = self.asked.map_or(u64::MAX, |asked| tick - asked);
        let moved = goal.distance(self.goal);
        let wanted = match &self.route {
            None => true,
            Some(route) => {
                let away = mover.at.distance(goal);
                let rests = self.arrived && route.reached;
                let far = if rests {
                    if away <= mover.can.stop_distance + side.cell {
                        f32::INFINITY
                    } else {
                        side.cell
                    }
                } else {
                    side.cell.max(away * 0.1)
                };
                self.astray
                    || self.able != side.able.key()
                    || moved > far
                    || (!rests && self.news.is_due(since, every))
            }
        };
        let wait = if hopeless && self.news != News::Near {
            every * 4
        } else {
            every
        };
        if !wanted || since < wait {
            return;
        }
        self.asked = Some(tick);
        let (from, hangs) = (now.feet, now.climbing);
        let (most, side) = (most(settings), side.clone());
        let to = goal.truncate();
        let job = jobs.spawn(move |_| Ok::<_, JobError>(side.route(from, to, hangs, most)));
        if jobs.is_manual() {
            jobs.run_all();
        }
        // When the pool is full it tries again later.
        self.search = job.ok().map(|job| Search {
            job,
            since: tick,
            version: changes.version,
            goal,
        });
    }

    /// What the changes that it doesn't know of mean to it.
    fn judge(
        &self,
        mover: &Mover<impl Copy>,
        side: &Side,
        now: &Now,
        stuck: bool,
        changes: &Changes,
    ) -> News {
        let goal = self.goal.truncate();
        let legs = self.route.as_ref().map_or(&[][..], |route| &route.legs);
        let legs = legs.iter().skip(self.next);
        let points = [now.feet].into_iter().chain(legs.clone().map(|leg| leg.to));
        let pairs = points.clone().zip(points.clone().skip(1));
        let mut length: f32 = pairs.map(|(a, b)| a.distance(b)).sum();
        for leg in legs {
            length += match leg.how {
                // Up and down again.
                How::Jump(speed) => speed * speed / side.able.gravity.max(1e-3),
                How::Cross(..) => leg.time * side.able.speed - leg.from.distance(leg.to),
                _ => 0.0,
            };
        }
        if self.route.is_some() {
            length += points.clone().last().unwrap_or(goal).distance(goal);
        }
        let way = Way {
            // It takes the quickest way, which can be longer than another.
            length: length * 1.5,
            room: mover.fit.height + mover.fit.step + side.cell,
            cuts: side.cuts().collect(),
        };
        changes.news(self.seen, [now.feet, goal], &way, stuck)
    }

    /// Goes on over the link it waits at.
    pub(super) fn cross(&mut self) {
        if let Some(crossing) = &mut self.crossing {
            (crossing.waits, self.spent) = (false, 0.0);
        }
    }

    fn done(&mut self) {
        self.next += 1;
        self.spent = 0.0;
        self.begun = false;
    }

    /// What to do this tick to get on.
    fn follow(&mut self, mover: &Mover<impl Copy>, side: &Side, now: &Now, dt: f32) -> Order {
        let (able, cell) = (&side.able, side.cell);
        let mut order = Order::default();
        let (Some(route), Some(goal)) = (&self.route, mover.goal) else {
            return order;
        };
        if dt <= 0.0 || able.speed <= 0.0 {
            return order;
        }
        let settled = now.on_ground || now.climbing;
        // Whether it is there, along the way that is left.
        let left: f32 = route.legs[self.next.min(route.legs.len())..]
            .iter()
            .enumerate()
            .map(|(i, l)| l.to.distance(if i == 0 { now.feet } else { l.from }))
            .sum();
        let stays = goal.distance(self.goal) <= mover.can.stop_distance.max(cell);
        let stop = if route.reached && stays {
            mover.can.stop_distance.max(0.0)
        } else {
            0.0
        };
        if !stays {
            // Its target has moved on; it follows when it knows how.
            self.arrived = false;
        } else if settled && !self.begun && !self.astray {
            let over = if self.arrived {
                able.fit.radius * 0.5
            } else {
                able.fit.radius * 0.02
            };
            self.arrived = left <= stop + over;
            if self.arrived {
                return order;
            }
        }
        if self.astray && settled {
            return order;
        }
        let near = able.fit.step.max(able.fit.height * 0.1);
        let feet = now.feet;
        self.spent += dt;
        // Several short legs may end in one tick.
        for _ in 0..4 {
            let Some(leg) = self.leg().copied() else {
                return order;
            };
            let to_x = |x: f32| ((x - feet.x) / dt).clamp(-able.speed, able.speed);
            let away = (leg.to.x - feet.x).abs();
            let level = (feet.y - leg.to.y).abs() <= near;
            let waits = self.crossing.is_some_and(|on| on.waits);
            let time = leg.time.max(leg.from.distance(leg.to) / able.speed);
            if self.spent > time * 2.0 + 1.0 && settled && !waits {
                // Something is in the way.
                self.stray();
                return Order::default();
            }
            match leg.how {
                How::Walk => {
                    let after = self.route.as_ref().and_then(|r| r.legs.get(self.next + 1));
                    // On to the next part without slowing down, but take off
                    // from the right place.
                    let goes_on = after.is_some_and(|l| matches!(l.how, How::Walk | How::Fall));
                    let room = if goes_on {
                        able.speed * dt
                    } else {
                        cell * 0.02
                    };
                    let low = leg.from.y.min(leg.to.y) - near;
                    if settled && feet.y < low {
                        self.stray();
                        return Order::default();
                    }
                    if away > room || !settled {
                        order.walk = to_x(leg.to.x);
                        return order;
                    }
                    self.done();
                }
                How::Fall => {
                    if settled && level && away <= cell {
                        self.done();
                        continue;
                    }
                    if settled && away <= cell * 0.05 && feet.y < leg.from.y - near {
                        self.stray();
                        return Order::default();
                    }
                    order.walk = to_x(leg.to.x);
                    return order;
                }
                How::Jump(speed) => {
                    if !self.begun {
                        if !settled {
                            return order;
                        }
                        self.begun = true;
                        order.jump = speed;
                    } else if settled && self.spent > dt * 2.5 {
                        if level && away <= cell {
                            self.done();
                            continue;
                        }
                        if level
                            && let Some(leg) = self.route.as_mut().map(|r| &mut r.legs[self.next])
                        {
                            // A little short of it; it walks the rest.
                            leg.how = How::Walk;
                            leg.from = feet;
                            leg.time = away / able.speed;
                            self.spent = 0.0;
                            self.begun = false;
                            continue;
                        }
                        self.stray();
                        return Order::default();
                    }
                    order.walk = to_x(leg.to.x);
                    return order;
                }
                How::Drop => {
                    order.walk = to_x(leg.to.x);
                    let falls = feet.y < leg.from.y - able.fit.height * 0.1;
                    if !falls && !self.begun {
                        order.drop = true;
                        return order;
                    }
                    self.begun = !now.on_ground;
                    if self.begun {
                        return order;
                    }
                    if !level {
                        self.stray();
                        return Order::default();
                    }
                    self.done();
                }
                How::Climb => {
                    let beside = leg.to.x != leg.from.x;
                    // A little above, so that its feet clear the edge.
                    let over = leg.to.y + able.fit.radius * 0.1;
                    if now.on_ground && level && away <= cell * 0.5 {
                        self.done();
                        continue;
                    }
                    let up = leg.to.y > leg.from.y;
                    let there = if beside {
                        // At its top it stands.
                        (now.on_ground && level)
                            || (feet.y - over).abs() < 1e-3 + able.climb * dt * 0.05
                    } else {
                        up && feet.y >= leg.to.y
                    };
                    if there && !beside {
                        if now.climbing {
                            self.done();
                            continue;
                        }
                        return order;
                    }
                    if there || (beside && away < (leg.to.x - leg.from.x).abs() - cell * 0.1) {
                        order.walk = to_x(leg.to.x);
                        return order;
                    }
                    // It may have been pushed around an edge.
                    if (leg.from.x - feet.x).abs() > cell * 0.3 {
                        order.walk = to_x(leg.from.x);
                    }
                    if !up && !now.climbing && feet.y < leg.from.y - near {
                        // Off the end of it: now it lands on what comes.
                        return order;
                    }
                    let target = if beside || up { over } else { f32::MIN };
                    order.climb = ((target - feet.y) / dt).clamp(-able.climb, able.climb);
                    return order;
                }
                How::Cross(link, waits) => {
                    if !self.begun {
                        if !settled {
                            return order;
                        }
                        self.begun = true;
                        self.spent = 0.0;
                        // What it finds from here would not lead over the link.
                        self.search = None;
                        self.crossing = Some(Crossing {
                            link,
                            from: leg.from.extend(0.0),
                            to: leg.to.extend(0.0),
                            waits,
                        });
                    }
                    let waits = self.crossing.is_some_and(|on| on.waits);
                    let near = if waits {
                        able.fit.radius.max(cell)
                    } else {
                        cell
                    };
                    if settled && level && away <= near {
                        self.crossing = None;
                        self.done();
                        continue;
                    }
                    if waits {
                        let off = |p: Vec2| p.distance(feet);
                        let shut = off(leg.from) <= able.fit.radius && !side.has(link);
                        let most = leg.from.distance(leg.to) + 4.0 * able.fit.height;
                        if shut || off(leg.from).min(off(leg.to)) > most {
                            self.stray();
                        }
                        return Order::default();
                    }
                    order.walk = to_x(leg.to.x);
                    return order;
                }
                How::Grab => {
                    if now.climbing && away <= cell * 0.05 {
                        self.done();
                        continue;
                    }
                    if feet.y < leg.from.y - near {
                        self.stray();
                        return Order::default();
                    }
                    order.walk = to_x(leg.to.x);
                    // Just enough to hold on.
                    order.climb = 1e-3;
                    return order;
                }
            }
        }
        order
    }

    /// It did not get where it meant to.
    fn stray(&mut self) {
        #[cfg(test)]
        {
            self.strays += 1;
        }
        self.astray = true;
        self.crossing = None;
        self.begun = false;
        self.spent = 0.0;
    }

    fn told<K: Copy>(&self, mover: &Mover<K>, cell: f32, order: Order, steers: bool) -> Told<K> {
        let Some(goal) = mover.goal else {
            return Told::idle(mover.id, steers);
        };
        let path = match &self.route {
            Some(route) if !self.arrived => {
                let left = route.legs.iter().skip(self.next);
                left.map(|l| l.to.extend(0.0)).collect()
            }
            _ => Vec::new(),
        };
        Told {
            id: mover.id,
            status: status(
                self.route.as_ref().map(|r| r.reached),
                self.lost,
                self.arrived,
                goal.distance(self.goal) > cell.max(mover.at.distance(goal) * 0.1),
            ),
            goal,
            path,
            velocity: Vec3::new(order.walk, order.climb, 0.0),
            jump: order.jump,
            drop: order.drop,
            crossing: self.crossing,
            steers,
        }
    }
}
