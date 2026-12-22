//! Where a game's asset files are.
use quasar_ecs::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

/// The folder that images, models, sounds and other assets are read from (a
/// resource; `assets` in the working directory when missing).
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct AssetRoot(pub PathBuf);

impl Default for AssetRoot {
    fn default() -> Self {
        Self(PathBuf::from("assets"))
    }
}

type Read = Arc<dyn Fn(&Path) + Send + Sync>;

/// What can read asset files before they are needed, on another thread, so
/// that a scene doesn't stop the game when it appears (a resource). The
/// plugins for drawing and sound add theirs; a game adds its own for files
/// that take long.
#[derive(Resource, Clone, Default)]
pub struct Preloads(Vec<(Vec<String>, Read)>);

impl Preloads {
    /// Adds `read` for files with one of the endings (`"png"`). It keeps
    /// what it made of a file where the game will look for it, in a
    /// [`ReadAhead`] for one.
    pub fn add(&mut self, endings: &[&str], read: impl Fn(&Path) + Send + Sync + 'static) {
        let endings = endings.iter().map(|e| e.to_ascii_lowercase()).collect();
        self.0.push((endings, Arc::new(read)));
    }

    fn of(&self, path: &Path) -> impl Iterator<Item = &Read> {
        let ending = path.extension().and_then(|e| e.to_str());
        let ending = ending.unwrap_or_default().to_ascii_lowercase();
        let all = self.0.iter();
        all.filter(move |(endings, _)| endings.contains(&ending))
            .map(|(_, read)| read)
    }

    /// Whether anything reads files like `path`.
    pub fn knows(&self, path: &Path) -> bool {
        self.of(path).next().is_some()
    }

    /// Reads the file at `path`.
    pub fn read(&self, path: &Path) {
        self.of(path).for_each(|read| read(path));
    }
}

/// Files that were read ahead and that nobody has asked for yet. When there
/// are more than `most`, the oldest go.
pub struct ReadAhead<T> {
    files: Mutex<Vec<(PathBuf, Option<SystemTime>, T)>>,
    most: usize,
}

impl<T> ReadAhead<T> {
    pub const fn new(most: usize) -> Self {
        Self {
            files: Mutex::new(Vec::new()),
            most,
        }
    }

    /// Reads the file at `path` with `read` and keeps the result, unless it
    /// is here already.
    pub fn read(&self, path: &Path, read: impl FnOnce(&Path) -> Option<T>) {
        let changed = modified(path);
        if changed.is_none()
            || self
                .lock()
                .iter()
                .any(|(p, c, _)| p == path && *c == changed)
        {
            return;
        }
        if let Some(content) = read(path) {
            let mut files = self.lock();
            files.retain(|(p, ..)| p != path);
            files.push((path.to_owned(), changed, content));
            let over = files.len().saturating_sub(self.most);
            files.drain(..over);
        }
    }

    /// Hands over what was read of `path`, unless the file has changed.
    pub fn take(&self, path: &Path) -> Option<T> {
        let mut files = self.lock();
        let at = files.iter().position(|(p, ..)| p == path)?;
        let (_, changed, content) = files.remove(at);
        drop(files);
        (changed == modified(path)).then_some(content)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(PathBuf, Option<SystemTime>, T)>> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}
