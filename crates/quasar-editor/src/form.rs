//! Forms for actions that take arguments, built from the action's JSON
//! Schema: the window shows one field per argument instead of asking for a
//! typed `name key=value` line.
//!
//! Simple arguments (text, numbers, booleans, enums) get a field each. Two
//! list shapes the code actions use get a one-line syntax:
//!
//! - component fields: `hp: f32 = 100, max: f32 = 100, name: String`
//! - system queries: `mut Transform, Spin` (`mut` or `&mut` writes)

use serde_json::{Map, Value, json};

/// What kind of input a form field is.
#[derive(Clone, Debug, PartialEq)]
pub enum FormKind {
    Text,
    Number {
        integer: bool,
    },
    Bool,
    /// One of these values.
    Choice(Vec<String>),
    /// Component fields, `name: type = default, ...`.
    Fields,
    /// System query terms, `mut Transform, Spin`.
    Query,
}

/// One field of a [`Form`].
#[derive(Clone, Debug, PartialEq)]
pub struct FormField {
    /// The argument's key.
    pub key: String,
    /// Shown left of the input.
    pub label: String,
    /// Placeholder text (the schema's description, or the syntax).
    pub hint: String,
    pub kind: FormKind,
    pub required: bool,
    /// The typed text (text, number, list kinds).
    pub text: String,
    /// The chosen option ([`FormKind::Choice`]) or 1 for a checked box.
    pub choice: usize,
}

/// A form for one action.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    /// The action it performs.
    pub action: String,
    /// The dialog's title.
    pub title: String,
    /// The text of the button that performs it.
    pub button: String,
    /// What the action does.
    pub description: String,
    pub fields: Vec<FormField>,
    /// Arguments sent as they are (knobs the form does not show).
    pub fixed: Map<String, Value>,
    /// The last error, shown under the fields.
    pub error: Option<String>,
}

/// Arguments the window sets itself, never asked in a form.
const HIDDEN: &[&str] = &["open", "reload", "wait"];

/// The same for one action: the window has dialogs that ask.
const ASKED: &[(&str, &str)] = &[
    ("scene.new", "discard"),
    ("scene.open", "discard"),
    ("scene.save", "force"),
];

/// Arguments that many actions have, in the order people expect them in.
const ORDER: &[&str] = &[
    "image",
    "tile_width",
    "tile_height",
    "width",
    "height",
    "margin",
    "spacing",
];

impl Form {
    /// A form for `action` from its argument schema. `None` when the action
    /// takes no arguments a form can ask for.
    pub fn for_action(action: &str, description: &str, schema: &Value) -> Option<Self> {
        let props = schema["properties"].as_object()?;
        let required: Vec<&str> = schema["required"]
            .as_array()
            .map(|r| r.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut fields = Vec::new();
        // Required arguments first, in the order the action names them; the
        // others as in `ORDER`, then by name.
        let mut keys: Vec<&String> = props.keys().collect();
        keys.sort_by_key(|k| {
            let at = |list: &[&str]| list.iter().position(|o| o == k).unwrap_or(list.len());
            (at(&required), at(ORDER))
        });
        for key in keys {
            if HIDDEN.contains(&key.as_str()) || ASKED.contains(&(action, key.as_str())) {
                continue;
            }
            let p = &props[key];
            let description = p["description"].as_str().unwrap_or_default().to_owned();
            let kind = match p["type"].as_str() {
                Some("string") => match p["enum"].as_array() {
                    Some(options) => FormKind::Choice(
                        options
                            .iter()
                            .filter_map(|o| o.as_str().map(str::to_owned))
                            .collect(),
                    ),
                    None => FormKind::Text,
                },
                Some("boolean") => FormKind::Bool,
                Some("number") => FormKind::Number { integer: false },
                Some("integer") => FormKind::Number { integer: true },
                Some("array") => {
                    let items = &p["items"]["properties"];
                    if items.get("name").is_some() && items.get("type").is_some() {
                        FormKind::Fields
                    } else if items.get("component").is_some() {
                        FormKind::Query
                    } else {
                        continue;
                    }
                }
                // Of any type: the action reads the text.
                None if p["title"].is_string() => FormKind::Text,
                _ => continue,
            };
            let hint = match &kind {
                FormKind::Fields => "e.g. hp: f32 = 100, max: f32 = 100".to_owned(),
                FormKind::Query => "e.g. mut Transform, Spin".to_owned(),
                _ => description.clone(),
            };
            let choice = match (&kind, p["default"].as_str()) {
                (FormKind::Choice(options), Some(d)) => {
                    options.iter().position(|o| o == d).unwrap_or(0)
                }
                (FormKind::Bool, _) => usize::from(p["default"].as_bool().unwrap_or(false)),
                _ => 0,
            };
            fields.push(FormField {
                label: match p["title"].as_str() {
                    Some(title) => title.to_owned(),
                    None => label_of(key),
                },
                key: key.clone(),
                hint,
                required: required.contains(&key.as_str()),
                kind,
                text: String::new(),
                choice,
            });
        }
        if fields.is_empty() {
            return None;
        }
        // The first sentence says what it does; the rest is for scripts.
        let about = description.split(". ").next().unwrap_or_default();
        let about = about.trim_end_matches('.');
        let about = about.strip_suffix("; undoable").unwrap_or(about);
        Some(Self {
            action: action.to_owned(),
            title: title_of(action),
            button: title_of(action),
            description: about.to_owned(),
            fields,
            fixed: Map::new(),
            error: None,
        })
    }

    /// Makes a text field a choice of `options` (for example the game's
    /// components), keeping it free text when there are none.
    pub fn with_choices(mut self, key: &str, options: Vec<String>) -> Self {
        if options.is_empty() {
            return self;
        }
        if let Some(f) = self.fields.iter_mut().find(|f| f.key == key) {
            f.kind = FormKind::Choice(options);
            f.choice = 0;
        }
        self
    }

    /// Fills a field's text (or choice, by value).
    pub fn set(&mut self, key: &str, value: &str) {
        if let Some(f) = self.fields.iter_mut().find(|f| f.key == key) {
            match &f.kind {
                FormKind::Choice(options) => {
                    if let Some(i) = options.iter().position(|o| o == value) {
                        f.choice = i;
                    }
                }
                FormKind::Bool => f.choice = usize::from(value == "true"),
                _ => f.text = value.to_owned(),
            }
        }
    }

    /// Starts with `args`: a text goes into its field, to be changed. A node
    /// is what the form is about, so it isn't asked for; nor is what is
    /// null, which the action then works out.
    pub fn fill(&mut self, args: &Map<String, Value>) {
        for (key, value) in args {
            match value {
                Value::Null => self.fields.retain(|f| f.key != *key),
                Value::String(text) if key != "node" => self.set(key, text),
                Value::Bool(_) | Value::Number(_) => self.set(key, &value.to_string()),
                _ => {
                    self.fields.retain(|f| f.key != *key);
                    self.fixed.insert(key.clone(), value.clone());
                }
            }
        }
    }

    /// The action's arguments, or what is wrong with the form.
    pub fn args(&self) -> Result<Value, String> {
        let mut args = self.fixed.clone();
        for f in &self.fields {
            let text = f.text.trim();
            let value = match &f.kind {
                FormKind::Choice(options) => match options.get(f.choice) {
                    Some(o) => Value::String(o.clone()),
                    None => continue,
                },
                FormKind::Bool => Value::Bool(f.choice == 1),
                _ if text.is_empty() => {
                    if f.required {
                        return Err(format!("{} is required", f.label));
                    }
                    continue;
                }
                FormKind::Text => Value::String(text.to_owned()),
                FormKind::Number { integer } => {
                    let n: f64 = text
                        .parse()
                        .map_err(|_| format!("{} must be a number", f.label))?;
                    if *integer {
                        if n.fract() != 0.0 {
                            return Err(format!("{} must be a whole number", f.label));
                        }
                        json!(n as i64)
                    } else {
                        json!(n)
                    }
                }
                FormKind::Fields => Value::Array(parse_fields(text)?),
                FormKind::Query => Value::Array(parse_query(text)),
            };
            args.insert(f.key.clone(), value);
        }
        Ok(Value::Object(args))
    }
}

/// `hp: f32 = 100, tag: String` as `code.component.new` fields.
pub fn parse_fields(text: &str) -> Result<Vec<Value>, String> {
    split_top(text)
        .into_iter()
        .map(|item| {
            let (decl, default) = match item.split_once('=') {
                Some((d, v)) => (d.trim(), Some(v.trim())),
                None => (item.trim(), None),
            };
            let (name, ty) = decl
                .split_once(':')
                .ok_or_else(|| format!("write a field as name: type (got \"{decl}\")"))?;
            let mut field = json!({"name": name.trim(), "type": ty.trim()});
            if let Some(d) = default.filter(|d| !d.is_empty()) {
                // JSON where it reads as JSON (100, true, [1, 2, 3], "text"),
                // otherwise a Rust expression (Vec3::ZERO).
                match serde_json::from_str::<Value>(d) {
                    Ok(v) => field["default"] = v,
                    Err(_) => field["default_rust"] = Value::String(d.to_owned()),
                }
            }
            Ok(field)
        })
        .collect()
}

/// `mut Transform, Spin` as `code.system.new` query terms.
pub fn parse_query(text: &str) -> Vec<Value> {
    split_top(text)
        .into_iter()
        .map(|item| {
            let item = item.trim().trim_start_matches('&').trim();
            match item.strip_prefix("mut ") {
                Some(c) => json!({"component": c.trim(), "write": true}),
                None => json!({"component": item, "write": false}),
            }
        })
        .collect()
}

/// Splits on commas outside brackets and quotes; drops empty items.
fn split_top(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut quoted = false;
    let mut current = String::new();
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '[' | '(' | '{' | '<' if !quoted => depth += 1,
            ']' | ')' | '}' | '>' if !quoted => depth -= 1,
            ',' if depth <= 0 && !quoted => {
                out.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    out.push(current);
    out.into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn label_of(key: &str) -> String {
    let words = key.replace('_', " ");
    let mut c = words.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// `code.component.new` → `New component`.
fn title_of(action: &str) -> String {
    match action {
        "asset.sheet" => return "Cut into frames".into(),
        "asset.rename" => return "Rename or move".into(),
        "particles.new" => return "New particle effect".into(),
        "timeline.new" => return "New clips".into(),
        "timeline.clip.add" => return "Add a clip".into(),
        "timeline.clip.rename" => return "Rename the clip".into(),
        "timeline.track.add" => return "Add a track".into(),
        "timeline.marker" => return "Add a marker".into(),
        "material.new" => return "New material".into(),
        "content.set" => return "Set a field".into(),
        "tilemap.new" => return "New tile map".into(),
        "tilemap.tileset.add" => return "Add tiles".into(),
        _ => {}
    }
    let parts: Vec<&str> = action.split('.').collect();
    let words: Vec<&str> = match parts.as_slice() {
        [.., noun, verb] if matches!(*verb, "new" | "open" | "save" | "add" | "create") => {
            vec![verb, noun]
        }
        [.., a, b] => vec![a, b],
        [one] => vec![one],
        [] => vec![],
    };
    label_of(&words.join(" ").to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_labels() {
        assert_eq!(title_of("code.component.new"), "New component");
        assert_eq!(title_of("code.field.add"), "Add field");
        assert_eq!(title_of("scene.open"), "Open scene");
        assert_eq!(title_of("camera.zoom"), "Camera zoom");
        assert_eq!(label_of("default_rust"), "Default rust");
    }

    #[test]
    fn a_form_starts_with_what_is_known() {
        let schema = json!({"properties": {
            "path": {"type": "string"}, "node": {"type": "string"},
            "like": {"type": "string", "enum": ["fire", "rain"]}, "flat": {"type": "boolean"}},
            "required": ["path"]});
        let about = "Writes an effect; undoable. More for scripts.";
        let mut form = Form::for_action("particles.new", about, &schema).unwrap();
        assert_eq!(form.description, "Writes an effect");
        let args = json!({"path": "a.json", "node": "lamp", "like": "rain", "flat": null});
        form.fill(args.as_object().unwrap());
        let shown: Vec<&str> = form.fields.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(shown, ["path", "like"]);
        let sent = json!({"path": "a.json", "node": "lamp", "like": "rain"});
        assert_eq!(form.args().unwrap(), sent);
    }

    #[test]
    fn component_form_builds_the_action_arguments() {
        let schema = json!({"type": "object", "properties": {
            "name": {"type": "string", "description": "Type name, e.g. Health"},
            "doc": {"type": "string"},
            "fields": {"type": "array", "items": {"type": "object", "properties": {
                "name": {"type": "string"}, "type": {"type": "string"}}}},
            "open": {"type": "boolean"},
            "reload": {"type": "boolean"}
        }, "required": ["name"]});
        let mut form = Form::for_action("code.component.new", "Writes", &schema).unwrap();
        assert_eq!(form.title, "New component");
        let keys: Vec<&str> = form.fields.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(keys[0], "name", "required first");
        assert!(!keys.contains(&"reload"));
        assert_eq!(form.args().unwrap_err(), "Name is required");
        form.set("name", "Health");
        form.set(
            "fields",
            "hp: f32 = 100, pos: [f32; 3] = [1, 2, 3], v: Vec3 = Vec3::ZERO, tag: String",
        );
        let args = form.args().unwrap();
        assert_eq!(args["name"], "Health");
        assert_eq!(
            args["fields"],
            json!([
                {"name": "hp", "type": "f32", "default": 100},
                {"name": "pos", "type": "[f32; 3]", "default": [1, 2, 3]},
                {"name": "v", "type": "Vec3", "default_rust": "Vec3::ZERO"},
                {"name": "tag", "type": "String"}
            ])
        );
        form.set("fields", "hp f32");
        assert!(form.args().unwrap_err().contains("name: type"));
    }

    #[test]
    fn choices_numbers_and_queries() {
        let schema = json!({"type": "object", "properties": {
            "name": {"type": "string"},
            "schedule": {"type": "string", "enum": ["FixedTick", "Frame"], "default": "Frame"},
            "factor": {"type": "number"},
            "count": {"type": "integer"},
            "query": {"type": "array", "items": {"type": "object", "properties": {
                "component": {"type": "string"}, "write": {"type": "boolean"}}}}
        }, "required": ["name"]});
        let mut form = Form::for_action("code.system.new", "", &schema).unwrap();
        form.set("name", "spin");
        form.set("query", "&mut Transform, Spin");
        form.set("count", "2.5");
        assert!(form.args().unwrap_err().contains("whole number"));
        form.set("count", "3");
        form.set("factor", "0.5");
        let args = form.args().unwrap();
        assert_eq!(args["schedule"], "Frame");
        assert_eq!(args["count"], 3);
        assert_eq!(args["factor"], 0.5);
        assert_eq!(
            args["query"],
            json!([{"component": "Transform", "write": true}, {"component": "Spin", "write": false}])
        );
        let form = form.with_choices("name", vec!["a".into(), "b".into()]);
        assert_eq!(form.args().unwrap()["name"], "a");
    }
}
