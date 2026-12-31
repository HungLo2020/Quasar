use crate::{Expect, FileVersion, SaveError, SaveOptions, save_file};
use std::{
    collections::{BTreeMap, VecDeque},
    fs, io,
    path::{Path, PathBuf, absolute},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
};

/// Saves whole files with [`save_file`] on a thread of its own, so that a
/// frame never waits for the disk.
///
/// ```
/// use quasar_storage::{FileSaver, SaveOptions};
/// # let folder = tempfile::tempdir().unwrap();
/// # let world = folder.path();
///
/// let saver = FileSaver::new()?;
/// let player = world.join("player.json");
/// saver.save(&player, b"{\"health\": 7}".to_vec(), SaveOptions::default());
/// // Already the new contents, whether they are on the disk or not.
/// assert_eq!(saver.read(&player)?.unwrap(), b"{\"health\": 7}");
///
/// // When the player leaves this world:
/// for (file, error) in saver.finish(world) {
///     println!("{} is not saved: {error}", file.display());
/// }
/// # Ok::<(), std::io::Error>(())
/// ```
///
/// - Files are saved one after the other. A file that is saved again before
///   its turn keeps its turn, and only the newest contents are written.
/// - What could not be saved is kept until [`retry`](Self::retry),
///   [`forget`](Self::forget) or a new save of the same file.
/// - Every method that takes a folder means all files in it, at any depth.
///   An empty path means all files.
/// - A program that is killed loses what still waits. Call [`save_file`]
///   for a file that has to be there before you go on.
///
/// Files are told apart by their path alone, so use the same one for a file
/// each time, not once a link to it. Call [`finish`](Self::finish) before you
/// rename or delete files that may still be waiting.
///
/// Dropping it saves what waits. What failed is lost then.
pub struct FileSaver {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// Tells the thread that there is work.
    work: Condvar,
    /// Tells `finish` that a file is done.
    done: Condvar,
}

#[derive(Default)]
struct State {
    /// The files whose turn is still to come, each with its save in `waiting`.
    turns: VecDeque<PathBuf>,
    waiting: BTreeMap<PathBuf, Save>,
    /// The one the thread writes now.
    saving: Option<(PathBuf, Arc<Save>)>,
    failed: BTreeMap<PathBuf, (Arc<Save>, SaveError)>,
    /// Counts the turns given out.
    turn: u64,
    closing: bool,
}

struct Save {
    bytes: Vec<u8>,
    options: SaveOptions,
    turn: u64,
}

impl Save {
    /// Takes the place of `earlier`, which is not on the disk. A save that
    /// expects to find the contents of `earlier` finds what that one expected.
    fn replace(&mut self, earlier: &Save) {
        if let Expect::Version(version) = &self.options.expect
            && *version == FileVersion::of(&earlier.bytes)
        {
            self.options.expect = earlier.options.expect.clone();
        }
    }
}

impl State {
    fn queue(&mut self, path: PathBuf, mut save: Save) {
        if let Some((earlier, _)) = self.failed.remove(&path) {
            save.replace(&earlier);
        }
        if let Some(earlier) = self.waiting.get(&path) {
            save.replace(earlier);
            save.turn = earlier.turn;
        } else {
            save.turn = self.turn;
            self.turn += 1;
            self.turns.push_back(path.clone());
        }
        self.waiting.insert(path, save);
    }

    /// The newest contents of a file that are not on the disk yet.
    fn newest(&self, path: &Path) -> Option<&Vec<u8>> {
        let saving = || self.saving.as_ref().filter(|(at, _)| at == path);
        self.waiting
            .get(path)
            .or_else(|| saving().map(|(_, save)| &**save))
            .or_else(|| self.failed.get(path).map(|(save, _)| &**save))
            .map(|save| &save.bytes)
    }

    /// Whether a save under `folder` with a turn before `end` is not done.
    fn busy(&self, folder: &Path, end: u64) -> bool {
        let saving = self.saving.iter().map(|(path, save)| (path, &**save));
        (self.waiting.iter().chain(saving))
            .any(|(path, save)| save.turn < end && path.starts_with(folder))
    }

    fn failed(&self, folder: &Path) -> Vec<(PathBuf, SaveError)> {
        (self.failed.iter())
            .filter(|(path, _)| path.starts_with(folder))
            .map(|(path, (_, error))| (path.clone(), error.clone()))
            .collect()
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The same path wherever the program's working folder is later. An empty
/// one stays empty: every path starts with it.
fn full(path: &Path) -> PathBuf {
    absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

impl FileSaver {
    /// Starts the thread, which is named `quasar-files`.
    pub fn new() -> io::Result<Self> {
        let shared = Arc::<Shared>::default();
        let worker = shared.clone();
        let thread = thread::Builder::new()
            .name("quasar-files".into())
            .spawn(move || run(&worker))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Saves `bytes` as the file at `path` soon, and returns at once.
    ///
    /// [`SaveOptions::expect`] may name the contents you saved last also when
    /// they are not on the disk yet: `FileVersion::of(&bytes)`.
    pub fn save(&self, path: &Path, bytes: Vec<u8>, options: SaveOptions) {
        let save = Save {
            bytes,
            options,
            turn: 0,
        };
        self.shared.lock().queue(full(path), save);
        self.shared.work.notify_one();
    }

    /// The newest contents of a file, also when they still wait to be saved
    /// or could not be. `None` when there is no such file.
    pub fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        let path = full(path);
        let newest = self.shared.lock().newest(&path).cloned();
        if newest.is_some() {
            return Ok(newest);
        }
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Whether [`read`](Self::read) would find something.
    pub fn exists(&self, path: &Path) -> bool {
        let path = full(path);
        let waits = self.shared.lock().newest(&path).is_some();
        waits || path.exists()
    }

    /// Whether files under `folder` are still being saved, for a sign on the
    /// screen or to close a world without stopping the frame.
    pub fn is_saving(&self, folder: &Path) -> bool {
        self.shared.lock().busy(&full(folder), u64::MAX)
    }

    /// The files under `folder` that could not be saved, and why.
    pub fn failed(&self, folder: &Path) -> Vec<(PathBuf, SaveError)> {
        self.shared.lock().failed(&full(folder))
    }

    /// Waits for every save under `folder` that was asked for so far, and
    /// gives what [`failed`](Self::failed) there.
    pub fn finish(&self, folder: &Path) -> Vec<(PathBuf, SaveError)> {
        let folder = full(folder);
        let state = self.shared.lock();
        let end = state.turn;
        let state = (self.shared.done)
            .wait_while(state, |state| state.busy(&folder, end))
            .unwrap_or_else(PoisonError::into_inner);
        state.failed(&folder)
    }

    /// Saves the files under `folder` that failed once more.
    pub fn retry(&self, folder: &Path) {
        let folder = full(folder);
        let mut state = self.shared.lock();
        for (path, _) in state.failed(&folder) {
            if let Some((save, _)) = state.failed.remove(&path) {
                let save = Save {
                    bytes: save.bytes.clone(),
                    options: save.options.clone(),
                    turn: 0,
                };
                state.queue(path, save);
            }
        }
        drop(state);
        self.shared.work.notify_one();
    }

    /// Lets go of the files under `folder` that failed. What is on the disk
    /// counts again.
    pub fn forget(&self, folder: &Path) {
        let folder = full(folder);
        (self.shared.lock().failed).retain(|path, _| !path.starts_with(&folder));
    }
}

impl Drop for FileSaver {
    fn drop(&mut self) {
        self.shared.lock().closing = true;
        self.shared.work.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(shared: &Shared) {
    let mut state = shared.lock();
    loop {
        let Some(path) = state.turns.pop_front() else {
            if state.closing {
                return;
            }
            state = (shared.work.wait(state)).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let Some(save) = state.waiting.remove(&path).map(Arc::new) else {
            continue;
        };
        state.saving = Some((path.clone(), save.clone()));
        drop(state);
        let result = save_file(&path, &save.bytes, &save.options);
        state = shared.lock();
        state.saving = None;
        if let Err(error) = result {
            // A newer save that waits already takes the place of this one.
            match state.waiting.get_mut(&path) {
                Some(newer) => newer.replace(&save),
                None => {
                    state.failed.insert(path, (save, error));
                }
            }
        }
        shared.done.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_cutoff_counts_waiting_and_inflight_saves() {
        let folder = Path::new("world");
        let first = folder.join("region/a");
        let second = folder.join("region/b");
        let other = PathBuf::from("world-other/c");
        let later = folder.join("region/d");
        let save = |value| Save {
            bytes: vec![value],
            options: SaveOptions::default(),
            turn: 0,
        };

        let mut state = State::default();
        state.queue(first.clone(), save(1));
        state.queue(second.clone(), save(2));
        state.queue(other.clone(), save(3));
        // The same snapshot that finish takes before waiting.
        let end = state.turn;
        assert_eq!(end, 3);
        assert!(state.busy(folder, end));
        assert!(state.busy(Path::new("world/region"), end));
        assert!(!state.busy(Path::new("unrelated"), end));

        // The first work now belongs to the writer, not the waiting map.
        assert_eq!(state.turns.pop_front(), Some(first.clone()));
        state.saving = Some((
            first.clone(),
            Arc::new(state.waiting.remove(&first).unwrap()),
        ));
        assert!(state.busy(&first, end));

        // New work must not extend the cutoff. But replacing a waiting
        // pre-cutoff write keeps its original place and must still be waited for.
        state.queue(later.clone(), save(4));
        state.queue(second.clone(), save(5));
        assert_eq!(state.turn, end + 1);
        assert_eq!(state.waiting[&later].turn, end);
        assert_eq!(state.waiting[&second].turn, 1);
        assert_eq!(state.newest(&second), Some(&vec![5]));
        assert!(state.busy(&second, end));
        assert!(!state.busy(&later, end));
        assert!(state.busy(&later, u64::MAX));

        // Finishing the in-flight write is not enough: the replaced waiting
        // file still counts. Move it to the worker, then complete it.
        state.saving = None;
        assert!(state.busy(folder, end));
        assert_eq!(state.turns.pop_front(), Some(second.clone()));
        state.saving = Some((
            second.clone(),
            Arc::new(state.waiting.remove(&second).unwrap()),
        ));
        assert!(state.busy(folder, end));
        state.saving = None;

        // One old write in a sibling folder and one new write in this
        // folder are still queued, but neither holds up this finish.
        assert!(!state.busy(folder, end));
        assert!(state.busy(folder, u64::MAX));
        assert!(state.busy(Path::new(""), end));
        assert_eq!(state.turns.pop_front(), Some(other.clone()));
        state.waiting.remove(&other).unwrap();
        assert!(!state.busy(Path::new(""), end));
        assert!(state.busy(Path::new(""), u64::MAX));
    }
}
