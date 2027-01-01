#![cfg(feature = "async")]

use quasar_assets::{
    Asset, AssetErrorKind, AssetLoader, AssetPath, AssetServer, AsyncAssetServer, AsyncConfig,
    BytesLoader, FileSource, LoadContext, MemorySource,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    },
    time::{Duration, Instant},
};

#[derive(Debug)]
struct Text(String);
impl Asset for Text {
    fn memory_size(&self) -> usize {
        self.0.len()
    }
}
struct TextLoader;
impl AssetLoader for TextLoader {
    type Asset = Text;
    fn load(&self, context: &LoadContext<'_>) -> Result<Self::Asset, quasar_assets::AssetError> {
        assert_ne!(context.bytes(), b"bug", "a loader with a bug");
        if context.bytes() == b"bad" {
            return Err(quasar_assets::AssetError::new(
                AssetErrorKind::Loader,
                "injected failure",
            ));
        }
        Ok(Text(String::from_utf8_lossy(context.bytes()).into_owned()))
    }
}

struct BlockingLoader {
    entered: Sender<AssetPath>,
    release: Mutex<Receiver<()>>,
}
impl AssetLoader for BlockingLoader {
    type Asset = Text;
    fn load(&self, context: &LoadContext<'_>) -> Result<Self::Asset, quasar_assets::AssetError> {
        self.entered.send(context.path().clone()).unwrap();
        // Disconnecting the release channel opens the gate for good, even when a test panics.
        if self
            .release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            == Err(RecvTimeoutError::Timeout)
        {
            return Err(quasar_assets::AssetError::new(
                AssetErrorKind::Loader,
                "test gate timed out",
            ));
        }
        Ok(Text("blocked".into()))
    }
}

struct BaseLoader;
impl AssetLoader for BaseLoader {
    type Asset = Text;
    fn load(&self, context: &LoadContext<'_>) -> Result<Self::Asset, quasar_assets::AssetError> {
        Ok(Text(String::from_utf8_lossy(context.bytes()).into_owned()))
    }
}
#[derive(Debug)]
struct ChildText(String);
impl Asset for ChildText {
    fn dependencies(&self) -> Vec<quasar_assets::AssetPath> {
        vec![quasar_assets::AssetPath::parse("base.txt").unwrap()]
    }
    fn memory_size(&self) -> usize {
        self.0.len()
    }
}
struct ChildLoader;
impl AssetLoader for ChildLoader {
    type Asset = ChildText;
    fn load(&self, context: &LoadContext<'_>) -> Result<Self::Asset, quasar_assets::AssetError> {
        Ok(ChildText(
            String::from_utf8_lossy(context.bytes()).into_owned(),
        ))
    }
}

fn memory() -> Arc<MemorySource> {
    let mut source = MemorySource::new("async fixture");
    source.insert("a.txt", b"alpha".to_vec()).unwrap();
    source.insert("b.txt", b"beta".to_vec()).unwrap();
    source.insert("c.txt", b"gamma".to_vec()).unwrap();
    source.insert("bad.txt", b"bad".to_vec()).unwrap();
    Arc::new(source)
}

fn take<T>(
    request: &mut quasar_assets::AsyncRequest<T>,
) -> Result<quasar_assets::AsyncLoaded<T>, quasar_assets::AssetError> {
    request
        .wait(Duration::from_secs(3))
        .expect("async result before timeout")
}

#[test]
fn async_server_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<AsyncAssetServer>();
}

#[test]
fn async_loads_report_success_and_loader_failures_without_killing_the_worker() {
    let mut server = AssetServer::new();
    server.register(TextLoader);
    server.mount("", memory()).unwrap();
    let server = AsyncAssetServer::new(server, AsyncConfig::default()).unwrap();
    let mut first = server.load::<TextLoader>("a.txt").unwrap();
    assert_eq!(take(&mut first).unwrap().handle.0, "alpha");
    let mut bad = server.load::<TextLoader>("bad.txt").unwrap();
    assert_eq!(take(&mut bad).unwrap_err().kind(), AssetErrorKind::Loader);
    let mut recovered = server.load::<TextLoader>("b.txt").unwrap();
    assert_eq!(take(&mut recovered).unwrap().handle.0, "beta");
}

#[test]
fn a_loader_that_panics_fails_its_request_only() {
    let mut source = MemorySource::new("memory");
    source.insert("bug.txt", b"bug".to_vec()).unwrap();
    source.insert("a.txt", b"a".to_vec()).unwrap();
    let mut server = AssetServer::new();
    server.mount("", Arc::new(source)).unwrap();
    server.register(TextLoader);
    let server = AsyncAssetServer::new(server, AsyncConfig::default()).unwrap();
    let mut bug = server.load::<TextLoader>("bug.txt").unwrap();
    let mut good = server.load::<TextLoader>("a.txt").unwrap();
    assert!(bug.wait(Duration::from_secs(10)).unwrap().is_err());
    assert_eq!(take(&mut good).unwrap().handle.0, "a");
}

#[test]
fn only_an_invalidated_asset_is_stale() {
    let mut source = MemorySource::new("memory");
    for file in ["a.txt", "b.txt"] {
        source.insert(file, file.as_bytes().to_vec()).unwrap();
    }
    let mut server = AssetServer::new();
    server.mount("", Arc::new(source)).unwrap();
    server.register(TextLoader);
    let server = AsyncAssetServer::new(server, AsyncConfig::default()).unwrap();
    let load = |path| take(&mut server.load::<TextLoader>(path).unwrap()).unwrap();
    let (a, b) = (load("a.txt"), load("b.txt"));
    let before = server.revision();
    let done = |path| {
        let mut request = server.invalidate(path, true).unwrap();
        let report = request.wait(Duration::from_secs(10)).unwrap().unwrap();
        report.revision
    };
    let after = done("b.txt");
    assert!(b.is_stale(after) && !b.is_stale(before));
    assert!(!a.is_stale(after) && !load("a.txt").is_stale(after));
    assert!(!load("b.txt").is_stale(after));
    let after = done("a.txt");
    assert!(a.is_stale(after) && b.is_stale(after));
}

fn blocking_server(queue_capacity: usize) -> (AsyncAssetServer, Sender<()>, Receiver<AssetPath>) {
    let (entered, started) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let mut server = AssetServer::new();
    server.register(TextLoader);
    server.register(BlockingLoader {
        entered,
        release: Mutex::new(gate),
    });
    server.mount("", memory()).unwrap();
    let server = AsyncAssetServer::new(server, AsyncConfig { queue_capacity }).unwrap();
    (server, release, started)
}

#[test]
fn async_queue_is_bounded_and_queued_work_can_be_cancelled() {
    let (server, release, started) = blocking_server(1);
    // Declare the release guard after the server so unwinding opens the gate before joining.
    let release_gate = release;
    let mut first = server.load::<BlockingLoader>("a.txt").unwrap();
    assert_eq!(
        started
            .recv_timeout(Duration::from_secs(3))
            .expect("loader entered"),
        AssetPath::parse("a.txt").unwrap()
    );
    let mut queued = server.load::<BlockingLoader>("b.txt").unwrap();
    let third = server.load::<BlockingLoader>("c.txt");
    assert!(matches!(
        third,
        Err(error) if error.kind() == AssetErrorKind::QueueFull
    ));
    queued.cancel();
    drop(release_gate);
    assert_eq!(take(&mut first).unwrap().handle.0, "blocked");
    assert!(matches!(
        take(&mut queued),
        Err(error) if error.kind() == AssetErrorKind::Cancelled
    ));
    assert_eq!(
        started.try_recv(),
        Err(TryRecvError::Empty),
        "a cancelled job must not enter the loader"
    );
    let mut recovered = server.load::<TextLoader>("a.txt").unwrap();
    // Different loader type is fine; the worker is still alive.
    assert_eq!(take(&mut recovered).unwrap().handle.0, "alpha");
}

#[test]
fn dropping_a_queued_request_does_not_load_or_cache_it() {
    let (server, release, started) = blocking_server(2);
    let release_gate = release;
    let mut first = server.load::<BlockingLoader>("a.txt").unwrap();
    assert_eq!(
        started
            .recv_timeout(Duration::from_secs(3))
            .expect("loader entered"),
        AssetPath::parse("a.txt").unwrap()
    );
    let dropped = server.load::<BlockingLoader>("b.txt").unwrap();
    drop(dropped);
    // This job runs after the dropped request, so no sleep or scheduling guess is needed.
    let mut check = server
        .run(|assets| (assets.is_cached("a.txt"), assets.is_cached("b.txt")))
        .unwrap();
    drop(release_gate);
    assert_eq!(take(&mut first).unwrap().handle.0, "blocked");
    assert_eq!(
        check
            .wait(Duration::from_secs(3))
            .expect("cache query")
            .unwrap(),
        (true, false)
    );
    assert_eq!(
        started.try_recv(),
        Err(TryRecvError::Empty),
        "a dropped job must not enter the loader"
    );
}

#[test]
fn reload_invalidates_dependencies_and_old_handles_remain_valid() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("base.txt"), b"base-v1").unwrap();
    std::fs::write(directory.path().join("child.txt"), b"child-v1").unwrap();
    let mut server = AssetServer::new();
    server.register(BaseLoader).register(ChildLoader);
    server
        .mount("", Arc::new(FileSource::new(directory.path()).unwrap()))
        .unwrap();
    let server = AsyncAssetServer::new(server, AsyncConfig::default()).unwrap();
    let mut base = server.load::<BaseLoader>("base.txt").unwrap();
    let base_old = take(&mut base).unwrap().handle;
    let mut child = server.load::<ChildLoader>("child.txt").unwrap();
    let child_old = take(&mut child).unwrap().handle;
    let old_revision = base_old.revision();
    std::fs::write(directory.path().join("base.txt"), b"base-v2").unwrap();
    let mut reload = server.reload::<BaseLoader>("base.txt", true).unwrap();
    let loaded = take(&mut reload).unwrap();
    assert_eq!(loaded.handle.0, "base-v2");
    assert!(loaded.revision > old_revision);
    assert!(
        loaded
            .invalidated
            .iter()
            .any(|path| path.as_str() == "base.txt")
    );
    assert!(
        loaded
            .invalidated
            .iter()
            .any(|path| path.as_str() == "child.txt")
    );
    assert_eq!(base_old.0, "base-v1");
    assert_eq!(child_old.0, "child-v1");
    let mut child_reload = server.load::<ChildLoader>("child.txt").unwrap();
    assert_eq!(take(&mut child_reload).unwrap().handle.0, "child-v1");
}

#[test]
fn async_invalidation_is_ordered_and_reports_a_revision() {
    let mut server = AssetServer::new();
    server.register(TextLoader);
    server.mount("", memory()).unwrap();
    let server = AsyncAssetServer::new(server, AsyncConfig::default()).unwrap();
    let mut load = server.load::<TextLoader>("a.txt").unwrap();
    let loaded = take(&mut load).unwrap();
    let revision = loaded.revision;
    let mut invalidation = server.invalidate("a.txt", false).unwrap();
    let report = invalidation
        .wait(Duration::from_secs(3))
        .expect("invalidation result")
        .unwrap();
    assert!(report.revision > revision);
    assert_eq!(
        report.paths,
        vec![quasar_assets::AssetPath::parse("a.txt").unwrap()]
    );
    let mut reloaded = server.load::<TextLoader>("a.txt").unwrap();
    assert!(take(&mut reloaded).unwrap().revision > revision);
}

/// Loader settings can change on the asset worker without recreating it.
struct PrefixLoader(&'static str);
impl AssetLoader for PrefixLoader {
    type Asset = Text;
    fn load(&self, context: &LoadContext<'_>) -> Result<Text, quasar_assets::AssetError> {
        Ok(Text(format!(
            "{}{}",
            self.0,
            String::from_utf8_lossy(context.bytes())
        )))
    }
}

#[test]
fn loader_replacement_on_the_worker_supersedes_only_affected_results() {
    let mut source = MemorySource::new("reconfigured");
    source.insert("base.txt", b"base".to_vec()).unwrap();
    source.insert("child.txt", b"child".to_vec()).unwrap();
    let mut server = AssetServer::new();
    server.mount("", Arc::new(source)).unwrap();
    server
        .register_named("active", PrefixLoader("old:"))
        .register_named("other", PrefixLoader("other:"))
        .register(ChildLoader);
    let server = AsyncAssetServer::new(server, AsyncConfig::default()).unwrap();
    let load =
        |name| take(&mut server.load_named::<PrefixLoader>(name, "base.txt").unwrap()).unwrap();
    let (old, other) = (load("active"), load("other"));
    let child = take(&mut server.load::<ChildLoader>("child.txt").unwrap()).unwrap();
    let before = server.revision();

    let mut changed = server
        .run(|server| {
            server.register_named("active", PrefixLoader("new:"));
            server.revision()
        })
        .unwrap();
    let revision = changed.wait(Duration::from_secs(3)).unwrap().unwrap();
    assert_eq!(revision, before + 1);
    assert_eq!(server.revision(), revision);
    assert!(old.is_stale(server.revision()) && child.is_stale(server.revision()));
    let now = load("active");
    let new_child = take(&mut server.load::<ChildLoader>("child.txt").unwrap()).unwrap();
    assert_eq!((&*old.handle.0, &*now.handle.0), ("old:base", "new:base"));
    assert_eq!(now.revision, revision);
    assert_ne!(old.handle.id(), now.handle.id());
    assert_ne!(child.handle.id(), new_child.handle.id());
    assert!(old.is_stale(revision) && child.is_stale(revision));
    assert!(!now.is_stale(revision) && !new_child.is_stale(revision));
    assert!(!other.is_stale(revision));
    assert_eq!(other.handle.id(), load("other").handle.id());
}

#[test]
fn an_answer_comes_after_the_revision_it_belongs_to() {
    /// An answer nobody waits for any more is dropped where it would have
    /// been sent: it writes down which revision is public at that moment.
    struct Seen(Arc<AsyncAssetServer>, Arc<AtomicU64>);
    impl Drop for Seen {
        fn drop(&mut self) {
            self.1.store(self.0.revision(), Ordering::SeqCst);
        }
    }
    const LONG: Duration = Duration::from_secs(20);
    let mut server = AssetServer::new();
    server.register(BytesLoader);
    let server = Arc::new(AsyncAssetServer::new(server, AsyncConfig::default()).unwrap());
    let (open, gate) = mpsc::channel();
    let seen = Arc::new(AtomicU64::new(u64::MAX));
    let answer = Seen(Arc::clone(&server), Arc::clone(&seen));
    let task = server.run(move |server| {
        gate.recv().unwrap();
        server.clear_cache();
        answer
    });
    drop(task.unwrap());
    open.send(()).unwrap();
    server.run(|_| ()).unwrap().wait(LONG).unwrap().unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 1);

    // Jobs that fail after they changed something, and the other kinds.
    for round in 0..200 {
        let before = server.revision();
        let mut panicking = server
            .run(|server| {
                server.clear_cache();
                panic!("after a change");
            })
            .unwrap();
        let panicked: Result<(), _> = panicking.wait(LONG).unwrap();
        assert!(panicked.is_err());
        assert_eq!(server.revision(), before + 1, "round {round}");
        let mut reload = server.reload::<BytesLoader>("missing", true).unwrap();
        assert!(reload.wait(LONG).unwrap().is_err());
        assert_eq!(server.revision(), before + 2, "round {round}");
        let mut dropped = server.invalidate("missing", true).unwrap();
        let report = dropped.wait(LONG).unwrap().unwrap();
        assert_eq!(
            (report.revision, server.revision()),
            (before + 3, before + 3)
        );
    }
}

#[test]
fn polling_answers_observes_the_revision_without_another_job() {
    fn poll<T>(mut take: impl FnMut() -> Option<Result<T, quasar_assets::AssetError>>) -> T {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(answer) = take() {
                return answer.unwrap();
            }
            assert!(Instant::now() < deadline, "async result before timeout");
            std::thread::yield_now();
        }
    }

    let mut assets = AssetServer::new();
    assets.mount("", memory()).unwrap();
    assets.register(BytesLoader);
    let server = AsyncAssetServer::new(assets, AsyncConfig::default()).unwrap();
    let (release, gate) = mpsc::channel();
    let mut blocker = server
        .run(move |_| gate.recv_timeout(Duration::from_secs(3)).unwrap())
        .unwrap();
    let mut initial = server.load::<BytesLoader>("a.txt").unwrap();
    assert!(initial.try_take().is_none());
    release.send(()).unwrap();
    poll(|| blocker.try_take());
    let old = poll(|| initial.try_take());
    let mut unaffected = server.load::<BytesLoader>("b.txt").unwrap();
    let unaffected = poll(|| unaffected.try_take());

    let mut invalidation = server.invalidate("a.txt", true).unwrap();
    let report = poll(|| invalidation.try_take());
    assert_eq!(server.revision(), report.revision);
    assert!(old.is_stale(server.revision()));
    assert!(!unaffected.is_stale(server.revision()));

    let mut reload = server.reload::<BytesLoader>("a.txt", true).unwrap();
    let loaded = poll(|| reload.try_take());
    assert_eq!(server.revision(), loaded.revision);
    assert_eq!(loaded.handle.as_slice(), b"alpha");
    assert!(!loaded.is_stale(server.revision()));

    let mut clear = server
        .run(|assets| {
            assets.clear_cache();
            assets.revision()
        })
        .unwrap();
    let revision = poll(|| clear.try_take());
    assert_eq!(server.revision(), revision);
    assert!(loaded.is_stale(revision) && unaffected.is_stale(revision));
    assert!(
        matches!(clear.try_take(), Some(Err(error)) if error.kind() == AssetErrorKind::Cancelled)
    );
}
#[test]
fn bytes_loader_works_through_the_async_worker() {
    let mut server = AssetServer::new();
    server.register(BytesLoader);
    server.mount("", memory()).unwrap();
    let server = AsyncAssetServer::new(server, AsyncConfig::default()).unwrap();
    let mut request = server.load::<BytesLoader>("a.txt").unwrap();
    assert_eq!(take(&mut request).unwrap().handle.as_slice(), b"alpha");
}

#[cfg(feature = "hot-reload")]
#[test]
fn watcher_reports_changed_virtual_paths() {
    use quasar_assets::AssetWatcher;
    let directory = tempfile::tempdir().unwrap();
    let watcher = AssetWatcher::new(directory.path(), "assets").unwrap();
    std::fs::write(directory.path().join("watched.txt"), b"one").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = false;
    while Instant::now() < deadline {
        let batch = watcher.poll();
        if batch
            .paths
            .iter()
            .any(|path| path.as_str() == "assets/watched.txt")
        {
            seen = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(seen, "watcher did not report the changed file");

    // Loading what changed is not a change: no endless reloads.
    std::thread::sleep(Duration::from_millis(100));
    watcher.poll();
    std::fs::create_dir(directory.path().join("sub")).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!watcher.poll().is_empty());
    std::fs::read(directory.path().join("watched.txt")).unwrap();
    let _ = std::fs::read_dir(directory.path().join("sub"))
        .unwrap()
        .count();
    std::thread::sleep(Duration::from_millis(100));
    assert!(watcher.poll().is_empty());
}

#[cfg(feature = "hot-reload")]
#[test]
fn watcher_reports_server_roots_for_file_mounts() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("root.txt"), b"x").unwrap();
    let mut server = AssetServer::new();
    server
        .mount("game", Arc::new(FileSource::new(directory.path()).unwrap()))
        .unwrap();
    let roots = server.watch_roots();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].0, "game");
    assert!(roots[0].1.is_dir());
    let source = FileSource::new(directory.path()).unwrap();
    assert_eq!(
        quasar_assets::AssetSource::watch_root(&source),
        Some(source.root())
    );
}
