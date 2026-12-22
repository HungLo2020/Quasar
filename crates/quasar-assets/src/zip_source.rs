//! Zip archives as asset sources.
use crate::{AssetError, AssetErrorKind, AssetPath, AssetSource, source::in_folder};
use std::{
    collections::BTreeMap,
    fmt, fs,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};
use zip::ZipArchive;

/// A zip file mounted as it is, without unpacking it: player-made packs,
/// mods. Only its table of contents is kept in memory. Files in it are
/// stored or deflated, which is what common zip tools write.
///
/// Entries whose name is no valid [`AssetPath`] (such as `../x`), symbolic
/// links and encrypted files are left out; see
/// [`skipped`](Self::skipped). Several threads can read at once.
#[derive(Clone)]
pub struct ZipSource {
    name: String,
    archive: ZipArchive<Shared>,
    entries: Arc<BTreeMap<AssetPath, Entry>>,
    skipped: Arc<Vec<String>>,
    max_file_bytes: usize,
}

#[derive(Clone, Copy)]
struct Entry {
    index: usize,
    size: u64,
}

impl ZipSource {
    /// Opens a zip file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AssetError> {
        let path = path.as_ref();
        let name = path.display().to_string();
        let file = fs::File::open(path)
            .map_err(|e| AssetError::new(AssetErrorKind::Io, format!("open {name}: {e}")))?;
        Self::new(name, file)
    }

    /// Reads a zip file that is in memory, such as an embedded one.
    pub fn from_bytes(
        name: impl Into<String>,
        bytes: impl Into<Vec<u8>>,
    ) -> Result<Self, AssetError> {
        Self::new(name.into(), io::Cursor::new(bytes.into()))
    }

    fn new(name: String, data: impl ReadSeek + 'static) -> Result<Self, AssetError> {
        let bad = |error: String| {
            let message = format!("read zip file {name}: {error}");
            AssetError::new(AssetErrorKind::Io, message)
        };
        let reader = Shared::new(Box::new(data)).map_err(|e| bad(e.to_string()))?;
        let archive = ZipArchive::new(reader).map_err(|e| bad(e.to_string()))?;
        let mut entries = BTreeMap::new();
        let mut skipped = Vec::new();
        for index in 0..archive.len() {
            let entry = archive
                .by_index_data(index)
                .map_err(|e| bad(e.to_string()))?;
            if entry.is_dir() {
                continue;
            }
            let shown = String::from_utf8_lossy(entry.name_raw()).into_owned();
            let path = entry.name().ok().and_then(|n| AssetPath::parse(n).ok());
            match path {
                Some(path) if !entry.is_symlink() && !entry.encrypted() => {
                    let size = entry.size();
                    entries.insert(path, Entry { index, size });
                }
                _ => skipped.push(shown),
            }
        }
        Ok(Self {
            name,
            archive,
            entries: Arc::new(entries),
            skipped: Arc::new(skipped),
            max_file_bytes: 256 * 1024 * 1024,
        })
    }

    /// The size limit of one unpacked file: 256 MiB if not set.
    pub fn with_max_file_bytes(mut self, bytes: usize) -> Self {
        self.max_file_bytes = bytes;
        self
    }

    /// How many files it offers.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether it offers no files.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Names of the entries that were left out, to warn the player about.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }
}

impl fmt::Debug for ZipSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZipSource")
            .field("name", &self.name)
            .field("files", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl AssetSource for ZipSource {
    fn name(&self) -> &str {
        &self.name
    }
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        self.read_limited(path, self.max_file_bytes)
    }
    fn read_limited(&self, path: &AssetPath, max_bytes: usize) -> Result<Vec<u8>, AssetError> {
        let entry = self
            .entries
            .get(path)
            .ok_or_else(|| AssetError::at(AssetErrorKind::NotFound, path, "not in the zip file"))?;
        let max_bytes = max_bytes.min(self.max_file_bytes);
        let too_large = || {
            let message = format!("larger than the limit of {max_bytes} bytes");
            AssetError::at(AssetErrorKind::Budget, path, message)
        };
        if entry.size > max_bytes as u64 {
            return Err(too_large());
        }
        let bad = |e: String| AssetError::at(AssetErrorKind::Io, path, e);
        // The clone shares the table of contents and the file, but has its
        // own place in it.
        let mut archive = self.archive.clone();
        let file = archive
            .by_index(entry.index)
            .map_err(|e| bad(e.to_string()))?;
        // The size is only what the archive says; a hostile one can unpack
        // to far more.
        let mut bytes = Vec::with_capacity((entry.size as usize).min(1 << 20));
        file.take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|e| bad(e.to_string()))?;
        if bytes.len() > max_bytes {
            return Err(too_large());
        }
        Ok(bytes)
    }
    fn exists(&self, path: &AssetPath) -> bool {
        self.entries.contains_key(path)
    }
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        Ok(in_folder(self.entries.keys(), folder, recursive))
    }
}

trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// One open file read from several places at once. Each clone has its own
/// position and buffer, and holds the file only while it fills the buffer.
struct Shared {
    file: Arc<Mutex<Box<dyn ReadSeek>>>,
    len: u64,
    /// Of the next byte, in the file.
    position: u64,
    buffer: Vec<u8>,
    /// Where `buffer` starts in the file.
    start: u64,
}

impl Shared {
    fn new(mut file: Box<dyn ReadSeek>) -> io::Result<Self> {
        let len = file.seek(SeekFrom::End(0))?;
        Ok(Self {
            file: Arc::new(Mutex::new(file)),
            len,
            position: 0,
            buffer: Vec::new(),
            start: 0,
        })
    }
}

impl Clone for Shared {
    fn clone(&self) -> Self {
        Self {
            file: self.file.clone(),
            len: self.len,
            position: self.position,
            buffer: Vec::new(),
            start: 0,
        }
    }
}

impl Read for Shared {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        const BUFFER: usize = 32 * 1024;
        let buffered = |s: &Self| {
            let from = usize::try_from(s.position.checked_sub(s.start)?).ok()?;
            s.buffer.get(from..).filter(|rest| !rest.is_empty())?;
            Some(from)
        };
        if out.is_empty() {
            return Ok(0);
        }
        let from = match buffered(self) {
            Some(from) => from,
            None => {
                let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
                file.seek(SeekFrom::Start(self.position))?;
                if out.len() >= BUFFER {
                    let read = file.read(out)?;
                    self.position += read as u64;
                    return Ok(read);
                }
                self.start = self.position;
                self.buffer.resize(BUFFER, 0);
                let read = file.read(&mut self.buffer);
                self.buffer.truncate(*read.as_ref().unwrap_or(&0));
                read?;
                0
            }
        };
        let read = out.len().min(self.buffer.len() - from);
        out[..read].copy_from_slice(&self.buffer[from..from + read]);
        self.position += read as u64;
        Ok(read)
    }
}

impl Seek for Shared {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(by) => self.len.checked_add_signed(by),
            SeekFrom::Current(by) => self.position.checked_add_signed(by),
        };
        self.position = position.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}
