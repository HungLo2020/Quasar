//! Which components an editor accepts, and how it checks their values.
use quasar_reflect::{Kind, TypeRegistry};
use serde_json::Value;
use std::collections::BTreeMap;

/// The components an edit session accepts.
pub trait Schema {
    /// Whether `component` may appear in scenes.
    fn known(&self, component: &str) -> bool;
    /// Whether `value` is a valid `component`.
    fn check(&self, component: &str, value: &Value) -> Result<(), String>;
    /// Every known component, sorted (for "add component" menus).
    fn components(&self) -> Vec<String>;
    /// A starting value for a new component.
    fn default_value(&self, component: &str) -> Option<Value>;
    /// `value` with every field the component has, or `None` if this
    /// schema can't tell.
    fn normalize(&self, _component: &str, _value: &Value) -> Option<Value> {
        None
    }
    /// The options of the field at `path` (`shape`, `projection.kind`) of
    /// `component`, or nothing if it is not one of a fixed set.
    fn choices(&self, _component: &str, _value: &Value, _path: &str) -> Vec<String> {
        Vec::new()
    }
    /// The paths of the fields of `value` (`shape`, `shape.size`) in the
    /// order the component declares them; empty if this schema can't tell.
    fn field_order(&self, _component: &str, _value: &Value) -> Vec<String> {
        Vec::new()
    }
}

impl<S: Schema + ?Sized> Schema for std::sync::Arc<S> {
    fn known(&self, component: &str) -> bool {
        (**self).known(component)
    }
    fn check(&self, component: &str, value: &Value) -> Result<(), String> {
        (**self).check(component, value)
    }
    fn components(&self) -> Vec<String> {
        (**self).components()
    }
    fn default_value(&self, component: &str) -> Option<Value> {
        (**self).default_value(component)
    }
    fn normalize(&self, component: &str, value: &Value) -> Option<Value> {
        (**self).normalize(component, value)
    }
    fn choices(&self, component: &str, value: &Value, path: &str) -> Vec<String> {
        (**self).choices(component, value, path)
    }
    fn field_order(&self, component: &str, value: &Value) -> Vec<String> {
        (**self).field_order(component, value)
    }
}

/// Accepts any component name and value (scenes for games that register
/// nothing).
#[derive(Clone, Copy, Debug, Default)]
pub struct OpenSchema;

impl Schema for OpenSchema {
    fn known(&self, _: &str) -> bool {
        true
    }
    fn check(&self, _: &str, _: &Value) -> Result<(), String> {
        Ok(())
    }
    fn components(&self) -> Vec<String> {
        Vec::new()
    }
    fn default_value(&self, _: &str) -> Option<Value> {
        None
    }
}

/// The components registered in a `quasar-reflect` [`TypeRegistry`]:
/// values must deserialize as the Rust type, exactly as they will when the
/// scene is instantiated.
impl Schema for TypeRegistry {
    fn known(&self, component: &str) -> bool {
        self.get(component)
            .is_some_and(|r| r.kind() == Kind::Component)
    }
    fn check(&self, component: &str, value: &Value) -> Result<(), String> {
        self.get(component)
            .ok_or_else(|| format!("unknown component '{component}'"))?
            .check(value)
    }
    fn components(&self) -> Vec<String> {
        self.iter()
            .filter(|r| r.kind() == Kind::Component)
            .map(|r| r.name().to_owned())
            .collect()
    }
    fn default_value(&self, component: &str) -> Option<Value> {
        self.get(component)?.default_value()
    }
    fn normalize(&self, component: &str, value: &Value) -> Option<Value> {
        self.get(component)?.normalize(value).ok()
    }
    fn choices(&self, component: &str, value: &Value, path: &str) -> Vec<String> {
        crate::choices::probe(value, path, |v| self.check(component, v))
    }
    fn field_order(&self, component: &str, value: &Value) -> Vec<String> {
        self.get(component)
            .and_then(|r| r.field_order(value).ok())
            .unwrap_or_default()
    }
}

/// A schema written as data: each component with its default value, and
/// values checked to have the default's shape (same JSON types for every
/// field the default has, recursively). Useful for tools that run without
/// the game's Rust types, such as the `quasar-editor` command line.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DataSchema {
    pub components: BTreeMap<String, Value>,
    /// The names a field accepts, by `Component.field.path` (Rust enums).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub choices: BTreeMap<String, Vec<String>>,
    /// The fields of each component in the order it declares them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub order: BTreeMap<String, Vec<String>>,
}

impl DataSchema {
    /// Reads `{"components": {"Name": default, ...}}`.
    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }
}

type Choices = BTreeMap<String, Vec<String>>;

/// Checks a field that has options; `None` if `path` has none.
fn check_choice(options: &[String], value: &Value, path: &str) -> Result<(), String> {
    if crate::choices::selected(options, value).is_some() {
        return Ok(());
    }
    Err(format!("'{path}' should be one of {}", options.join(", ")))
}

/// `component` names the choices to look up; `path` is inside it.
fn same_shape(
    choices: &Choices,
    component: &str,
    default: &Value,
    value: &Value,
    path: &str,
) -> Result<(), String> {
    if let Some(options) = choices.get(&format!("{component}.{path}")) {
        return check_choice(options, value, path);
    }
    // An object whose fields depend on its kind (a camera's projection):
    // another kind than the default's has fields this data doesn't list.
    if let (Value::Object(d), Value::Object(v)) = (default, value)
        && let Some((tag, options)) = d.keys().find_map(|k| {
            let tag = format!("{path}.{k}");
            Some((k, choices.get(&format!("{component}.{tag}"))?))
        })
        && !path.is_empty()
        && v.get(tag).is_some_and(|t| Some(t) != d.get(tag))
    {
        return check_choice(options, &v[tag], &format!("{path}.{tag}"));
    }
    match (default, value) {
        (Value::Object(d), Value::Object(v)) => {
            for (k, dv) in d {
                let field = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                match v.get(k) {
                    Some(vv) => same_shape(choices, component, dv, vv, &field)?,
                    None => return Err(format!("missing field '{field}'")),
                }
            }
            if let Some(extra) = v.keys().find(|k| !d.contains_key(*k)) {
                return Err(format!("unknown field '{extra}'"));
            }
            Ok(())
        }
        (Value::Array(d), Value::Array(v)) => match d.first() {
            Some(first) => v.iter().enumerate().try_for_each(|(i, x)| {
                same_shape(choices, component, first, x, &format!("{path}.{i}"))
            }),
            None => Ok(()),
        },
        (Value::Number(_), Value::Number(_))
        | (Value::String(_), Value::String(_))
        | (Value::Bool(_), Value::Bool(_))
        | (Value::Null, _) => Ok(()),
        // An asset reference may stand where the default has a string.
        (Value::String(_), Value::Object(o)) if o.contains_key("$asset") && o.len() == 1 => Ok(()),
        _ => Err(format!(
            "'{}' should be like {default}",
            if path.is_empty() { "value" } else { path }
        )),
    }
}

impl Schema for DataSchema {
    fn known(&self, component: &str) -> bool {
        self.components.contains_key(component)
    }
    fn check(&self, component: &str, value: &Value) -> Result<(), String> {
        let default = self
            .components
            .get(component)
            .ok_or_else(|| format!("unknown component '{component}'"))?;
        same_shape(&self.choices, component, default, value, "")
    }
    fn components(&self) -> Vec<String> {
        self.components.keys().cloned().collect()
    }
    fn default_value(&self, component: &str) -> Option<Value> {
        self.components.get(component).cloned()
    }
    fn choices(&self, component: &str, _: &Value, path: &str) -> Vec<String> {
        self.choices
            .get(&format!("{component}.{path}"))
            .cloned()
            .unwrap_or_default()
    }
    fn field_order(&self, component: &str, _: &Value) -> Vec<String> {
        self.order.get(component).cloned().unwrap_or_default()
    }
}
