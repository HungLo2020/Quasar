//! Changing a field of a record in the text of its file. Everything else
//! in the file stays as someone wrote it, with its comments.
use serde_json::{Value, json};
use std::ops::Range;
use toml_edit::{DocumentMut, InlineTable, TableLike};

/// Where a record is written.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub is_json: bool,
    /// The table, in a file that has many of its records. `None` is a file
    /// with one record.
    pub table: Option<&'a str>,
    pub id: &'a str,
}

/// `text` with another `value` in a record's `field` (`drops.meat`), or
/// without the field if it is null.
pub fn set(text: &str, at: Place, field: &str, value: &Value) -> Result<String, String> {
    let path: Vec<&str> = field.split('.').collect();
    if path.iter().any(|p| p.is_empty()) {
        return Err(format!("'{field}' is no name of a field"));
    }
    match at.is_json {
        true => set_json(text, at, &path, value),
        false => set_toml(text, at, &path, value),
    }
}

fn missing(at: Place) -> String {
    format!("the file has no '{}'", at.id)
}

fn no_table(name: &str) -> String {
    format!("'{name}' has no fields of its own")
}

fn set_toml(text: &str, at: Place, path: &[&str], value: &Value) -> Result<String, String> {
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    let mut record: &mut dyn TableLike = match at.table {
        None => doc.as_table_mut(),
        Some(table) => {
            let is_it = |r: &dyn TableLike| r.get("id").and_then(|i| i.as_str()) == Some(at.id);
            let found = match doc.get_mut(table) {
                Some(toml_edit::Item::ArrayOfTables(all)) => (all.iter_mut())
                    .find(|r| is_it(*r))
                    .map(|r| r as &mut dyn TableLike),
                Some(toml_edit::Item::Value(toml_edit::Value::Array(all))) => (all.iter_mut())
                    .filter_map(|v| v.as_inline_table_mut())
                    .find(|r| is_it(*r))
                    .map(|r| r as &mut dyn TableLike),
                _ => None,
            };
            found.ok_or_else(|| missing(at))?
        }
    };
    let (last, parents) = path.split_last().expect("a field");
    for name in parents {
        if !record.contains_key(name) {
            if value.is_null() {
                return Ok(text.to_owned());
            }
            record.insert(name, toml_edit::value(InlineTable::new()));
        }
        let inside = record.get_mut(name).and_then(|i| i.as_table_like_mut());
        record = inside.ok_or_else(|| no_table(name))?;
    }
    if value.is_null() {
        record.remove(last);
        return Ok(doc.to_string());
    }
    let mut new = toml_value(value)?;
    match record.get_mut(last).and_then(|i| i.as_value_mut()) {
        Some(old) => {
            if let (true, Some(n)) = (old.is_float(), new.as_integer()) {
                new = toml_edit::Value::from(n as f64);
            }
            // The comment after a value stays.
            *new.decor_mut() = old.decor().clone();
            *old = new;
        }
        None => {
            record.insert(last, toml_edit::value(new));
        }
    }
    Ok(doc.to_string())
}

fn toml_value(value: &Value) -> Result<toml_edit::Value, String> {
    Ok(match value {
        Value::Null => return Err("a list can't have null in it".into()),
        Value::Bool(on) => (*on).into(),
        Value::String(text) => text.as_str().into(),
        Value::Number(n) => match n.as_i64() {
            Some(n) => n.into(),
            None => n.as_f64().unwrap_or_default().into(),
        },
        Value::Array(all) => {
            let all: Result<toml_edit::Array, _> = all.iter().map(toml_value).collect();
            all?.into()
        }
        Value::Object(fields) => {
            let mut table = InlineTable::new();
            for (name, value) in fields {
                table.insert(name, toml_value(value)?);
            }
            table.into()
        }
    })
}

/// A part of an object in JSON text, or of a list, where it has no name.
struct Part {
    name: String,
    /// Where the name starts.
    start: usize,
    value: Range<usize>,
}

fn after_space(text: &str, at: usize) -> usize {
    text.len() - text[at..].trim_start().len()
}

/// Where the value ends that starts at `at`.
fn end_of(text: &str, at: usize) -> Result<usize, String> {
    let mut values =
        serde_json::Deserializer::from_str(&text[at..]).into_iter::<serde::de::IgnoredAny>();
    match values.next() {
        Some(Ok(_)) => Ok(at + values.byte_offset()),
        Some(Err(e)) => Err(e.to_string()),
        None => Err("the file ends too early".into()),
    }
}

/// The parts of the object or list that starts at `at`.
fn parts(text: &str, at: usize) -> Result<Vec<Part>, String> {
    let is_object = text[at..].starts_with('{');
    let mut found = Vec::new();
    let mut at = after_space(text, at + 1);
    while !text[at..].starts_with(['}', ']']) && at < text.len() {
        let start = at;
        let mut name = String::new();
        if is_object {
            let end = end_of(text, at)?;
            name = serde_json::from_str(&text[at..end]).map_err(|e| e.to_string())?;
            // Past the colon.
            at = after_space(text, after_space(text, end) + 1);
        }
        let end = end_of(text, at)?;
        let value = at..end;
        found.push(Part { name, start, value });
        at = after_space(text, end);
        if text[at..].starts_with(',') {
            at = after_space(text, at + 1);
        }
    }
    Ok(found)
}

fn set_json(text: &str, at: Place, path: &[&str], value: &Value) -> Result<String, String> {
    // The parts below count on it.
    let whole: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut record = after_space(text, 0);
    if let Some(table) = at.table {
        let is_it = |r: &Value| r["id"] == at.id;
        let number = (whole[table].as_array()).and_then(|all| all.iter().position(is_it));
        let number = number.ok_or_else(|| missing(at))?;
        let tables = parts(text, record)?;
        let list = tables.iter().find(|p| p.name == table);
        let list = list.ok_or_else(|| missing(at))?.value.start;
        record = parts(text, list)?[number].value.start;
    }
    put(text, record, path, value)
}

/// `text` with `value` below the object that starts at `at`.
fn put(text: &str, at: usize, path: &[&str], value: &Value) -> Result<String, String> {
    let (name, below) = path.split_first().expect("a field");
    if !text[at..].starts_with('{') {
        return Err("a record has to be an object".into());
    }
    let all = parts(text, at)?;
    let replace = |range: Range<usize>, with: &str| {
        let mut text = text.to_owned();
        text.replace_range(range, with);
        Ok(text)
    };
    let Some(i) = all.iter().position(|p| p.name == *name) else {
        if value.is_null() {
            return Ok(text.to_owned());
        }
        let value = (below.iter().rev()).fold(value.clone(), |v, name| json!({ *name: v }));
        let new = format!("{}: {}", json!(name), spaced(&value));
        return match all.last() {
            // As far from the others as those are.
            Some(last) => {
                let before = text[..last.start].trim_end().len();
                let space = &text[before..last.start];
                let space = if space.is_empty() { " " } else { space };
                let end = last.value.end;
                replace(end..end, &format!(",{space}{new}"))
            }
            None => replace(at + 1..at + 1, &new),
        };
    };
    let part = &all[i];
    if !below.is_empty() {
        if !text[part.value.start..].starts_with('{') {
            return Err(no_table(name));
        }
        return put(text, part.value.start, below, value);
    }
    if !value.is_null() {
        return replace(part.value.clone(), &spaced(value));
    }
    match (i.checked_sub(1), all.get(i + 1)) {
        (_, Some(next)) => replace(part.start..next.start, ""),
        (Some(before), None) => replace(all[before].value.end..part.value.end, ""),
        (None, None) => replace(part.start..part.value.end, ""),
    }
}

/// JSON as people write it on one line: `[1, 0.5]`.
pub fn spaced(value: &Value) -> String {
    let list = |all: Vec<String>| all.join(", ");
    match value {
        Value::Array(all) => format!("[{}]", list(all.iter().map(spaced).collect())),
        Value::Object(all) => {
            let fields = all
                .iter()
                .map(|(k, v)| format!("{}: {}", json!(k), spaced(v)));
            format!("{{{}}}", list(fields.collect()))
        }
        value => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toml(id: &str) -> Place<'_> {
        Place {
            is_json: false,
            table: Some("items"),
            id,
        }
    }

    #[test]
    fn toml_keeps_all_that_was_not_changed() {
        let text = "# What there is.\n[[items]]\nid = \"rope\"\nprice = 5 # cheap\nlong = 2.5\n\n\
                    [[items]]\nid = \"axe\" # sharp\ncraft = { wood = 2 }\n";
        let set = |text: &str, id, field, value| set(text, toml(id), field, &value).unwrap();
        let new = set(text, "rope", "price", json!(7));
        assert_eq!(new, text.replace("5 #", "7 #"));
        // What was a number with a fraction stays one.
        let new = set(text, "rope", "long", json!(3));
        assert_eq!(new, text.replace("2.5", "3.0"));
        let new = set(text, "axe", "craft.stone", json!(1));
        assert!(
            new.contains("wood = 2") && new.contains("stone = 1"),
            "{new}"
        );
        let new = set(text, "axe", "own.tags", json!(["a", "b"]));
        assert!(new.ends_with("own = { tags = [\"a\", \"b\"] }\n"), "{new}");
        let new = set(text, "rope", "long", Value::Null);
        assert_eq!(new, text.replace("long = 2.5\n", ""));
        assert_eq!(set(text, "rope", "own.tags", Value::Null), text);
        let wrong = |id, field| super::set(text, toml(id), field, &json!(1)).unwrap_err();
        assert!(wrong("saw", "price").contains("saw"));
        assert!(wrong("rope", "price.high").contains("price"));
        assert!(wrong("rope", "a..b").contains("a..b"));
    }

    #[test]
    fn json_keeps_all_that_was_not_changed() {
        let one = Place {
            is_json: true,
            table: None,
            id: "door",
        };
        let text = "{\n  \"like\": \"gate, {old}\",\n  \"components\": {\n    \"Mesh\": {\"color\": [1, 0, 0.5, 1]}\n  }\n}\n";
        let set = |text: &str, at, field, value| {
            let new = set(text, at, field, &value).unwrap();
            serde_json::from_str::<Value>(&new).expect(&new);
            new
        };
        let new = set(text, one, "components.Mesh.color", json!([0, 1, 1, 1]));
        assert_eq!(new, text.replace("[1, 0, 0.5, 1]", "[0, 1, 1, 1]"));
        let new = set(text, one, "components.Opens.far", json!(2));
        let added = "1]},\n    \"Opens\": {\"far\": 2}\n";
        assert_eq!(new, text.replace("1]}\n", added));
        assert_eq!(set(&new, one, "components.Opens", Value::Null), text);
        let new = set(text, one, "like", Value::Null);
        assert_eq!(new, text.replace("\"like\": \"gate, {old}\",\n  ", ""));
        let new = set(text, one, "components.Mesh.color", Value::Null);
        assert!(new.contains("\"Mesh\": {}"), "{new}");
        let new = set(&new, one, "components.Mesh.tag", json!("x"));
        assert!(new.contains("\"Mesh\": {\"tag\": \"x\"}"), "{new}");

        let many = Place {
            table: Some("items"),
            id: "b",
            ..one
        };
        let text = r#"{"remove": ["c"], "items": [{"id": "a", "n": 1}, {"id": "b", "n": -2e1}]}"#;
        let new = set(text, many, "n", json!(4));
        assert_eq!(new, text.replace("-2e1", "4"));
    }
}
