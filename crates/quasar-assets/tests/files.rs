//! One handle on all files of a game, and what is made of them.
use quasar_assets::{
    AssetCache, AssetFiles, FileSource, Layer, LayeredSource, MemorySource, ReadAhead,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("quasar-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The text of a file with that of the files it names.
fn whole(files: &AssetFiles, path: &str) -> Result<String, String> {
    let text = files.read_text(path).map_err(|e| e.to_string())?;
    let mut out = String::new();
    for word in text.split(' ') {
        match word.strip_prefix('@') {
            Some(other) => out += &whole(files, other)?,
            None => out += word,
        }
    }
    Ok(out)
}

#[test]
fn everything_a_file_was_made_of_counts() {
    let dir = Dir::new("counts");
    dir.write("a.txt", "one @sub/b.txt");
    let files = AssetFiles::folder(&*dir.0);
    let mut cache = AssetCache::default();
    let first = cache.get(&files, "a.txt", whole);
    assert!(first.is_new && first.content.is_err());
    let revision = first.revision;
    // It is not looked at all the time.
    dir.write("sub/b.txt", "two");
    assert!(!cache.get(&files, "a.txt", whole).is_new);
    std::thread::sleep(Duration::from_millis(1010));
    let found = cache.get(&files, "a.txt", whole);
    assert_eq!(found.content.as_deref(), Ok("onetwo"));
    assert_ne!(found.revision, revision);
    dir.write("sub/b.txt", "three");
    std::thread::sleep(Duration::from_millis(1010));
    assert_eq!(
        cache.get(&files, "a.txt", whole).content.as_deref(),
        Ok("onethree")
    );
    // Nothing changed, nothing is read.
    std::thread::sleep(Duration::from_millis(1010));
    assert!(!cache.get(&files, "a.txt", whole).is_new);
}

#[test]
fn a_pack_goes_on_top_while_the_game_runs() {
    let dir = Dir::new("pack");
    dir.write("a.txt", "plain");
    dir.write("b.txt", "same");
    let files = AssetFiles::folder(&*dir.0);
    let clone = files.clone();
    let mut cache = AssetCache::lasting();
    assert_eq!(
        cache.get(&clone, "a.txt", whole).content.as_deref(),
        Ok("plain")
    );

    let mut pack = MemorySource::new("pack");
    pack.insert("a.txt", "mossy").unwrap();
    let mut stack = LayeredSource::new("game");
    stack.push("base", files.source());
    stack.push_layer(Layer::new("pack", Arc::new(pack)));
    files.set(Arc::new(stack));
    assert_eq!(
        cache.get(&clone, "a.txt", whole).content.as_deref(),
        Ok("mossy")
    );
    assert_eq!(clone.read_text("b.txt").unwrap(), "same");
    assert_eq!(clone.list("", false).unwrap().len(), 2);
    // A tool writes new files to the folder, and can't change the pack.
    assert_eq!(clone.disk_path("new.txt"), Some(dir.0.join("new.txt")));
    assert_eq!(clone.disk_path("a.txt"), None);
}

#[test]
fn folders_come_later_and_nothing_leads_out_of_them() {
    let dir = Dir::new("later");
    dir.write("secret.txt", "no");
    let files = AssetFiles::folder(dir.0.join("assets"));
    assert!(files.read("a.txt").is_err() && files.list("", true).unwrap().is_empty());
    dir.write("assets/a.txt", "yes");
    assert_eq!(files.read_text("a.txt").unwrap(), "yes");
    assert!(files.read("../secret.txt").is_err());
    assert!(
        files
            .read(dir.0.join("secret.txt").to_str().unwrap())
            .is_err()
    );
    // The same folder is the same files.
    assert_eq!(files, AssetFiles::folder(dir.0.join("assets/../assets")));
    let opened = AssetFiles::new(Arc::new(FileSource::new(&dir.0).unwrap()));
    assert_ne!(files, opened);
}

#[test]
fn what_was_read_ahead_is_handed_over_once() {
    let dir = Dir::new("ahead");
    dir.write("a.txt", "one");
    let files = AssetFiles::folder(&*dir.0);
    let ahead = ReadAhead::new(1);
    let read = |files: &AssetFiles, path: &str| files.read_text(path).ok();
    ahead.read(&files, "missing.txt", read);
    assert!(ahead.take(&files, "missing.txt").is_none());
    ahead.read(&files, "a.txt", read);
    ahead.read(&files, "a.txt", |_, _| panic!("it is here"));
    assert_eq!(ahead.take(&files, "a.txt").as_deref(), Some("one"));
    assert!(ahead.take(&files, "a.txt").is_none());
    ahead.read(&files, "a.txt", read);
    dir.write("a.txt", "changed");
    assert!(ahead.take(&files, "a.txt").is_none());
}

#[test]
fn a_pack_from_elsewhere_is_a_folder_like_any_other() {
    let (dir, other) = (Dir::new("game"), Dir::new("elsewhere"));
    dir.write("packs/base/data/a.txt", "base");
    other.write("data/a.txt", "mine");
    let files = AssetFiles::folder(&*dir.0);
    let mine = Arc::new(FileSource::new(&other.0).unwrap());
    files.add_folder("packs/mine", mine).unwrap();
    let names = |found: Vec<quasar_assets::AssetPath>| -> Vec<String> {
        found.iter().map(ToString::to_string).collect()
    };
    let packs = names(files.folders("packs").unwrap());
    assert_eq!(packs, ["packs/base", "packs/mine"]);
    assert_eq!(names(files.folders("").unwrap()), ["packs"]);
    assert_eq!(files.read_text("packs/mine/data/a.txt").unwrap(), "mine");
    assert_eq!(files.list("packs", true).unwrap().len(), 2);
    assert_eq!(files.list("packs/mine/data", false).unwrap().len(), 1);
    assert!(files.list("packs", false).unwrap().is_empty());
}

#[test]
fn what_is_made_of_cached_things_follows_them() {
    let dir = Dir::new("nested");
    dir.write("kinds.txt", "oak");
    let files = AssetFiles::folder(&*dir.0);
    let mut kinds = AssetCache::default();
    let read = |files: &AssetFiles, path: &str| files.read_text(path).map_err(|e| e.to_string());
    kinds.get(&files, "kinds.txt", read);
    // Nothing is read here, but it was used.
    let ((), mut seen) = files.watch(|files| {
        assert!(!kinds.get(files, "kinds.txt", read).is_new);
    });
    assert!(seen.is_current(&files));
    dir.write("kinds.txt", "birch");
    assert!(!seen.is_current(&files));
    seen.renew(&files);
    assert!(seen.is_current(&files));
}
