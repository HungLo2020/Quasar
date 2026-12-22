//! Worlds that change bit by bit: moves [`WorldValues`] on, tells when a
//! stage is reached and changes what their files link them to.
//!
//! A file of rules, here for one value that turns a bare planet green:
//!
//! ```json
//! {
//!   "format": 1,
//!   "values": { "life": { "range": [0, 1] } },
//!   "links": [
//!     { "value": "life", "entity": "Sky", "field": "Sky.day.top",
//!       "points": [[0, [0.5, 0.25, 0.1]], [0.6, [0.1, 0.25, 0.6]]] },
//!     { "value": "life", "entity": "Land", "field": "Terrain.amounts.grass",
//!       "points": [[0.3, 0], [0.9, 1]] },
//!     { "value": "life", "entity": "Sea", "field": "Transform.translation.1",
//!       "points": [[0.2, -30], [0.7, 0]] }
//!   ],
//!   "stages": [ { "name": "First rain", "value": "life", "at": 0.2 } ]
//! }
//! ```
//!
//! `entity` is the `Name` of one or more entities; without it, the field is
//! one of the entity with the values, or of a resource. Between two points
//! numbers go evenly from one to the other, also those in lists and colors.
//! Anything else, such as a file name, changes when its point is reached.
//! With `"seen": true` a link follows the value at the camera, which
//! [areas](WorldValues::area) change where they are.
//!
//! The values of a [level](quasar_components::Level) only change what is in
//! it, and those of the main one what is anywhere.
use crate::eye::Eye;
use crate::files::Files;
use quasar_components::{AssetRoot, GlobalTransform, InLevel, MotionSystems};
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::prelude::*;
use quasar_ecs::system::{SystemParam, SystemState};
use quasar_math::Vec3;
use quasar_reflect::{Kind, TypeRegistry, reflect_get, reflect_resource};
use quasar_reflect::{reflect_set, reflect_set_resource};
use quasar_runtime::Clock;
use quasar_runtime::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub use quasar_components::{StageReached, ValueMove, WorldValues};

/// What a value may be.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ValueRule {
    pub range: [f64; 2],
    /// Where it begins.
    pub start: f64,
}

impl Default for ValueRule {
    fn default() -> Self {
        Self {
            range: [f64::MIN, f64::MAX],
            start: 0.0,
        }
    }
}

/// A field that follows a value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueLink {
    pub value: String,
    /// The `Name` of what has the field.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub entity: String,
    /// `Component.field.field`, as in scenes and remote control.
    pub field: String,
    /// What the field is at some values, the lowest first.
    pub points: Vec<(f64, Value)>,
    /// It follows the value where the camera is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seen: bool,
}

/// Something to celebrate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueStage {
    pub name: String,
    pub value: String,
    pub at: f64,
}

/// A file of [`WorldValues::rules`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueRules {
    pub format: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, ValueRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<ValueLink>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<ValueStage>,
}

impl ValueRules {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let rules: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if rules.format != 1 {
            return Err(format!("format {} is newer than this Quasar", rules.format));
        }
        for (name, rule) in &rules.values {
            if rule.range[0] > rule.range[1] {
                return Err(format!("{name}: its range must go up"));
            }
        }
        for link in &rules.links {
            let rising = link.points.windows(2).all(|p| p[0].0 < p[1].0);
            if link.points.is_empty() || !rising {
                return Err(format!("{}: its points must go up", link.field));
            }
        }
        Ok(rules)
    }

    fn clamp(&self, name: &str, value: f64) -> f64 {
        let range = self.values.get(name).copied().unwrap_or_default().range;
        value.clamp(range[0], range[1])
    }
}

impl ValueLink {
    /// What the field is at a value.
    pub fn at(&self, value: f64) -> Value {
        let next = self.points.partition_point(|(at, _)| *at <= value);
        let Some((from, a)) = next.checked_sub(1).map(|i| &self.points[i]) else {
            return self.points[0].1.clone();
        };
        let Some((to, b)) = self.points.get(next) else {
            return a.clone();
        };
        between(a, b, (value - from) / (to - from))
    }
}

fn between(a: &Value, b: &Value, t: f64) -> Value {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap_or(0.0), y.as_f64().unwrap_or(0.0));
            Value::from(x + (y - x) * t)
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            x.iter().zip(y).map(|(x, y)| between(x, y, t)).collect()
        }
        (Value::Object(x), Value::Object(y)) => {
            let mix = |(k, x): (&String, &Value)| {
                let mixed = y.get(k).map_or_else(|| x.clone(), |y| between(x, y, t));
                (k.clone(), mixed)
            };
            Value::Object(x.iter().map(mix).collect())
        }
        _ => a.clone(),
    }
}

/// The values at a place, with those of the areas it is in.
#[derive(SystemParam)]
pub struct ValuesAt<'w, 's> {
    all: Query<
        'w,
        's,
        (
            Entity,
            &'static WorldValues,
            Option<&'static GlobalTransform>,
            &'static InLevel,
        ),
    >,
}

impl ValuesAt<'_, '_> {
    /// The values in one level. Asked directly, `ValuesAt` is about the
    /// main one.
    pub fn level(&self, level: InLevel) -> LevelValues<'_> {
        LevelValues { all: self, level }
    }

    /// See [`LevelValues::everywhere`].
    pub fn everywhere(&self, name: &str) -> f64 {
        self.level(InLevel::MAIN).everywhere(name)
    }

    /// See [`LevelValues::at`].
    pub fn at(&self, name: &str, place: Vec3) -> f64 {
        self.level(InLevel::MAIN).at(name, place)
    }
}

/// The [`ValuesAt`] the places of one [level](quasar_components::Level).
#[derive(Clone, Copy)]
pub struct LevelValues<'a> {
    all: &'a ValuesAt<'a, 'a>,
    level: InLevel,
}

impl LevelValues<'_> {
    /// The value of the whole level.
    pub fn everywhere(&self, name: &str) -> f64 {
        let here = self.all.all.iter().filter(|(.., l)| **l == self.level);
        let whole = here.filter(|(_, v, ..)| v.radius <= 0.0);
        whole
            .filter_map(|(_, v, ..)| v.values.get(name))
            .next()
            .copied()
            .unwrap_or(0.0)
    }

    /// The value at a place. An area that has it too takes over towards its
    /// middle; the smallest has the last word.
    pub fn at(&self, name: &str, place: Vec3) -> f64 {
        let mut areas: Vec<_> = self
            .all
            .all
            .iter()
            .filter(|(_, v, _, l)| v.radius > 0.0 && **l == self.level)
            .filter_map(|(e, v, at, _)| {
                let own = *v.values.get(name)?;
                let middle = at.map_or(Vec3::ZERO, |at| at.translation());
                let weight = v.weight(middle.distance(place));
                (weight > 0.0).then_some((v.radius, e, own, weight))
            })
            .collect();
        areas.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        areas
            .into_iter()
            .fold(self.everywhere(name), |value, (_, _, own, weight)| {
                value + (own - value) * f64::from(weight)
            })
    }
}

/// The files of rules, and what went wrong with their links (a resource).
#[derive(Resource, Default)]
pub struct ValueFiles {
    files: Files<Arc<ValueRules>>,
    problems: Vec<String>,
}

impl ValueFiles {
    /// Links whose field could not be found or set.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    fn get(&mut self, root: &AssetRoot, name: &str) -> Option<Arc<ValueRules>> {
        if name.is_empty() {
            return None;
        }
        let read = |text: &str| ValueRules::from_json(text).map(Arc::new);
        self.files.get(&root.0, name, "values", read).cloned()
    }
}

/// `PreTick`: moves values on and finds out which stages are reached.
fn pass(
    clock: Res<Clock>,
    root: Res<AssetRoot>,
    mut files: ResMut<ValueFiles>,
    mut all: Query<(Entity, &mut WorldValues)>,
    mut reached: MessageWriter<StageReached>,
) {
    let step = clock.step_duration().as_secs_f64();
    for (entity, mut values) in &mut all {
        if !values.moves.is_empty() {
            values.pass(step);
        }
        let Some(rules) = files.get(&root, &values.rules) else {
            continue;
        };
        settle(&rules, &mut values);
        for stage in &rules.stages {
            let is = values.get(&stage.value) >= stage.at;
            if is == values.has_reached(&stage.name) {
                continue;
            }
            if is {
                values.stages.insert(stage.name.clone());
            } else {
                values.stages.remove(&stage.name);
            }
            reached.write(StageReached {
                entity,
                stage: stage.name.clone(),
                reached: is,
            });
        }
    }
}

/// Gives values their start, and keeps them in their range.
fn settle(rules: &ValueRules, values: &mut Mut<'_, WorldValues>) {
    for (name, rule) in &rules.values {
        let now = values.values.get(name).copied();
        let right = rules.clamp(name, now.unwrap_or(rule.start));
        if now != Some(right) {
            values.values.insert(name.clone(), right);
        }
    }
}

/// What a link did last.
struct Done {
    value: f64,
    targets: Vec<Entity>,
}

#[derive(Default)]
struct Applied {
    of: HashMap<Entity, (Arc<ValueRules>, Vec<Option<Done>>)>,
    names: HashMap<String, Vec<(Entity, InLevel)>>,
}

/// Something with fields: a component of an entity, or a resource.
type Thing = (Option<Entity>, String);

/// Changes the fields that are linked to values that are not as they were.
/// In the tick for what physics needs, and before drawing for the rest.
#[allow(clippy::type_complexity)]
fn apply(
    world: &mut World,
    mut applied: Local<Applied>,
    state: &mut SystemState<(
        Query<(Entity, &WorldValues, &InLevel)>,
        Query<(Entity, &Name, Option<&InLevel>)>,
        Query<(), Or<(Changed<Name>, Changed<InLevel>)>>,
        RemovedComponents<Name>,
        ValuesAt,
        Eye,
        Res<AssetRoot>,
        ResMut<ValueFiles>,
    )>,
) {
    let mut writes: BTreeMap<Thing, Vec<(String, Value)>> = BTreeMap::new();
    let mut wrong = Vec::new();
    {
        let Ok((all, names, renamed, mut unnamed, at, eye, root, mut files)) = state.get_mut(world)
        else {
            return;
        };
        let other_names = !renamed.is_empty() || unnamed.read().count() > 0;
        if all.is_empty() {
            applied.of.clear();
            applied.names.clear();
            return;
        }
        if other_names || applied.names.is_empty() {
            applied.names.clear();
            for (entity, name, level) in &names {
                let same = applied.names.entry(name.as_str().to_owned());
                let level = level.copied().unwrap_or_default();
                same.or_default().push((entity, level));
            }
        }
        let (seen, eye) = (eye.level(), eye.get().0);
        let Applied { of, names } = &mut *applied;
        of.retain(|e, _| all.contains(*e));
        for (entity, values, level) in &all {
            let Some(rules) = files.get(&root, &values.rules) else {
                of.remove(&entity);
                continue;
            };
            let old = of
                .entry(entity)
                .or_insert_with(|| (rules.clone(), Vec::new()));
            if !Arc::ptr_eq(&old.0, &rules) {
                *old = (rules.clone(), Vec::new());
            }
            old.1.resize_with(rules.links.len(), || None);
            for (link, done) in rules.links.iter().zip(&mut old.1) {
                let value = if link.seen {
                    let here = at.level(*level);
                    if seen == *level {
                        here.at(&link.value, eye)
                    } else {
                        here.everywhere(&link.value)
                    }
                } else {
                    let start = rules.values.get(&link.value).map_or(0.0, |r| r.start);
                    let own = values.values.get(&link.value).copied();
                    rules.clamp(&link.value, own.unwrap_or(start))
                };
                let targets: Vec<Entity> = if link.entity.is_empty() {
                    vec![entity]
                } else {
                    // Those of a level change nothing in others.
                    let named = names.get(&link.entity).into_iter().flatten();
                    named
                        .filter(|(_, l)| *level == InLevel::MAIN || l == level)
                        .map(|(e, _)| *e)
                        .collect()
                };
                let same = |d: &Done| d.value == value && d.targets == targets;
                if done.as_ref().is_some_and(same) {
                    continue;
                }
                if targets.is_empty() {
                    wrong.push(format!("{}: nothing is called that", link.entity));
                }
                let now = link.at(value);
                let (thing, field) = link.field.split_once('.').unwrap_or((&link.field, ""));
                for target in &targets {
                    let writes = writes.entry((Some(*target), thing.into())).or_default();
                    writes.push((field.into(), now.clone()));
                }
                *done = Some(Done { value, targets });
            }
        }
    }
    state.apply(world);
    if writes.is_empty() {
        return;
    }
    let resource = |world: &World, name: &str| {
        let registry = world.get_resource::<TypeRegistry>();
        registry.is_some_and(|r| r.get(name).is_some_and(|r| r.kind() == Kind::Resource))
    };
    for ((entity, name), fields) in writes {
        let entity = entity.filter(|_| !resource(world, &name));
        let read = |world: &World, path: &str| match entity {
            Some(e) => reflect_get(world, e, path),
            None => reflect_resource(world, path),
        };
        let before = match read(world, &name) {
            Ok(before) => before,
            Err(e) => {
                wrong.push(e.to_string());
                continue;
            }
        };
        let mut after = before.clone();
        let mut new = Vec::new();
        for (field, value) in fields {
            match put(&mut after, &field, value) {
                Some(true) => {}
                Some(false) => new.push(format!("{name}.{field}")),
                None => wrong.push(format!("there is no {name}.{field}")),
            }
        }
        if after == before {
            continue;
        }
        let set = match entity {
            Some(e) => reflect_set(world, e, &name, after),
            None => reflect_set_resource(world, &name, after),
        };
        if let Err(e) = set {
            wrong.push(e.to_string());
        }
        // One that was not there may be a new one in a map, or a mistake.
        let lost = new.into_iter().filter(|path| read(world, path).is_err());
        wrong.extend(lost.map(|path| format!("there is no {path}")));
    }
    let mut files = world.resource_mut::<ValueFiles>();
    for problem in wrong {
        if !files.problems.contains(&problem) {
            eprintln!("values: {problem}");
            files.problems.push(problem);
        }
    }
}

/// Puts `new` at a path. `Some(false)` if nothing was there before, `None`
/// if nothing can be there.
fn put(value: &mut Value, path: &str, new: Value) -> Option<bool> {
    let Some((field, rest)) = path.split_once('.') else {
        let slot = match value {
            _ if path.is_empty() => value,
            Value::Object(map) if !map.contains_key(path) => {
                map.insert(path.into(), new);
                return Some(false);
            }
            Value::Object(map) => map.get_mut(path)?,
            Value::Array(items) => items.get_mut(path.parse::<usize>().ok()?)?,
            _ => return None,
        };
        *slot = match (&*slot, new) {
            // Whole numbers stay whole.
            (Value::Number(n), Value::Number(new)) if !n.is_f64() && new.is_f64() => {
                let new = new.as_f64().unwrap_or(0.0);
                Value::from(new.round() as i64)
            }
            (_, new) => new,
        };
        return Some(true);
    };
    match value {
        Value::Object(map) => {
            let next = map
                .entry(field)
                .or_insert_with(|| Value::Object(Map::new()));
            put(next, rest, new)
        }
        Value::Array(items) => put(items.get_mut(field.parse::<usize>().ok()?)?, rest, new),
        _ => None,
    }
}

type Systems = quasar_ecs::schedule::ScheduleConfigs<quasar_ecs::system::ScheduleSystem>;

/// Before what makes something of the fields.
fn early(systems: Systems) -> Systems {
    #[cfg(feature = "sky")]
    let systems = systems.before(crate::sky::SkySystems);
    #[cfg(feature = "terrain")]
    let systems = systems.before(crate::terrain::TerrainSystems);
    #[cfg(feature = "water")]
    let systems = systems.before(crate::water::WaterSystems);
    #[cfg(feature = "tilemap")]
    let systems = systems.before(crate::tilemap::TileMapSystems);
    #[cfg(feature = "particles")]
    let systems = systems.before(crate::particles::ParticleSystems);
    systems
}

/// When values change what they are linked to.
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ValueSystems;

/// Runs [`WorldValues`].
pub struct ValuesPlugin;

impl ValuesPlugin {
    /// Adds it unless it is there.
    pub fn ensure(app: &mut App) {
        if !app.world().contains_resource::<ValueFiles>() {
            app.add_plugins(ValuesPlugin);
        }
    }
}

impl Plugin for ValuesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AssetRoot>()
            .init_resource::<ValueFiles>()
            .add_message::<StageReached>()
            .add_systems(PreTick, early((pass, apply).chain().in_set(ValueSystems)))
            .add_systems(
                Extract,
                early(apply.in_set(ValueSystems).before(MotionSystems)),
            );
    }
}
