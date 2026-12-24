//! When memory that a removed chunk leaves behind can be used again: once the
//! GPU has finished the last pass that could still read it.
use crate::{Gpu, GraphicsResult, VoxelRenderer};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use vulkanic_gal::PollType;

/// Which passes the GPU has finished, by their submission numbers.
#[derive(Default)]
pub(crate) struct Retirement {
    /// The last pass whose commands the game has submitted.
    submitted: u64,
    /// The last pass that the GPU is known to have finished.
    completed: u64,
    /// The oldest and the newest pass that memory waits for.
    waits: Option<(u64, u64)>,
    /// Questions to the GPU: the last pass before each, and the answer.
    asked: VecDeque<(u64, Arc<AtomicBool>)>,
}

impl Retirement {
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

    /// The pass to ask the GPU about, if memory waits for an answer that
    /// nobody has asked for yet.
    fn question(&self) -> Option<u64> {
        let (oldest, newest) = self.waits?;
        let known = self.asked.back().map_or(self.completed, |(pass, _)| *pass);
        let last = newest.min(self.submitted);
        (last >= oldest && last > known).then_some(self.submitted)
    }

    /// Takes the answers that have come.
    fn answers(&mut self) {
        while let Some((pass, done)) = self.asked.front()
            && done.load(Ordering::Acquire)
        {
            self.completed = self.completed.max(*pass);
            self.asked.pop_front();
        }
    }

    /// The pass up to which waiting memory can be used again, if any can.
    fn ready(&self) -> Option<u64> {
        let (oldest, _) = self.waits?;
        (oldest <= self.completed).then_some(self.completed)
    }
}

impl VoxelRenderer {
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

    /// Records that the commands of `submission` (a [`PreparedVoxels`]
    /// number) were submitted; [`Self::retire_completed`] releases its frees
    /// once the GPU finishes them. The live-loop alternative to [`Self::retire`].
    ///
    /// [`PreparedVoxels`]: crate::PreparedVoxels
    pub fn submitted(&mut self, submission: u64) {
        let last = &mut self.retirement.submitted;
        *last = submission.max(*last);
    }

    /// Releases the memory of every submission reported through
    /// [`Self::submitted`] that the GPU has finished, see
    /// [`Self::retire`]. Never blocks, and does nothing while no memory waits.
    ///
    /// While some waits, it asks the GPU. That submits the buffer and texture
    /// writes that the queue holds, so call it once a frame, best right after
    /// the frame's commands were submitted.
    pub fn retire_completed(&mut self, gpu: &Gpu) -> usize {
        if let Some(pass) = self.retirement.question() {
            let done = Arc::new(AtomicBool::new(false));
            let flag = done.clone();
            gpu.queue
                .on_submitted_work_done(move || flag.store(true, Ordering::Release));
            self.retirement.asked.push_back((pass, done));
        }
        if !self.retirement.asked.is_empty() {
            let _ = gpu.device.poll(PollType::Poll);
            self.retirement.answers();
        }
        self.retirement.ready().map_or(0, |c| self.retire(c))
    }

    /// Waits for the GPU and retires every frame (headless tools, tests).
    pub fn wait_and_retire(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        gpu.wait()?;
        self.retirement.asked.clear();
        self.retirement.completed = self.retirement.submitted;
        self.retire(u64::MAX);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks if there is a question, as the renderer does.
    fn ask(r: &mut Retirement) -> Option<Arc<AtomicBool>> {
        let pass = r.question()?;
        let done = Arc::new(AtomicBool::new(false));
        r.asked.push_back((pass, done.clone()));
        Some(done)
    }

    #[test]
    fn the_gpu_is_asked_only_for_memory_that_waits() {
        let mut r = Retirement::default();
        for frame in 1..5 {
            r.submitted = frame;
            assert!(ask(&mut r).is_none(), "nothing waits");
        }
        r.wait_for(4);
        let done = ask(&mut r).expect("a question");
        assert!(ask(&mut r).is_none(), "asked already");
        // More of the same pass, also when more passes follow.
        r.wait_for(4);
        r.submitted = 6;
        assert!(ask(&mut r).is_none());
        assert_eq!(r.ready(), None);
        done.store(true, Ordering::Release);
        r.answers();
        assert_eq!(r.ready(), Some(4));
        r.retired(4);
        assert_eq!((r.waits, r.ready()), (None, None));
        // The GPU has finished that pass: no need to ask.
        r.wait_for(4);
        assert!(ask(&mut r).is_none());
        assert_eq!(r.ready(), Some(4));
    }

    #[test]
    fn passes_that_are_not_submitted_yet_are_not_asked_for() {
        let mut r = Retirement {
            submitted: 1,
            ..Default::default()
        };
        r.wait_for(2);
        assert!(ask(&mut r).is_none());
        r.submitted = 3;
        let second = ask(&mut r).expect("a question");
        r.wait_for(5);
        assert!(ask(&mut r).is_none());
        second.store(true, Ordering::Release);
        r.answers();
        assert_eq!(r.ready(), Some(3));
        r.retired(3);
        assert_eq!((r.waits, r.ready()), (Some((4, 5)), None));
        r.submitted = 5;
        assert!(ask(&mut r).is_some());
    }
}
