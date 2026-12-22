//! Worlds that change bit by bit: numbers with names, such as how warm it is
//! or how far the corruption has spread.
use crate::level::InLevel;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Where a value goes by itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueMove {
    /// How much it changes in a second. Below 0 it falls.
    pub per_second: f64,
    /// Where it stops. Without it, it goes on to the end of its range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<f64>,
}

/// Named numbers of a world, or of an area in it. A readable file says what
/// they change: any field of any registered component, such as the color of
/// the sky, the height of the water or how much grass there is. What they
/// mean and what makes them rise is up to the game.
///
/// ```
/// # use quasar_components::WorldValues;
/// let mut world = WorldValues::new("planet.json");
/// // Five minutes for the first plants.
/// world.go_to("life", 0.2, 300.0);
/// // A machine more: it rises faster from now on.
/// world.grow("life", 0.001);
/// assert_eq!(world.get("life"), 0.0);
/// ```
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(InLevel)]
#[serde(default)]
pub struct WorldValues {
    /// A `.json` in the asset folder with ranges, links and stages. Empty is
    /// none: the numbers are then only for the game to read.
    pub rules: String,
    pub values: BTreeMap<String, f64>,
    /// Those that go somewhere by themselves.
    pub moves: BTreeMap<String, ValueMove>,
    /// The stages that are reached.
    pub stages: BTreeSet<String>,
    /// 0 is the whole world. Above it, the values are those of a round area
    /// at the entity's transform.
    pub radius: f32,
    /// How far from its edge inwards an area takes hold, as a part of its
    /// radius.
    pub soft: f32,
}

impl WorldValues {
    pub fn new(rules: impl Into<String>) -> Self {
        Self {
            rules: rules.into(),
            ..Self::default()
        }
    }

    /// An area with values of its own.
    pub fn area(rules: impl Into<String>, radius: f32) -> Self {
        Self {
            radius,
            soft: 0.3,
            ..Self::new(rules)
        }
    }

    /// 0 if there is no such value.
    pub fn get(&self, name: &str) -> f64 {
        self.values.get(name).copied().unwrap_or(0.0)
    }

    /// Changes a value at once and stops it there.
    pub fn set(&mut self, name: &str, value: f64) {
        if value.is_finite() {
            self.values.insert(name.into(), value);
            self.moves.remove(name);
        }
    }

    pub fn add(&mut self, name: &str, more: f64) {
        if more.is_finite() {
            *self.values.entry(name.into()).or_default() += more;
        }
    }

    /// Lets a value go evenly to another, in some seconds.
    pub fn go_to(&mut self, name: &str, to: f64, seconds: f64) {
        if seconds <= 0.0 {
            return self.set(name, to);
        }
        let per_second = (to - self.get(name)) / seconds;
        if per_second.is_finite() {
            let to = Some(to);
            self.moves.insert(name.into(), ValueMove { per_second, to });
        }
    }

    /// Lets a value change by so much a second, until told otherwise. 0
    /// stops it.
    pub fn grow(&mut self, name: &str, per_second: f64) {
        if per_second == 0.0 {
            self.moves.remove(name);
        } else if per_second.is_finite() {
            let to = None;
            self.moves.insert(name.into(), ValueMove { per_second, to });
        }
    }

    pub fn has_reached(&self, stage: &str) -> bool {
        self.stages.contains(stage)
    }

    /// Moves everything on.
    pub fn pass(&mut self, seconds: f64) {
        let values = &mut self.values;
        self.moves.retain(|name, go| {
            let value = values.entry(name.clone()).or_default();
            *value += go.per_second * seconds;
            let there = go.to.filter(|to| (*value - to) * go.per_second >= 0.0);
            if let Some(to) = there {
                *value = to;
            }
            there.is_none()
        });
    }

    /// How much an area counts at some distance from its middle, from 0 to 1.
    pub fn weight(&self, distance: f32) -> f32 {
        if self.radius <= 0.0 {
            return 1.0;
        }
        let soft = (self.soft.clamp(0.0, 1.0) * self.radius).max(1e-3);
        let t = ((self.radius - distance) / soft).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// A stage of [`WorldValues`] was reached, or lost again.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct StageReached {
    pub entity: Entity,
    pub stage: String,
    /// `false` if the value fell below it again.
    pub reached: bool,
}
