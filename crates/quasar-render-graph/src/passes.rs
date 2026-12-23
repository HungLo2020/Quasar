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
use quasar_frame::{Gpu, GraphicsResult, error, validation_scope};
use std::collections::{BTreeMap, HashMap};
use vulkanic_gal::*;

mod compile;
mod desc;
mod program;
mod run;

pub use desc::{
    BLEND_ADD, BLEND_ADD_ALPHA, BindingSource, ClipY, GamePass, GamePassesDesc, PassBinding,
    PassBuffer, PassClear, PassExternal, PassOutput, PassSampler, PassShader, PassStep, PassTarget,
    ShaderCode, Side, TargetSize,
};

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

    /// Returns whether it has new textures.
    fn resize(&mut self, gpu: &Gpu, (width, height): (u32, u32)) -> GraphicsResult<bool> {
        let size = match self.desc.size {
            TargetSize::Fixed(w, h) => (w, h),
            TargetSize::Scale(s) => (
                ((width as f32 * s).round() as u32).max(1),
                ((height as f32 * s).round() as u32).max(1),
            ),
        };
        if self.size == size {
            return Ok(false);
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
