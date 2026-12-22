//! Seas, lakes and rivers in a running game: [`WaterPlugin`] moves the waves
//! of every [`Water`] and tells what [`Floats`] how deep it is in. The
//! physics plugin lifts and carries it, and the standard renderer draws the
//! very same waves.
//!
//! ```
//! use quasar_components::Transform;
//! use quasar_math::Vec3;
//! use quasar_runtime::prelude::*;
//! use quasar_systems::water::{Water, WaterPlugin, Waters};
//!
//! /// Whether the hero's head is under water.
//! fn drown(waters: Waters, heroes: Query<&Transform>) {
//!     for hero in &heroes {
//!         let head = hero.translation + Vec3::Y * 0.8;
//!         if waters.depth(head) > 0.0 {
//!             println!("blub");
//!         }
//!     }
//! }
//! let mut app = App::new();
//! app.add_plugins(WaterPlugin).add_systems(FixedTick, drown);
//! app.world_mut().spawn((Water::sea(), Transform::default()));
//! ```
use quasar_components::physics::{Collider, ColliderShape};
use quasar_components::{GlobalTransform, InLevel, OriginAppExt, Origins, Wind};
use quasar_ecs::prelude::*;
// What the `SystemParam` derive writes paths with.
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::system::SystemParam;
use quasar_math::{DVec3, Quat, Vec3};
use quasar_runtime::{App, Clock, Plugin, PreTick};
use std::collections::BTreeSet;
use std::sync::Arc;

pub use quasar_components::{Floats, InLiquid, LiquidTouched, Water, WaterQuality};

/// Each wave: how long and high it is next to the longest and to all of
/// them, and how far it turns from the direction, in radians.
const WAVES: [[f32; 3]; 4] = [
    [1.0, 0.5, 0.0],
    [0.62, 0.26, 0.55],
    [0.37, 0.16, -0.7],
    [0.21, 0.08, 1.3],
];
/// How high waves are on average, before this is taken away.
const MEAN: f32 = 0.9316;
/// How far apart the points of a river are, next to its width.
const RIVER_STEP: f32 = 0.35;

/// A point in the middle of a river.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiverPoint {
    /// From the water's entity.
    pub at: Vec3,
    pub width: f32,
    /// The way it flows there, flat, one unit long.
    pub along: Vec3,
}

/// The surface of a [`Water`] at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct WaterSurface {
    pub place: Vec3,
    /// Half the size of a lake; 0 has no end.
    pub half: [f32; 2],
    pub river: Arc<[RiverPoint]>,
    pub depth: f32,
    /// Units a second, along a river.
    pub flow: f32,
    /// The way still water flows.
    pub direction: [f32; 2],
    /// Of each wave: its way along X and Z times how many radians a unit is,
    /// how high it is, and how far it has gone.
    pub waves: [[f32; 4]; 4],
}

impl WaterSurface {
    /// The surface after `time` seconds.
    pub fn new(water: &Water, place: Vec3, wind: [f32; 2], time: f64) -> Self {
        let mut surface = Self {
            place,
            half: water.size.map(|s| s.max(0.0) / 2.0),
            river: river(&water.points),
            depth: water.depth,
            flow: 0.0,
            direction: [1.0, 0.0],
            waves: [[0.0; 4]; 4],
        };
        surface.go_on(water, place, wind, time, DVec3::ZERO);
        surface
    }

    /// The same water at another time. `origin` is where the zero of its
    /// level is in the world, so that waves stay where they are when that
    /// moves.
    pub fn go_on(&mut self, water: &Water, place: Vec3, wind: [f32; 2], time: f64, origin: DVec3) {
        let direction = water.direction.to_radians();
        self.place = place;
        self.flow = water.flow;
        self.direction = [direction.cos(), direction.sin()];
        let blows = wind[0].hypot(wind[1]);
        let height = (water.waves + water.wind * blows).max(0.0);
        let longest = water.wave_length.max(0.01);
        for (wave, [length, part, turn]) in self.waves.iter_mut().zip(WAVES) {
            let k = std::f32::consts::TAU / (longest * length);
            let way = direction + turn;
            // Long waves are faster than short ones.
            let speed = f64::from((9.81 * k).sqrt() * water.wave_speed);
            let (x, z) = (way.cos() * k, way.sin() * k);
            let ahead = f64::from(x) * origin.x + f64::from(z) * origin.z;
            let gone = (speed * time - ahead).rem_euclid(std::f64::consts::TAU);
            // No steeper than waves can be.
            let height = (height * part).min(0.35 / k);
            *wave = [x, z, height, gone as f32];
        }
    }

    /// All numbers of its level got smaller by `by`.
    fn shift(&mut self, by: Vec3) {
        self.place -= by;
        for [kx, kz, _, gone] in &mut self.waves {
            let ahead = f64::from(*kx) * f64::from(by.x) + f64::from(*kz) * f64::from(by.z);
            *gone = (f64::from(*gone) - ahead).rem_euclid(std::f64::consts::TAU) as f32;
        }
    }

    /// How much higher than still water it is at a place, and how that
    /// rises along X and Z.
    pub fn wave(&self, x: f32, z: f32) -> [f32; 3] {
        let mut out = [0.0; 3];
        for [kx, kz, height, gone] in self.waves {
            // Whole turns are taken away first: far from the middle of the
            // world, little of a sine is left.
            let angle = f64::from(kx) * f64::from(x) + f64::from(kz) * f64::from(z);
            let angle = angle.rem_euclid(std::f64::consts::TAU) as f32 - gone;
            let crest = 2.0 * (angle.sin() - 1.0).exp();
            out[0] += height * (crest - MEAN);
            out[1] += height * crest * angle.cos() * kx;
            out[2] += height * crest * angle.cos() * kz;
        }
        out
    }

    /// How high still water is at a place and how fast it flows there, if
    /// there is any.
    pub fn still(&self, x: f32, z: f32) -> Option<(f32, Vec3)> {
        if self.river.is_empty() {
            let inside = |at: f32, half: f32| half <= 0.0 || at.abs() <= half;
            let flow = Vec3::new(self.direction[0], 0.0, self.direction[1]) * self.flow;
            return (inside(x - self.place.x, self.half[0])
                && inside(z - self.place.z, self.half[1]))
            .then_some((self.place.y, flow));
        }
        let p = Vec3::new(x, 0.0, z) - self.place;
        let mut best: Option<(f32, f32, Vec3)> = None;
        for pair in self.river.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
            let (from, way) = (flat(p - a.at), flat(b.at - a.at));
            let t = (from.dot(way) / way.length_squared().max(1e-9)).clamp(0.0, 1.0);
            let half = (a.width + (b.width - a.width) * t) / 2.0;
            let away = (from - way * t).length() / half.max(1e-6);
            if away <= 1.0 && best.is_none_or(|(least, ..)| away < least) {
                let slope = (b.at - a.at).normalize_or(a.along);
                // Slower at the banks.
                let flow = slope * self.flow * (1.0 - 0.6 * away * away);
                best = Some((away, a.at.y + (b.at.y - a.at.y) * t, flow));
            }
        }
        best.map(|(_, y, flow)| (self.place.y + y, flow))
    }

    /// How far under the surface a point is; nothing where there is no water
    /// above it.
    pub fn depth(&self, p: Vec3) -> f32 {
        let Some((level, _)) = self.still(p.x, p.z) else {
            return 0.0;
        };
        let deep = level + self.wave(p.x, p.z)[0] - p.y;
        if self.depth > 0.0 && level - p.y > self.depth {
            return 0.0;
        }
        deep.max(0.0)
    }
}

/// A smooth way through some points.
fn river(points: &[[f32; 4]]) -> Arc<[RiverPoint]> {
    if points.len() < 2 || points.iter().flatten().any(|v| !v.is_finite()) {
        return Arc::new([]);
    }
    let point = |i: isize| points[i.clamp(0, points.len() as isize - 1) as usize];
    let mut all = Vec::new();
    for i in 0..points.len() as isize - 1 {
        let [a, b, c, d] = [point(i - 1), point(i), point(i + 1), point(i + 2)];
        let long = (0..3).map(|k| (c[k] - b[k]).powi(2)).sum::<f32>().sqrt();
        let width = b[3].min(c[3]).max(0.1);
        let steps = (long / (width * RIVER_STEP)).ceil().clamp(1.0, 256.0) as usize;
        for s in 0..steps {
            let t = s as f32 / steps as f32;
            let curve = |k: usize| {
                let (p0, p1, p2, p3) = (a[k], b[k], c[k], d[k]);
                0.5 * (2.0 * p1
                    + (p2 - p0) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                    + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t * t * t)
            };
            // Straight down between two heights, so that it never flows up.
            let y = b[1] + (c[1] - b[1]) * t;
            all.push((Vec3::new(curve(0), y, curve(2)), b[3] + (c[3] - b[3]) * t));
        }
    }
    let last = points[points.len() - 1];
    all.push((Vec3::new(last[0], last[1], last[2]), last[3]));
    (0..all.len())
        .map(|i| {
            let (from, to) = (
                all[i.saturating_sub(1)].0,
                all[(i + 1).min(all.len() - 1)].0,
            );
            let way = Vec3::new(to.x - from.x, 0.0, to.z - from.z);
            RiverPoint {
                at: all[i].0,
                width: all[i].1.max(0.0),
                along: way.normalize_or(Vec3::X),
            }
        })
        .collect()
}

/// The surface of the [`Water`] on the same entity in this tick.
#[derive(Component)]
pub struct WaterNow {
    pub surface: WaterSurface,
}

/// Every [`Water`] there is, to ask from a system.
#[derive(SystemParam)]
pub struct Waters<'w, 's> {
    waters: Query<'w, 's, (Entity, &'static WaterNow, &'static InLevel)>,
}

impl Waters<'_, '_> {
    /// The water in one level. Asked directly, `Waters` is about the main
    /// one.
    pub fn level(&self, level: InLevel) -> LevelWaters<'_> {
        LevelWaters { all: self, level }
    }

    /// See [`LevelWaters::depth`].
    pub fn depth(&self, point: Vec3) -> f32 {
        self.level(InLevel::MAIN).depth(point)
    }

    /// See [`LevelWaters::surface`].
    pub fn surface(&self, x: f32, z: f32) -> Option<(f32, Entity)> {
        self.level(InLevel::MAIN).surface(x, z)
    }
}

/// The [`Waters`] of one [level](quasar_components::Level).
#[derive(Clone, Copy)]
pub struct LevelWaters<'a> {
    all: &'a Waters<'a, 'a>,
    level: InLevel,
}

impl LevelWaters<'_> {
    fn iter(&self) -> impl Iterator<Item = (Entity, &WaterSurface)> {
        let here = self.all.waters.iter();
        here.filter(|(.., level)| **level == self.level)
            .map(|(entity, now, _)| (entity, &now.surface))
    }

    /// How far under water a point is; 0 is in the air.
    pub fn depth(&self, point: Vec3) -> f32 {
        let depths = self.iter().map(|(_, surface)| surface.depth(point));
        depths.fold(0.0, f32::max)
    }

    /// The height of the water at a place, with its waves, and which water
    /// it is; the highest of several.
    pub fn surface(&self, x: f32, z: f32) -> Option<(f32, Entity)> {
        let heights = self.iter().filter_map(|(entity, surface)| {
            let (level, _) = surface.still(x, z)?;
            Some((level + surface.wave(x, z)[0], entity))
        });
        heights.max_by(|a, b| a.0.total_cmp(&b.0))
    }
}

/// Moves the waves on.
#[allow(clippy::type_complexity)]
fn flow(
    clock: Res<Clock>,
    wind: Res<Wind>,
    origins: Option<Res<Origins>>,
    mut waters: Query<(
        Entity,
        Ref<Water>,
        &GlobalTransform,
        &InLevel,
        Option<&mut WaterNow>,
    )>,
    orphans: Query<Entity, (With<WaterNow>, Without<Water>)>,
    mut commands: Commands,
) {
    for entity in &orphans {
        commands.entity(entity).remove::<WaterNow>();
    }
    let time = clock.elapsed().as_secs_f64();
    for (entity, water, place, level, now) in &mut waters {
        let origin = origins.as_ref().map_or(DVec3::ZERO, |o| o.of(*level));
        let (place, wind) = (place.translation(), wind.level(*level));
        match now {
            Some(mut now) if !water.is_changed() => {
                now.surface.go_on(&water, place, wind, time, origin);
            }
            _ => {
                let mut surface = WaterSurface::new(&water, place, wind, time);
                surface.go_on(&water, place, wind, time, origin);
                commands.entity(entity).insert(WaterNow { surface });
            }
        }
    }
}

/// How something lies in the world: its middle, which way it is turned, and
/// half its size.
fn lies(
    floats: &Floats,
    place: &GlobalTransform,
    collider: Option<&Collider>,
) -> (Vec3, Quat, Vec3) {
    let (scale, turn, at) = place.0.to_scale_rotation_translation();
    let middle = collider.map_or(at, |c| place.0.transform_point3(Vec3::from_array(c.offset)));
    let auto = ColliderShape::Auto;
    let size = match (floats.size, collider.map_or(&auto, |c| &c.shape)) {
        ([w, h], _) if w > 0.0 && h > 0.0 => return (at, turn, Vec3::new(w, h, w) / 2.0),
        (_, ColliderShape::Box { size }) => Vec3::from_array(*size),
        (_, ColliderShape::Sphere { radius }) => Vec3::splat(radius * 2.0),
        (_, ColliderShape::Capsule { radius, height })
        | (_, ColliderShape::Cylinder { radius, height }) => {
            Vec3::new(radius * 2.0, *height, radius * 2.0)
        }
        (_, ColliderShape::Auto) => Vec3::ONE,
    };
    (middle, turn, size * scale.abs() / 2.0)
}

/// Tells what floats how deep it is in.
#[allow(clippy::type_complexity)]
fn soak(
    waters: Query<(&Water, &WaterNow, &InLevel)>,
    mut things: Query<(
        Entity,
        &Floats,
        &mut InLiquid,
        &GlobalTransform,
        &InLevel,
        Option<&Collider>,
    )>,
    mut wet: Local<BTreeSet<Entity>>,
    mut touched: MessageWriter<LiquidTouched>,
) {
    if waters.is_empty() && wet.is_empty() {
        return;
    }
    for (entity, floats, mut state, place, level, collider) in &mut things {
        let (middle, turn, half) = lies(floats, place, collider);
        let mut now = InLiquid::default();
        for (water, surface, _) in waters.iter().filter(|(.., l)| *l == level) {
            let surface = &surface.surface;
            // Most things are nowhere near.
            let reach = half.length() + 2.0 * surface.waves.iter().map(|w| w[2]).sum::<f32>();
            if surface.river.is_empty() && middle.y - reach > surface.place.y {
                continue;
            }
            // Eight points in it that each stand for an eighth of it.
            let mut sum = 0.0;
            let mut lever = Vec3::ZERO;
            let mut flow = Vec3::ZERO;
            let up = turn.inverse() * Vec3::Y;
            let high = (up.abs().dot(half) / 2.0).max(1e-4);
            for i in 0..8 {
                let side = |bit: usize| if i >> bit & 1 == 0 { -0.5 } else { 0.5 };
                let from = turn * (Vec3::new(side(0), side(1), side(2)) * half);
                let p = middle + from;
                let Some((level, flows)) = surface.still(p.x, p.z) else {
                    continue;
                };
                if surface.depth > 0.0 && level - p.y > surface.depth {
                    continue;
                }
                let deep = level + surface.wave(p.x, p.z)[0] - p.y;
                let part = ((deep + high) / (2.0 * high)).clamp(0.0, 1.0);
                sum += part;
                lever += from * part;
                flow += flows * part;
            }
            let depth = sum / 8.0;
            if depth > now.depth {
                now = InLiquid {
                    liquid: water.kind.clone(),
                    depth,
                    density: water.density,
                    drag: water.drag,
                    flow: flow / sum,
                    lever: lever / sum,
                };
            }
        }
        if now.depth < 0.02 {
            // A tile map may have put it into something else.
            if !wet.remove(&entity) {
                continue;
            }
            now = InLiquid::default();
        } else {
            wet.insert(entity);
        }
        if state.liquid != now.liquid {
            for (liquid, entered) in [(&state.liquid, false), (&now.liquid, true)] {
                if !liquid.is_empty() {
                    touched.write(LiquidTouched {
                        entity,
                        liquid: liquid.clone(),
                        entered,
                    });
                }
            }
        }
        state.set_if_neq(now);
    }
    wet.retain(|e| things.contains(*e));
}

/// The systems of [`WaterPlugin`], in `PreTick`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WaterSystems;

/// Runs [`Water`]. The 3D physics and the standard render plugin add it.
pub struct WaterPlugin;

#[derive(Resource)]
struct Added;

impl WaterPlugin {
    /// Adds it, unless the app has it already.
    pub fn ensure(app: &mut App) {
        if !app.world().contains_resource::<Added>() {
            app.add_plugins(Self);
        }
    }
}

impl Plugin for WaterPlugin {
    fn build(&self, app: &mut App) {
        let systems = (flow, soak).chain().in_set(WaterSystems);
        #[cfg(feature = "tilemap")]
        let systems = systems.after(crate::tilemap::TileMapSystems);
        app.insert_resource(Added)
            .init_resource::<Wind>()
            .add_message::<LiquidTouched>()
            .follow_origin(|now: &mut WaterNow, by| now.surface.shift(by))
            .add_systems(PreTick, systems);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slopes_fit_the_waves_and_they_are_level_on_average() {
        let water = Water {
            waves: 0.5,
            ..Water::sea()
        };
        let surface = WaterSurface::new(&water, Vec3::ZERO, [0.0; 2], 1234.5);
        let mut sum = 0.0;
        for i in 0..4000 {
            let (x, z) = (i as f32 * 1.37, i as f32 * -0.83);
            let [y, dx, dz] = surface.wave(x, z);
            let e = 0.01;
            let near = |x: f32, z: f32| surface.wave(x, z)[0];
            assert!((dx - (near(x + e, z) - near(x - e, z)) / (2.0 * e)).abs() < 0.02);
            assert!((dz - (near(x, z + e) - near(x, z - e)) / (2.0 * e)).abs() < 0.02);
            sum += y;
        }
        assert!((sum / 4000.0f32).abs() < 0.02, "{}", sum / 4000.0);
    }

    #[test]
    fn rivers_run_down_along_their_points() {
        let points = vec![
            [0.0, 10.0, 0.0, 6.0],
            [40.0, 6.0, 0.0, 8.0],
            [60.0, 0.0, 30.0, 10.0],
        ];
        let water = Water::river(points, 2.0);
        let place = Vec3::new(100.0, 5.0, 0.0);
        let surface = WaterSurface::new(&water, place, [0.0; 2], 0.0);
        assert!(surface.river.windows(2).all(|p| p[1].at.y <= p[0].at.y));
        let (start, flow) = surface.still(100.5, 0.0).unwrap();
        assert!((start - 15.0).abs() < 0.2 && flow.x > 1.0 && flow.y < 0.0);
        assert!(surface.still(120.0, 0.0).is_some() && surface.still(120.0, 9.0).is_none());
        let (end, _) = surface.still(159.5, 29.0).unwrap();
        assert!((end - 5.0).abs() < 0.5, "{end}");
        assert_eq!(surface.depth(Vec3::new(120.0, -20.0, 0.0)), 0.0);
        assert!(surface.depth(Vec3::new(120.0, 11.0, 0.0)) > 1.0);
    }
}
