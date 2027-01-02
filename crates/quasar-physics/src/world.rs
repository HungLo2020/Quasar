// The collision and physics worlds shared by `dim2` and `dim3`. Each of those
// modules defines `rapier` (its Rapier crate), `DIM` and the `vector`/`array`
// conversions, then includes this file, so both dimensions have the same API
// from one source.

#[cfg(feature = "dynamics")]
pub use crate::StepReport;
use crate::common::normalize_direction;
#[cfg(feature = "dynamics")]
use crate::common::validate_delta;
pub use crate::{PhysicsError, PhysicsEvents, StepConfig, WorldConfig};
#[cfg(feature = "spatial")]
use rapier::geometry::ColliderSet;
#[cfg(feature = "events")]
use rapier::pipeline::ChannelEventCollector;
#[cfg(feature = "dynamics")]
use rapier::pipeline::{ContactModificationContext, ModifiableContacts, PhysicsHooks};
#[cfg(feature = "dynamics")]
use rapier::dynamics::{ImpulseJointHandle, JointEnabled, RigidBody, RigidBodyHandle};
use rapier::{
    geometry::{Collider, ColliderHandle},
    pipeline::{ActiveHooks, PhysicsWorld as RapierWorld, QueryFilter},
};
#[cfg(feature = "dynamics")]
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, DerefMut};
#[cfg(feature = "events")]
use std::sync::{Mutex, PoisonError};

pub use rapier::geometry::CollisionEvent;
pub use rapier::geometry::ContactForceEvent;
pub use rapier::geometry::Group;
pub use rapier::geometry::RayIntersection;
pub use rapier::geometry::{InteractionGroups, InteractionTestMode};
pub use rapier::math::Pose;
/// Rapier's event flags, re-exported for callers that inspect collision events.
pub use rapier::pipeline::ActiveEvents;
pub use rapier::pipeline::QueryFilterFlags;

/// Give a collider this in its active hooks, and things only land on it:
/// what comes from below or from the side goes through. The side to land on
/// is its own Y axis.
// The second one tells it from what only leaves out contacts near a joint.
pub const ONE_WAY: ActiveHooks =
    ActiveHooks::MODIFY_SOLVER_CONTACTS.union(ActiveHooks::FILTER_INTERSECTION_PAIR);

/// How the two sides of a joint touch, in this step.
#[cfg(feature = "dynamics")]
struct Clear {
    bodies: [RigidBodyHandle; 2],
    at: rapier::math::Vector,
    /// The way of the line that it turns around or slides along.
    along: Option<rapier::math::Vector>,
    distance: f32,
    slack: f32,
}

#[cfg(feature = "dynamics")]
impl Clear {
    fn is_near(&self, point: rapier::math::Vector) -> bool {
        let aside = point - self.at;
        let aside = aside - self.along.map_or(aside * 0.0, |way| way * aside.dot(way));
        aside.length_squared() < self.distance * self.distance
    }
}

/// What the worlds here change about contacts.
#[cfg(feature = "dynamics")]
struct Hooks(Vec<Clear>);

#[cfg(feature = "dynamics")]
impl PhysicsHooks for Hooks {
    fn modify_solver_contacts(&self, context: &mut ContactModificationContext) {
        let bodies = [context.rigid_body1, context.rigid_body2];
        for clear in &self.0 {
            let [a, b] = clear.bodies.map(Some);
            if (bodies == [a, b] || bodies == [b, a])
                && let ModifiableContacts::Rigid(contacts) = &mut context.contacts
            {
                contacts
                    .solver_contacts
                    .retain(|c| !clear.is_near((c.anchor1 + c.anchor2) * 0.5));
                // They count as further apart than they are.
                for contact in contacts.solver_contacts.iter_mut() {
                    contact.dist += clear.slack;
                }
            }
        }
        let one_way = |handle| {
            let collider = context.colliders.get(handle)?;
            collider
                .active_hooks()
                .contains(ONE_WAY)
                .then(|| *collider.position())
        };
        // The normal is seen from the first of the two.
        let (first, second) = (one_way(context.collider1), one_way(context.collider2));
        let up = match (first, second) {
            (Some(_), Some(_)) | (None, None) => return,
            (Some(_), None) => rapier::math::Vector::Y,
            (None, Some(second)) => {
                let Some(first) = context.colliders.get(context.collider1) else {
                    return;
                };
                let turn = first.position().rotation.inverse() * second.rotation;
                turn * -rapier::math::Vector::Y
            }
        };
        context.update_as_oneway_platform(up, 0.5);
    }
}

/// A ray hit with array coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub collider: ColliderHandle,
    pub distance: f32,
    pub normal: [f32; DIM],
    pub point: [f32; DIM],
}

fn make_ray(origin: [f32; DIM], direction: [f32; DIM]) -> Option<rapier::geometry::Ray> {
    if !origin.iter().all(|value| value.is_finite()) {
        return None;
    }
    let direction = normalize_direction(direction)?;
    Some(rapier::geometry::Ray::new(
        vector(origin),
        vector(direction),
    ))
}

fn ray_hit(
    ray: &rapier::geometry::Ray,
    collider: ColliderHandle,
    intersection: RayIntersection,
) -> RayHit {
    let point = ray.point_at(intersection.time_of_impact);
    RayHit {
        collider,
        distance: intersection.time_of_impact,
        normal: array(intersection.normal),
        point: array(point),
    }
}

// The receivers are behind locks so that a world can be shared between
// threads (as a resource, for example).
#[cfg(feature = "events")]
struct EventQueue {
    collector: ChannelEventCollector,
    collisions: Mutex<std::sync::mpsc::Receiver<CollisionEvent>>,
    contact_forces: Mutex<std::sync::mpsc::Receiver<ContactForceEvent>>,
}

#[cfg(feature = "events")]
impl EventQueue {
    fn new() -> Self {
        let (collision_sender, collisions) = std::sync::mpsc::channel();
        let (force_sender, contact_forces) = std::sync::mpsc::channel();
        let (soft_sender, _soft_receiver) = std::sync::mpsc::channel();
        Self {
            collector: ChannelEventCollector::new(collision_sender, force_sender, soft_sender),
            collisions: Mutex::new(collisions),
            contact_forces: Mutex::new(contact_forces),
        }
    }
    fn drain(&self) -> PhysicsEvents<CollisionEvent, ContactForceEvent> {
        let mut events = PhysicsEvents::default();
        let collisions = self
            .collisions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        events.collisions.extend(collisions.try_iter());
        let forces = self
            .contact_forces
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        events.contact_forces.extend(forces.try_iter());
        events
    }
}

/// What both worlds have: their Rapier world, its events and its queries.
macro_rules! rapier_world {
    ($world:ident) => {
        impl $world {
            pub fn raw(&self) -> &RapierWorld {
                &self.inner
            }

            pub fn raw_mut(&mut self) -> &mut RapierWorld {
                &mut self.inner
            }

            /// Drains collision and contact-force events since the previous drain.
            pub fn drain_events(&self) -> PhysicsEvents<CollisionEvent, ContactForceEvent> {
                #[cfg(feature = "events")]
                {
                    self.events.drain()
                }
                #[cfg(not(feature = "events"))]
                {
                    PhysicsEvents::default()
                }
            }

            /// The first collider a ray hits. The direction need not have a length
            /// of 1. In a [`CollisionWorld`], call [`CollisionWorld::update`] first
            /// after changing colliders.
            pub fn raycast(
                &self,
                origin: [f32; DIM],
                direction: [f32; DIM],
                max_distance: f32,
                solid: bool,
            ) -> Option<RayHit> {
                self.raycast_filtered(
                    origin,
                    direction,
                    max_distance,
                    solid,
                    QueryFilter::default(),
                )
            }

            pub fn raycast_filtered(
                &self,
                origin: [f32; DIM],
                direction: [f32; DIM],
                max_distance: f32,
                solid: bool,
                filter: QueryFilter<'_>,
            ) -> Option<RayHit> {
                if !max_distance.is_finite() || max_distance < 0.0 {
                    return None;
                }
                let ray = make_ray(origin, direction)?;
                let (collider, intersection) =
                    self.inner
                        .cast_ray_and_get_normal(&ray, max_distance, solid, filter)?;
                Some(ray_hit(&ray, collider, intersection))
            }

            #[cfg(feature = "spatial")]
            pub fn spatial_index(
                &self,
            ) -> quasar_spatial::SpatialResult<quasar_spatial::SpatialGrid<DIM, u64>> {
                spatial_index(&self.inner.colliders)
            }
        }

        impl Deref for $world {
            type Target = RapierWorld;
            fn deref(&self) -> &Self::Target {
                &self.inner
            }
        }
        impl DerefMut for $world {
            fn deref_mut(&mut self) -> &mut Self::Target {
                &mut self.inner
            }
        }
    };
}

#[cfg(feature = "dynamics")]
rapier_world!(PhysicsWorld);
rapier_world!(CollisionWorld);

#[cfg(feature = "dynamics")]
/// Caller-owned rigid-body world with explicit fixed stepping.
pub struct PhysicsWorld {
    inner: RapierWorld,
    config: WorldConfig<DIM>,
    accumulator: f64,
    fixed_steps: u64,
    /// What was set with [`Self::collide_beyond`] and [`Self::collide_slack`].
    clear: Vec<(ImpulseJointHandle, [f32; 2])>,
    /// No bodies at all, for [`Self::walk`].
    no_bodies: rapier::dynamics::RigidBodySet,
    #[cfg(feature = "events")]
    events: EventQueue,
}

#[cfg(feature = "dynamics")]
impl PhysicsWorld {
    pub fn new(config: WorldConfig<DIM>) -> Result<Self, PhysicsError> {
        let config = config.validate()?;
        let mut inner = RapierWorld {
            gravity: vector(config.gravity),
            narrow_phase: narrow_phase(),
            ..RapierWorld::default()
        };
        inner.integration_parameters.dt = config.step.fixed_dt;
        Ok(Self {
            inner,
            config,
            accumulator: 0.0,
            fixed_steps: 0,
            clear: Vec::new(),
            no_bodies: rapier::dynamics::RigidBodySet::new(),
            #[cfg(feature = "events")]
            events: EventQueue::new(),
        })
    }

    pub fn config(&self) -> WorldConfig<DIM> {
        self.config
    }

    /// Another gravity wakes what it acts on.
    pub fn set_gravity(&mut self, gravity: [f32; DIM]) -> Result<(), PhysicsError> {
        let changed = gravity != self.config.gravity;
        WorldConfig::new(gravity, self.config.step).map(|config| {
            if changed {
                let all = self.inner.bodies.iter_mut().map(|(_, body)| body);
                for body in all.filter(|b| b.is_sleeping() && b.gravity_scale() != 0.0) {
                    body.wake_up(true);
                }
            }
            self.config = config;
            self.inner.gravity = vector(gravity);
        })
    }

    pub fn set_step_config(&mut self, step: StepConfig) -> Result<(), PhysicsError> {
        let config = WorldConfig::new(self.config.gravity, step)?;
        self.config = config;
        self.inner.integration_parameters.dt = step.fixed_dt;
        self.accumulator = 0.0;
        Ok(())
    }

    pub fn reset_accumulator(&mut self) {
        self.accumulator = 0.0;
    }

    /// Lets the two sides of a joint touch only where they are further than
    /// `distance` from what it turns around: from the line of a hinge or a
    /// slider, or the point that others are tied at. The corners next to a
    /// hinge would jam it otherwise. 0 lets them touch everywhere.
    ///
    /// The joint needs
    /// [`contacts_enabled`](rapier::dynamics::GenericJoint::contacts_enabled).
    pub fn collide_beyond(&mut self, joint: ImpulseJointHandle, distance: f32) {
        self.set_clear(joint, 0, distance);
    }

    /// Lets the two sides of a joint get this deep into each other before they
    /// push each other apart. Parts that fit a gap exactly, such as a piston in
    /// its shaft, jam without. It needs
    /// [`contacts_enabled`](rapier::dynamics::GenericJoint::contacts_enabled)
    /// like [`Self::collide_beyond`], and both can be set.
    pub fn collide_slack(&mut self, joint: ImpulseJointHandle, depth: f32) {
        self.set_clear(joint, 1, depth);
    }

    fn set_clear(&mut self, joint: ImpulseJointHandle, which: usize, value: f32) {
        let known = self.clear.iter().position(|(known, _)| *known == joint);
        let mut both = known.map_or([0.0; 2], |at| self.clear.remove(at).1);
        both[which] = value;
        if both.iter().any(|v| *v > 0.0) {
            self.clear.push((joint, both.map(|v| v.max(0.0))));
        }
    }

    /// Switches off the joints of bodies that are switched off, for one step,
    /// and returns them. Rapier only does so when a body changes, and only
    /// looks at that one: a joint made later counts as on, and so does one
    /// whose other body is still off. It then panics or moves the wrong body.
    fn idle_joints(&mut self) -> Vec<ImpulseJointHandle> {
        let world = &mut self.inner;
        let is_off = |body| world.bodies.get(body).is_some_and(|b| !b.is_enabled());
        let all = world.impulse_joints.iter();
        let idle = all.filter(|(_, joint)| match joint.data.enabled {
            JointEnabled::Enabled => is_off(joint.body1()) || is_off(joint.body2()),
            // The one that is on may have been switched on just now.
            JointEnabled::DisabledByAttachedBody => is_off(joint.body1()) != is_off(joint.body2()),
            JointEnabled::Disabled => false,
        });
        let idle: Vec<_> = idle.map(|(handle, _)| handle).collect();
        for joint in &idle {
            if let Some(joint) = world.impulse_joints.get_mut(*joint, false) {
                joint.data.enabled = JointEnabled::Disabled;
            }
        }
        idle
    }

    /// How the sides of joints touch now.
    fn clear(&mut self) -> Vec<Clear> {
        use rapier::dynamics::JointAxesMask;
        let world = &mut self.inner;
        self.clear
            .retain(|(joint, _)| world.impulse_joints.contains(*joint));
        let mut all = Vec::with_capacity(self.clear.len());
        for (joint, [distance, slack]) in &self.clear {
            let Some(joint) = world.impulse_joints.get(*joint) else {
                continue;
            };
            let bodies = [joint.body1(), joint.body2()];
            let [Some(one), Some(two)] = bodies.map(|b| world.bodies.get(b)) else {
                continue;
            };
            let frame = *two.position() * joint.data.local_frame2;
            let locked = joint.data.locked_axes;
            let has_line = DIM == 3 && locked == JointAxesMask::LOCKED_REVOLUTE_AXES
                || locked == JointAxesMask::LOCKED_PRISMATIC_AXES;
            all.push(Clear {
                bodies,
                at: frame.translation,
                along: has_line.then(|| frame.rotation * rapier::math::Vector::X),
                distance: *distance,
                slack: *slack,
            });
            // One side is enough, and one of them may have many colliders.
            let side = if one.colliders().len() < two.colliders().len() { one } else { two };
            for handle in side.colliders() {
                let hooks = world.colliders.get(*handle).map(|c| c.active_hooks());
                if let Some(hooks) = hooks
                    && !hooks.contains(ActiveHooks::MODIFY_SOLVER_CONTACTS)
                    && let Some(collider) = world.colliders.get_mut(*handle)
                {
                    collider.set_active_hooks(hooks | ActiveHooks::MODIFY_SOLVER_CONTACTS);
                }
            }
        }
        all
    }

    /// Advances exactly one fixed timestep.
    pub fn step_fixed(&mut self) -> StepReport {
        self.inner.integration_parameters.dt = self.config.step.fixed_dt;
        let hooks = Hooks(self.clear());
        let idle = self.idle_joints();
        #[cfg(feature = "events")]
        run(&mut self.inner, &hooks, &self.events.collector);
        #[cfg(not(feature = "events"))]
        run(&mut self.inner, &hooks, &());
        for joint in idle {
            if let Some(joint) = self.inner.impulse_joints.get_mut(joint, false) {
                joint.data.enabled = JointEnabled::DisabledByAttachedBody;
            }
        }
        self.fixed_steps += 1;
        StepReport {
            steps: 1,
            simulated_seconds: f64::from(self.config.step.fixed_dt),
            saturated: false,
        }
    }

    /// Accumulates a frame delta and executes bounded fixed steps.
    ///
    /// For deterministic replay, drive simulation ticks and call
    /// [`Self::step_fixed`] once per tick instead of passing wall-clock deltas.
    pub fn advance(&mut self, frame_delta: f32) -> Result<StepReport, PhysicsError> {
        let frame_delta =
            f64::from(validate_delta(frame_delta)?).min(f64::from(self.config.step.max_frame_dt));
        self.accumulator += frame_delta;
        let fixed_dt = f64::from(self.config.step.fixed_dt);
        let mut steps = 0u32;
        while self.accumulator + 1e-9 >= fixed_dt && steps < self.config.step.max_substeps {
            self.step_fixed();
            self.accumulator -= fixed_dt;
            steps += 1;
        }
        let saturated = self.accumulator + 1e-9 >= fixed_dt;
        if saturated {
            self.accumulator = 0.0;
        }
        Ok(StepReport {
            steps,
            simulated_seconds: f64::from(steps) * fixed_dt,
            saturated,
        })
    }

    pub fn fixed_steps(&self) -> u64 {
        self.fixed_steps
    }

    pub fn simulated_seconds(&self) -> f64 {
        f64::from(self.config.step.fixed_dt) * self.fixed_steps as f64
    }
}

#[cfg(feature = "dynamics")]
impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new(WorldConfig::default()).expect("default physics configuration is valid")
    }
}

#[cfg(feature = "dynamics")]
impl AsRef<RapierWorld> for PhysicsWorld {
    fn as_ref(&self) -> &RapierWorld {
        &self.inner
    }
}
#[cfg(feature = "dynamics")]
impl AsMut<RapierWorld> for PhysicsWorld {
    fn as_mut(&mut self) -> &mut RapierWorld {
        &mut self.inner
    }
}

/// The new handles of what [`move_bodies`] moved.
#[cfg(feature = "dynamics")]
#[derive(Clone, Debug, Default)]
pub struct Moved {
    bodies: HashMap<RigidBodyHandle, RigidBodyHandle>,
    colliders: HashMap<ColliderHandle, ColliderHandle>,
    joints: HashMap<ImpulseJointHandle, ImpulseJointHandle>,
}

#[cfg(feature = "dynamics")]
impl Moved {
    /// The handle in the new world of a body that had this one in the old.
    pub fn body(&self, old: RigidBodyHandle) -> Option<RigidBodyHandle> {
        self.bodies.get(&old).copied()
    }

    pub fn collider(&self, old: ColliderHandle) -> Option<ColliderHandle> {
        self.colliders.get(&old).copied()
    }

    pub fn joint(&self, old: ImpulseJointHandle) -> Option<ImpulseJointHandle> {
        self.joints.get(&old).copied()
    }
}

/// Moves bodies into another world as they are: with their speed and spin,
/// their colliders, whose finished shapes come along, and the impulse joints
/// between them. Joints to what stays are gone.
///
/// One that sleeps goes on sleeping. Call [`rest_again`] for one that may
/// have lost what it rests on.
///
/// ```
/// # #[cfg(feature = "dim2")] {
/// use quasar_physics::dim2::move_bodies;
/// use quasar_physics::rapier2d::prelude::*;
///
/// let (mut here, mut there) = (PhysicsWorld::default(), PhysicsWorld::default());
/// let ball = RigidBodyBuilder::dynamic().linvel(Vector::new(3.0, 0.0));
/// let (ball, shape) = here.insert(ball, ColliderBuilder::ball(0.5));
/// let moved = move_bodies(&mut here, &mut there, &[ball]);
/// let (ball, shape) = (moved.body(ball).unwrap(), moved.collider(shape).unwrap());
/// assert_eq!(there.bodies[ball].linvel().x, 3.0);
/// assert_eq!(there.colliders[shape].parent(), Some(ball));
/// assert!(here.bodies.is_empty() && here.colliders.is_empty());
/// # }
/// ```
#[cfg(feature = "dynamics")]
pub fn move_bodies(
    from: &mut RapierWorld,
    to: &mut RapierWorld,
    bodies: &[RigidBodyHandle],
) -> Moved {
    let mut moved = Moved::default();
    let going: HashSet<RigidBodyHandle> = bodies.iter().copied().collect();
    let joints: Vec<_> = from
        .impulse_joints
        .iter()
        .filter(|(_, joint)| going.contains(&joint.body1()) && going.contains(&joint.body2()))
        .map(|(handle, joint)| (handle, joint.clone()))
        .collect();
    for old in bodies {
        let Some(body) = from.bodies.get(*old) else {
            continue;
        };
        let colliders: Vec<_> = body
            .colliders()
            .iter()
            .filter_map(|handle| Some((*handle, from.colliders.get(*handle)?.clone())))
            .collect();
        let Some(body) = from.remove_body(*old) else {
            continue;
        };
        let new = to.insert_body(body);
        moved.bodies.insert(*old, new);
        for (handle, collider) in colliders {
            let collider = to.insert_collider(collider, Some(new));
            moved.colliders.insert(handle, collider);
        }
    }
    for (old, joint) in joints {
        let ends = [joint.body1(), joint.body2()].map(|body| moved.body(body));
        let [Some(first), Some(second)] = ends else {
            continue;
        };
        let new = to.impulse_joints.insert(first, second, joint.data, false);
        if let Some(made) = to.impulse_joints.get_mut(new, false) {
            // What it held with, so that it doesn't give way at first.
            made.impulses = joint.impulses;
        }
        moved.joints.insert(old, new);
    }
    moved
}

/// Wakes a body that slept, but lets it sleep again after `seconds` without
/// moving instead of the usual two: long enough to notice that nothing holds
/// it up any more.
#[cfg(feature = "dynamics")]
pub fn rest_again(body: &mut RigidBody, seconds: f32) {
    body.wake_up(true);
    let activation = body.activation_mut();
    activation.time_since_can_sleep = (activation.time_until_sleep - seconds).max(0.0);
}

/// Collider-only world for overlap, ray and shape queries.
///
/// It never integrates rigid bodies unless the caller explicitly reaches the
/// raw Rapier world. Call [`CollisionWorld::update`] after adding, removing or
/// moving colliders so the broad phase is current.
pub struct CollisionWorld {
    inner: RapierWorld,
    updates: u64,
    #[cfg(feature = "events")]
    events: EventQueue,
}

impl CollisionWorld {
    pub fn new() -> Self {
        let inner = RapierWorld {
            gravity: vector([0.0; DIM]),
            narrow_phase: narrow_phase(),
            ..RapierWorld::default()
        };
        Self {
            inner,
            updates: 0,
            #[cfg(feature = "events")]
            events: EventQueue::new(),
        }
    }

    /// Refreshes broad/narrow-phase collision state without integrating bodies.
    pub fn update(&mut self) {
        #[cfg(feature = "events")]
        self.inner.detect_collisions(&(), &self.events.collector);
        #[cfg(not(feature = "events"))]
        self.inner.detect_collisions(&(), &());
        self.updates += 1;
    }

    pub fn updates(&self) -> u64 {
        self.updates
    }

    /// Inserts a standalone collider and returns its handle.
    pub fn add_collider(&mut self, collider: impl Into<Collider>) -> ColliderHandle {
        self.inner.insert_collider(collider, None)
    }
}

impl Default for CollisionWorld {
    fn default() -> Self {
        Self::new()
    }
}

/// Stable compact key for a Rapier collider handle.
#[cfg(feature = "spatial")]
pub fn collider_key(handle: ColliderHandle) -> u64 {
    let (index, generation) = handle.into_raw_parts();
    (generation as u64) << 32 | index as u64
}

#[cfg(feature = "spatial")]
pub fn collider_from_key(key: u64) -> ColliderHandle {
    ColliderHandle::from_raw_parts(key as u32, (key >> 32) as u32)
}

/// Builds a `quasar-spatial` index of collider AABBs keyed by
/// [`collider_key`]. Rapier's broad phase remains authoritative for physics;
/// this index is for caller-defined filtering, interest management or culling.
#[cfg(feature = "spatial")]
pub fn spatial_index(
    colliders: &ColliderSet,
) -> quasar_spatial::SpatialResult<quasar_spatial::SpatialGrid<DIM, u64>> {
    spatial_index_with_config(colliders, quasar_spatial::GridConfig::default())
}

/// Builds a collider spatial index with an explicit cell configuration.
#[cfg(feature = "spatial")]
pub fn spatial_index_with_config(
    colliders: &ColliderSet,
    config: quasar_spatial::GridConfig,
) -> quasar_spatial::SpatialResult<quasar_spatial::SpatialGrid<DIM, u64>> {
    let mut grid = quasar_spatial::SpatialGrid::new(config)?;
    for (handle, collider) in colliders.iter() {
        grid.insert(collider_key(handle), collider_bounds(collider)?);
    }
    Ok(grid)
}

/// Converts a collider's current AABB to `quasar-spatial` coordinates.
#[cfg(feature = "spatial")]
pub fn collider_bounds(
    collider: &Collider,
) -> quasar_spatial::SpatialResult<quasar_spatial::Aabb<DIM>> {
    aabb_from_rapier(collider.compute_aabb())
}

#[cfg(feature = "spatial")]
pub fn aabb_from_rapier(
    aabb: rapier::geometry::Aabb,
) -> quasar_spatial::SpatialResult<quasar_spatial::Aabb<DIM>> {
    quasar_spatial::Aabb::new(
        array(aabb.mins).map(f64::from),
        array(aabb.maxs).map(f64::from),
    )
}

#[cfg(feature = "spatial")]
pub fn aabb_to_rapier(aabb: quasar_spatial::Aabb<DIM>) -> rapier::geometry::Aabb {
    rapier::geometry::Aabb {
        mins: vector(aabb.min.map(|value| value as f32)),
        maxs: vector(aabb.max.map(|value| value as f32)),
    }
}
