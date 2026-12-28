//! Optional native-wgpu setup, presentation and readback helpers.
//! Renderers and applications can use the same upstream types without these helpers.
mod depth;
mod depth_area;
mod depth_pyramid;
mod diff_buffer;
mod error;
mod gpu;
mod mips;
mod offscreen;
mod pipeline_cache;
mod program_bindings;
mod sampler;
mod shader_interface;
mod spirv;
mod step_pictures;
mod surface;
mod texels;
mod texture;
mod timing;
mod upload;
pub use depth::DepthCopier;
pub use depth_area::DepthArea;
pub use depth_pyramid::{DepthPyramid, FurthestDepth};
pub use diff_buffer::DiffBuffer;
pub use error::{GraphicsError, GraphicsResult, error, error_chain};
pub use gpu::{Gpu, GpuOptions, bind_entries, block_on, record_and_submit, validation_scope};
pub use mips::{MipFilter, MipMaker};
pub use offscreen::{Image, OffscreenReport, OffscreenTarget, read_rgba, render_offscreen};
pub use program_bindings::{
    BindGroups, BlocksInUse, BoundProgram, BoundValue, LayoutCache, ProgramBinder, ProgramBindings,
    ProgramInterface, ProgramLayouts,
};
pub use quasar_jobs::parallel;
pub use sampler::PassSampler;
pub use shader_interface::{
    BindingKind, LayoutEntries, ShaderResource, TextureKind, UsedResource, filterable,
    used_resources,
};
#[cfg(feature = "spirv")]
pub use spirv::parse_spirv;
pub use spirv::split_combined_samplers;
pub use step_pictures::{StepPicture, StepPictures};
pub use surface::{CompletionPolicy, FrameSurface, Presentation, SurfaceFrame, wait_until_done};
pub use texels::{TextureRegion, copy_texels, read_texels, write_texels};
pub use texture::{PassFormats, RenderTarget, TargetInfo, TextureDesc, rgba8_texture, texture_2d};
pub use timing::{FrameReport, GpuStep, GpuStepTimes, GpuSteps, GpuTiming, StepStart, nanos};
pub use upload::{StagingBatch, grow_buffer, staging_buffer, upload_rgba8};
