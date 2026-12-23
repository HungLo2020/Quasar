//! Server-side lag compensation: a short history of hitboxes so hit checks
//! run against the world as the shooter saw it.
//!
//! The server [`record`](HitboxHistory::record)s every target's box each
//! tick. A client sees other players interpolated some time in the past
//! (its interpolation delay plus half its round trip), so its shot command
//! says which (fractional) server tick it was looking at. The server
//! [`raycast`](HitboxHistory::raycast)s against the boxes at that time,
//! interpolated between the two recorded ticks around it and clamped to
//! the allowed rewind window.
use std::collections::VecDeque;

use quasar_math::Vec3;

/// An axis-aligned box belonging to `key` (an entity, or an entity's limb).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hitbox<K> {
    /// Owner of the box.
    pub key: K,
    /// Minimum corner.
    pub min: Vec3,
    /// Maximum corner.
    pub max: Vec3,
}

impl<K> Hitbox<K> {
    /// A box centred on `center` with half extents `half`.
    pub fn centered(key: K, center: Vec3, half: Vec3) -> Self {
        Self {
            key,
            min: center - half,
            max: center + half,
        }
    }

    /// Distance along `dir` (normalized) from `origin` to the box, if the
    /// ray hits it within `max_distance`.
    pub fn ray_distance(&self, origin: Vec3, dir: Vec3, max_distance: f32) -> Option<f32> {
        let mut near = 0.0f32;
        let mut far = max_distance;
        for axis in 0..3 {
            let (o, d, lo, hi) = (origin[axis], dir[axis], self.min[axis], self.max[axis]);
            if d.abs() < 1e-9 {
                if o < lo || o > hi {
                    return None;
                }
                continue;
            }
            let (mut t0, mut t1) = ((lo - o) / d, (hi - o) / d);
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            near = near.max(t0);
            far = far.min(t1);
            if near > far {
                return None;
            }
        }
        Some(near)
    }
}

/// A rewound hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RewindHit<K> {
    /// Owner of the box hit.
    pub key: K,
    /// Distance from the ray origin.
    pub distance: f32,
    /// Hit point.
    pub point: Vec3,
    /// The (clamped) server time the check ran at, in ticks.
    pub time: f64,
}

/// Recorded hitboxes for the last `capacity` ticks.
pub struct HitboxHistory<K> {
    frames: VecDeque<(u32, Vec<Hitbox<K>>)>,
    capacity: usize,
}

impl<K: Copy + PartialEq> HitboxHistory<K> {
    /// Keeps `capacity` ticks (the longest rewind allowed).
    pub fn new(capacity: usize) -> Self {
        Self {
            frames: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Records the boxes for `tick`. Ticks must increase.
    pub fn record(&mut self, tick: u32, boxes: Vec<Hitbox<K>>) {
        if let Some((last, _)) = self.frames.back() {
            assert!(tick > *last, "hitbox ticks must increase");
        }
        self.frames.push_back((tick, boxes));
        while self.frames.len() > self.capacity {
            self.frames.pop_front();
        }
    }

    /// The oldest and newest recorded ticks.
    pub fn window(&self) -> Option<(u32, u32)> {
        Some((self.frames.front()?.0, self.frames.back()?.0))
    }

    /// The boxes recorded for exactly `tick`.
    pub fn frame(&self, tick: u32) -> Option<&[Hitbox<K>]> {
        self.frames
            .iter()
            .find(|(t, _)| *t == tick)
            .map(|(_, b)| b.as_slice())
    }

    /// `time` (in ticks) clamped to the recorded window. `None` before the
    /// first record, and for a time that is no number: it may come from a
    /// client.
    pub fn clamp(&self, time: f64) -> Option<f64> {
        let (lo, hi) = self.window()?;
        (!time.is_nan()).then(|| time.clamp(lo as f64, hi as f64))
    }

    /// The boxes at `time` (in ticks, fractional), clamped to the window and
    /// interpolated between the recorded ticks around it. A box present in
    /// only one of the two ticks is taken from the nearer one.
    pub fn at(&self, time: f64) -> Option<Vec<Hitbox<K>>> {
        let time = self.clamp(time)?;
        let i = self.frames.partition_point(|(t, _)| (*t as f64) <= time);
        let (t0, a) = &self.frames[i.saturating_sub(1)];
        let Some((t1, b)) = self.frames.get(i) else {
            return Some(a.clone());
        };
        let f = ((time - *t0 as f64) / (*t1 - *t0) as f64) as f32;
        let is_first = f < 0.5;
        let (near, other) = if is_first { (a, b) } else { (b, a) };
        let between = |(i, n): (usize, &Hitbox<K>)| {
            // Mostly the boxes come in the same order in every tick.
            let same = other.get(i).filter(|o| o.key == n.key);
            let Some(o) = same.or_else(|| other.iter().find(|o| o.key == n.key)) else {
                return *n;
            };
            let (from, to) = if is_first { (n, o) } else { (o, n) };
            Hitbox {
                key: n.key,
                min: from.min.lerp(to.min, f),
                max: from.max.lerp(to.max, f),
            }
        };
        Some(near.iter().enumerate().map(between).collect())
    }

    /// The nearest box hit by a ray at `time`, skipping `ignore` (usually
    /// the shooter). `dir` need not be normalized.
    pub fn raycast(
        &self,
        time: f64,
        origin: Vec3,
        dir: Vec3,
        max_distance: f32,
        ignore: Option<K>,
    ) -> Option<RewindHit<K>> {
        let dir = dir.try_normalize().filter(|_| origin.is_finite())?;
        let clamped = self.clamp(time)?;
        self.at(clamped)?
            .iter()
            .filter(|b| Some(b.key) != ignore)
            .filter_map(|b| Some((b.key, b.ray_distance(origin, dir, max_distance)?)))
            .min_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(key, distance)| RewindHit {
                key,
                distance,
                point: origin + dir * distance,
                time: clamped,
            })
    }
}

/// The server time (in ticks) a client was looking at when it acted:
/// `server_tick` at the moment its command was stamped, minus its
/// interpolation delay. Clients usually stamp commands with this value
/// themselves; servers can recompute it from the round trip as a check.
pub fn view_time(client_estimate_of_server_tick: f64, interpolation_delay_ticks: f64) -> f64 {
    client_estimate_of_server_tick - interpolation_delay_ticks
}
