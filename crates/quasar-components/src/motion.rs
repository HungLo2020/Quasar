//! Smooth movement: entities are drawn between their last two ticks.
//!
//! A game ticks at a fixed rate, often below the screen's refresh rate.
//! Drawn as they are, moving entities would step at the tick rate. Instead,
//! what a tick moved is drawn on its way from where it was before that tick
//! to where it is now. The simulation never sees this: [`Transform`] and
//! [`GlobalTransform`] always hold the state of the last tick.
//!
//! Only movement made during a tick is smoothed. What `Frame` systems move
//! (mouse look, a camera that follows every frame) is drawn exactly where
//! they put it, and translation, rotation and scale are handled on their
//! own, so a player that walks in ticks and looks around in frames does
//! both without a stutter.
//!
//! [`DrawnTransforms`] says where an entity is drawn. A `Frame` system that
//! follows something reads it from there; a renderer's `Extract` systems
//! run after [`MotionSystems`] and do the same. [`Motion::jump`] makes a
//! teleport instant, and [`SmoothMotion`] turns all of it off.
use crate::level::InLevel;
use crate::transform::{GlobalTransform, Transform, propagate_transforms};
use quasar_ecs::change_detection::{DetectChanges, Ref, Tick};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Vec3};
use quasar_runtime::{Clock, ClockMode, FrameTime};
use std::collections::HashMap;

/// Whether entities are drawn between ticks (a resource, on by default).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmoothMotion(pub bool);

impl Default for SmoothMotion {
    fn default() -> Self {
        Self(true)
    }
}

/// The systems in `Extract` that bring [`GlobalTransform`] and
/// [`DrawnTransforms`] up to date. Run extraction after them.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MotionSystems;

/// Remembers where an entity was before the tick. Every entity with a
/// [`Transform`] has one.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    before: Option<Transform>,
    jumps: u8,
}

impl Motion {
    /// Call it when moving the entity somewhere else at once (a teleport,
    /// a respawn), so it isn't drawn sliding there.
    ///
    /// ```
    /// use quasar_components::{Motion, Transform};
    /// use quasar_ecs::prelude::*;
    /// fn respawn(mut players: Query<(&mut Transform, &mut Motion)>) {
    ///     for (mut transform, mut motion) in &mut players {
    ///         transform.translation = quasar_math::Vec3::ZERO;
    ///         motion.jump();
    ///     }
    /// }
    /// # let _ = respawn;
    /// ```
    pub fn jump(&mut self) {
        self.before = None;
        self.jumps = self.jumps.wrapping_add(1);
    }

    /// How often it jumped, from 255 on to 0 again: another number than
    /// before means that it did.
    pub fn jumps(&self) -> u8 {
        self.jumps
    }

    /// All numbers got smaller by `by`; the entity didn't move.
    pub(crate) fn shift(&mut self, by: Vec3) {
        if let Some(before) = &mut self.before {
            before.translation -= by;
        }
    }
}

/// Where entities are drawn this frame (a resource).
#[derive(Resource, Debug, Default)]
pub struct DrawnTransforms {
    /// What the last tick moved.
    moved: HashMap<Entity, Step>,
    /// World transforms that differ from [`GlobalTransform`].
    drawn: HashMap<Entity, Affine3A>,
    /// How much of the last tick has not been drawn yet.
    ahead: f32,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    from: Transform,
    to: Transform,
}

impl Step {
    /// `now` with everything the tick changed, and nothing changed since,
    /// taken back to `alpha` of the way.
    fn at(&self, now: &Transform, alpha: f32) -> Transform {
        let mut out = *now;
        if now.translation == self.to.translation {
            out.translation = self.from.translation.lerp(self.to.translation, alpha);
        }
        if now.rotation == self.to.rotation {
            out.rotation = self.from.rotation.slerp(self.to.rotation, alpha);
        }
        if now.scale == self.to.scale {
            out.scale = self.from.scale.lerp(self.to.scale, alpha);
        }
        out
    }
}

impl DrawnTransforms {
    /// The world transform `entity` is drawn with; `global` is its own.
    pub fn get(&self, entity: Entity, global: &GlobalTransform) -> GlobalTransform {
        GlobalTransform(self.drawn.get(&entity).copied().unwrap_or(global.0))
    }

    /// Those that are drawn elsewhere than their [`GlobalTransform`] says.
    pub fn entities(&self) -> impl Iterator<Item = Entity> {
        self.drawn.keys().copied()
    }

    /// How much of what the last tick changed is still to be drawn, from 1
    /// (nothing is drawn yet) to 0. For things other than transforms that
    /// change every tick.
    pub fn ahead(&self) -> f32 {
        self.ahead
    }

    /// Draws `entity` at `place` in the world this frame, and what is below
    /// it along with it. Call it in `Extract`, in [`MotionSystems`].
    pub fn place(world: &mut World, entity: Entity, place: Affine3A) {
        let alpha = alpha(world);
        let Some(mut state) = world.remove_resource::<Self>() else {
            return;
        };
        state.drawn.insert(entity, place);
        let below = world.get::<Children>(entity);
        let below = below.into_iter().flatten().map(|c| (*c, place)).collect();
        state.spread(world, below, alpha);
        world.insert_resource(state);
    }

    /// Finds where entities are drawn from where their parents are, and all
    /// that is below them.
    fn spread(&mut self, world: &World, mut stack: Vec<(Entity, Affine3A)>, alpha: f32) {
        while let Some((entity, base)) = stack.pop() {
            let Some(now) = world.get::<Transform>(entity) else {
                continue;
            };
            let local = match self.moved.get(&entity) {
                Some(step) => step.at(now, alpha),
                None => *now,
            };
            let global = base * local.affine();
            self.drawn.insert(entity, global);
            if let Some(children) = world.get::<Children>(entity) {
                stack.extend(children.iter().map(|c| (c, global)));
            }
        }
    }

    /// [`Transform`] as it is drawn: between the last two ticks.
    pub fn local(world: &World, entity: Entity) -> Option<Transform> {
        let now = world.get::<Transform>(entity)?;
        let state = world.get_resource::<Self>();
        let step = state.and_then(|s| s.moved.get(&entity));
        Some(step.map_or(*now, |step| step.at(now, alpha(world))))
    }
}

/// `PreTick`: notes where everything that moved since the last tick is.
pub(crate) fn before_tick(mut entities: Query<(&Transform, &mut Motion), Changed<Transform>>) {
    for (transform, mut motion) in &mut entities {
        motion.before = Some(*transform);
    }
}

type MovedOrJumped = Or<(Changed<Transform>, Changed<Motion>)>;

/// `TickEnd`: finds what the tick moved.
pub(crate) fn after_tick(
    mut entities: Query<(Entity, &Transform, &mut Motion), MovedOrJumped>,
    mut drawn: ResMut<DrawnTransforms>,
) {
    drawn.moved.clear();
    drawn.drawn.clear();
    for (entity, transform, mut motion) in &mut entities {
        if let Some(from) = motion.before
            && from != *transform
        {
            drawn.moved.insert(
                entity,
                Step {
                    from,
                    to: *transform,
                },
            );
        }
        if motion.before != Some(*transform) {
            motion.before = Some(*transform);
        }
    }
}

/// The numbers of a level got smaller by `by`.
pub(crate) fn shift_drawn(world: &mut World, level: InLevel, by: Vec3) {
    let Some(mut drawn) = world.remove_resource::<DrawnTransforms>() else {
        return;
    };
    for (entity, step) in &mut drawn.moved {
        if world.get::<InLevel>(*entity) == Some(&level)
            && matches!(
                world.get::<crate::position::Synced>(*entity),
                Some(crate::position::Synced::Agree(..))
            )
            && let Some(now) = world.get::<Transform>(*entity)
        {
            // It has to be this very number to be drawn on its way.
            let way = step.to.translation - step.from.translation;
            step.to.translation = now.translation;
            step.from.translation = now.translation - way;
        }
    }
    let is_there = |e: &Entity| world.get::<InLevel>(*e) == Some(&level);
    for (_, place) in drawn.drawn.iter_mut().filter(|(e, _)| is_there(e)) {
        place.translation -= quasar_math::Vec3A::from(by);
    }
    world.insert_resource(drawn);
}

/// How far between the last two ticks to draw. A clock that isn't running
/// shows the last tick itself.
fn alpha(world: &World) -> f32 {
    let Some(clock) = world.get_resource::<Clock>() else {
        return 1.0;
    };
    let smooth = world.get_resource::<SmoothMotion>().copied();
    if !smooth.unwrap_or_default().0
        || clock.mode() != ClockMode::Running
        || clock.is_sprinting()
        || world
            .get_resource::<FrameTime>()
            .is_none_or(|t| t.frame == 0)
    {
        return 1.0;
    }
    clock.interpolation().clamp(0.0, 1.0) as f32
}

/// Fills [`DrawnTransforms`] for this frame. `ComponentsPlugin` runs it at
/// `PreFrame`, and again in `Extract` for what `Frame` moved.
pub fn draw_transforms(world: &mut World) {
    if !world.contains_resource::<DrawnTransforms>() {
        return;
    }
    let mut state = world
        .remove_resource::<DrawnTransforms>()
        .unwrap_or_default();
    state.drawn.clear();
    let alpha = alpha(world);
    state.ahead = 1.0 - alpha;
    if alpha < 1.0 && !state.moved.is_empty() {
        // From the topmost moved entity down: everything below moves along.
        let mut stack: Vec<(Entity, Affine3A)> = Vec::new();
        for entity in state.moved.keys() {
            let mut parent = world.get::<ChildOf>(*entity).map(ChildOf::parent);
            let base = parent
                .and_then(|p| world.get::<GlobalTransform>(p))
                .map_or(Affine3A::IDENTITY, |g| g.0);
            let mut top = true;
            while let Some(p) = parent {
                if state.moved.contains_key(&p) {
                    top = false;
                    break;
                }
                parent = world.get::<ChildOf>(p).map(ChildOf::parent);
            }
            if top {
                stack.push((*entity, base));
            }
        }
        state.spread(world, stack, alpha);
    }
    world.insert_resource(state);
}

/// The change tick [`propagate_transforms`] last ran at in `PreFrame`.
#[derive(Resource)]
pub(crate) struct Propagated(Tick);

/// `PreFrame`: propagates and notes when.
pub(crate) fn frame_transforms(world: &mut World) {
    propagate_transforms(world);
    let now = world.increment_change_tick();
    world.insert_resource(Propagated(now));
    draw_transforms(world);
}

/// `Extract`: catches up with what other `Frame` systems moved. Worlds
/// extracted without a frame (an editor showing a scene) set their own
/// [`GlobalTransform`]s and are left alone.
pub fn extract_transforms(world: &mut World) {
    let Some(at) = world.get_resource::<Propagated>().map(|p| p.0) else {
        if let Some(mut state) = world.get_resource_mut::<DrawnTransforms>() {
            state.drawn.clear();
        }
        return;
    };
    let now = world.change_tick();
    let mut transforms = world.query::<Ref<Transform>>();
    if transforms
        .iter(world)
        .any(|t| t.last_changed().is_newer_than(at, now))
    {
        propagate_transforms(world);
    }
    draw_transforms(world);
}
