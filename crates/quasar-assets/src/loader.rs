use crate::{AssetCopy, AssetError, AssetErrorKind, AssetPath, AssetServer, CopyResult};
use std::{cell::RefCell, collections::BTreeSet, ops::Deref};

/// Raw bytes loaded through a mount. Useful for small embedded assets and as a
/// baseline loader; games normally add format-specific typed loaders.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Bytes {
    bytes: Vec<u8>,
}
impl Bytes {
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            bytes: bytes.into(),
        }
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }
    pub fn into_vec(self) -> Vec<u8> {
        self.bytes
    }
    pub fn len(&self) -> usize {
        self.bytes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}
impl Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &Self::Target {
        &self.bytes
    }
}
impl AsRef<[u8]> for Bytes {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}
impl Asset for Bytes {
    fn memory_size(&self) -> usize {
        self.bytes.len()
    }
}

/// Loader for [`Bytes`].
#[derive(Clone, Copy, Debug, Default)]
pub struct BytesLoader;
impl AssetLoader for BytesLoader {
    type Asset = Bytes;
    fn load(&self, context: &LoadContext<'_>) -> Result<Self::Asset, AssetError> {
        Ok(Bytes::new(context.bytes().to_vec()))
    }
}

/// A loaded value suitable for the asset cache.
///
/// Implementations keep dependency discovery cheap; the server calls
/// [`Self::dependencies`] once after loading. `schema_version` lets a loader
/// reject incompatible on-disk data and is compared with
/// [`AssetLoader::schema_version`].
pub trait Asset: Send + Sync + 'static {
    fn dependencies(&self) -> Vec<AssetPath> {
        Vec::new()
    }
    fn schema_version(&self) -> u32 {
        1
    }
    /// Approximate retained memory. The server also accounts for source bytes;
    /// zero means "use the source size".
    fn memory_size(&self) -> usize {
        0
    }
}

/// A path a loader looked at, found or not: an asset made without an
/// optional file has to be made again once a pack brings one.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct Watched {
    pub path: AssetPath,
    /// It read every layer's copy, not only the highest.
    pub all: bool,
}

/// Context passed to a typed loader.
pub struct LoadContext<'a> {
    path: &'a AssetPath,
    bytes: &'a [u8],
    source: &'a str,
    schema_version: u32,
    server: Option<&'a AssetServer>,
    reads: RefCell<BTreeSet<AssetPath>>,
    watched: RefCell<BTreeSet<Watched>>,
}
impl<'a> LoadContext<'a> {
    pub(crate) fn new(
        path: &'a AssetPath,
        bytes: &'a [u8],
        source: &'a str,
        schema_version: u32,
    ) -> Self {
        Self {
            path,
            bytes,
            source,
            schema_version,
            server: None,
            reads: Default::default(),
            watched: Default::default(),
        }
    }
    pub(crate) fn with_server(mut self, server: &'a AssetServer) -> Self {
        self.server = Some(server);
        self
    }
    /// Read through mounted sources and automatically register successful dependency reads.
    pub fn read_relative(
        &self,
        relative: &str,
        max_bytes: usize,
    ) -> Result<(AssetPath, Vec<u8>), AssetError> {
        let path = self.path.resolve_relative(relative)?;
        let server = self.server()?;
        self.watch(&path, false);
        let bytes = server.read_limited(&path, max_bytes)?;
        self.reads.borrow_mut().insert(path.clone());
        Ok((path, bytes))
    }
    /// Every layer's copy of this asset, lowest layer first, for files that
    /// are merged across packs instead of replaced ([`bytes`](Self::bytes)
    /// is the last one). A remount that changes any copy reloads the asset.
    /// `max_bytes` is the limit of each copy.
    pub fn copies(&self, max_bytes: usize) -> Result<Vec<AssetCopy>, AssetError> {
        let server = self.server()?;
        self.watch(self.path, true);
        server.read_all_limited(self.path, max_bytes)
    }
    /// [`copies`](Self::copies) that goes on when one can't be read: see
    /// [`AssetServer::read_each`]. If the highest copy can't be read, the
    /// asset still fails before its loader runs, unless the loader
    /// [reads the copies itself](AssetLoader::reads_copies).
    pub fn each_copy(&self, max_bytes: usize) -> Result<Vec<CopyResult>, AssetError> {
        let server = self.server()?;
        self.watch(self.path, true);
        server.read_each(self.path, max_bytes)
    }
    /// Like [`copies`](Self::copies), for a dependency next to this asset.
    /// Empty if no layer has it.
    pub fn copies_relative(
        &self,
        relative: &str,
        max_bytes: usize,
    ) -> Result<(AssetPath, Vec<AssetCopy>), AssetError> {
        let path = self.path.resolve_relative(relative)?;
        let server = self.server()?;
        self.watch(&path, true);
        let copies = server.read_all_limited(&path, max_bytes)?;
        if !copies.is_empty() && path != *self.path {
            self.reads.borrow_mut().insert(path.clone());
        }
        Ok((path, copies))
    }
    /// Like [`each_copy`](Self::each_copy), for a dependency next to this
    /// asset. Empty if no layer has it.
    pub fn each_copy_relative(
        &self,
        relative: &str,
        max_bytes: usize,
    ) -> Result<(AssetPath, Vec<CopyResult>), AssetError> {
        let path = self.path.resolve_relative(relative)?;
        let server = self.server()?;
        self.watch(&path, true);
        let copies = server.read_each(&path, max_bytes)?;
        if !copies.is_empty() && path != *self.path {
            self.reads.borrow_mut().insert(path.clone());
        }
        Ok((path, copies))
    }
    fn server(&self) -> Result<&'a AssetServer, AssetError> {
        self.server.ok_or_else(|| {
            AssetError::new(
                AssetErrorKind::Configuration,
                "dependency resolver is unavailable",
            )
        })
    }
    fn watch(&self, path: &AssetPath, all: bool) {
        let path = path.clone();
        self.watched.borrow_mut().insert(Watched { path, all });
    }
    pub(crate) fn take_watched(&self) -> Vec<Watched> {
        self.watched.take().into_iter().collect()
    }
    pub(crate) fn read_dependencies(&self) -> Vec<AssetPath> {
        self.reads.borrow().iter().cloned().collect()
    }
    pub fn path(&self) -> &AssetPath {
        self.path
    }
    pub fn bytes(&self) -> &[u8] {
        self.bytes
    }
    pub fn source(&self) -> &str {
        self.source
    }
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }
    /// Loaders that read a version field from serialized data should call this
    /// with the found value. It produces a normal [`AssetErrorKind::Schema`]
    /// error with the asset path attached.
    pub fn require_schema_version(&self, found: u32) -> Result<(), AssetError> {
        if found == self.schema_version {
            Ok(())
        } else {
            Err(AssetError::at(
                AssetErrorKind::Schema,
                self.path,
                format!(
                    "schema version {found} does not match loader version {}",
                    self.schema_version
                ),
            ))
        }
    }
}

/// Typed synchronous loader. Registration is explicit; the server never guesses
/// a decoder from a file extension.
pub trait AssetLoader: Send + Sync + 'static {
    type Asset: Asset;
    /// Version of the format this loader implements. The loaded asset's
    /// [`Asset::schema_version`] must match.
    fn schema_version(&self) -> u32 {
        1
    }
    fn max_source_bytes(&self) -> usize {
        usize::MAX
    }
    /// True for a loader that merges all layers' copies and gets them itself,
    /// with [`LoadContext::each_copy`] or [`LoadContext::copies`]. The
    /// highest copy is then not read before, so it may be broken, and
    /// [`LoadContext::bytes`] is empty.
    /// [`max_source_bytes`](Self::max_source_bytes) doesn't apply, and the
    /// cache only knows the size from [`Asset::memory_size`].
    fn reads_copies(&self) -> bool {
        false
    }
    fn load(&self, context: &LoadContext<'_>) -> Result<Self::Asset, AssetError>;
}

pub(crate) struct ErasedAsset {
    pub value: std::sync::Arc<dyn std::any::Any + Send + Sync>,
    pub dependencies: Vec<AssetPath>,
    pub schema_version: u32,
    pub memory_size: usize,
}

pub(crate) trait ErasedLoader: Send + Sync {
    fn load(&self, context: &LoadContext<'_>) -> Result<ErasedAsset, AssetError>;
    fn schema_version(&self) -> u32;
    fn max_source_bytes(&self) -> usize;
    fn reads_copies(&self) -> bool;
}

impl<L: AssetLoader> ErasedLoader for L {
    fn load(&self, context: &LoadContext<'_>) -> Result<ErasedAsset, AssetError> {
        let asset = AssetLoader::load(self, context)?;
        let schema_version = asset.schema_version();
        let dependencies = asset.dependencies();
        let memory_size = asset.memory_size();
        Ok(ErasedAsset {
            value: std::sync::Arc::new(asset),
            dependencies,
            schema_version,
            memory_size,
        })
    }
    fn schema_version(&self) -> u32 {
        AssetLoader::schema_version(self)
    }
    fn max_source_bytes(&self) -> usize {
        AssetLoader::max_source_bytes(self)
    }
    fn reads_copies(&self) -> bool {
        AssetLoader::reads_copies(self)
    }
}
