//! Materials that many things share (`.material.json`, feature `tools`):
//! color, metal, roughness, bumps and glow. The scene shows a material while
//! it changes.
//!
//! Actions:
//!
//! - `material.set {color?, texture?, metal?, roughness?, ...}`: any of the
//!   fields of [`MaterialFile`]; undoable, on the active document unless
//!   `path` is given
//! - `material.new {path, like?, node?}` writes a new material from one of
//!   [`EXAMPLES`], or from what a node looks like, which then uses the file.
//!   The file stays when that is undone.
use super::doc_path;
use super::particles::tidy;
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel, PanelItem};
use crate::{ActionInfo, ActionRequest, EditCommand, Editor};
use quasar_components::render::{Mesh, Shape};
use quasar_components::{Material, MaterialFile};
use quasar_ui::property::PropertyValue;
use serde_json::{Map, Value, json};
use std::any::Any;

pub const KIND: &str = "material";
/// What the files of materials end with.
pub const SUFFIX: &str = quasar_components::material::MATERIAL;
/// The panel's title.
pub const PANEL: &str = "Material";

/// Materials to start from: a name and the file.
#[rustfmt::skip]
pub const EXAMPLES: &[(&str, &str)] = &[
    ("plain", "{}"),
    ("plastic", r#"{"color": [0.8, 0.12, 0.1, 1], "roughness": 0.35}"#),
    ("rubber", r#"{"color": [0.06, 0.06, 0.07, 1], "roughness": 0.9}"#),
    ("wood", r#"{"color": [0.45, 0.27, 0.14, 1], "roughness": 0.7}"#),
    ("stone", r#"{"color": [0.45, 0.44, 0.42, 1], "roughness": 0.95}"#),
    ("steel", r#"{"color": [0.62, 0.63, 0.65, 1], "metal": 1, "roughness": 0.35}"#),
    ("chrome", r#"{"color": [0.85, 0.86, 0.88, 1], "metal": 1, "roughness": 0.05}"#),
    ("gold", r#"{"color": [1, 0.77, 0.34, 1], "metal": 1, "roughness": 0.25}"#),
    ("copper", r#"{"color": [0.95, 0.64, 0.54, 1], "metal": 1, "roughness": 0.35}"#),
    ("glowing", r#"{"color": [0.1, 0.3, 0.4, 1], "emissive": [0.2, 1.6, 2], "roughness": 0.4}"#),
];

/// A field: its name in the file, what people read, and what it does.
type Field = (&'static str, &'static str, &'static str);

/// Every field, under the headings of the panel.
#[rustfmt::skip]
const FIELDS: &[(&str, &[Field])] = &[
    ("Color", &[
        ("color", "Color", "red, green, blue and alpha, from 0 to 1; multiplies the color of the mesh"),
        ("texture", "Picture", "a picture for meshes without one of their own"),
        ("emissive", "Glow", "the light it gives off: red, green and blue"),
        ("glow_map", "Glow map", "a picture of where and in which color it glows; scales the glow"),
    ]),
    ("Surface", &[
        ("metal", "Metal", "1 is bare metal, 0 is anything else"),
        ("metal_map", "Metal map", "a picture of where there is metal; scales `metal`"),
        ("roughness", "Roughness", "0 is a mirror, 0.3 is polished, 1 is chalk"),
        ("roughness_map", "Roughness map", "a picture of how rough each place is; scales `roughness`"),
        ("occlusion_map", "Creases map", "a picture of where little light gets"),
    ]),
    ("Shape", &[
        ("normal_map", "Bumps", "a picture of bumps (a normal map)"),
        ("normal_strength", "Bump height", "how high the bumps look, up to 8"),
        ("tiles", "Repeat", "how often its pictures repeat across a shape, each way"),
        ("cutout", "Cut out", "leaves out what is less opaque than this: 0.5 for leaves and fences"),
    ]),
];

/// An open material.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialDoc {
    pub material: MaterialFile,
}

impl Document for MaterialDoc {
    /// Every field of the material that isn't as usual.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let new: MaterialFile = serde_json::from_value(op.clone()).map_err(|e| e.to_string())?;
        if new == self.material {
            return Ok(Value::Null);
        }
        let old = Value::Object(own_fields(&self.material));
        self.material = new;
        Ok(old)
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(text_of(&self.material).into_bytes())
    }

    fn summary(&self) -> Value {
        Value::Object(own_fields(&self.material))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn fields() -> impl Iterator<Item = &'static Field> {
    FIELDS.iter().flat_map(|(_, fields)| fields.iter())
}

fn values_of(material: &MaterialFile) -> Value {
    tidy_object(&serde_json::to_value(material).unwrap_or_default())
}

fn tidy_object(value: &Value) -> Value {
    let fields = value.as_object().into_iter().flatten();
    fields.map(|(name, v)| (name.clone(), tidy(v))).collect()
}

/// What a material says other than the defaults, in the order of the panel.
fn own_fields(material: &MaterialFile) -> Map<String, Value> {
    let (own, usual) = (values_of(material), values_of(&MaterialFile::default()));
    fields()
        .filter(|(name, ..)| own[name] != usual[name])
        .map(|(name, ..)| ((*name).to_owned(), own[name].clone()))
        .collect()
}

/// A material's file: what isn't as usual, one field on each line.
fn text_of(material: &MaterialFile) -> String {
    let own = own_fields(material);
    let lines: Vec<String> = fields()
        .filter_map(|(name, ..)| Some((name, own.get(*name)?)))
        .map(|(name, value)| match value {
            Value::Array(_) => {
                format!("  \"{name}\": {}", value.to_string().replace(',', ", "))
            }
            value => format!("  \"{name}\": {value}"),
        })
        .collect();
    match lines.is_empty() {
        true => "{}\n".into(),
        false => format!("{{\n{}\n}}\n", lines.join(",\n")),
    }
}

fn example(name: &str) -> Result<MaterialFile, String> {
    let names = || {
        let names: Vec<&str> = EXAMPLES.iter().map(|(n, _)| *n).collect();
        names.join(", ")
    };
    let (_, text) = (EXAMPLES.iter().find(|(n, _)| *n == name))
        .ok_or_else(|| format!("no example '{name}': there are {}", names()))?;
    serde_json::from_str(text).map_err(|e| format!("{name}: {e}"))
}

fn set_fields(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let doc = match doc_path(args) {
        Some(p) => (editor.documents()).get_as::<MaterialDoc>(&crate::docs::clean_path(p)?),
        None => editor.active_as::<MaterialDoc>().map(|(_, d)| d),
    }
    .ok_or("open a material first (doc.open a .material.json)")?;
    let mut now = values_of(&doc.material);
    for (name, ..) in fields() {
        if let Some(value) = args.get(name) {
            let most = if *name == "normal_strength" { 8.0 } else { 1.0 };
            now[name] = match value.as_f64() {
                Some(number) => json!(number.clamp(0.0, most)),
                None => value.clone(),
            };
        }
    }
    editor.edit_document(doc_path(args), &now)
}

/// What the node `id` looks like, as a material, and the edits that make the
/// node use the file `path` for it and look the same.
fn from_node(
    editor: &Editor,
    id: &str,
    path: &str,
) -> Result<(MaterialFile, Vec<EditCommand>), String> {
    let node = (editor.scene().node(id)).ok_or_else(|| format!("no node '{id}'"))?;
    let mesh = (node.components.get("Mesh")).ok_or_else(|| format!("{id} has no Mesh"))?;
    let read = |e: serde_json::Error| format!("{id}: {e}");
    let mesh: Mesh = serde_json::from_value(mesh.clone()).map_err(read)?;
    let material: Material = match node.components.get("Material") {
        Some(material) => serde_json::from_value(material.clone()).map_err(read)?,
        None => Material::default(),
    };
    if !material.file.is_empty() {
        return Err(format!("{id} uses {} already", material.file));
    }
    let set = |field: &str, value| EditCommand::SetField {
        address: format!("{id}:Mesh.{field}"),
        value,
    };
    let mut edits = vec![EditCommand::SetComponent {
        id: id.to_owned(),
        component: "Material".into(),
        value: json!({ "file": path }),
    }];
    let mut file = MaterialFile {
        material,
        ..MaterialFile::default()
    };
    // What the mesh has moves to the material, so that others get it too. A
    // model's pictures are its own.
    if mesh.color != [1.0; 4] {
        file.color = mesh.color;
        edits.push(set("color", json!([1, 1, 1, 1])));
    }
    if mesh.emissive != [0.0; 3] {
        file.emissive = mesh.emissive;
        edits.push(set("emissive", json!([0, 0, 0])));
    }
    if !mesh.texture.is_empty() && !matches!(mesh.shape, Shape::Model(_)) {
        file.texture = mesh.texture;
        edits.push(set("texture", json!("")));
    }
    Ok((file, edits))
}

fn new_material(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = doc_path(args).ok_or("give the 'path' of the new material")?;
    let mut path = crate::docs::clean_path(path)?;
    if !path.ends_with(SUFFIX) {
        path += SUFFIX;
    }
    let file = editor.assets_root().join(&path);
    if file.exists() {
        return Err(format!("{path} is there already"));
    }
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let like = text("like").filter(|l| !l.is_empty());
    let (own, edits) = match text("node") {
        Some(id) => from_node(editor, id, &path)?,
        None => (example("plain")?, Vec::new()),
    };
    let material = match like {
        Some(like) => example(like)?,
        None => own,
    };
    crate::docs::save(&file, text_of(&material).as_bytes())?;
    if !edits.is_empty() {
        editor.edit(vec![EditCommand::Batch { commands: edits }])?;
    }
    Ok(json!({ "path": path }))
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct MaterialsPlugin;

impl EditorPlugin for MaterialsPlugin {
    fn name(&self) -> &str {
        "materials"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        let load = |_: &std::path::Path, bytes: &[u8]| {
            let material = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            Ok(Box::new(MaterialDoc { material }) as Box<dyn Document>)
        };
        editor.register_document(
            DocumentKind::new(KIND, SUFFIX, load)
                .with_panel(PANEL)
                .live(),
        )?;
        let args = |mut properties: Value, required: &[&str]| {
            properties["path"] = json!({"type": "string"});
            json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
        };
        let names: Vec<&str> = EXAMPLES.iter().map(|(name, _)| *name).collect();
        editor.register_action(
            ActionInfo::new(
                "material.new",
                "Writes a new material that many things can share, from an example to start with. With `node`, it is what that node looks like, and the node then uses the file.",
                args(
                    json!({
                        "like": {"type": "string", "enum": names, "title": "Start from", "description": "an example to start from"},
                        "node": {"type": "string"},
                    }),
                    &["path"],
                ),
                false,
            ),
            new_material,
        )?;
        let usual = values_of(&MaterialFile::default());
        let mut set = json!({});
        for (name, _, about) in fields() {
            set[name] = match &usual[name] {
                Value::String(_) => json!({"type": "string", "description": about}),
                Value::Array(all) => {
                    json!({"type": "array", "items": {"type": "number"}, "minItems": all.len(), "maxItems": all.len(), "description": about})
                }
                _ => json!({"type": "number", "description": about}),
            };
        }
        editor.register_action(
            ActionInfo::new(
                "material.set",
                "Changes fields of a material file; undoable.",
                args(set, &[]),
                false,
            )
            .with_trial(),
            set_fields,
        )?;
        editor.add_panel(Panel::new(PANEL, panel));
        editor.add_inspector("Material", |editor, id, value| {
            match value["file"].as_str().unwrap_or_default() {
                // A node of a prefab is changed in the prefab.
                "" if editor.scene().node(id).is_none() => Vec::new(),
                "" => vec![PanelItem::ask(
                    "Save as a file…",
                    ActionRequest::new(
                        "material.new",
                        json!({"path": format!("materials/{id}{SUFFIX}"), "node": id, "like": null}),
                    ),
                )],
                file => vec![PanelItem::button(
                    "Edit material",
                    ActionRequest::new("doc.open", json!({ "path": file })),
                )],
            }
        });
        Ok(())
    }
}

/// What a field of a material is edited as.
fn property(name: &str, value: &Value) -> PropertyValue {
    match value {
        Value::String(text) => PropertyValue::Asset(text.clone()),
        Value::Array(all) => PropertyValue::Numbers {
            values: all.iter().filter_map(Value::as_f64).collect(),
            speed: if name == "tiles" { 0.05 } else { 0.01 },
            color: name != "tiles",
        },
        value => PropertyValue::Number {
            value: value.as_f64().unwrap_or(0.0),
            speed: 0.01,
            integer: false,
        },
    }
}

fn panel(editor: &Editor) -> Vec<PanelItem> {
    let act = |action: &str, args: Value| ActionRequest::new(action, args);
    let Some((path, doc)) = editor.active_as::<MaterialDoc>() else {
        let new = json!({"path": "materials/new.material.json", "like": "plain", "node": null});
        return vec![
            PanelItem::heading("Materials"),
            PanelItem::text("Double-click a .material.json in Assets to edit it here,"),
            PanelItem::text("or make one:"),
            PanelItem::ask("New material…", act("material.new", new)),
        ];
    };
    let dirty = editor.documents().is_dirty(path);
    let users = (editor.scene().nodes.iter())
        .filter_map(|n| n.components.get("Material"))
        .filter(|m| m["file"].as_str() == Some(path))
        .count();
    let mut items = vec![
        PanelItem::heading(format!("{path}{}", if dirty { " *" } else { "" })),
        PanelItem::Row(vec![
            PanelItem::button("Save", act("doc.save", json!({ "path": path }))),
            PanelItem::button(
                "Add a ball of it",
                act("asset.instance", json!({ "path": path })),
            ),
        ]),
        PanelItem::text(match users {
            0 => "Nothing uses it yet: drag it onto an object.".into(),
            1 => "One object in the scene uses it.".to_owned(),
            n => format!("{n} objects in the scene use it."),
        }),
    ];
    let values = values_of(&doc.material);
    let columns = (FIELDS.iter())
        .map(|(heading, fields)| {
            let mut column = vec![PanelItem::heading(*heading)];
            for (name, label, _) in *fields {
                let value = property(name, &values[*name]);
                let set = act("material.set", json!({}));
                column.push(PanelItem::field(*label, value, set, *name));
            }
            PanelItem::Column(column)
        })
        .collect();
    items.push(PanelItem::Grid {
        min_width: 290.0,
        items: columns,
    });
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_field_is_in_the_panel_and_examples_read_back() {
        let usual = values_of(&MaterialFile::default());
        let all = usual.as_object().unwrap().keys().map(|k| &**k);
        // A file doesn't name another one.
        let mut all: Vec<&str> = all.filter(|k| *k != "file").collect();
        let mut named: Vec<&str> = fields().map(|(name, ..)| *name).collect();
        all.sort_unstable();
        named.sort_unstable();
        assert_eq!(all, named);
        for (name, _) in EXAMPLES {
            let material = example(name).unwrap();
            let text = text_of(&material);
            assert_eq!(
                serde_json::from_str::<MaterialFile>(&text).unwrap(),
                material
            );
            assert!(!text.contains("00001") && !text.contains(".0,"), "{text}");
        }
    }
}
