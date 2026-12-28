//! What was made before, by what it was made of.
use crate::source::hash;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Goes up when the cache or what goes into a key changes.
const VERSION: u32 = 1;

/// A result, and all that it depends on.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Entry {
    /// Of the processor, its version and settings, and the target.
    pub key: String,
    /// What was read, with the hash of what was in it. None wasn't there.
    pub inputs: BTreeMap<String, Option<String>>,
    pub outputs: Vec<Output>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub absorbed: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Output {
    pub path: String,
    /// The hash of its content.
    pub sum: String,
    pub bytes: u64,
}

#[derive(Default, Deserialize, Serialize)]
struct Index {
    version: u32,
    /// Hashes of files that have not changed since: by path, with the stamp
    /// that the file had.
    known: BTreeMap<String, (u64, String)>,
    /// By target and path.
    entries: BTreeMap<String, Entry>,
}

pub(crate) struct Cache {
    folder: PathBuf,
    index: Index,
}

impl Cache {
    /// Reads the cache in `folder`. A damaged one is an empty one.
    pub fn open(folder: PathBuf) -> Self {
        let index = fs::read(folder.join("index.json")).ok();
        let index = index.and_then(|text| serde_json::from_slice::<Index>(&text).ok());
        let index = index.filter(|index| index.version == VERSION);
        Self {
            folder,
            index: index.unwrap_or_default(),
        }
    }

    pub fn known(&self, path: &str, stamp: Option<u64>) -> Option<&str> {
        let (then, hash) = self.index.known.get(path)?;
        (Some(*then) == stamp).then_some(hash)
    }

    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.index.entries.get(name)
    }

    fn blob(&self, sum: &str) -> PathBuf {
        // Not all in one folder.
        let (first, rest) = sum.split_at(2.min(sum.len()));
        self.folder.join("made").join(first).join(rest)
    }

    /// Whether the results of `entry` are there, without looking into them.
    pub fn has(&self, entry: &Entry) -> bool {
        entry.outputs.iter().all(|o| {
            let about = fs::metadata(self.blob(&o.sum));
            about.is_ok_and(|about| about.len() == o.bytes)
        })
    }

    /// A result, or none if it is gone or damaged. A damaged one is removed.
    pub fn read(&self, sum: &str) -> Option<Vec<u8>> {
        let path = self.blob(sum);
        let content = fs::read(&path).ok()?;
        if hash(&content) != sum {
            let _ = fs::remove_file(&path);
            return None;
        }
        Some(content)
    }

    pub fn keep(&self, content: &[u8]) -> Result<String, String> {
        let sum = hash(content);
        let path = self.blob(&sum);
        if fs::metadata(&path).is_ok_and(|about| about.len() == content.len() as u64) {
            return Ok(sum);
        }
        write(&path, content)?;
        Ok(sum)
    }

    /// Writes the index with `entries`, and removes results that it no longer
    /// names. Entries for other targets stay.
    pub fn save(
        &mut self,
        prefix: &str,
        entries: BTreeMap<String, Entry>,
        known: BTreeMap<String, (u64, String)>,
    ) -> Result<(), String> {
        self.index.version = VERSION;
        self.index.known = known;
        self.index
            .entries
            .retain(|name, _| !name.starts_with(prefix));
        self.index.entries.extend(entries);
        let text = serde_json::to_vec(&self.index).map_err(|e| e.to_string())?;
        write(&self.folder.join("index.json"), &text)?;
        self.forget_unused();
        Ok(())
    }

    fn forget_unused(&self) {
        let outputs = self.index.entries.values().flat_map(|e| &e.outputs);
        let used: BTreeSet<PathBuf> = outputs.map(|o| self.blob(&o.sum)).collect();
        let list = |folder: &Path| {
            let all = fs::read_dir(folder).into_iter().flatten().flatten();
            all.map(|e| e.path()).collect::<Vec<_>>()
        };
        for folder in list(&self.folder.join("made")) {
            let all = list(&folder);
            // It is only a cache: what can't be removed stays.
            for old in all.iter().filter(|path| !used.contains(*path)) {
                let _ = fs::remove_file(old);
            }
            let _ = fs::remove_dir(&folder);
        }
    }
}

/// Writes a file so that nobody ever sees half of it.
pub(crate) fn write(path: &Path, content: &[u8]) -> Result<(), String> {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let wrong = |e: std::io::Error| format!("{}: {e}", path.display());
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder).map_err(wrong)?;
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let name = format!(".cooking-{}-{number}", std::process::id());
    let draft = folder.join(name);
    let done = fs::write(&draft, content).and_then(|()| fs::rename(&draft, path));
    done.map_err(|e| {
        let _ = fs::remove_file(&draft);
        wrong(e)
    })
}
