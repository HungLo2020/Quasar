//! Shaders for materials (`.wgsl`, feature `gui`): what settings they have,
//! and what is wrong with them.
//!
//! Actions:
//!
//! - `shader.new {path, like?, node?}` writes a new shader from one of
//!   [`EXAMPLES`], which the node's material then uses. The file stays when
//!   that is undone.
//! - `shader.check {path}` answers with its settings and pictures, or with
//!   what is wrong and in which line.
use super::schema;
use crate::plugin::{EditorPlugin, PanelItem};
use crate::{ActionInfo, ActionRequest, EditCommand, Editor};
use quasar_render_3d::{MaterialShader, ParameterKind, ShaderParameter};
use serde_json::{Value, json};

/// What the files of shaders end with.
pub const SUFFIX: &str = ".wgsl";

/// Shaders to start from: a name and the file.
pub const EXAMPLES: &[(&str, &str)] = &[
    ("plain", include_str!("shaders/plain.wgsl")),
    ("lava", include_str!("shaders/lava.wgsl")),
    ("shield", include_str!("shaders/shield.wgsl")),
    ("jelly", include_str!("shaders/jelly.wgsl")),
    ("dissolve", include_str!("shaders/dissolve.wgsl")),
];

/// The usual value of a setting, as a material says it.
fn usual(parameter: &ShaderParameter) -> Value {
    // As people write it, but still a number with a point.
    let number = |v: &f32| v.to_string().parse::<f64>().unwrap_or(0.0);
    let first = parameter.default.first().unwrap_or(&0.0);
    match parameter.kind {
        ParameterKind::Switch => json!(*first != 0.0),
        ParameterKind::Whole | ParameterKind::Count => json!(*first as i64),
        ParameterKind::Numbers(1) => json!(number(first)),
        ParameterKind::Numbers(_) => parameter.default.iter().map(number).collect(),
    }
}

/// The settings of a shader, by name, as they usually are. Its pictures come
/// last, and are none.
fn settings(shader: &MaterialShader) -> Vec<(String, Value)> {
    let numbers = shader.parameters().iter();
    let pictures = shader.textures().iter();
    numbers
        .map(|p| (p.name.clone(), usual(p)))
        .chain(pictures.map(|name| (name.clone(), json!(""))))
        .collect()
}

/// `material` with all the settings that its shader has, if it has one that
/// can be read.
pub fn with_settings(editor: &Editor, material: &Value) -> Option<Value> {
    let path = material["shader"].as_str().filter(|p| !p.is_empty())?;
    let shader = editor.shapes().shader(editor.assets(), path).ok()?;
    let mut material = material.clone();
    let mut all = match material["parameters"].take() {
        Value::Object(own) => own,
        _ => serde_json::Map::new(),
    };
    for (name, usual) in settings(&shader) {
        all.entry(name).or_insert(usual);
    }
    material["parameters"] = Value::Object(all);
    Some(material)
}

/// The settings of the shader at `path` in its own order, as they usually are.
/// None if it can't be read.
pub fn settings_of(editor: &Editor, path: &str) -> Vec<(String, Value)> {
    let shader = editor.shapes().shader(editor.assets(), path);
    shader.map_or(Vec::new(), |shader| settings(&shader))
}

/// What to do about the shader at `path`, and what is wrong with it.
pub fn about(editor: &Editor, path: &str) -> Vec<PanelItem> {
    if path.is_empty() {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut args = json!({ "path": file_of(editor, path) });
    if let Err(problem) = editor.shapes().shader(editor.assets(), path) {
        let line = problem
            .strip_prefix("line ")
            .and_then(|p| p.split(':').next());
        if let Some(line) = line.and_then(|l| l.parse::<u32>().ok()) {
            args["line"] = json!(line);
        }
        items.push(PanelItem::text(format!("{path}: {problem}")));
    }
    let (label, open) = match path.ends_with(super::graphs::SUFFIX) {
        true => (
            "Edit graph",
            ActionRequest::new("doc.open", json!({ "path": path })),
        ),
        false => ("Edit shader", ActionRequest::new("code.open", args)),
    };
    items.push(PanelItem::button(label, open));
    items
}

/// The asset at `path` as the code editor names it.
pub fn file_of(editor: &Editor, path: &str) -> String {
    let file = editor.assets_root().join(path);
    let root = editor.project_root();
    let inside = root.and_then(|root| file.strip_prefix(root).ok());
    let file = inside.unwrap_or(&file).display().to_string();
    file.replace('\\', "/")
}

fn new_shader(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    new_file(editor, args, EXAMPLES, SUFFIX)
}

/// Writes the shader `path`, which ends with `suffix`, from one of the
/// `examples` (`like`), for the material of a `node` if it is given.
pub(super) fn new_file(
    editor: &mut Editor,
    args: &Value,
    examples: &[(&str, &str)],
    suffix: &str,
) -> Result<Value, String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let path = text("path").ok_or("give the 'path' of the new shader")?;
    let mut path = crate::docs::clean_path(path)?;
    if !path.ends_with(suffix) {
        path += suffix;
    }
    let file = editor.assets_root().join(&path);
    if file.exists() {
        return Err(format!("{path} is there already"));
    }
    let like = text("like").filter(|l| !l.is_empty()).unwrap_or("plain");
    let known = examples.iter().find(|(name, _)| *name == like);
    let (_, source) = known.ok_or_else(|| {
        let names: Vec<_> = examples.iter().map(|(name, _)| *name).collect();
        format!("no example '{like}': there are {}", names.join(", "))
    })?;
    let mut edits = Vec::new();
    if let Some(id) = text("node") {
        let node = (editor.scene().node(id)).ok_or_else(|| format!("no node '{id}'"))?;
        let material = node.components.get("Material");
        let used = material.and_then(|m| m["file"].as_str()).unwrap_or("");
        if !used.is_empty() {
            return Err(format!("{id} is made of {used}: set its 'shader' there"));
        }
        if material.is_none() {
            edits.push(EditCommand::SetComponent {
                id: id.to_owned(),
                component: "Material".into(),
                value: json!({}),
            });
        }
        edits.push(EditCommand::SetField {
            address: format!("{id}:Material.shader"),
            value: json!(path),
        });
    }
    crate::docs::save(&file, source.as_bytes())?;
    if !edits.is_empty() {
        editor.edit(vec![EditCommand::Batch { commands: edits }])?;
    }
    Ok(json!({ "path": path }))
}

fn check(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = args["path"].as_str().ok_or("give the 'path' of a shader")?;
    let shader = editor.shapes().shader(editor.assets(), path);
    let shader = shader.map_err(|e| format!("{path}: {e}"))?;
    let parameters = shader.parameters().iter();
    let parameters = parameters.map(|p| (p.name.clone(), usual(p)));
    Ok(json!({
        "path": path,
        "parameters": parameters.collect::<serde_json::Map<_, _>>(),
        "pictures": shader.textures(),
        "moves_corners": shader.shapes(),
        "reach": shader.reach(),
        "uses_time": shader.uses_time(),
        "see_through": shader.is_see_through(),
    }))
}

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct ShadersPlugin;

impl EditorPlugin for ShadersPlugin {
    fn name(&self) -> &str {
        "shaders"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        let names: Vec<&str> = EXAMPLES.iter().map(|(name, _)| *name).collect();
        let args = |own: Value| schema(json!({"path": {"type": "string"}}), own, &["path"]);
        editor.register_action(
            ActionInfo::new(
                "shader.new",
                "Writes a new shader for materials (.wgsl), from an example to start with. With `node`, the material of that node uses it.",
                args(json!({
                    "like": {"type": "string", "enum": names, "title": "Start from", "description": "an example to start from"},
                    "node": {"type": "string"},
                })),
                false,
            ),
            new_shader,
        )?;
        editor.register_action(
            ActionInfo::new(
                "shader.check",
                "Checks a material's shader (.wgsl) without drawing it. Answers with its parameters and their usual values, its pictures and whether it moves corners; or says what is wrong, and in which line.",
                args(json!({})),
                false,
            ),
            check,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples_are_fine() {
        for (name, source) in EXAMPLES {
            let shader = MaterialShader::new(source).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!shader.parameters().is_empty(), "{name}");
            assert_eq!(shader.is_see_through(), *name == "shield");
            assert_eq!(shader.shapes(), *name == "jelly");
        }
    }

    #[test]
    fn settings_have_their_usual_values() {
        let shader = MaterialShader::new(
            "struct Parameters { color: vec3<f32>, size: f32, count: u32 }
             const defaults = Parameters(vec3<f32>(0.1, 1.0, 0.0), 0.3, 4);
             var<uniform> parameters: Parameters;
             var dots: texture_2d<f32>;
             override wild = true;
             fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
                 out.color = parameters.color * parameters.size * f32(parameters.count);
                 if wild { out.color *= textureSample(dots, repeating, in.uv).rgb; }
             }",
        );
        let all: serde_json::Map<_, _> = settings(&shader.unwrap()).into_iter().collect();
        let usual =
            json!({"color": [0.1, 1.0, 0.0], "size": 0.3, "count": 4, "wild": true, "dots": ""});
        assert_eq!(Value::Object(all), usual);
    }
}
