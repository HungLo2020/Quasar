//! Optional filesystem watching for hot reload.
//!
//! The watcher only reports virtual paths and errors. It does not own the asset
//! server, loaders or GPU resources, and it never mutates a cache implicitly.
//! Applications poll it and submit [`crate::AssetServer::invalidate_under`] or
//! [`crate::AsyncAssetServer::reload`] requests explicitly.
use crate::{AssetError, AssetErrorKind, AssetPath};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    cell::{Cell, RefCell},
    path::{Component, Path},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
    },
    time::{Duration, Instant},
};

/// A normalized set of changed virtual paths and watcher errors.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WatchBatch {
    /// Files and folders that changed. If a folder was renamed, deleted or
    /// moved here, the files in it may be missing, so hand these to
    /// [`invalidate_under`](crate::AssetServer::invalidate_under).
    pub paths: Vec<AssetPath>,
    /// Changes were missed, so any file under the root may have changed:
    /// the system or the queue had too many, the system reported an error, or
    /// the root itself was moved or deleted. Invalidate everything under the
    /// watcher's [`prefix`](AssetWatcher::prefix), and list folders again.
    ///
    /// On Linux the watcher then also watches all folders again. If that
    /// fails, `errors` says so, it tries again every second while polled, and
    /// the batch in which it works has this set once more.
    pub rescan: bool,
    pub errors: Vec<String>,
    /// Events dropped because the bounded watcher queue was full. Sets
    /// [`rescan`](Self::rescan) too.
    pub dropped: u64,
}
impl WatchBatch {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && self.errors.is_empty() && !self.rescan && self.dropped == 0
    }
}

/// What the full queue had no room for.
#[derive(Default)]
struct Missed {
    events: AtomicU64,
    /// One of them said that the system [lost track](loses_track).
    lost: AtomicBool,
}

/// Whether the system may no longer report all changes after `event`.
fn loses_track(event: &notify::Result<notify::Event>, root: &Path) -> bool {
    use notify::event::{EventKind, ModifyKind};
    let Ok(event) = event else {
        return true;
    };
    let gone = matches!(
        event.kind,
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    );
    event.need_rescan() || (gone && event.paths.iter().any(|path| path == root))
}

/// Queues what the system reports, without ever waiting.
fn queue(
    event: notify::Result<notify::Event>,
    root: &Path,
    sender: &SyncSender<notify::Result<notify::Event>>,
    missed: &Missed,
) {
    use notify::event::{AccessKind, AccessMode, EventKind};
    if let Ok(event) = &event
        && let EventKind::Access(kind) = event.kind
        && kind != AccessKind::Close(AccessMode::Write)
    {
        return;
    }
    if let Err(TrySendError::Full(event)) = sender.try_send(event) {
        if loses_track(&event, root) {
            missed.lost.store(true, Ordering::Relaxed);
        }
        missed.events.fetch_add(1, Ordering::Release);
    }
}

/// How long to wait before watching again what couldn't be watched.
const RETRY: Duration = Duration::from_secs(1);

/// Watches one filesystem root and maps events to a virtual mount prefix.
/// Only changes are reported: reading a file or listing a folder is not one,
/// so loading what a batch names never causes another batch.
pub struct AssetWatcher {
    root: std::path::PathBuf,
    prefix: Option<AssetPath>,
    events: Receiver<notify::Result<notify::Event>>,
    missed: Arc<Missed>,
    /// When watching the folders again failed last.
    unwatched: Cell<Option<Instant>>,
    queue_capacity: usize,
    watcher: RefCell<RecommendedWatcher>,
}
impl AssetWatcher {
    pub fn new(root: impl AsRef<Path>, prefix: impl AsRef<str>) -> Result<Self, AssetError> {
        Self::with_capacity(root, prefix, 64)
    }
    /// Creates a watcher with a bounded raw-event queue. When full, events are
    /// dropped and counted rather than growing memory without limit.
    pub fn with_capacity(
        root: impl AsRef<Path>,
        prefix: impl AsRef<str>,
        queue_capacity: usize,
    ) -> Result<Self, AssetError> {
        if queue_capacity == 0 {
            return Err(AssetError::new(
                AssetErrorKind::Configuration,
                "watcher queue_capacity must be greater than zero",
            ));
        }
        let root = std::fs::canonicalize(root.as_ref()).map_err(|error| {
            AssetError::new(
                AssetErrorKind::Io,
                format!("watch root {}: {error}", root.as_ref().display()),
            )
        })?;
        if !root.is_dir() {
            return Err(AssetError::new(
                AssetErrorKind::Io,
                format!("watch root {} is not a directory", root.display()),
            ));
        }
        let prefix = if prefix.as_ref().is_empty() {
            None
        } else {
            Some(AssetPath::parse(prefix)?)
        };
        let (sender, events): (SyncSender<_>, Receiver<_>) = sync_channel(queue_capacity);
        let missed = Arc::new(Missed::default());
        let (its_missed, its_root) = (Arc::clone(&missed), root.clone());
        let mut watcher = notify::recommended_watcher(move |event| {
            queue(event, &its_root, &sender, &its_missed);
        })
        .map_err(|error| {
            AssetError::new(
                AssetErrorKind::Configuration,
                format!("create asset watcher: {error}"),
            )
        })?;
        watch(&mut watcher, &root)?;
        Ok(Self {
            root,
            prefix,
            events,
            missed,
            unwatched: Cell::new(None),
            queue_capacity,
            watcher: RefCell::new(watcher),
        })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn prefix(&self) -> Option<&AssetPath> {
        self.prefix.as_ref()
    }
    pub fn queue_capacity(&self) -> usize {
        self.queue_capacity
    }
    /// Drains pending events without blocking. Paths are sorted and deduplicated
    /// so a batch is deterministic. Look at [`WatchBatch::rescan`] too.
    pub fn poll(&self) -> WatchBatch {
        let mut batch = WatchBatch::default();
        // The system lost track of the folders, not only our queue.
        let mut lost = false;
        loop {
            let event = self.events.try_recv();
            lost |= event
                .as_ref()
                .is_ok_and(|event| loses_track(event, &self.root));
            match event {
                Ok(Ok(event)) => {
                    for path in event.paths {
                        match self.map_path(&path) {
                            Ok(Some(path)) => batch.paths.push(path),
                            Ok(None) => {}
                            Err(error) => batch.errors.push(error.to_string()),
                        }
                    }
                }
                Ok(Err(error)) => batch.errors.push(error.to_string()),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        batch.paths.sort();
        batch.paths.dedup();
        batch.dropped = self.missed.events.swap(0, Ordering::Acquire);
        lost |= self.missed.lost.swap(false, Ordering::Relaxed);
        // Linux watches each folder by itself, and doesn't know those whose
        // creation was missed. Before the caller reads the files again, so
        // that nothing falls in between.
        let failed = self.unwatched.get();
        let retry = failed.is_some_and(|at| at.elapsed() >= RETRY);
        if (lost || retry) && cfg!(any(target_os = "linux", target_os = "android")) {
            match watch(&mut self.watcher.borrow_mut(), &self.root) {
                Ok(()) => {
                    self.unwatched.set(None);
                    lost = true;
                }
                Err(error) => {
                    // Said once, and not on every try.
                    if failed.is_none() {
                        batch.errors.push(error.to_string());
                    }
                    self.unwatched.set(Some(Instant::now()));
                }
            }
        }
        batch.rescan |= lost || batch.dropped > 0;
        batch
    }
    fn map_path(&self, path: &Path) -> Result<Option<AssetPath>, AssetError> {
        let relative = match path.strip_prefix(&self.root) {
            Ok(relative) => relative.to_path_buf(),
            Err(_) => {
                let Ok(canonical) = std::fs::canonicalize(path) else {
                    return Ok(None);
                };
                let Ok(relative) = canonical.strip_prefix(&self.root) else {
                    return Ok(None);
                };
                relative.to_path_buf()
            }
        };
        if relative.as_os_str().is_empty() {
            return Ok(None);
        }
        let mut parts = Vec::new();
        for component in relative.components() {
            match component {
                Component::Normal(part) => {
                    let Some(part) = part.to_str() else {
                        return Ok(None);
                    };
                    parts.push(part);
                }
                _ => return Ok(None),
            }
        }
        let relative = parts.join("/");
        let path = match &self.prefix {
            Some(prefix) => prefix.join(relative),
            None => AssetPath::parse(relative),
        }?;
        Ok(Some(path))
    }
}

fn watch(watcher: &mut RecommendedWatcher, root: &Path) -> Result<(), AssetError> {
    watcher
        .watch(root, RecursiveMode::Recursive)
        .map_err(|error| {
            AssetError::new(
                AssetErrorKind::Io,
                format!("watch {}: {error}", root.display()),
            )
        })
}

/// Convenience: create watchers for every filesystem root exposed by a server.
pub fn watchers_for_server(server: &crate::AssetServer) -> Result<Vec<AssetWatcher>, AssetError> {
    server
        .watch_roots()
        .into_iter()
        .map(|(prefix, root)| AssetWatcher::new(root, prefix))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::{
        Event, EventKind,
        event::{CreateKind, Flag, RemoveKind},
    };

    /// A watcher of a new folder that gets its events from the test.
    fn fed(
        capacity: usize,
    ) -> (
        tempfile::TempDir,
        AssetWatcher,
        SyncSender<notify::Result<Event>>,
    ) {
        let folder = tempfile::tempdir().unwrap();
        let mut watcher = AssetWatcher::with_capacity(folder.path(), "game", capacity).unwrap();
        let (sender, events) = sync_channel(capacity);
        watcher.events = events;
        (folder, watcher, sender)
    }

    #[test]
    fn missed_changes_are_never_an_empty_batch() {
        let (_folder, watcher, sender) = fed(8);
        assert!(watcher.poll().is_empty());

        // What Linux and macOS send when they had too many: no path at all.
        let lost = || Event::new(EventKind::Other).set_flag(Flag::Rescan);
        sender.send(Ok(lost())).unwrap();
        let batch = watcher.poll();
        assert!(batch.rescan && !batch.is_empty());
        assert!(batch.paths.is_empty() && batch.errors.is_empty());
        assert!(watcher.poll().is_empty(), "said once");

        // Together with paths, which stay sorted and single.
        for name in ["b", "a", "b"] {
            let path = watcher.root().join(name);
            let event = Event::new(EventKind::Create(CreateKind::File)).add_path(path);
            sender.send(Ok(event)).unwrap();
        }
        sender.send(Ok(lost())).unwrap();
        let batch = watcher.poll();
        let paths: Vec<&str> = batch.paths.iter().map(AssetPath::as_str).collect();
        assert_eq!(paths, ["game/a", "game/b"]);
        assert!(batch.rescan);

        let failed = notify::Error::generic("lost the folder");
        sender.send(Err(failed)).unwrap();
        let batch = watcher.poll();
        assert!(batch.rescan);
        assert_eq!(batch.errors.len(), 1);

        watcher.missed.events.fetch_add(3, Ordering::Relaxed);
        let batch = watcher.poll();
        assert!(batch.rescan);
        assert_eq!(batch.dropped, 3);

        let root = Event::new(EventKind::Remove(RemoveKind::Folder));
        sender
            .send(Ok(root.add_path(watcher.root().to_path_buf())))
            .unwrap();
        assert!(watcher.poll().rescan);
    }

    /// Polls until `path` was reported.
    #[cfg(target_os = "linux")]
    fn reports(watcher: &AssetWatcher, path: &str) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if watcher.poll().paths.iter().any(|p| p.as_str() == path) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn folders_are_watched_again_after_missed_changes() {
        let lost = || Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan));
        // The system's word for it comes through, finds the queue full, or is
        // an error that does.
        let failed = || Err(notify::Error::generic("lost the folder"));
        for (full, event) in [(false, lost()), (true, lost()), (true, failed())] {
            let folder = tempfile::tempdir().unwrap();
            let sub = folder.path().join("sub");
            std::fs::create_dir(&sub).unwrap();
            let mut watcher = AssetWatcher::with_capacity(folder.path(), "", 4).unwrap();
            let (sender, events) = sync_channel(4);
            let (missed, root) = (watcher.missed.clone(), watcher.root.clone());
            let report = move |event| queue(event, &root, &sender, &missed);
            // As if the creation of `sub` had been missed: nothing is watched.
            let other = notify::recommended_watcher(report.clone()).unwrap();
            watcher.watcher = RefCell::new(other);
            watcher.events = events;
            let other = || Ok(Event::new(EventKind::Any).add_path(watcher.root.join("x")));
            if full {
                (0..4).for_each(|_| report(other()));
            }
            report(event);
            let batch = watcher.poll();
            assert!(batch.rescan);
            assert_eq!(batch.dropped, u64::from(full));
            std::fs::write(sub.join("new.txt"), "new").unwrap();
            assert!(reports(&watcher, "sub/new.txt"), "full queue: {full}");

            // Other dropped events say nothing about the folders.
            (0..5).for_each(|_| report(other()));
            assert!(!watcher.missed.lost.load(Ordering::Relaxed));
            assert!(watcher.poll().rescan);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_root_that_comes_back_is_watched_again() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("assets");
        std::fs::create_dir(&root).unwrap();
        let watcher = AssetWatcher::new(&root, "").unwrap();
        std::fs::remove_dir(&root).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let mut batch = WatchBatch::default();
        while batch.errors.is_empty() && Instant::now() < end {
            batch = watcher.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(batch.rescan);
        assert_eq!(batch.errors.len(), 1, "{:?}", batch.errors);
        // Not said again on every poll.
        watcher.unwatched.set(Instant::now().checked_sub(RETRY));
        assert!(watcher.poll().is_empty());

        std::fs::create_dir(&root).unwrap();
        watcher.unwatched.set(Instant::now().checked_sub(RETRY));
        assert!(watcher.poll().rescan);
        std::fs::write(root.join("new.txt"), "new").unwrap();
        assert!(reports(&watcher, "new.txt"));
    }
}
