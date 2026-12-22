//! Creatures that wander about, and the gates between the two worlds.
//!
//! The engine does the hard part: a creature is saved with the ground it
//! stands on, sleeps when that is unloaded and wakes up when it is back.
use crate::game::Game;
use crate::terrain::Terrain;
use crate::world::Rules;
use quasar_components::position::Origins;
use quasar_components::voxel::VoxelWorld;
use quasar_components::{
    InLevel, LevelCommands, Levels, Mesh, Persistent, Resting, Shared, Transform,
};
use quasar_core::noise::hash_u64;
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_math::{IVec3, Quat, Vec3};
use quasar_runtime::Clock;
use quasar_systems::saves::Sleepers;
use quasar_systems::voxel::Voxels;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

/// Columns along the side of a piece of land that gets creatures of its own.
const LAND: i32 = 4;
const SPEED: f32 = 1.6;
const FALL: f32 = 12.0;
const DT: f32 = 1.0 / 60.0;
/// Half as wide as a creature, and its height.
const SIZE: (f32, f32) = (0.3, 0.7);

/// Walks about, up and down single blocks.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform, Persistent, Traveller, Shared)]
pub struct Creature {
    /// Radians to the right of north.
    pub heading: f32,
    /// Its own source of chance.
    pub chance: u64,
}

/// Goes through gates.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Traveller;

/// On a traveller that came through a gate, until it steps out of it.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JustCame;

/// Leads to the gate of another level that leads back here.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Gate {
    /// The level's name; empty for the main one.
    pub to: String,
}

/// How many creatures there are for every piece of land (a resource).
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct Herd(pub u32);

/// Which land has had its creatures (a resource, saved with the game).
#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settled {
    /// By level, east and south.
    pub land: BTreeSet<(String, i32, i32)>,
    /// Creatures that were ever made.
    pub born: u64,
}

/// Lets creatures appear where nobody was before.
pub(crate) fn settle(
    herd: Res<Herd>,
    mut settled: ResMut<Settled>,
    worlds: Query<(&Voxels, &Rules, &InLevel)>,
    levels: Levels,
    origins: Res<Origins>,
    clock: Res<Clock>,
    mut commands: Commands,
) {
    if herd.0 == 0 || !clock.tick().is_multiple_of(8) {
        return;
    }
    for (voxels, rules, level) in &worlds {
        let name = levels.name(*level);
        let lands: BTreeSet<(i32, i32)> = voxels
            .columns()
            .into_iter()
            .map(|(x, z)| (x.div_euclid(LAND), z.div_euclid(LAND)))
            .collect();
        for (x, z) in lands {
            let land = (name.to_owned(), x, z);
            let mut columns = (0..LAND * LAND).map(|i| (x * LAND + i % LAND, z * LAND + i / LAND));
            if settled.land.contains(&land) || !columns.all(|(x, z)| voxels.has_column(x, z)) {
                continue;
            }
            settled.land.insert(land);
            for i in 0..herd.0 {
                let of = rules.terrain.seed ^ (u64::from(i) << 48);
                let chance = hash_u64(of ^ hash_u64((x as u64) << 32 | u64::from(z as u32)));
                let side = (LAND * 16) as u64;
                let cell = |n: i32, chance: u64| n * LAND * 16 + (chance % side) as i32;
                let (cx, cz) = (cell(x, chance), cell(z, chance >> 20));
                let ground = IVec3::new(cx, rules.terrain.height(cx, cz) + 1, cz);
                let at = ground.as_dvec3() + 0.5 * quasar_math::DVec3::new(1.0, 0.0, 1.0);
                let creature = Creature {
                    heading: (chance % 628) as f32 / 100.0,
                    chance,
                };
                let shade = 0.6 + (chance % 40) as f32 / 100.0;
                let look = Mesh {
                    color: [shade, shade * 0.75, shade * 0.6, 1.0],
                    ..Mesh::default()
                };
                let place = Transform {
                    translation: origins.to_local(*level, at) + Vec3::Y * SIZE.1 / 2.0,
                    scale: Vec3::new(SIZE.0 * 2.0, SIZE.1, SIZE.0 * 2.0),
                    ..Transform::default()
                };
                let mut new = commands.spawn((creature, place, look));
                if let Some(level) = level.entity() {
                    new.insert(ChildOf(level));
                }
                settled.born += 1;
            }
        }
    }
}

/// One tick of every creature that is awake.
pub(crate) fn wander(
    worlds: Query<(&Voxels, &Rules, &InLevel)>,
    origins: Res<Origins>,
    mut creatures: Query<(&mut Creature, &mut Transform, &InLevel)>,
) {
    for (voxels, rules, level) in &worlds {
        let base = origins.of(*level).as_ivec3();
        let is_free = |at: Vec3| {
            let (half, high) = (Vec3::new(SIZE.0, 0.0, SIZE.0), Vec3::Y * SIZE.1);
            !rules.collides(voxels, base, (at - half, at + half + high))
        };
        for (mut creature, mut place, _) in creatures.iter_mut().filter(|(.., l)| *l == level) {
            // Now and then it goes another way.
            creature.chance = hash_u64(creature.chance);
            if creature.chance.is_multiple_of(200) {
                creature.heading += ((creature.chance >> 32) % 300) as f32 / 100.0 - 1.5;
            }
            let middle = Vec3::Y * SIZE.1 / 2.0;
            let at = place.translation - middle;
            let (sin, cos) = creature.heading.sin_cos();
            let down = at - Vec3::Y * FALL * DT;
            let there = at + Vec3::new(sin, 0.0, -cos) * SPEED * DT;
            let to = if is_free(down) {
                down
            } else if is_free(there) {
                there
            } else if is_free(there + Vec3::Y) {
                there + Vec3::Y
            } else {
                creature.heading += 1.7;
                at
            };
            place.translation = to + middle;
            place.rotation = Quat::from_rotation_y(-creature.heading);
        }
    }
}

type New = Or<(Added<Gate>, Changed<VoxelWorld>)>;
type AnyGate<'a> = (Entity, &'a Gate, &'a InLevel, &'a mut Transform);

/// Puts gates on the ground of their worlds.
pub(crate) fn place_gates(
    game: Res<Game>,
    changed: Query<(), New>,
    worlds: Query<(&VoxelWorld, &InLevel), Allow<Resting>>,
    origins: Res<Origins>,
    mut gates: Query<AnyGate, Allow<Resting>>,
) {
    if changed.is_empty() {
        return;
    }
    for (world, level) in &worlds {
        let terrain: Terrain = game.terrain(world);
        for (.., mut at) in gates.iter_mut().filter(|(_, _, l, _)| *l == level) {
            let cell = origins.to_world(*level, at.translation).floor();
            let ground = terrain.height(cell.x as i32, cell.z as i32) + 1;
            let y = (f64::from(ground) - origins.of(*level).y) as f32 + at.scale.y / 2.0;
            if at.translation.y != y {
                at.translation.y = y;
            }
        }
    }
}

type Comer<'a> = (Entity, &'a Transform, &'a InLevel, Has<JustCame>);

/// Takes whoever walks into a gate to the other one.
pub(crate) fn pass_gates(
    gates: Query<(&Gate, &InLevel, &Transform), Allow<Resting>>,
    travellers: Query<Comer, (With<Traveller>, Without<Gate>)>,
    levels: Levels,
    mut commands: Commands,
) {
    for (gate, here, frame) in &gates {
        for (entity, at, level, came) in &travellers {
            let off = (at.translation - frame.translation).abs();
            let inside = level == here && (off * 2.0).cmple(frame.scale).all();
            if !inside || came {
                continue;
            }
            let back = gates.iter().find(|(other, there, _)| {
                levels.name(**there) == gate.to && other.to == levels.name(*here)
            });
            let Some((_, there, other)) = back else {
                continue;
            };
            // As far from the ground as here.
            let to = Transform {
                translation: other.translation + (at.translation - frame.translation),
                ..*at
            };
            commands
                .entity(entity)
                .move_to_level(*there, to)
                .insert(JustCame);
        }
    }
    for (entity, at, level, came) in &travellers {
        let inside = gates.iter().any(|(_, here, frame)| {
            let off = (at.translation - frame.translation).abs();
            level == here && (off * 2.0).cmple(frame.scale).all()
        });
        if came && !inside {
            commands.entity(entity).remove::<JustCame>();
        }
    }
}

/// Counts the creatures in a save, each once. A thing that sleeps with its
/// land is a line of `things/<level>/<x>.<z>.jsonl` that begins with its
/// `"id"`. In `world.json` is what never sleeps: the player, and who went
/// through a gate to land that nobody has seen.
pub fn count_saved(save: &Path) -> std::io::Result<usize> {
    let mut found = BTreeSet::new();
    for level in std::fs::read_dir(save.join("things"))? {
        for file in std::fs::read_dir(level?.path())? {
            let text = std::fs::read_to_string(file?.path())?;
            let creatures = text.lines().filter(|l| l.contains("\"Creature\":"));
            found.extend(creatures.filter_map(|l| Some(l.split('"').nth(3)?.to_owned())));
        }
    }
    let others = std::fs::read_to_string(save.join("world.json"))?;
    Ok(found.len() + others.matches("\"Creature\":").count())
}

/// Counts creatures: awake, asleep in memory and ever made. Those that sleep
/// far away are only in the save: see [`count_saved`].
pub fn census(world: &mut World) -> (usize, usize, u64) {
    let mut all = world.query_filtered::<(), (With<Creature>, Allow<Resting>)>();
    let awake = all.iter(world).count();
    let asleep = world.resource::<Sleepers>().count();
    (awake, asleep, world.resource::<Settled>().born)
}
