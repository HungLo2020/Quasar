//! Full-screen and compute passes with the game's own programs.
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
//! * **Compute.** [`GamePass::compute`] runs work groups instead of drawing.
//!   It writes storage textures ([`GamePass::image`]), flat or
//!   [3D](PassTarget::volume), and storage buffers. Full-screen passes can
//!   use both too.
//! * **Compiling** happens in [`GamePasses::new`] and not in a run. A game
//!   that must not stop for it makes the passes on another thread.
//! * **Steps.** What can change from frame to frame is in each pass's
//!   [`PassStep`] ([`GamePasses::step_mut`]): whether it runs, which outputs
//!   it clears and to what, how many work groups it runs, which targets have their mips rebuilt before it,
//!   and which flip after it. A pass can also be [only that](GamePass::step),
//!   without a program.
//! * **Changing** the passes keeps what the targets and buffers hold:
//!   [`GamePasses::set_passes`] compiles only what is new, and
//!   [`GamePasses::replace`] takes passes that were made on another thread.
//!
//! A ping-pong target has two copies. Passes write the [`Side::Back`] and
//! read the [`Side::Front`] unless they ask for the other. Nothing flips by
//! itself: a target's sides swap after the passes that name it in
//! [`PassStep::flips`], and stay as they are into the next frame.
use crate::targets::{Copies, Copy, scaled};
use quasar_frame::{
    BindGroups, BoundValue, Gpu, GpuSteps, GraphicsResult, MipFilter, MipMaker, UsedResource,
    error, validation_scope,
};
use replace::Origin;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};
use vulkanic_gal::*;

mod clear;
mod compile;
mod desc;
mod program;
mod replace;
mod run;

pub use desc::{
    BLEND_ADD, BLEND_ADD_ALPHA, BindingSource, ClipY, GamePass, GamePassesDesc, PassBinding,
    PassBuffer, PassClear, PassDepth, PassExternal, PassOutput, PassProgram, PassShader, PassStep,
    PassTarget, ShaderCode, Side, TargetSize,
};
pub use quasar_frame::{PassFormats, PassSampler};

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

/// The side that a texture has: only ping-pong targets have a back.
fn side_of(targets: &[Target], texture: TextureRef, side: Side) -> Side {
    match texture {
        TextureRef::Target(i) if targets[i].desc.ping_pong => side,
        _ => Side::Front,
    }
}

struct Target {
    desc: PassTarget,
    /// Whether a pass uses it as a storage texture.
    storage: bool,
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

    fn is_volume(&self) -> bool {
        matches!(self.desc.size, TargetSize::Volume(..))
    }

    /// Returns whether it has new textures.
    fn resize(&mut self, gpu: &Gpu, (width, height): (u32, u32)) -> GraphicsResult<bool> {
        let size = match self.desc.size {
            TargetSize::Fixed(w, h) | TargetSize::Volume(w, h, _) => (w, h),
            TargetSize::Scale(s) => scaled((width, height), s),
        };
        if self.size == size {
            return Ok(false);
        }
        let depth = match self.desc.size {
            TargetSize::Volume(_, _, depth) => Some(depth),
            _ => None,
        };
        let mut usage =
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC | TextureUsages::COPY_DST;
        if depth.is_none() {
            usage |= TextureUsages::RENDER_ATTACHMENT;
        }
        if self.storage {
            usage |= TextureUsages::STORAGE_BINDING;
        }
        if self.desc.mipmaps {
            usage |= MipMaker::usage(gpu, self.desc.format);
        }
        let copies = Copies {
            name: &self.desc.name,
            format: self.desc.format,
            usage,
            depth,
            mipmaps: self.desc.mipmaps,
            ping_pong: self.desc.ping_pong,
        }
        .create(gpu, size)?;
        self.copies = copies;
        self.size = size;
        self.front = 0;
        Ok(true)
    }
}

/// A buffer, by where it comes from.
enum PassBlock {
    Own(Buffer, u32),
    /// By index.
    External(usize),
}

/// A buffer that the game gives, as one pass uses it.
#[derive(Clone)]
struct Block {
    /// The index of the external.
    external: usize,
    used: UsedResource,
}

/// What a bind group entry holds.
#[derive(Clone)]
enum Bound {
    /// The `n`th of [`Pass::reads`].
    Texture(usize),
    /// The `n`th of [`Pass::images`].
    Image(usize),
    Sampler(Sampler),
    Buffer(Buffer),
    /// The `n`th of [`Pass::blocks`].
    Block(usize),
}

/// The bindings of one `@group`.
#[derive(Clone)]
struct Group {
    index: u32,
    layout: BindGroupLayout,
    /// By binding number.
    bound: Vec<(u32, Bound)>,
}

#[derive(Clone)]
enum Pipeline {
    /// With the vertices to draw.
    Draw(RenderPipeline, u32),
    Compute(ComputePipeline),
    Nothing,
}

/// A storage texture that a pass uses.
#[derive(Clone, Copy, PartialEq)]
struct Image {
    texture: TextureRef,
    side: Side,
    written: bool,
}

#[derive(Clone)]
struct Pass {
    name: String,
    /// What it was compiled from.
    origin: Arc<Origin>,
    pipeline: Pipeline,
    /// The groups that the shaders use, in order.
    groups: Vec<Group>,
    reads: Vec<(TextureRef, Side)>,
    images: Vec<Image>,
    blocks: Vec<Block>,
    outputs: Vec<(TextureRef, Side)>,
    /// The external whose depth it writes.
    depth: Option<TextureRef>,
    /// For drawing in passes that are open, see [`GamePass::within`].
    within: Vec<(PassFormats, RenderPipeline)>,
    /// Whether it uses storage textures, or writes to buffers.
    stores: bool,
    step: PassStep,
}

/// The render pass that the last step drew in, for the next one that draws
/// over the same textures: each new pass would store and load them all.
struct OpenPass {
    pass: RenderPass<'static>,
    /// What it draws into: each texture and which of its copies.
    outputs: Vec<(TextureRef, usize)>,
    depth: Option<TextureRef>,
    /// What this step stored may be read by the next, which takes a new pass.
    stores: bool,
}

/// What the game gave to one run.
struct Externals<'a> {
    textures: Vec<Option<&'a TextureView>>,
    buffers: Vec<Option<BufferSlice<'a>>>,
}

/// Full-screen and compute passes with the game's own programs. See the
/// [module docs](self).
pub struct GamePasses {
    label: String,
    names: Names,
    targets: Vec<Target>,
    externals: Vec<PassExternal>,
    buffers: BTreeMap<String, PassBlock>,
    buffer_externals: Vec<String>,
    passes: Vec<Pass>,
    mips: MipMaker,
    bind_groups: BindGroups,
    render_passes: u32,
}
