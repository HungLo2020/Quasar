// Walking characters, shared by `dim2` and `dim3` like `world.rs`.

use super::large::Nearby;
use super::{ONE_WAY, PhysicsWorld, rapier, turned};
use rapier::control::{CharacterCollision, CharacterLength, KinematicCharacterController};
use rapier::dynamics::RigidBodyHandle;
use rapier::geometry::{Collider, ColliderHandle};
use rapier::math::{Pose, Vector};
use rapier::pipeline::{PhysicsWorld as RapierWorld, QueryFilter, QueryFilterFlags, QueryPipeline};

/// What a character wants and can do, for [`PhysicsWorld::walk`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Walker {
    /// Where to go, in world units a second.
    pub walk: Vector,
    /// Fall through [`ONE_WAY`] colliders, and let go of a ladder that it
    /// isn't climbing.
    pub drop: bool,
    /// How fast to climb the ladder it is at: up, or down when negative. It
    /// holds on until it jumps, drops, steps off or reaches the ground, and
    /// hangs still at 0.
    pub climb: f32,
    /// How fast to swim up, or down when negative, while it is in a
    /// [`liquid`](Self::liquid).
    pub swim: f32,
    /// How strongly the world's gravity pulls: 0 floats, 1 is normal.
    pub gravity: f32,
    /// The steepest slope it can walk up, in degrees.
    pub max_slope: f32,
    /// The highest step it can walk up.
    pub step_height: f32,
    /// How heavy it is when it pushes dynamic bodies; 0 doesn't push them.
    pub mass: f32,
    /// The liquid it is in.
    pub liquid: WalkLiquid,
}

impl Default for Walker {
    fn default() -> Self {
        Self {
            walk: Vector::ZERO,
            drop: false,
            climb: 0.0,
            swim: 0.0,
            gravity: 1.0,
            max_slope: 45.0,
            step_height: 0.3,
            mass: 70.0,
            liquid: WalkLiquid::default(),
        }
    }
}

/// What a liquid does to a [`Walker`]. The default is no liquid.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WalkLiquid {
    /// How much of its weight the liquid takes.
    pub lift: f32,
    /// How much it slows it.
    pub drag: f32,
    /// How much of it is under the surface, from 0 to 1.
    pub depth: f32,
    /// How fast the liquid flows, in world units a second.
    pub flow: Vector,
}

/// What a character carries from one step to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WalkState {
    pub on_ground: bool,
    /// It holds on to a ladder.
    pub climbing: bool,
    /// How fast it is rising, or falling when negative.
    pub rise: f32,
    /// Take off at this speed in the next step, which sets it back to 0.
    pub jump: f32,
    /// How fast what it stands on or climbs takes it along, in world units a
    /// second. In the air it goes on like that.
    pub carried: Vector,
    /// The body that takes it along, if that isn't a fixed one. In the air it
    /// is still the last one, until a liquid or having no weight takes over.
    pub carrier: Option<RigidBodyHandle>,
}

/// What a step of [`PhysicsWorld::walk`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Walked {
    /// How far it went by itself, without what carried it.
    pub moved: Vector,
    /// How far what carries it turned around the way up, in radians. The
    /// character itself is not turned: turn what it looks at, if you want.
    pub turned: f32,
    /// The ground it stood on and what it ran into, maybe more than once.
    pub touched: Vec<ColliderHandle>,
}

impl PhysicsWorld {
    /// Moves a character for one fixed step. Call it before each
    /// [`step_fixed`](Self::step_fixed), which then takes the character's
    /// body there.
    ///
    /// `collider` is the character: a collider, usually a capsule, on a body
    /// of the kind `KinematicPositionBased`. It slides along walls, walks up
    /// slopes and steps, stays on the ground when going down, rides on
    /// moving bodies and keeps their speed when it leaves them, lands on [`ONE_WAY`] colliders from above, climbs,
    /// swims and pushes dynamic bodies. Its collision groups apply.
    ///
    /// `is_ladder` picks the sensors that it can climb. Does nothing and
    /// returns `None` for a collider without such a body.
    ///
    /// ```
    /// # #[cfg(feature = "dim3")] {
    /// use quasar_physics::dim3::{PhysicsWorld, WalkState, Walker};
    /// use quasar_physics::rapier3d::prelude::*;
    ///
    /// let mut world = PhysicsWorld::default();
    /// world.insert_collider(ColliderBuilder::cuboid(10.0, 0.5, 10.0), None);
    /// let start = Vector::new(0.0, 1.5, 0.0);
    /// let body = world.insert_body(RigidBodyBuilder::kinematic_position_based().translation(start));
    /// let player = world.insert_collider(ColliderBuilder::capsule_y(0.5, 0.4), Some(body));
    ///
    /// let walker = Walker { walk: Vector::new(3.0, 0.0, 0.0), ..Default::default() };
    /// let mut state = WalkState::default();
    /// for _ in 0..60 {
    ///     world.walk(player, &walker, &mut state, |_| false);
    ///     world.step_fixed();
    /// }
    /// assert!(state.on_ground);
    /// assert!(world.bodies[body].translation().x > 2.5);
    /// # }
    /// ```
    pub fn walk(
        &mut self,
        collider: ColliderHandle,
        walker: &Walker,
        state: &mut WalkState,
        is_ladder: impl Fn(&Collider) -> bool,
    ) -> Option<Walked> {
        let h = self.config.step.fixed_dt;
        let raw = &mut self.inner;
        let own_collider = raw.colliders.get(collider)?;
        let own_body = own_collider.parent()?;
        let body = raw.bodies.get(own_body).filter(|b| b.is_kinematic())?;
        let mut walked = Walked::default();
        let pull = raw.gravity * walker.gravity;
        let up = (-pull).try_normalize().unwrap_or(Vector::Y);
        let falls = pull != Vector::ZERO;
        let mut wish = if walker.walk.is_finite() {
            walker.walk
        } else {
            Vector::ZERO
        };
        if falls {
            wish -= up * wish.dot(up);
            let soaked = walker.liquid;
            if walker.swim != 0.0 && soaked.depth > 0.3 {
                // Its own strength holds it; at the surface it stops.
                let near = ((soaked.depth - 0.7) / 0.2).clamp(0.0, 1.0);
                let part = if walker.swim > 0.0 { near } else { 1.0 };
                let wanted = walker.swim * part;
                state.rise += (wanted - state.rise) * (8.0 * h).min(1.0);
            } else {
                state.rise -= pull.length() * (1.0 - soaked.lift) * h;
                state.rise /= 1.0 + soaked.drag * h;
            }
        } else {
            state.rise = 0.0;
        }
        // Wading is slower than walking.
        wish /= 1.0 + walker.liquid.drag * 0.25;
        if walker.liquid.flow != Vector::ZERO {
            let flow = walker.liquid.flow;
            wish += (flow - up * flow.dot(up)) * walker.liquid.depth;
        }
        let jumping = state.jump > 0.0;
        if jumping {
            state.rise = state.jump + state.carried.dot(up).max(0.0);
            state.jump = 0.0;
            state.on_ground = false;
        }
        let start = *body.position();
        let shape = own_collider.shared_shape().clone();
        let offset = own_collider
            .position_wrt_parent()
            .copied()
            .unwrap_or(Pose::IDENTITY);
        let size = shape.compute_local_aabb().extents().min_element();
        let climb = if walker.climb.is_finite() {
            walker.climb
        } else {
            0.0
        };
        // Standing still on the ground is not hanging on.
        let hangs = state.climbing && !state.on_ground && !walker.drop;
        let holds = climb != 0.0 || hangs;
        let ladder = (falls && !jumping && holds)
            .then(|| at_ladder(raw, &(start * offset), shape.as_ref(), up, &is_ladder))
            .flatten();
        state.climbing = ladder.is_some();
        if state.climbing {
            state.rise = climb;
            state.on_ground = false;
        }
        let rising = state.rise > 0.0;
        let drops = walker.drop || climb < 0.0;
        if drops && state.on_ground {
            // Off the platform, if it is on one.
            state.on_ground = false;
        }
        let solid = |_: ColliderHandle, other: &Collider| {
            if !other.active_hooks().contains(ONE_WAY) {
                return true;
            }
            let own = other.position();
            if drops && (own.rotation * Vector::Y).dot(up) > 0.5 {
                return false;
            }
            // Only what it is above now.
            let feet = shape.compute_aabb(&(own.inverse() * start * offset)).mins.y;
            feet >= other.shape().compute_local_aabb().maxs.y - size * 0.01 - 1e-3
        };
        let filter = QueryFilter {
            flags: QueryFilterFlags::EXCLUDE_SENSORS,
            groups: Some(own_collider.collision_groups()),
            exclude_rigid_body: Some(own_body),
            predicate: Some(&solid),
            ..Default::default()
        };
        // Rapier would carry the character along with what moves under it, a
        // step late; it is carried below instead, so Rapier sees no bodies.
        let queries = QueryPipeline {
            bodies: &self.no_bodies,
            dispatcher: &Nearby,
            ..raw.query_pipeline_with_filter(filter)
        };
        let step = walker.step_height.max(0.0);
        let slope = walker.max_slope.clamp(0.0, 90.0).to_radians();
        let controller = KinematicCharacterController {
            up,
            offset: CharacterLength::Absolute((size * 0.02).clamp(1e-4, 0.02)),
            // See `step_up`.
            autostep: None,
            max_slope_climb_angle: slope,
            min_slope_slide_angle: slope,
            snap_to_ground: (falls && state.on_ground && !rising)
                .then_some(CharacterLength::Absolute(step.max(size * 0.1))),
            ..Default::default()
        };
        // What it stands on or climbs may move along. It walks on it where
        // both are now and is taken along at the end: what it stands on has
        // not moved yet.
        let mut carrier = ladder;
        if state.on_ground {
            let below = queries.cast_shape(
                &(start * offset),
                -up,
                shape.as_ref(),
                rapier::parry::query::ShapeCastOptions {
                    max_time_of_impact: size * 0.1,
                    stop_at_penetration: true,
                    ..Default::default()
                },
            );
            if let Some((ground, _)) = below {
                walked.touched.push(ground);
                carrier = Some(ground);
            }
        }
        let mut carried = Vector::ZERO;
        if state.on_ground || state.climbing {
            let handle = carrier.and_then(|c| raw.colliders.get(c)?.parent());
            let moves = |h: &RigidBodyHandle| raw.bodies.get(*h).is_some_and(|b| !b.is_fixed());
            state.carrier = handle.filter(moves);
            if let Some(body) = state.carrier.and_then(|h| raw.bodies.get(h)) {
                let next = if body.is_kinematic() {
                    *body.next_position()
                } else {
                    body.predict_position_using_velocity(h)
                };
                let moved = next * body.position().inverse();
                carried = moved * start.translation - start.translation;
                walked.turned = turned(moved.rotation, up);
            }
            state.carried = carried / h;
        } else {
            if !falls || walker.liquid.depth > 0.0 {
                state.carrier = None;
            }
            // It flies on, unless a liquid slows it.
            state.carried /= 1.0 + walker.liquid.drag * h;
            wish += state.carried - up * state.carried.dot(up);
        }
        let mut hits: Vec<CharacterCollision> = Vec::new();
        // Without a wish, Rapier only moves it out of what it is stuck in.
        let freed = controller.move_shape(
            h,
            &queries,
            shape.as_ref(),
            &(start * offset),
            Vector::ZERO,
            |hit| hits.push(hit),
        );
        let free = Pose::from_translation(freed.translation) * start;
        let mut go = |from: Vector, by: Vector| {
            let from = Pose::from_translation(from) * free * offset;
            controller.move_shape(h, &queries, shape.as_ref(), &from, by, |hit| hits.push(hit))
        };
        // In the air it goes up or down first and then to the side, or it
        // would hang on to a wall that it presses against. On the ground it
        // is kept down by snapping, not by falling into it.
        let mut own = freed.translation;
        let mut lands = false;
        if !state.on_ground {
            let moved = go(Vector::ZERO, up * (state.rise * h));
            own += moved.translation;
            let far = moved.translation.dot(up);
            // Something it only scrapes past does not hold it.
            lands = moved.grounded && far > (state.rise * h * 0.5).min(-1e-4);
            if rising && far < state.rise * h * 0.5 {
                // Bumped its head.
                state.rise = 0.0;
            }
        }
        if state.on_ground || wish != Vector::ZERO {
            let moved = go(own - freed.translation, wish * h);
            let ahead = moved.translation.dot(wish.normalize_or_zero());
            let stuck = state.on_ground && !rising && ahead < wish.length() * h * 0.9;
            let climbed = if stuck && step > 0.0 {
                let from =
                    Pose::from_translation(own - freed.translation) * free * offset;
                step_up(
                    &queries,
                    shape.as_ref(),
                    &from,
                    up,
                    wish * h,
                    step,
                    slope,
                    size,
                )
            } else {
                None
            };
            own += climbed.unwrap_or(moved.translation);
            lands |= state.on_ground && (moved.grounded || climbed.is_some());
        }
        walked.moved = own;
        state.on_ground = falls && lands && !rising;
        if state.on_ground {
            state.rise = 0.0;
            state.climbing = false;
        }
        walked.touched.extend(hits.iter().map(|hit| hit.handle));
        if walker.mass > 0.0 {
            let mut queries = raw.broad_phase.as_query_pipeline_mut(
                raw.narrow_phase.query_dispatcher(),
                &mut raw.bodies,
                &mut raw.colliders,
                filter,
            );
            controller.solve_character_collision_impulses(
                h,
                &mut queries,
                shape.as_ref(),
                walker.mass,
                &hits,
            );
        }
        if let Some(body) = raw.bodies.get_mut(own_body) {
            body.set_next_kinematic_position(Pose::from_translation(carried + own) * start);
        }
        Some(walked)
    }
}

/// The way onto a step of at most `height` that stops a character from going
/// `ahead`. Rapier has this too, but leaves round shapes hanging on the
/// edge, where they slide off again.
#[allow(clippy::too_many_arguments)]
fn step_up(
    queries: &QueryPipeline,
    shape: &dyn rapier::geometry::Shape,
    from: &Pose,
    up: Vector,
    ahead: Vector,
    height: f32,
    slope: f32,
    size: f32,
) -> Option<Vector> {
    let gap = (size * 0.02).clamp(1e-4, 0.02);
    let cast = |at: Vector, way: Vector, distance: f32| {
        let filter = QueryFilter {
            flags: queries.filter.flags | QueryFilterFlags::EXCLUDE_DYNAMIC,
            ..queries.filter
        };
        QueryPipeline { filter, ..*queries }.cast_shape(
            &(Pose::from_translation(at) * *from),
            way,
            shape,
            rapier::parry::query::ShapeCastOptions {
                max_time_of_impact: distance,
                target_distance: gap,
                stop_at_penetration: false,
                compute_impact_geometry_on_penetration: true,
            },
        )
    };
    let distance = ahead.length();
    let way = ahead.try_normalize()?;
    // Far enough to stand on it.
    let onto = distance.max(size * 0.3);
    let lift = cast(Vector::ZERO, up, height).map_or(height, |(_, hit)| hit.time_of_impact);
    let above = up * lift;
    if let Some((_, hit)) = cast(above, way, onto)
        && hit.time_of_impact < onto
    {
        return None;
    }
    let (_, hit) = cast(above + way * onto, -up, lift)?;
    let rise = lift - hit.time_of_impact;
    let level = hit.normal1.dot(up) >= slope.cos() - 1e-4;
    (level && rise > gap).then_some(up * rise + way * onto)
}

/// What a character's feet or its middle are at that it can climb.
fn at_ladder(
    raw: &RapierWorld,
    at: &Pose,
    shape: &dyn rapier::geometry::Shape,
    up: Vector,
    is_ladder: impl Fn(&Collider) -> bool,
) -> Option<ColliderHandle> {
    let ladder = |_: ColliderHandle, c: &Collider| c.is_sensor() && is_ladder(c);
    let queries = raw.query_pipeline_with_filter(QueryFilter {
        predicate: Some(&ladder),
        ..Default::default()
    });
    let tall = shape.compute_aabb(at).half_extents().dot(up.abs());
    let middle = at.translation;
    [middle - up * tall, middle]
        .into_iter()
        .find_map(|p| queries.intersect_point(p).next().map(|(handle, _)| handle))
}
