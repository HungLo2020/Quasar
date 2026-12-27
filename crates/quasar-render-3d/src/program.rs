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
    /// ([`ProgramSource::shared`]), or with fewer checks
    /// ([`ProgramSource::with_checks`]).
    Shared(SharedSource),
}

/// A [`ProgramSource`] behind an `Arc`, with its hash.
#[derive(Clone, Debug)]
pub struct SharedSource {
    source: std::sync::Arc<ProgramSource>,
    checks: ShaderRuntimeChecks,
    key: u64,
}

impl PartialEq for SharedSource {
    fn eq(&self, other: &Self) -> bool {
        flags(self.checks) == flags(other.checks)
            && (std::sync::Arc::ptr_eq(&self.source, &other.source)
                || (self.key == other.key && self.source == other.source))
    }
}

/// Every choice there is, to compare them.
fn flags(checks: ShaderRuntimeChecks) -> [bool; 6] {
    let ShaderRuntimeChecks {
        bounds_checks,
        force_loop_bounding,
        ray_query_initialization_tracking,
        task_shader_dispatch_tracking,
        mesh_shader_primitive_indices_clamp,
        int_div_checks,
    } = checks;
    [
        bounds_checks,
        force_loop_bounding,
        ray_query_initialization_tracking,
        task_shader_dispatch_tracking,
        mesh_shader_primitive_indices_clamp,
        int_div_checks,
    ]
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
                checks: ShaderRuntimeChecks::checked(),
            }),
        }
    }

    /// Chooses the checks that are added to both stages: a clamp on every
    /// array index, a counter in every loop, a guard on every integer
    /// division. Without this all of them are. The result is
    /// [shared](Self::shared). Measure your program with and without: many
    /// gain nothing.
    ///
    /// # Safety
    /// Without them, a program that indexes past the end of an array or
    /// never leaves a loop can do anything, such as crash the driver
    /// (see [`Device::create_shader_module_trusted`] and each field of
    /// [`ShaderRuntimeChecks`]). WGSL for voxels is compiled together with
    /// the voxel shader, which looks up what the geometry names: without
    /// `bounds_checks`, every material in it must be in the renderer's table.
    #[allow(unsafe_code)]
    pub unsafe fn with_checks(self, checks: ShaderRuntimeChecks) -> Self {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let Self::Shared(mut shared) = self.shared() else {
            unreachable!("`shared` shares it")
        };
        shared.checks = checks;
        shared.key = shared.source.key();
        if flags(checks) != flags(ShaderRuntimeChecks::checked()) {
            let mut hasher = DefaultHasher::new();
            (shared.key, flags(checks)).hash(&mut hasher);
            shared.key = hasher.finish();
        }
        Self::Shared(shared)
    }

    /// The checks that are added to it, all without [`Self::with_checks`].
    pub fn checks(&self) -> ShaderRuntimeChecks {
        match self {
            Self::Shared(shared) => shared.checks,
            _ => ShaderRuntimeChecks::checked(),
        }
    }

    /// The source itself, without the sharing and its choice of checks.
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
        let module = |source: ShaderSource<'_>| {
            let label = Some(label);
            // SAFETY: only `with_checks` leaves checks out, whose caller
            // vouches for the program.
            #[allow(unsafe_code)]
            unsafe {
                gpu.device.create_shader_module_trusted(
                    ShaderModuleDescriptor { label, source },
                    self.checks(),
                )
            }
        };
        match self.get() {
            Self::Glsl { vertex, fragment } => glsl(module, vertex, fragment, defines),
            Self::SpirV { vertex, fragment } => spirv(module, vertex, fragment),
            Self::Wgsl(source) => {
                let module = module(ShaderSource::Wgsl(source.as_str().into()));
                Ok((module.clone(), module))
            }
            Self::Shared(_) => unreachable!("a shared source holds none"),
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
    module: impl Fn(ShaderSource<'_>) -> ShaderModule,
    vertex: &str,
    fragment: &str,
    defines: &[(&str, &str)],
) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    let module = |source: &str, stage| {
        module(ShaderSource::Glsl {
            shader: source.into(),
            stage,
            defines,
        })
    };
    Ok((
        module(vertex, ir::ShaderStage::Vertex),
        module(fragment, ir::ShaderStage::Fragment),
    ))
}

#[cfg(not(feature = "glsl"))]
fn glsl(
    _: impl Fn(ShaderSource<'_>) -> ShaderModule,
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
    module: impl Fn(ShaderSource<'_>) -> ShaderModule,
    vertex: &[u32],
    fragment: &[u32],
) -> GraphicsResult<(ShaderModule, ShaderModule)> {
    let module = |words: &[u32]| module(ShaderSource::SpirV(words.into()));
    Ok((module(vertex), module(fragment)))
}

#[cfg(not(feature = "spirv"))]
fn spirv(
    _: impl Fn(ShaderSource<'_>) -> ShaderModule,
    _: &[u32],
    _: &[u32],
) -> GraphicsResult<(ShaderModule, ShaderModule)> {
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

    #[test]
    #[allow(unsafe_code)]
    fn the_choice_of_checks_is_part_of_a_source() {
        let source = || ProgramSource::Wgsl("a".into());
        // SAFETY: nothing here is compiled.
        let with = |source: ProgramSource, checks| unsafe { source.with_checks(checks) };
        let all = ShaderRuntimeChecks::checked();
        let mut loops = all;
        loops.force_loop_bounding = false;

        assert!(source().checks().bounds_checks);
        assert_eq!(with(source(), all), source().shared());
        assert_eq!(with(source(), all).key(), source().key());
        let free = with(source(), loops);
        assert!(!free.checks().force_loop_bounding && free.checks().bounds_checks);
        assert_ne!(free, source().shared());
        assert_ne!(free.key(), source().key());
        assert_eq!(free, with(source().shared(), loops).shared());
        assert_eq!(free.key(), with(source().shared(), loops).key());
        assert_eq!(with(free, all), source().shared());
    }
}
