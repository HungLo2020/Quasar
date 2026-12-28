//! What the files of particle effects and materials share: they say only
//! what isn't as usual.
#[cfg(feature = "tools")]
use serde::{Serialize, de::DeserializeOwned};
#[cfg(feature = "tools")]
use serde_json::Map;
use serde_json::{Value, json};

/// A number as people write it: 0.1, and not 0.10000000149011612.
pub fn tidy(value: &Value) -> Value {
    match value {
        Value::Array(all) => all.iter().map(tidy).collect(),
        Value::Number(n) if n.is_f64() => {
            let n = n.as_f64().unwrap_or(0.0);
            let short: f64 = (n as f32).to_string().parse().unwrap_or(n);
            if short.fract() == 0.0 && short.abs() < 1e9 {
                json!(short as i64)
            } else {
                json!(short)
            }
        }
        other => other.clone(),
    }
}

/// The fields of `value` that aren't as in the default.
#[cfg(feature = "tools")]
pub fn own_fields<T: Serialize + Default>(
    value: &T,
    names: impl Iterator<Item = &'static str>,
) -> Map<String, Value> {
    let all = |value| serde_json::to_value(value).unwrap_or_default();
    let (own, usual) = (all(value), all(&T::default()));
    names
        .filter(|name| own[name] != usual[name])
        .map(|name| (name.to_owned(), tidy(&own[name])))
        .collect()
}

/// [`own_fields`] as text, one field on each line, in the order of `names`.
#[cfg(feature = "tools")]
pub fn text_of<T: Serialize + Default>(
    value: &T,
    names: impl Iterator<Item = &'static str> + Clone,
    indent: &str,
) -> String {
    let own = own_fields(value, names.clone());
    let lines: Vec<String> = names
        .filter_map(|name| Some((name, own.get(name)?)))
        .map(|(name, value)| match value {
            Value::String(_) => format!("{indent}  \"{name}\": {value}"),
            value => {
                let value = value.to_string().replace(',', ", ");
                format!("{indent}  \"{name}\": {value}")
            }
        })
        .collect();
    match lines.is_empty() {
        true => format!("{indent}{{}}"),
        false => format!("{indent}{{\n{}\n{indent}}}", lines.join(",\n")),
    }
}

/// Reads one of the `examples` (names and JSON).
#[cfg(feature = "tools")]
pub fn example<T: DeserializeOwned>(examples: &[(&str, &str)], name: &str) -> Result<T, String> {
    let names = || {
        let names: Vec<&str> = examples.iter().map(|(n, _)| *n).collect();
        names.join(", ")
    };
    let (_, text) = (examples.iter().find(|(n, _)| *n == name))
        .ok_or_else(|| format!("no example '{name}': there are {}", names()))?;
    serde_json::from_str(text).map_err(|e| format!("{name}: {e}"))
}
