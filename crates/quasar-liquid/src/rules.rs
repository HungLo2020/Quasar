//! The kinds of liquid of a game, in a readable file.
use crate::{FULL, Flow, MOST_KINDS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The kinds of liquid there are, as in a file:
///
/// ```
/// let rules = quasar_liquid::LiquidRules::parse(r##"{
///     "kinds": {
///         "water": { "color": "#2f7fe0b0" },
///         "lava": {
///             "speed": 6, "thinnest": 0.2, "density": 3, "drag": 6,
///             "color": "#ff7a18", "light": "#ff9a50"
///         }
///     }
/// }"##).unwrap();
/// assert_eq!(rules.number("lava"), Some(1));
/// assert_eq!(rules.number("water"), Some(2));
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LiquidRules {
    /// How many cells are looked at in one tick at most. A flood that needs
    /// more gets slower instead of slowing the game.
    pub work: u32,
    /// By name. Their numbers count from 1, in the order of the alphabet.
    pub kinds: BTreeMap<String, LiquidKind>,
}

impl Default for LiquidRules {
    fn default() -> Self {
        Self {
            work: 4000,
            kinds: BTreeMap::new(),
        }
    }
}

/// How one kind of liquid moves and looks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LiquidKind {
    /// How many cells it goes in a second.
    pub speed: f32,
    /// It stops spreading over the ground when it would get thinner than
    /// this part of a cell: small for water, larger for honey.
    pub thinnest: f32,
    /// How heavy it is. Things that weigh less float on it.
    pub density: f32,
    /// How much it slows down what moves in it, a second.
    pub drag: f32,
    /// `#rrggbb` or `#rrggbbaa`.
    pub color: String,
    /// The color of the line on top of it; empty for none.
    pub surface: String,
    /// The color of the light it gives; empty for none.
    pub light: String,
    /// How bright that light is.
    pub light_strength: f32,
}

impl Default for LiquidKind {
    fn default() -> Self {
        Self {
            speed: 30.0,
            thinnest: 0.03,
            density: 1.0,
            drag: 2.0,
            color: "#2f7fe0b0".into(),
            surface: String::new(),
            light: String::new(),
            light_strength: 1.0,
        }
    }
}

/// What is wrong with a file of [`LiquidRules`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiquidError(pub String);

impl std::fmt::Display for LiquidError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LiquidError {}

/// `#rrggbb` or `#rrggbbaa` as numbers from 0 to 255.
fn color(text: &str) -> Option<[u8; 4]> {
    let hex = text.strip_prefix('#')?;
    if !hex.is_ascii() || !matches!(hex.len(), 6 | 8) {
        return None;
    }
    let mut out = [255; 4];
    for (i, v) in out.iter_mut().enumerate().take(hex.len() / 2) {
        *v = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

impl LiquidKind {
    /// Red, green, blue and how solid, from 0 to 255.
    pub fn color(&self) -> [u8; 4] {
        color(&self.color).unwrap_or([255; 4])
    }

    pub fn surface(&self) -> Option<[u8; 4]> {
        color(&self.surface)
    }

    pub fn light(&self) -> Option<[u8; 4]> {
        color(&self.light)
    }

    /// How it moves in a game with this many ticks a second.
    pub fn flow(&self, ticks_per_second: f32) -> Flow {
        Flow {
            every: (ticks_per_second / self.speed.max(0.01)).round().max(1.0) as u32,
            thinnest: (self.thinnest.clamp(0.0, 1.0) * f32::from(FULL)) as u16,
        }
    }
}

impl LiquidRules {
    pub fn parse(text: &str) -> Result<Self, LiquidError> {
        let rules: Self = serde_json::from_str(text).map_err(|e| LiquidError(e.to_string()))?;
        rules.check()?;
        Ok(rules)
    }

    fn check(&self) -> Result<(), LiquidError> {
        if self.kinds.len() > MOST_KINDS {
            return Err(LiquidError(format!(
                "there can be {MOST_KINDS} kinds of liquid, not {}",
                self.kinds.len()
            )));
        }
        for (name, kind) in &self.kinds {
            let wrong = |what: &str| Err(LiquidError(format!("{name}: {what}")));
            let numbers = [
                kind.speed,
                kind.thinnest,
                kind.density,
                kind.drag,
                kind.light_strength,
            ];
            if numbers.iter().any(|n| !n.is_finite() || *n < 0.0) {
                return wrong("a number is less than 0");
            }
            if kind.speed == 0.0 {
                return wrong("speed has to be more than 0");
            }
            for (field, text) in [
                ("color", &kind.color),
                ("surface", &kind.surface),
                ("light", &kind.light),
            ] {
                let optional = field != "color" && text.is_empty();
                if !optional && color(text).is_none() {
                    return wrong(&format!("{field} has to be like #2f7fe0, not {text:?}"));
                }
            }
        }
        Ok(())
    }

    /// The number of the kind called `name`.
    pub fn number(&self, name: &str) -> Option<u8> {
        let at = self.kinds.keys().position(|k| k == name)?;
        Some(at as u8 + 1)
    }

    /// The name and the rest of a kind by its number.
    pub fn kind(&self, number: u8) -> Option<(&str, &LiquidKind)> {
        let at = usize::from(number).checked_sub(1)?;
        self.kinds.iter().nth(at).map(|(n, k)| (n.as_str(), k))
    }

    /// How each kind moves in a game with this many ticks a second.
    pub fn flows(&self, ticks_per_second: f32) -> Vec<Flow> {
        self.kinds
            .values()
            .map(|k| k.flow(ticks_per_second))
            .collect()
    }
}
