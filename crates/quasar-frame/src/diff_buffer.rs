//! Buffers that upload only what changed.
use crate::{Gpu, GraphicsResult, StagingBatch, error, grow_buffer};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use vulkanic_gal::*;

/// A buffer whose whole contents the game hands over in every frame, when
/// often only a little of it changed: the matrices of all models, a block of
/// settings. It keeps a copy, compares, and uploads the parts that differ, in
/// blocks of 4 KiB. It grows as needed.
///
/// ```no_run
/// use quasar_frame::{DiffBuffer, StagingBatch};
/// use vulkanic_gal::BufferUsages;
/// # fn frame(gpu: &quasar_frame::Gpu, bones: &[u8], lamps: &[u8]) -> quasar_frame::GraphicsResult<()> {
/// // Kept from frame to frame:
/// let mut bone_buffer = DiffBuffer::new(gpu, "bones", BufferUsages::STORAGE, 4096)?;
/// let mut lamp_buffer = DiffBuffer::new(gpu, "lamps", BufferUsages::STORAGE, 1024)?;
///
/// // In every frame, before the first pass that reads them:
/// let mut encoder = gpu.encoder("frame");
/// let mut uploads = StagingBatch::new(gpu);
/// bone_buffer.stage(gpu, &mut uploads, bones)?;
/// lamp_buffer.stage(gpu, &mut uploads, lamps)?;
/// uploads.encode(&mut encoder);
/// # Ok(()) }
/// ```
///
/// If staged bytes never reach the buffer, because the batch or the frame's
/// commands were dropped, the next call uploads everything again.
#[derive(Debug)]
pub struct DiffBuffer {
    label: String,
    usage: BufferUsages,
    buffer: Buffer,
    generation: u64,
    /// What is in the buffer, or on its way there.
    bytes: Vec<u8>,
    /// The parts of `bytes` that aren't on their way yet.
    changed: Vec<Range<usize>>,
    lost: Arc<AtomicBool>,
}

impl DiffBuffer {
    /// An empty one with room for `size` bytes, for bindings of `usage`
    /// (`COPY_DST` is added).
    pub fn new(gpu: &Gpu, label: &str, usage: BufferUsages, size: u64) -> GraphicsResult<Self> {
        let mut buffer = None;
        let size = size.next_multiple_of(COPY_BUFFER_ALIGNMENT).max(16);
        grow_buffer(gpu, &mut buffer, label, size, usage)?;
        Ok(Self {
            label: label.into(),
            usage,
            buffer: buffer.expect("made above"),
            generation: 0,
            bytes: Vec::new(),
            changed: Vec::new(),
            lost: Arc::default(),
        })
    }

    /// Replaces the contents (a multiple of 4 bytes), for commands that are
    /// submitted from now on.
    /// Returns the bytes uploaded.
    pub fn write(&mut self, gpu: &Gpu, bytes: &[u8]) -> GraphicsResult<usize> {
        let sent = self.set(gpu, bytes)?;
        for part in self.changed.drain(..) {
            let at = part.start as u64;
            gpu.queue.write_buffer(&self.buffer, at, &self.bytes[part]);
        }
        Ok(sent)
    }

    /// Replaces the contents where the game encodes `uploads`, which a frame
    /// can share between all its buffers: one upload is cheaper than many.
    /// Don't mix it with [`write`](Self::write) in one frame: that one goes
    /// first, whatever the order of the calls.
    pub fn stage(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        bytes: &[u8],
    ) -> GraphicsResult<usize> {
        let sent = self.set(gpu, bytes)?;
        for part in self.changed.drain(..) {
            uploads.write(&self.buffer, part.start as u64, &self.bytes[part]);
        }
        if sent > 0 {
            uploads.set_if_lost(self.lost.clone());
        }
        Ok(sent)
    }

    /// Takes new contents, makes room for them and lists what
    /// [`changed`](Self::changed). Returns how many bytes that is.
    fn set(&mut self, gpu: &Gpu, bytes: &[u8]) -> GraphicsResult<usize> {
        let size = bytes.len() as u64;
        if !size.is_multiple_of(COPY_BUFFER_ALIGNMENT) {
            return Err(error("a buffer's contents must be a multiple of 4 bytes"));
        }
        if size > self.buffer.size() {
            let mut slot = Some(self.buffer.clone());
            grow_buffer(gpu, &mut slot, &self.label, size, self.usage)?;
            self.buffer = slot.expect("made above");
            self.generation += 1;
            // It is empty.
            self.bytes.clear();
        }
        if self.lost.swap(false, Ordering::AcqRel) {
            self.bytes.clear();
        }
        differences(&self.bytes, bytes, &mut self.changed);
        self.bytes.truncate(bytes.len());
        let held = self.bytes.len();
        for part in &self.changed {
            let known = part.start.min(held)..part.end.min(held);
            self.bytes[known.clone()].copy_from_slice(&bytes[known]);
        }
        self.bytes.extend_from_slice(&bytes[held..]);
        Ok(self.changed.iter().map(Range::len).sum())
    }

    /// Its size is at least that of the contents. What is behind them is left
    /// from before.
    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }
    /// Changes when the buffer was replaced by a larger one: bind groups made
    /// with [`buffer`](Self::buffer) must then be made again.
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// The contents last given.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Lists the parts of `new` that are not the same in `old`.
fn differences(old: &[u8], new: &[u8], parts: &mut Vec<Range<usize>>) {
    /// Bytes compared at once.
    const BLOCK: usize = 4 << 10;
    /// Blocks that are the same but cost less to send along than another
    /// upload would.
    const GAP: usize = 2 * BLOCK;
    parts.clear();
    for (i, block) in new.chunks(BLOCK).enumerate() {
        let start = i * BLOCK;
        let block = start..start + block.len();
        if old.get(block.clone()) == Some(&new[block.clone()]) {
            continue;
        }
        match parts.last_mut() {
            Some(last) if block.start <= last.end + GAP => last.end = block.end,
            _ => parts.push(block),
        }
    }
}
