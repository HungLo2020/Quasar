//! Agents on their way through a world seen from the side.
use super::side::{Able, How, Leg, Side, SideRoute, strips};
use super::*;
use crate::physics::CharacterState;

/// What an agent in a world seen from the side is up to.
#[derive(Default)]
pub struct SideWalker {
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
    version: u64,
    /// What it could do then, as [`Able::key`].
    able: [u32; 12],
    asked: Option<u64>,
    lost: bool,
    /// It is not where the route says, so it needs another.
    astray: bool,
    arrived: bool,
    /// It was told to move, so it has to be told to stop.
    driven: bool,
    /// How often it did not get where it meant to.
    #[cfg(test)]
    strays: Vec<(Leg, Vec2)>,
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

impl Navigation {
    pub(super) fn walk_sides(
        &mut self,
        world: &mut World,
        movers: Vec<Mover>,
        settings: &NavigationSettings,
        jobs: &EngineJobs,
        dt: f32,
    ) {
        self.side_walkers
            .retain(|e, _| movers.binary_search_by_key(e, |m| m.entity).is_ok());
        let Some(ground) = self.ground.clone() else {
            return;
        };
        let mut used = Vec::new();
        for mover in movers {
            let Some(character) = world.get::<Character>(mover.entity) else {
                continue;
            };
            let able = able(
                &mover.agent,
                mover.fit,
                self.pull * character.gravity,
                self.step,
            );
            let key = able.key();
            used.push(key);
            let strips = strips(&*ground, &able.fit, settings.cell_size);
            let make = || Arc::new(Side::new(ground.clone(), able, strips));
            let side = self.sides.entry(key).or_insert_with(make);
            if side.strips() != strips {
                *side = make();
            }
            let state = world.get::<CharacterState>(mover.entity);
            let state = state.copied().unwrap_or_default();
            let lift = match &self.watch {
                Some(Watch::Two(watch)) => watch.lifts.get(&mover.entity).copied(),
                _ => None,
            };
            let lift = lift.unwrap_or(mover.fit.height / 2.0);
            let now = Now {
                feet: mover.at.truncate() - Vec2::Y * lift,
                on_ground: state.on_ground,
                climbing: state.climbing,
            };
            let walker = self.side_walkers.entry(mover.entity).or_default();
            walker.take_route(&mover, side, &now, self.tick, settings);
            walker.look_for_route(&mover, side, &now, self.tick, self.version, settings, jobs);
            let order = walker.follow(&mover, &able, side.cell, &now, dt);
            let state = walker.state(&mover, order);
            if let Some(mut old) = world.get_mut::<AgentState>(mover.entity) {
                old.set_if_neq(state);
            }
            if mover.goal.is_none() && !walker.driven {
                continue;
            }
            walker.driven = mover.goal.is_some();
            if let Some(mut character) = world.get_mut::<Character>(mover.entity) {
                let told = Character {
                    walk: Vec3::X * order.walk,
                    jump: if order.jump > 0.0 {
                        order.jump
                    } else {
                        character.jump
                    },
                    drop: order.drop,
                    climb: order.climb,
                    ..*character
                };
                character.set_if_neq(told);
            }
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
        mover: &Mover,
        side: &Side,
        now: &Now,
        tick: u64,
        settings: &NavigationSettings,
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
        self.version = search.version;
        self.able = side.able.key();
        self.lost = route.is_none();
        self.astray = false;
        self.next = 0;
        self.spent = 0.0;
        self.arrived &= goal.distance(search.goal) <= mover.agent.stop_distance;
        let Some(route) = &route else {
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
        self.route = Some(route.clone());
    }

    #[expect(clippy::too_many_arguments)]
    fn look_for_route(
        &mut self,
        mover: &Mover,
        side: &Arc<Side>,
        now: &Now,
        tick: u64,
        version: u64,
        settings: &NavigationSettings,
        jobs: &EngineJobs,
    ) {
        let Some(goal) = mover.goal else {
            *self = Self {
                driven: self.driven,
                #[cfg(test)]
                strays: std::mem::take(&mut self.strays),
                ..Self::default()
            };
            return;
        };
        if self.search.is_some() || !self.free(now) {
            return;
        }
        let every = u64::from(settings.every_ticks.max(1));
        let since = self.asked.map_or(u64::MAX, |asked| tick - asked);
        let moved = goal.distance(self.goal);
        let wanted = match &self.route {
            None => true,
            Some(route) => {
                let away = mover.at.distance(goal);
                let rests = self.arrived && route.reached;
                let far = if rests {
                    if away <= mover.agent.stop_distance + side.cell {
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
                    || (!rests && self.version != version)
            }
        };
        // Looking for what can't be reached takes longest.
        let hopeless = self.lost || self.route.as_ref().is_some_and(|r| !r.reached);
        let wait = if hopeless && self.version == version {
            every * 4
        } else {
            every
        };
        if !wanted || since < wait {
            return;
        }
        self.asked = Some(tick);
        let (from, hangs) = (now.feet, now.climbing);
        let (most, side) = (settings.search_limit as usize / 4, side.clone());
        let to = goal.truncate();
        let job = jobs.spawn(move |_| Ok::<_, JobError>(side.route(from, to, hangs, most)));
        if jobs.is_manual() {
            jobs.run_all();
        }
        // When the pool is full it tries again later.
        self.search = job.ok().map(|job| Search {
            job,
            since: tick,
            version,
            goal,
        });
    }

    fn done(&mut self) {
        self.next += 1;
        self.spent = 0.0;
        self.begun = false;
    }

    /// What to do this tick to get on.
    fn follow(&mut self, mover: &Mover, able: &Able, cell: f32, now: &Now, dt: f32) -> Order {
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
        let stays = goal.distance(self.goal) <= mover.agent.stop_distance.max(cell);
        let stop = if route.reached && stays {
            mover.agent.stop_distance.max(0.0)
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
            if self.spent > leg.time * 2.0 + 1.0 && settled {
                // Something is in the way.
                self.stray(feet);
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
                        self.stray(feet);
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
                        self.stray(feet);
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
                        self.stray(feet);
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
                        self.stray(feet);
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
                How::Grab => {
                    if now.climbing && away <= cell * 0.05 {
                        self.done();
                        continue;
                    }
                    if feet.y < leg.from.y - near {
                        self.stray(feet);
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

    fn stray(&mut self, feet: Vec2) {
        #[cfg(test)]
        self.strays.extend(self.leg().map(|l| (*l, feet)));
        #[cfg(not(test))]
        let _ = feet;
        self.astray = true;
        self.begun = false;
        self.spent = 0.0;
    }

    fn state(&self, mover: &Mover, order: Order) -> AgentState {
        let Some(goal) = mover.goal else {
            return AgentState::default();
        };
        let status = match &self.route {
            None if self.lost => AgentStatus::Unreachable,
            None => AgentStatus::Searching,
            Some(route) if !route.reached => AgentStatus::Unreachable,
            Some(_) if self.arrived => AgentStatus::Arrived,
            Some(_) => AgentStatus::Moving,
        };
        let path = match &self.route {
            Some(route) if !self.arrived => {
                let left = route.legs.iter().skip(self.next);
                left.map(|l| l.to.extend(0.0)).collect()
            }
            _ => Vec::new(),
        };
        AgentState {
            status,
            goal,
            path,
            velocity: Vec3::new(order.walk, order.climb, 0.0),
        }
    }
}

#[cfg(all(test, feature = "tilemap"))]
mod tests {
    use super::*;
    use crate::physics::{Collider, PhysicsPlugin};
    use crate::tilemap::TileMap;
    use quasar_components::{AssetRoot, ComponentsPlugin};
    use std::time::Duration;

    const SIZE: [usize; 2] = [48, 32];

    /// `#` stone, `-` a platform, `H` a ladder.
    fn game(rows: &[String]) -> (App, Entity) {
        let (wide, high) = (rows[0].len(), rows.len());
        let number = |b| "#-H".find(char::from(b)).map_or(0, |i| i + 1);
        let cells: Vec<usize> = rows.iter().flat_map(|r| r.bytes()).map(number).collect();
        let is = |name: &str| serde_json::json!({"properties": [{"name": name, "type": "bool", "value": true}]});
        let map = serde_json::json!({
            "quasar_version": 1, "tile_width": 8, "tile_height": 8, "infinite": true,
            "width": wide, "height": high,
            "tilesets": [{
                "first_gid": 1, "name": "t", "image": "t.png", "image_width": 24,
                "image_height": 8, "tile_width": 8, "tile_height": 8, "columns": 3,
                "tile_count": 3,
                "tiles": {"0": is("solid"), "1": is("platform"), "2": is("climb")}
            }],
            "layers": [{"id": 1, "name": "l", "content": {"kind": "tiles", "chunks":
                [{"x": 0, "y": 0, "width": wide, "height": high, "cells": cells}]}}]
        });
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("m.tilemap.json"), map.to_string()).unwrap();
        let mut app = App::new();
        app.insert_resource(AssetRoot(folder.path().into()));
        app.add_plugins((
            ComponentsPlugin::default(),
            PhysicsPlugin::two_d(),
            NavigationPlugin,
        ));
        app.insert_resource(NavigationSettings {
            fixed_delay: 1,
            ..Default::default()
        });
        let map = (TileMap::new("m.tilemap.json"), Collider::default());
        let map = app.world_mut().spawn(map).id();
        // Nobody looks at the world before there is an agent.
        app.world_mut().spawn(Agent::default());
        app.startup();
        for _ in 0..3 {
            tick(&mut app);
        }
        (app, map)
    }

    fn tick(app: &mut App) {
        app.frame(Duration::from_millis(50));
    }

    #[derive(Clone, Copy)]
    struct Kind {
        radius: f32,
        height: f32,
        speed: f32,
        jump: f32,
        climb: f32,
    }

    fn spawn(app: &mut App, kind: Kind, feet: Vec2, to: Vec2) -> Entity {
        let mut agent = Agent {
            radius: kind.radius,
            height: kind.height,
            speed: kind.speed,
            jump: kind.jump,
            climb: kind.climb,
            max_drop: 12.0,
            stop_distance: 0.1,
            ..Default::default()
        };
        agent.go_to(to.extend(0.0));
        app.world_mut()
            .spawn((
                agent,
                Character::default(),
                // They don't bump into each other here.
                Collider::capsule(kind.radius, kind.height)
                    .in_layer("agent")
                    .ignoring("agent"),
                Transform::from_xyz(feet.x, feet.y + kind.height / 2.0, 0.0),
            ))
            .id()
    }

    /// Numbers that are the same in every run.
    struct Dice(u32);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 >> 8) as usize % sides
        }
    }

    fn cave(dice: &mut Dice) -> Vec<String> {
        let [wide, high] = SIZE;
        let mut tiles = vec![vec![b'.'; wide]; high];
        for _ in 0..34 {
            let (x, y) = (dice.roll(wide), dice.roll(high));
            let (w, h) = (1 + dice.roll(8), 1 + dice.roll(3));
            let what = if dice.roll(4) == 0 { b'-' } else { b'#' };
            let h = if what == b'-' { 1 } else { h };
            for row in tiles.iter_mut().skip(y).take(h) {
                for tile in row.iter_mut().skip(x).take(w) {
                    *tile = what;
                }
            }
        }
        for _ in 0..4 {
            let (x, y, h) = (dice.roll(wide), dice.roll(high), 3 + dice.roll(9));
            for row in tiles.iter_mut().skip(y).take(h) {
                row[x] = b'H';
            }
        }
        for row in &mut tiles {
            row[0] = b'#';
            row[wide - 1] = b'#';
        }
        tiles[high - 1].fill(b'#');
        tiles
            .into_iter()
            .map(|r| String::from_utf8(r).unwrap())
            .collect()
    }

    /// Sends agents of several kinds to and fro in worlds nobody made for
    /// them. Whatever they plan has to work out.
    #[test]
    fn what_is_planned_can_be_done() {
        let kinds = [
            // The usual one, a small quick one and a large slow one.
            Kind {
                radius: 0.4,
                height: 1.8,
                speed: 5.0,
                jump: 9.0,
                climb: 3.0,
            },
            Kind {
                radius: 0.3,
                height: 0.6,
                speed: 8.0,
                jump: 11.0,
                climb: 0.0,
            },
            Kind {
                radius: 0.9,
                height: 2.7,
                speed: 2.5,
                jump: 7.0,
                climb: 0.0,
            },
        ];
        let mut dice = Dice(7);
        let (mut arrived, mut legs, mut bad) = (0, [0; 6], Vec::new());
        for world in 0..5 {
            let rows = cave(&mut dice);
            let (mut app, _) = game(&rows);
            let mut agents = Vec::new();
            for (k, kind) in kinds.iter().enumerate() {
                for _ in 0..12 {
                    let mut place = || {
                        Vec2::new(
                            1.5 + dice.roll(SIZE[0] - 3) as f32,
                            -0.5 - dice.roll(SIZE[1] - 1) as f32,
                        )
                    };
                    let (from, to) = (place(), place());
                    let navigation = app.world().resource::<Navigation>();
                    let ground = navigation.ground.clone();
                    let agent = Agent {
                        radius: kind.radius,
                        height: kind.height,
                        speed: kind.speed,
                        jump: kind.jump,
                        climb: kind.climb,
                        max_drop: 12.0,
                        ..Default::default()
                    };
                    let side = |ground: Arc<dyn Ground>| {
                        let able = able(&agent, fit(&agent, [u32::MAX; 2]), 9.81, 1.0 / 60.0);
                        let strips = strips(&*ground, &able.fit, 0.0);
                        Side::new(ground, able, strips)
                    };
                    let route = ground.and_then(|g| side(g).route(from, to, false, 50_000));
                    let Some(route) = route.filter(|r| r.reached && !r.legs.is_empty()) else {
                        continue;
                    };
                    for leg in &route.legs {
                        legs[match leg.how {
                            How::Walk => 0,
                            How::Fall => 1,
                            How::Drop => 2,
                            How::Jump(_) => 3,
                            How::Climb => 4,
                            How::Grab => 5,
                        }] += 1;
                    }
                    let time: f32 = route.legs.iter().map(|l| l.time).sum();
                    let agent = spawn(&mut app, *kind, route.start + Vec2::Y * 0.02, to);
                    agents.push((agent, k, time, route));
                }
            }
            let longest = agents.iter().map(|a| a.2).fold(0.0, f32::max);
            for _ in 0..((longest * 1.5 + 3.0) * 20.0) as u32 {
                tick(&mut app);
            }
            for (agent, kind, time, route) in agents {
                let state = app.world().get::<AgentState>(agent).unwrap();
                let navigation = app.world().resource::<Navigation>();
                let strays = &navigation.side_walkers[&agent].strays;
                if state.status == AgentStatus::Arrived && strays.is_empty() {
                    arrived += 1;
                    continue;
                }
                let at = app.world().get::<Transform>(agent).unwrap().translation;
                bad.push(format!(
                    "world {world} kind {kind}: {:?} at {at} after {time} s, went astray {:?}\n   {:?}",
                    state.status, strays.first(), route.legs,
                ));
            }
        }
        assert!(
            bad.is_empty(),
            "{arrived} went well, these did not:\n{}",
            bad.join("\n")
        );
        assert!(
            arrived > 40 && legs[..4].iter().all(|l| *l > 0),
            "{arrived} {legs:?}"
        );
    }
}
