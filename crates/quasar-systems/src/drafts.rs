//! Files of the asset folder that are being edited: what an editor has not
//! saved yet, which this process then reads in place of the file. So the
//! scene that is being edited, and the game that is tried out in the editor,
//! show a tile map as it is and not as it was.
//!
//! Tile maps, sprite sheets, particle effects and the other text files that
//! the systems of this crate read know about drafts. A game has none.
use std::collections::HashMap;
use std::io::Result;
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
/// `game/../assets`.
fn key(file: &Path) -> PathBuf {
    let file = std::path::absolute(file).unwrap_or_else(|_| file.to_owned());
    let mut key = PathBuf::new();
    for part in file.components() {
        match part {
            Component::ParentDir => _ = key.pop(),
            part => key.push(part),
        }
    }
    key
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

/// Which draft of `file` there is; 0 for none.
#[cfg_attr(not(feature = "tilemap"), allow(dead_code))]
pub(crate) fn version(file: &Path) -> u64 {
    if changes() == 0 {
        return 0;
    }
    let drafts = DRAFTS.read().unwrap_or_else(|e| e.into_inner());
    drafts.get(&key(file)).map_or(0, |d| d.version)
}

/// The draft of `file`.
pub(crate) fn get(file: &Path) -> Option<Arc<[u8]>> {
    if changes() == 0 {
        return None;
    }
    let drafts = DRAFTS.read().unwrap_or_else(|e| e.into_inner());
    drafts.get(&key(file)).map(|d| d.content.clone())
}

/// What `file` holds: its draft, or what is on the disk.
#[allow(dead_code)]
pub(crate) fn read_to_string(file: &Path) -> Result<String> {
    match get(file) {
        Some(draft) => Ok(String::from_utf8_lossy(&draft).into_owned()),
        None => std::fs::read_to_string(file),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_read_in_place_of_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.json");
        std::fs::write(&file, "saved").unwrap();
        set(&file, Some(b"draft".to_vec()));
        let other = dir.path().join("game/../a.json");
        assert_eq!(read_to_string(&other).unwrap(), "draft");
        assert!(version(&other) > 0);
        set(&other, None);
        assert_eq!(read_to_string(&file).unwrap(), "saved");
        assert_eq!(version(&file), 0);
    }
}
