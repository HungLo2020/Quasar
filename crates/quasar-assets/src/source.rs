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

/// Why a file can't be read.
struct Refusal(AssetErrorKind, String);
impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        let kind = match error.kind() {
            io::ErrorKind::NotFound => AssetErrorKind::NotFound,
            _ => AssetErrorKind::Io,
        };
        Self(kind, error.to_string())
    }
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
    /// Opens a file that is there and in the root, with few questions to the
    /// system. `None` if only [`Self::resolve`] can tell whether it is.
    fn open_quickly(&self, file: &Path) -> io::Result<Option<(fs::File, fs::Metadata)>> {
        let metadata = fs::metadata(file)?;
        // Linux says where an open file really is, whatever links led there.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if metadata.is_file()
            && let Ok(open) = fs::File::open(file)
        {
            use std::os::fd::AsRawFd;
            let real = fs::read_link(format!("/proc/self/fd/{}", open.as_raw_fd()));
            if real.is_ok_and(|real| real.starts_with(&self.root)) {
                return Ok(Some((open, metadata)));
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let _ = metadata;
        Ok(None)
    }
    /// Where a file really is, after all links. It must be in the root.
    fn resolve(&self, file: &Path) -> Result<(PathBuf, fs::Metadata), Refusal> {
        let real = fs::canonicalize(file)?;
        if !real.starts_with(&self.root) {
            return Err(Refusal(
                AssetErrorKind::InvalidPath,
                "asset escapes its mount root".into(),
            ));
        }
        let metadata = fs::metadata(&real)?;
        if !metadata.is_file() {
            return Err(Refusal(
                AssetErrorKind::NotFound,
                "asset is not a regular file".into(),
            ));
        }
        Ok((real, metadata))
    }
    fn open(&self, file: &Path) -> Result<(fs::File, fs::Metadata), Refusal> {
        if let Some(open) = self.open_quickly(file)? {
            return Ok(open);
        }
        let (real, metadata) = self.resolve(file)?;
        Ok((fs::File::open(real)?, metadata))
    }
    /// What the system says about a file that can be read from here.
    fn metadata(&self, file: &Path) -> Option<fs::Metadata> {
        match self.open_quickly(file).ok()? {
            Some((_, metadata)) => Some(metadata),
            None => self.resolve(file).ok().map(|(_, metadata)| metadata),
        }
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
        let (file, metadata) = self
            .open(&joined)
            .map_err(|Refusal(kind, message)| AssetError::at(kind, path, message))?;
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
        drafts::version(&joined).is_some() || self.metadata(&joined).is_some()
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
        let directory = match folder {
            Some(folder) => fs::canonicalize(self.root.join(folder.to_path_buf())),
            None => Ok(self.root.clone()),
        };
        let inside = |real: &PathBuf| real.starts_with(&self.root);
        let Some(entries) = directory
            .ok()
            .filter(inside)
            .and_then(|directory| fs::read_dir(directory).ok())
        else {
            return Ok(Vec::new());
        };
        let mut found: Vec<_> = entries
            .flatten()
            .filter_map(|entry| {
                let kind = entry.file_type().ok()?;
                let is_ours = if kind.is_symlink() {
                    // Not one that leads out of the root.
                    let real = fs::canonicalize(entry.path()).ok()?;
                    inside(&real) && real.is_dir()
                } else {
                    kind.is_dir()
                };
                let name = entry.file_name();
                let name = name.to_str().filter(|_| is_ours)?;
                match folder {
                    Some(folder) => folder.join(name).ok(),
                    None => AssetPath::parse(name).ok(),
                }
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
            let data = self.metadata(&file)?;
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
