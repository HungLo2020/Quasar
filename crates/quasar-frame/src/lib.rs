//! Optional native-wgpu setup, presentation and readback helpers.
//! Renderers and applications can use the same upstream types without these helpers.
mod error;
mod gpu;
mod offscreen;
mod pipeline_cache;
mod spirv;
mod surface;
mod texture;
mod timing;
mod upload;
pub use error::{GraphicsError, GraphicsResult, error};
pub use gpu::{Gpu, GpuOptions, bind_entries, block_on, record_and_submit, validation_scope};
pub use offscreen::{Image, OffscreenReport, OffscreenTarget, read_rgba, render_offscreen};
pub use spirv::split_combined_samplers;
pub use surface::{CompletionPolicy, FrameSurface, SurfaceFrame};
pub use texture::{RenderTarget, TargetInfo, rgba8_texture, texture_2d};
pub use timing::{FrameReport, GpuStep, GpuStepTimes, GpuSteps, GpuTiming, StepStart, nanos};
pub use upload::{StagingBatch, grow_buffer, staging_buffer, upload_rgba8};
