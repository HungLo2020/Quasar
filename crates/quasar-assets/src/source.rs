use crate::{AssetError, AssetErrorKind, AssetPath, LayeredSource, drafts};
use std::{
    collections::BTreeMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Read-only byte source for one mount.
///
/// Implementations must treat [`AssetPath`] as relative and must not accept
/// paths outside their own root. Errors should retain enough context to identify
/// the failing file.
pub trait AssetSource: Send + Sync {
    fn name(&self) -> &str;
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError>;
    /// Read with a caller budget. Custom sources may override to enforce it before allocation.
    fn read_limited(&self, path: &AssetPath, max_bytes: usize) -> Result<Vec<u8>, AssetError> {
        let bytes = self.read(path)?;
        if bytes.len() > max_bytes {
            return Err(AssetError::at(
                AssetErrorKind::Budget,
                path,
                "dependency exceeds read budget",
            ));
        }
        Ok(bytes)
    }
    fn exists(&self, path: &AssetPath) -> bool {
        self.read(path).is_ok()
    }
    /// The files in `folder` (`None`: the whole source), with those of its
    /// sub-folders if `recursive`. Paths are relative to the source, sorted
    /// and without doubles. A folder that isn't there has no files. Sources
    /// that can't tell return [`AssetErrorKind::Unsupported`], as this
    /// default does.
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        let _ = (folder, recursive);
        Err(AssetError::new(
            AssetErrorKind::Unsupported,
            format!("source {} can't list its files", self.name()),
        ))
    }
    /// The folders right in `folder`, sorted. A source that knows its folders
    /// need not go through its files, as this default does.
    fn folders(&self, folder: Option<&AssetPath>) -> Result<Vec<AssetPath>, AssetError> {
        let mut found: Vec<_> = self
            .list(folder, true)?
            .iter()
            .filter_map(|file| {
                let rest = match folder {
                    Some(folder) => file.strip_prefix(folder)?,
                    None => file.as_str(),
                };
                let (name, _) = rest.split_once('/')?;
                match folder {
                    Some(folder) => folder.join(name).ok(),
                    None => AssetPath::parse(name).ok(),
                }
            })
            .collect();
        found.sort();
        found.dedup();
        Ok(found)
    }
    /// The stack behind this source, if it is one. A source that wraps
    /// another should pass this on, so that all copies of a path can be read
    /// and a remount can tell what changed.
    fn as_layers(&self) -> Option<&LayeredSource> {
        None
    }
    /// A number that is another one when the file is: none if it isn't
    /// there. Sources whose files never change need not say more than this
    /// default does.
    fn stamp(&self, path: &AssetPath) -> Option<u64> {
        self.exists(path).then_some(0)
    }
    /// Where `path` is on the disk, or would be if it isn't there yet, for
    /// tools that change files. Archives and memory return `None`.
    fn disk_path(&self, path: &AssetPath) -> Option<PathBuf> {
        let _ = path;
        None
    }
    /// Optional filesystem root for the `hot-reload` watcher. Memory and
    /// archive sources return `None`.
    fn watch_root(&self) -> Option<&Path> {
        None
    }
}

/// Those of `paths` that are in `folder`, for sources with a sorted index.
pub(crate) fn in_folder<'a>(
    paths: impl Iterator<Item = &'a AssetPath>,
    folder: Option<&AssetPath>,
    recursive: bool,
) -> Vec<AssetPath> {
    let inside = |path: &&AssetPath| {
        let rest = match folder {
            Some(folder) => path.strip_prefix(folder),
            None => Some(path.as_str()),
        };
        rest.is_some_and(|rest| !rest.is_empty() && (recursive || !rest.contains('/')))
    };
    paths.filter(inside).cloned().collect()
}

/// Filesystem source rooted at a canonical directory.
#[derive(Clone, Debug)]
pub struct FileSource {
    root: PathBuf,
    name: String,
    max_file_bytes: usize,
}
impl FileSource {
    /// Canonicalizes `root` so symlinks cannot escape it later.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, AssetError> {
        let root = fs::canonicalize(root.as_ref()).map_err(|error| {
            AssetError::new(
                AssetErrorKind::Io,
                format!("open asset root {}: {error}", root.as_ref().display()),
            )
        })?;
        if !root.is_dir() {
            return Err(AssetError::new(
                AssetErrorKind::Io,
                format!("asset root {} is not a directory", root.display()),
            ));
        }
        Ok(Self {
            name: root.display().to_string(),
            root,
            max_file_bytes: 256 * 1024 * 1024,
        })
    }
    pub fn with_max_file_bytes(mut self, bytes: usize) -> Self {
        self.max_file_bytes = bytes;
        self
    }
    /// Adds the files of one directory. `above` holds the real paths of it
    /// and the directories it was reached through.
    fn list_directory(
        &self,
        folder: Option<&AssetPath>,
        above: &mut Vec<PathBuf>,
        recursive: bool,
        out: &mut Vec<AssetPath>,
    ) -> io::Result<()> {
        let directory = above.last().expect("the directory itself").clone();
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            // A name that is no asset path can't be read either.
            let name = entry.file_name();
            let path = name.to_str().and_then(|name| match folder {
                Some(folder) => folder.join(name).ok(),
                None => AssetPath::parse(name).ok(),
            });
            let Some(path) = path else {
                continue;
            };
            let mut kind = entry.file_type()?;
            let mut real = directory.join(&name);
            if kind.is_symlink() {
                // As when reading: links may not lead out of the root. Nor
                // may they lead back to where we came from.
                let Ok(target) = fs::canonicalize(&real) else {
                    continue;
                };
                if !target.starts_with(&self.root) || above.contains(&target) {
                    continue;
                }
                kind = fs::metadata(&target)?.file_type();
                real = target;
            }
            if kind.is_file() {
                out.push(path);
            } else if kind.is_dir() && recursive {
                above.push(real);
                let result = self.list_directory(Some(&path), above, recursive, out);
                above.pop();
                result?;
            }
        }
        Ok(())
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Mounts a directory such as
    /// `paths.app.join("assets")` or `CARGO_MANIFEST_DIR/assets`.
    pub fn from_directory(root: impl AsRef<Path>) -> Result<Self, AssetError> {
        Self::new(root)
    }
    /// `relative` in the `app` folder of a finished game, or else in the root.
    #[cfg(feature = "storage")]
    pub fn from_game_paths(
        paths: &quasar_storage::GamePaths,
        relative: impl AsRef<Path>,
    ) -> Result<Self, AssetError> {
        let relative = relative.as_ref();
        let packaged = paths.app.join(relative);
        Self::new(if packaged.is_dir() {
            packaged
        } else {
            paths.root.join(relative)
        })
    }
}
impl AssetSource for FileSource {
    fn name(&self) -> &str {
        &self.name
    }
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        self.read_limited(path, self.max_file_bytes)
    }
    fn read_limited(&self, path: &AssetPath, max_bytes: usize) -> Result<Vec<u8>, AssetError> {
        use std::io::Read;
        let max_bytes = max_bytes.min(self.max_file_bytes);
        let joined = self.root.join(path.to_path_buf());
        if let Some(draft) = drafts::get(&joined) {
            return Ok(draft.to_vec());
        }
        let canonical = fs::canonicalize(&joined).map_err(|error| {
            let kind = match error.kind() {
                std::io::ErrorKind::NotFound => AssetErrorKind::NotFound,
                _ => AssetErrorKind::Io,
            };
            AssetError::at(kind, path, error.to_string())
        })?;
        if !canonical.starts_with(&self.root) {
            return Err(AssetError::at(
                AssetErrorKind::InvalidPath,
                path,
                "asset escapes its mount root",
            ));
        }
        let metadata = fs::metadata(&canonical)
            .map_err(|error| AssetError::at(AssetErrorKind::Io, path, error.to_string()))?;
        if !metadata.is_file() {
            return Err(AssetError::at(
                AssetErrorKind::NotFound,
                path,
                "asset is not a regular file",
            ));
        }
        if metadata.len() > max_bytes as u64 {
            return Err(AssetError::at(
                AssetErrorKind::Budget,
                path,
                format!(
                    "file is {} bytes; source limit is {} bytes",
                    metadata.len(),
                    max_bytes
                ),
            ));
        }
        let file = fs::File::open(&canonical)
            .map_err(|error| AssetError::at(AssetErrorKind::Io, path, error.to_string()))?;
        let mut bytes = Vec::with_capacity((metadata.len() as usize).min(max_bytes));
        file.take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|error| AssetError::at(AssetErrorKind::Io, path, error.to_string()))?;
        if bytes.len() > max_bytes {
            return Err(AssetError::at(
                AssetErrorKind::Budget,
                path,
                "asset grew beyond read budget",
            ));
        }
        Ok(bytes)
    }
    fn exists(&self, path: &AssetPath) -> bool {
        let joined = self.root.join(path.to_path_buf());
        if drafts::version(&joined).is_some() {
            return true;
        }
        let Ok(joined) = fs::canonicalize(joined) else {
            return false;
        };
        joined.starts_with(&self.root) && joined.is_file()
    }
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        let directory = match folder {
            Some(folder) => fs::canonicalize(self.root.join(folder.to_path_buf())),
            None => Ok(self.root.clone()),
        };
        let Ok(directory) = directory else {
            return Ok(Vec::new());
        };
        if !directory.starts_with(&self.root) || !directory.is_dir() {
            return Ok(Vec::new());
        }
        let mut paths = Vec::new();
        self.list_directory(folder, &mut vec![directory], recursive, &mut paths)
            .map_err(|error| {
                let shown = folder.map_or("", AssetPath::as_str);
                let message = format!("list \"{shown}\" in {}: {error}", self.name);
                AssetError::new(AssetErrorKind::Io, message)
            })?;
        paths.sort();
        Ok(paths)
    }
    fn folders(&self, folder: Option<&AssetPath>) -> Result<Vec<AssetPath>, AssetError> {
        let inside = folder.map_or_else(PathBuf::new, AssetPath::to_path_buf);
        let Ok(entries) = fs::read_dir(self.root.join(inside)) else {
            return Ok(Vec::new());
        };
        let mut found: Vec<_> = entries
            .flatten()
            .filter_map(|entry| {
                // Not a link that leads out of the root.
                let real = fs::canonicalize(entry.path()).ok()?;
                let name = entry.file_name();
                let name = name.to_str()?;
                let path = match folder {
                    Some(folder) => folder.join(name),
                    None => AssetPath::parse(name),
                };
                let is_ours = real.is_dir() && real.starts_with(&self.root);
                path.ok().filter(|_| is_ours)
            })
            .collect();
        found.sort();
        Ok(found)
    }
    fn stamp(&self, path: &AssetPath) -> Option<u64> {
        let file = self.root.join(path.to_path_buf());
        let mut hasher = DefaultHasher::new();
        if let Some(draft) = drafts::version(&file) {
            ("draft", draft).hash(&mut hasher);
        } else {
            let data = fs::metadata(&file).ok().filter(fs::Metadata::is_file)?;
            (data.modified().ok(), data.len()).hash(&mut hasher);
        }
        Some(hasher.finish())
    }
    fn disk_path(&self, path: &AssetPath) -> Option<PathBuf> {
        Some(self.root.join(path.to_path_buf()))
    }
    fn watch_root(&self) -> Option<&Path> {
        Some(&self.root)
    }
}

/// The files of a source, as if they were in a folder: a pack from anywhere on
/// the disk that a game finds in its `packs/mine`.
pub struct InFolder {
    folder: AssetPath,
    source: SharedSource,
}
impl InFolder {
    pub fn new(folder: impl AsRef<str>, source: Arc<dyn AssetSource>) -> Result<Self, AssetError> {
        let folder = AssetPath::parse(folder)?;
        Ok(Self { folder, source })
    }
    fn inner(&self, path: &AssetPath) -> Option<AssetPath> {
        AssetPath::parse(path.strip_prefix(&self.folder)?).ok()
    }
    fn inner_or_missing(&self, path: &AssetPath) -> Result<AssetPath, AssetError> {
        let missing = || AssetError::at(AssetErrorKind::NotFound, path, "not in this folder");
        self.inner(path).ok_or_else(missing)
    }
}
impl AssetSource for InFolder {
    fn name(&self) -> &str {
        self.source.name()
    }
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        self.source.read(&self.inner_or_missing(path)?)
    }
    fn read_limited(&self, path: &AssetPath, max_bytes: usize) -> Result<Vec<u8>, AssetError> {
        let path = self.inner_or_missing(path)?;
        self.source.read_limited(&path, max_bytes)
    }
    fn exists(&self, path: &AssetPath) -> bool {
        self.inner(path).is_some_and(|p| self.source.exists(&p))
    }
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        let below = folder.and_then(|f| f.strip_prefix(&self.folder));
        let found = match below {
            Some("") => self.source.list(None, recursive)?,
            Some(below) => {
                let below = AssetPath::parse(below)?;
                self.source.list(Some(&below), recursive)?
            }
            // Asked for a folder that this one is in.
            None if recursive && folder.is_none_or(|f| self.folder.starts_with(f)) => {
                self.source.list(None, true)?
            }
            None => return Ok(Vec::new()),
        };
        found.iter().map(|path| self.folder.join(path)).collect()
    }
    fn stamp(&self, path: &AssetPath) -> Option<u64> {
        self.source.stamp(&self.inner(path)?)
    }
    fn disk_path(&self, path: &AssetPath) -> Option<PathBuf> {
        self.source.disk_path(&self.inner(path)?)
    }
    fn watch_root(&self) -> Option<&Path> {
        // Its paths are other ones.
        None
    }
}

/// In-memory source for tests, embedded assets and generated content.
#[derive(Clone, Debug, Default)]
pub struct MemorySource {
    name: String,
    files: BTreeMap<AssetPath, Vec<u8>>,
}
impl MemorySource {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            files: BTreeMap::new(),
        }
    }
    pub fn insert(
        &mut self,
        path: impl AsRef<str>,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<(), AssetError> {
        let path = AssetPath::parse(path)?;
        self.files.insert(path, bytes.into());
        Ok(())
    }
    pub fn remove(&mut self, path: &AssetPath) -> Option<Vec<u8>> {
        self.files.remove(path)
    }
    pub fn len(&self) -> usize {
        self.files.len()
    }
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}
impl AssetSource for MemorySource {
    fn name(&self) -> &str {
        &self.name
    }
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        self.files.get(path).cloned().ok_or_else(|| {
            AssetError::at(AssetErrorKind::NotFound, path, "memory asset is missing")
        })
    }
    fn read_limited(&self, path: &AssetPath, max_bytes: usize) -> Result<Vec<u8>, AssetError> {
        let bytes = self.files.get(path).ok_or_else(|| {
            AssetError::at(AssetErrorKind::NotFound, path, "memory asset is missing")
        })?;
        if bytes.len() > max_bytes {
            return Err(AssetError::at(
                AssetErrorKind::Budget,
                path,
                "dependency exceeds read budget",
            ));
        }
        Ok(bytes.clone())
    }
    fn exists(&self, path: &AssetPath) -> bool {
        self.files.contains_key(path)
    }
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        Ok(in_folder(self.files.keys(), folder, recursive))
    }
}

/// Type-erased source used by mounts.
pub(crate) type SharedSource = Arc<dyn AssetSource>;
