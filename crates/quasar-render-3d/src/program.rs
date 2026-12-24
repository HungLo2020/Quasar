//! Shader programs a game supplies, shared by the renderers that run them.
use super::*;
use quasar_frame::ProgramInterface;
use vulkanic_gal::naga as ir;

/// Where a game program's shaders come from. The renderer that runs it says
/// what the stages can read and which entry points it calls
/// ([`RecordProgram`], and `quasar-render-voxel`'s `VoxelProgram`).
#[derive(Clone, Debug, PartialEq)]
pub enum ProgramSource {
    /// WGSL with both stages. For voxel programs it is appended to the voxel
    /// shader instead of standing alone (see `VoxelProgram`).
    Wgsl(String),
    /// Complete GLSL vertex and fragment stages (entry point `main`),
    /// compiled through naga (feature `glsl`).
    Glsl { vertex: String, fragment: String },
    /// Complete SPIR-V stages (feature `spirv`).
    SpirV {
        vertex: Vec<u32>,
        fragment: Vec<u32>,
    },
    /// Any of the others, hashed once and cheap to clone
    /// ([`ProgramSource::shared`]).
    Shared(SharedSource),
}

/// A [`ProgramSource`] behind an `Arc`, with its hash.
#[derive(Clone, Debug)]
pub struct SharedSource {
    source: std::sync::Arc<ProgramSource>,
    key: u64,
}

impl PartialEq for SharedSource {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.source, &other.source)
            || (self.key == other.key && self.source == other.source)
    }
}

impl ProgramSource {
    /// Shares this source. Renderers find a program's compiled modules by a
    /// hash of its source; a shared source is hashed here, once, instead of
    /// in every pass. Use it for programs that draw every frame.
    pub fn shared(self) -> Self {
        match self {
            Self::Shared(_) => self,
            source => Self::Shared(SharedSource {
                key: source.key(),
                source: std::sync::Arc::new(source),
            }),
        }
    }

    /// The source itself, without the sharing.
    pub fn get(&self) -> &Self {
        match self {
            Self::Shared(shared) => &shared.source,
            source => source,
        }
    }

    /// A hash of the source, the same whether it is shared or not.
    pub fn key(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        match self {
            Self::Shared(shared) => return shared.key,
            Self::Wgsl(s) => (0u8, s).hash(&mut hasher),
            Self::Glsl { vertex, fragment } => (1u8, vertex, fragment).hash(&mut hasher),
            Self::SpirV { vertex, fragment } => (2u8, vertex, fragment).hash(&mut hasher),
        }
        hasher.finish()
    }

    /// Compiles the vertex and fragment modules (one module twice for
    /// WGSL). `defines` are GLSL preprocessor defines. Compile errors are
    /// device validation errors: wrap the call in
    /// [`quasar_frame::validation_scope`]. GLSL and SPIR-V fail unless this
    /// crate's `glsl` or `spirv` feature is on.
    pub fn compile(
        &self,
        gpu: &Gpu,
        label: &str,
        defines: &[(&str, &str)],
    ) -> GraphicsResult<(ShaderModule, ShaderModule)> {
        match self {
            Self::Wgsl(source) => {
                let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
                    label: Some(label),
                    source: ShaderSource::Wgsl(source.as_str().into()),
                });
                Ok((module.clone(), module))
            }
            Self::Glsl { vertex, fragment } => glsl(gpu, label, vertex, fragment, defines),
            Self::SpirV { vertex, fragment } => spirv(gpu, label, vertex, fragment),
            Self::Shared(shared) => shared.source.compile(gpu, label, defines),
        }
    }

    /// What the stages use in groups 1 and up: the game's own groups. `uses`
    /// says which entry points count. This parses the source again, so
    /// renderers do it only for programs that are drawn with
    /// [`ProgramBindings`], and once.
    pub fn interface(
        &self,
        defines: &[(&str, &str)],
        uses: impl Fn(&str) -> bool,
    ) -> GraphicsResult<ProgramInterface> {
        let modules = match self {
            Self::Shared(shared) => return shared.source.interface(defines, uses),
            Self::Wgsl(source) => vec![
                ir::front::wgsl::parse_str(source).map_err(|e| error(e.emit_to_string(source)))?,
            ],
            Self::Glsl { vertex, fragment } => parse_glsl(vertex, fragment, defines)?,
            Self::SpirV { vertex, fragment } => parse_spirv(vertex, fragment)?,
        };
        let mut used = Vec::new();
        for module in &modules {
            let flags = ir::valid::ValidationFlags::all();
            let info = ir::valid::Validator::new(flags, ir::valid::Capabilities::all())
                .validate(module)
                .map_err(|e| error(quasar_frame::error_chain(e.as_inner())))?;
            let entries = module.entry_points.iter().enumerate();
            let entries = entries.filter(|(_, e)| uses(&e.name)).map(|(i, _)| i);
            used.extend(quasar_frame::used_resources(module, &info, entries)?);
        }
        used.retain(|used| used.group > 0);
        Ok(ProgramInterface::new(used))
    }
}

#[cfg(not(feature = "glsl"))]
const NO_GLSL: &str = "GLSL programs need the renderer's `glsl` feature";
#[cfg(not(feature = "spirv"))]
const NO_SPIRV: &str = "SPIR-V programs need the renderer's `spirv` feature";

/// A colour attachment of a pass that draws with game programs.
#[derive(Clone, Debug)]
pub struct PassTarget {
    pub view: TextureView,
    pub format: TextureFormat,
    /// Clear to this colour first (`None`: keep).
    pub clear: Option<[f32; 4]>,
}

impl PassTarget {
    /// The attachment for a render pass descriptor.
    pub fn attachment(&self) -> RenderPassColorAttachment<'_> {
        RenderPassColorAttachment {
            view: &self.view,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: self.clear.map_or(LoadOp::Load, |c| {
                    let [r, g, b, a] = c.map(f64::from);
                    LoadOp::Clear(Color { r, g, b, a })
                }),
                store: StoreOp::Store,
            },
        }
    }
}

#[cfg(feature = "glsl")]
fn glsl(
    gpu: &Gpu,
    label: &str,
    vertex: &str,
    fragment: &str,
    defines: &[(&str, &str)],
) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    let module = |source: &str, stage| {
        gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some(label),
            source: ShaderSource::Glsl {
                shader: source.into(),
                stage,
                defines,
            },
        })
    };
    Ok((
        module(vertex, ir::ShaderStage::Vertex),
        module(fragment, ir::ShaderStage::Fragment),
    ))
}

#[cfg(not(feature = "glsl"))]
fn glsl(
    _: &Gpu,
    _: &str,
    _: &str,
    _: &str,
    _: &[(&str, &str)],
) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    Err(error(NO_GLSL))
}

#[cfg(feature = "glsl")]
fn parse_glsl(
    vertex: &str,
    fragment: &str,
    defines: &[(&str, &str)],
) -> GraphicsResult<Vec<ir::Module>> {
    use ir::front::glsl::{Frontend, Options};
    let module = |source: &str, stage| {
        let mut options = Options::from(stage);
        let defines = defines.iter().map(|(k, v)| (k.to_string(), v.to_string()));
        options.defines.extend(defines);
        Frontend::default()
            .parse(&options, source)
            .map_err(|e| error(e.emit_to_string(source)))
    };
    Ok(vec![
        module(vertex, ir::ShaderStage::Vertex)?,
        module(fragment, ir::ShaderStage::Fragment)?,
    ])
}

#[cfg(not(feature = "glsl"))]
fn parse_glsl(_: &str, _: &str, _: &[(&str, &str)]) -> GraphicsResult<Vec<ir::Module>> {
    Err(error(NO_GLSL))
}

#[cfg(feature = "spirv")]
fn parse_spirv(vertex: &[u32], fragment: &[u32]) -> GraphicsResult<Vec<ir::Module>> {
    let parse = quasar_frame::parse_spirv;
    Ok(vec![parse(vertex)?, parse(fragment)?])
}

#[cfg(not(feature = "spirv"))]
fn parse_spirv(_: &[u32], _: &[u32]) -> GraphicsResult<Vec<ir::Module>> {
    Err(error(NO_SPIRV))
}

#[cfg(feature = "spirv")]
fn spirv(
    gpu: &Gpu,
    label: &str,
    vertex: &[u32],
    fragment: &[u32],
) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    let module = |words: &[u32]| {
        gpu.device.create_shader_module(ShaderModuleDescriptor {
            label: Some(label),
            source: ShaderSource::SpirV(words.into()),
        })
    };
    Ok((module(vertex), module(fragment)))
}

#[cfg(not(feature = "spirv"))]
fn spirv(_: &Gpu, _: &str, _: &[u32], _: &[u32]) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    Err(error(NO_SPIRV))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_sources_keep_their_key_and_content() {
        let wgsl = |text: &str| ProgramSource::Wgsl(text.into());
        let shared = wgsl("a").shared();
        assert_eq!(shared.key(), wgsl("a").key());
        assert_ne!(shared.key(), wgsl("b").key());
        assert_eq!(shared.get(), &wgsl("a"));
        assert_eq!(shared, shared.clone().shared());
        assert_eq!(shared, wgsl("a").shared());
        assert_ne!(shared, wgsl("b").shared());
        let glsl = ProgramSource::Glsl {
            vertex: "a".into(),
            fragment: "b".into(),
        };
        let spirv = ProgramSource::SpirV {
            vertex: vec![1],
            fragment: vec![2],
        };
        assert_ne!(glsl.key(), spirv.key());
    }
}
