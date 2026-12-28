//! Remembers which files were read, and what was in them.
use quasar_assets::{AssetError, AssetPath, AssetSource};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

/// The name of some content: the same only for the same bytes.
pub(crate) fn hash(content: &[u8]) -> String {
    // Half of it is still far more than chance can hit.
    let digest = Sha256::digest(content);
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// Asked for with this in front, a path stands for the list of a folder.
pub(crate) const FOLDER: &str = "list:";

/// The hash of the names in a folder.
pub(crate) fn hash_list(list: &[AssetPath]) -> String {
    let names: Vec<&str> = list.iter().map(AssetPath::as_str).collect();
    hash(names.join("\n").as_bytes())
}

pub(crate) struct Recorder {
    inner: Arc<dyn AssetSource>,
    /// The hash of what was read, or none if nothing was there.
    seen: Mutex<BTreeMap<String, Option<String>>>,
}

impl Recorder {
    pub fn new(inner: Arc<dyn AssetSource>) -> Self {
        Self {
            inner,
            seen: Mutex::default(),
        }
    }

    pub fn seen(&self) -> BTreeMap<String, Option<String>> {
        let seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.clone()
    }

    fn note(&self, what: String, hash: Option<String>) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        seen.insert(what, hash);
    }
}

impl AssetSource for Recorder {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        let read = self.inner.read(path);
        self.note(path.to_string(), read.as_ref().ok().map(|b| hash(b)));
        read
    }
    fn read_limited(&self, path: &AssetPath, most: usize) -> Result<Vec<u8>, AssetError> {
        let read = self.inner.read_limited(path, most);
        self.note(path.to_string(), read.as_ref().ok().map(|b| hash(b)));
        read
    }
    fn exists(&self, path: &AssetPath) -> bool {
        self.read(path).is_ok()
    }
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        let list = self.inner.list(folder, recursive)?;
        let deep = if recursive { "**" } else { "*" };
        let folder = folder.map_or(String::new(), |f| format!("{f}/"));
        self.note(format!("{FOLDER}{folder}{deep}"), Some(hash_list(&list)));
        Ok(list)
    }
    fn stamp(&self, path: &AssetPath) -> Option<u64> {
        self.inner.stamp(path)
    }
}
