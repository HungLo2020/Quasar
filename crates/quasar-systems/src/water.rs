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

pub use quasar_components::{Floats, InLiquid, LiquidTouched, Water, WaterQuality};
pub use quasar_outdoors::{RiverPoint, Soaked, WaterSurface};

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
            let Soaked { depth, flow, lever } = surface.surface.soak(middle, turn, half);
            if depth > now.depth {
                now = InLiquid {
                    liquid: water.kind.clone(),
                    depth,
                    density: water.density,
                    drag: water.drag,
                    flow,
                    lever,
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

impl Plugin for WaterPlugin {
    fn build(&self, app: &mut App) {
        let systems = (flow, soak).chain().in_set(WaterSystems);
        #[cfg(feature = "tilemap")]
        let systems = systems.after(crate::tilemap::TileMapSystems);
        app.init_resource::<Wind>()
            .add_message::<LiquidTouched>()
            .follow_origin(|now: &mut WaterNow, by| now.surface.shift(by))
            .add_systems(PreTick, systems);
    }
}
