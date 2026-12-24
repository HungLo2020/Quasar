//! What a pass is drawn with besides the geometry: its camera, its lights and
//! where the grids are from there.
use crate::{FRAME_BYTES, VoxelRenderer};
use quasar_frame::Gpu;
use std::collections::HashMap;
use std::sync::Arc;
use vulkanic_gal::*;

/// The buffers of one pass. They are filled in the pass's encoder, so passes
/// that are drawn one after another share them, and only one that
/// [waits](crate::PreparedDraws) to be drawn keeps its own.
pub(crate) struct View {
    pub frame: Buffer,
    pub grids: Option<Buffer>,
    pub lights: Option<Buffer>,
    pub shadows: Option<Buffer>,
    /// Arguments of batched draws.
    pub args: Option<Buffer>,
    /// Where its [reaches](crate::LightReach) are in the buffer with the light
    /// per cell, in words, once it has room there.
    pub reaches: Option<u32>,
    /// Bind groups with these buffers, by stream, page and shadow map, and
    /// what they were made from.
    pub groups: HashMap<(u8, u32, Option<TextureView>), BindGroup>,
    pub generation: u64,
    pub cull_group: Option<(u64, BindGroup)>,
}

impl View {
    pub fn new(gpu: &Gpu, reaches: Option<u32>) -> Self {
        Self {
            frame: gpu.device.create_buffer(&BufferDescriptor {
                label: Some("voxel frame"),
                size: FRAME_BYTES,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            grids: None,
            lights: None,
            shadows: None,
            args: None,
            reaches,
            groups: HashMap::new(),
            generation: 0,
            cull_group: None,
        }
    }

    /// The view of the pass that is being prepared.
    pub fn own(view: &mut Arc<Self>) -> &mut Self {
        Arc::get_mut(view).expect("each pass starts with a view that nothing holds")
    }
}

impl VoxelRenderer {
    /// Lets go of all bind groups, which keep their buffers. Those of draws
    /// that wait go when their view is used again.
    pub(crate) fn forget_groups(&mut self) {
        self.resources_generation += 1;
        let views = std::iter::once(&mut self.view).chain(&mut self.held_views);
        for view in views.filter_map(Arc::get_mut) {
            view.groups.clear();
        }
    }

    /// Starts a pass: puts the current view aside if draws that wait hold it.
    pub(crate) fn start_view(&mut self, gpu: &Gpu) {
        if Arc::get_mut(&mut self.view).is_some() {
            return;
        }
        let free = (self.held_views.iter_mut()).position(|v| Arc::get_mut(v).is_some());
        let next = match free {
            Some(at) => self.held_views.swap_remove(at),
            None => Arc::new(View::new(gpu, None)),
        };
        self.held_views
            .push(std::mem::replace(&mut self.view, next));
    }
}
