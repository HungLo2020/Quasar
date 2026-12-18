//! Script values.
use std::fmt;

/// A value a script can hold: what GSC and command languages need, and no
/// more. Entities are referred to by a game-chosen `u32` (a slot or a
/// network ID), never by ECS handles, so scripts replay across runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    /// No value.
    #[default]
    Undefined,
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A float.
    Float(f64),
    /// A string.
    Str(String),
    /// A vector.
    Vec3([f64; 3]),
    /// A game entity by its game ID.
    Entity(u32),
}

impl Value {
    /// Truthiness: `Undefined`, `false`, zero and the empty string are false.
    pub fn truthy(&self) -> bool {
        match self {
            Value::Undefined => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::Vec3(_) | Value::Entity(_) => true,
        }
    }

    /// The value as a number, if it is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            Value::Bool(b) => Some(f64::from(u8::from(*b))),
            _ => None,
        }
    }

    /// The value as an integer, if it is a number.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) => Some(*f as i64),
            Value::Bool(b) => Some(i64::from(*b)),
            _ => None,
        }
    }

    /// Converts to JSON (for reflected fields).
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Value::Undefined => serde_json::Value::Null,
            Value::Bool(b) => (*b).into(),
            Value::Int(i) => (*i).into(),
            Value::Float(f) => (*f).into(),
            Value::Str(s) => s.clone().into(),
            Value::Vec3(v) => serde_json::json!(v),
            Value::Entity(e) => (*e).into(),
        }
    }

    /// Converts from JSON. Arrays of three numbers become vectors; other
    /// arrays and objects are not script values.
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        Some(match v {
            serde_json::Value::Null => Value::Undefined,
            serde_json::Value::Bool(b) => Value::Bool(*b),
            serde_json::Value::Number(n) => match n.as_i64() {
                Some(i) => Value::Int(i),
                None => Value::Float(n.as_f64()?),
            },
            serde_json::Value::String(s) => Value::Str(s.clone()),
            serde_json::Value::Array(a) if a.len() == 3 => {
                Value::Vec3([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?])
            }
            _ => return None,
        })
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Undefined => f.write_str("undefined"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Float(x) => write!(f, "{x}"),
            Value::Str(s) => f.write_str(s),
            Value::Vec3([x, y, z]) => write!(f, "({x}, {y}, {z})"),
            Value::Entity(e) => write!(f, "entity {e}"),
        }
    }
}

/// What a `waittill`/`notify` names: the level, an entity, or a game-defined
/// object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ObjectKey {
    /// The level (GSC's `level`).
    Level,
    /// An entity by game ID.
    Entity(u32),
    /// Anything else a game names.
    Other(u64),
}
