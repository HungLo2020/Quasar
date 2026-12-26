//! What a pipeline file says, and whether it makes sense.
use quasar_frame::{GraphicsResult, MipFilter, error};
use serde::{Deserialize, Serialize};
use vulkanic_gal::TextureFormat;

/// Pipeline file format version.
pub const PIPELINE_FORMAT: u32 = 1;

/// Draw kinds renderers look programs up by. Games may use other kinds of
/// their own; these are the shared names.
pub const DRAW_KINDS: [&str; 8] = [
    "terrain_solid",
    "terrain_cutout",
    "terrain_translucent",
    "entities",
    "hand",
    "sky",
    "weather",
    "shadow",
];

/// How a target's mip levels are made: `"average"` or `"linear"`. See
/// [`MipFilter`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetMips {
    #[default]
    Average,
    Linear,
}

impl TargetMips {
    pub(super) fn filter(self) -> MipFilter {
        match self {
            Self::Average => MipFilter::Average,
            Self::Linear => MipFilter::Linear,
        }
    }

    fn is_average(&self) -> bool {
        *self == Self::Average
    }
}

/// An intermediate render target.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TargetDesc {
    pub name: String,
    /// See [`FORMATS`].
    #[serde(default = "default_format")]
    pub format: String,
    /// Size relative to the frame (ignored with `size`).
    #[serde(default = "one")]
    pub scale: f32,
    /// A fixed size in texels instead of one relative to the frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[u32; 2]>,
    /// Keep the contents when a full-screen pass writes it, instead of
    /// clearing. Not with `ping_pong`: read the latest copy instead.
    #[serde(default, skip_serializing_if = "is_false")]
    pub keep: bool,
    /// What a pass that writes it clears it to first (default black).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_color: Option<[f32; 4]>,
    /// A full mip chain, rebuilt after each pass that writes it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mipmaps: bool,
    /// How the chain is made.
    #[serde(default, skip_serializing_if = "TargetMips::is_average")]
    pub mip_filter: TargetMips,
    /// Two copies flipped after each pass that writes it (see the module
    /// docs).
    #[serde(default, skip_serializing_if = "is_false")]
    pub ping_pong: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn default_format() -> String {
    "rgba16float".into()
}
fn one() -> f32 {
    1.0
}

/// A uniform buffer of parameters, padded to `vec4`s.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BufferDesc {
    pub name: String,
    pub values: Vec<f32>,
}

/// Where a pass's WGSL comes from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShaderDesc {
    /// WGSL text.
    Source(String),
    /// A file relative to the pipeline file.
    Path(String),
}

/// How a compute pass is dispatched.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComputeDesc {
    /// The shader's work-group size, as `QUASAR_WORKGROUP_X`/`_Y`
    /// (default 8 x 8).
    #[serde(default = "workgroup")]
    pub workgroup: [u32; 2],
    /// Work groups to dispatch; default: enough to cover the first output
    /// one invocation per texel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<[u32; 3]>,
}

impl Default for ComputeDesc {
    fn default() -> Self {
        Self {
            workgroup: workgroup(),
            groups: None,
        }
    }
}

fn workgroup() -> [u32; 2] {
    [8, 8]
}

/// One pass.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PassDesc {
    pub name: String,
    pub shader: ShaderDesc,
    /// Textures read: `scene`, `depth`, `shadow`, a G-buffer, an image or a
    /// target.
    #[serde(default)]
    pub inputs: Vec<String>,
    /// Parameter buffers bound.
    #[serde(default)]
    pub buffers: Vec<String>,
    /// A target name, or `output` for the frame (one output).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Several targets written at once (`@location(0)`, `@location(1)`,
    /// ...). Use either this or `output`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<String>,
    /// A compute pass instead of a full-screen one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute: Option<ComputeDesc>,
    /// Run only while this holds: `option`, `!option` or
    /// `option <op> number` with `==`, `!=`, `<`, `<=`, `>`, `>=`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
}

impl PassDesc {
    /// The targets this pass writes, in `@location` order.
    pub fn written(&self) -> Vec<&str> {
        match &self.output {
            Some(output) => vec![output.as_str()],
            None => self.outputs.iter().map(String::as_str).collect(),
        }
    }
}

/// A sun shadow map: an orthographic depth map centred on the camera.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShadowDesc {
    /// Texels per side (64..=8192).
    #[serde(default = "shadow_size")]
    pub size: u32,
    /// Half the covered width, in world units.
    #[serde(default = "shadow_extent")]
    pub extent: f32,
    /// Depth range along the sun direction, centred on the camera.
    #[serde(default = "shadow_depth")]
    pub depth: f32,
}

impl Default for ShadowDesc {
    fn default() -> Self {
        Self {
            size: shadow_size(),
            extent: shadow_extent(),
            depth: shadow_depth(),
        }
    }
}

fn shadow_size() -> u32 {
    2048
}
fn shadow_extent() -> f32 {
    48.0
}
fn shadow_depth() -> f32 {
    192.0
}

/// An extra scene attachment the game's renderer writes beside colour,
/// at the frame's size. By convention `normal` (`rgba16float`) holds the
/// world-space normal in `rgb` and 1 in `a` where geometry was drawn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GbufferDesc {
    pub name: String,
    /// See [`FORMATS`].
    #[serde(default = "default_format")]
    pub format: String,
}

/// A texture loaded from the pack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageDesc {
    pub name: String,
    /// A PNG relative to the pipeline file.
    pub path: String,
    /// Colour data stored as sRGB (decoded to linear when sampled).
    #[serde(default, skip_serializing_if = "is_false")]
    pub srgb: bool,
}

/// An option's value: a switch or a number.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue {
    Bool(bool),
    Number(f32),
}

impl OptionValue {
    pub(super) fn number(self) -> f32 {
        match self {
            OptionValue::Bool(b) => f32::from(u8::from(b)),
            OptionValue::Number(n) => n,
        }
    }
}

/// A player-facing option: shaders see it as a constant, and pass
/// conditions test it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OptionDesc {
    pub name: String,
    /// The default value.
    pub value: OptionValue,
}

/// A pack's shader for one kind of scene draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProgramDesc {
    /// The draw kind (see [`DRAW_KINDS`]).
    pub kind: String,
    pub shader: ShaderDesc,
    /// G-buffers written after the scene colour, in `@location` order from
    /// 1.
    #[serde(default)]
    pub outputs: Vec<String>,
}

/// A pipeline file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PipelineDesc {
    pub format: u32,
    pub name: String,
    /// Scene colour format (`rgba8unorm` or `rgba16float`; default: the
    /// frame's format).
    #[serde(default)]
    pub scene_format: Option<String>,
    #[serde(default)]
    pub targets: Vec<TargetDesc>,
    #[serde(default)]
    pub buffers: Vec<BufferDesc>,
    /// A sun shadow map passes read as `shadow`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<ShadowDesc>,
    /// Extra scene attachments passes read by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gbuffers: Vec<GbufferDesc>,
    /// Textures loaded from the pack.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageDesc>,
    /// Player-facing options.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<OptionDesc>,
    /// Geometry programs by draw kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<ProgramDesc>,
    pub passes: Vec<PassDesc>,
}

/// Target and G-buffer formats a pipeline may name. Formats marked
/// storable can be written by compute passes.
pub const FORMATS: [(&str, bool); 10] = [
    ("rgba8unorm", true),
    ("rgba8unorm_srgb", false),
    ("rgba16float", true),
    ("rgba32float", true),
    ("r32float", true),
    ("rg32float", true),
    ("r16float", false),
    ("rg16float", false),
    ("r8unorm", false),
    ("rgb10a2unorm", false),
];

/// A pass condition, parsed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Condition {
    pub(super) option: String,
    negate: bool,
    compare: Option<(String, f32)>,
}

pub(super) fn parse_condition(text: &str) -> GraphicsResult<Condition> {
    let text = text.trim();
    for op in ["==", "!=", "<=", ">=", "<", ">"] {
        if let Some((left, right)) = text.split_once(op) {
            let option = left.trim().to_owned();
            ident(&option)?;
            let value: f32 = right
                .trim()
                .parse()
                .map_err(|_| error(format!("condition {text:?}: {right:?} is not a number")))?;
            return Ok(Condition {
                option,
                negate: false,
                compare: Some((op.to_owned(), value)),
            });
        }
    }
    let (negate, option) = match text.strip_prefix('!') {
        Some(rest) => (true, rest.trim()),
        None => (false, text),
    };
    ident(option)?;
    Ok(Condition {
        option: option.to_owned(),
        negate,
        compare: None,
    })
}

impl Condition {
    pub(super) fn holds(&self, value: OptionValue) -> bool {
        let v = value.number();
        let held = match &self.compare {
            None => v != 0.0,
            Some((op, n)) => match op.as_str() {
                "==" => v == *n,
                "!=" => v != *n,
                "<" => v < *n,
                "<=" => v <= *n,
                ">" => v > *n,
                _ => v >= *n,
            },
        };
        held != self.negate
    }
}

impl PipelineDesc {
    pub fn from_json(text: &str) -> GraphicsResult<Self> {
        serde_json::from_str(text).map_err(|e| error(format!("pipeline: {e}")))
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("pipeline serializes")
    }

    /// Checks names, references and order.
    pub fn validate(&self) -> GraphicsResult<()> {
        if self.format != PIPELINE_FORMAT {
            return Err(error(format!(
                "pipeline format {} is not {PIPELINE_FORMAT}",
                self.format
            )));
        }
        let mut taken: Vec<String> = [
            "scene",
            "depth",
            "output",
            "shadow",
            "quasar",
            "quasar_sampler",
            "quasar_repeat_sampler",
            "quasar_point_sampler",
            "quasar_shadow_sampler",
        ]
        .map(str::to_owned)
        .to_vec();
        let claim = |name: &str, taken: &mut Vec<String>| -> GraphicsResult<()> {
            ident(name)?;
            if taken.iter().any(|n| n == name) {
                return Err(error(format!("duplicate or reserved name {name}")));
            }
            taken.push(name.to_owned());
            Ok(())
        };
        // Readable before any pass runs.
        let mut readable = vec!["scene".to_owned(), "depth".to_owned()];
        if let Some(shadow) = &self.shadow {
            if !(64..=8192).contains(&shadow.size) {
                return Err(error("shadow: size must be in 64..=8192"));
            }
            if !(shadow.extent > 0.0 && shadow.depth > 0.0) {
                return Err(error("shadow: extent and depth must be positive"));
            }
            readable.push("shadow".to_owned());
        }
        for g in &self.gbuffers {
            claim(&g.name, &mut taken)?;
            format(&g.format)?;
            readable.push(g.name.clone());
        }
        for image in &self.images {
            claim(&image.name, &mut taken)?;
            if image.path.is_empty() {
                return Err(error(format!("image {}: no path", image.name)));
            }
            readable.push(image.name.clone());
        }
        for t in &self.targets {
            if t.mip_filter == TargetMips::Linear && !filterable(format(&t.format)?) {
                return Err(error(format!(
                    "target {}: {} has no linear filter",
                    t.name, t.format
                )));
            }
            claim(&t.name, &mut taken)?;
            format(&t.format)?;
            match t.size {
                Some([w, h]) if w == 0 || h == 0 || w > 16384 || h > 16384 => {
                    return Err(error(format!("target {}: size must be 1..=16384", t.name)));
                }
                Some(_) => {}
                None if !(t.scale > 0.0 && t.scale <= 4.0) => {
                    return Err(error(format!("target {}: scale must be in (0, 4]", t.name)));
                }
                None => {}
            }
            if t.clear_color
                .is_some_and(|c| c.iter().any(|v| !v.is_finite()))
            {
                return Err(error(format!("target {}: clear colour", t.name)));
            }
            if t.ping_pong && t.keep {
                return Err(error(format!(
                    "target {}: keep doesn't go with ping_pong; read the target instead",
                    t.name
                )));
            }
            if t.ping_pong {
                readable.push(t.name.clone());
            }
        }
        for b in &self.buffers {
            claim(&b.name, &mut taken)?;
            if b.values.is_empty() || b.values.len() > 256 {
                return Err(error(format!("buffer {}: 1..=256 values", b.name)));
            }
        }
        for o in &self.options {
            claim(&o.name, &mut taken)?;
            if !o.value.number().is_finite() {
                return Err(error(format!("option {}: not finite", o.name)));
            }
        }
        if let Some(f) = &self.scene_format
            && !filterable(format(f)?)
        {
            return Err(error(format!("scene_format {f}: things can't blend in it")));
        }
        let mut kinds = Vec::new();
        for program in &self.programs {
            ident(&program.kind)?;
            if kinds.contains(&program.kind) {
                return Err(error(format!("two programs for {}", program.kind)));
            }
            kinds.push(program.kind.clone());
            for (i, output) in program.outputs.iter().enumerate() {
                if !self.gbuffers.iter().any(|g| g.name == *output) {
                    return Err(error(format!(
                        "program {}: output {output} is not a G-buffer",
                        program.kind
                    )));
                }
                if program.outputs[..i].contains(output) {
                    return Err(error(format!(
                        "program {}: writes {output} twice",
                        program.kind
                    )));
                }
            }
            if program.outputs.len() > 7 {
                return Err(error(format!(
                    "program {}: at most 7 outputs",
                    program.kind
                )));
            }
        }
        if self.passes.is_empty() {
            return Err(error("a pipeline needs at least one pass"));
        }
        for (i, p) in self.passes.iter().enumerate() {
            let last = i + 1 == self.passes.len();
            let written = p.written();
            if p.output.is_some() == !p.outputs.is_empty() {
                return Err(error(format!(
                    "pass {}: give either output or outputs",
                    p.name
                )));
            }
            if written.len() > 8 {
                return Err(error(format!("pass {}: at most 8 outputs", p.name)));
            }
            if (written.first() == Some(&"output")) != last
                || written.iter().skip(1).any(|w| *w == "output")
            {
                return Err(error(format!(
                    "pass {}: only the last pass writes output, and it must (first)",
                    p.name
                )));
            }
            if let Some(condition) = &p.condition {
                let c = parse_condition(condition)?;
                if !self.options.iter().any(|o| o.name == c.option) {
                    return Err(error(format!(
                        "pass {}: condition names unknown option {}",
                        p.name, c.option
                    )));
                }
                if last {
                    return Err(error(format!(
                        "pass {}: the last pass writes the frame and can't be conditional",
                        p.name
                    )));
                }
            }
            if let Some(compute) = &p.compute {
                if last {
                    return Err(error(format!(
                        "pass {}: the last pass must be a full-screen pass",
                        p.name
                    )));
                }
                if compute.workgroup.iter().any(|v| *v == 0 || *v > 256)
                    || compute.workgroup[0] * compute.workgroup[1] > 256
                {
                    return Err(error(format!("pass {}: work group size", p.name)));
                }
                if compute.groups.is_some_and(|g| g.contains(&0)) {
                    return Err(error(format!("pass {}: zero work groups", p.name)));
                }
            }
            for (k, output) in written.iter().enumerate() {
                if *output == "output" {
                    continue;
                }
                let Some(target) = self.targets.iter().find(|t| t.name == *output) else {
                    return Err(error(format!("pass {}: unknown target {output}", p.name)));
                };
                if written[..k].contains(output) {
                    return Err(error(format!("pass {}: writes {output} twice", p.name)));
                }
                if p.compute.is_some()
                    && !FORMATS
                        .iter()
                        .any(|(f, storable)| *f == target.format && *storable)
                {
                    return Err(error(format!(
                        "pass {}: compute can't write {} ({})",
                        p.name, output, target.format
                    )));
                }
                if p.inputs.contains(&output.to_string()) && !target.ping_pong {
                    return Err(error(format!(
                        "pass {}: reads its own output (make {output} ping_pong)",
                        p.name
                    )));
                }
            }
            for input in &p.inputs {
                if !readable.contains(input) {
                    return Err(error(format!(
                        "pass {}: input {input} is not scene, depth, shadow, a G-buffer, an image or an earlier target",
                        p.name
                    )));
                }
            }
            for b in &p.buffers {
                if !self.buffers.iter().any(|d| d.name == *b) {
                    return Err(error(format!("pass {}: unknown buffer {b}", p.name)));
                }
            }
            for w in written {
                if !readable.iter().any(|r| r == w) {
                    readable.push(w.to_owned());
                }
            }
        }
        Ok(())
    }
}

fn ident(name: &str) -> GraphicsResult<()> {
    let mut chars = name.chars();
    let ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if ok {
        Ok(())
    } else {
        Err(error(format!("{name:?} is not a lowercase identifier")))
    }
}

pub(super) fn format(name: &str) -> GraphicsResult<TextureFormat> {
    Ok(match name {
        "rgba8unorm" => TextureFormat::Rgba8Unorm,
        "rgba8unorm_srgb" => TextureFormat::Rgba8UnormSrgb,
        "rgba16float" => TextureFormat::Rgba16Float,
        "rgba32float" => TextureFormat::Rgba32Float,
        "r32float" => TextureFormat::R32Float,
        "rg32float" => TextureFormat::Rg32Float,
        "r16float" => TextureFormat::R16Float,
        "rg16float" => TextureFormat::Rg16Float,
        "r8unorm" => TextureFormat::R8Unorm,
        "rgb10a2unorm" => TextureFormat::Rgb10a2Unorm,
        other => return Err(error(format!("unknown target format {other}"))),
    })
}

/// The WGSL name of a storage texture format.
pub(super) fn storage_format(format: TextureFormat) -> &'static str {
    match format {
        TextureFormat::Rgba8Unorm => "rgba8unorm",
        TextureFormat::Rgba16Float => "rgba16float",
        TextureFormat::Rgba32Float => "rgba32float",
        TextureFormat::R32Float => "r32float",
        _ => "rg32float",
    }
}

/// Whether textures of this format can be sampled with filtering.
fn filterable(format: TextureFormat) -> bool {
    !matches!(
        format,
        TextureFormat::R32Float | TextureFormat::Rg32Float | TextureFormat::Rgba32Float
    )
}

pub(super) fn sample_filterable(desc: &PipelineDesc, input: &str) -> bool {
    let named = desc
        .targets
        .iter()
        .map(|t| (&t.name, &t.format))
        .chain(desc.gbuffers.iter().map(|g| (&g.name, &g.format)));
    for (name, f) in named {
        if name == input {
            return format(f).is_ok_and(filterable);
        }
    }
    true
}

/// The option constants every pass and program sees.
pub(super) fn option_constants(options: &[OptionDesc]) -> String {
    let mut out = String::new();
    for o in options {
        match o.value {
            OptionValue::Bool(b) => out.push_str(&format!("const {}: bool = {b};\n", o.name)),
            OptionValue::Number(n) => out.push_str(&format!("const {}: f32 = {n:?};\n", o.name)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(json: &str) -> PipelineDesc {
        PipelineDesc::from_json(json).unwrap()
    }

    #[test]
    fn validation_checks_names_inputs_and_order() {
        let ok = r#"{"format":1,"name":"p","targets":[{"name":"half","scale":0.5}],
            "buffers":[{"name":"params","values":[1,2,3]}],
            "passes":[
              {"name":"a","shader":{"source":""},"inputs":["scene","depth"],"output":"half"},
              {"name":"b","shader":{"source":""},"inputs":["scene","half"],"buffers":["params"],"output":"output"}]}"#;
        desc(ok).validate().unwrap();
        let round = desc(&desc(ok).to_json());
        assert_eq!(round, desc(ok));
        for (bad, why) in [
            (
                ok.replace(r#""output":"half""#, r#""output":"nope""#),
                "unknown target",
            ),
            (
                ok.replace(r#""inputs":["scene","half"]"#, r#""inputs":["later"]"#),
                "input later is not",
            ),
            (
                ok.replace(r#""output":"output""#, r#""output":"half""#),
                "only the last pass writes output",
            ),
            (
                ok.replace(r#""buffers":["params"]"#, r#""buffers":["x"]"#),
                "unknown buffer",
            ),
            (
                ok.replace(r#""name":"half""#, r#""name":"Half""#),
                "identifier",
            ),
            (ok.replace(r#""format":1"#, r#""format":2"#), "format"),
        ] {
            let e = desc(&bad).validate().unwrap_err().to_string();
            assert!(e.contains(why), "{why:?} is not in {e:?}");
        }
    }

    #[test]
    fn shadow_and_gbuffer_inputs_validate() {
        let ok = r#"{"format":1,"name":"p","shadow":{"size":512},
            "gbuffers":[{"name":"normal"}],
            "passes":[{"name":"a","shader":{"source":""},"inputs":["scene","normal","shadow"],"output":"output"}]}"#;
        let d = desc(ok);
        d.validate().unwrap();
        assert_eq!(d.shadow.as_ref().unwrap().extent, 48.0);
        assert_eq!(d.gbuffers[0].format, "rgba16float");
        assert_eq!(desc(&d.to_json()), d);
        // Pipelines without them still serialize without the fields.
        let plain = r#"{"format":1,"name":"p","passes":[{"name":"a","shader":{"source":""},"output":"output"}]}"#;
        assert!(!desc(plain).to_json().contains("shadow"));
        for (bad, why) in [
            (
                ok.replace(r#""shadow":{"size":512},"#, ""),
                "input shadow is not",
            ),
            (ok.replace(r#""size":512"#, r#""size":16"#), "shadow: size"),
            (
                ok.replace(r#"{"name":"normal"}"#, r#"{"name":"depth"}"#),
                "reserved",
            ),
            (
                ok.replace(
                    r#"{"name":"normal"}"#,
                    r#"{"name":"normal","format":"bgra"}"#,
                ),
                "format",
            ),
            (
                ok.replace(r#""gbuffers":[{"name":"normal"}],"#, ""),
                "input normal is not",
            ),
        ] {
            let e = desc(&bad).validate().unwrap_err().to_string();
            assert!(e.contains(why), "{why:?} is not in {e:?}");
        }
    }

    #[test]
    fn pack_features_validate() {
        let ok = r#"{"format":1,"name":"p",
            "gbuffers":[{"name":"normal"}],
            "images":[{"name":"noise","path":"noise.png"}],
            "options":[{"name":"bloom","value":true},{"name":"quality","value":2}],
            "targets":[{"name":"acc","ping_pong":true},{"name":"c","format":"rgba32float","size":[16,16],"mipmaps":true},{"name":"d"}],
            "programs":[{"kind":"terrain_solid","outputs":["normal"],"shader":{"source":""}}],
            "passes":[
              {"name":"k","compute":{"workgroup":[16,16]},"inputs":["noise"],"output":"c","shader":{"source":""}},
              {"name":"m","inputs":["acc","c"],"outputs":["acc","d"],"condition":"quality >= 2","shader":{"source":""}},
              {"name":"f","inputs":["d","acc"],"output":"output","shader":{"source":""}}]}"#;
        let d = desc(ok);
        d.validate().unwrap();
        assert_eq!(desc(&d.to_json()), d);
        assert_eq!(d.passes[1].written(), ["acc", "d"]);
        for (bad, why) in [
            (
                ok.replace(r#""ping_pong":true"#, r#""keep":true"#),
                "reads its own output",
            ),
            (
                ok.replace(r#""outputs":["acc","d"]"#, r#""outputs":["acc","acc"]"#),
                "twice",
            ),
            (
                ok.replace(r#""output":"c""#, r#""output":"c","outputs":["d"]"#),
                "either output or outputs",
            ),
            (
                ok.replace(r#""format":"rgba32float""#, r#""format":"rg16float""#),
                "compute can't write",
            ),
            (
                ok.replace(r#""workgroup":[16,16]"#, r#""workgroup":[32,32]"#),
                "work group size",
            ),
            (
                ok.replace(r#""quality >= 2""#, r#""speed >= 2""#),
                "unknown option",
            ),
            (
                ok.replace(r#""quality >= 2""#, r#""quality >= x""#),
                "is not a number",
            ),
            (
                ok.replace(r#""outputs":["normal"]"#, r#""outputs":["d"]"#),
                "is not a G-buffer",
            ),
            (
                ok.replace(r#""inputs":["noise"]"#, r#""inputs":["d"]"#),
                "input d is not",
            ),
            (
                ok.replace(r#""size":[16,16]"#, r#""size":[0,16]"#),
                "size must be",
            ),
            (
                ok.replace(r#"{"name":"f","#, r#"{"name":"f","condition":"bloom","#),
                "can't be conditional",
            ),
            (
                ok.replace(r#""ping_pong":true"#, r#""ping_pong":true,"keep":true"#),
                "keep doesn't go",
            ),
            (
                ok.replace(r#""name":"quality""#, r#""name":"noise""#),
                "duplicate",
            ),
        ] {
            let e = desc(&bad).validate().unwrap_err().to_string();
            assert!(e.contains(why), "{why:?} is not in {e:?}");
        }
        let c = parse_condition("!bloom").unwrap();
        assert!(!c.holds(OptionValue::Bool(true)) && c.holds(OptionValue::Bool(false)));
        let c = parse_condition(" quality < 3 ").unwrap();
        assert!(c.holds(OptionValue::Number(2.0)) && !c.holds(OptionValue::Number(3.0)));
        assert_eq!(
            option_constants(&d.options),
            "const bloom: bool = true;\nconst quality: f32 = 2.0;\n"
        );
    }

    #[test]
    fn a_compute_pass_made_in_code_is_as_one_from_a_file() {
        let read: ComputeDesc = serde_json::from_str("{}").unwrap();
        assert_eq!(read, ComputeDesc::default());
    }
}
