//! Cooked asset bundles: a deterministic packed format with chunked random
//! access, checksums, size limits and optional LZ4 compression, plus
//! manifests for bundles kept outside Git (external stores, finished games).
//!
//! # Format (version 1, little-endian)
//!
//! ```text
//! header   64 bytes
//!   0  magic        b"QASSETBN"
//!   8  version      u32 (1)
//!   12 flags        u32 (0; unknown bits are rejected)
//!   16 entry_count  u32
//!   20 chunk_size   u32 (raw bytes per chunk)
//!   24 index_offset u64
//!   32 index_len    u64
//!   40 index_sum    u64 (FNV-1a 64 of the index)
//!   48 data_len     u64
//!   56 reserved     u64 (0)
//! data     chunks back to back, from byte 64
//! index    one record per entry, sorted by path:
//!   path_len u16, path (UTF-8, a valid AssetPath), stable_id u64,
//!   size u64, sum u64 (FNV-1a 64 of the whole entry), chunk_count u32,
//!   then per chunk: offset u64 (from the start of the file),
//!   stored_len u32, raw_len u32, codec u8 (0 = stored, 1 = LZ4 block),
//!   sum u64 (FNV-1a 64 of the stored bytes)
//!   every chunk but an entry's last holds chunk_size raw bytes
//! ```
//!
//! Writing is deterministic: the same files and options give the same
//! bytes (entries are sorted, nothing records time or machine). Readers
//! check every chunk and entry checksum, enforce [`BundleLimits`] before
//! allocating, and read only the chunks a range needs. Checksums detect
//! corruption; they are not signatures.
//!
//! Version policy: readers accept every version up to [`VERSION`] and
//! migrate older layouts in [`Bundle::open`]; newer versions are rejected
//! with a message naming both versions.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::path::{fnv1a64, fnv1a64_continue};
use crate::source::in_folder;
use crate::{AssetError, AssetErrorKind, AssetPath, AssetSource, StableId};

/// The bundle magic.
pub const MAGIC: &[u8; 8] = b"QASSETBN";
/// The newest format version this crate reads and the one it writes.
pub const VERSION: u32 = 1;
const HEADER: usize = 64;

/// How chunks are stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compression {
    /// Raw bytes.
    #[default]
    None,
    /// LZ4 blocks (feature `bundle-lz4`), kept only where they are smaller.
    Lz4,
}

/// Options for writing a bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BundleOptions {
    /// Raw bytes per chunk (the unit of random access and verification).
    pub chunk_size: u32,
    /// Chunk compression.
    pub compression: Compression,
}

impl Default for BundleOptions {
    fn default() -> Self {
        Self {
            chunk_size: 64 * 1024,
            compression: Compression::None,
        }
    }
}

/// Limits a reader enforces before allocating.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BundleLimits {
    /// Most entries.
    pub max_entries: u32,
    /// Largest entry (uncompressed).
    pub max_entry_bytes: u64,
    /// Largest index.
    pub max_index_bytes: u64,
    /// Largest chunk size.
    pub max_chunk_bytes: u32,
}

impl Default for BundleLimits {
    fn default() -> Self {
        Self {
            max_entries: 1 << 20,
            max_entry_bytes: 4 << 30,
            max_index_bytes: 256 << 20,
            max_chunk_bytes: 16 << 20,
        }
    }
}

fn bad(message: impl Into<String>) -> AssetError {
    AssetError::new(AssetErrorKind::Schema, message)
}

fn io(e: std::io::Error, what: &str) -> AssetError {
    AssetError::new(AssetErrorKind::Io, format!("{what}: {e}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Chunk {
    offset: u64,
    stored_len: u32,
    raw_len: u32,
    codec: u8,
    sum: u64,
}

/// One file in a bundle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleEntry {
    /// Its path.
    pub path: AssetPath,
    /// Its stable ID.
    pub id: StableId,
    /// Uncompressed size.
    pub size: u64,
    /// FNV-1a 64 of the uncompressed bytes.
    pub sum: u64,
    /// Bytes stored (after compression).
    pub stored: u64,
    chunks: Vec<Chunk>,
}

/// Builds a bundle in memory and writes it out.
#[derive(Clone, Debug, Default)]
pub struct BundleWriter {
    options: BundleOptions,
    files: BTreeMap<AssetPath, Vec<u8>>,
    /// Whose stable ID it is, for each file.
    ids: HashMap<StableId, AssetPath>,
}

/// What a written bundle holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BundleInfo {
    /// Entries.
    pub entries: u32,
    /// Uncompressed bytes.
    pub raw_bytes: u64,
    /// Bytes written.
    pub file_bytes: u64,
    /// FNV-1a 64 of the whole file.
    pub sum: u64,
}

impl BundleWriter {
    /// An empty bundle.
    pub fn new(options: BundleOptions) -> Result<Self, AssetError> {
        if options.chunk_size == 0 {
            return Err(AssetError::new(
                AssetErrorKind::Configuration,
                "chunk size must be positive",
            ));
        }
        if options.compression == Compression::Lz4 && !cfg!(feature = "bundle-lz4") {
            return Err(AssetError::new(
                AssetErrorKind::Configuration,
                "LZ4 compression needs the bundle-lz4 feature",
            ));
        }
        Ok(Self {
            options,
            files: BTreeMap::new(),
            ids: HashMap::new(),
        })
    }

    /// Adds (or replaces) a file.
    pub fn add(&mut self, path: impl AsRef<str>, bytes: Vec<u8>) -> Result<(), AssetError> {
        let path = AssetPath::parse(path)?;
        let id = path.stable_id();
        if let Some(other) = self.ids.get(&id).filter(|other| **other != path) {
            return Err(bad(format!(
                "stable ID collision between {} and {other}",
                path.as_str()
            )));
        }
        self.ids.insert(id, path.clone());
        self.files.insert(path, bytes);
        Ok(())
    }

    /// Adds every file under `root` (paths relative to it, `/`-separated).
    /// Symlinks and non-UTF-8 names are rejected rather than followed.
    pub fn add_dir(&mut self, root: impl AsRef<Path>) -> Result<usize, AssetError> {
        let root = root.as_ref();
        let mut stack = vec![PathBuf::new()];
        let mut added = 0;
        while let Some(rel) = stack.pop() {
            let dir = root.join(&rel);
            let mut entries: Vec<_> = fs::read_dir(&dir)
                .map_err(|e| io(e, &dir.display().to_string()))?
                .collect::<Result<_, _>>()
                .map_err(|e| io(e, &dir.display().to_string()))?;
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                let kind = entry
                    .file_type()
                    .map_err(|e| io(e, &entry.path().display().to_string()))?;
                let name = entry.file_name().into_string().map_err(|n| {
                    AssetError::invalid(format!("non-UTF-8 file name {}", n.to_string_lossy()))
                })?;
                let child = rel.join(&name);
                if kind.is_symlink() {
                    return Err(AssetError::invalid(format!(
                        "symlink {} is not bundled",
                        child.display()
                    )));
                } else if kind.is_dir() {
                    stack.push(child);
                } else {
                    let path = child
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    let bytes = fs::read(entry.path())
                        .map_err(|e| io(e, &entry.path().display().to_string()))?;
                    self.add(path, bytes)?;
                    added += 1;
                }
            }
        }
        Ok(added)
    }

    /// Files added so far.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether no file was added.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Serializes the bundle.
    pub fn to_bytes(&self) -> Vec<u8> {
        let chunk_size = self.options.chunk_size as usize;
        let mut data = Vec::new();
        let mut index = Vec::new();
        for (path, bytes) in &self.files {
            let p = path.as_str().as_bytes();
            index.extend_from_slice(&(p.len() as u16).to_le_bytes());
            index.extend_from_slice(p);
            index.extend_from_slice(&path.stable_id().0.to_le_bytes());
            index.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            index.extend_from_slice(&fnv1a64(bytes).to_le_bytes());
            let chunks: Vec<&[u8]> = bytes.chunks(chunk_size).collect();
            index.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
            for raw in chunks {
                let (codec, stored) = self.encode(raw);
                index.extend_from_slice(&((HEADER + data.len()) as u64).to_le_bytes());
                index.extend_from_slice(&(stored.len() as u32).to_le_bytes());
                index.extend_from_slice(&(raw.len() as u32).to_le_bytes());
                index.push(codec);
                index.extend_from_slice(&fnv1a64(&stored).to_le_bytes());
                data.extend_from_slice(&stored);
            }
        }
        let mut out = Vec::with_capacity(HEADER + data.len() + index.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(self.files.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.options.chunk_size.to_le_bytes());
        out.extend_from_slice(&((HEADER + data.len()) as u64).to_le_bytes());
        out.extend_from_slice(&(index.len() as u64).to_le_bytes());
        out.extend_from_slice(&fnv1a64(&index).to_le_bytes());
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(&data);
        out.extend_from_slice(&index);
        out
    }

    fn encode(&self, raw: &[u8]) -> (u8, Vec<u8>) {
        #[cfg(feature = "bundle-lz4")]
        if self.options.compression == Compression::Lz4 {
            let mut packed = vec![0u8; lz4_flex::block::get_maximum_output_size(raw.len())];
            if let Ok(n) = lz4_flex::block::compress_into(raw, &mut packed)
                && n < raw.len()
            {
                packed.truncate(n);
                return (1, packed);
            }
        }
        (0, raw.to_vec())
    }

    /// Writes the bundle to a file.
    pub fn write(&self, path: impl AsRef<Path>) -> Result<BundleInfo, AssetError> {
        let bytes = self.to_bytes();
        let path = path.as_ref();
        fs::write(path, &bytes).map_err(|e| io(e, &path.display().to_string()))?;
        Ok(BundleInfo {
            entries: self.files.len() as u32,
            raw_bytes: self.files.values().map(|b| b.len() as u64).sum(),
            file_bytes: bytes.len() as u64,
            sum: fnv1a64(&bytes),
        })
    }
}

trait ReadAt: Send {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> std::io::Result<()>;
    fn len(&mut self) -> std::io::Result<u64>;
}

impl ReadAt for fs::File {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        self.seek(SeekFrom::Start(offset))?;
        self.read_exact(buf)
    }
    fn len(&mut self) -> std::io::Result<u64> {
        Ok(self.metadata()?.len())
    }
}

impl ReadAt for std::io::Cursor<Vec<u8>> {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        self.seek(SeekFrom::Start(offset))?;
        self.read_exact(buf)
    }
    fn len(&mut self) -> std::io::Result<u64> {
        Ok(self.get_ref().len() as u64)
    }
}

/// An open bundle. Reads go to the file on demand; only the index is kept
/// in memory.
pub struct Bundle {
    name: String,
    file: Mutex<Box<dyn ReadAt>>,
    entries: BTreeMap<AssetPath, BundleEntry>,
    by_id: BTreeMap<StableId, AssetPath>,
    version: u32,
    chunk_size: u32,
    limits: BundleLimits,
}

struct Cursor<'a> {
    b: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], AssetError> {
        let (head, rest) = self
            .b
            .split_at_checked(n)
            .ok_or_else(|| bad("truncated bundle index"))?;
        self.b = rest;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8, AssetError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, AssetError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, AssetError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, AssetError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
}

impl Bundle {
    /// Opens a bundle file with default limits.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AssetError> {
        Self::open_with(path, BundleLimits::default())
    }

    /// Opens a bundle file.
    pub fn open_with(path: impl AsRef<Path>, limits: BundleLimits) -> Result<Self, AssetError> {
        let path = path.as_ref();
        let file = fs::File::open(path).map_err(|e| io(e, &path.display().to_string()))?;
        let name = path
            .file_name()
            .map_or_else(|| "bundle".into(), |n| n.to_string_lossy().into_owned());
        Self::from_reader(name, Box::new(file), limits)
    }

    /// Opens a bundle held in memory.
    pub fn from_bytes(name: &str, bytes: Vec<u8>) -> Result<Self, AssetError> {
        Self::from_reader(
            name.to_string(),
            Box::new(std::io::Cursor::new(bytes)),
            BundleLimits::default(),
        )
    }

    fn from_reader(
        name: String,
        mut file: Box<dyn ReadAt>,
        limits: BundleLimits,
    ) -> Result<Self, AssetError> {
        let file_len = file.len().map_err(|e| io(e, &name))?;
        if file_len < HEADER as u64 {
            return Err(bad(format!("{name}: too short to be a bundle")));
        }
        let mut header = [0u8; HEADER];
        file.read_at(0, &mut header).map_err(|e| io(e, &name))?;
        if &header[..8] != MAGIC {
            return Err(bad(format!("{name}: not a Quasar asset bundle")));
        }
        let mut h = Cursor { b: &header[8..] };
        let version = h.u32()?;
        if version == 0 || version > VERSION {
            return Err(bad(format!(
                "{name}: bundle version {version} is not supported (this reader handles 1..={VERSION})"
            )));
        }
        let flags = h.u32()?;
        if flags != 0 {
            return Err(bad(format!("{name}: unknown flags {flags:#x}")));
        }
        let count = h.u32()?;
        let chunk_size = h.u32()?;
        let (index_offset, index_len, index_sum, data_len) =
            (h.u64()?, h.u64()?, h.u64()?, h.u64()?);
        if count > limits.max_entries {
            return Err(AssetError::new(
                AssetErrorKind::Budget,
                format!("{name}: {count} entries exceed the limit"),
            ));
        }
        if index_len > limits.max_index_bytes || chunk_size > limits.max_chunk_bytes {
            return Err(AssetError::new(
                AssetErrorKind::Budget,
                format!("{name}: index or chunk size exceeds the limit"),
            ));
        }
        if (HEADER as u64).checked_add(data_len) != Some(index_offset)
            || index_offset.checked_add(index_len) != Some(file_len)
        {
            return Err(bad(format!("{name}: section sizes do not match the file")));
        }
        let mut index = vec![0u8; index_len as usize];
        file.read_at(index_offset, &mut index)
            .map_err(|e| io(e, &name))?;
        if fnv1a64(&index) != index_sum {
            return Err(bad(format!("{name}: index checksum mismatch")));
        }
        let mut c = Cursor { b: &index };
        let mut entries = BTreeMap::new();
        let mut by_id = BTreeMap::new();
        for _ in 0..count {
            let len = c.u16()? as usize;
            let text = std::str::from_utf8(c.take(len)?).map_err(|_| bad("non-UTF-8 path"))?;
            let path = AssetPath::parse(text)?;
            let id = StableId(c.u64()?);
            if id != path.stable_id() {
                return Err(bad(format!("{name}: wrong stable ID for {text}")));
            }
            let size = c.u64()?;
            if size > limits.max_entry_bytes {
                return Err(AssetError::at(
                    AssetErrorKind::Budget,
                    &path,
                    "entry exceeds the size limit",
                ));
            }
            let sum = c.u64()?;
            let n = c.u32()?;
            let mut chunks = Vec::with_capacity((n as usize).min(1 << 16));
            let mut raw_total = 0u64;
            for i in 0..n {
                let chunk = Chunk {
                    offset: c.u64()?,
                    stored_len: c.u32()?,
                    raw_len: c.u32()?,
                    codec: c.u8()?,
                    sum: c.u64()?,
                };
                let end = chunk.offset.checked_add(u64::from(chunk.stored_len));
                if chunk.offset < HEADER as u64
                    || end.is_none_or(|e| e > index_offset)
                    || chunk.raw_len > chunk_size
                    // Where a chunk begins follows from its number.
                    || (chunk.raw_len != chunk_size && i + 1 < n)
                    || (chunk.codec == 0 && chunk.stored_len != chunk.raw_len)
                    || chunk.codec > 1
                {
                    return Err(bad(format!("{name}: bad chunk in {text}")));
                }
                raw_total += u64::from(chunk.raw_len);
                chunks.push(chunk);
            }
            if raw_total != size {
                return Err(bad(format!("{name}: chunk sizes do not add up for {text}")));
            }
            let stored = chunks.iter().map(|c| u64::from(c.stored_len)).sum();
            if by_id.insert(id, path.clone()).is_some() {
                return Err(bad(format!("{name}: duplicate stable ID {id}")));
            }
            entries.insert(
                path.clone(),
                BundleEntry {
                    path,
                    id,
                    size,
                    sum,
                    stored,
                    chunks,
                },
            );
        }
        if !c.b.is_empty() {
            return Err(bad(format!("{name}: trailing bytes after the index")));
        }
        Ok(Self {
            name,
            file: Mutex::new(file),
            entries,
            by_id,
            version,
            chunk_size,
            limits,
        })
    }

    /// The bundle's name (its file name).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The format version it was written with.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// Raw bytes per chunk.
    pub fn chunk_size(&self) -> u32 {
        self.chunk_size
    }

    /// Entries, sorted by path.
    pub fn entries(&self) -> impl Iterator<Item = &BundleEntry> {
        self.entries.values()
    }

    /// An entry by path.
    pub fn entry(&self, path: &AssetPath) -> Option<&BundleEntry> {
        self.entries.get(path)
    }

    /// The path with a stable ID.
    pub fn path_of(&self, id: StableId) -> Option<&AssetPath> {
        self.by_id.get(&id)
    }

    fn chunk(&self, entry: &BundleEntry, i: usize) -> Result<Vec<u8>, AssetError> {
        let c = entry.chunks[i];
        let mut stored = vec![0u8; c.stored_len as usize];
        self.file
            .lock()
            .map_err(|_| AssetError::new(AssetErrorKind::Io, "bundle reader poisoned"))?
            .read_at(c.offset, &mut stored)
            .map_err(|e| io(e, &self.name))?;
        if fnv1a64(&stored) != c.sum {
            return Err(AssetError::at(
                AssetErrorKind::Schema,
                &entry.path,
                format!("chunk {i} checksum mismatch"),
            ));
        }
        match c.codec {
            0 => Ok(stored),
            #[cfg(feature = "bundle-lz4")]
            1 => {
                let mut raw = vec![0u8; c.raw_len as usize];
                let n = lz4_flex::block::decompress_into(&stored, &mut raw).map_err(|e| {
                    AssetError::at(
                        AssetErrorKind::Schema,
                        &entry.path,
                        format!("chunk {i}: {e}"),
                    )
                })?;
                if n != raw.len() {
                    return Err(AssetError::at(
                        AssetErrorKind::Schema,
                        &entry.path,
                        format!("chunk {i} has the wrong size"),
                    ));
                }
                Ok(raw)
            }
            _ => Err(AssetError::at(
                AssetErrorKind::Configuration,
                &entry.path,
                "LZ4 chunks need the bundle-lz4 feature",
            )),
        }
    }

    fn find(&self, path: &AssetPath) -> Result<&BundleEntry, AssetError> {
        self.entries
            .get(path)
            .ok_or_else(|| AssetError::at(AssetErrorKind::NotFound, path, "not in bundle"))
    }

    /// Reads a whole entry, checking every chunk and the entry checksum.
    pub fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        let entry = self.find(path)?;
        let mut out = Vec::with_capacity(entry.size as usize);
        for i in 0..entry.chunks.len() {
            out.extend_from_slice(&self.chunk(entry, i)?);
        }
        if fnv1a64(&out) != entry.sum {
            return Err(AssetError::at(
                AssetErrorKind::Schema,
                path,
                "entry checksum mismatch",
            ));
        }
        Ok(out)
    }

    /// Reads `len` bytes from `offset` of an entry, touching only the
    /// chunks that hold them (each chunk is still checked).
    pub fn read_range(
        &self,
        path: &AssetPath,
        offset: u64,
        len: u64,
    ) -> Result<Vec<u8>, AssetError> {
        let entry = self.find(path)?;
        let end = offset
            .checked_add(len)
            .filter(|e| *e <= entry.size)
            .ok_or_else(|| AssetError::at(AssetErrorKind::NotFound, path, "range past the end"))?;
        let size = u64::from(self.chunk_size);
        let mut out = Vec::with_capacity(len as usize);
        if len == 0 {
            return Ok(out);
        }
        for i in (offset / size) as usize..=((end - 1) / size) as usize {
            let chunk = self.chunk(entry, i)?;
            let start = i as u64 * size;
            let from = offset.saturating_sub(start) as usize;
            let to = ((end - start) as usize).min(chunk.len());
            out.extend_from_slice(&chunk[from..to]);
        }
        Ok(out)
    }

    /// Reads and checks every entry. Returns the problems found.
    pub fn verify(&self) -> Vec<AssetError> {
        self.entries
            .keys()
            .filter_map(|p| self.read(p).err())
            .collect()
    }

    /// Writes every entry under `dir`.
    pub fn extract(&self, dir: impl AsRef<Path>) -> Result<usize, AssetError> {
        let dir = dir.as_ref();
        for path in self.entries.keys() {
            let bytes = self.read(path)?;
            let target = dir.join(path.to_path_buf());
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| io(e, &parent.display().to_string()))?;
            }
            let mut f =
                fs::File::create(&target).map_err(|e| io(e, &target.display().to_string()))?;
            f.write_all(&bytes)
                .map_err(|e| io(e, &target.display().to_string()))?;
        }
        Ok(self.entries.len())
    }

    /// The limits it was opened with.
    pub fn limits(&self) -> BundleLimits {
        self.limits
    }
}

/// A bundle mounted as an [`AssetSource`].
#[derive(Clone)]
pub struct BundleSource(Arc<Bundle>);

impl BundleSource {
    /// Wraps an open bundle.
    pub fn new(bundle: Bundle) -> Self {
        Self(Arc::new(bundle))
    }

    /// The bundle.
    pub fn bundle(&self) -> &Bundle {
        &self.0
    }
}

impl AssetSource for BundleSource {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        self.0.read(path)
    }
    fn read_limited(&self, path: &AssetPath, max_bytes: usize) -> Result<Vec<u8>, AssetError> {
        let entry = self.0.find(path)?;
        if entry.size > max_bytes as u64 {
            return Err(AssetError::at(
                AssetErrorKind::Budget,
                path,
                "entry exceeds read budget",
            ));
        }
        self.0.read(path)
    }
    fn exists(&self, path: &AssetPath) -> bool {
        self.0.entries.contains_key(path)
    }
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        Ok(in_folder(self.0.entries.keys(), folder, recursive))
    }
}

/// One bundle in a [`Manifest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestBundle {
    /// File name of the bundle.
    pub name: String,
    /// Where to get it when it is not next to the manifest (for example a
    /// URL in an external large-asset store). `None` means local.
    pub location: Option<String>,
    /// File size.
    pub size: u64,
    /// FNV-1a 64 of the file.
    pub sum: u64,
    /// Entries.
    pub entries: u32,
}

/// The list of bundles a game ships (`assets.manifest.json`), so large
/// assets can live outside Git and be checked after download.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    /// Bundles, sorted by name.
    pub bundles: Vec<ManifestBundle>,
}

/// A problem found by [`Manifest::verify`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestProblem {
    /// The file is not present (for external bundles: not downloaded).
    Missing(String),
    /// Present, but its size or checksum differs.
    Mismatch(String),
    /// Present, but the bundle fails its own checks.
    Corrupt(String, String),
}

impl Manifest {
    /// Describes every `*.qbundle` file in `dir`.
    pub fn from_dir(dir: impl AsRef<Path>) -> Result<Self, AssetError> {
        let dir = dir.as_ref();
        let mut bundles = Vec::new();
        let mut names: Vec<_> = fs::read_dir(dir)
            .map_err(|e| io(e, &dir.display().to_string()))?
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".qbundle"))
            .collect();
        names.sort();
        for name in names {
            let bytes = fs::read(dir.join(&name)).map_err(|e| io(e, &name))?;
            let bundle = Bundle::from_bytes(&name, bytes.clone())?;
            bundles.push(ManifestBundle {
                name,
                location: None,
                size: bytes.len() as u64,
                sum: fnv1a64(&bytes),
                entries: bundle.entries.len() as u32,
            });
        }
        Ok(Self { bundles })
    }

    /// The manifest as JSON (stable key order).
    pub fn to_json(&self) -> String {
        let bundles: Vec<serde_json::Value> = self
            .bundles
            .iter()
            .map(|b| {
                let mut m = serde_json::Map::new();
                m.insert("name".into(), b.name.clone().into());
                if let Some(l) = &b.location {
                    m.insert("location".into(), l.clone().into());
                }
                m.insert("size".into(), b.size.into());
                m.insert("sum".into(), format!("fnv1a64:{:016x}", b.sum).into());
                m.insert("entries".into(), b.entries.into());
                serde_json::Value::Object(m)
            })
            .collect();
        let doc = serde_json::json!({ "format": 1, "bundles": bundles });
        serde_json::to_string_pretty(&doc).expect("manifest serializes") + "\n"
    }

    /// Parses a manifest.
    pub fn from_json(text: &str) -> Result<Self, AssetError> {
        let doc: serde_json::Value =
            serde_json::from_str(text).map_err(|e| bad(format!("manifest: {e}")))?;
        if doc["format"] != 1 {
            return Err(bad("manifest: unsupported format"));
        }
        let list = doc["bundles"]
            .as_array()
            .ok_or_else(|| bad("manifest: bundles must be a list"))?;
        let mut bundles = Vec::new();
        for b in list {
            let name = b["name"].as_str().ok_or_else(|| bad("manifest: name"))?;
            if name.contains('/') || name.contains('\\') || name.starts_with('.') {
                return Err(bad(format!("manifest: unsafe bundle name {name}")));
            }
            let sum = b["sum"]
                .as_str()
                .and_then(|s| s.strip_prefix("fnv1a64:"))
                .and_then(|s| u64::from_str_radix(s, 16).ok())
                .ok_or_else(|| bad(format!("manifest: sum of {name}")))?;
            bundles.push(ManifestBundle {
                name: name.to_string(),
                location: b["location"].as_str().map(str::to_string),
                size: b["size"]
                    .as_u64()
                    .ok_or_else(|| bad(format!("manifest: size of {name}")))?,
                sum,
                entries: b["entries"].as_u64().unwrap_or(0) as u32,
            });
        }
        bundles.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self { bundles })
    }

    /// Checks the bundles present in `dir` against the manifest.
    pub fn verify(&self, dir: impl AsRef<Path>) -> Vec<ManifestProblem> {
        let dir = dir.as_ref();
        let mut problems = Vec::new();
        for b in &self.bundles {
            let Ok(bytes) = fs::read(dir.join(&b.name)) else {
                problems.push(ManifestProblem::Missing(b.name.clone()));
                continue;
            };
            if bytes.len() as u64 != b.size || fnv1a64(&bytes) != b.sum {
                problems.push(ManifestProblem::Mismatch(b.name.clone()));
                continue;
            }
            match Bundle::from_bytes(&b.name, bytes) {
                Ok(bundle) => {
                    if let Some(e) = bundle.verify().into_iter().next() {
                        problems.push(ManifestProblem::Corrupt(b.name.clone(), e.to_string()));
                    }
                }
                Err(e) => problems.push(ManifestProblem::Corrupt(b.name.clone(), e.to_string())),
            }
        }
        problems
    }
}

/// FNV-1a 64 over several slices (for callers hashing a file in parts).
pub fn checksum(parts: &[&[u8]]) -> u64 {
    parts
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |h, p| fnv1a64_continue(h, p))
}
