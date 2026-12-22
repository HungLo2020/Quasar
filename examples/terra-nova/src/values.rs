//! Numbers with names, such as `life`, that change slowly and take the planet
//! along: moves [`WorldValues`] on, tells when a stage is reached, and
//! changes the fields that `assets/planet.values.json` links them to.
//!
//! ```json
//! {
//!   "values": { "life": { "range": [0, 1] } },
//!   "links": [
//!     { "value": "life", "entity": "sky", "field": "Sky.day.top",
//!       "points": [[0, [0.5, 0.25, 0.1]], [0.6, [0.1, 0.25, 0.6]]] },
//!     { "value": "life", "entity": "sea", "field": "Transform.translation.1",
//!       "points": [[0.2, -30], [0.7, 0]] }
//!   ],
//!   "stages": [ { "name": "First rain", "value": "life", "at": 0.2 } ]
//! }
//! ```
//!
//! `entity` is the `Name` of what has the field. Between two points numbers
//! go evenly from one to the other, also those in lists and colors. Anything
//! else, such as the kinds of weather, changes when its point is reached.
use quasar::components::MotionSystems;
use quasar::prelude::*;
use quasar::reflect::{reflect_get, reflect_set};
use quasar::systems::sky::SkySystems;
use quasar::systems::terrain::TerrainSystems;
use quasar::systems::water::WaterSystems;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Where a value goes by itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ValueMove {
    /// How much it changes in a second. Below 0 it falls.
    pub per_second: f64,
    /// Where it stops.
    pub to: f64,
}

/// The numbers of the planet.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldValues {
    pub values: BTreeMap<String, f64>,
    /// Those that go somewhere by themselves.
    pub moves: BTreeMap<String, ValueMove>,
    /// The stages that are reached.
    pub stages: BTreeSet<String>,
}

impl WorldValues {
    /// 0 if there is no such value.
    pub fn get(&self, name: &str) -> f64 {
        self.values.get(name).copied().unwrap_or(0.0)
    }

    /// Changes a value at once and stops it there.
    pub fn set(&mut self, name: &str, value: f64) {
        self.values.insert(name.into(), value);
        self.moves.remove(name);
    }

    /// Lets a value go evenly to another, in some seconds.
    pub fn go_to(&mut self, name: &str, to: f64, seconds: f64) {
        if seconds <= 0.0 {
            return self.set(name, to);
        }
        let per_second = (to - self.get(name)) / seconds;
        self.moves.insert(name.into(), ValueMove { per_second, to });
    }

    /// Moves everything on.
    pub fn pass(&mut self, seconds: f64) {
        let values = &mut self.values;
        self.moves.retain(|name, go| {
            let value = values.entry(name.clone()).or_default();
            *value += go.per_second * seconds;
            let there = (*value - go.to) * go.per_second >= 0.0;
            if there {
                *value = go.to;
            }
            !there
        });
    }
}

/// A stage was reached, or lost again (a message).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct StageReached {
    pub stage: String,
    /// `false` if the value fell below it again.
    pub reached: bool,
}

/// What a value may be. It begins at the lowest.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueRule {
    pub range: [f64; 2],
}

/// A field that follows a value.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueLink {
    pub value: String,
    /// The `Name` of what has the field.
    pub entity: String,
    /// `Component.field.field`, as in scenes and remote control.
    pub field: String,
    /// What the field is at some values, the lowest first.
    pub points: Vec<(f64, Value)>,
}

/// Something to celebrate.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueStage {
    pub name: String,
    pub value: String,
    pub at: f64,
}

/// The file of rules (a resource).
#[derive(Resource, Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueRules {
    pub values: BTreeMap<String, ValueRule>,
    pub links: Vec<ValueLink>,
    pub stages: Vec<ValueStage>,
}

impl ValueRules {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let rules: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        for link in &rules.links {
            let rising = link.points.windows(2).all(|p| p[0].0 < p[1].0);
            if link.points.is_empty() || !rising {
                return Err(format!("{}: its points must go up", link.field));
            }
        }
        Ok(rules)
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string());
        text.and_then(|text| Self::from_json(&text))
            .map_err(|e| format!("{}: {e}", path.display()))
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
        _ => a.clone(),
    }
}

/// `PreTick`: moves values on and finds out which stages are reached.
fn pass(
    clock: Res<Clock>,
    rules: Res<ValueRules>,
    mut all: Query<&mut WorldValues>,
    mut reached: MessageWriter<StageReached>,
) {
    for mut values in &mut all {
        if !values.moves.is_empty() {
            values.pass(clock.step_duration().as_secs_f64());
        }
        for (name, ValueRule { range }) in &rules.values {
            let now = values.values.get(name).copied();
            let right = now.unwrap_or(range[0]).clamp(range[0], range[1]);
            if now != Some(right) {
                values.values.insert(name.clone(), right);
            }
        }
        for stage in &rules.stages {
            let is = values.get(&stage.value) >= stage.at;
            if is == values.stages.contains(&stage.name) {
                continue;
            }
            if is {
                values.stages.insert(stage.name.clone());
            } else {
                values.stages.remove(&stage.name);
            }
            reached.write(StageReached {
                stage: stage.name.clone(),
                reached: is,
            });
        }
    }
}

/// Changes the fields that are linked to values that are not as they were:
/// in the tick for what physics needs, and before drawing for the rest.
fn apply(
    world: &mut World,
    planets: &mut QueryState<&WorldValues>,
    names: &mut QueryState<(Entity, &Name)>,
    // The entity and the value of each link when it was last applied.
    mut done: Local<Vec<Option<(Entity, f64)>>>,
) {
    let Some(values) = planets.iter(world).next().cloned() else {
        done.clear();
        return;
    };
    world.resource_scope(|world, rules: Mut<ValueRules>| {
        done.resize(rules.links.len(), None);
        // By component, so that each is written once.
        let mut writes: BTreeMap<(Entity, &str), Vec<(&str, Value)>> = BTreeMap::new();
        for (link, done) in rules.links.iter().zip(&mut *done) {
            let mut all = names.iter(world);
            let Some((entity, _)) = all.find(|(_, n)| n.as_str() == link.entity) else {
                continue;
            };
            let now = Some((entity, values.get(&link.value)));
            if *done != now {
                *done = now;
                let (component, field) = link.field.split_once('.').unwrap_or((&link.field, ""));
                let fields = writes.entry((entity, component)).or_default();
                fields.push((field, link.at(values.get(&link.value))));
            }
        }
        for ((entity, component), fields) in writes {
            let write = || {
                let before = reflect_get(world, entity, component).map_err(|e| e.to_string())?;
                let mut after = before.clone();
                for (field, value) in fields {
                    put(&mut after, field, value)
                        .ok_or_else(|| format!("there is no {component}.{field}"))?;
                }
                if after != before {
                    reflect_set(world, entity, component, after).map_err(|e| e.to_string())?;
                }
                Ok::<_, String>(())
            };
            if let Err(e) = write() {
                eprintln!("values: {e}");
            }
        }
    });
}

/// Puts `new` at a path. `None` if nothing can be there.
fn put(value: &mut Value, path: &str, new: Value) -> Option<()> {
    let (field, rest) = path.split_once('.').unwrap_or((path, ""));
    let next = match value {
        Value::Object(map) => map
            .entry(field)
            .or_insert_with(|| Value::Object(Map::new())),
        Value::Array(items) => items.get_mut(field.parse::<usize>().ok()?)?,
        _ => return None,
    };
    if rest.is_empty() {
        *next = new;
        return Some(());
    }
    put(next, rest, new)
}

/// Runs [`WorldValues`]. The game inserts its [`ValueRules`].
pub struct ValuesPlugin;

impl Plugin for ValuesPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<StageReached>()
            .add_systems(
                PreTick,
                (pass, apply)
                    .chain()
                    .before(SkySystems)
                    .before(TerrainSystems)
                    .before(WaterSystems),
            )
            .add_systems(
                Extract,
                apply
                    .before(SkySystems)
                    .before(TerrainSystems)
                    .before(WaterSystems)
                    .before(MotionSystems),
            );
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<WorldValues>()
            .with_default::<WorldValues>();
    }
}
