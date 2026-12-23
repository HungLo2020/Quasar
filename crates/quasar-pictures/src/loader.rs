use crate::{Fit, Pixels, decode, shrink};
use quasar_jobs::{JobContext, JobError, JobHandle, JobPool, JobPoolConfig};
use std::collections::HashMap;
use std::fmt;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

/// Picture ids have this in their top bits, away from the small numbers
/// games use for their own images.
const ID_BASE: u64 = 0x1C0B_0000_0000_0000;

type ReadFile = dyn Fn(&str, u64) -> std::io::Result<Vec<u8>> + Send + Sync;
type Wake = dyn Fn() + Send + Sync;

/// Limits of a [`PictureLoader`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PictureConfig {
    /// Threads that read and shrink. With 0 nothing loads until
    /// [`PictureLoader::run`] is called, which suits tests.
    pub workers: usize,
    /// Bytes of finished pictures to keep, 4 for each pixel. Pictures in view
    /// stay even if they need more.
    pub memory: usize,
    /// The largest file to read, in bytes.
    pub max_file: u64,
    /// The most memory one picture may take while it is being shrunk. All
    /// the workers may need this at once.
    pub max_decoded: u64,
}

impl Default for PictureConfig {
    fn default() -> Self {
        Self {
            workers: 2,
            memory: 128 << 20,
            max_file: 64 << 20,
            max_decoded: 256 << 20,
        }
    }
}

/// Why a picture could not be loaded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PictureError(String);

impl PictureError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}
impl fmt::Display for PictureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PictureError {}

/// A loaded picture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Picture {
    /// Its pixels, for [`PictureLoader::pixels`]. Never used again for
    /// another picture.
    pub id: u64,
    pub width: u32,
    pub height: u32,
}

/// What [`PictureLoader::want`] has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PictureState {
    /// Being loaded, or waiting for a free worker.
    Loading,
    /// The picture, perhaps still at another size while the right one loads.
    Ready(Picture),
    /// It could not be loaded; [`PictureLoader::failures`] says why. It is not
    /// tried again before [`PictureLoader::forget`].
    Failed,
}

/// Counts for tests and overlays.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PictureStats {
    /// Finished pictures and their bytes.
    pub ready: usize,
    pub bytes: usize,
    pub loading: usize,
    pub failed: usize,
}

/// One picture a program can ask for.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct PictureTask {
    source: Arc<str>,
    /// The box in physical pixels.
    size: (u32, u32),
    fit: Fit,
}

enum Slot {
    Loading(JobHandle<Pixels>),
    Ready {
        picture: Picture,
        /// `None` once [`PictureLoader::take_pixels`] has moved them to the
        /// GPU; they still count.
        pixels: Option<Pixels>,
    },
}

struct Entry {
    slot: Slot,
    /// The frame it was last wanted in.
    used: u64,
}

/// Loads pictures in the background and keeps recent ones. One per window is
/// enough.
pub struct PictureLoader {
    config: PictureConfig,
    pool: JobPool,
    read: Arc<ReadFile>,
    wake: Arc<Wake>,
    entries: HashMap<PictureTask, Entry>,
    failures: HashMap<Arc<str>, PictureError>,
    frame: u64,
    next: u64,
    bytes: usize,
    removed: Vec<u64>,
}

impl PictureLoader {
    /// Pictures are files, named by their path.
    pub fn new(config: PictureConfig) -> Result<Self, JobError> {
        // Enough for a screen full of small pictures; the rest are asked for
        // again as these finish.
        let pool = JobPool::new(JobPoolConfig::new(config.workers, 256).name("pictures"))?;
        Ok(Self {
            config,
            pool,
            read: Arc::new(read_file),
            wake: Arc::new(|| {}),
            entries: HashMap::new(),
            failures: HashMap::new(),
            frame: 0,
            next: 0,
            bytes: 0,
            removed: Vec::new(),
        })
    }

    /// Reads pictures from somewhere else, such as a bundle. `read` gets the
    /// name asked for and the most bytes to read, and runs on the workers.
    #[must_use]
    pub fn with_reader(
        mut self,
        read: impl Fn(&str, u64) -> std::io::Result<Vec<u8>> + Send + Sync + 'static,
    ) -> Self {
        self.read = Arc::new(read);
        self
    }

    /// Calls `wake` from a worker whenever a picture is ready or has failed,
    /// so that a window that sleeps draws again.
    pub fn on_ready(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Arc::new(wake);
    }

    /// Begins a frame: takes in what the workers have finished.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let mut broken = Vec::new();
        for (task, entry) in &mut self.entries {
            let Slot::Loading(job) = &entry.slot else {
                continue;
            };
            match job.try_take() {
                None => {}
                Some(Ok(pixels)) => {
                    self.bytes += pixels.rgba.len();
                    let picture = Picture {
                        id: ID_BASE | self.next,
                        width: pixels.width,
                        height: pixels.height,
                    };
                    self.next += 1;
                    entry.slot = Slot::Ready {
                        picture,
                        pixels: Some(pixels),
                    };
                }
                Some(Err(error)) => broken.push((task.clone(), error)),
            }
        }
        for (task, error) in broken {
            self.entries.remove(&task);
            let error = PictureError::new(error.message());
            self.failures.insert(task.source, error);
        }
    }

    /// Asks for `source` in a box of `size` physical pixels. Ask in every
    /// frame that shows it.
    pub fn want(&mut self, source: &str, size: (u32, u32), fit: Fit) -> PictureState {
        if self.failures.contains_key(source) {
            return PictureState::Failed;
        }
        let task = PictureTask {
            source: source.into(),
            size: (size.0.max(1), size.1.max(1)),
            fit,
        };
        if let Some(entry) = self.entries.get_mut(&task) {
            entry.used = self.frame;
            if let Slot::Ready { picture, .. } = &entry.slot {
                return PictureState::Ready(*picture);
            }
        } else if let Some(job) = self.load(&task) {
            let entry = Entry {
                slot: Slot::Loading(job),
                used: self.frame,
            };
            self.entries.insert(task, entry);
        }
        // Until then another size will do.
        let other = self
            .entries
            .iter_mut()
            .filter(|(task, _)| *task.source == *source && task.fit == fit)
            .filter_map(|(_, entry)| match &entry.slot {
                Slot::Ready { picture, .. } => Some((*picture, &mut entry.used)),
                Slot::Loading(_) => None,
            })
            .max_by_key(|(picture, _)| picture.width);
        match other {
            Some((picture, used)) => {
                *used = self.frame;
                PictureState::Ready(picture)
            }
            None => PictureState::Loading,
        }
    }

    fn load(&self, task: &PictureTask) -> Option<JobHandle<Pixels>> {
        let (task, read, config) = (task.clone(), self.read.clone(), self.config);
        let job = move |context: &JobContext| -> Result<Pixels, PictureError> {
            // Looked at between the slow parts.
            let stopped = || match context.is_cancelled() {
                true => Err(PictureError::new("no longer wanted")),
                false => Ok(()),
            };
            stopped()?;
            let bytes = read(&task.source, config.max_file)
                .map_err(|error| PictureError::new(error.to_string()))?;
            stopped()?;
            let picture = decode(&bytes, config.max_decoded)?;
            drop(bytes);
            stopped()?;
            Ok(shrink(picture, task.size, task.fit))
        };
        // A full queue is not an error: the picture is asked for again.
        let job = self.pool.spawn(job).ok()?;
        let wake = self.wake.clone();
        job.on_update(Duration::MAX, move |update| {
            if update.status.is_finished() {
                wake();
            }
        });
        Some(job)
    }

    /// Ends a frame: stops loading what was not wanted in it, and drops the
    /// pictures unused for longest until the rest fit the memory limit.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        self.entries.retain(|_, entry| match &entry.slot {
            Slot::Loading(job) if entry.used < frame => {
                job.cancel();
                false
            }
            _ => true,
        });
        if self.bytes <= self.config.memory {
            return;
        }
        let mut old: Vec<(u64, PictureTask)> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.used < frame)
            .map(|(task, entry)| (entry.used, task.clone()))
            .collect();
        old.sort_by_key(|(used, _)| *used);
        for (_, task) in old {
            if self.bytes <= self.config.memory {
                break;
            }
            self.remove(&task);
        }
    }

    fn remove(&mut self, task: &PictureTask) {
        match self.entries.remove(task).map(|entry| entry.slot) {
            Some(Slot::Ready { picture, .. }) => {
                self.bytes -= picture.width as usize * picture.height as usize * 4;
                self.removed.push(picture.id);
            }
            Some(Slot::Loading(job)) => job.cancel(),
            None => {}
        }
    }

    /// The pixels of a ready picture, unless they were taken.
    pub fn pixels(&self, id: u64) -> Option<&Pixels> {
        self.entries.values().find_map(|entry| match &entry.slot {
            Slot::Ready { picture, pixels } if picture.id == id => pixels.as_ref(),
            _ => None,
        })
    }

    /// Moves out the pixels of every picture finished since the last call, to
    /// upload them. The pictures stay ready and still count towards the
    /// memory limit, which then stands for the memory of the GPU.
    pub fn take_pixels(&mut self) -> Vec<(u64, Pixels)> {
        self.entries
            .values_mut()
            .filter_map(|entry| match &mut entry.slot {
                Slot::Ready { picture, pixels } => Some((picture.id, pixels.take()?)),
                Slot::Loading(_) => None,
            })
            .collect()
    }

    /// The ids of pictures dropped since the last call, to free their
    /// textures.
    pub fn take_removed(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.removed)
    }

    /// The pictures that could not be loaded, and why.
    pub fn failures(&self) -> impl Iterator<Item = (&str, &PictureError)> {
        self.failures.iter().map(|(name, error)| (&**name, error))
    }

    /// Drops every size of `source` and any failure, for a file that has
    /// changed. The next [`Self::want`] loads it again.
    pub fn forget(&mut self, source: &str) {
        self.failures.remove(source);
        let tasks: Vec<_> = self
            .entries
            .keys()
            .filter(|task| *task.source == *source)
            .cloned()
            .collect();
        for task in tasks {
            self.remove(&task);
        }
    }

    /// Drops everything, for example after the GPU's textures were lost.
    pub fn clear(&mut self) {
        self.failures.clear();
        let tasks: Vec<_> = self.entries.keys().cloned().collect();
        for task in tasks {
            self.remove(&task);
        }
    }

    pub fn stats(&self) -> PictureStats {
        let loading = self
            .entries
            .values()
            .filter(|entry| matches!(entry.slot, Slot::Loading(_)))
            .count();
        PictureStats {
            ready: self.entries.len() - loading,
            bytes: self.bytes,
            loading,
            failed: self.failures.len(),
        }
    }

    /// Loads everything asked for on this thread, when there are no workers.
    /// The next [`Self::begin_frame`] has the results.
    pub fn run(&self) {
        self.pool.run_all();
    }
}

impl fmt::Debug for PictureLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PictureLoader")
            .field("config", &self.config)
            .field("stats", &self.stats())
            .finish()
    }
}

fn read_file(path: &str, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path)?;
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::other("the file is larger than the limit"));
    }
    Ok(bytes)
}
