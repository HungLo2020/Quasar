//! What the game says about its passes: programs, bindings, targets, steps.
use quasar_frame::{MipFilter, PassFormats, PassSampler};
use vulkanic_gal::naga as ir;
use vulkanic_gal::*;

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
    checks: ShaderRuntimeChecks,
}

impl PassShader {
    /// SPIR-V words that start at `main`, as GLSL compilers write them.
    pub fn spirv(words: Vec<u32>) -> Self {
        Self {
            code: ShaderCode::SpirV(words),
            entry: "main".into(),
            checks: ShaderRuntimeChecks::checked(),
        }
    }
    pub fn wgsl(source: impl Into<String>, entry: impl Into<String>) -> Self {
        Self {
            code: ShaderCode::Wgsl(source.into()),
            entry: entry.into(),
            checks: ShaderRuntimeChecks::checked(),
        }
    }
    pub fn module(module: ir::Module, entry: impl Into<String>) -> Self {
        Self {
            code: ShaderCode::Module(Box::new(module)),
            entry: entry.into(),
            checks: ShaderRuntimeChecks::checked(),
        }
    }

    /// Chooses the checks that are added to the program: a clamp on every
    /// array index, a counter in every loop, a guard on every integer
    /// division. Without this all of them are. A tight loop can be a fifth
    /// faster without its counter, while other programs gain nothing or get
    /// slower, so measure yours.
    ///
    /// # Safety
    /// Without them, a program that indexes past the end of an array or
    /// never leaves a loop can do anything, such as crash the driver
    /// (see [`Device::create_shader_module_trusted`] and each field of
    /// [`ShaderRuntimeChecks`]).
    #[allow(unsafe_code)]
    pub unsafe fn with_checks(mut self, checks: ShaderRuntimeChecks) -> Self {
        self.checks = checks;
        self
    }

    pub(super) fn checks(&self) -> ShaderRuntimeChecks {
        self.checks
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
    /// A target or an external as a storage texture (GLSL's `image2D` and
    /// `image3D`), its first mip level. Whether the pass reads it, writes it
    /// or both is what the shader declares.
    Image { name: String, side: Side },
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
    /// A target or an external.
    pub name: String,
    /// The copy of a ping-pong target. Others have only one, either way.
    pub side: Side,
    /// `None` replaces what is there.
    pub blend: Option<BlendState>,
}

/// The depth that a pass writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassDepth {
    /// An external with a depth format.
    pub name: String,
    /// How the new depth has to compare with what is there for the pass to
    /// replace a pixel, colors included.
    pub compare: CompareFunction,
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

/// An output that a pass clears before it draws, or any texture that a
/// [step](GamePass::step) clears: its first mip level.
#[derive(Clone, Debug, PartialEq)]
pub struct PassClear {
    pub name: String,
    /// As in [`PassOutput::side`].
    pub side: Side,
    pub color: Color,
    /// Only when no earlier pass has written the target in this run.
    pub first_write: bool,
}

/// What a pass does this frame. Stays as set until the game changes it.
#[derive(Clone, Debug, PartialEq)]
pub struct PassStep {
    pub enabled: bool,
    /// Outputs to clear first. The others keep what they hold. A pass
    /// without a program can clear anything that can be drawn into.
    pub clears: Vec<PassClear>,
    /// Targets whose mips are rebuilt, from the front side, before the pass.
    pub mips: Vec<String>,
    /// Ping-pong targets that swap sides after the pass.
    pub flips: Vec<String>,
    /// Work groups that a compute pass runs. The others don't use it.
    pub groups: [u32; 3],
}

impl Default for PassStep {
    fn default() -> Self {
        Self {
            enabled: true,
            clears: Vec::new(),
            mips: Vec::new(),
            flips: Vec::new(),
            groups: [1; 3],
        }
    }
}

/// What a pass runs.
#[derive(Clone, Debug)]
pub enum PassProgram {
    /// Draws into the pass's outputs.
    Fragment(PassShader),
    /// Runs [`PassStep::groups`] work groups. It has no outputs and no
    /// vertices: it writes storage textures and storage buffers.
    Compute(PassShader),
    /// Runs nothing: only the clears, mips and flips of the pass's
    /// [`PassStep`] happen. It has no bindings and no outputs.
    Nothing,
}

/// One pass: a program, what it reads and what it writes.
#[derive(Clone, Debug)]
pub struct GamePass {
    pub name: String,
    /// `None` draws one triangle over everything, with the texture coordinate
    /// (`0, 0` at the first row) at location 0.
    pub vertex: Option<PassShader>,
    pub program: PassProgram,
    pub bindings: Vec<PassBinding>,
    /// In location order.
    pub outputs: Vec<PassOutput>,
    /// See [`depth`](Self::depth).
    pub depth: Option<PassDepth>,
    /// Vertices drawn, as a triangle list. The built-in vertex program
    /// needs 3.
    pub vertices: u32,
    /// What [`vertex`](Self::vertex) was written for.
    pub clip_y: ClipY,
    /// The render passes that it can draw in while they are open. See
    /// [`within`](Self::within).
    pub within: Vec<PassFormats>,
    pub step: PassStep,
}

impl GamePass {
    /// A pass that draws with a fragment program.
    pub fn new(name: impl Into<String>, fragment: PassShader) -> Self {
        Self::with_program(name, PassProgram::Fragment(fragment))
    }
    /// A pass that runs `groups` work groups of a compute program.
    pub fn compute(name: impl Into<String>, shader: PassShader, groups: [u32; 3]) -> Self {
        let mut pass = Self::with_program(name, PassProgram::Compute(shader));
        pass.step.groups = groups;
        pass
    }
    /// A pass without a program, for what has to happen between others or
    /// before the game draws into the targets: [`clear`](Self::clear),
    /// [`mips`](Self::mips) and [`flip`](Self::flip), in this order, of any
    /// number of textures.
    ///
    /// ```
    /// # use quasar_render_graph::passes::{GamePass, Side};
    /// # use vulkanic_gal::Color;
    /// // Both copies of a ping-pong target start the frame empty.
    /// GamePass::step("begin")
    ///     .clear("scene", Color::BLACK)
    ///     .clear_side("scene", Side::Front, Color::BLACK);
    /// ```
    pub fn step(name: impl Into<String>) -> Self {
        Self::with_program(name, PassProgram::Nothing)
    }
    fn with_program(name: impl Into<String>, program: PassProgram) -> Self {
        Self {
            name: name.into(),
            vertex: None,
            program,
            bindings: Vec::new(),
            outputs: Vec::new(),
            depth: None,
            vertices: 3,
            clip_y: ClipY::Up,
            within: Vec::new(),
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
    /// Lets [`GamePasses::record_frame`](super::GamePasses::record_frame) draw
    /// it into the frame's open render pass if that has these formats. The
    /// pass draws to the outputs first, in the same order, and may have more
    /// colors and a depth, which stay as they are. A pass that writes
    /// [`depth`](Self::depth) needs one that has the same. It has one sample
    /// per pixel.
    ///
    /// Each of them is one more pipeline to compile. Add as many as you need.
    pub fn within(mut self, formats: PassFormats) -> Self {
        self.within.push(formats);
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
    /// Binds one side of a target, or an external (its [`Side::Front`]), as a
    /// storage texture.
    pub fn image(self, group: u32, binding: u32, name: impl Into<String>, side: Side) -> Self {
        let name = name.into();
        self.bind(group, binding, BindingSource::Image { name, side })
    }
    pub fn sampler(self, group: u32, binding: u32, sampler: PassSampler) -> Self {
        self.bind(group, binding, BindingSource::Sampler(sampler))
    }
    pub fn buffer(self, group: u32, binding: u32, name: impl Into<String>) -> Self {
        self.bind(group, binding, BindingSource::Buffer(name.into()))
    }
    /// Adds an output that replaces what is there: a target (its back side,
    /// when it is ping-pong) or an external.
    pub fn output(self, name: impl Into<String>) -> Self {
        self.output_to(name, Side::Back, None)
    }
    /// Draws over a ping-pong target's front side, where the scene is: for a
    /// pass that leaves pixels out with `discard`.
    pub fn output_over(self, name: impl Into<String>) -> Self {
        self.output_to(name, Side::Front, None)
    }
    /// [`blended`](Self::blended) over a ping-pong target's front side: a
    /// sky, a sun or a decal over the scene.
    pub fn blended_over(self, name: impl Into<String>, blend: BlendState) -> Self {
        self.output_to(name, Side::Front, Some(blend))
    }
    fn output_to(mut self, name: impl Into<String>, side: Side, blend: Option<BlendState>) -> Self {
        self.outputs.push(PassOutput {
            name: name.into(),
            side,
            blend,
        });
        self
    }
    /// Adds an output that blends with what is there: [`BLEND_ADD`],
    /// [`BLEND_ADD_ALPHA`], `BlendState::ALPHA_BLENDING` or any other.
    pub fn blended(self, name: impl Into<String>, blend: BlendState) -> Self {
        self.output_to(name, Side::Back, Some(blend))
    }
    /// Also writes the depth of an external, to put things into a scene that
    /// has one: another picture with a depth, or shapes that the program works
    /// out. The program says how deep each pixel is with
    /// `@builtin(frag_depth)` (GLSL's `gl_FragDepth`). Where that compares as
    /// asked with what is there, it is written along with the outputs; the
    /// other pixels stay as they are. `discard` leaves pixels out too. A pass
    /// with a depth needs no output.
    ///
    /// The pass can't read the same texture; see
    /// [`DepthCopier`](quasar_frame::DepthCopier). The view that the game gives
    /// for it is of all of the texture, also of its stencil, which stays as it
    /// is.
    ///
    /// ```
    /// # use quasar_render_graph::passes::*;
    /// # use vulkanic_gal::CompareFunction;
    /// // Distant land, drawn into textures of its own, goes behind the scene.
    /// let land = "
    ///     @group(0) @binding(0) var color: texture_2d<f32>;
    ///     @group(0) @binding(1) var depth: texture_depth_2d;
    ///     struct Out {
    ///         @location(0) color: vec4<f32>,
    ///         @builtin(frag_depth) depth: f32,
    ///     }
    ///     @fragment
    ///     fn fs(@builtin(position) at: vec4<f32>) -> Out {
    ///         let p = vec2<i32>(at.xy);
    ///         return Out(textureLoad(color, p, 0), textureLoad(depth, p, 0));
    ///     }";
    /// GamePass::new("land", PassShader::wgsl(land, "fs"))
    ///     .texture(0, 0, "land color", PassSampler::NEAREST)
    ///     .texture(0, 1, "land depth", PassSampler::NEAREST)
    ///     .output_over("scene")
    ///     .depth("scene depth", CompareFunction::Less);
    /// ```
    pub fn depth(mut self, name: impl Into<String>, compare: CompareFunction) -> Self {
        let name = name.into();
        self.depth = Some(PassDepth { name, compare });
        self
    }
    /// Clears an output each time the pass runs: a ping-pong target's back
    /// side.
    pub fn clear(self, name: impl Into<String>, color: Color) -> Self {
        self.clear_side(name, Side::Back, color)
    }
    /// Clears the given side of a target each time the pass runs.
    pub fn clear_side(mut self, name: impl Into<String>, side: Side, color: Color) -> Self {
        self.step.clears.push(PassClear {
            name: name.into(),
            side,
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
    /// Of the size given to [`GamePasses::run`](super::GamePasses::run).
    Scale(f32),
    Fixed(u32, u32),
    /// A 3D texture: width, height and depth. Passes write it as a storage
    /// texture, they can't draw into it.
    Volume(u32, u32, u32),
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
    /// How they are made.
    pub mip_filter: MipFilter,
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
            mip_filter: MipFilter::Average,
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
    /// Makes it a 3D texture.
    pub fn volume(mut self, width: u32, height: u32, depth: u32) -> Self {
        self.size = TargetSize::Volume(width, height, depth);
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
    /// Has mip levels that are made with `filter`.
    pub fn mipmaps_by(mut self, filter: MipFilter) -> Self {
        self.mip_filter = filter;
        self.mipmaps()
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

/// Bytes that shaders use: a uniform or storage block. What a shader writes
/// into a storage block stays there from run to run. New buffers hold zeros.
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

/// Everything [`GamePasses`](super::GamePasses) is made of. Targets, externals and buffers are
/// found by name.
#[derive(Clone, Debug, Default)]
pub struct GamePassesDesc {
    pub name: String,
    pub targets: Vec<PassTarget>,
    pub externals: Vec<PassExternal>,
    pub buffers: Vec<PassBuffer>,
    /// Names of buffers that the game gives to each run
    /// ([`GamePasses::run_with`](super::GamePasses::run_with)).
    pub buffer_externals: Vec<String>,
    /// In the order they run.
    pub passes: Vec<GamePass>,
}
