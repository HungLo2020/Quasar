//! [`Ragdoll`]s: gives limp figures their bodies, and puts their bones where
//! those are.
use crate::global;
use crate::models::{ModelSystems, bodies_of, poses_now};
use crate::physics::{Physics, PhysicsSystems, put};
use quasar_animation::{BoneLimit, BoneStep, RagdollBody, Transform as Place};
use quasar_components::multiplayer::{Mine, Replica};
use quasar_components::physics::{
    Body, Character, CharacterState, Collider, ColliderShape, Joint, JointKind, Velocity,
};
use quasar_components::{
    GlobalTransform, InLevel, LimbOf, Limbs, Limp, Ragdoll, RootMotion, RootMoved, RootMoves,
    Transform, propagate_transforms,
};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Quat, Vec3};
use quasar_runtime::{App, Clock, PostTick};
use std::collections::HashSet;

/// How often the joints of a limp figure are worked out more than others.
const JOINT_STEPS: u8 = 8;

pub(crate) fn add(app: &mut App) {
    app.add_systems(
        PostTick,
        (
            fall.after(ModelSystems).before(PhysicsSystems),
            settle.after(PhysicsSystems).before(propagate_transforms),
        )
            .run_if(|physics: Option<Res<Physics>>| physics.is_some_and(|p| !p.is_flat())),
    );
    app.world_mut()
        .add_observer(|t: On<Remove<Ragdoll>>, mut commands: Commands| {
            let figure = t.entity;
            commands.queue(move |world: &mut World| {
                if let Ok(mut figure) = world.get_entity_mut(figure) {
                    figure.despawn_related::<Limbs>().remove::<LimpPose>();
                }
            });
        });
}

/// Where physics has, or had, the bones of a figure.
#[derive(Component)]
struct LimpPose {
    ragdoll: quasar_animation::Ragdoll,
    /// The bodies, in the order of the ragdoll's.
    limbs: Vec<Entity>,
    /// Where they were and are, in the model's space.
    places: [Vec<Place>; 2],
    /// How much they count, before the last tick and after it.
    weight: [f32; 2],
}

/// The figures whose bones physics moves, or moved a moment ago.
pub(crate) fn limp(world: &mut World) -> Vec<Entity> {
    let mut found = world.query_filtered::<Entity, With<LimpPose>>();
    found.iter(world).collect()
}

/// What that does to the bones of one, `ahead` of the last tick.
pub(crate) fn steps(world: &World, figure: Entity, ahead: f32) -> Vec<BoneStep> {
    let Some(pose) = world.get::<LimpPose>(figure) else {
        return Vec::new();
    };
    let [before, now] = &pose.places;
    let places = now.iter().zip(before).map(|(n, b)| n.blended(*b, ahead));
    let places: Vec<Place> = places.collect();
    let weight = pose.weight[1] + (pose.weight[0] - pose.weight[1]) * ahead;
    let eased = weight * weight * (3.0 - 2.0 * weight);
    pose.ragdoll.steps(&places, eased)
}

/// `PostTick`, before physics: bodies for who goes limp, none for who gets up.
fn fall(world: &mut World, mut printed: Local<HashSet<(Entity, String)>>) {
    let dt = world.resource::<Clock>().step_duration().as_secs_f32();
    let mut figures = world.query::<(Entity, &Ragdoll, Has<Limbs>)>();
    let figures: Vec<_> = (figures.iter(world))
        .map(|(e, ragdoll, has)| (e, ragdoll.limp, has, ragdoll.blend))
        .collect();
    for (figure, limp, has_limbs, blend) in figures {
        if limp && !has_limbs {
            if let Err(why) = start(world, figure, dt)
                && printed.insert((figure, why.clone()))
            {
                eprintln!("Ragdoll: {why}");
            }
            continue;
        }
        if limp || world.get::<LimpPose>(figure).is_none() {
            continue;
        }
        if has_limbs {
            world.entity_mut(figure).despawn_related::<Limbs>();
        }
        let Some(mut pose) = world.get_mut::<LimpPose>(figure) else {
            continue;
        };
        pose.limbs.clear();
        pose.places[0] = pose.places[1].clone();
        let less = if blend > 0.0 { dt / blend } else { 1.0 };
        pose.weight = [pose.weight[1], (pose.weight[1] - less).max(0.0)];
        if pose.weight[0] <= 0.0 {
            world.entity_mut(figure).remove::<LimpPose>();
        }
    }
    let mut marked = world.query::<(Entity, &Limp)>();
    let marked: Vec<_> = marked.iter(world).map(|(e, l)| (e, l.figure)).collect();
    for (entity, figure) in marked {
        if world.get::<Limbs>(figure).is_none() {
            world.entity_mut(entity).remove::<Limp>();
        }
    }
}

/// The entity that a figure stands with: the character or body it is on, or
/// itself.
fn stands_with(world: &World, figure: Entity) -> Entity {
    let above = |e: &Entity| world.get::<ChildOf>(*e).map(ChildOf::parent);
    let mut all = std::iter::successors(Some(figure), above);
    let moves = |e: &Entity| {
        let e = world.entity(*e);
        e.contains::<Character>() || e.contains::<Body>()
    };
    all.find(moves).unwrap_or(figure)
}

/// How fast a figure goes as a whole.
fn speed(world: &World, figure: Entity, with: Entity, dt: f32) -> Vec3 {
    if let Some(state) = world.get::<CharacterState>(with) {
        return state.velocity + state.carried;
    }
    if world.get::<Body>(with).is_some() {
        return world.get::<Velocity>(with).map_or(Vec3::ZERO, |v| v.linear);
    }
    let motion = world.get::<RootMotion>(figure);
    let moved = world.get::<RootMoved>(figure);
    match motion.zip(moved) {
        Some((motion, moved)) if motion.moves == RootMoves::Transform => {
            global(world, figure).transform_vector3(moved.translation) / dt
        }
        _ => Vec3::ZERO,
    }
}

/// Makes the bodies of a figure, on their way as its bones just were.
fn start(world: &mut World, figure: Entity, dt: f32) -> Result<(), String> {
    let Some((model, poses)) = poses_now(world, figure) else {
        // Its model isn't there (yet), which others say.
        return Ok(());
    };
    let settings = world.get::<Ragdoll>(figure).cloned().unwrap_or_default();
    let ragdoll = bodies_of(&model, &settings)?;
    let Some(rig) = model.rig() else {
        return Ok(());
    };
    // From where the last tick left it to where the clips would take it in
    // this one, which physics does from here on.
    let [next, now] = poses.map(|pose| ragdoll.places(rig.skeleton(), &pose));

    let with = stands_with(world, figure);
    let speed = speed(world, figure, with, dt);
    let level = world.get::<InLevel>(figure).copied().unwrap_or_default();
    let feel = world.get::<Collider>(with).cloned().unwrap_or_default();
    let base = global(world, figure);
    let size = base.to_scale_rotation_translation().0.abs().element_sum() / 3.0;
    if !base.is_finite() || size <= 0.0 {
        return Ok(());
    }
    let volume: f32 = ragdoll.bodies().iter().map(RagdollBody::volume).sum();
    let mut limbs: Vec<Entity> = Vec::with_capacity(now.len());
    let mut placed: Vec<Affine3A> = Vec::with_capacity(now.len());
    for (index, body) in ragdoll.bodies().iter().enumerate() {
        let [here, there] = [&now, &next].map(|places| in_world(base, &places[index]));
        let middle = |(at, turn): (Vec3, Quat)| at + turn * (body.middle() * size);
        let spin = (there.1 * here.1.inverse()).normalize();
        let spin = if spin.w < 0.0 { -spin } else { spin };
        let velocity = Velocity {
            linear: speed + (middle(there) - middle(here)) / dt,
            angular: spin.to_scaled_axis() / dt * (180.0 / std::f32::consts::PI),
        };
        let place = Affine3A::from_rotation_translation(here.1, here.0);
        let above = body.parent.map_or(Affine3A::IDENTITY, |p| placed[p]);
        let (_, rotation, translation) = (above.inverse() * place).to_scale_rotation_translation();
        placed.push(place);
        let bone = rig.skeleton().bones()[body.bone].name.clone();
        let mut limb = world.spawn((
            Name::new(bone.clone()),
            Transform {
                translation,
                rotation,
                ..Transform::IDENTITY
            },
            GlobalTransform(place),
            level,
            velocity,
            Body {
                mass: settings.mass.max(0.0) * body.volume() / volume,
                turn_drag: 0.5,
                joint_steps: JOINT_STEPS,
                ..Body::default()
            },
            Collider {
                shape: ColliderShape::Capsule {
                    radius: body.radius * size,
                    height: (body.length + body.radius * 2.0) * size,
                },
                offset: (body.middle() * size).to_array(),
                trigger: false,
                one_way: false,
                climb: false,
                ..feel.clone()
            },
        ));
        if let Some(parent) = body.parent {
            limb.insert((ChildOf(limbs[parent]), joint(body)));
        }
        let limb = limb.insert(LimbOf { figure, bone }).id();
        limbs.push(limb);
    }
    world.entity_mut(with).insert(Limp { figure });
    world.entity_mut(figure).insert(LimpPose {
        ragdoll,
        limbs,
        places: [now.clone(), now],
        weight: [1.0; 2],
    });
    Ok(())
}

fn in_world(base: Affine3A, place: &Place) -> (Vec3, Quat) {
    let (at, turn, _) = place.to_glam();
    let above = base.to_scale_rotation_translation().1;
    (base.transform_point3(at), (above * turn).normalize())
}

fn joint(body: &RagdollBody) -> Joint {
    let joint = match body.limit {
        BoneLimit::Cone { swing, twist } => JointKind::Ball {
            axis: [0.0, 1.0, 0.0],
            swing: Some(swing),
            twist: Some(twist),
        },
        // Equal limits would be none.
        BoneLimit::Hinge { axis, range } => JointKind::Hinge {
            axis,
            limits: [range[0], range[1].max(range[0] + 0.1)],
        },
    };
    Joint {
        joint,
        rest: Some(body.rest),
        ..Joint::default()
    }
}

/// How far below an entity's place the lowest point of its collider is.
fn below(collider: Option<&Collider>) -> f32 {
    let Some(collider) = collider else { return 0.0 };
    let half = match &collider.shape {
        ColliderShape::Auto => return 0.0,
        ColliderShape::Box { size } => size[1] / 2.0,
        ColliderShape::Sphere { radius } => *radius,
        ColliderShape::Capsule { height, .. } | ColliderShape::Cylinder { height, .. } => {
            height / 2.0
        }
    };
    half - collider.offset[1]
}

/// The most that a figure turns along with its limp body in a second, in
/// degrees. Someone head down faces no way in particular.
const TURNS: f32 = 360.0;

/// `PostTick`, after physics: finds the pose that the bodies are in, and puts
/// the figure where they lie.
fn settle(world: &mut World) {
    let dt = world.resource::<Clock>().step_duration().as_secs_f32();
    let mut figures = world.query_filtered::<Entity, (With<LimpPose>, With<Limbs>)>();
    let figures: Vec<Entity> = figures.iter(world).collect();
    for figure in figures {
        let Some(mut pose) = world.entity_mut(figure).take::<LimpPose>() else {
            continue;
        };
        let bodies: Option<Vec<Affine3A>> = (pose.limbs.iter())
            .map(|limb| world.get::<Transform>(*limb).map(|_| global(world, *limb)))
            .collect();
        if let Some(bodies) = bodies.filter(|all| all.iter().all(Affine3A::is_finite)) {
            follow(world, figure, &pose, &bodies, dt);
            let base = global(world, figure);
            let above = base.to_scale_rotation_translation().1.inverse();
            let base = base.inverse();
            let now = bodies.iter().map(|body| {
                let (_, turn, at) = body.to_scale_rotation_translation();
                let at = base.transform_point3(at);
                Place::from_glam(at, (above * turn).normalize(), Vec3::ONE)
            });
            let now = now.collect();
            let [before, last] = &mut pose.places;
            *before = std::mem::replace(last, now);
        }
        world.entity_mut(figure).insert(pose);
    }
}

/// Puts a figure below its hips, on what its body lies on, facing like it.
fn follow(world: &mut World, figure: Entity, pose: &LimpPose, bodies: &[Affine3A], dt: f32) {
    let with = stands_with(world, figure);
    if world.get::<Replica>(with).is_some() && world.get::<Mine>(with).is_none() {
        return;
    }
    let size = global(world, figure).to_scale_rotation_translation().0;
    let size = size.abs().element_sum() / 3.0;
    let lowest = |(at, body): (&Affine3A, &RagdollBody)| {
        let end = at.transform_point3(Vec3::Y * body.length * size);
        at.translation.y.min(end.y) - body.radius * size
    };
    let parts = pose.ragdoll.bodies();
    let lowest = bodies.iter().zip(parts).map(lowest);
    let ground = lowest.fold(f32::INFINITY, f32::min);

    let (scale, turn, _) = global(world, with).to_scale_rotation_translation();
    let hips = &bodies[0];
    let mut at = Vec3::from(hips.translation);
    at.y = ground + below(world.get::<Collider>(with)) * scale.y.abs();
    // How the hips are turned from how they stand, around the way up.
    let hips = hips.to_scale_rotation_translation().1 * parts[0].rest.inverse();
    let around = Quat::from_xyzw(0.0, hips.y, 0.0, hips.w);
    let facing = global(world, figure).to_scale_rotation_translation().1;
    let mut turn = turn;
    if around.length_squared() > 0.1 {
        let by = around.normalize() * facing.inverse();
        let by = Quat::IDENTITY.rotate_towards(by, (TURNS * dt).to_radians());
        turn = by * turn;
    }
    put(world, with, at, turn);
}
