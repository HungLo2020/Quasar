//! Fields that hold one of a fixed set of options (Rust enums): which
//! options there are, and the value each one is written as.
//!
//! `Light.kind` is a plain name, `Mesh.shape` is a name or
//! `{"model": "ship.glb"}`, and `Camera.projection` is an object whose
//! `kind` decides its other fields. The inspector shows all three as a
//! dropdown.
use crate::Schema;
use serde_json::{Value, json};

/// The value at `path` (`a.b.0`) inside `value`; the whole value for "".
pub fn at<'v>(value: &'v Value, path: &str) -> Option<&'v Value> {
    path.split('.')
        .filter(|p| !p.is_empty())
        .try_fold(value, |v, part| match v {
            Value::Object(o) => o.get(part),
            Value::Array(a) => a.get(part.parse::<usize>().ok()?),
            _ => None,
        })
}

/// `value` with `new` at `path`, if the path exists.
pub fn with(value: &Value, path: &str, new: Value) -> Option<Value> {
    let mut out = value.clone();
    let mut slot = &mut out;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        slot = match slot {
            Value::Object(o) => o.get_mut(part)?,
            Value::Array(a) => a.get_mut(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    *slot = new;
    Some(out)
}

/// `value` with every field of `default` it leaves out filled in (nested
/// objects too).
pub fn with_defaults(default: Value, value: &Value) -> Value {
    match (default, value) {
        (Value::Object(mut base), Value::Object(fields)) => {
            for (key, field) in fields {
                let merged = match base.remove(key) {
                    Some(d) => with_defaults(d, field),
                    None => field.clone(),
                };
                base.insert(key.clone(), merged);
            }
            Value::Object(base)
        }
        (_, value) => value.clone(),
    }
}

/// Whether two values are the same to a component: a file may say 1 for 1.0.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            let found = |(name, a): (&String, &Value)| b.get(name).is_some_and(|b| same(a, b));
            a.len() == b.len() && a.iter().all(found)
        }
        _ => a == b,
    }
}

/// `value` with its numbers as short as they can be written. A Rust `f32` of
/// 0.8 comes as 0.800000011920929, which nobody wants to read in a scene.
pub fn tidy(value: Value) -> Value {
    match value {
        Value::Number(n) => {
            let short = n.as_f64().filter(|_| n.is_f64()).and_then(|v| {
                let single = v as f32;
                let same = f64::from(single) == v;
                same.then(|| single.to_string().parse::<f64>().ok())?
            });
            short.map_or(Value::Number(n), |v| json!(v))
        }
        Value::Array(items) => items.into_iter().map(tidy).collect(),
        Value::Object(fields) => (fields.into_iter())
            .map(|(name, value)| (name, tidy(value)))
            .collect(),
        other => other,
    }
}

/// `value` as the game will read it: fields the scene leaves out filled in.
pub fn complete(schema: &dyn Schema, component: &str, value: &Value) -> Value {
    if let Some(full) = schema.normalize(component, value) {
        return full;
    }
    match schema.default_value(component) {
        Some(default) => with_defaults(default, value),
        None => value.clone(),
    }
}

/// The option a field's value has selected: the name itself, or the key of
/// `{"model": ...}`.
pub fn selected<'v>(options: &[String], value: &'v Value) -> Option<(usize, Option<&'v Value>)> {
    let (name, inner) = match value {
        Value::String(s) => (s, None),
        Value::Object(o) if o.len() == 1 => {
            let (k, v) = o.iter().next()?;
            (k, Some(v))
        }
        _ => return None,
    };
    Some((options.iter().position(|o| o == name)?, inner))
}

/// What to write to select `option` for the field at `path` of a component:
/// a path and its new value. Options that carry data start empty (or with
/// `data`). The path is the enclosing object when the option decides which
/// fields that object has.
pub fn choose(
    schema: &dyn Schema,
    component: &str,
    value: &Value,
    path: &str,
    option: &str,
    data: Option<&str>,
) -> Option<(String, Value)> {
    let full = complete(schema, component, value);
    let payloads = match data {
        Some(text) => vec![json!({ option: text })],
        None => vec![
            json!(option),
            json!({ option: "" }),
            json!({ option: 0 }),
            json!({ option: {} }),
            json!({ option: [] }),
        ],
    };
    payloads.into_iter().find_map(|new| {
        let changed = with(&full, path, new.clone())?;
        schema.check(component, &changed).ok()?;
        let after = schema.normalize(component, &changed).unwrap_or(changed);
        if let Some((parent, _)) = path.rsplit_once('.')
            && let (Some(Value::Object(old)), Some(Value::Object(new))) =
                (at(&full, parent), at(&after, parent))
            && !old.keys().eq(new.keys())
        {
            return Some((parent.to_owned(), Value::Object(new.clone())));
        }
        Some((path.to_owned(), new))
    })
}

const PROBE: &str = "\u{1}quasar-options\u{1}";

/// The options of the field at `path`, from how `check` refuses a name
/// that is none of them (serde lists the names it knows). Empty for a
/// field that is not an enum.
pub fn probe(
    value: &Value,
    path: &str,
    check: impl FnOnce(&Value) -> Result<(), String>,
) -> Vec<String> {
    if path.is_empty() {
        return Vec::new();
    }
    let Some(Err(error)) = with(value, path, json!(PROBE)).map(|v| check(&v)) else {
        return Vec::new();
    };
    let known = format!("unknown variant `{PROBE}`, expected ");
    let Some((_, list)) = error.split_once(&known) else {
        return Vec::new();
    };
    // `a`, or `a` or `b`, or one of `a`, `b`, `c`.
    list.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// Every field of a component that has options, by path.
pub fn all(schema: &dyn Schema, component: &str, value: &Value) -> Vec<(String, Vec<String>)> {
    fn walk(
        value: &Value,
        path: &str,
        f: &mut dyn FnMut(&str) -> Vec<String>,
        out: &mut Vec<(String, Vec<String>)>,
    ) {
        let one_key = matches!(value, Value::Object(o) if o.len() == 1);
        if value.is_string() || one_key {
            let options = f(path);
            if !options.is_empty() {
                out.push((path.to_owned(), options));
                return;
            }
        }
        if let Value::Object(o) = value {
            for (k, v) in o {
                let path = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                walk(v, &path, f, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(
        value,
        "",
        &mut |path| schema.choices(component, value, path),
        &mut out,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_short() {
        let noisy = json!({"a": [0.8_f32, 1.0, 3], "b": 0.123456789012});
        assert_ne!(noisy["a"][0], json!(0.8));
        let short = json!({"a": [0.8, 1.0, 3], "b": 0.123456789012});
        assert_eq!(tidy(noisy), short);
        assert!(same(&json!([1, {"a": 0}]), &json!([1.0, {"a": 0.0}])));
        assert!(!same(&json!([1, 2]), &json!([1])));
    }
}
