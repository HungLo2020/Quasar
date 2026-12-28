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
use crate::floats::{FloatsPlugin, Lying};
use quasar_components::{GlobalTransform, InLevel, OriginAppExt, Origins, Wind};
use quasar_ecs::prelude::*;
// What the `SystemParam` derive writes paths with.
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::system::SystemParam;
use quasar_math::{DVec3, Vec3};
use quasar_runtime::{App, Clock, Plugin, PreTick};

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

/// Finds the surface of every water in a world that doesn't run.
#[cfg(feature = "navigation")]
pub(crate) fn make_ready(world: &mut World) {
    if world.contains_resource::<Wind>() && world.contains_resource::<Clock>() {
        let _ = world.run_system_cached(flow);
    }
}

/// Moves the waves on.
#[allow(clippy::type_complexity)]
pub(crate) fn flow(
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

/// The water that something can be in.
#[derive(SystemParam)]
pub(crate) struct Pools<'w, 's> {
    waters: Query<'w, 's, (&'static Water, &'static WaterNow, &'static InLevel)>,
}

impl Pools<'_, '_> {
    pub fn is_empty(&self) -> bool {
        self.waters.is_empty()
    }

    /// Puts something into the water it is in most, if that is deeper than
    /// what it is in.
    pub fn soak(&self, level: InLevel, lying: &Lying, now: &mut InLiquid) {
        for (water, surface, _) in self.waters.iter().filter(|(.., l)| **l == level) {
            let Lying { middle, turn, half } = *lying;
            let Soaked { depth, flow, lever } = surface.surface.soak(middle, turn, half);
            if depth > now.depth {
                *now = InLiquid {
                    liquid: water.kind.clone(),
                    depth,
                    density: water.density,
                    drag: water.drag,
                    flow,
                    lever,
                };
            }
        }
    }
}

/// The systems of [`WaterPlugin`], in `PreTick`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WaterSystems;

/// Runs [`Water`]. The 3D physics and the standard render plugin add it.
pub struct WaterPlugin;

impl Plugin for WaterPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Wind>()
            .add_plugins(FloatsPlugin)
            .follow_origin(|now: &mut WaterNow, by| now.surface.shift(by))
            .add_systems(PreTick, flow.in_set(WaterSystems));
    }
}
