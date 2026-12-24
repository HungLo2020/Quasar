//! When memory that a removed chunk leaves behind can be used again: once the
//! GPU has finished the last pass that could still read it.
use crate::{Gpu, GraphicsResult, VoxelRenderer};
use std::sync::Arc;

/// Held by what a pass recorded, until the GPU has run it or it is dropped.
pub(crate) type InUse = Arc<()>;

/// Which passes may still read memory. Their commands say themselves when they
/// are done: asking the queue would wait for a thread that submits.
#[derive(Default)]
pub(crate) struct Retirement {
    /// The passes that are not done, as far as known, oldest first.
    passes: Vec<(u64, InUse)>,
    /// The oldest and the newest pass that memory waits for.
    waits: Option<(u64, u64)>,
}

impl Retirement {
    /// The pass `frame` starts.
    fn start(&mut self, frame: u64) -> InUse {
        self.forget_done();
        let in_use = InUse::default();
        self.passes.push((frame, in_use.clone()));
        in_use
    }

    fn forget_done(&mut self) {
        self.passes
            .retain_mut(|(_, in_use)| Arc::get_mut(in_use).is_none());
    }

    /// Memory waits for the pass `frame`.
    pub fn wait_for(&mut self, frame: u64) {
        let (oldest, _) = self.waits.unwrap_or((frame, frame));
        self.waits = Some((oldest, frame));
    }

    /// Memory that waited for passes up to `completed` is free.
    fn retired(&mut self, completed: u64) {
        if let Some((oldest, newest)) = self.waits {
            let left = completed < newest;
            self.waits = left.then(|| (oldest.max(completed + 1), newest));
        }
    }

    /// The pass up to which waiting memory can be used again, if any can.
    fn ready(&mut self) -> Option<u64> {
        let (oldest, newest) = self.waits?;
        self.forget_done();
        let done = self.passes.first().map_or(newest, |(first, _)| first - 1);
        (oldest <= done).then_some(done)
    }
}

impl VoxelRenderer {
    /// Counts a new pass. Its commands hold the result until they are done.
    pub(crate) fn start_pass(&mut self) -> InUse {
        self.frame += 1;
        self.retirement.start(self.frame)
    }

    /// Releases memory freed up to and including frame `completed`. Pages that
    /// become empty go back to the GPU, except for one of each kind.
    pub fn retire(&mut self, completed: u64) -> usize {
        self.retirement.retired(completed);
        self.cell_lights.retire(completed);
        let (mut freed, mut released) = (0, false);
        for s in &mut self.streams {
            let retired = s.arena.retire(completed);
            freed += retired;
            if retired > 0 {
                // One stays, so that a game at the edge of a page doesn't make
                // and drop it all the time.
                for page in s.arena.release_empty(1) {
                    s.buffers[page as usize] = None;
                    released = true;
                }
            }
        }
        if released {
            self.forget_groups();
        }
        freed
    }

    /// [`Self::retire`] for every pass that the GPU has finished, or whose
    /// commands were dropped. Call it once a frame. It costs next to nothing
    /// while no memory waits, and never waits for the GPU or for a thread that
    /// submits.
    ///
    /// A pass counts as finished at the next `Queue::submit` or `Device::poll`
    /// after it, on any thread.
    pub fn retire_completed(&mut self) -> usize {
        self.retirement.ready().map_or(0, |c| self.retire(c))
    }

    /// Waits for the GPU and retires every frame (headless tools, tests).
    pub fn wait_and_retire(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        gpu.wait()?;
        self.retire(u64::MAX);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_waits_for_the_oldest_pass_that_is_not_done() {
        let mut r = Retirement::default();
        let first = r.start(1);
        assert_eq!(r.ready(), None, "nothing waits");
        r.wait_for(1);
        assert_eq!(r.ready(), None);
        let (second, third) = (r.start(2), r.start(3));
        r.wait_for(3);
        // Later passes that are done first don't count yet.
        drop(second);
        assert_eq!(r.ready(), None);
        drop(first);
        assert_eq!(r.ready(), Some(2));
        r.retired(2);
        assert_eq!((r.waits, r.ready()), (Some((3, 3)), None));
        drop(third);
        assert_eq!(r.ready(), Some(3));
        r.retired(3);
        assert_eq!((r.waits, r.ready()), (None, None));
        // The GPU has finished that pass before.
        r.wait_for(3);
        assert_eq!(r.ready(), Some(3));
    }

    #[test]
    fn passes_that_are_done_are_forgotten_when_nothing_waits() {
        let mut r = Retirement::default();
        for frame in 1..100 {
            drop(r.start(frame));
        }
        assert_eq!(r.passes.len(), 1);
    }
}
