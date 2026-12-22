//! Full-screen passes with the game's own programs.
//!
//! [`crate::pipeline`] runs shader packs written for Quasar: WGSL against its
//! prelude. [`GamePasses`] is for shaders that already exist: post passes
//! written in GLSL or HLSL and compiled to SPIR-V, packs in another game's
//! format, an older renderer's passes. The game brings the programs with
//! their own binding numbers and uniform layouts, and says for each pass what
//! is at each number:
//!
//! ```no_run
//! # use quasar_render_graph::passes::*;
//! # use quasar_frame::{Gpu, GraphicsResult, RenderTarget};
//! # use vulkanic_gal::TextureFormat;
//! # fn f(gpu: &Gpu, blur: Vec<u32>, finish: Vec<u32>, scene: &RenderTarget, frame: &RenderTarget, block: &[u8]) -> GraphicsResult<()> {
//! let mut passes = GamePasses::new(gpu, GamePassesDesc {
//!     name: "post".into(),
//!     externals: vec![
//!         PassExternal::new("scene", scene.format),
//!         PassExternal::new("depth", TextureFormat::Depth32Float),
//!         PassExternal::new("frame", frame.format),
//!     ],
//!     targets: vec![PassTarget::new("bloom", TextureFormat::Rgba16Float).scale(0.5)],
//!     buffers: vec![PassBuffer::new("blur_block", 64)],
//!     passes: vec![
//!         GamePass::new("blur", PassShader::spirv(blur))
//!             .texture(0, 0, "scene", PassSampler::LINEAR)
//!             .buffer(0, 1, "blur_block")
//!             .output("bloom"),
//!         GamePass::new("final", PassShader::spirv(finish))
//!             .texture(0, 0, "scene", PassSampler::NEAREST)
//!             .texture(0, 1, "bloom", PassSampler::LINEAR)
//!             .texture(0, 2, "depth", PassSampler::NEAREST)
//!             .output("frame"),
//!     ],
//!     ..Default::default()
//! })?;
//! // Each frame:
//! passes.set_buffer(gpu, "blur_block", block)?;
//! let commands = passes.run(gpu, frame.size(), &[
//!     ("scene", &scene.color),
//!     ("depth", scene.depth.as_ref().expect("depth")),
//!     ("frame", &frame.color),
//! ])?;
//! # let _ = commands; Ok(()) }
//! ```
//!
//! * **Bindings.** A pass may list more than its shader uses: only what the
//!   shader uses is bound, so one list can serve many programs. A shader that
//!   uses a number that the pass doesn't list is an error. GLSL's combined
//!   samplers (`sampler2D`) work: the texture and its sampler are split when
//!   the SPIR-V is read.
//! * **Uniforms** are named buffers of raw bytes in the shader's layout
//!   (std140 for GLSL blocks). A pass can have any number, and passes can
//!   share one. A buffer that the game writes itself is a
//!   [buffer external](GamePassesDesc::buffer_externals): each run gets the
//!   part of it to read ([`GamePasses::run_with`]).
//! * **Externals** are textures that the game owns and gives to each run: the
//!   frame, its depth, G-buffers, a noise texture. Passes read them and write
//!   them, so the passes can run anywhere in the frame, as part of a
//!   [`crate::RenderFeature`] or a [`crate::pipeline::PostProcess`].
//! * **Steps.** What can change from frame to frame is in each pass's
//!   [`PassStep`] ([`GamePasses::step_mut`]): whether it runs, which outputs
//!   it clears and to what, which targets have their mips rebuilt before it,
//!   and which flip after it.
//!
//! A ping-pong target has two copies. Passes write the [`Side::Back`] and
//! read the [`Side::Front`] unless they ask for the other. Nothing flips by
//! itself: a target's sides swap after the passes that name it in
//! [`PassStep::flips`], and stay as they are into the next frame.
use crate::mips::MipBuilder;
use program::{Resource, Stage, TextureKind};
use quasar_frame::{Gpu, GraphicsError, GraphicsResult, error, validation_scope};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use vulkanic_gal::naga as ir;
use vulkanic_gal::*;

mod program;

/// `source + destination`.
pub const BLEND_ADD: BlendState = add(BlendFactor::One);
/// `source * source alpha + destination`.
pub const BLEND_ADD_ALPHA: BlendState = add(BlendFactor::SrcAlpha);

const fn add(src_factor: BlendFactor) -> BlendState {
    BlendState {
        color: BlendComponent {
            src_factor,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        },
        alpha: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        },
    }
}

/// The program of one shader stage.
#[derive(Clone, Debug)]
pub enum ShaderCode {
    /// SPIR-V words (feature `spirv`).
    SpirV(Vec<u32>),
    Wgsl(String),
    /// A module that the game parsed or built itself.
    Module(Box<ir::Module>),
}

/// A shader stage and the function it starts at.
#[derive(Clone, Debug)]
pub struct PassShader {
    pub code: ShaderCode,
    pub entry: String,
    trusted: bool,
}

impl PassShader {
    /// SPIR-V words that start at `main`, as GLSL compilers write them.
    pub fn spirv(words: Vec<u32>) -> Self {
        Self {
            code: ShaderCode::SpirV(words),
            entry: "main".into(),
            trusted: false,
        }
    }
    pub fn wgsl(source: impl Into<String>, entry: impl Into<String>) -> Self {
        Self {
            code: ShaderCode::Wgsl(source.into()),
            entry: entry.into(),
            trusted: false,
        }
    }
    pub fn module(module: ir::Module, entry: impl Into<String>) -> Self {
        Self {
            code: ShaderCode::Module(Box::new(module)),
            entry: entry.into(),
            trusted: false,
        }
    }

    /// Leaves out the checks that are otherwise put into the shader: that it
    /// stays inside its buffers, textures and arrays, and that its loops end.
    /// They cost GPU time. The shader is still validated.
    ///
    /// # Safety
    ///
    /// Whatever the shader is given, it must stay inside its buffers,
    /// textures and arrays, and its loops must end. One that doesn't can read
    /// or write other memory, or hang the GPU. Don't use this for shaders
    /// from people you don't know.
    pub unsafe fn trusted(mut self) -> Self {
        self.trusted = true;
        self
    }
}

/// How a texture is sampled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PassSampler {
    pub filter: FilterMode,
    /// Filtering between mip levels; `None` samples the first level only.
    pub mips: Option<MipmapFilterMode>,
    pub wrap: AddressMode,
    /// For shadow samplers (`sampler2DShadow`, `sampler_comparison`).
    pub compare: Option<CompareFunction>,
}

impl PassSampler {
    pub const NEAREST: Self = Self {
        filter: FilterMode::Nearest,
        mips: None,
        wrap: AddressMode::ClampToEdge,
        compare: None,
    };
    pub const LINEAR: Self = Self {
        filter: FilterMode::Linear,
        ..Self::NEAREST
    };
    /// Linear, between mip levels too.
    pub const MIPMAPPED: Self = Self {
        mips: Some(MipmapFilterMode::Linear),
        ..Self::LINEAR
    };
    pub const fn wrap(mut self, wrap: AddressMode) -> Self {
        self.wrap = wrap;
        self
    }
    pub const fn compare(mut self, compare: CompareFunction) -> Self {
        self.compare = Some(compare);
        self
    }

    /// What the device can do with a texture that may not be filterable.
    fn on(self, filterable: bool) -> Self {
        if filterable || self.compare.is_some() {
            return self;
        }
        Self {
            filter: FilterMode::Nearest,
            mips: self.mips.map(|_| MipmapFilterMode::Nearest),
            ..self
        }
    }

    fn binding_type(self) -> SamplerBindingType {
        if self.compare.is_some() {
            SamplerBindingType::Comparison
        } else if self.filter == FilterMode::Linear || self.mips == Some(MipmapFilterMode::Linear) {
            SamplerBindingType::Filtering
        } else {
            SamplerBindingType::NonFiltering
        }
    }

    fn create(self, gpu: &Gpu) -> Sampler {
        gpu.device.create_sampler(&SamplerDescriptor {
            label: Some("game passes"),
            address_mode_u: self.wrap,
            address_mode_v: self.wrap,
            address_mode_w: self.wrap,
            mag_filter: self.filter,
            min_filter: self.filter,
            mipmap_filter: self.mips.unwrap_or(MipmapFilterMode::Nearest),
            lod_max_clamp: if self.mips.is_some() { 32.0 } else { 0.0 },
            compare: self.compare,
            ..Default::default()
        })
    }
}

/// A copy of a ping-pong target. Other targets have only a front.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Side {
    /// What passes read: the copy last flipped to.
    #[default]
    Front,
    /// What passes write.
    Back,
}

/// What is at one binding number of a pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingSource {
    /// A target or an external. The sampler is for shaders that combine the
    /// two (GLSL's `sampler2D`); others have it at a number of its own.
    ///
    /// Depth and 32-bit float textures can't be filtered on most devices, so
    /// a combined sampler over one is always nearest.
    Texture {
        name: String,
        side: Side,
        sampler: PassSampler,
    },
    /// A sampler on its own.
    Sampler(PassSampler),
    /// A buffer of [`GamePassesDesc::buffers`] or
    /// [`GamePassesDesc::buffer_externals`], as a uniform or a storage block.
    Buffer(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassBinding {
    pub group: u32,
    pub binding: u32,
    pub source: BindingSource,
}

/// Where a pass draws.
#[derive(Clone, Debug, PartialEq)]
pub struct PassOutput {
    /// A target (its back side, when it is ping-pong) or an external.
    pub name: String,
    /// `None` replaces what is there.
    pub blend: Option<BlendState>,
}

/// Which way clip-space Y points for a vertex program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClipY {
    /// `y = 1` is the first row of a texture: WGSL, HLSL, Metal.
    #[default]
    Up,
    /// `y = -1` is the first row of a texture: GLSL for Vulkan, and OpenGL
    /// programs whose textures start at the bottom row.
    Down,
}

/// An output that a pass clears before it draws.
#[derive(Clone, Debug, PartialEq)]
pub struct PassClear {
    pub name: String,
    pub color: Color,
    /// Only when no earlier pass has written the target in this run.
    pub first_write: bool,
}

/// What a pass does this frame. Stays as set until the game changes it.
#[derive(Clone, Debug, PartialEq)]
pub struct PassStep {
    pub enabled: bool,
    /// Outputs to clear first. The others keep what they hold.
    pub clears: Vec<PassClear>,
    /// Targets whose mips are rebuilt, from the front side, before the pass.
    pub mips: Vec<String>,
    /// Ping-pong targets that swap sides after the pass.
    pub flips: Vec<String>,
}

impl Default for PassStep {
    fn default() -> Self {
        Self {
            enabled: true,
            clears: Vec::new(),
            mips: Vec::new(),
            flips: Vec::new(),
        }
    }
}

/// One pass: a program, what it reads and what it draws into.
#[derive(Clone, Debug)]
pub struct GamePass {
    pub name: String,
    /// `None` draws one triangle over everything, with the texture coordinate
    /// (`0, 0` at the first row) at location 0.
    pub vertex: Option<PassShader>,
    pub fragment: PassShader,
    pub bindings: Vec<PassBinding>,
    /// In location order.
    pub outputs: Vec<PassOutput>,
    /// Vertices drawn, as a triangle list. The built-in vertex program
    /// needs 3.
    pub vertices: u32,
    /// What [`vertex`](Self::vertex) was written for.
    pub clip_y: ClipY,
    pub step: PassStep,
}

impl GamePass {
    pub fn new(name: impl Into<String>, fragment: PassShader) -> Self {
        Self {
            name: name.into(),
            vertex: None,
            fragment,
            bindings: Vec::new(),
            outputs: Vec::new(),
            vertices: 3,
            clip_y: ClipY::Up,
            step: PassStep::default(),
        }
    }
    /// Draws `vertices` vertices with the game's own vertex program.
    pub fn vertex(mut self, shader: PassShader, vertices: u32, clip_y: ClipY) -> Self {
        self.vertex = Some(shader);
        self.vertices = vertices;
        self.clip_y = clip_y;
        self
    }
    pub fn bind(mut self, group: u32, binding: u32, source: BindingSource) -> Self {
        self.bindings.push(PassBinding {
            group,
            binding,
            source,
        });
        self
    }
    /// Binds the front side of a target, or an external.
    pub fn texture(
        self,
        group: u32,
        binding: u32,
        name: impl Into<String>,
        sampler: PassSampler,
    ) -> Self {
        self.bind(
            group,
            binding,
            BindingSource::Texture {
                name: name.into(),
                side: Side::Front,
                sampler,
            },
        )
    }
    pub fn sampler(self, group: u32, binding: u32, sampler: PassSampler) -> Self {
        self.bind(group, binding, BindingSource::Sampler(sampler))
    }
    pub fn buffer(self, group: u32, binding: u32, name: impl Into<String>) -> Self {
        self.bind(group, binding, BindingSource::Buffer(name.into()))
    }
    /// Adds an output that replaces what is there.
    pub fn output(mut self, name: impl Into<String>) -> Self {
        self.outputs.push(PassOutput {
            name: name.into(),
            blend: None,
        });
        self
    }
    /// Adds an output that blends with what is there: [`BLEND_ADD`],
    /// [`BLEND_ADD_ALPHA`], `BlendState::ALPHA_BLENDING` or any other.
    pub fn blended(mut self, name: impl Into<String>, blend: BlendState) -> Self {
        self.outputs.push(PassOutput {
            name: name.into(),
            blend: Some(blend),
        });
        self
    }
    /// Clears an output each time the pass runs.
    pub fn clear(mut self, name: impl Into<String>, color: Color) -> Self {
        self.step.clears.push(PassClear {
            name: name.into(),
            color,
            first_write: false,
        });
        self
    }
    /// Rebuilds a target's mips before the pass.
    pub fn mips(mut self, name: impl Into<String>) -> Self {
        self.step.mips.push(name.into());
        self
    }
    /// Swaps a ping-pong target's sides after the pass.
    pub fn flip(mut self, name: impl Into<String>) -> Self {
        self.step.flips.push(name.into());
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TargetSize {
    /// Of the size given to [`GamePasses::run`].
    Scale(f32),
    Fixed(u32, u32),
}

/// A texture that the passes own.
#[derive(Clone, Debug, PartialEq)]
pub struct PassTarget {
    pub name: String,
    pub format: TextureFormat,
    pub size: TargetSize,
    /// Two copies, see [`Side`].
    pub ping_pong: bool,
    /// Has mip levels, filled when a pass asks ([`PassStep::mips`]).
    pub mipmaps: bool,
}

impl PassTarget {
    /// A target the size of the frame.
    pub fn new(name: impl Into<String>, format: TextureFormat) -> Self {
        Self {
            name: name.into(),
            format,
            size: TargetSize::Scale(1.0),
            ping_pong: false,
            mipmaps: false,
        }
    }
    pub fn scale(mut self, scale: f32) -> Self {
        self.size = TargetSize::Scale(scale);
        self
    }
    pub fn fixed(mut self, width: u32, height: u32) -> Self {
        self.size = TargetSize::Fixed(width, height);
        self
    }
    pub fn ping_pong(mut self) -> Self {
        self.ping_pong = true;
        self
    }
    pub fn mipmaps(mut self) -> Self {
        self.mipmaps = true;
        self
    }
}

/// A texture that the game gives to each run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassExternal {
    pub name: String,
    /// The format of the views it will give. A depth-stencil texture needs a
    /// view of its depth aspect.
    pub format: TextureFormat,
}

impl PassExternal {
    pub fn new(name: impl Into<String>, format: TextureFormat) -> Self {
        Self {
            name: name.into(),
            format,
        }
    }
}

/// Bytes that shaders read: a uniform or storage block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassBuffer {
    pub name: String,
    /// In bytes. Must be at least the size of the shaders' blocks.
    pub size: u32,
}

impl PassBuffer {
    pub fn new(name: impl Into<String>, size: u32) -> Self {
        Self {
            name: name.into(),
            size,
        }
    }
}

/// Everything [`GamePasses`] is made of. Targets, externals and buffers are
/// found by name.
#[derive(Clone, Debug, Default)]
pub struct GamePassesDesc {
    pub name: String,
    pub targets: Vec<PassTarget>,
    pub externals: Vec<PassExternal>,
    pub buffers: Vec<PassBuffer>,
    /// Names of buffers that the game gives to each run
    /// ([`GamePasses::run_with`]).
    pub buffer_externals: Vec<String>,
    /// In the order they run.
    pub passes: Vec<GamePass>,
}

/// A target or an external, by index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TextureRef {
    Target(usize),
    External(usize),
}

struct Names(HashMap<String, TextureRef>);

impl Names {
    fn get(&self, name: &str) -> GraphicsResult<TextureRef> {
        self.0
            .get(name)
            .copied()
            .ok_or_else(|| error(format!("no target or external is named `{name}`")))
    }
    fn target(&self, name: &str) -> GraphicsResult<usize> {
        match self.get(name)? {
            TextureRef::Target(i) => Ok(i),
            TextureRef::External(_) => Err(error(format!("`{name}` is not a target"))),
        }
    }
}

struct Copy {
    texture: Texture,
    /// All levels.
    view: TextureView,
    /// One view for each level.
    levels: Vec<TextureView>,
}

struct Target {
    desc: PassTarget,
    size: (u32, u32),
    copies: Vec<Copy>,
    front: usize,
}

impl Target {
    fn index(&self, side: Side) -> usize {
        match side {
            Side::Back if self.desc.ping_pong => 1 - self.front,
            _ => self.front,
        }
    }

    fn resize(&mut self, gpu: &Gpu, (width, height): (u32, u32)) -> GraphicsResult<()> {
        let size = match self.desc.size {
            TargetSize::Fixed(w, h) => (w, h),
            TargetSize::Scale(s) => (
                ((width as f32 * s).round() as u32).max(1),
                ((height as f32 * s).round() as u32).max(1),
            ),
        };
        if self.size == size {
            return Ok(());
        }
        let limit = gpu.device.limits().max_texture_dimension_2d;
        if size.0 > limit || size.1 > limit {
            return Err(error(format!(
                "target {}: larger than the device allows",
                self.desc.name
            )));
        }
        let mip_level_count = if self.desc.mipmaps {
            32 - size.0.max(size.1).leading_zeros()
        } else {
            1
        };
        let count = if self.desc.ping_pong { 2 } else { 1 };
        let copies = validation_scope(gpu, || {
            (0..count)
                .map(|_| {
                    let texture = gpu.device.create_texture(&TextureDescriptor {
                        label: Some(&self.desc.name),
                        size: Extent3d {
                            width: size.0,
                            height: size.1,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count,
                        sample_count: 1,
                        dimension: TextureDimension::D2,
                        format: self.desc.format,
                        usage: TextureUsages::RENDER_ATTACHMENT
                            | TextureUsages::TEXTURE_BINDING
                            | TextureUsages::COPY_SRC
                            | TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    Copy {
                        view: texture.create_view(&Default::default()),
                        levels: (0..mip_level_count)
                            .map(|level| {
                                texture.create_view(&TextureViewDescriptor {
                                    base_mip_level: level,
                                    mip_level_count: Some(1),
                                    ..Default::default()
                                })
                            })
                            .collect(),
                        texture,
                    }
                })
                .collect()
        })
        .map_err(|e| error(format!("target {}: {e}", self.desc.name)))?;
        self.copies = copies;
        self.size = size;
        self.front = 0;
        Ok(())
    }
}

/// A buffer, by where it comes from.
enum PassBlock {
    Own(Buffer, u32),
    /// By index.
    External(usize),
}

/// A buffer that the game gives, as one pass uses it.
struct Block {
    /// The index of the external.
    external: usize,
    /// What the shader calls it, for errors.
    at: String,
    /// The least number of bytes.
    needs: u32,
    uniform: bool,
}

/// What a bind group entry holds.
enum Bound {
    /// The `n`th of [`Pass::reads`].
    Texture(usize),
    Sampler(Sampler),
    Buffer(Buffer),
    /// The `n`th of [`Pass::blocks`].
    Block(usize),
}

/// The bindings of one `@group`.
struct Group {
    index: u32,
    layout: BindGroupLayout,
    /// By binding number.
    bound: Vec<(u32, Bound)>,
}

struct Pass {
    name: String,
    pipeline: RenderPipeline,
    /// The groups that the shaders use, in order.
    groups: Vec<Group>,
    reads: Vec<(TextureRef, Side)>,
    blocks: Vec<Block>,
    outputs: Vec<TextureRef>,
    vertices: u32,
    step: PassStep,
    /// Bind groups of the last runs, by what is in them: the two sides of a
    /// ping-pong target take turns.
    cached: Vec<(Given, Vec<BindGroup>)>,
}

/// What can change in a pass's bind groups from run to run.
#[derive(PartialEq)]
struct Given {
    views: Vec<TextureView>,
    /// Each buffer with its offset and size.
    blocks: Vec<(Buffer, u64, u64)>,
}

/// What the game gave to one run.
struct Externals<'a> {
    textures: Vec<Option<&'a TextureView>>,
    buffers: Vec<Option<BufferSlice<'a>>>,
}

const CACHED_BIND_GROUPS: usize = 4;

/// Full-screen passes with the game's own programs. See the
/// [module docs](self).
pub struct GamePasses {
    label: String,
    names: Names,
    targets: Vec<Target>,
    externals: Vec<PassExternal>,
    buffers: BTreeMap<String, PassBlock>,
    buffer_externals: Vec<String>,
    passes: Vec<Pass>,
    mips: MipBuilder,
}

/// Whether textures of a format can be sampled with a linear filter.
fn filterable(gpu: &Gpu, format: TextureFormat) -> bool {
    !format.has_depth_aspect()
        && matches!(
            format.sample_type(None, Some(gpu.device.features())),
            Some(TextureSampleType::Float { filterable: true })
        )
}

impl GamePasses {
    /// Checks the description and compiles every pass.
    pub fn new(gpu: &Gpu, desc: GamePassesDesc) -> GraphicsResult<Self> {
        Self::with_cache(gpu, desc, None)
    }

    /// Like [`new`](Self::new), with compiled pipelines kept in `cache`
    /// (`Gpu::load_pipeline_cache`).
    pub fn with_cache(
        gpu: &Gpu,
        desc: GamePassesDesc,
        cache: Option<&PipelineCache>,
    ) -> GraphicsResult<Self> {
        let mut names = Names(HashMap::new());
        let textures = desc
            .targets
            .iter()
            .enumerate()
            .map(|(i, t)| (&t.name, TextureRef::Target(i)))
            .chain(
                desc.externals
                    .iter()
                    .enumerate()
                    .map(|(i, e)| (&e.name, TextureRef::External(i))),
            );
        for (name, texture) in textures {
            if names.0.insert(name.clone(), texture).is_some() {
                return Err(error(format!("two textures are named `{name}`")));
            }
        }
        for t in &desc.targets {
            let fits = match t.size {
                TargetSize::Scale(s) => s.is_finite() && s > 0.0,
                TargetSize::Fixed(w, h) => w > 0 && h > 0,
            };
            if !fits {
                return Err(error(format!("target {}: bad size", t.name)));
            }
            if t.format.has_depth_aspect() || t.format.has_stencil_aspect() {
                return Err(error(format!("target {}: needs a color format", t.name)));
            }
            if t.mipmaps
                && !matches!(
                    t.format.sample_type(None, None),
                    Some(TextureSampleType::Float { .. })
                )
            {
                return Err(error(format!("target {}: no mips for integers", t.name)));
            }
        }
        let mut buffers = BTreeMap::new();
        for b in &desc.buffers {
            let size = b.size.max(1).next_multiple_of(16);
            let buffer = validation_scope(gpu, || {
                gpu.device.create_buffer(&BufferDescriptor {
                    label: Some(&b.name),
                    size: u64::from(size),
                    usage: BufferUsages::UNIFORM | BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .map_err(|e| error(format!("buffer {}: {e}", b.name)))?;
            let own = PassBlock::Own(buffer, size);
            if buffers.insert(b.name.clone(), own).is_some() {
                return Err(error(format!("two buffers are named `{}`", b.name)));
            }
        }
        for (i, name) in desc.buffer_externals.iter().enumerate() {
            let external = PassBlock::External(i);
            if buffers.insert(name.clone(), external).is_some() {
                return Err(error(format!("two buffers are named `{name}`")));
            }
        }
        let mut made = Self {
            label: desc.name,
            names,
            targets: desc
                .targets
                .into_iter()
                .map(|desc| Target {
                    desc,
                    size: (0, 0),
                    copies: Vec::new(),
                    front: 0,
                })
                .collect(),
            externals: desc.externals,
            buffers,
            buffer_externals: desc.buffer_externals,
            passes: Vec::new(),
            mips: MipBuilder::default(),
        };
        let mut samplers = HashMap::new();
        for pass in desc.passes {
            let name = pass.name.clone();
            if made.passes.iter().any(|p| p.name == name) {
                return Err(error(format!("two passes are named `{name}`")));
            }
            let pass = made
                .compile(gpu, pass, cache, &mut samplers)
                .map_err(|e| error(format!("pass {name}: {e}")))?;
            made.passes.push(pass);
        }
        Ok(made)
    }

    fn format(&self, texture: TextureRef) -> TextureFormat {
        match texture {
            TextureRef::Target(i) => self.targets[i].desc.format,
            TextureRef::External(i) => self.externals[i].format,
        }
    }

    fn compile(
        &self,
        gpu: &Gpu,
        desc: GamePass,
        cache: Option<&PipelineCache>,
        samplers: &mut HashMap<PassSampler, Sampler>,
    ) -> GraphicsResult<Pass> {
        // What the game listed, by number.
        let mut listed = BTreeMap::new();
        for b in &desc.bindings {
            if listed.insert((b.group, b.binding), &b.source).is_some() {
                return Err(error(format!(
                    "two bindings at ({}, {})",
                    b.group, b.binding
                )));
            }
        }
        // The samplers of combined textures get numbers after the listed
        // ones. Equal samplers share a number: devices allow few of them.
        let mut placed: Vec<(u32, PassSampler)> = Vec::new();
        let first_free = |group: u32| {
            listed
                .range((group, 0)..=(group, u32::MAX))
                .next_back()
                .map_or(0, |((_, binding), _)| binding + 1)
        };
        let mut place = |group: u32, binding: u32| {
            let sampler = match listed.get(&(group, binding)) {
                Some(BindingSource::Texture { name, sampler, .. }) => sampler.on(self
                    .names
                    .get(name)
                    .is_ok_and(|t| filterable(gpu, self.format(t)))),
                // Reported below, if the shader uses it.
                _ => PassSampler::NEAREST,
            };
            let same = |p: &&(u32, PassSampler)| p.0 == group;
            let at = placed
                .iter()
                .filter(same)
                .position(|(_, s)| *s == sampler)
                .unwrap_or_else(|| {
                    placed.push((group, sampler));
                    placed.iter().filter(same).count() - 1
                });
            (group, first_free(group) + at as u32)
        };
        let vertex = match &desc.vertex {
            Some(shader) => program::stage(
                gpu,
                &desc.name,
                shader,
                ir::ShaderStage::Vertex,
                desc.clip_y,
                &mut place,
            ),
            None => program::stage(
                gpu,
                &desc.name,
                &PassShader::wgsl(FULLSCREEN, "vs"),
                ir::ShaderStage::Vertex,
                ClipY::Up,
                &mut place,
            ),
        }
        .map_err(|e| error(format!("vertex: {e}")))?;
        let fragment = program::stage(
            gpu,
            &desc.name,
            &desc.fragment,
            ir::ShaderStage::Fragment,
            ClipY::Up,
            &mut place,
        )
        .map_err(|e| error(format!("fragment: {e}")))?;
        let placed_at = |group: u32, binding: u32| {
            let at = binding.checked_sub(first_free(group))?;
            placed
                .iter()
                .filter(|p| p.0 == group)
                .nth(at as usize)
                .map(|p| p.1)
        };

        let outputs = desc
            .outputs
            .iter()
            .map(|o| self.names.get(&o.name))
            .collect::<GraphicsResult<Vec<_>>>()?;
        if outputs.is_empty() {
            return Err(error("a pass needs an output"));
        }
        if (1..outputs.len()).any(|i| outputs[..i].contains(&outputs[i])) {
            return Err(error("a pass writes each output once"));
        }

        let mut reads: Vec<(TextureRef, Side)> = Vec::new();
        let mut blocks: Vec<Block> = Vec::new();
        let mut entries: BTreeMap<(u32, u32), (BindGroupLayoutEntry, Bound)> = BTreeMap::new();
        for (stage, visibility) in [
            (&vertex, ShaderStages::VERTEX),
            (&fragment, ShaderStages::FRAGMENT),
        ] {
            for used in &stage.used {
                let at = (used.group, used.binding);
                let what = |e: GraphicsError| {
                    error(format!("`{}` at ({}, {}): {e}", used.name, at.0, at.1))
                };
                let (ty, bound) = match (listed.get(&at), used.resource) {
                    (None, Resource::Sampler) if placed_at(at.0, at.1).is_some() => {
                        let sampler = placed_at(at.0, at.1).expect("just checked");
                        self.sampler_entry(gpu, sampler, samplers)
                    }
                    (None, _) => return Err(what(error("the pass has nothing at this binding"))),
                    (Some(BindingSource::Sampler(sampler)), Resource::Sampler) => {
                        self.sampler_entry(gpu, *sampler, samplers)
                    }
                    (
                        Some(BindingSource::Texture { name, side, .. }),
                        Resource::Texture {
                            dimension,
                            multisampled,
                            kind,
                        },
                    ) => {
                        let texture = self.names.get(name).map_err(what)?;
                        self.check_read(texture, *side, &outputs).map_err(what)?;
                        let read = (texture, *side);
                        let index = reads.iter().position(|r| *r == read).unwrap_or_else(|| {
                            reads.push(read);
                            reads.len() - 1
                        });
                        let ty = BindingType::Texture {
                            sample_type: match kind {
                                TextureKind::Depth => TextureSampleType::Depth,
                                TextureKind::Sint => TextureSampleType::Sint,
                                TextureKind::Uint => TextureSampleType::Uint,
                                TextureKind::Float => TextureSampleType::Float {
                                    filterable: filterable(gpu, self.format(texture)),
                                },
                            },
                            view_dimension: dimension,
                            multisampled,
                        };
                        (ty, Bound::Texture(index))
                    }
                    (
                        Some(BindingSource::Buffer(name)),
                        resource @ (Resource::Uniform { .. } | Resource::Storage { .. }),
                    ) => {
                        let block = self
                            .buffers
                            .get(name)
                            .ok_or_else(|| what(error(format!("no buffer is named `{name}`"))))?;
                        let (ty, needs) = match resource {
                            Resource::Uniform { size } => (BufferBindingType::Uniform, size),
                            Resource::Storage { read_only, size } => {
                                (BufferBindingType::Storage { read_only }, size)
                            }
                            _ => unreachable!("matched above"),
                        };
                        let bound = match block {
                            PassBlock::Own(_, size) if needs > *size => {
                                return Err(what(error(format!(
                                    "the block has {needs} bytes, buffer `{name}` {size}"
                                ))));
                            }
                            PassBlock::Own(buffer, _) => Bound::Buffer(buffer.clone()),
                            PassBlock::External(external) => {
                                blocks.push(Block {
                                    external: *external,
                                    at: format!("`{}` at ({}, {})", used.name, at.0, at.1),
                                    needs,
                                    uniform: ty == BufferBindingType::Uniform,
                                });
                                Bound::Block(blocks.len() - 1)
                            }
                        };
                        let ty = BindingType::Buffer {
                            ty,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        };
                        (ty, bound)
                    }
                    (Some(source), resource) => {
                        return Err(what(error(format!(
                            "the shader has a {resource:?} here, the pass a {source:?}"
                        ))));
                    }
                };
                match entries.get_mut(&at) {
                    Some((entry, _)) if entry.ty == ty => entry.visibility |= visibility,
                    Some(_) => {
                        return Err(what(error("the two stages have different things here")));
                    }
                    None => {
                        let entry = BindGroupLayoutEntry {
                            binding: at.1,
                            visibility,
                            ty,
                            count: None,
                        };
                        entries.insert(at, (entry, bound));
                    }
                }
            }
        }

        let color_targets: Vec<Option<ColorTargetState>> = desc
            .outputs
            .iter()
            .zip(&outputs)
            .map(|(output, texture)| {
                Some(ColorTargetState {
                    format: self.format(*texture),
                    blend: output.blend,
                    write_mask: ColorWrites::ALL,
                })
            })
            .collect();
        let (groups, pipeline) = validation_scope(gpu, || {
            let mut entries = entries.into_iter().peekable();
            let mut groups: Vec<Group> = Vec::new();
            while let Some(index) = entries.peek().map(|((group, _), _)| *group) {
                let (mut layout, mut bound) = (Vec::new(), Vec::new());
                while let Some(((_, binding), (entry, resource))) =
                    entries.next_if(|((group, _), _)| *group == index)
                {
                    layout.push(entry);
                    bound.push((binding, resource));
                }
                groups.push(Group {
                    index,
                    layout: gpu
                        .device
                        .create_bind_group_layout(&BindGroupLayoutDescriptor {
                            label: Some(&desc.name),
                            entries: &layout,
                        }),
                    bound,
                });
            }
            let count = groups.last().map_or(0, |g| g.index + 1);
            let layouts: Vec<_> = (0..count)
                .map(|i| groups.iter().find(|g| g.index == i).map(|g| &g.layout))
                .collect();
            let layout = gpu
                .device
                .create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some(&desc.name),
                    bind_group_layouts: &layouts,
                    immediate_size: 0,
                });
            let pipeline = pipeline(
                gpu,
                &desc.name,
                &layout,
                (&vertex, &fragment),
                &color_targets,
                cache,
            );
            (groups, pipeline)
        })?;
        let pass = Pass {
            name: desc.name,
            pipeline,
            groups,
            reads,
            blocks,
            outputs,
            vertices: desc.vertices,
            step: desc.step,
            cached: Vec::new(),
        };
        self.check_step(&pass)?;
        Ok(pass)
    }

    fn sampler_entry(
        &self,
        gpu: &Gpu,
        sampler: PassSampler,
        samplers: &mut HashMap<PassSampler, Sampler>,
    ) -> (BindingType, Bound) {
        let made = samplers
            .entry(sampler)
            .or_insert_with(|| sampler.create(gpu));
        (
            BindingType::Sampler(sampler.binding_type()),
            Bound::Sampler(made.clone()),
        )
    }

    fn check_read(
        &self,
        texture: TextureRef,
        side: Side,
        outputs: &[TextureRef],
    ) -> GraphicsResult<()> {
        let two = matches!(texture, TextureRef::Target(i) if self.targets[i].desc.ping_pong);
        if side == Side::Back && !two {
            return Err(error("only ping-pong targets have a back side"));
        }
        if outputs.contains(&texture) && (side == Side::Back || !two) {
            return Err(error("the pass reads the texture it writes"));
        }
        Ok(())
    }

    /// Checks the names in a step.
    fn check_step(&self, pass: &Pass) -> GraphicsResult<()> {
        for clear in &pass.step.clears {
            if !pass.outputs.contains(&self.names.get(&clear.name)?) {
                return Err(error(format!(
                    "clears `{}`, which it does not write",
                    clear.name
                )));
            }
        }
        for name in &pass.step.mips {
            if !self.targets[self.names.target(name)?].desc.mipmaps {
                return Err(error(format!("target `{name}` has no mips")));
            }
        }
        let mut flipped = BTreeSet::new();
        for name in &pass.step.flips {
            if !self.targets[self.names.target(name)?].desc.ping_pong {
                return Err(error(format!("target `{name}` is not ping-pong")));
            }
            if !flipped.insert(name) {
                return Err(error(format!("flips `{name}` twice")));
            }
        }
        Ok(())
    }

    pub fn pass_names(&self) -> impl Iterator<Item = &str> {
        self.passes.iter().map(|p| p.name.as_str())
    }

    /// What a pass does from the next run on. Wrong names in it are errors of
    /// [`run`](Self::run).
    pub fn step_mut(&mut self, pass: &str) -> Option<&mut PassStep> {
        self.passes
            .iter_mut()
            .find(|p| p.name == pass)
            .map(|p| &mut p.step)
    }

    /// Writes the first bytes of a buffer, in the layout of the shaders that
    /// read it. Every pass of the next submitted frame sees them, so passes
    /// that need different values need a buffer each.
    pub fn set_buffer(&self, gpu: &Gpu, name: &str, bytes: &[u8]) -> GraphicsResult<()> {
        let (buffer, size) = match self.buffers.get(name) {
            Some(PassBlock::Own(buffer, size)) => (buffer, size),
            Some(PassBlock::External(_)) => {
                return Err(error(format!("buffer `{name}` is the game's to write")));
            }
            None => return Err(error(format!("no buffer is named `{name}`"))),
        };
        if bytes.len() > *size as usize || !bytes.len().is_multiple_of(4) {
            return Err(error(format!(
                "buffer `{name}`: {} bytes given, it takes up to {size} in fours",
                bytes.len()
            )));
        }
        gpu.queue.write_buffer(buffer, 0, bytes);
        Ok(())
    }

    /// Makes the targets for a frame of this size. [`run`](Self::run) does it
    /// too; call it first to draw into a target before the passes. Targets
    /// that change size start empty.
    pub fn resize(&mut self, gpu: &Gpu, size: (u32, u32)) -> GraphicsResult<()> {
        self.targets
            .iter_mut()
            .try_for_each(|t| t.resize(gpu, size))
    }

    /// One side of a target, for the game to draw into or copy. `None` before
    /// the first [`resize`](Self::resize) or [`run`](Self::run).
    pub fn target(&self, name: &str, side: Side) -> Option<&Texture> {
        let target = &self.targets[self.names.target(name).ok()?];
        Some(&target.copies.get(target.index(side))?.texture)
    }

    /// Records the enabled passes for a frame of `size`. `externals` are the
    /// views of this frame, by name; those that no enabled pass uses can be
    /// left out.
    pub fn run(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32),
        externals: &[(&str, &TextureView)],
    ) -> GraphicsResult<CommandBuffer> {
        self.run_with(gpu, size, externals, &[])
    }

    /// Like [`run`](Self::run), with the game's own buffers: `buffers` are
    /// the parts of them that this run reads (`buffer.slice(256..448)`), by
    /// the names in [`GamePassesDesc::buffer_externals`].
    ///
    /// The bytes are those in the buffer when the commands run, so earlier
    /// commands of the same submission can write them, and two runs can read
    /// different parts. A part starts at a multiple of the device's
    /// `min_uniform_buffer_offset_alignment` (at most 256; storage blocks
    /// have a limit of their own).
    pub fn run_with(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32),
        externals: &[(&str, &TextureView)],
        buffers: &[(&str, BufferSlice<'_>)],
    ) -> GraphicsResult<CommandBuffer> {
        self.resize(gpu, size)?;
        let mut given = Externals {
            textures: vec![None; self.externals.len()],
            buffers: vec![None; self.buffer_externals.len()],
        };
        for (name, view) in externals {
            match self.names.get(name)? {
                TextureRef::External(i) => given.textures[i] = Some(view),
                TextureRef::Target(_) => {
                    return Err(error(format!("`{name}` is a target, not an external")));
                }
            }
        }
        for (name, slice) in buffers {
            match self.buffers.get(*name) {
                Some(PassBlock::External(i)) => given.buffers[*i] = Some(*slice),
                _ => return Err(error(format!("no buffer external is named `{name}`"))),
            }
        }
        for pass in self.passes.iter().filter(|p| p.step.enabled) {
            self.check_step(pass)
                .and_then(|()| {
                    let used = pass.reads.iter().map(|r| r.0).chain(pass.outputs.clone());
                    for texture in used {
                        if let TextureRef::External(i) = texture
                            && given.textures[i].is_none()
                        {
                            return Err(error(format!(
                                "external `{}` was not given",
                                self.externals[i].name
                            )));
                        }
                    }
                    pass.blocks
                        .iter()
                        .try_for_each(|block| self.check_block(gpu, block, &given))
                })
                .map_err(|e| error(format!("pass {}: {e}", pass.name)))?;
        }
        let mut written = HashSet::new();
        validation_scope(gpu, || {
            let mut encoder = gpu.encoder(&self.label);
            for index in 0..self.passes.len() {
                if self.passes[index].step.enabled {
                    self.record(gpu, &mut encoder, index, &given, &mut written);
                }
            }
            encoder.finish()
        })
    }

    /// Checks that a block's buffer was given and fits.
    fn check_block(&self, gpu: &Gpu, block: &Block, given: &Externals) -> GraphicsResult<()> {
        let name = &self.buffer_externals[block.external];
        let Some(slice) = given.buffers[block.external] else {
            return Err(error(format!("buffer external `{name}` was not given")));
        };
        let (at, needs) = (&block.at, block.needs);
        if slice.size() < u64::from(needs.max(1)) {
            return Err(error(format!(
                "{at}: the block has {needs} bytes, the part of `{name}` {}",
                slice.size()
            )));
        }
        let limits = gpu.device.limits();
        let align = if block.uniform {
            limits.min_uniform_buffer_offset_alignment
        } else {
            limits.min_storage_buffer_offset_alignment
        };
        if !slice.offset().is_multiple_of(u64::from(align)) {
            return Err(error(format!(
                "{at}: the part of `{name}` starts at byte {}, which is no multiple of {align}",
                slice.offset()
            )));
        }
        Ok(())
    }

    /// Records one pass. Names and externals are checked.
    fn record(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        index: usize,
        given: &Externals,
        written: &mut HashSet<TextureRef>,
    ) {
        let external = |i: usize| given.textures[i].expect("checked");
        let pass = &mut self.passes[index];
        for name in &pass.step.mips {
            let target = &self.targets[self.names.target(name).expect("checked")];
            let levels = &target.copies[target.front].levels;
            self.mips.build(gpu, encoder, target.desc.format, levels);
        }

        let views: Vec<TextureView> = pass
            .reads
            .iter()
            .map(|(texture, side)| match texture {
                TextureRef::Target(i) => {
                    let target = &self.targets[*i];
                    target.copies[target.index(*side)].view.clone()
                }
                TextureRef::External(i) => external(*i).clone(),
            })
            .collect();
        let blocks = pass.blocks.iter().map(|block| {
            let slice = given.buffers[block.external].expect("checked");
            (slice.buffer().clone(), slice.offset(), slice.size())
        });
        let given = Given {
            views,
            blocks: blocks.collect(),
        };
        let groups = match pass.cached.iter().position(|(g, _)| *g == given) {
            Some(i) => pass.cached.remove(i).1,
            None => pass
                .groups
                .iter()
                .map(|group| {
                    let entries: Vec<_> = group
                        .bound
                        .iter()
                        .map(|(binding, bound)| BindGroupEntry {
                            binding: *binding,
                            resource: match bound {
                                Bound::Texture(i) => BindingResource::TextureView(&given.views[*i]),
                                Bound::Sampler(sampler) => BindingResource::Sampler(sampler),
                                Bound::Buffer(buffer) => buffer.as_entire_binding(),
                                Bound::Block(i) => {
                                    let (buffer, offset, size) = &given.blocks[*i];
                                    BindingResource::Buffer(BufferBinding {
                                        buffer,
                                        offset: *offset,
                                        size: BufferSize::new(*size),
                                    })
                                }
                            },
                        })
                        .collect();
                    gpu.device.create_bind_group(&BindGroupDescriptor {
                        label: Some(&pass.name),
                        layout: &group.layout,
                        entries: &entries,
                    })
                })
                .collect(),
        };

        let attachments: Vec<_> = pass
            .outputs
            .iter()
            .map(|texture| {
                let view = match texture {
                    TextureRef::Target(i) => {
                        let target = &self.targets[*i];
                        &target.copies[target.index(Side::Back)].levels[0]
                    }
                    TextureRef::External(i) => external(*i),
                };
                let clear = pass.step.clears.iter().find(|c| {
                    self.names.get(&c.name).is_ok_and(|t| t == *texture)
                        && !(c.first_write && written.contains(texture))
                });
                Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: clear.map_or(LoadOp::Load, |c| LoadOp::Clear(c.color)),
                        store: StoreOp::Store,
                    },
                })
            })
            .collect();
        {
            let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some(&pass.name),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(&pass.pipeline);
            for (group, made) in pass.groups.iter().zip(&groups) {
                rp.set_bind_group(group.index, made, &[]);
            }
            rp.draw(0..pass.vertices, 0..1);
        }
        pass.cached.truncate(CACHED_BIND_GROUPS - 1);
        pass.cached.insert(0, (given, groups));

        written.extend(&pass.outputs);
        for name in &pass.step.flips {
            let target = &mut self.targets[self.names.target(name).expect("checked")];
            target.front = 1 - target.front;
        }
    }
}

const FULLSCREEN: &str = r#"
struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}
@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return Out(vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0), vec2<f32>(p.x, 1.0 - p.y));
}
"#;

fn pipeline(
    gpu: &Gpu,
    label: &str,
    layout: &PipelineLayout,
    (vertex, fragment): (&Stage, &Stage),
    targets: &[Option<ColorTargetState>],
    cache: Option<&PipelineCache>,
) -> RenderPipeline {
    gpu.device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: VertexState {
                module: &vertex.module,
                entry_point: Some(&vertex.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &fragment.module,
                entry_point: Some(&fragment.entry),
                compilation_options: Default::default(),
                targets,
            }),
            multiview_mask: None,
            cache,
        })
}
