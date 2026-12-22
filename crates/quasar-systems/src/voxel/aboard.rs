//! Who and what is on a ship, and ships that go to another level.
use super::{VoxelGrids, VoxelWorld, Voxels};
use quasar_components::physics::{Body, Character, Velocity};
use quasar_components::{GlobalTransform, InLevel, Level, Transform, level};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_math::{Affine3A, DVec3, IVec3, Vec3};

/// The [`whole`](VoxelWorld::whole) grids that are `entity` or below it.
pub(crate) fn grids_in(world: &World, entity: Entity) -> Vec<Entity> {
    let is_whole = |e: &Entity| world.get::<VoxelWorld>(*e).is_some_and(|w| w.whole);
    let mut all = below(world, entity);
    all.retain(is_whole);
    all
}

/// An entity and everything below it that is in its level.
fn below(world: &World, entity: Entity) -> Vec<Entity> {
    let mut all = vec![entity];
    let mut next = 0;
    while let Some(entity) = all.get(next) {
        let children = world.get::<Children>(*entity).into_iter().flatten();
        all.extend(children.filter(|c| world.get::<Level>(**c).is_none()));
        next += 1;
    }
    all
}

/// The box of cells with blocks of a grid: its first corner, and the one
/// after its last cell.
pub(crate) fn cells(world: &World, grid: Entity) -> Option<(DVec3, DVec3)> {
    let known = world.get_resource::<VoxelGrids>();
    known.and_then(|k| k.cells(grid)).or_else(|| {
        let (lo, hi) = world.get::<Voxels>(grid)?.bounds()?;
        Some((lo.as_dvec3(), (hi + 1).as_dvec3()))
    })
}

/// How far a point of its level is from the box with a grid's blocks.
#[cfg(feature = "multiplayer")]
pub(crate) fn distance_to(world: &World, grid: Entity, point: Vec3) -> Option<f32> {
    let (lo, hi) = cells(world, grid)?;
    let at = world.get::<GlobalTransform>(grid)?.0;
    let inside = at.inverse().transform_point3(point);
    let nearest = inside.clamp(lo.as_vec3(), hi.as_vec3());
    let nearest = at.transform_point3(nearest);
    nearest.is_finite().then(|| nearest.distance(point))
}

/// Who and what is on a thing made of blocks without being part of it:
/// everything with a [`Character`] or a [`Body`] whose middle has one of its
/// blocks straight below it, and is in the ship or up to two units above it.
/// For [`carry_to_level`].
pub fn aboard(world: &mut World, ship: Entity) -> Vec<Entity> {
    /// How much there is of someone above the deck they stand on.
    const TALL: f32 = 2.0;
    let hulls: Vec<(Entity, Affine3A, Vec3, Vec3)> = grids_in(world, ship)
        .into_iter()
        .filter_map(|grid| {
            let (lo, hi) = cells(world, grid)?;
            let at = crate::global(world, grid);
            let block = at.matrix3.y_axis.length();
            let (lo, mut hi) = (lo.as_vec3(), hi.as_vec3());
            hi.y += TALL / block.max(f32::MIN_POSITIVE);
            Some((grid, at.inverse(), lo, hi))
        })
        .collect();
    let level = world.get::<InLevel>(ship).copied().unwrap_or_default();
    let mut all = world.query_filtered::<(Entity, &InLevel, &GlobalTransform), (
        Or<(With<Character>, With<Body>)>,
        Allow<quasar_components::Resting>,
    )>();
    let mut found: Vec<Entity> = all
        .iter(world)
        .filter(|(_, l, _)| **l == level)
        .filter(|(_, _, at)| {
            hulls.iter().any(|(grid, inside, lo, hi)| {
                let at = inside.transform_point3(at.translation());
                if !(at.cmpge(*lo).all() && at.cmple(*hi).all()) {
                    return false;
                }
                let (cell, bottom) = (at.floor().as_ivec3(), lo.y as i32);
                let mut down = (bottom..=cell.y).map(|y| IVec3::new(cell.x, y, cell.z));
                let voxels = world.get::<Voxels>(*grid);
                voxels.is_some_and(|v| down.any(|c| v.block(c) != quasar_voxel::AIR))
            })
        })
        .map(|(e, ..)| e)
        .collect();
    let above = |e: Entity| world.get::<ChildOf>(e).map(ChildOf::parent);
    let of = |e: Entity| std::iter::successors(Some(e), move |e| above(*e));
    // Part of the ship, or carrying it.
    let own: Vec<Entity> = of(ship).collect();
    found.retain(|e| !own.contains(e) && !of(*e).any(|a| a == ship));
    // Whoever holds something takes it along.
    let all = found.clone();
    found.retain(|e| !of(*e).skip(1).any(|a| all.contains(&a)));
    found.sort_unstable();
    found
}

/// Moves a ship, or anything else, to `at` in another level (or the same),
/// with everything below it: joined parts, crew in their seats, their
/// speeds. `riders` come along too and are where they were on it; [`aboard`]
/// finds them. All of it happens at once, so nothing is ever in two levels or
/// in none, in a save neither. The ship keeps its entity and its IDs.
///
/// `at` is in the numbers of that level, as for
/// [`move_to_level`](quasar_components::level::LevelCommands::move_to_level).
/// Nothing happens when the ship or the level is gone.
pub fn carry_to_level(
    world: &mut World,
    ship: Entity,
    to: InLevel,
    at: Transform,
    riders: &[Entity],
) {
    let is_there = to.entity().is_none_or(|l| world.get::<Level>(l).is_some());
    if !is_there || world.get_entity(ship).is_err() {
        return;
    }
    let from = crate::global(world, ship);
    let into = Affine3A::from_scale_rotation_translation(at.scale, at.rotation, at.translation);
    let (_, before, _) = from.to_scale_rotation_translation();
    let turn = (at.rotation * before.inverse()).normalize();
    let carry = into * from.inverse();
    let mut moves = vec![(ship, at)];
    for rider in riders {
        if *rider == ship || world.get_entity(*rider).is_err() {
            continue;
        }
        let own = crate::global(world, *rider);
        let (scale, rotation, _) = own.to_scale_rotation_translation();
        // They stay as large as they are.
        let at = Transform {
            translation: carry.transform_point3(own.translation.into()),
            rotation: (turn * rotation).normalize(),
            scale,
        };
        if at.translation.is_finite() {
            moves.push((*rider, at));
        }
    }
    for (entity, at) in moves {
        for part in below(world, entity) {
            if let Some(mut velocity) = world.get_mut::<Velocity>(part) {
                velocity.linear = turn * velocity.linear;
                velocity.angular = turn * velocity.angular;
            }
        }
        level::move_to_level(world, entity, to, at);
    }
    world.flush();
}
