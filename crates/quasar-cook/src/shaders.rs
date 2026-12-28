//! Checks shaders before the game ships.
use crate::{Job, Processor};
use quasar_assets::AssetPath;
use quasar_render_3d::MaterialShader;
use quasar_shader_graph::{SUFFIX, ShaderGraph};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The settings of [`Shaders`], in a rule under `shader`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShaderSettings {
    /// Store shader graphs as the WGSL that they are compiled to.
    pub compile_graphs: bool,
}

impl Default for ShaderSettings {
    fn default() -> Self {
        Self {
            compile_graphs: true,
        }
    }
}

/// Checks the shaders of materials (`.wgsl`), shader graphs (`.shader.json`)
/// and the materials that use them (`.material.json`), as the game does when
/// it loads them. Mistakes stop the cooker, and name the line.
pub struct Shaders;

const MATERIAL: &str = ".material.json";

impl Processor for Shaders {
    type Settings = ShaderSettings;
    const NAME: &'static str = "shader";
    const VERSION: u32 = 1;

    fn takes(&self, path: &AssetPath) -> bool {
        let path = path.as_str();
        path.ends_with(".wgsl") || path.ends_with(SUFFIX) || path.ends_with(MATERIAL)
    }

    fn process(&self, job: &mut Job<'_>, settings: &ShaderSettings) -> Result<(), String> {
        let path = job.path().as_str();
        if path.ends_with(MATERIAL) {
            check_material(job)?;
            job.keep();
        } else if path.ends_with(SUFFIX) {
            graph(job, settings)?;
        } else {
            wgsl(job)?;
            job.keep();
        }
        Ok(())
    }
}

fn wgsl(job: &mut Job<'_>) -> Result<(), String> {
    let text = job.text()?;
    // A shader pack has files with parts of shaders, and its own ways to put
    // them together.
    let is_material = has_function(text, "surface") || has_function(text, "shape");
    if !is_material {
        job.note("isn't the shader of a material, so it isn't checked");
        return Ok(());
    }
    let shader = MaterialShader::new(text).map_err(|e| e.to_string())?;
    describe(job, &shader);
    Ok(())
}

/// Whether the text has a function `name`, outside of comments.
fn has_function(text: &str, name: &str) -> bool {
    let lines = text.lines().map(|l| l.split("//").next().unwrap_or(l));
    let mut words = lines.flat_map(|l| l.split(|c: char| !c.is_alphanumeric() && c != '_'));
    let mut after_fn = false;
    words.any(|word| {
        if word.is_empty() {
            return false;
        }
        let found = after_fn && word == name;
        after_fn = word == "fn";
        found
    })
}

fn describe(job: &mut Job<'_>, shader: &MaterialShader) {
    let settings = shader.parameters().iter().map(|p| p.name.clone());
    let pictures = shader.textures().iter().map(|t| format!("picture {t}"));
    let all: Vec<_> = settings.chain(pictures).collect();
    if !all.is_empty() {
        job.note(format!("settings: {}", all.join(", ")));
    }
}

fn graph(job: &mut Job<'_>, settings: &ShaderSettings) -> Result<(), String> {
    let graph = ShaderGraph::parse(job.text()?)?;
    let files = job.files();
    let mut read = |path: &str| files.read_text(path).map_err(|e| e.message().to_owned());
    let all = |problems: &[quasar_shader_graph::GraphProblem]| {
        let all: Vec<_> = problems.iter().map(ToString::to_string).collect();
        all.join("\n")
    };
    // One that is only a node of others is compiled into them.
    if graph.surface.is_empty() && !graph.outputs.is_empty() {
        let report = graph.check(&mut read);
        if !report.problems.is_empty() {
            return Err(all(&report.problems));
        }
        job.keep();
        return Ok(());
    }
    let compiled = graph.compile(&mut read).map_err(|e| all(&e))?;
    let shader = MaterialShader::new(&compiled.wgsl).map_err(|e| {
        let node = e.line.and_then(|line| compiled.block_of(line));
        match node {
            Some(node) => format!("{node}: {}", e.message),
            None => e.message,
        }
    })?;
    describe(job, &shader);
    if settings.compile_graphs {
        job.put(compiled.wgsl);
    } else {
        job.keep();
    }
    Ok(())
}

/// Whether what a material sets is what its shader has.
fn check_material(job: &mut Job<'_>) -> Result<(), String> {
    let material: Value = serde_json::from_str(job.text()?).map_err(|e| e.to_string())?;
    let files = job.files();
    let mut wrong = Vec::new();
    let pictures = [
        "texture",
        "normal_map",
        "glow_map",
        "occlusion_map",
        "roughness_map",
        "metal_map",
    ];
    for key in pictures {
        let path = material[key].as_str().filter(|path| !path.is_empty());
        if let Some(path) = path.filter(|path| !files.exists(path)) {
            wrong.push(format!("{key}: no file {path}"));
        }
    }
    let shader = material["shader"].as_str().unwrap_or_default();
    if !shader.is_empty() {
        let mut read = |path: &str| files.read_text(path).map_err(|e| e.message().to_owned());
        let source = quasar_shader_graph::source_of(shader, &mut read);
        match source.map(|source| MaterialShader::new(&source)) {
            Err(e) => wrong.push(format!("{shader}: {e}")),
            // That is said once, about the shader.
            Ok(Err(_)) => {}
            Ok(Ok(checked)) => {
                let all = material["parameters"].as_object().into_iter().flatten();
                for (name, value) in all {
                    if let Err(e) = check_parameter(&checked, name, value, files) {
                        wrong.push(e);
                    }
                }
            }
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("\n"))
    }
}

fn check_parameter(
    shader: &MaterialShader,
    name: &str,
    value: &Value,
    files: &quasar_assets::AssetFiles,
) -> Result<(), String> {
    let number = |v: &Value| match v {
        Value::Bool(on) => Some(f32::from(u8::from(*on))),
        v => v.as_f64().map(|v| v as f32),
    };
    let numbers = match value {
        Value::String(path) => {
            if !shader.textures().iter().any(|t| t == name) {
                return Err(format!("{name}: the shader has no picture of that name"));
            }
            if !path.is_empty() && !files.exists(path) {
                return Err(format!("{name}: no file {path}"));
            }
            return Ok(());
        }
        Value::Array(all) => all.iter().map(number).collect(),
        one => number(one).map(|v| vec![v]),
    };
    let numbers = numbers.ok_or_else(|| format!("{name}: has to be numbers or a picture"))?;
    shader.check_parameter(name, &numbers)
}
