//! Pipelines the driver compiled in an earlier run, kept in a file.
use crate::{Gpu, GraphicsResult, error, validation_scope};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLockReadGuard};
use std::thread::JoinHandle;
use std::time::Duration;
use vulkanic_gal::*;

/// Marks the file and its layout; the checksum of the rest follows.
const MAGIC: &[u8; 8] = b"QPIPE001";
const HEADER: usize = 16;

fn checksum(data: &[u8]) -> u64 {
    // FNV-1a: the same in every build, and only accidents need catching.
    data.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The driver data of a whole, undamaged file.
fn contents(file: &[u8]) -> Option<&[u8]> {
    let (header, data) = file.split_at_checked(HEADER)?;
    let sum = u64::from_le_bytes(header[8..].try_into().ok()?);
    (header.starts_with(MAGIC) && sum == checksum(data)).then_some(data)
}

impl Gpu {
    /// The file this device uses in `directory`. `None`: it has no
    /// pipeline cache.
    fn pipeline_cache_file(&self, directory: &Path) -> Option<PathBuf> {
        if !self.device.features().contains(Features::PIPELINE_CACHE) {
            return None;
        }
        util::pipeline_cache_key(&self.adapter.get_info()).map(|key| directory.join(key))
    }

    /// The device's pipeline cache, with what [`Self::save_pipeline_cache`]
    /// kept in `directory` by an earlier run. It starts empty when there is
    /// no file yet, or when the file is damaged or from another driver.
    /// `None`: the device has no such cache (only Vulkan does).
    ///
    /// Give it to whatever makes pipelines (`RenderPipelineDescriptor::cache`,
    /// or `RecordRenderer::set_pipeline_cache` in `quasar-render-3d`).
    ///
    /// The driver trusts the file. Keep `directory` in the user's own cache
    /// folder, never in anything downloaded or shared.
    pub fn load_pipeline_cache(&self, directory: &Path) -> GraphicsResult<Option<PipelineCache>> {
        let Some(path) = self.pipeline_cache_file(directory) else {
            return Ok(None);
        };
        let file = match std::fs::read(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(error(format!("{}: {e}", path.display()))),
        };
        validation_scope(self, || {
            // SAFETY: the data is what `PipelineCache::get_data` returned:
            // `save_pipeline_cache` wrote the file, and its checksum holds.
            // wgpu and the driver check that it fits this device.
            #[allow(unsafe_code)]
            unsafe {
                self.device.create_pipeline_cache(&PipelineCacheDescriptor {
                    label: Some("pipelines"),
                    data: contents(&file),
                    fallback: true,
                })
            }
        })
        .map(Some)
    }

    /// Keeps the pipelines in `cache` in `directory` for the next run. Call
    /// it after the game made its pipelines, such as when loading ends.
    /// Returns whether anything was written: nothing is when the file holds
    /// the same already.
    ///
    /// [`Self::keep_pipelines`] does this by itself.
    pub fn save_pipeline_cache(
        &self,
        cache: &PipelineCache,
        directory: &Path,
    ) -> GraphicsResult<bool> {
        match self.pipeline_cache_file(directory) {
            Some(path) => save(cache, &path),
            None => Ok(false),
        }
    }

    /// Keeps every pipeline that Quasar's renderers and
    /// [`Self::create_render_pipeline`] make from now on in `directory`, so
    /// that the next run finds them compiled. Call it before you make the
    /// renderers.
    ///
    /// A thread of its own writes the file at most ten seconds after a new
    /// pipeline, and what is left when the last clone of the `Gpu` is dropped or
    /// in [`Self::save_kept_pipelines`]. A game that is
    /// killed loses only what is newer. A write that fails is tried again
    /// after the next new pipeline.
    ///
    /// Returns whether the device can do it (only Vulkan can). It fails when
    /// `directory` can't be made or read.
    ///
    /// The driver trusts the file. Keep `directory` in the user's own cache
    /// folder, never in anything downloaded or shared.
    pub fn keep_pipelines(&self, directory: &Path) -> GraphicsResult<bool> {
        // What the last call kept is written first: it may be the same file.
        let mut pipelines = self
            .pipelines
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *pipelines = None;
        let Some(path) = self.pipeline_cache_file(directory) else {
            return Ok(false);
        };
        std::fs::create_dir_all(directory)
            .map_err(|e| error(format!("{}: {e}", directory.display())))?;
        let Some(cache) = self.load_pipeline_cache(directory)? else {
            return Ok(false);
        };
        *pipelines = Some(KeptPipelines::new(cache, path)?);
        Ok(true)
    }

    fn kept(&self) -> RwLockReadGuard<'_, Option<KeptPipelines>> {
        self.pipelines
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes the new pipelines of [`Self::keep_pipelines`] now, for example
    /// when loading ends. Returns whether there were any.
    pub fn save_kept_pipelines(&self) -> GraphicsResult<bool> {
        match &*self.kept() {
            Some(kept) => kept.file.save(),
            None => Ok(false),
        }
    }

    /// The cache of [`Self::keep_pipelines`], for code that needs the cache
    /// itself. Pipelines made with it directly are written along with the
    /// next one that goes through this `Gpu`.
    pub fn pipeline_cache(&self) -> Option<PipelineCache> {
        self.kept().as_ref().map(|kept| kept.file.cache.clone())
    }

    /// `device.create_render_pipeline`, through the cache of
    /// [`Self::keep_pipelines`] unless `desc` has one.
    pub fn create_render_pipeline(&self, desc: &RenderPipelineDescriptor<'_>) -> RenderPipeline {
        match &*self.kept() {
            Some(kept) if desc.cache.is_none() => {
                let pipeline = self
                    .device
                    .create_render_pipeline(&RenderPipelineDescriptor {
                        cache: Some(&kept.file.cache),
                        ..desc.clone()
                    });
                kept.saver.note();
                pipeline
            }
            _ => self.device.create_render_pipeline(desc),
        }
    }

    /// `device.create_compute_pipeline`, through the cache of
    /// [`Self::keep_pipelines`] unless `desc` has one.
    pub fn create_compute_pipeline(&self, desc: &ComputePipelineDescriptor<'_>) -> ComputePipeline {
        match &*self.kept() {
            Some(kept) if desc.cache.is_none() => {
                let pipeline = self
                    .device
                    .create_compute_pipeline(&ComputePipelineDescriptor {
                        cache: Some(&kept.file.cache),
                        ..desc.clone()
                    });
                kept.saver.note();
                pipeline
            }
            _ => self.device.create_compute_pipeline(desc),
        }
    }
}

/// Writes `cache` to `path`, unless the file holds the same already.
fn save(cache: &PipelineCache, path: &Path) -> GraphicsResult<bool> {
    let Some(data) = cache.get_data() else {
        return Ok(false);
    };
    if std::fs::read(path).is_ok_and(|file| contents(&file) == Some(&data)) {
        return Ok(false);
    }
    let mut file = MAGIC.to_vec();
    file.extend(checksum(&data).to_le_bytes());
    file.extend(data);
    // Never half a file: written next to it, then moved into place.
    let part = path.with_extension(format!("{}.part", std::process::id()));
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&part, &file))
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            error(format!("{}: {e}", path.display()))
        })?;
    Ok(true)
}

/// How long the saver gathers new pipelines before it writes them.
const GATHER: Duration = Duration::from_secs(10);

/// The cache of [`Gpu::keep_pipelines`] and the thread that writes it.
pub(crate) struct KeptPipelines {
    file: Arc<CacheFile>,
    saver: Saver,
}

struct CacheFile {
    cache: PipelineCache,
    path: PathBuf,
    /// Held while the file is written.
    writes: Mutex<()>,
}

impl CacheFile {
    fn save(&self) -> GraphicsResult<bool> {
        let _alone = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        save(&self.cache, &self.path)
    }
}

impl KeptPipelines {
    fn new(cache: PipelineCache, path: PathBuf) -> GraphicsResult<Self> {
        let writes = Mutex::new(());
        let file = Arc::new(CacheFile {
            cache,
            path,
            writes,
        });
        let written = file.clone();
        let saver = Saver::new(GATHER, move || {
            // Without the file the next run only starts slower.
            let _ = written.save();
        })
        .map_err(error)?;
        Ok(Self { file, saver })
    }
}

#[derive(Default)]
struct Pending {
    new: bool,
    closing: bool,
}

/// Calls `save` on a thread of its own, some time after a [`note`](Self::note)
/// and when it is dropped.
struct Saver {
    pending: Arc<(Mutex<Pending>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Saver {
    fn new(gather: Duration, mut save: impl FnMut() + Send + 'static) -> std::io::Result<Self> {
        let pending = Arc::<(Mutex<Pending>, Condvar)>::default();
        let shared = pending.clone();
        let thread = std::thread::Builder::new()
            .name("pipeline cache".into())
            .spawn(move || {
                let (state, changed) = &*shared;
                loop {
                    let state = lock(state);
                    let state = changed
                        .wait_while(state, |s| !s.new && !s.closing)
                        .unwrap_or_else(PoisonError::into_inner);
                    let (mut state, _) = changed
                        .wait_timeout_while(state, gather, |s| !s.closing)
                        .unwrap_or_else(PoisonError::into_inner);
                    let new = std::mem::take(&mut state.new);
                    let closing = state.closing;
                    drop(state);
                    if new {
                        save();
                    }
                    if closing {
                        return;
                    }
                }
            })?;
        Ok(Self {
            pending,
            thread: Some(thread),
        })
    }

    /// There is something new to save.
    fn note(&self) {
        let mut state = lock(&self.pending.0);
        if !std::mem::replace(&mut state.new, true) {
            self.pending.1.notify_one();
        }
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        lock(&self.pending.0).closing = true;
        self.pending.1.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn lock(state: &Mutex<Pending>) -> MutexGuard<'_, Pending> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_files_are_not_used() {
        let mut file = MAGIC.to_vec();
        file.extend(checksum(b"pipelines").to_le_bytes());
        file.extend(b"pipelines");
        assert_eq!(contents(&file), Some(&b"pipelines"[..]));
        assert_eq!(contents(&file[..file.len() - 1]), None);
        assert_eq!(contents(&file[..5]), None);
        assert_eq!(contents(&[]), None);
        for i in 0..file.len() {
            let mut damaged = file.clone();
            damaged[i] ^= 1;
            assert_eq!(contents(&damaged), None, "byte {i}");
        }
    }

    #[test]
    fn new_pipelines_are_saved_together_and_at_the_end() {
        let (sender, saves) = std::sync::mpsc::channel();
        let count = sender.clone();
        let saver = Saver::new(Duration::from_millis(50), move || sender.send(()).unwrap());
        let saver = saver.unwrap();
        for _ in 0..100 {
            saver.note();
        }
        saves.recv_timeout(Duration::from_secs(20)).unwrap();
        // Nothing new, nothing to write.
        drop(saver);
        drop(count);
        assert_eq!(saves.iter().count(), 0);

        let (sender, saves) = std::sync::mpsc::channel();
        let saver = Saver::new(Duration::from_secs(3600), move || sender.send(()).unwrap());
        let saver = saver.unwrap();
        saver.note();
        drop(saver);
        assert_eq!(saves.iter().count(), 1, "what is left at the end");
    }
}
