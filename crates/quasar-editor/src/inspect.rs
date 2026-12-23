//! Read-only views of a scene: the hierarchy and the inspector's fields.
use quasar_scene::{Node, Scene};
use serde_json::{Number, Value, json};
use std::collections::HashMap;

/// One row of the hierarchy (tree order: each node, then its children in
/// document order).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HierarchyRow {
    pub depth: usize,
    pub id: String,
    pub name: String,
    /// The prefab the node instances.
    pub instance: Option<String>,
    pub children: usize,
}

impl HierarchyRow {
    /// `name (id)`, or the ID alone, indented two spaces per level.
    pub fn label(&self) -> String {
        let mut text = "  ".repeat(self.depth);
        if self.name.is_empty() || self.name == self.id {
            text.push_str(&self.id);
        } else {
            text.push_str(&format!("{} ({})", self.name, self.id));
        }
        if let Some(scene) = &self.instance {
            text.push_str(&format!(" <{scene}>"));
        }
        text
    }
}

/// The scene's hierarchy in tree order.
pub fn hierarchy(scene: &Scene) -> Vec<HierarchyRow> {
    let mut children: HashMap<Option<&str>, Vec<&Node>> = HashMap::new();
    for node in &scene.nodes {
        let of = children.entry(node.parent.as_deref()).or_default();
        of.push(node);
    }
    let mut rows = Vec::with_capacity(scene.nodes.len());
    let top = children.get(&None).into_iter().flatten();
    let mut next: Vec<(usize, &Node)> = top.rev().map(|n| (0, *n)).collect();
    while let Some((depth, node)) = next.pop() {
        let below = children.get(&Some(&node.id)).map_or(&[][..], Vec::as_slice);
        rows.push(HierarchyRow {
            depth,
            id: node.id.clone(),
            name: node.name.clone(),
            instance: node.instance.as_ref().map(|i| i.scene.clone()),
            children: below.len(),
        });
        next.extend(below.iter().rev().map(|n| (depth + 1, *n)));
    }
    rows
}

/// The editable type of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    Number,
    Bool,
    String,
    /// An asset reference (`{"$asset": path}`).
    Asset,
    /// `null`, or an empty array or object: edited as JSON.
    Json,
}

/// One leaf field of a component.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldView {
    /// `node:Component.path`, for [`crate::EditCommand::SetField`].
    pub address: String,
    /// `Component.path`.
    pub path: String,
    pub value: Value,
    pub kind: FieldKind,
}

impl FieldView {
    /// The value as the inspector shows it.
    pub fn text(&self) -> String {
        display_value(&self.value)
    }

    /// Parses what the user typed into a value of this field's kind.
    pub fn parse(&self, text: &str) -> Result<Value, String> {
        parse_input(self.kind, &self.value, text)
    }
}

/// One component in the inspector.
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentView {
    pub name: String,
    pub fields: Vec<FieldView>,
}

/// The components of node `id` as leaf fields, in name order.
pub fn inspect(scene: &Scene, id: &str) -> Option<Vec<ComponentView>> {
    let node = scene.node(id)?;
    Some(
        node.components
            .iter()
            .map(|(name, value)| {
                let mut fields = Vec::new();
                leaves(id, name, value, &mut fields);
                ComponentView {
                    name: name.clone(),
                    fields,
                }
            })
            .collect(),
    )
}

fn leaves(id: &str, path: &str, value: &Value, out: &mut Vec<FieldView>) {
    let kind = match value {
        Value::Object(m) if m.len() == 1 && m.get("$asset").is_some_and(Value::is_string) => {
            FieldKind::Asset
        }
        Value::Object(m) if !m.is_empty() => {
            for (k, v) in m {
                leaves(id, &format!("{path}.{k}"), v, out);
            }
            return;
        }
        Value::Array(a) if !a.is_empty() => {
            for (i, v) in a.iter().enumerate() {
                leaves(id, &format!("{path}.{i}"), v, out);
            }
            return;
        }
        Value::Number(_) => FieldKind::Number,
        Value::Bool(_) => FieldKind::Bool,
        Value::String(_) => FieldKind::String,
        _ => FieldKind::Json,
    };
    out.push(FieldView {
        address: format!("{id}:{path}"),
        path: path.to_owned(),
        value: value.clone(),
        kind,
    });
}

/// A value as text: numbers and booleans as JSON, strings bare, asset
/// references as their path, anything else as compact JSON.
pub fn display_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Object(m) if m.len() == 1 => match m.get("$asset") {
            Some(Value::String(p)) => p.clone(),
            _ => value.to_string(),
        },
        other => other.to_string(),
    }
}

/// Parses user input for a field of `kind` (whose current value is `old`).
/// Integers stay integers when the old value was one.
pub fn parse_input(kind: FieldKind, old: &Value, text: &str) -> Result<Value, String> {
    let text = text.trim();
    match kind {
        FieldKind::Number => {
            if (old.is_i64() || old.is_u64())
                && let Ok(i) = text.parse::<i64>()
            {
                return Ok(Value::from(i));
            }
            let f: f64 = text
                .parse()
                .map_err(|_| format!("'{text}' is not a number"))?;
            Number::from_f64(f)
                .map(Value::Number)
                .ok_or_else(|| format!("'{text}' is not a finite number"))
        }
        FieldKind::Bool => match text {
            "true" | "1" | "yes" | "on" => Ok(Value::Bool(true)),
            "false" | "0" | "no" | "off" => Ok(Value::Bool(false)),
            _ => Err(format!("'{text}' is not true or false")),
        },
        FieldKind::String => Ok(Value::String(text.to_owned())),
        FieldKind::Asset => Ok(json!({ "$asset": text })),
        FieldKind::Json => serde_json::from_str(text).map_err(|e| e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_and_deep_scene_is_listed_whole() {
        let mut scene = Scene::new("deep");
        let count = 20_000;
        for i in 0..count {
            scene.nodes.push(Node {
                id: format!("n{i}"),
                // A chain, and leaves on its first node.
                parent: match i {
                    0 => None,
                    1..=1000 => Some(format!("n{}", i - 1)),
                    _ => Some("n0".into()),
                },
                ..Node::default()
            });
        }
        let rows = hierarchy(&scene);
        assert_eq!(rows.len(), count);
        assert_eq!((rows[0].children, rows[1000].depth), (count - 1000, 1000));
        assert_eq!(rows[1001].id, "n1001");
    }
}
