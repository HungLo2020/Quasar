//! Shaders of a game's own that say what a surface looks like, or how it is
//! shaped, and leave light, shadows and fog to the renderer.
use super::*;
use quasar_frame::rgba8_texture;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use vulkanic_gal::naga as ir;

/// What a [`MaterialShader`] is given and changes, as WGSL. It needn't be
/// added to a shader.
pub const MATERIAL_WGSL: &str = include_str!("surface.wgsl");

/// Of the group with a shader's own settings.
const PARAMETERS: u32 = 0;
const REPEATING: u32 = 1;
const FIRST_TEXTURE: u32 = 2;
/// How many textures a shader can have besides those of its material.
pub const MAX_SHADER_TEXTURES: usize = 8;

/// A mistake in a [`MaterialShader`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterialShaderError {
    /// Where in the source, counted from 1.
    pub line: Option<u32>,
    pub message: String,
}

impl MaterialShaderError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            line: None,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for MaterialShaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(line) = self.line {
            write!(f, "line {line}: ")?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for MaterialShaderError {}

/// What a parameter of a [`MaterialShader`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterKind {
    /// One `f32`, or as many as a `vec2`, `vec3` or `vec4` has.
    Numbers(usize),
    /// `i32`.
    Whole,
    /// `u32`.
    Count,
    /// An `override` that is on or off.
    Switch,
}

impl ParameterKind {
    /// How many numbers it is made of.
    pub fn len(self) -> usize {
        match self {
            Self::Numbers(n) => n,
            _ => 1,
        }
    }

    /// Never: each has at least one number.
    pub fn is_empty(self) -> bool {
        false
    }
}

/// A setting that a [`MaterialShader`] declares.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderParameter {
    pub name: String,
    pub kind: ParameterKind,
    /// What it is in a material that doesn't say. A switch that is on is 1.
    pub default: Vec<f32>,
    /// Whether it is an `override`: each value makes a pipeline of its own,
    /// which leaves out what isn't needed.
    pub is_variant: bool,
    offset: u32,
}

/// A shader for surfaces, checked and ready for any graphics card.
///
/// It is WGSL with one or both of these functions:
///
/// ```wgsl
/// fn surface(in: SurfaceInput, out: ptr<function, Surface>) { .. }
/// fn shape(in: ShapeInput, out: ptr<function, Shape>) { .. }
/// ```
///
/// `out` holds what the material says; the shader changes what it wants to.
/// [`MATERIAL_WGSL`] has the types. Light, shadows, fog and reflections come
/// after `surface`. `shape` moves vertices, also those in shadows.
///
/// A `struct Parameters` with `var<uniform> parameters: Parameters;` holds
/// settings, `const defaults: Parameters` what they usually are, and each
/// `var name: texture_2d<f32>;` is a picture, for
/// `textureSample(name, repeating, uv)`. They need no bindings. An `override`
/// is a setting of which each value gets a shader of its own. `const reach:
/// f32` says how far `shape` moves vertices at most, and `const see_through =
/// true;` that things may be seen through what it draws.
///
/// ```
/// let shader = quasar_render_3d::MaterialShader::new(
///     "struct Parameters { speed: f32 }
///      const defaults = Parameters(2.0);
///      var<uniform> parameters: Parameters;
///      fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
///          (*out).glow = vec3<f32>(1.0, 0.4, 0.1) * abs(sin(in.time * parameters.speed));
///      }",
/// )?;
/// assert_eq!(shader.parameter("speed").unwrap().default, [2.0]);
/// # Ok::<(), quasar_render_3d::MaterialShaderError>(())
/// ```
#[derive(Clone, Debug)]
pub struct MaterialShader(Arc<Checked>);

#[derive(Debug)]
struct Checked {
    /// Of the source.
    key: u64,
    picture: ir::Module,
    shadow: ir::Module,
    parameters: Vec<ShaderParameter>,
    /// Bytes of `Parameters`, or 0.
    size: u32,
    textures: Vec<String>,
    shapes: bool,
    uses_time: bool,
    reach: f32,
    is_see_through: bool,
}

impl PartialEq for MaterialShader {
    /// Whether they have the same source.
    fn eq(&self, other: &Self) -> bool {
        self.0.key == other.0.key
    }
}

impl MaterialShader {
    /// Reads and checks a shader, without a graphics card.
    pub fn new(source: &str) -> Result<Self, MaterialShaderError> {
        let code = without_comments(source);
        let has = |name: &str| declares(&code, "fn", name);
        let (surface, shape) = (has("surface"), has("shape"));
        if !surface && !shape {
            return Err(MaterialShaderError::new(
                "needs a function `surface`, or one `shape`",
            ));
        }
        // The shader comes first, so that lines are counted from its start.
        let mut whole =
            format!("{source}\n@group(1) @binding({REPEATING}) var repeating: sampler;\n");
        if !surface {
            whole += "fn surface(in: SurfaceInput, out: ptr<function, Surface>) {}\n";
        }
        if !shape {
            whole += "fn shape(in: ShapeInput, out: ptr<function, Shape>) {}\n";
        }
        let reaches = declares(&code, "const", "reach");
        if reaches {
            // As a number of a type, which stays in the module.
            whole += "const engine_reach: f32 = reach;\n";
        }
        if declares(&code, "const", "see_through") {
            whole += "const engine_see_through: bool = see_through;\n";
        }
        whole += MATERIAL_WGSL;
        whole += include_str!("vertices.wgsl");
        let picture = [
            &whole,
            include_str!("material_picture.wgsl"),
            FULL_LIGHTING_WGSL,
            include_str!("surface_body.frag.wgsl"),
        ];
        let picture = Parsed::new(source, picture.concat())?;
        let shadow = [&whole, include_str!("material_shadow.wgsl")].concat();
        let shadow = Parsed::new(source, shadow).map_err(|mut e| {
            e.message += " (in shadows, where only the shader's own code and `chosen_color` exist)";
            e
        })?;
        let (parameters, size) = picture.parameters()?;
        let mut hasher = DefaultHasher::new();
        source.hash(&mut hasher);
        Ok(Self(Arc::new(Checked {
            // 0 stands for no shader.
            key: hasher.finish().max(1),
            parameters,
            size,
            textures: picture.textures,
            shapes: shape,
            uses_time: words(&code).any(|w| w == "time"),
            reach: number(&picture.module, "engine_reach")
                .unwrap_or(0.0)
                .max(0.0),
            is_see_through: number(&picture.module, "engine_see_through") == Some(1.0),
            picture: picture.module,
            shadow: shadow.module,
        })))
    }

    /// Its settings, in the order of the source.
    pub fn parameters(&self) -> &[ShaderParameter] {
        &self.0.parameters
    }

    pub fn parameter(&self, name: &str) -> Option<&ShaderParameter> {
        self.0.parameters.iter().find(|p| p.name == name)
    }

    /// The names of its pictures.
    pub fn textures(&self) -> &[String] {
        &self.0.textures
    }

    /// Says why it can't take `values` for the parameter `name`.
    pub fn check_parameter(&self, name: &str, values: &[f32]) -> Result<(), String> {
        let Some(parameter) = self.parameter(name) else {
            let known = self.0.parameters.iter().map(|p| p.name.as_str());
            return Err(unknown("parameter", name, known));
        };
        let count = parameter.kind.len();
        if values.iter().any(|v| !v.is_finite()) {
            return Err(format!("the parameter `{name}` of the shader isn't finite"));
        }
        if values.len() == count {
            return Ok(());
        }
        Err(match count {
            1 => format!("the parameter `{name}` of the shader needs a number"),
            _ => format!("the parameter `{name}` of the shader needs {count} numbers"),
        })
    }

    /// Says so if it has no picture called `name`.
    pub fn check_texture(&self, name: &str) -> Result<(), String> {
        if self.0.textures.iter().any(|t| t == name) {
            return Ok(());
        }
        let known = self.0.textures.iter().map(String::as_str);
        Err(unknown("picture", name, known))
    }

    /// Whether it moves vertices.
    pub fn shapes(&self) -> bool {
        self.0.shapes
    }

    /// Whether it may look different later on.
    pub fn uses_time(&self) -> bool {
        self.0.uses_time
    }

    /// How far it moves vertices at most, in the units of the mesh: its
    /// `const reach`. Draw with [`Mesh::reaching`] this much further, or a
    /// thing vanishes at the edge of the picture too soon.
    pub fn reach(&self) -> f32 {
        self.0.reach
    }

    /// Whether its `const see_through` says that it needs a transparent
    /// material ([`Material::transparent`](crate::Material::transparent)) for
    /// the `opacity` it sets.
    pub fn is_see_through(&self) -> bool {
        self.0.is_see_through
    }

    /// Compiles it for a graphics card.
    pub fn compile(&self, gpu: &Gpu) -> GraphicsResult<CompiledShader> {
        let d = &gpu.device;
        let module = |label, module: &ir::Module| {
            checked(gpu, || {
                d.create_shader_module(ShaderModuleDescriptor {
                    label: Some(label),
                    source: ShaderSource::Naga(std::borrow::Cow::Owned(module.clone())),
                })
            })
        };
        let mut entries = vec![sampler_entry(REPEATING, false)];
        if self.0.size > 0 {
            entries.push(BindGroupLayoutEntry {
                binding: PARAMETERS,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            });
        }
        let textures = (FIRST_TEXTURE..).take(self.0.textures.len());
        entries.extend(textures.map(|i| image_entry(i, TextureViewDimension::D2, false)));
        for entry in &mut entries {
            entry.visibility = ShaderStages::VERTEX_FRAGMENT;
        }
        let (_, white) = rgba8_texture(gpu, "no shader picture", 1, 1, &[255; 4])?;
        Ok(CompiledShader(Arc::new(Compiled {
            shader: self.clone(),
            picture: module("material shader", &self.0.picture)?,
            shadow: module("material shader in shadows", &self.0.shadow)?,
            layout: d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("material shader"),
                entries: &entries,
            }),
            sampler: d.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: MipmapFilterMode::Linear,
                address_mode_u: AddressMode::Repeat,
                address_mode_v: AddressMode::Repeat,
                ..Default::default()
            }),
            white,
        })))
    }
}

/// A [`MaterialShader`] on a graphics card.
#[derive(Clone, Debug)]
pub struct CompiledShader(Arc<Compiled>);

#[derive(Debug)]
struct Compiled {
    shader: MaterialShader,
    picture: ShaderModule,
    shadow: ShaderModule,
    layout: BindGroupLayout,
    sampler: Sampler,
    white: TextureView,
}

impl CompiledShader {
    pub fn shader(&self) -> &MaterialShader {
        &self.0.shader
    }

    /// The shader with settings: `numbers` by the names of its
    /// [`parameters`](MaterialShader::parameters), and `pictures` by those of
    /// its [`textures`](MaterialShader::textures). What is left out has its
    /// default, or is white.
    pub fn with(
        &self,
        gpu: &Gpu,
        numbers: &[(&str, &[f32])],
        pictures: &[(&str, &TextureView)],
    ) -> GraphicsResult<ShaderMaterial> {
        let checked = &self.0.shader.0;
        for (name, values) in numbers {
            self.0.shader.check_parameter(name, values).map_err(error)?;
        }
        for (name, _) in pictures {
            self.0.shader.check_texture(name).map_err(error)?;
        }
        let mut data = vec![0u8; checked.size as usize];
        let mut constants = Vec::new();
        for p in &checked.parameters {
            let given = numbers.iter().find(|(name, _)| *name == p.name);
            let values = given.map_or(&p.default[..], |(_, values)| values);
            if p.is_variant {
                constants.push((p.name.clone(), f64::from(values[0])));
                continue;
            }
            for (i, v) in values.iter().enumerate() {
                let bytes = match p.kind {
                    ParameterKind::Whole => (*v as i32).to_ne_bytes(),
                    ParameterKind::Count => (*v as u32).to_ne_bytes(),
                    _ => v.to_ne_bytes(),
                };
                let at = p.offset as usize + i * 4;
                data[at..at + 4].copy_from_slice(&bytes);
            }
        }
        let parameters = (!data.is_empty())
            .then(|| buffer(gpu, "shader parameters", &data, BufferUsages::UNIFORM));
        let mut entries = vec![(REPEATING, BindingResource::Sampler(&self.0.sampler))];
        entries.extend((parameters.iter()).map(|b| (PARAMETERS, b.as_entire_binding())));
        for (i, name) in (FIRST_TEXTURE..).zip(&checked.textures) {
            let given = pictures.iter().find(|(n, _)| n == name);
            let view = given.map_or(&self.0.white, |(_, view)| view);
            entries.push((i, BindingResource::TextureView(view)));
        }
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("shader material"),
            layout: &self.0.layout,
            entries: &(entries.into_iter())
                .map(|(binding, resource)| BindGroupEntry { binding, resource })
                .collect::<Vec<_>>(),
        });
        let mut variant = DefaultHasher::new();
        checked.key.hash(&mut variant);
        for (name, value) in &constants {
            (name, value.to_bits()).hash(&mut variant);
        }
        Ok(ShaderMaterial(Arc::new(Settings {
            shader: self.clone(),
            group,
            constants,
            variant: variant.finish().max(1),
        })))
    }
}

fn unknown<'a>(what: &str, name: &str, known: impl Iterator<Item = &'a str>) -> String {
    let known: Vec<_> = known.collect();
    let known = if known.is_empty() {
        "it has none".to_owned()
    } else {
        format!("it has {}", known.join(", "))
    };
    format!("the shader has no {what} `{name}`; {known}")
}

/// A [`CompiledShader`] with its settings, for
/// [`SurfaceMaterial::shader`] and [`ShadowCaster::shader`]. Cheap to clone.
#[derive(Clone, Debug)]
pub struct ShaderMaterial(Arc<Settings>);

#[derive(Debug)]
struct Settings {
    shader: CompiledShader,
    group: BindGroup,
    constants: Vec<(String, f64)>,
    variant: u64,
}

impl PartialEq for ShaderMaterial {
    /// Whether they are the same one.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl ShaderMaterial {
    pub fn shader(&self) -> &MaterialShader {
        self.0.shader.shader()
    }

    /// The same number for all that share a pipeline. Never 0.
    pub(crate) fn variant(&self) -> u64 {
        self.0.variant
    }

    pub(crate) fn group(&self) -> &BindGroup {
        &self.0.group
    }

    pub(crate) fn layout(&self) -> &BindGroupLayout {
        &self.0.shader.0.layout
    }

    /// The program for pictures or that for shadows.
    pub(crate) fn module(&self, shadow: bool) -> &ShaderModule {
        let compiled = &self.0.shader.0;
        if shadow {
            &compiled.shadow
        } else {
            &compiled.picture
        }
    }

    pub(crate) fn constants(&self) -> Vec<(&str, f64)> {
        let constants = self.0.constants.iter();
        constants.map(|(name, v)| (name.as_str(), *v)).collect()
    }
}

/// A shader with all that goes around it.
struct Parsed {
    module: ir::Module,
    textures: Vec<String>,
}

impl Parsed {
    /// `own` is the first part of `whole`.
    fn new(own: &str, whole: String) -> Result<Self, MaterialShaderError> {
        // In the first line, so that the others keep their numbers.
        const FIRST: &str = "diagnostic(off, derivative_uniformity); ";
        let whole = format!("{FIRST}{whole}");
        let lines = own.lines().count() as u32;
        let wrong = |line: Option<u32>, message: String| match line {
            Some(line) if line > lines => {
                let hint = "`surface` and `shape` need to be `fn surface(in: SurfaceInput, out: ptr<function, Surface>)` and `fn shape(in: ShapeInput, out: ptr<function, Shape>)`, and names of the engine's shader can't be used again";
                MaterialShaderError::new(format!("{message}: {hint}"))
            }
            line => MaterialShaderError { line, message },
        };
        let mut module = ir::front::wgsl::parse_str(&whole).map_err(|e| {
            // Of two things with one name, the shader's own is the wrong one.
            let places = e.labels().filter_map(|(span, _)| span.to_range());
            let first = places.map(|r| r.start).min();
            let line = first.map(|at| line_of(&whole, at));
            wrong(line, e.message().to_owned())
        })?;
        let textures = bind(&mut module, FIRST.len() + own.len(), &whole)?;
        let info = ir::valid::Validator::new(
            ir::valid::ValidationFlags::all(),
            ir::valid::Capabilities::default() | ir::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32,
        )
        .validate(&module);
        if let Err(e) = info {
            let places = e.spans().filter_map(|(span, _)| span.to_range());
            // The function and what is wrong in it.
            let place = places.min_by_key(|r| r.len()).map(|r| r.start);
            let line = place.map(|at| line_of(&whole, at));
            return Err(wrong(line, quasar_frame::error_chain(e.as_inner())));
        }
        Ok(Self { module, textures })
    }

    /// The settings, and how many bytes `Parameters` has.
    fn parameters(&self) -> Result<(Vec<ShaderParameter>, u32), MaterialShaderError> {
        let module = &self.module;
        let mut all = Vec::new();
        let mut size = 0;
        let var = module
            .global_variables
            .iter()
            .find(|(_, v)| matches!(v.binding, Some(b) if (b.group, b.binding) == (1, PARAMETERS)));
        if let Some((_, var)) = var {
            let ir::TypeInner::Struct { members, span } = &module.types[var.ty].inner else {
                return Err(MaterialShaderError::new("`parameters` has to be a struct"));
            };
            size = *span;
            let defaults = constant(module, "defaults");
            if let Some(ty) = defaults.map(|c| c.ty)
                && ty != var.ty
            {
                return Err(MaterialShaderError::new(
                    "`defaults` has to be of the type of `parameters`",
                ));
            }
            let mut usual = Vec::new();
            let known = defaults.is_none_or(|c| flat(module, c.init, &mut usual).is_some());
            if !known {
                return Err(MaterialShaderError::new(
                    "`defaults` can only have numbers in it that are written out",
                ));
            }
            let mut usual = usual.into_iter();
            for member in members {
                let name = member.name.clone().unwrap_or_default();
                let kind = kind_of(&module.types[member.ty].inner).ok_or_else(|| {
                    MaterialShaderError::new(format!(
                        "the parameter `{name}` has to be f32, i32, u32, vec2<f32>, vec3<f32> or vec4<f32>"
                    ))
                })?;
                let mut default: Vec<f32> = usual.by_ref().take(kind.len()).collect();
                default.resize(kind.len(), 0.0);
                all.push(ShaderParameter {
                    name,
                    kind,
                    default,
                    is_variant: false,
                    offset: member.offset,
                });
            }
        }
        for (_, o) in module.overrides.iter() {
            let kind = match module.types[o.ty].inner {
                ir::TypeInner::Scalar(ir::Scalar::BOOL) => Some(ParameterKind::Switch),
                ref inner => kind_of(inner),
            };
            let (Some(name), Some(kind)) = (o.name.clone(), kind) else {
                continue;
            };
            let mut default = Vec::new();
            if let Some(init) = o.init {
                flat(module, init, &mut default);
            }
            if default.len() != 1 {
                return Err(MaterialShaderError::new(format!(
                    "the override `{name}` needs a value that is written out"
                )));
            }
            all.push(ShaderParameter {
                name,
                kind,
                default,
                is_variant: true,
                offset: 0,
            });
        }
        Ok((all, size))
    }
}

/// Gives the variables of the shader itself, those before `end`, their
/// bindings. Returns the names of its textures.
fn bind(
    module: &mut ir::Module,
    end: usize,
    whole: &str,
) -> Result<Vec<String>, MaterialShaderError> {
    let types = &module.types;
    let mut own: Vec<_> = (module.global_variables.iter_mut_span())
        .filter_map(|(_, var, span)| Some((span.to_range()?.start, var)))
        .filter(|(at, _)| *at < end)
        .collect();
    own.sort_by_key(|(at, _)| *at);
    let mut textures = Vec::new();
    for (at, var) in own {
        let name = var.name.clone().unwrap_or_default();
        let wrong = |message: &str| {
            Err(MaterialShaderError {
                line: Some(line_of(whole, at)),
                message: format!("`{name}`: {message}"),
            })
        };
        let binding = match var.space {
            ir::AddressSpace::Private => continue,
            _ if var.binding.is_some() => {
                return wrong("leave out @group and @binding, which the engine gives it");
            }
            ir::AddressSpace::Uniform if name == "parameters" => PARAMETERS,
            ir::AddressSpace::Handle => {
                let picture = matches!(
                    types[var.ty].inner,
                    ir::TypeInner::Image {
                        dim: ir::ImageDimension::D2,
                        arrayed: false,
                        class: ir::ImageClass::Sampled {
                            kind: ir::ScalarKind::Float,
                            multi: false,
                        },
                    }
                );
                if !picture {
                    return wrong(
                        "only pictures of the type texture_2d<f32> can be declared; the sampler for them is `repeating`",
                    );
                }
                if textures.len() == MAX_SHADER_TEXTURES {
                    return wrong(&format!(
                        "a shader has at most {MAX_SHADER_TEXTURES} pictures"
                    ));
                }
                textures.push(name);
                FIRST_TEXTURE + textures.len() as u32 - 1
            }
            _ => {
                return wrong(
                    "a shader has settings in `var<uniform> parameters: Parameters`, pictures, and var<private>",
                );
            }
        };
        var.binding = Some(ir::ResourceBinding { group: 1, binding });
    }
    Ok(textures)
}

fn line_of(source: &str, at: usize) -> u32 {
    1 + source.as_bytes()[..at.min(source.len())]
        .iter()
        .filter(|b| **b == b'\n')
        .count() as u32
}

fn constant<'m>(module: &'m ir::Module, name: &str) -> Option<&'m ir::Constant> {
    let mut all = module.constants.iter().map(|(_, c)| c);
    all.find(|c| c.name.as_deref() == Some(name))
}

fn number(module: &ir::Module, name: &str) -> Option<f32> {
    let mut out = Vec::new();
    flat(module, constant(module, name)?.init, &mut out)?;
    out.first().copied().filter(|v| v.is_finite())
}

fn kind_of(inner: &ir::TypeInner) -> Option<ParameterKind> {
    match *inner {
        ir::TypeInner::Scalar(ir::Scalar::F32) => Some(ParameterKind::Numbers(1)),
        ir::TypeInner::Scalar(ir::Scalar::I32) => Some(ParameterKind::Whole),
        ir::TypeInner::Scalar(ir::Scalar::U32) => Some(ParameterKind::Count),
        ir::TypeInner::Vector {
            size,
            scalar: ir::Scalar::F32,
        } => Some(ParameterKind::Numbers(size as usize)),
        _ => None,
    }
}

/// The numbers in a constant expression, one after the other.
fn flat(module: &ir::Module, at: ir::Handle<ir::Expression>, out: &mut Vec<f32>) -> Option<()> {
    match &module.global_expressions[at] {
        ir::Expression::Literal(l) => out.push(match *l {
            ir::Literal::F32(v) => v,
            ir::Literal::I32(v) => v as f32,
            ir::Literal::U32(v) => v as f32,
            ir::Literal::Bool(v) => f32::from(v),
            ir::Literal::AbstractFloat(v) => v as f32,
            ir::Literal::AbstractInt(v) => v as f32,
            _ => return None,
        }),
        ir::Expression::Constant(c) => flat(module, module.constants[*c].init, out)?,
        ir::Expression::Compose { components, .. } => {
            for c in components {
                flat(module, *c, out)?;
            }
        }
        ir::Expression::Splat { size, value } => {
            for _ in 0..*size as usize {
                flat(module, *value, out)?;
            }
        }
        ir::Expression::ZeroValue(ty) => zeros(module, *ty, out)?,
        _ => return None,
    }
    Some(())
}

fn zeros(module: &ir::Module, ty: ir::Handle<ir::Type>, out: &mut Vec<f32>) -> Option<()> {
    match &module.types[ty].inner {
        ir::TypeInner::Struct { members, .. } => {
            for m in members {
                zeros(module, m.ty, out)?;
            }
        }
        inner => out.extend(std::iter::repeat_n(0.0, kind_of(inner)?.len())),
    }
    Some(())
}

/// The source with spaces in place of its comments.
fn without_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
        } else if rest.starts_with("/*") {
            // They can be inside each other.
            let mut depth = 0;
            loop {
                if rest.starts_with("/*") {
                    depth += 1;
                    rest = &rest[2..];
                } else if rest.starts_with("*/") {
                    depth -= 1;
                    rest = &rest[2..];
                    if depth == 0 {
                        break;
                    }
                } else if let Some(c) = rest.chars().next() {
                    rest = &rest[c.len_utf8()..];
                } else {
                    break;
                }
            }
            out.push(' ');
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

fn words(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

/// Whether there is a function or another thing of that name.
fn declares(code: &str, what: &str, name: &str) -> bool {
    let mut last = "";
    words(code).any(|w| std::mem::replace(&mut last, w) == what && w == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAVA: &str = "// Comments: fn shape() /* fn shape( */
struct Parameters {
    speed: f32,
    hot: vec3<f32>,
    steps: u32,
    way: vec2<f32>,
}
const defaults = Parameters(0.5, vec3<f32>(1.0, 0.3, 0.0), 4, vec2<f32>(1.0));
var<uniform> parameters: Parameters;
var cracks: texture_2d<f32>;
var ash: texture_2d<f32>;
override glows = true;

fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    let at = in.uv + parameters.way * in.time * parameters.speed;
    (*out).color *= textureSample(ash, repeating, at).rgb;
    if glows {
        (*out).glow = chosen_color(parameters.hot) * textureSample(cracks, repeating, at).r;
    }
}
";

    fn mistake(source: &str) -> String {
        MaterialShader::new(source).unwrap_err().to_string()
    }

    #[test]
    fn settings_are_found_with_their_defaults() {
        let shader = MaterialShader::new(LAVA).unwrap();
        let all: Vec<_> = (shader.parameters().iter())
            .map(|p| (p.name.as_str(), p.kind, p.default.clone()))
            .collect();
        assert_eq!(
            all,
            [
                ("speed", ParameterKind::Numbers(1), vec![0.5]),
                ("hot", ParameterKind::Numbers(3), vec![1.0, 0.3, 0.0]),
                ("steps", ParameterKind::Count, vec![4.0]),
                ("way", ParameterKind::Numbers(2), vec![1.0, 1.0]),
                ("glows", ParameterKind::Switch, vec![1.0]),
            ]
        );
        assert_eq!(shader.parameter("hot").unwrap().offset, 16);
        assert_eq!(shader.textures(), ["cracks", "ash"]);
        assert!(!shader.shapes() && shader.uses_time());
    }

    #[test]
    fn both_programs_bind_the_same() {
        let shader = MaterialShader::new(LAVA).unwrap();
        let of = |m: &ir::Module| {
            let own = m.global_variables.iter().filter_map(|(_, v)| {
                let b = v.binding.filter(|b| b.group == 1)?;
                Some((b.binding, v.name.clone()))
            });
            own.collect::<std::collections::BTreeMap<_, _>>()
        };
        assert_eq!(of(&shader.0.picture), of(&shader.0.shadow));
        assert_eq!(of(&shader.0.picture).len(), 4);
    }

    #[test]
    fn a_shader_that_only_moves_vertices_is_enough() {
        let shader = MaterialShader::new(
            "const reach = 0.25; const see_through = true;
             fn shape(in: ShapeInput, out: ptr<function, Shape>) { (*out).position.y += 0.25; }",
        );
        let shader = shader.unwrap();
        assert!(shader.shapes() && !shader.uses_time());
        assert_eq!(shader.reach(), 0.25);
        assert!(shader.is_see_through());
        assert!(shader.parameters().is_empty());
    }

    #[test]
    fn mistakes_say_where_and_what() {
        assert!(mistake("").contains("needs a function `surface`"));
        let start = "fn surface(in: SurfaceInput, out: ptr<function, Surface>) {\n";
        let e = mistake(&format!("{start}    (*out).colour = vec3<f32>(1.0);\n}}"));
        assert!(e.starts_with("line 2: ") && e.contains("colour"), "{e}");
        let e = mistake(&format!("{start}    (*out).color = 1.0;\n}}"));
        assert!(e.starts_with("line 2: "), "{e}");
        let e = mistake(&format!("{start}}}\nfn broken( {{"));
        assert!(e.starts_with("line 3: "), "{e}");
        // Another signature, and a name of the engine's.
        let e = mistake("fn surface() {}");
        assert!(e.contains("fn surface(in: SurfaceInput"), "{e}");
        let e = mistake(&format!("fn safe_normal() {{}}\n{start}}}"));
        assert!(e.contains("safe_normal"), "{e}");
        let e = mistake(&format!(
            "@group(0) @binding(3) var mine: texture_2d<f32>;\n{start}}}"
        ));
        assert!(e.starts_with("line 1: `mine`"), "{e}");
        let e = mistake(&format!("\nvar mine: sampler;\n{start}}}"));
        assert!(
            e.starts_with("line 2: `mine`") && e.contains("repeating"),
            "{e}"
        );
        let e = mistake(&format!(
            "struct Parameters {{ a: mat4x4<f32> }}\nvar<uniform> parameters: Parameters;\n{start}}}"
        ));
        assert!(e.contains("parameter `a`"), "{e}");
        let e = mistake(&format!(
            "{start} let x = lighting.info.x; (*out).opacity = x;\n}}"
        ));
        assert!(e.contains("in shadows"), "{e}");
    }

    #[test]
    fn settings_are_checked() {
        let gpu = Gpu::without_card().unwrap();
        let shader = MaterialShader::new(LAVA).unwrap().compile(&gpu).unwrap();
        let wrong =
            |numbers: &[(&str, &[f32])]| shader.with(&gpu, numbers, &[]).unwrap_err().to_string();
        assert!(wrong(&[("sped", &[1.0])]).contains("it has speed, hot"));
        assert!(wrong(&[("hot", &[1.0])]).contains("needs 3 numbers"));
        assert!(wrong(&[("speed", &[f32::NAN])]).contains("finite"));
        let usual = shader.with(&gpu, &[], &[]).unwrap();
        let fast = shader.with(&gpu, &[("speed", &[2.0])], &[]).unwrap();
        let dark = shader.with(&gpu, &[("glows", &[0.0])], &[]).unwrap();
        // Only a variant needs another pipeline.
        assert_eq!(usual.variant(), fast.variant());
        assert_ne!(usual.variant(), dark.variant());
        assert_eq!(dark.constants(), [("glows", 0.0)]);
    }
}
