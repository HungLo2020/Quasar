//! What [`Floats`] in tiles and [`Water`](quasar_components::Water): one
//! system for both, so that a thing is in the deeper of them.
#[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
use crate::physics::Physics;
#[cfg(all(feature = "liquid", feature = "tilemap"))]
use crate::tilemap::liquid::{TilePools, flow_liquids};
#[cfg(feature = "water")]
use crate::water::{Pools, flow};
use quasar_components::physics::{Collider, ColliderShape};
use quasar_components::render::Shape;
use quasar_components::{Floats, GlobalTransform, InLevel, InLiquid, LiquidTouched, Mesh, Sprite};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_runtime::{App, Plugin, PreTick};
use std::collections::BTreeSet;

/// Something is not in what it is in less than this: a film on the ground
/// wets no feet.
const FILM: f32 = 0.02;

/// Tells what floats how deep it is in. The plugins for water and tile maps
/// add it.
pub(crate) struct FloatsPlugin;

impl Plugin for FloatsPlugin {
    fn build(&self, app: &mut App) {
        let system = IntoScheduleConfigs::into_configs(float);
        #[cfg(all(feature = "liquid", feature = "tilemap"))]
        let system = system.after(flow_liquids);
        #[cfg(feature = "water")]
        let system = system.after(flow).in_set(crate::water::WaterSystems);
        #[cfg(not(feature = "water"))]
        let system = system.in_set(crate::tilemap::TileMapSystems);
        app.add_message::<LiquidTouched>()
            .add_systems(PreTick, system);
    }
}

/// How something lies in the world.
pub(crate) struct Lying {
    pub middle: Vec3,
    #[cfg(feature = "water")]
    pub turn: quasar_math::Quat,
    /// Half its size.
    pub half: Vec3,
}

impl Lying {
    /// `solid` is the middle and half the size of the collider, from the
    /// entity and turned with it.
    fn new(
        floats: &Floats,
        place: &GlobalTransform,
        collider: Option<&Collider>,
        (mesh, sprite): (Option<&Mesh>, Option<&Sprite>),
        solid: impl FnOnce() -> Option<(Vec3, Vec3)>,
    ) -> Self {
        let (scale, turn, at) = place.0.to_scale_rotation_translation();
        let model = match (mesh.map(|m| &m.shape), collider.map(|c| &c.shape)) {
            (Some(Shape::Model(_)), Some(ColliderShape::Auto)) => solid(),
            _ => None,
        };
        let (middle, half) = if floats.size.iter().all(|s| *s > 0.0) {
            let [w, h] = floats.size;
            (at, Vec3::new(w, h, w) / 2.0)
        } else if let Some((middle, half)) = model {
            (at + turn * middle, half)
        } else {
            let size = match collider.map_or(&ColliderShape::Auto, |c| &c.shape) {
                ColliderShape::Box { size } => Vec3::from_array(*size),
                ColliderShape::Sphere { radius } => Vec3::splat(radius * 2.0),
                ColliderShape::Capsule { radius, height }
                | ColliderShape::Cylinder { radius, height } => {
                    Vec3::new(radius * 2.0, *height, radius * 2.0)
                }
                ColliderShape::Auto => match (mesh.map(|m| &m.shape), sprite) {
                    (Some(Shape::Plane), _) => Vec3::new(1.0, 0.0, 1.0),
                    (Some(Shape::Quad), _) => Vec3::new(1.0, 1.0, 0.0),
                    (None, Some(sprite)) => Vec3::new(sprite.size[0], sprite.size[1], 0.0),
                    _ => Vec3::ONE,
                },
            };
            let offset = collider.map_or(Vec3::ZERO, |c| Vec3::from_array(c.offset));
            (place.0.transform_point3(offset), size * scale.abs() / 2.0)
        };
        Self {
            middle,
            #[cfg(feature = "water")]
            turn,
            half,
        }
    }
}

#[allow(clippy::type_complexity)]
fn float(
    #[cfg(feature = "water")] pools: Pools,
    #[cfg(all(feature = "liquid", feature = "tilemap"))] tiles: TilePools,
    #[cfg(any(feature = "physics-2d", feature = "physics-3d"))] physics: Option<Res<Physics>>,
    mut things: Query<(
        Entity,
        &Floats,
        &mut InLiquid,
        &GlobalTransform,
        &InLevel,
        Option<&Collider>,
        (Option<&Mesh>, Option<&Sprite>),
    )>,
    mut wet: Local<BTreeSet<Entity>>,
    mut touched: MessageWriter<LiquidTouched>,
) {
    let dry = [
        #[cfg(feature = "water")]
        pools.is_empty(),
        #[cfg(all(feature = "liquid", feature = "tilemap"))]
        tiles.is_empty(),
    ];
    if dry.iter().all(|d| *d) && wet.is_empty() {
        return;
    }
    for (entity, floats, mut state, place, level, collider, drawn) in &mut things {
        let solid = || {
            #[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
            return physics.as_ref()?.level(*level)?.bounds(entity);
            #[cfg(not(any(feature = "physics-2d", feature = "physics-3d")))]
            None
        };
        let lying = Lying::new(floats, place, collider, drawn, solid);
        let mut now = InLiquid::default();
        #[cfg(feature = "water")]
        pools.soak(*level, &lying, &mut now);
        #[cfg(all(feature = "liquid", feature = "tilemap"))]
        tiles.soak(*level, &lying, &mut now);
        if now.depth < FILM {
            // A game may have put it into something of its own.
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
