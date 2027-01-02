use crate::{
    AssetCopy, AssetError, AssetErrorKind, AssetLoader, AssetPath, AssetSource, CopyResult,
    ErasedLoader, LayeredSource, LoadContext, SharedSource,
    layers::{Found, copies},
    loader::Watched,
};
#[cfg(feature = "diagnostics")]
use quasar_diagnostics::{Diagnostics, Field, Level};
#[cfg(feature = "hot-reload")]
use std::path::PathBuf;
use std::{
    any::{Any, TypeId, type_name},
    collections::{HashMap, HashSet},
    fmt,
    ops::Deref,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

/// Monotonic cache identity. Handles remain valid after cache eviction because
/// they own an `Arc` to the loaded value.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct AssetId(u64);
impl AssetId {
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// A typed strong reference to a loaded asset.
///
/// Cloning is cheap. The value stays valid even if the cache later evicts it;
/// the cache only removes entries whose `Arc` has no external handles.
pub struct Handle<T> {
    id: AssetId,
    path: AssetPath,
    schema_version: u32,
    revision: u64,
    /// The server revision that dropped this value from the cache, or
    /// `u64::MAX`. Shared with the cache entry.
    superseded: Arc<AtomicU64>,
    value: Arc<T>,
}
impl<T> Handle<T> {
    pub fn id(&self) -> AssetId {
        self.id
    }
    /// The asset itself, if neither another handle nor a server has it.
    pub fn into_inner(self) -> Option<T> {
        Arc::into_inner(self.value)
    }
    pub fn path(&self) -> &AssetPath {
        &self.path
    }
    /// The asset's stable ID (the same on every run).
    pub fn stable_id(&self) -> crate::StableId {
        self.path.stable_id()
    }
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }
    /// Server revision when this value was loaded. A later invalidation makes
    /// the handle old but does not invalidate the memory it owns.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Whether an invalidation up to server revision `revision` dropped this
    /// value.
    #[cfg(feature = "async")]
    pub(crate) fn is_superseded_at(&self, revision: u64) -> bool {
        self.superseded.load(Ordering::Acquire) <= revision
    }
}
impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            path: self.path.clone(),
            schema_version: self.schema_version,
            revision: self.revision,
            superseded: Arc::clone(&self.superseded),
            value: Arc::clone(&self.value),
        }
    }
}
impl<T> Deref for Handle<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}
impl<T> AsRef<T> for Handle<T> {
    fn as_ref(&self) -> &T {
        &self.value
    }
}
impl<T> fmt::Debug for Handle<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Handle")
            .field("id", &self.id)
            .field("path", &self.path)
            .field("schema_version", &self.schema_version)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}
impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.path == other.path
    }
}
impl<T> Eq for Handle<T> {}

/// Cache limits. Budgets are soft while handles are alive; eviction never
/// invalidates a live [`Handle`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CacheBudget {
    pub max_bytes: usize,
    pub max_entries: usize,
}
impl Default for CacheBudget {
    fn default() -> Self {
        Self {
            max_bytes: usize::MAX,
            max_entries: usize::MAX,
        }
    }
}
impl CacheBudget {
    pub fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            max_bytes,
            max_entries,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CacheStats {
    pub entries: usize,
    pub bytes: usize,
    pub max_entries: usize,
    pub max_bytes: usize,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct AssetKey {
    path: AssetPath,
    type_id: TypeId,
    /// Named loader configuration ("" for the default registration).
    variant: &'static str,
}

struct CacheEntry {
    id: AssetId,
    value: Arc<dyn Any + Send + Sync>,
    schema_version: u32,
    revision: u64,
    /// See [`Handle`]'s field.
    superseded: Arc<AtomicU64>,
    dependencies: Vec<AssetPath>,
    /// What the loader looked at besides the asset itself.
    watched: Vec<Watched>,
    cost: usize,
    last_used: u64,
}
impl CacheEntry {
    /// Every path this was made from or looked for: a change of any of them
    /// can change it.
    fn looked_at(&self) -> impl Iterator<Item = &AssetPath> {
        let watched = self.watched.iter().map(|watched| &watched.path);
        self.dependencies.iter().chain(watched)
    }
}

/// Result of invalidating one path and optionally its dependents.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvalidationReport {
    pub paths: Vec<AssetPath>,
    pub revision: u64,
}

#[derive(Clone)]
struct Mount {
    prefix: Option<AssetPath>,
    source: SharedSource,
}

/// Mounts, typed loaders, dependency metadata and an LRU-style asset cache.
///
/// The server is synchronous and headless. It does not watch files, create
/// threads, or require an editor/build tool.
pub struct AssetServer {
    mounts: Vec<Mount>,
    loaders: HashMap<(TypeId, &'static str), Arc<dyn ErasedLoader>>,
    cache: HashMap<AssetKey, CacheEntry>,
    next_id: u64,
    clock: u64,
    revision: u64,
    budget: CacheBudget,
    #[cfg(feature = "diagnostics")]
    diagnostics: Option<Diagnostics>,
}
impl Default for AssetServer {
    fn default() -> Self {
        Self::new()
    }
}
impl AssetServer {
    pub fn new() -> Self {
        Self {
            mounts: Vec::new(),
            loaders: HashMap::new(),
            cache: HashMap::new(),
            next_id: 0,
            clock: 0,
            revision: 0,
            budget: CacheBudget::default(),
            #[cfg(feature = "diagnostics")]
            diagnostics: None,
        }
    }
    /// Attaches an explicit diagnostics handle. No global logger or runtime is
    /// required; pass `None` to disable asset instrumentation.
    #[cfg(feature = "diagnostics")]
    pub fn set_diagnostics(&mut self, diagnostics: Option<Diagnostics>) {
        self.diagnostics = diagnostics;
    }
    #[cfg(feature = "diagnostics")]
    pub fn diagnostics(&self) -> Option<&Diagnostics> {
        self.diagnostics.as_ref()
    }
    pub fn with_budget(budget: CacheBudget) -> Self {
        let mut server = Self::new();
        server.set_budget(budget);
        server
    }
    pub fn set_budget(&mut self, budget: CacheBudget) {
        self.budget = budget;
        self.trim_cache();
    }
    pub fn budget(&self) -> CacheBudget {
        self.budget
    }
    /// Cache revision. Incremented when cached assets are dropped: by
    /// invalidation, unload, clear, a replaced loader, and a changed or removed
    /// mount.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    fn bump_revision(&mut self) -> u64 {
        self.revision = self.revision.wrapping_add(1).max(1);
        self.revision
    }
    /// Registers the loader used by [`Self::load`]. A second registration
    /// for the same Rust type replaces the previous instance, and drops what
    /// that one loaded from the cache, with the assets that depend on it. So
    /// register a loader once, not before every load. Register other
    /// configurations of the same loader type with [`Self::register_named`].
    pub fn register<L: AssetLoader>(&mut self, loader: L) -> &mut Self {
        self.register_named("", loader)
    }
    /// Registers a named configuration of a loader type, used by
    /// [`Self::load_named`]. Several configurations of one type coexist, for
    /// example a static and an animated [`crate::GltfLoader`]; each caches
    /// its own decoded values, and keeps them when another one is replaced.
    /// The empty name is the [`Self::register`] slot.
    pub fn register_named<L: AssetLoader>(&mut self, name: &'static str, loader: L) -> &mut Self {
        let slot = (TypeId::of::<L>(), name);
        if self.loaders.insert(slot, Arc::new(loader)).is_some() {
            self.drop_loaded_by(slot);
        }
        self
    }
    /// Drops what the loader in `slot` has loaded and all that depends on it,
    /// but not what other loaders made of the same files.
    fn drop_loaded_by(&mut self, slot: (TypeId, &'static str)) {
        let of_slot = |key: &&AssetKey| (key.type_id, key.variant) == slot;
        let mut dropped: HashSet<AssetKey> = self.cache.keys().filter(of_slot).cloned().collect();
        let mut next: Vec<AssetPath> = dropped.iter().map(|key| key.path.clone()).collect();
        let Some(first) = next.iter().min().cloned() else {
            return;
        };
        while let Some(path) = next.pop() {
            for (key, entry) in &self.cache {
                if key.path != path
                    && entry.dependencies.contains(&path)
                    && dropped.insert(key.clone())
                {
                    next.push(key.path.clone());
                }
            }
        }
        let revision = self.supersede(|key| dropped.contains(key));
        self.report_dropped(Some(&first), dropped.len(), revision);
    }
    /// Mounts a source at a prefix. An empty prefix is the root mount. Longer
    /// prefixes win; duplicate prefixes are rejected. Mount a
    /// [`LayeredSource`] to have several sources at one prefix, and use
    /// [`remount`](Self::remount) to change it later.
    ///
    /// Cached assets that come from the new source now, or were made from its
    /// files, are dropped; handles to them stay as they are.
    /// [`remount`](Self::remount) also works at a new prefix, and says which
    /// ones they were.
    pub fn mount(
        &mut self,
        prefix: impl AsRef<str>,
        source: Arc<dyn AssetSource>,
    ) -> Result<(), AssetError> {
        let prefix = parse_prefix(prefix.as_ref())?;
        if self.mounts.iter().any(|mount| mount.prefix == prefix) {
            return Err(AssetError::new(
                AssetErrorKind::DuplicateMount,
                format!(
                    "mount prefix already exists: {}",
                    prefix.as_ref().map_or("", AssetPath::as_str)
                ),
            ));
        }
        let old = self.mounts.clone();
        self.insert_mount(prefix, source);
        self.drop_moved(&old);
        Ok(())
    }
    fn insert_mount(&mut self, prefix: Option<AssetPath>, source: SharedSource) {
        self.mounts.retain(|mount| mount.prefix != prefix);
        self.mounts.push(Mount { prefix, source });
        self.mounts
            .sort_by_key(|mount| std::cmp::Reverse(mount.prefix.as_ref().map_or(0, |p| p.len())));
    }
    /// Puts `source` in the place of the one mounted at `prefix`, or mounts
    /// it if there is none, and drops just those cached assets that now come
    /// from somewhere else. The report lists them, together with changed
    /// files they were made from: load these again. If nothing cached
    /// changed, the list is empty and the revision stays.
    ///
    /// This is how packs are turned on, turned off and put in another order:
    /// clone the mounted [`LayeredSource`], change the clone and remount it.
    /// A file counts as the same while its source is the same `Arc`, so keep
    /// the sources of the packs that stay. A pack whose files changed on disk
    /// is reloaded by opening it again.
    ///
    /// An asset also counts as changed when one of its dependencies did, when
    /// a file its loader looked for in vain now exists, and when any copy of
    /// a file changed that it read with [`LoadContext::copies`].
    pub fn remount(
        &mut self,
        prefix: impl AsRef<str>,
        source: Arc<dyn AssetSource>,
    ) -> Result<InvalidationReport, AssetError> {
        let prefix = parse_prefix(prefix.as_ref())?;
        // The old mounts stay alive until the end, so that a new source
        // can't get the address of an old one.
        let old = self.mounts.clone();
        self.insert_mount(prefix, source);
        Ok(self.drop_moved(&old))
    }
    /// Drops the cached assets that no longer come from where they did with
    /// the mounts `old`.
    fn drop_moved(&mut self, old: &[Mount]) -> InvalidationReport {
        let mut seen = HashMap::new();
        let mut changed = |path: &AssetPath, all: bool| -> bool {
            *seen
                .entry((path.clone(), all))
                .or_insert_with(|| origins(old, path, all) != origins(&self.mounts, path, all))
        };
        let mut affected = Vec::new();
        for (key, entry) in &self.cache {
            let before = affected.len();
            for dependency in &entry.dependencies {
                if changed(dependency, false) {
                    affected.push(dependency.clone());
                }
            }
            for watched in &entry.watched {
                if changed(&watched.path, watched.all) {
                    affected.push(watched.path.clone());
                }
            }
            if affected.len() > before || changed(&key.path, false) {
                affected.push(key.path.clone());
            }
        }
        if affected.is_empty() {
            return InvalidationReport {
                paths: affected,
                revision: self.revision,
            };
        }
        self.drop_cached(affected, true)
    }
    /// The stack mounted at `prefix`, if there is one: clone it, change it
    /// and [`remount`](Self::remount) it.
    pub fn layers(&self, prefix: impl AsRef<str>) -> Option<&LayeredSource> {
        let prefix = parse_prefix(prefix.as_ref()).ok()?;
        let mount = self.mounts.iter().find(|mount| mount.prefix == prefix)?;
        mount.source.as_layers()
    }
    pub fn mount_file(
        &mut self,
        prefix: impl AsRef<str>,
        root: impl AsRef<std::path::Path>,
    ) -> Result<(), AssetError> {
        self.mount(prefix, Arc::new(crate::FileSource::new(root)?))
    }
    /// Mounts [`FileSource::from_game_paths`](crate::FileSource::from_game_paths).
    #[cfg(feature = "storage")]
    pub fn mount_game_paths(
        &mut self,
        prefix: impl AsRef<str>,
        paths: &quasar_storage::GamePaths,
        relative: impl AsRef<std::path::Path>,
    ) -> Result<(), AssetError> {
        self.mount(
            prefix,
            Arc::new(crate::FileSource::from_game_paths(paths, relative)?),
        )
    }
    /// Takes away the source mounted at `prefix`, and drops the cached assets
    /// that came from it or were made from its files. Returns false if there
    /// was none.
    pub fn unmount(&mut self, prefix: impl AsRef<str>) -> bool {
        let Ok(prefix) = parse_prefix(prefix.as_ref()) else {
            return false;
        };
        let Some(position) = self.mounts.iter().position(|mount| mount.prefix == prefix) else {
            return false;
        };
        let old = self.mounts.clone();
        self.mounts.remove(position);
        self.drop_moved(&old);
        true
    }
    pub fn sources(&self) -> impl Iterator<Item = (&str, &str)> {
        self.mounts.iter().map(|mount| {
            (
                mount.prefix.as_ref().map_or("", AssetPath::as_str),
                mount.source.name(),
            )
        })
    }
    /// Filesystem roots exposed by mounted sources and their layers, paired with their virtual
    /// prefixes. Used to construct hot-reload watchers; memory/archive sources
    /// intentionally do not report a root.
    #[cfg(feature = "hot-reload")]
    pub fn watch_roots(&self) -> Vec<(String, PathBuf)> {
        self.mounts
            .iter()
            .flat_map(|mount| {
                let prefix = mount.prefix.as_ref().map_or("", AssetPath::as_str);
                let mut roots = Vec::new();
                crate::layers::watch_roots(&*mount.source, &mut roots);
                roots.into_iter().map(|root| (prefix.to_owned(), root))
            })
            .collect()
    }
    pub fn read_limited(
        &self,
        path: impl AsRef<str>,
        max_bytes: usize,
    ) -> Result<Vec<u8>, AssetError> {
        let path = AssetPath::parse(path)?;
        let (source, relative) = self.resolve(&path)?;
        source.read_limited(&relative, max_bytes)
    }
    pub fn read(&self, path: impl AsRef<str>) -> Result<Vec<u8>, AssetError> {
        let path = AssetPath::parse(path)?;
        let (source, relative) = self.resolve(&path)?;
        source.read(&relative)
    }
    /// Every layer's copy of a path, lowest layer first, for files that are
    /// merged across packs instead of replaced: language tables, sound
    /// lists. Copies hidden by a higher layer are left out. Empty if no layer
    /// has the path. Without a stack at its mount there is at most one copy.
    pub fn read_all(&self, path: impl AsRef<str>) -> Result<Vec<AssetCopy>, AssetError> {
        let path = AssetPath::parse(path)?;
        let all = self.each_copy(&path, |source, path| source.read(path))?;
        all.map(whole).collect()
    }
    /// [`read_all`](Self::read_all) with a size limit for each copy.
    pub fn read_all_limited(
        &self,
        path: impl AsRef<str>,
        max_bytes: usize,
    ) -> Result<Vec<AssetCopy>, AssetError> {
        let path = AssetPath::parse(path)?;
        let all = self.each_copy(&path, |source, path| source.read_limited(path, max_bytes))?;
        all.map(whole).collect()
    }
    /// [`read_all_limited`](Self::read_all_limited) that goes on when a copy
    /// can't be read or is too large, and says so in that copy's place: one
    /// broken pack need not take the others with it. Copies that a higher
    /// layer hides and layers without the path are left out, as there. Fails
    /// only if the path is invalid or no mount covers it.
    pub fn read_each(
        &self,
        path: impl AsRef<str>,
        max_bytes: usize,
    ) -> Result<Vec<CopyResult>, AssetError> {
        let path = AssetPath::parse(path)?;
        let all = self.each_copy(&path, |source, path| source.read_limited(path, max_bytes))?;
        Ok(all.collect())
    }
    /// Reads the copies one by one, lowest layer first.
    fn each_copy(
        &self,
        path: &AssetPath,
        read: impl Fn(&SharedSource, &AssetPath) -> Result<Vec<u8>, AssetError>,
    ) -> Result<impl Iterator<Item = CopyResult>, AssetError> {
        let (mount, relative) = covering(&self.mounts, path)
            .ok_or_else(|| AssetError::at(AssetErrorKind::NotMounted, path, NOT_COVERED))?;
        let mut found = Vec::new();
        copies(&mount.source, None, &relative, false, &mut found);
        Ok(found.into_iter().rev().map(move |found| CopyResult {
            layer: found.layer.to_owned(),
            source: found.source.name().to_owned(),
            bytes: read(found.source, &relative),
        }))
    }
    /// The files under `folder` (`""`: everywhere), with those of its
    /// sub-folders if `recursive`: what [`exists`](Self::exists) of all
    /// mounts and layers, each path once and sorted. A folder that isn't
    /// there has no files. Fails with [`AssetErrorKind::Unsupported`] if a
    /// source under it can't list.
    pub fn list(
        &self,
        folder: impl AsRef<str>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        let folder = parse_prefix(folder.as_ref())?;
        let mut paths = Vec::new();
        for mount in &self.mounts {
            // Where to look inside the mount: from the folder on if it is in
            // the mount, everywhere if the mount is in the folder.
            let inside = match (&folder, &mount.prefix) {
                (Some(folder), Some(prefix)) => match folder.strip_prefix(prefix) {
                    Some(inside) => inside,
                    None if recursive && prefix.starts_with(folder) => "",
                    None => continue,
                },
                (Some(folder), None) => folder.as_str(),
                (None, Some(_)) if !recursive => continue,
                (None, _) => "",
            };
            let inside = parse_prefix(inside)?;
            for path in mount.source.list(inside.as_ref(), recursive)? {
                let path = match &mount.prefix {
                    Some(prefix) => prefix.join(&path)?,
                    None => path,
                };
                // A longer prefix covers what it has and what it hasn't.
                let covering = covering(&self.mounts, &path);
                if covering.is_some_and(|(by, _)| by.prefix == mount.prefix) {
                    paths.push(path);
                }
            }
            let has_folder = match (&folder, &mount.prefix) {
                (Some(folder), Some(prefix)) => folder.starts_with(prefix),
                (_, None) => true,
                (None, Some(_)) => false,
            };
            if has_folder {
                // It covers the folder for all shorter prefixes.
                break;
            }
        }
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
    pub fn exists(&self, path: impl AsRef<str>) -> bool {
        let Ok(path) = AssetPath::parse(path) else {
            return false;
        };
        covering(&self.mounts, &path)
            .is_some_and(|(mount, relative)| mount.source.exists(&relative))
    }
    /// Loads or returns a cached typed asset. Loaders must be registered first.
    pub fn load<L: AssetLoader>(
        &mut self,
        path: impl AsRef<str>,
    ) -> Result<Handle<L::Asset>, AssetError> {
        self.load_named::<L>("", path)
    }
    /// Loads through the configuration registered with
    /// [`Self::register_named`] under `name`.
    pub fn load_named<L: AssetLoader>(
        &mut self,
        name: &'static str,
        path: impl AsRef<str>,
    ) -> Result<Handle<L::Asset>, AssetError> {
        let path = AssetPath::parse(path)?;
        let result = self.load_inner::<L>(name, &path);
        #[cfg(feature = "diagnostics")]
        if let Some(diagnostics) = &self.diagnostics {
            match &result {
                Ok(handle) => {
                    if diagnostics.is_enabled(Level::Debug) {
                        diagnostics.event_with(
                            Level::Debug,
                            "quasar.assets",
                            "load",
                            [
                                Field::new("path", path.as_str()),
                                Field::new("asset_id", handle.id().value()),
                                Field::new("schema", u64::from(handle.schema_version())),
                            ],
                        );
                    }
                }
                Err(error) => diagnostics.failure_with_fields(
                    "quasar.assets",
                    "load",
                    error,
                    [Field::new("path", path.as_str())],
                ),
            }
        }
        result
    }
    fn load_inner<L: AssetLoader>(
        &mut self,
        variant: &'static str,
        path: &AssetPath,
    ) -> Result<Handle<L::Asset>, AssetError> {
        let path = path.clone();
        let loader = self
            .loaders
            .get(&(TypeId::of::<L>(), variant))
            .cloned()
            .ok_or_else(|| {
                let name = if variant.is_empty() {
                    type_name::<L>().to_owned()
                } else {
                    format!("{} \"{variant}\"", type_name::<L>())
                };
                AssetError::at(
                    AssetErrorKind::Configuration,
                    &path,
                    format!("loader {name} is not registered"),
                )
            })?;
        let key = AssetKey {
            path: path.clone(),
            type_id: TypeId::of::<L>(),
            variant,
        };
        self.clock = self.clock.wrapping_add(1);
        if let Some(entry) = self.cache.get_mut(&key) {
            entry.last_used = self.clock;
            let value = entry.value.clone().downcast::<L::Asset>().map_err(|_| {
                AssetError::at(
                    AssetErrorKind::WrongType,
                    &path,
                    "cached value has an unexpected type",
                )
            })?;
            let handle = Handle {
                id: entry.id,
                path,
                schema_version: entry.schema_version,
                revision: entry.revision,
                superseded: Arc::clone(&entry.superseded),
                value,
            };
            #[cfg(feature = "diagnostics")]
            if let Some(diagnostics) = &self.diagnostics
                && diagnostics.is_enabled(Level::Trace)
            {
                diagnostics.event_with(
                    Level::Trace,
                    "quasar.assets",
                    "cache_hit",
                    [
                        Field::new("path", handle.path.as_str()),
                        Field::new("asset_id", handle.id.value()),
                    ],
                );
            }
            return Ok(handle);
        }
        let (source, relative) = self.resolve(&path)?;
        let source_name = source.name().to_owned();
        let bytes = if !loader.reads_copies() {
            source.read_limited(&relative, loader.max_source_bytes())?
        } else if source.exists(&relative) {
            Vec::new()
        } else {
            return Err(AssetError::at(
                AssetErrorKind::NotFound,
                &path,
                "no layer has this file",
            ));
        };
        let context = LoadContext::new(&path, &bytes, &source_name, loader.schema_version())
            .with_server(self);
        let mut loaded = loader.load(&context)?;
        loaded.dependencies.extend(context.read_dependencies());
        let watched = context.take_watched();
        loaded.dependencies.sort();
        loaded.dependencies.dedup();
        if loaded.schema_version != loader.schema_version() {
            return Err(AssetError::at(
                AssetErrorKind::Schema,
                &path,
                format!(
                    "asset reports schema {}, loader expects {}",
                    loaded.schema_version,
                    loader.schema_version()
                ),
            ));
        }
        let any: Arc<dyn Any + Send + Sync> = loaded.value;
        let typed = any.clone().downcast::<L::Asset>().map_err(|_| {
            AssetError::at(
                AssetErrorKind::WrongType,
                &path,
                "loader returned a different asset type",
            )
        })?;
        let cost = bytes.len().max(loaded.memory_size);
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = AssetId(self.next_id);
        let superseded = Arc::new(AtomicU64::new(u64::MAX));
        self.cache.insert(
            key,
            CacheEntry {
                id,
                value: any,
                schema_version: loaded.schema_version,
                revision: self.revision,
                superseded: Arc::clone(&superseded),
                dependencies: loaded.dependencies,
                watched,
                cost,
                last_used: self.clock,
            },
        );
        self.trim_cache();
        Ok(Handle {
            id,
            path,
            schema_version: loaded.schema_version,
            revision: self.revision,
            superseded,
            value: typed,
        })
    }
    pub fn is_cached(&self, path: impl AsRef<str>) -> bool {
        let Ok(path) = AssetPath::parse(path) else {
            return false;
        };
        self.cache.keys().any(|key| key.path == path)
    }
    /// Removes a cache entry only when no external handle and no cached asset
    /// depends on it. Returns false when the path was not cached.
    pub fn unload(&mut self, path: impl AsRef<str>) -> Result<bool, AssetError> {
        let path = AssetPath::parse(path)?;
        let keys: Vec<AssetKey> = self
            .cache
            .keys()
            .filter(|key| key.path == path)
            .cloned()
            .collect();
        if keys.is_empty() {
            return Ok(false);
        }
        for key in &keys {
            let entry = &self.cache[key];
            if Arc::strong_count(&entry.value) > 1 {
                return Err(AssetError::at(
                    AssetErrorKind::Busy,
                    &path,
                    "live handles still reference this asset",
                ));
            }
            if self
                .cache
                .iter()
                .any(|(other, entry)| other.path != path && entry.dependencies.contains(&path))
            {
                return Err(AssetError::at(
                    AssetErrorKind::Dependency,
                    &path,
                    "a cached asset depends on this entry",
                ));
            }
        }
        for key in keys {
            self.cache.remove(&key);
        }
        self.bump_revision();
        Ok(true)
    }
    /// Invalidates cached values for a path and, optionally, every cached asset
    /// that depends on it, or whose loader looked for it in vain. Live handles
    /// remain valid but report an old [`Handle::revision`]. Returns the
    /// deterministic affected-path set.
    pub fn invalidate(
        &mut self,
        path: impl AsRef<str>,
        cascade: bool,
    ) -> Result<InvalidationReport, AssetError> {
        let path = AssetPath::parse(path)?;
        Ok(self.drop_cached(vec![path], cascade))
    }
    /// Invalidates what was made from files at `paths` or in folders there,
    /// also from files that didn't exist then, with all that depends on it.
    /// `""` is the folder with everything. Use it for changes on disk: if a
    /// folder is renamed or deleted, often only the folder is reported.
    ///
    /// If nothing cached is affected, the report is empty and the revision
    /// stays.
    pub fn invalidate_under<P: AsRef<str>>(
        &mut self,
        paths: impl IntoIterator<Item = P>,
    ) -> Result<InvalidationReport, AssetError> {
        let folders = paths
            .into_iter()
            .map(|path| parse_prefix(path.as_ref()))
            .collect::<Result<HashSet<_>, _>>()?;
        Ok(self.drop_under(&folders))
    }
    /// [`invalidate_under`](Self::invalidate_under); `None` is everything.
    pub(crate) fn drop_under(
        &mut self,
        folders: &HashSet<Option<AssetPath>>,
    ) -> InvalidationReport {
        let everything = folders.contains(&None);
        let under = |path: &AssetPath| {
            everything
                || folders
                    .iter()
                    .flatten()
                    .any(|folder| path.starts_with(folder))
        };
        let affected: HashSet<&AssetPath> = self
            .cache
            .iter()
            .flat_map(|(key, entry)| entry.looked_at().chain([&key.path]))
            .filter(|path| under(path))
            .collect();
        if affected.is_empty() {
            return InvalidationReport {
                paths: Vec::new(),
                revision: self.revision,
            };
        }
        let affected = affected.into_iter().cloned().collect();
        self.drop_cached(affected, true)
    }
    /// Drops the cached assets at `affected` and, with `cascade`, all that
    /// depend on them.
    fn drop_cached(&mut self, affected: Vec<AssetPath>, cascade: bool) -> InvalidationReport {
        let mut affected: HashSet<AssetPath> = affected.into_iter().collect();
        let first = affected.iter().min().cloned();
        if cascade {
            loop {
                let dependents: Vec<AssetPath> = self
                    .cache
                    .iter()
                    .filter(|(key, entry)| {
                        !affected.contains(&key.path)
                            && entry.looked_at().any(|path| affected.contains(path))
                    })
                    .map(|(key, _)| key.path.clone())
                    .collect();
                if dependents.is_empty() {
                    break;
                }
                affected.extend(dependents);
            }
        }
        let revision = self.supersede(|key| affected.contains(&key.path));
        self.report_dropped(first.as_ref(), affected.len(), revision);
        let mut paths: Vec<AssetPath> = affected.into_iter().collect();
        paths.sort();
        InvalidationReport { paths, revision }
    }
    #[cfg(feature = "diagnostics")]
    fn report_dropped(&self, first: Option<&AssetPath>, affected: usize, revision: u64) {
        if let Some(diagnostics) = &self.diagnostics
            && diagnostics.is_enabled(Level::Info)
        {
            diagnostics.event_with(
                Level::Info,
                "quasar.assets",
                "invalidated",
                [
                    Field::new("path", first.map_or("", |path| path.as_str())),
                    Field::new("affected", affected),
                    Field::new("revision", revision),
                ],
            );
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    fn report_dropped(&self, _first: Option<&AssetPath>, _affected: usize, _revision: u64) {}
    /// Drops all cache entries. Existing handles remain valid because they own
    /// their values; the cache simply reloads later.
    pub fn clear_cache(&mut self) {
        self.supersede(|_| true);
    }
    /// Drops the chosen cache entries and tells their handles so. Returns the
    /// new revision.
    fn supersede(&mut self, chosen: impl Fn(&AssetKey) -> bool) -> u64 {
        let revision = self.bump_revision();
        self.cache.retain(|key, entry| {
            let drop = chosen(key);
            if drop {
                entry.superseded.store(revision, Ordering::Release);
            }
            !drop
        });
        revision
    }
    pub fn cache_stats(&self) -> CacheStats {
        CacheStats {
            entries: self.cache.len(),
            bytes: self.cache.values().map(|entry| entry.cost).sum(),
            max_entries: self.budget.max_entries,
            max_bytes: self.budget.max_bytes,
        }
    }
    pub fn dependencies(&self, path: impl AsRef<str>) -> Vec<AssetPath> {
        let Ok(path) = AssetPath::parse(path) else {
            return Vec::new();
        };
        let mut dependencies = Vec::new();
        for key in self.cache.keys().filter(|key| key.path == path) {
            for dependency in &self.cache[key].dependencies {
                if !dependencies.contains(dependency) {
                    dependencies.push(dependency.clone());
                }
            }
        }
        dependencies
    }
    pub fn dependents(&self, path: impl AsRef<str>) -> Vec<AssetPath> {
        let Ok(path) = AssetPath::parse(path) else {
            return Vec::new();
        };
        let mut dependents = Vec::new();
        for (key, entry) in &self.cache {
            if key.path != path
                && entry.dependencies.contains(&path)
                && !dependents.contains(&key.path)
            {
                dependents.push(key.path.clone());
            }
        }
        dependents
    }
    /// Dependency-first order for a cached path. Missing dependencies are
    /// included as leaves and the requested path is last; cycles produce an
    /// explicit error.
    pub fn load_order(&self, path: impl AsRef<str>) -> Result<Vec<AssetPath>, AssetError> {
        let path = AssetPath::parse(path)?;
        if !self.is_cached(&path) {
            return Err(AssetError::at(
                AssetErrorKind::NotFound,
                &path,
                "asset is not in the cache",
            ));
        }
        let mut order = Vec::new();
        let mut visiting = HashSet::new();
        let mut visited = HashSet::new();
        self.visit_dependencies(&path, &mut visiting, &mut visited, &mut order)?;
        Ok(order)
    }
    fn visit_dependencies(
        &self,
        path: &AssetPath,
        visiting: &mut HashSet<AssetPath>,
        visited: &mut HashSet<AssetPath>,
        order: &mut Vec<AssetPath>,
    ) -> Result<(), AssetError> {
        if visited.contains(path) {
            return Ok(());
        }
        if !visiting.insert(path.clone()) {
            return Err(AssetError::at(
                AssetErrorKind::Dependency,
                path,
                "asset dependency cycle",
            ));
        }
        for key in self.cache.keys().filter(|key| &key.path == path) {
            for dependency in &self.cache[key].dependencies {
                self.visit_dependencies(dependency, visiting, visited, order)?;
            }
        }
        visiting.remove(path);
        visited.insert(path.clone());
        order.push(path.clone());
        Ok(())
    }
    fn resolve(&self, path: &AssetPath) -> Result<(SharedSource, AssetPath), AssetError> {
        let (mount, relative) = covering(&self.mounts, path)
            .ok_or_else(|| AssetError::at(AssetErrorKind::NotMounted, path, NOT_COVERED))?;
        Ok((Arc::clone(&mount.source), relative))
    }
    fn trim_cache(&mut self) {
        loop {
            let over_entries = self.cache.len() > self.budget.max_entries;
            let bytes: usize = self.cache.values().map(|entry| entry.cost).sum();
            let over_bytes = bytes > self.budget.max_bytes;
            if !over_entries && !over_bytes {
                break;
            }
            let mut path_counts: HashMap<AssetPath, usize> = HashMap::new();
            for entry in self.cache.values() {
                for dependency in &entry.dependencies {
                    *path_counts.entry(dependency.clone()).or_insert(0) += 1;
                }
            }
            let candidate = self
                .cache
                .iter()
                .filter(|(key, entry)| {
                    Arc::strong_count(&entry.value) == 1
                        && path_counts.get(&key.path).copied().unwrap_or(0) == 0
                })
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone());
            let Some(candidate) = candidate else {
                break;
            };
            self.cache.remove(&candidate);
        }
    }
}

/// A copy that has to be readable.
fn whole(copy: CopyResult) -> Result<AssetCopy, AssetError> {
    Ok(AssetCopy {
        layer: copy.layer,
        bytes: copy.bytes?,
    })
}

const NOT_COVERED: &str = "no mount covers this path";

/// A mount prefix or a folder: nothing means the root.
pub(crate) fn parse_prefix(prefix: &str) -> Result<Option<AssetPath>, AssetError> {
    if prefix.is_empty() {
        return Ok(None);
    }
    AssetPath::parse(prefix).map(Some)
}

/// The mount a path is read from, and the path in it. `mounts` has the
/// longest prefix first.
fn covering<'a>(mounts: &'a [Mount], path: &AssetPath) -> Option<(&'a Mount, AssetPath)> {
    mounts.iter().find_map(|mount| {
        let relative = match &mount.prefix {
            Some(prefix) => path.strip_prefix(prefix)?,
            None => path.as_str(),
        };
        // Empty for the prefix itself, which is no file of this mount.
        Some((mount, AssetPath::parse(relative).ok()?))
    })
}

/// Which sources a path comes from: the one it is read from, or `all` that
/// have it.
fn origins(mounts: &[Mount], path: &AssetPath, all: bool) -> Vec<*const ()> {
    let mut found = Vec::new();
    if let Some((mount, relative)) = covering(mounts, path) {
        copies(&mount.source, None, &relative, !all, &mut found);
    }
    let address = |found: &Found<'_>| Arc::as_ptr(found.source).cast();
    found.iter().map(address).collect()
}
