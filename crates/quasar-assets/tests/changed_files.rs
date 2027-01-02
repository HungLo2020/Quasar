//! Files that appear, change and go while assets made from them are cached.
use quasar_assets::{
    Asset, AssetError, AssetErrorKind, AssetLoader, AssetPath, AssetServer, FileSource, Handle,
    LoadContext,
};
use std::path::Path;

struct Text(String);
impl Asset for Text {}

/// A file with its `.more` file, if it has one.
struct Optional;
impl AssetLoader for Optional {
    type Asset = Text;
    fn load(&self, context: &LoadContext<'_>) -> Result<Text, AssetError> {
        let more = format!("{}.more", context.path().file_name());
        let more = match context.read_relative(&more, 1000) {
            Ok((_, more)) => String::from_utf8(more).unwrap(),
            Err(e) if e.kind() == AssetErrorKind::NotFound => "nothing".into(),
            Err(e) => return Err(e),
        };
        let own = std::str::from_utf8(context.bytes()).unwrap();
        Ok(Text(format!("{own} + {more}")))
    }
}

/// A file with every layer's copy of `table` next to it.
struct Table;
impl AssetLoader for Table {
    type Asset = Text;
    fn load(&self, context: &LoadContext<'_>) -> Result<Text, AssetError> {
        let (_, copies) = context.copies_relative("table", 1000)?;
        Ok(Text(format!("{} copies", copies.len())))
    }
}

/// A file that names another asset it is made of.
struct User;
struct Used(AssetPath);
impl Asset for Used {
    fn dependencies(&self) -> Vec<AssetPath> {
        vec![self.0.clone()]
    }
}
impl AssetLoader for User {
    type Asset = Used;
    fn load(&self, context: &LoadContext<'_>) -> Result<Used, AssetError> {
        let name = std::str::from_utf8(context.bytes()).unwrap();
        Ok(Used(AssetPath::parse(name)?))
    }
}

/// `scene` uses `level`, which uses `hero`; `other` stands alone.
fn files(root: &Path) -> AssetServer {
    for (name, text) in [
        ("hero", "hero"),
        ("level", "hero"),
        ("scene", "level"),
        ("other", "other"),
    ] {
        std::fs::write(root.join(name), text).unwrap();
    }
    let mut server = AssetServer::new();
    server.register(Optional).register(Table).register(User);
    server
        .mount("", std::sync::Arc::new(FileSource::new(root).unwrap()))
        .unwrap();
    server
}

fn names(paths: &[AssetPath]) -> Vec<&str> {
    paths.iter().map(AssetPath::as_str).collect()
}

#[test]
fn a_file_that_was_looked_for_in_vain_counts_when_it_comes() {
    let folder = tempfile::tempdir().unwrap();
    let mut server = files(folder.path());
    let more = folder.path().join("hero.more");
    let other = server.load::<Optional>("other").unwrap();
    let mut hero = server.load::<Optional>("hero").unwrap();
    assert_eq!(hero.0, "hero + nothing");

    // It comes, changes, goes and comes back.
    for step in [Some("hat"), Some("cap"), None, Some("hat")] {
        let level = server.load::<User>("level").unwrap();
        let scene = server.load::<User>("scene").unwrap();
        match step {
            Some(text) => std::fs::write(&more, text).unwrap(),
            None => std::fs::remove_file(&more).unwrap(),
        }
        let report = server.invalidate("hero.more", true).unwrap();
        assert_eq!(
            names(&report.paths),
            ["hero", "hero.more", "level", "scene"]
        );
        let now = server.load::<Optional>("hero").unwrap();
        assert_ne!(now.id(), hero.id());
        assert_eq!(now.0, format!("hero + {}", step.unwrap_or("nothing")));
        assert_ne!(level.id(), server.load::<User>("level").unwrap().id());
        assert_ne!(scene.id(), server.load::<User>("scene").unwrap().id());
        hero = now;
    }
    // What has nothing to do with it stays, and so do all without `cascade`.
    let again = server.load::<Optional>("other").unwrap();
    assert_eq!(other.id(), again.id());
    server.invalidate("hero.more", false).unwrap();
    assert!(server.is_cached("hero"));
}

#[test]
fn the_first_copy_of_a_merged_file_counts_too() {
    let folder = tempfile::tempdir().unwrap();
    let mut server = files(folder.path());
    assert_eq!(server.load::<Table>("hero").unwrap().0, "0 copies");
    std::fs::write(folder.path().join("table"), "x").unwrap();
    server.invalidate("table", true).unwrap();
    assert_eq!(server.load::<Table>("hero").unwrap().0, "1 copies");
}

#[test]
fn a_folder_stands_for_all_that_was_read_or_missed_in_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut server = files(folder.path());
    for name in ["a", "ab"] {
        std::fs::create_dir(folder.path().join(name)).unwrap();
        std::fs::write(folder.path().join(name).join("x"), name).unwrap();
    }
    std::fs::write(folder.path().join("level"), "a/x").unwrap();
    let load = |server: &mut AssetServer| -> Vec<Handle<Text>> {
        let paths = ["a/x", "ab/x", "other"];
        paths
            .map(|path| server.load::<Optional>(path).unwrap())
            .into()
    };
    let old = load(&mut server);
    server.load::<User>("level").unwrap();

    // Nothing was made from what is there: nothing changes.
    let revision = server.revision();
    let report = server.invalidate_under(["b", "x"]).unwrap();
    assert_eq!((report.paths.len(), report.revision), (0, revision));
    assert!(server.invalidate_under(["../a"]).is_err());

    // Several at once are one change. `ab` is not in `a`.
    let report = server.invalidate_under(["a", "b"]).unwrap();
    assert_eq!(names(&report.paths), ["a/x", "a/x.more", "level"]);
    assert_eq!(report.revision, revision + 1);
    let now = load(&mut server);
    let kept: Vec<bool> = old
        .iter()
        .zip(&now)
        .map(|(a, b)| a.id() == b.id())
        .collect();
    assert_eq!(kept, [false, true, true]);

    // A file by itself works as well, and nothing is everything.
    let report = server.invalidate_under(["other"]).unwrap();
    assert_eq!(names(&report.paths), ["other"]);
    server.invalidate_under([""]).unwrap();
    assert_eq!(server.cache_stats().entries, 0);
}

#[cfg(feature = "hot-reload")]
#[test]
fn a_watched_folder_keeps_the_worker_up_to_date() {
    use quasar_assets::{AssetWatcher, AsyncAssetServer, AsyncConfig};
    use std::time::{Duration, Instant};
    const LONG: Duration = Duration::from_secs(20);
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/x"), "old").unwrap();
    let server = AsyncAssetServer::new(files(root), AsyncConfig::default()).unwrap();
    let watcher = AssetWatcher::new(root, "").unwrap();
    let load = |path: &str| {
        let mut request = server.load::<Optional>(path).unwrap();
        request.wait(LONG).unwrap()
    };
    // Hands on what the watcher reports until `done`.
    let until = |done: &dyn Fn() -> bool| {
        let end = Instant::now() + LONG;
        while !done() {
            assert!(Instant::now() < end);
            let batch = watcher.poll();
            let mut task = server.invalidate_under(&batch.paths).unwrap();
            task.wait(LONG).unwrap().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let hero = load("hero").unwrap();
    assert_eq!(hero.handle.0, "hero + nothing");
    std::fs::write(root.join("hero.more"), "hat").unwrap();
    until(&|| load("hero").unwrap().handle.0 == "hero + hat");
    assert!(hero.is_stale(server.revision()));

    // Only the folder is reported, not the file in it.
    load("sub/x").unwrap();
    std::fs::rename(root.join("sub"), root.join("gone")).unwrap();
    until(&|| load("sub/x").is_err());
    std::fs::rename(root.join("gone"), root.join("sub")).unwrap();
    assert_eq!(load("sub/x").unwrap().handle.0, "old + nothing");
}
