//! Files of the asset folder that are being edited: what an editor has not
//! saved yet, which this process then reads in place of the file. So the
//! scene that is being edited, and the game that is tried out in the editor,
//! show a file as it is and not as it was.
//!
//! Every [`FileSource`](crate::FileSource) knows about drafts. A game has none.
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

struct Draft {
    content: Arc<[u8]>,
    version: u64,
}

static DRAFTS: LazyLock<RwLock<HashMap<PathBuf, Draft>>> = LazyLock::new(Default::default);
/// Goes up when a draft comes, changes or goes.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// One path for every way to name `file`: a game may well have its assets at
/// `game/../assets`, and folders may be links.
pub(crate) fn key(file: &Path) -> PathBuf {
    if let Ok(real) = file.canonicalize() {
        return real;
    }
    let file = std::path::absolute(file).unwrap_or_else(|_| file.to_owned());
    let mut key = PathBuf::new();
    for part in file.components() {
        match part {
            Component::ParentDir => _ = key.pop(),
            part => key.push(part),
        }
    }
    // One that is not there yet, in a folder that is.
    match (key.parent().map(Path::canonicalize), key.file_name()) {
        (Some(Ok(folder)), Some(name)) => folder.join(name),
        _ => key,
    }
}

/// Sets what is read in place of `file`; `None` for the file itself again.
pub fn set(file: &Path, content: Option<Vec<u8>>) {
    let mut drafts = DRAFTS.write().unwrap_or_else(|e| e.into_inner());
    let version = CHANGES.load(Ordering::Relaxed) + 1;
    let changed = match content {
        Some(content) => {
            let content = content.into();
            drafts.insert(key(file), Draft { content, version });
            true
        }
        None => drafts.remove(&key(file)).is_some(),
    };
    if changed {
        CHANGES.store(version, Ordering::Release);
    }
}

/// How often drafts have changed; whoever read a file earlier than that
/// looks again.
pub(crate) fn changes() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

/// Which draft of `file` there is.
pub(crate) fn version(file: &Path) -> Option<u64> {
    find(file, |draft| draft.version)
}

/// The draft of `file`.
pub(crate) fn get(file: &Path) -> Option<Arc<[u8]>> {
    find(file, |draft| draft.content.clone())
}

fn find<T>(file: &Path, what: impl Fn(&Draft) -> T) -> Option<T> {
    // In a game there never is one.
    if changes() == 0 {
        return None;
    }
    let drafts = DRAFTS.read().unwrap_or_else(|e| e.into_inner());
    if drafts.is_empty() {
        return None;
    }
    drafts.get(&key(file)).map(what)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AssetPath, AssetSource, FileSource};

    #[test]
    fn a_draft_is_read_in_place_of_its_file() {
        let dir = std::env::temp_dir().join(format!("quasar-drafts-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("game")).unwrap();
        let file = dir.join("a.json");
        std::fs::write(&file, "saved").unwrap();
        let (source, path) = (
            FileSource::new(&dir).unwrap(),
            AssetPath::parse("a.json").unwrap(),
        );
        let saved = source.stamp(&path);
        set(&file, Some(b"draft".to_vec()));
        assert_eq!(source.read(&path).unwrap(), b"draft");
        assert_ne!(source.stamp(&path), saved);
        set(&dir.join("game/../a.json"), None);
        assert_eq!(source.read(&path).unwrap(), b"saved");
        assert_eq!(source.stamp(&path), saved);
        // One that was never saved.
        let new = AssetPath::parse("new.json").unwrap();
        assert!(!source.exists(&new));
        set(&dir.join("new.json"), Some(b"new".to_vec()));
        assert_eq!(source.read(&new).unwrap(), b"new");
        assert!(source.exists(&new));
        set(&dir.join("new.json"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
