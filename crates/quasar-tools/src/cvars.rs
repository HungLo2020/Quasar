//! Console variables.

use quasar_runtime::prelude::*;
use std::collections::BTreeMap;
use std::fmt;

/// A cvar's value.
#[derive(Clone, Debug, PartialEq)]
pub enum CvarValue {
    /// `true`/`false` (also accepts `1`/`0`, `on`/`off`).
    Bool(bool),
    /// A 64-bit integer.
    Int(i64),
    /// A 64-bit float.
    Float(f64),
    /// Text.
    String(String),
}

impl CvarValue {
    fn kind(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::String(_) => "string",
        }
    }

    /// Parses `text` as the same kind as `self`.
    pub fn parse_like(&self, text: &str) -> Option<Self> {
        Some(match self {
            Self::Bool(_) => Self::Bool(match text.to_ascii_lowercase().as_str() {
                "1" | "true" | "on" | "yes" => true,
                "0" | "false" | "off" | "no" => false,
                _ => return None,
            }),
            Self::Int(_) => Self::Int(text.parse().ok()?),
            Self::Float(_) => Self::Float(text.parse().ok()?),
            Self::String(_) => Self::String(text.to_owned()),
        })
    }

    /// The value as JSON.
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Bool(b) => (*b).into(),
            Self::Int(i) => (*i).into(),
            Self::Float(f) => (*f).into(),
            Self::String(s) => s.clone().into(),
        }
    }
}

impl fmt::Display for CvarValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(b) => write!(f, "{}", u8::from(*b)),
            Self::Int(i) => write!(f, "{i}"),
            Self::Float(x) => write!(f, "{x}"),
            Self::String(s) => f.write_str(s),
        }
    }
}

impl From<bool> for CvarValue {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}
impl From<i64> for CvarValue {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}
impl From<i32> for CvarValue {
    fn from(v: i32) -> Self {
        Self::Int(v.into())
    }
}
impl From<f64> for CvarValue {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}
impl From<&str> for CvarValue {
    fn from(v: &str) -> Self {
        Self::String(v.to_owned())
    }
}
impl From<String> for CvarValue {
    fn from(v: String) -> Self {
        Self::String(v)
    }
}

/// Cvar flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CvarFlags {
    /// Saved to the user's config (the game decides where).
    pub archive: bool,
    /// Only changeable while `sv_cheats` is on.
    pub cheat: bool,
    /// Never changeable after registration (only by command-line or
    /// environment overrides applied at startup).
    pub read_only: bool,
}

impl CvarFlags {
    /// No flags.
    pub const NONE: Self = Self {
        archive: false,
        cheat: false,
        read_only: false,
    };
    /// Archived.
    pub const ARCHIVE: Self = Self {
        archive: true,
        cheat: false,
        read_only: false,
    };
    /// Cheat-protected.
    pub const CHEAT: Self = Self {
        archive: false,
        cheat: true,
        read_only: false,
    };
    /// Read-only.
    pub const READ_ONLY: Self = Self {
        archive: false,
        cheat: false,
        read_only: true,
    };
}

/// A registered cvar.
#[derive(Clone, Debug, PartialEq)]
pub struct Cvar {
    /// Current value.
    pub value: CvarValue,
    /// Default value.
    pub default: CvarValue,
    /// Flags.
    pub flags: CvarFlags,
    /// One-line help.
    pub help: String,
}

/// Why a cvar could not be set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CvarError {
    /// No cvar with that name.
    Unknown(String),
    /// The text does not parse as the cvar's type.
    Type {
        /// Cvar name.
        name: String,
        /// Expected type.
        expected: &'static str,
    },
    /// Read-only.
    ReadOnly(String),
    /// Cheat-protected and cheats are off.
    Cheat(String),
    /// A command-line override without a value.
    NoValue(String),
}

impl fmt::Display for CvarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(n) => write!(f, "unknown cvar '{n}'"),
            Self::Type { name, expected } => write!(f, "'{name}' expects a {expected}"),
            Self::ReadOnly(n) => write!(f, "'{n}' is read-only"),
            Self::Cheat(n) => write!(f, "'{n}' is cheat-protected (set sv_cheats 1)"),
            Self::NoValue(n) => write!(f, "'{n}' needs a value"),
        }
    }
}

impl std::error::Error for CvarError {}

/// Sent when a cvar's value changes.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct CvarChanged {
    /// Cvar name.
    pub name: String,
    /// New value.
    pub value: CvarValue,
}

/// All cvars (a resource). Includes `sv_cheats` (bool, default off).
#[derive(Resource, Debug, Clone)]
pub struct Cvars {
    vars: BTreeMap<String, Cvar>,
    changed: Vec<String>,
}

impl Default for Cvars {
    fn default() -> Self {
        let mut cvars = Self {
            vars: BTreeMap::new(),
            changed: Vec::new(),
        };
        cvars.register(
            "sv_cheats",
            false,
            CvarFlags::NONE,
            "Allow cheat-protected cvars",
        );
        cvars
    }
}

impl Cvars {
    /// Registers a cvar (keeping the current value if it already exists
    /// with the same type, as when a game re-registers after an override).
    pub fn register(
        &mut self,
        name: &str,
        default: impl Into<CvarValue>,
        flags: CvarFlags,
        help: &str,
    ) -> &mut Self {
        let default = default.into();
        let value = match self.vars.get(name) {
            Some(existing) if existing.value.kind() == default.kind() => existing.value.clone(),
            _ => default.clone(),
        };
        self.vars.insert(
            name.to_owned(),
            Cvar {
                value,
                default,
                flags,
                help: help.to_owned(),
            },
        );
        self
    }

    /// The cvar `name`.
    pub fn get(&self, name: &str) -> Option<&Cvar> {
        self.vars.get(name)
    }

    /// Bool value (false if missing or another type).
    pub fn bool(&self, name: &str) -> bool {
        matches!(
            self.get(name).map(|c| &c.value),
            Some(CvarValue::Bool(true))
        )
    }

    /// Int value.
    pub fn int(&self, name: &str) -> Option<i64> {
        match self.get(name)?.value {
            CvarValue::Int(i) => Some(i),
            _ => None,
        }
    }

    /// Float value (ints convert).
    pub fn float(&self, name: &str) -> Option<f64> {
        match self.get(name)?.value {
            CvarValue::Float(f) => Some(f),
            CvarValue::Int(i) => Some(i as f64),
            _ => None,
        }
    }

    /// String value (any type, formatted).
    pub fn string(&self, name: &str) -> Option<String> {
        self.get(name).map(|c| c.value.to_string())
    }

    /// Sets `name` from text, respecting flags.
    pub fn set(&mut self, name: &str, text: &str) -> Result<(), CvarError> {
        self.set_inner(name, text, false)
    }

    /// Sets `name` ignoring read-only and cheat flags (startup overrides).
    pub fn force(&mut self, name: &str, text: &str) -> Result<(), CvarError> {
        self.set_inner(name, text, true)
    }

    fn set_inner(&mut self, name: &str, text: &str, force: bool) -> Result<(), CvarError> {
        let cheats = self.bool("sv_cheats");
        let cvar = self
            .vars
            .get_mut(name)
            .ok_or_else(|| CvarError::Unknown(name.to_owned()))?;
        if !force && cvar.flags.read_only {
            return Err(CvarError::ReadOnly(name.to_owned()));
        }
        if !force && cvar.flags.cheat && !cheats {
            return Err(CvarError::Cheat(name.to_owned()));
        }
        let value = cvar.value.parse_like(text).ok_or_else(|| CvarError::Type {
            name: name.to_owned(),
            expected: cvar.value.kind(),
        })?;
        if value != cvar.value {
            cvar.value = value;
            self.changed.push(name.to_owned());
        }
        Ok(())
    }

    /// Resets `name` to its default, respecting flags.
    pub fn reset(&mut self, name: &str) -> Result<(), CvarError> {
        let text = self
            .get(name)
            .ok_or_else(|| CvarError::Unknown(name.to_owned()))?
            .default
            .to_string();
        self.set(name, &text)
    }

    /// Cvars in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Cvar)> {
        self.vars.iter().map(|(n, c)| (n.as_str(), c))
    }

    /// Applies overrides from command-line arguments: `+set name value`
    /// and `--cvar name=value`. Unknown names and overrides without a value
    /// are returned so the game can report them. Overrides ignore read-only
    /// flags.
    pub fn apply_args<S: AsRef<str>>(&mut self, args: &[S]) -> Vec<CvarError> {
        let mut errors = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_ref();
            let next = args.get(i + 1).map(AsRef::as_ref);
            let (pair, used) = match arg {
                "+set" => (next.zip(args.get(i + 2).map(AsRef::as_ref)), 3),
                "--cvar" => (next.and_then(|pair| pair.split_once('=')), 2),
                _ => {
                    i += 1;
                    continue;
                }
            };
            let result = match pair {
                Some((name, value)) => self.force(name, value),
                None => Err(CvarError::NoValue(next.unwrap_or(arg).to_owned())),
            };
            errors.extend(result.err());
            i += used;
        }
        errors
    }

    /// Applies overrides from environment variables `<prefix><NAME>`
    /// (cvar name upper-cased), for example `MY_GAME_` + `render_distance`.
    pub fn apply_env(&mut self, prefix: &str) -> Vec<CvarError> {
        let names: Vec<String> = self.vars.keys().cloned().collect();
        names
            .into_iter()
            .filter_map(|name| {
                let value = std::env::var(format!("{prefix}{}", name.to_ascii_uppercase())).ok()?;
                self.force(&name, &value).err()
            })
            .collect()
    }

    pub(crate) fn take_changed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.changed)
    }
}
