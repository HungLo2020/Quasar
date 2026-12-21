//! Shader programs a game supplies, shared by the renderers that run them.
use super::*;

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
}

impl ProgramSource {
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
        }
    }
}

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

// naga's stage enum, reached through vulkanic-gal's wgpu re-export (the
// only graphics dependency).
#[cfg(feature = "glsl")]
use vulkanic_gal::naga as shader_ir;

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
        module(vertex, shader_ir::ShaderStage::Vertex),
        module(fragment, shader_ir::ShaderStage::Fragment),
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
    Err(error("GLSL programs need the renderer's `glsl` feature"))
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
    Err(error("SPIR-V programs need the renderer's `spirv` feature"))
}
