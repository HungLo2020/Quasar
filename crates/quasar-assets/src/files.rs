//! The files of a game behind one handle, and what was made of them.
use crate::{
    AssetError, AssetErrorKind, AssetPath, AssetSource, FileSource, InFolder, LayeredSource, drafts,
};
use std::{
    collections::{BTreeMap, HashMap, btree_map::Entry},
    fmt,
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// All asset files of a game: a folder, a zip file, a bundle, or a
/// [stack](crate::LayeredSource) of them with packs and mods on top.
///
/// Clones are one and the same: after [`set`](Self::set) everyone who holds
/// one reads from the new source, and everything that goes through an
/// [`AssetCache`] is read again.
///
/// Paths are relative with `/` between the parts, on every system
/// (`textures/moss.png`), and can't lead out of the source.
///
/// ```
/// use quasar_assets::{AssetCache, AssetFiles, MemorySource};
/// use std::sync::Arc;
///
/// let mut packed = MemorySource::new("packed");
/// packed.insert("motd.txt", "hello")?;
/// let files = AssetFiles::new(Arc::new(packed));
///
/// let mut lines = AssetCache::default();
/// let shout = |files: &AssetFiles, path: &str| {
///     files.read_text(path).map(|text| text.to_uppercase()).map_err(|e| e.to_string())
/// };
/// assert_eq!(lines.get(&files, "motd.txt", shout).content.as_ref().unwrap(), "HELLO");
///
/// // A pack is turned on.
/// let mut pack = MemorySource::new("pack");
/// pack.insert("motd.txt", "ahoy")?;
/// files.set(Arc::new(pack));
/// assert_eq!(lines.get(&files, "motd.txt", shout).content.as_ref().unwrap(), "AHOY");
/// # Ok::<(), quasar_assets::AssetError>(())
/// ```
#[derive(Clone)]
pub struct AssetFiles(Arc<RwLock<Now>>);

#[derive(Clone)]
struct Now {
    source: Arc<dyn AssetSource>,
    id: u64,
    /// Who notes what is read.
    watched: Option<Arc<Watched>>,
}

impl Now {
    fn new(source: Arc<dyn AssetSource>, id: u64) -> Self {
        Self {
            source,
            id,
            watched: None,
        }
    }
}

/// A number that no other source has.
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed) << 1
}

impl AssetFiles {
    /// The files of `source`.
    pub fn new(source: Arc<dyn AssetSource>) -> Self {
        Self(Arc::new(RwLock::new(Now::new(source, next_id()))))
    }

    /// The files in a folder on the disk, which need not be there yet.
    pub fn folder(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        // Whoever has the same folder has the same files.
        let mut hasher = DefaultHasher::new();
        drafts::key(&path).hash(&mut hasher);
        let id = hasher.finish() | 1;
        let source = Arc::new(Folder {
            name: path.display().to_string(),
            path,
            open: OnceLock::new(),
        });
        Self(Arc::new(RwLock::new(Now::new(source, id))))
    }

    /// The files at `path`: a folder, a [bundle](crate::bundle::Bundle) with the
    /// feature `bundle`, or a zip file with the feature `zip`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AssetError> {
        let path = path.as_ref();
        if path.is_dir() {
            return Ok(Self::folder(path));
        }
        let wrong = |e: std::io::Error| {
            AssetError::new(AssetErrorKind::Io, format!("open {}: {e}", path.display()))
        };
        let mut start = [0; 2];
        std::fs::File::open(path)
            .and_then(|mut file| file.read_exact(&mut start))
            .map_err(wrong)?;
        #[cfg(feature = "zip")]
        if start == *b"PK" {
            return Ok(Self::new(Arc::new(crate::ZipSource::open(path)?)));
        }
        #[cfg(feature = "bundle")]
        if start != *b"PK" {
            let bundle = crate::bundle::BundleSource::new(crate::bundle::Bundle::open(path)?);
            return Ok(Self::new(Arc::new(bundle)));
        }
        Err(wrong(std::io::Error::other(
            "no kind of file that can be read here",
        )))
    }

    /// Reads everything from `source` from now on, also for all clones.
    pub fn set(&self, source: Arc<dyn AssetSource>) {
        let now = Now::new(source, next_id());
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = now;
    }

    /// Adds the files of `source` as the folder `folder`, over what is there:
    /// a pack that the player has elsewhere on the disk.
    pub fn add_folder(&self, folder: &str, source: Arc<dyn AssetSource>) -> Result<(), AssetError> {
        let mut stack = LayeredSource::new("files");
        stack.push("files", self.source());
        stack.push(folder, Arc::new(InFolder::new(folder, source)?));
        self.set(Arc::new(stack));
        Ok(())
    }

    fn now(&self) -> Now {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Where the files come from, to mount in an
    /// [`AssetServer`](crate::AssetServer) or to put something on top.
    pub fn source(&self) -> Arc<dyn AssetSource> {
        self.now().source
    }

    /// The same number as long as the files come from the same place.
    pub fn id(&self) -> u64 {
        self.0.read().unwrap_or_else(PoisonError::into_inner).id
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>, AssetError> {
        self.source().read(&AssetPath::parse(path)?)
    }

    /// A file as text.
    pub fn read_text(&self, path: &str) -> Result<String, AssetError> {
        let path = AssetPath::parse(path)?;
        String::from_utf8(self.source().read(&path)?)
            .map_err(|_| AssetError::at(AssetErrorKind::Schema, &path, "is not UTF-8 text"))
    }

    pub fn exists(&self, path: &str) -> bool {
        AssetPath::parse(path).is_ok_and(|path| self.source().exists(&path))
    }

    /// See [`AssetSource::stamp`].
    pub fn stamp(&self, path: &str) -> Option<u64> {
        self.source().stamp(&AssetPath::parse(path).ok()?)
    }

    /// The files in `folder` (`""`: all there are), with those of its
    /// folders if `recursive`; see [`AssetSource::list`].
    pub fn list(&self, folder: &str, recursive: bool) -> Result<Vec<AssetPath>, AssetError> {
        self.source().list(folder_path(folder)?.as_ref(), recursive)
    }

    /// The folders right in `folder` (`""`: at the top).
    pub fn folders(&self, folder: &str) -> Result<Vec<AssetPath>, AssetError> {
        self.source().folders(folder_path(folder)?.as_ref())
    }

    /// Where `path` is on the disk, or would be if it is not there yet: for
    /// tools that change files. Packed files are nowhere.
    pub fn disk_path(&self, path: &str) -> Option<PathBuf> {
        self.source().disk_path(&AssetPath::parse(path).ok()?)
    }

    /// Calls `read` and notes which files and folders it looked at, also
    /// those that are not there.
    pub fn watch<T>(&self, read: impl FnOnce(&Self) -> T) -> (T, Seen) {
        let now = self.now();
        let watched = Arc::new(Watched {
            source: now.source,
            seen: Mutex::default(),
        });
        let made = read(&Self(Arc::new(RwLock::new(Now {
            source: watched.clone(),
            id: now.id,
            watched: Some(watched.clone()),
        }))));
        let parts = std::mem::take(&mut *watched.lock());
        (made, Seen { id: now.id, parts })
    }

    /// Notes for a [`watch`](Self::watch) around this what something was made
    /// of that is used again instead of read.
    pub fn note(&self, seen: &Seen) {
        let now = self.0.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(watched) = &now.watched {
            let mut all = watched.lock();
            for (part, stamp) in &seen.parts {
                all.entry(part.clone()).or_insert(*stamp);
            }
        }
    }
}

fn folder_path(folder: &str) -> Result<Option<AssetPath>, AssetError> {
    match folder.trim_end_matches('/') {
        "" => Ok(None),
        folder => AssetPath::parse(folder).map(Some),
    }
}

impl From<PathBuf> for AssetFiles {
    fn from(path: PathBuf) -> Self {
        Self::folder(path)
    }
}
impl From<&Path> for AssetFiles {
    fn from(path: &Path) -> Self {
        Self::folder(path)
    }
}
impl From<&str> for AssetFiles {
    fn from(path: &str) -> Self {
        Self::folder(path)
    }
}

/// Whether both read from the same place.
impl PartialEq for AssetFiles {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}
impl Eq for AssetFiles {}

impl fmt::Debug for AssetFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("AssetFiles")
            .field(&self.source().name())
            .finish()
    }
}

/// A folder that is opened once it is there.
struct Folder {
    path: PathBuf,
    name: String,
    open: OnceLock<FileSource>,
}

impl Folder {
    fn open(&self) -> Result<&FileSource, AssetError> {
        if let Some(open) = self.open.get() {
            return Ok(open);
        }
        let open = FileSource::new(&self.path)?;
        Ok(self.open.get_or_init(|| open))
    }
}

impl AssetSource for Folder {
    fn name(&self) -> &str {
        &self.name
    }
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        self.open()?.read(path)
    }
    fn read_limited(&self, path: &AssetPath, max_bytes: usize) -> Result<Vec<u8>, AssetError> {
        self.open()?.read_limited(path, max_bytes)
    }
    fn exists(&self, path: &AssetPath) -> bool {
        self.open().is_ok_and(|open| open.exists(path))
    }
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        self.open()
            .map_or(Ok(Vec::new()), |open| open.list(folder, recursive))
    }
    fn folders(&self, folder: Option<&AssetPath>) -> Result<Vec<AssetPath>, AssetError> {
        self.open()
            .map_or(Ok(Vec::new()), |open| open.folders(folder))
    }
    fn stamp(&self, path: &AssetPath) -> Option<u64> {
        self.open().ok()?.stamp(path)
    }
    fn disk_path(&self, path: &AssetPath) -> Option<PathBuf> {
        Some(self.path.join(path.as_str()))
    }
    fn watch_root(&self) -> Option<&Path> {
        self.open().ok()?.watch_root()
    }
}

/// What someone looked at.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    File(AssetPath),
    Folder(Option<AssetPath>, bool),
    /// The folders in one.
    Folders(Option<AssetPath>),
}

fn look(source: &dyn AssetSource, part: &Part) -> Option<u64> {
    let list = match part {
        Part::File(path) => return source.stamp(path),
        Part::Folder(folder, recursive) => source.list(folder.as_ref(), *recursive),
        Part::Folders(folder) => source.folders(folder.as_ref()),
    };
    let mut hasher = DefaultHasher::new();
    list.ok()?.hash(&mut hasher);
    Some(hasher.finish())
}

/// Notes what is looked at.
struct Watched {
    source: Arc<dyn AssetSource>,
    seen: Mutex<BTreeMap<Part, Option<u64>>>,
}

impl Watched {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<Part, Option<u64>>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn note(&self, path: &AssetPath) {
        self.note_part(Part::File(path.clone()));
    }
    fn note_part(&self, part: Part) {
        // Before it is read: a change in between is then seen next time.
        let mut seen = self.lock();
        if let Entry::Vacant(seen) = seen.entry(part) {
            let stamp = look(&*self.source, seen.key());
            seen.insert(stamp);
        }
    }
}

impl AssetSource for Watched {
    fn name(&self) -> &str {
        self.source.name()
    }
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        self.note(path);
        self.source.read(path)
    }
    fn read_limited(&self, path: &AssetPath, max_bytes: usize) -> Result<Vec<u8>, AssetError> {
        self.note(path);
        self.source.read_limited(path, max_bytes)
    }
    fn exists(&self, path: &AssetPath) -> bool {
        self.note(path);
        self.source.exists(path)
    }
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        self.note_part(Part::Folder(folder.cloned(), recursive));
        self.source.list(folder, recursive)
    }
    fn folders(&self, folder: Option<&AssetPath>) -> Result<Vec<AssetPath>, AssetError> {
        self.note_part(Part::Folders(folder.cloned()));
        self.source.folders(folder)
    }
    fn stamp(&self, path: &AssetPath) -> Option<u64> {
        self.note(path);
        self.source.stamp(path)
    }
    fn disk_path(&self, path: &AssetPath) -> Option<PathBuf> {
        self.source.disk_path(path)
    }
    fn watch_root(&self) -> Option<&Path> {
        self.source.watch_root()
    }
}

/// The files that something was made of, see [`AssetFiles::watch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    id: u64,
    parts: BTreeMap<Part, Option<u64>>,
}

impl Seen {
    /// Whether all of them are as they were.
    pub fn is_current(&self, files: &AssetFiles) -> bool {
        let now = files.now();
        let same = |(part, stamp): (&Part, &Option<u64>)| look(&*now.source, part) == *stamp;
        now.id == self.id && self.parts.iter().all(same)
    }

    /// Takes them as they are now: for who changed them itself.
    pub fn renew(&mut self, files: &AssetFiles) {
        let now = files.now();
        self.id = now.id;
        for (part, stamp) in &mut self.parts {
            *stamp = look(&*now.source, part);
        }
    }
}

/// How long a file is trusted before it is looked at again.
const RECHECK: Duration = Duration::from_secs(1);

struct Made<T> {
    content: Result<T, String>,
    seen: Seen,
    looked: Instant,
    /// [`drafts::changes`] when it was looked at.
    drafts: u64,
    revision: u64,
}

/// What was made of files, by path. It is made again when one of the files it
/// was made of changes, which is looked at once a second at most.
pub struct AssetCache<T> {
    entries: HashMap<String, Made<T>>,
    rechecks: bool,
    revision: u64,
}

impl<T> Default for AssetCache<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            rechecks: true,
            revision: 0,
        }
    }
}

/// What an [`AssetCache`] has of a file.
pub struct Cached<'a, T> {
    /// What was made of it, or why that failed.
    pub content: &'a Result<T, String>,
    /// Another number each time it is made again.
    pub revision: u64,
    /// Whether this call made it.
    pub is_new: bool,
}

impl<T> AssetCache<T> {
    /// One that trusts what it could read until the files come from
    /// elsewhere, and looks again only for what it could not: for files that
    /// are many and large.
    pub fn lasting() -> Self {
        Self {
            rechecks: false,
            ..Self::default()
        }
    }

    /// What `read` makes of `path`. It may read other files too, through the
    /// files it is given; they count as well.
    pub fn get(
        &mut self,
        files: &AssetFiles,
        path: &str,
        read: impl FnOnce(&AssetFiles, &str) -> Result<T, String>,
    ) -> Cached<'_, T> {
        self.get_with_clock(files, path, read, drafts::changes(), Instant::now)
    }

    // Supply the clock and draft generation privately so tests can exercise
    // the exact recheck boundary without sleeping or racing another draft test.
    // Production still samples the clock where the cache did before.
    fn get_with_clock(
        &mut self,
        files: &AssetFiles,
        path: &str,
        read: impl FnOnce(&AssetFiles, &str) -> Result<T, String>,
        drafts: u64,
        now: impl Fn() -> Instant,
    ) -> Cached<'_, T> {
        let is_new = match self.entries.get_mut(path) {
            None => true,
            Some(e) if e.seen.id != files.id() => true,
            Some(e) => {
                let sure = !self.rechecks && e.content.is_ok();
                if e.drafts == drafts
                    && (sure || now().saturating_duration_since(e.looked) < RECHECK)
                {
                    false
                } else {
                    (e.looked, e.drafts) = (now(), drafts);
                    !e.seen.is_current(files)
                }
            }
        };
        if is_new {
            let (content, seen) = files.watch(|files| read(files, path));
            self.revision += 1;
            let entry = Made {
                content,
                seen,
                looked: now(),
                drafts,
                revision: self.revision,
            };
            self.entries.insert(path.to_owned(), entry);
        }
        let entry = &self.entries[path];
        files.note(&entry.seen);
        Cached {
            content: &entry.content,
            revision: entry.revision,
            is_new,
        }
    }

    /// What it has of `path`, without a look at the file.
    pub fn peek(&self, path: &str) -> Option<&T> {
        self.entries.get(path)?.content.as_ref().ok()
    }

    /// All it has, by path.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Result<T, String>)> {
        self.entries.iter().map(|(p, e)| (p.as_str(), &e.content))
    }

    /// Why files could not be used, by path.
    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.iter()
            .filter_map(|(path, content)| Some((path, content.as_ref().err()?.as_str())))
    }

    /// Forgets the paths for which `keep` is false.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.entries.retain(|path, _| keep(path));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

struct Ahead<T> {
    path: String,
    seen: Seen,
    content: T,
}

/// What was made of files ahead of time, on another thread, and that nobody
/// has asked for yet. When there are more than `most`, the oldest go.
pub struct ReadAhead<T> {
    files: Mutex<Vec<Ahead<T>>>,
    most: usize,
}

impl<T> ReadAhead<T> {
    pub const fn new(most: usize) -> Self {
        Self {
            files: Mutex::new(Vec::new()),
            most,
        }
    }

    /// Keeps what `read` makes of `path`, unless it is here already.
    pub fn read(
        &self,
        files: &AssetFiles,
        path: &str,
        read: impl FnOnce(&AssetFiles, &str) -> Option<T>,
    ) {
        let id = files.id();
        let is_it = |a: &Ahead<T>| a.path == path && a.seen.id == id;
        let known = self
            .lock()
            .iter()
            .find(|a| is_it(a))
            .map(|a| a.seen.clone());
        if known.is_some_and(|seen| seen.is_current(files)) {
            return;
        }
        if let (Some(content), seen) = files.watch(|files| read(files, path)) {
            let mut all = self.lock();
            all.retain(|a| !is_it(a));
            let path = path.to_owned();
            all.push(Ahead {
                path,
                seen,
                content,
            });
            let over = all.len().saturating_sub(self.most);
            all.drain(..over);
        }
    }

    /// Hands over what was made of `path`, unless it has changed since.
    pub fn take(&self, files: &AssetFiles, path: &str) -> Option<T> {
        let id = files.id();
        let mut all = self.lock();
        let at = all.iter().position(|a| a.path == path && a.seen.id == id)?;
        let found = all.remove(at);
        drop(all);
        files.note(&found.seen);
        found.seen.is_current(files).then_some(found.content)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Ahead<T>>> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one @sub/b.txt").unwrap();
        let files = AssetFiles::folder(dir.path());
        let mut cache = AssetCache::default();
        let start = Instant::now();
        let at = |ms| move || start + Duration::from_millis(ms);
        // Unrelated drafts elsewhere in this test process must not affect the
        // file-recheck interval being exercised.
        let drafts = drafts::changes();

        let first = cache.get_with_clock(&files, "a.txt", whole, drafts, at(0));
        assert!(first.is_new && first.content.is_err());
        let revision = first.revision;

        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let dependency = dir.path().join("sub/b.txt");
        std::fs::write(&dependency, "two").unwrap();
        let cached = cache.get_with_clock(&files, "a.txt", whole, drafts, at(999));
        assert!(!cached.is_new && cached.content.is_err());
        assert_eq!(cached.revision, revision);
        let found = cache.get_with_clock(&files, "a.txt", whole, drafts, at(1000));
        assert!(found.is_new);
        assert_eq!(found.content.as_deref(), Ok("onetwo"));
        assert_ne!(found.revision, revision);
        let revision = found.revision;

        // A second edit is invisible until the next recheck, then rebuilt.
        std::fs::write(&dependency, "three").unwrap();
        let cached = cache.get_with_clock(&files, "a.txt", whole, drafts, at(1999));
        assert!(!cached.is_new);
        assert_eq!(cached.content.as_deref(), Ok("onetwo"));
        assert_eq!(cached.revision, revision);
        let edited = cache.get_with_clock(&files, "a.txt", whole, drafts, at(2000));
        assert!(edited.is_new);
        assert_eq!(edited.content.as_deref(), Ok("onethree"));
        assert_ne!(edited.revision, revision);
        let revision = edited.revision;

        // On the next recheck an unchanged dependency must not rebuild.
        let unchanged = cache.get_with_clock(
            &files,
            "a.txt",
            |_, _| panic!("unchanged asset rebuilt"),
            drafts,
            at(3000),
        );
        assert!(!unchanged.is_new);
        assert_eq!(unchanged.content.as_deref(), Ok("onethree"));
        assert_eq!(unchanged.revision, revision);
    }
}
