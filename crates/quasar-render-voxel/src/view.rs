//! What a pass is drawn with besides the geometry: its camera, its lights and
//! where the grids are from there.
use crate::cell_light::CellLights;
use crate::{VoxelRenderer, frame::Seen};
use quasar_frame::{Gpu, GraphicsResult, StagingBatch};
use quasar_math::DVec3;
use std::collections::HashMap;
use std::sync::Arc;
use vulkanic_gal::*;

/// Most views that are kept for passes which take turns, such as those of a
/// shadow map and the camera. Draws that wait can hold more.
const MOST_VIEWS: usize = 8;

/// A buffer of a view, and what the last pass that wrote it put there.
/// Nothing is copied that is there already.
#[derive(Default)]
pub(crate) struct Table {
    pub buffer: Option<Buffer>,
    /// `None` if it isn't known.
    bytes: Option<Vec<u8>>,
}

impl Table {
    fn holds(&self, bytes: &[u8]) -> bool {
        self.bytes.as_deref() == Some(bytes)
    }

    /// Makes it hold `bytes`. Returns whether the buffer is another one now.
    fn set(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        (label, usage): (&str, BufferUsages),
        bytes: Vec<u8>,
    ) -> GraphicsResult<bool> {
        if self.holds(&bytes) {
            return Ok(false);
        }
        let size = bytes.len() as u64;
        let moved = VoxelRenderer::grow(gpu, &mut self.buffer, label, size, usage)?;
        if let Some(buffer) = &self.buffer {
            uploads.write(buffer, 0, &bytes);
        }
        self.bytes = Some(bytes);
        Ok(moved)
    }

    /// To bind it, once it was set.
    pub fn binding(&self) -> BindingResource<'_> {
        let buffer = self.buffer.as_ref().expect("set before the first draw");
        buffer.as_entire_binding()
    }
}

/// The buffers of a pass. They are filled in the pass's encoder, so passes
/// that are drawn one after another can share them, and all that see the same
/// do. Only one that [waits](crate::PreparedDraws) to be drawn holds its own.
#[derive(Default)]
pub(crate) struct View {
    pub frame: Table,
    pub grids: Table,
    pub lights: Table,
    pub shadows: Table,
    /// Where its [reaches](crate::LightReach) are in the buffer with the light
    /// per cell, in words, once it has room there.
    pub reaches: Option<u32>,
    /// What is there, and in which buffer.
    head: Option<(Buffer, Vec<u32>)>,
    /// Bind groups with these buffers, by stream, page and shadow map, and
    /// what they were made from.
    pub groups: HashMap<(u8, u32, Option<TextureView>), BindGroup>,
    pub generation: u64,
    pub cull_group: Option<(u64, BindGroup)>,
    /// Draws that wait have it too.
    pub in_use: Arc<()>,
    /// The last pass that used it.
    used: u64,
}

impl View {
    /// Whether nothing is left to upload for a pass that sees `seen`.
    fn shows(&self, seen: &Seen, origin: DVec3, renderer: &VoxelRenderer) -> bool {
        let lights = &renderer.cell_lights;
        self.frame.holds(&seen.frame)
            && self.lights.holds(&seen.lights)
            && self.shadows.holds(&seen.shadows)
            && (!lights.has_reaches()
                || self.has_head(lights, &renderer.head(origin, self.first())))
            && self.grids.holds(&renderer.grid_bytes(origin, self.first()))
    }

    fn has_head(&self, lights: &CellLights, head: &[u32]) -> bool {
        let there = self.head.as_ref();
        there.is_some_and(|(buffer, has)| lights.buffer.as_ref() == Some(buffer) && has == head)
    }

    fn first(&self) -> u32 {
        self.reaches.unwrap_or(0)
    }

    /// Everything is sent again.
    fn forget(&mut self) {
        let tables = [
            &mut self.frame,
            &mut self.grids,
            &mut self.lights,
            &mut self.shadows,
        ];
        tables.into_iter().for_each(|table| table.bytes = None);
        self.head = None;
    }
}

/// All views, and that of the pass that is being prepared.
pub(crate) struct Views {
    all: Vec<View>,
    current: usize,
    /// How many are kept. It grows when a pass sees what an earlier one did
    /// whose view is gone, so a game with one camera has one view.
    kept: usize,
    /// The frame tables of the views that were written over last.
    gone: std::collections::VecDeque<Vec<u8>>,
}

impl Default for Views {
    fn default() -> Self {
        // The first one has room for its reaches before the light of the chunks.
        let first = View {
            reaches: Some(0),
            ..View::default()
        };
        Self {
            all: vec![first],
            current: 0,
            kept: 1,
            gone: Default::default(),
        }
    }
}

impl Views {
    pub fn now(&self) -> &View {
        &self.all[self.current]
    }

    pub fn now_mut(&mut self) -> &mut View {
        &mut self.all[self.current]
    }

    /// Takes a view to write `frame` into, one that no draws wait with.
    fn take(&mut self, frame: &[u8]) {
        if self.gone.iter().any(|gone| gone == frame) {
            self.kept = (self.kept + 1).min(MOST_VIEWS);
        }
        let free = self.all.iter_mut().enumerate();
        let free = free.filter_map(|(i, v)| Arc::get_mut(&mut v.in_use).map(|_| (i, v.used)));
        let oldest = free.min_by_key(|(_, used)| *used);
        let unwritten = self.all[self.current].frame.bytes.is_none();
        self.current = match oldest {
            Some((oldest, _)) if unwritten || self.all.len() >= self.kept => oldest,
            _ => {
                self.all.push(View::default());
                self.all.len() - 1
            }
        };
        if let Some(old) = self.now_mut().frame.bytes.take() {
            self.gone.push_front(old);
            self.gone.truncate(MOST_VIEWS);
        }
    }

    pub fn forget_uploads(&mut self) {
        self.all.iter_mut().for_each(View::forget);
    }
}

impl VoxelRenderer {
    /// Lets go of all bind groups, which keep their buffers.
    pub(crate) fn forget_groups(&mut self) {
        self.resources_generation += 1;
        for view in &mut self.views.all {
            view.groups.clear();
        }
    }

    /// Makes the view of the pass show `seen` from `origin`. A pass that sees
    /// the same as an earlier one gets its view and uploads nothing.
    pub(crate) fn show(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        origin: DVec3,
        seen: Seen,
    ) -> GraphicsResult<()> {
        self.cell_lights.look_up();
        let mut all = self.views.all.iter();
        if let Some(same) = all.position(|view| view.shows(&seen, origin, self)) {
            self.views.current = same;
            self.views.now_mut().used = self.frame;
            return Ok(());
        }
        self.views.take(&seen.frame);
        if self.make_room_for_reaches(gpu, uploads)? {
            self.resources_generation += 1;
        }
        let first = self.views.now().first();
        let grids = self.grid_bytes(origin, first);
        if let Some(buffer) = self.cell_lights.buffer.clone()
            && self.cell_lights.has_reaches()
        {
            let head = self.head(origin, first);
            if !self.views.now().has_head(&self.cell_lights, &head) {
                let bytes: Vec<u8> = head.iter().flat_map(|w| w.to_ne_bytes()).collect();
                uploads.write(&buffer, u64::from(first) * 4, &bytes);
                self.views.now_mut().head = Some((buffer, head));
            }
        }
        let view = self.views.now_mut();
        view.used = self.frame;
        let storage = |label| (label, BufferUsages::STORAGE);
        let frame = ("voxel frame", BufferUsages::UNIFORM);
        let moved = [
            view.grids
                .set(gpu, uploads, storage("voxel grids"), grids)?,
            view.lights
                .set(gpu, uploads, storage("voxel lights"), seen.lights)?,
            view.shadows
                .set(gpu, uploads, storage("voxel shadows"), seen.shadows)?,
            view.frame.set(gpu, uploads, frame, seen.frame)?,
        ];
        if moved.contains(&true) {
            view.groups.clear();
            view.cull_group = None;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Passes with these frame tables, one after the other. Returns how many
    /// found no view of their own.
    fn passes(views: &mut Views, frames: &[u8]) -> usize {
        let mut taken = 0;
        for frame in frames {
            let frame = vec![*frame];
            if let Some(same) = views.all.iter().position(|v| v.frame.holds(&frame)) {
                views.current = same;
            } else {
                views.take(&frame);
                taken += 1;
            }
            let used = views.all.iter().map(|v| v.used).max().unwrap() + 1;
            let view = views.now_mut();
            (view.frame.bytes, view.used) = (Some(frame), used);
        }
        taken
    }

    #[test]
    fn views_are_kept_only_for_passes_that_take_turns() {
        let mut views = Views::default();
        assert_eq!(passes(&mut views, &[1, 1, 2, 3, 4, 5, 6]), 6);
        assert_eq!(views.all.len(), 1, "a camera that moves");
        // Three shadow maps and the camera, twice in a frame.
        for frame in 1..=20u8 {
            let [a, b, c, d] = [0, 1, 2, 3].map(|i| frame * 10 + i);
            let taken = passes(&mut views, &[a, b, c, d, a, b, c, d]);
            assert!(taken == 4 || frame < 3, "{frame}: {taken}");
        }
        assert_eq!(views.all.len(), 4);
    }

    #[test]
    fn draws_that_wait_keep_their_view() {
        let mut views = Views::default();
        passes(&mut views, &[1]);
        let waits = views.now().in_use.clone();
        assert_eq!(passes(&mut views, &[2]), 1);
        assert_eq!(views.all.len(), 2);
        assert_eq!(passes(&mut views, &[1]), 0, "both can draw from it");
        drop(waits);
        assert_eq!(passes(&mut views, &[3, 4, 5]), 3);
        assert_eq!(views.all.len(), 2);
    }
}
