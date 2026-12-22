//! Creatures, and the gates between the two worlds.
//!
//! What a creature is stands in a file, `assets/content/base/data/kinds/`:
//! its size and colour, and which of the behaviours here it has. Every
//! behaviour is one small thing that it does on its turn. They act in the
//! order of [`add`]: first those that make up its mind, then gravity, then
//! its legs.
//!
//! The engine does the rest: a creature is saved with the ground it stands
//! on, sleeps when that is unloaded and wakes up when it is back.
use crate::game::Game;
use crate::terrain::Terrain;
use crate::world::{Player, Rules};
use quasar_components::position::Origins;
use quasar_components::voxel::VoxelWorld;
use quasar_components::{
    BehaviourAppExt, Dice, InLevel, Kind, LevelCommands, Levels, Persistent, Resting, Shared,
    Transform,
};
use quasar_core::noise::hash_u64;
// What the derive of `SystemParam` calls it.
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_ecs::system::SystemParam;
use quasar_math::{IVec3, Quat, Vec3};
use quasar_runtime::{App, Clock};
use quasar_systems::content::Content;
use quasar_systems::saves::Sleepers;
use quasar_systems::voxel::Voxels;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

/// Columns along the side of a piece of land that gets creatures of its own.
const LAND: i32 = 4;
/// Blocks per second, faster every second.
const GRAVITY: f32 = 28.0;
/// Nearer to the ground than this is on it.
const TOUCH: f32 = 0.06;

/// The body that its behaviours share: where it is headed and how fast. How
/// large it is says the scale of its [`Transform`].
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Transform, Persistent, Traveller, Shared, Dice)]
#[serde(default)]
pub struct Creature {
    /// Radians to the right of north.
    pub heading: f32,
    /// Blocks per second that it wants to walk.
    pub pace: f32,
    /// Blocks per second upwards.
    pub rise: f32,
    pub on_ground: bool,
}

/// Walks about and changes its mind now and then.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Creature)]
#[serde(default)]
pub struct Wanders {
    pub pace: f32,
    /// Turns once in so many ticks.
    pub turns: u32,
}
impl Default for Wanders {
    fn default() -> Self {
        Self {
            pace: 1.6,
            turns: 200,
        }
    }
}

/// Comes to look at players.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Creature)]
#[serde(default)]
pub struct Curious {
    /// From how far away.
    pub sees: f32,
    /// This near is near enough.
    pub keeps: f32,
}
impl Default for Curious {
    fn default() -> Self {
        Self {
            sees: 10.0,
            keeps: 2.5,
        }
    }
}

/// Runs away from players.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Creature)]
#[serde(default)]
pub struct Shy {
    pub sees: f32,
    pub pace: f32,
}
impl Default for Shy {
    fn default() -> Self {
        Self {
            sees: 6.0,
            pace: 4.0,
        }
    }
}

/// Leaps now and then.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Creature)]
#[serde(default)]
pub struct Hops {
    /// Blocks high.
    pub high: f32,
    /// Once in so many ticks.
    pub every: u32,
}
impl Default for Hops {
    fn default() -> Self {
        Self {
            high: 1.2,
            every: 60,
        }
    }
}

/// Is as heavy as anything else.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Creature)]
pub struct Falls;

/// Goes where it is headed, up and down single blocks, and turns at walls.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Creature)]
pub struct Walks;

/// Has young now and then.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Creature)]
#[serde(default)]
pub struct Breeds {
    /// Once in so many ticks.
    pub every: u32,
    /// Not when there are so many that do.
    pub most: usize,
}
impl Default for Breeds {
    fn default() -> Self {
        Self {
            every: 400,
            most: 48,
        }
    }
}

/// Is gone one day.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Creature)]
#[serde(default)]
pub struct Fades {
    /// In any of so many ticks.
    pub every: u32,
}
impl Default for Fades {
    fn default() -> Self {
        Self { every: 250 }
    }
}

/// The behaviours, in the order in which a creature does them.
pub(crate) fn add(app: &mut App) {
    app.add_behaviour::<Wanders, _>(wander)
        .add_behaviour::<Curious, _>(come_near)
        .add_behaviour::<Shy, _>(run_away)
        .add_behaviour::<Hops, _>(hop)
        .add_behaviour::<Falls, _>(fall)
        .add_behaviour::<Walks, _>(walk)
        .add_behaviour::<Breeds, _>(breed)
        .add_behaviour::<Fades, _>(fade);
}

fn wander(In(me): In<Entity>, mut all: Query<(&Wanders, &mut Creature, &mut Dice)>) {
    let Ok((wanders, mut creature, mut dice)) = all.get_mut(me) else {
        return;
    };
    creature.pace = wanders.pace;
    if is_time(&mut dice, wanders.turns) {
        creature.heading += dice.range_f32(-1.5..1.5);
    }
}

fn is_time(dice: &mut Dice, once_in: u32) -> bool {
    dice.below_u64(u64::from(once_in.max(1))) == 0
}

/// Whom creatures look out for.
type Players<'w, 's> = Query<'w, 's, (&'static Transform, &'static InLevel), With<Player>>;

/// The way to the nearest player in the same level.
fn nearest(players: &Players, from: &Transform, level: &InLevel) -> Option<Vec3> {
    let here = players.iter().filter(|(_, l)| *l == level);
    here.map(|(at, _)| at.translation - from.translation)
        .min_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
}

type Mind<'a, T> = (&'a T, &'a mut Creature, &'a Transform, &'a InLevel);

fn come_near(In(me): In<Entity>, mut all: Query<Mind<Curious>, Without<Player>>, players: Players) {
    let Ok((curious, mut creature, at, level)) = all.get_mut(me) else {
        return;
    };
    if let Some(way) = nearest(&players, at, level).filter(|w| w.length() < curious.sees) {
        creature.heading = way.x.atan2(-way.z);
        if way.length() < curious.keeps {
            creature.pace = 0.0;
        }
    }
}

fn run_away(In(me): In<Entity>, mut all: Query<Mind<Shy>, Without<Player>>, players: Players) {
    let Ok((shy, mut creature, at, level)) = all.get_mut(me) else {
        return;
    };
    if let Some(way) = nearest(&players, at, level).filter(|w| w.length() < shy.sees) {
        creature.heading = (-way.x).atan2(way.z);
        creature.pace = shy.pace;
    }
}

fn hop(In(me): In<Entity>, mut all: Query<(&Hops, &mut Creature, &mut Dice)>) {
    let Ok((hops, mut creature, mut dice)) = all.get_mut(me) else {
        return;
    };
    if creature.on_ground && is_time(&mut dice, hops.every) {
        creature.rise = (2.0 * GRAVITY * hops.high).sqrt();
        creature.on_ground = false;
    }
}

/// The ground that a creature moves on.
#[derive(SystemParam)]
struct Ground<'w, 's> {
    worlds: Query<'w, 's, (&'static Voxels, &'static Rules, &'static InLevel)>,
    origins: Res<'w, Origins>,
    clock: Res<'w, Clock>,
}

impl Ground<'_, '_> {
    /// Whether a creature of that size can be with its middle at `at`.
    fn is_free(&self, level: InLevel, at: Vec3, size: Vec3) -> bool {
        let here = self.worlds.iter().find(|(.., l)| **l == level);
        here.is_some_and(|(voxels, rules, _)| {
            let base = self.origins.of(level).as_ivec3();
            !rules.collides(voxels, base, (at - size / 2.0, at + size / 2.0))
        })
    }

    /// Seconds in a tick.
    fn step(&self) -> f32 {
        self.clock.step_duration().as_secs_f32()
    }
}

type Mover<'a> = (&'a mut Creature, &'a mut Transform, &'a InLevel);

fn fall(In(me): In<Entity>, mut all: Query<Mover, With<Falls>>, ground: Ground) {
    let Ok((mut creature, mut place, level)) = all.get_mut(me) else {
        return;
    };
    let (at, size) = (place.translation, place.scale);
    creature.on_ground =
        creature.rise <= 0.0 && !ground.is_free(*level, at - Vec3::Y * TOUCH, size);
    if creature.on_ground {
        creature.rise = 0.0;
        return;
    }
    creature.rise = (creature.rise - GRAVITY * ground.step()).max(-40.0);
    let there = at + Vec3::Y * creature.rise * ground.step();
    if ground.is_free(*level, there, size) {
        place.translation = there;
    } else {
        creature.rise = 0.0;
    }
}

fn walk(In(me): In<Entity>, mut all: Query<Mover, With<Walks>>, ground: Ground) {
    let Ok((mut creature, mut place, level)) = all.get_mut(me) else {
        return;
    };
    let (at, size) = (place.translation, place.scale);
    let (sin, cos) = creature.heading.sin_cos();
    let there = at + Vec3::new(sin, 0.0, -cos) * creature.pace * ground.step();
    let ways = [there, there + Vec3::Y];
    // Only from the ground can it climb.
    let ways = &ways[..1 + usize::from(creature.on_ground)];
    match ways.iter().find(|to| ground.is_free(*level, **to, size)) {
        Some(to) => place.translation = *to,
        None => creature.heading += 1.7,
    }
    place.rotation = Quat::from_rotation_y(-creature.heading);
}

type Parent<'a> = (
    &'a Breeds,
    &'a Kind,
    &'a mut Dice,
    &'a Transform,
    Option<&'a ChildOf>,
);

fn breed(
    In(me): In<Entity>,
    mut all: Query<Parent>,
    mut settled: ResMut<Settled>,
    mut commands: Commands,
) {
    let Ok((&breeds, _, mut dice, ..)) = all.get_mut(me) else {
        return;
    };
    if !is_time(&mut dice, breeds.every) || all.iter().count() >= breeds.most {
        return;
    }
    if let Ok((_, kind, mut dice, at, level)) = all.get_mut(me) {
        let creature = Creature {
            heading: dice.range_f32(0.0..std::f32::consts::TAU),
            ..Creature::default()
        };
        let mut young = commands.spawn((Kind::new(&*kind.name), creature, *at));
        if let Some(level) = level {
            young.insert(ChildOf(level.parent()));
        }
        settled.born += 1;
    }
}

fn fade(In(me): In<Entity>, mut all: Query<(&Fades, &mut Dice)>, mut commands: Commands) {
    let Ok((fades, mut dice)) = all.get_mut(me) else {
        return;
    };
    if is_time(&mut dice, fades.every) {
        commands.entity(me).despawn();
    }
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

/// Lets creatures appear where nobody was before: those that the tag `wild`
/// names, or in another level the tag with the level's name.
pub(crate) fn settle(
    herd: Res<Herd>,
    mut settled: ResMut<Settled>,
    worlds: Query<(&Voxels, &Rules, &InLevel)>,
    levels: Levels,
    origins: Res<Origins>,
    (clock, content): (Res<Clock>, Res<Content>),
    mut commands: Commands,
) {
    if herd.0 == 0 || !clock.tick().is_multiple_of(8) {
        return;
    }
    for (voxels, rules, level) in &worlds {
        let name = levels.name(*level);
        let kinds = content.tag("kinds", if name.is_empty() { "wild" } else { name });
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
                let kind = kinds.get((chance >> 40) as usize % kinds.len().max(1));
                let Some(kind) = kind.cloned() else {
                    continue;
                };
                let side = (LAND * 16) as u64;
                let cell = |n: i32, chance: u64| n * LAND * 16 + (chance % side) as i32;
                let (cx, cz) = (cell(x, chance), cell(z, chance >> 20));
                let ground = IVec3::new(cx, rules.terrain.height(cx, cz) + 1, cz);
                let at = ground.as_dvec3() + 0.5 * quasar_math::DVec3::new(1.0, 0.0, 1.0);
                let creature = Creature {
                    heading: (chance % 628) as f32 / 100.0,
                    ..Creature::default()
                };
                let at = origins.to_local(*level, at);
                let level = level.entity();
                commands.queue(move |world: &mut World| {
                    let new = put(world, kind, at, (creature, Dice::new(chance)));
                    if let Some(level) = level {
                        world.entity_mut(new).insert(ChildOf(level));
                    }
                });
                settled.born += 1;
            }
        }
    }
}

/// Puts a creature with its feet at `feet`.
pub(crate) fn put(world: &mut World, kind: String, feet: Vec3, with: impl Bundle) -> Entity {
    let new = world.spawn((Kind::new(kind), with)).id();
    let mut new = world.entity_mut(new);
    let mut place = new.get_mut::<Transform>().expect("a creature is somewhere");
    place.translation = feet + Vec3::Y * place.scale.y / 2.0;
    new.id()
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
/// through a gate to land that nobody has seen. Only creatures have
/// [`Dice`].
pub fn count_saved(save: &Path) -> std::io::Result<usize> {
    let mut found = BTreeSet::new();
    for level in std::fs::read_dir(save.join("things"))? {
        for file in std::fs::read_dir(level?.path())? {
            let text = std::fs::read_to_string(file?.path())?;
            let creatures = text.lines().filter(|l| l.contains("\"Dice\":"));
            found.extend(creatures.filter_map(|l| Some(l.split('"').nth(3)?.to_owned())));
        }
    }
    let others = std::fs::read_to_string(save.join("world.json"))?;
    Ok(found.len() + others.matches("\"Dice\":").count())
}

/// Counts creatures: awake, asleep in memory and ever made. Those that sleep
/// far away are only in the save: see [`count_saved`].
pub fn census(world: &mut World) -> (usize, usize, u64) {
    let mut all = world.query_filtered::<(), (With<Creature>, Allow<Resting>)>();
    let awake = all.iter(world).count();
    let asleep = world.resource::<Sleepers>().count();
    (awake, asleep, world.resource::<Settled>().born)
}
