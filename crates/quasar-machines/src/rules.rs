//! What machines there are, from a readable file or from code.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Something that turns things into others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recipe {
    /// What it takes, by name.
    pub takes: BTreeMap<String, u32>,
    pub makes: BTreeMap<String, u32>,
    /// How long it takes with all the power it needs.
    pub ticks: u32,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            takes: BTreeMap::new(),
            makes: BTreeMap::new(),
            ticks: 20,
        }
    }
}

/// A kind of machine. One with nothing set is good for poles and junctions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MachineKind {
    /// What it can do. Without a choice it does the first it has all for.
    pub recipes: Vec<String>,
    /// How much power it needs each tick while it works.
    pub power: u32,
    /// How much power it gives each tick while it works, or always when it
    /// has no recipes.
    pub gives: u32,
    /// How much power it can store.
    pub battery: u32,
    /// How many things it can hold, for chests.
    pub holds: u32,
    /// How much more fits into the pipes that it is part of.
    pub tank: u32,
}

/// All recipes and kinds of machines of a game.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MachineRules {
    pub recipes: BTreeMap<String, Recipe>,
    pub machines: BTreeMap<String, MachineKind>,
}

impl MachineRules {
    /// Reads and checks a file's text.
    pub fn from_json(json: &str) -> Result<Self, MachineError> {
        let rules: Self =
            serde_json::from_str(json).map_err(|e| MachineError::Rules(e.to_string()))?;
        rules.check()?;
        Ok(rules)
    }

    /// Whether everything that is named is there.
    pub fn check(&self) -> Result<(), MachineError> {
        for (name, kind) in &self.machines {
            for recipe in &kind.recipes {
                if !self.recipes.contains_key(recipe) {
                    let text = format!("machine '{name}': there is no recipe '{recipe}'");
                    return Err(MachineError::Rules(text));
                }
            }
            if kind.holds > 0 && !kind.recipes.is_empty() {
                let text = format!("machine '{name}': it can't both hold things and have recipes");
                return Err(MachineError::Rules(text));
            }
        }
        for (name, recipe) in &self.recipes {
            if recipe
                .takes
                .values()
                .chain(recipe.makes.values())
                .any(|n| *n == 0)
            {
                let text = format!("recipe '{name}': it takes or makes 0 of something");
                return Err(MachineError::Rules(text));
            }
        }
        Ok(())
    }
}

/// Why something didn't work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineError {
    /// The rules have a mistake.
    Rules(String),
    /// There is no such kind of machine, or recipe for it.
    Unknown(String),
    /// The machine is gone.
    Gone,
    /// A machine can't be connected to itself.
    Itself,
    /// A saved state doesn't fit together.
    Saved(String),
}

impl std::fmt::Display for MachineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rules(text) => write!(f, "machine rules: {text}"),
            Self::Unknown(name) => write!(f, "there is no '{name}'"),
            Self::Gone => write!(f, "the machine is gone"),
            Self::Itself => write!(f, "a machine can't be connected to itself"),
            Self::Saved(text) => write!(f, "saved machines: {text}"),
        }
    }
}

impl std::error::Error for MachineError {}

pub(crate) type Item = u16;
pub(crate) type Counts = Vec<(Item, u32)>;

#[derive(Clone, Debug)]
pub(crate) struct Doing {
    pub takes: Counts,
    pub makes: Counts,
    pub ticks: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Kind {
    pub recipes: Vec<u16>,
    pub power: u64,
    pub gives: u64,
    pub battery: u64,
    pub holds: u32,
    pub tank: u64,
}

/// The rules with numbers for names.
#[derive(Clone, Debug, Default)]
pub(crate) struct Compiled {
    pub source: MachineRules,
    pub items: Vec<String>,
    pub item: BTreeMap<String, Item>,
    pub recipes: Vec<Doing>,
    pub recipe_names: Vec<String>,
    pub kinds: Vec<Kind>,
    pub kind_names: Vec<String>,
}

impl Compiled {
    pub fn new(rules: &MachineRules, known: &[String]) -> Self {
        let mut all = Self {
            source: rules.clone(),
            ..Self::default()
        };
        for name in known {
            all.name(name);
        }
        for (name, recipe) in &rules.recipes {
            let mut counts = |from: &BTreeMap<String, u32>| {
                let mut counts: Counts = from.iter().map(|(n, c)| (all.name(n), *c)).collect();
                counts.sort_unstable();
                counts
            };
            let doing = Doing {
                takes: counts(&recipe.takes),
                makes: counts(&recipe.makes),
                ticks: recipe.ticks.max(1),
            };
            all.recipes.push(doing);
            all.recipe_names.push(name.clone());
        }
        for (name, kind) in &rules.machines {
            let number = |r: &String| all.recipe_names.binary_search(r).ok().map(|i| i as u16);
            all.kinds.push(Kind {
                recipes: kind.recipes.iter().filter_map(number).collect(),
                power: kind.power.into(),
                gives: kind.gives.into(),
                battery: kind.battery.into(),
                holds: kind.holds,
                tank: kind.tank.into(),
            });
            all.kind_names.push(name.clone());
        }
        all
    }

    /// The number of an item, which it gets now if it has none.
    pub fn name(&mut self, name: &str) -> Item {
        if let Some(item) = self.item.get(name) {
            return *item;
        }
        let item = Item::try_from(self.items.len()).expect("more than 65536 kinds of items");
        self.items.push(name.to_owned());
        self.item.insert(name.to_owned(), item);
        item
    }

    pub fn kind(&self, name: &str) -> Option<u16> {
        self.kind_names
            .binary_search_by(|n| n.as_str().cmp(name))
            .ok()
            .map(|i| i as u16)
    }

    pub fn recipe(&self, name: &str) -> Option<u16> {
        self.recipe_names
            .binary_search_by(|n| n.as_str().cmp(name))
            .ok()
            .map(|i| i as u16)
    }
}
