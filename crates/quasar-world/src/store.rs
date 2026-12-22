//! Persistence: codecs turn cell data into bytes, stores keep the bytes.
//!
//! Codecs and stores are separate so a game can pair its own format (a
//! Minecraft region/NBT codec, a compressed voxel codec) with any store, and
//! tests can use [`MemoryStore`]. Every listing is in cell order.

use crate::cell::Cell;
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

/// A persistence failure.
#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    /// Bytes the codec could not decode.
    Corrupt {
        level: String,
        cell: Cell,
        reason: String,
    },
    /// A level name that cannot be used as a path component.
    BadLevelName(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(e) => write!(f, "{e}"),
            StoreError::Corrupt {
                level,
                cell,
                reason,
            } => write!(f, "cell {cell} in level {level} is corrupt: {reason}"),
            StoreError::BadLevelName(name) => write!(f, "bad level name {name:?}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

/// Turns cell data into bytes and back.
pub trait CellCodec {
    type Data;
    fn encode(&self, data: &Self::Data) -> Vec<u8>;
    fn decode(&self, bytes: &[u8]) -> Result<Self::Data, String>;
}

/// Encodes cell data as JSON. Handy for tools and tests; games with large
/// cells use a binary codec.
pub struct JsonCodec<T>(PhantomData<fn() -> T>);

impl<T> Default for JsonCodec<T> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<T: Serialize + DeserializeOwned> CellCodec for JsonCodec<T> {
    type Data = T;

    fn encode(&self, data: &T) -> Vec<u8> {
        serde_json::to_vec(data).expect("cell data serializes")
    }

    fn decode(&self, bytes: &[u8]) -> Result<T, String> {
        serde_json::from_slice(bytes).map_err(|e| e.to_string())
    }
}

/// Keeps encoded cells by level name and cell.
pub trait CellStore {
    fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError>;
    fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError>;
    /// Removes a cell; returns whether it existed.
    fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError>;
    /// Every stored cell of a level, in cell order.
    fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError>;
    /// Makes every finished write durable (save points, shutdown). Stores
    /// that write durably at once keep the default, which does nothing.
    fn sync(&mut self) -> Result<(), StoreError> {
        Ok(())
    }
    /// Removes every cell of a level. The default deletes them one by one.
    fn clear(&mut self, level: &str) -> Result<(), StoreError> {
        for cell in self.cells(level)? {
            self.delete(level, cell)?;
        }
        Ok(())
    }
}

/// Makes the names in a directory durable: files that were created, renamed
/// or removed in it. File data has its own `sync_all`. Does nothing where
/// directories can't be synced (Windows).
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    let _ = dir;
    Ok(())
}

/// Writes a whole file so that a crash leaves the old one or the new one: a
/// temporary file beside it, synced, then renamed over it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// An in-memory store.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryStore {
    cells: BTreeMap<(String, Cell), Vec<u8>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CellStore for MemoryStore {
    fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.cells.get(&(level.to_owned(), cell)).cloned())
    }

    fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError> {
        self.cells.insert((level.to_owned(), cell), bytes.to_vec());
        Ok(())
    }

    fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError> {
        Ok(self.cells.remove(&(level.to_owned(), cell)).is_some())
    }

    fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
        Ok(self
            .cells
            .keys()
            .filter(|(l, _)| l == level)
            .map(|(_, c)| *c)
            .collect())
    }
}

/// A directory store: `<root>/<level>/<x>.<y>.<z>.cell`, written atomically
/// (temporary file, then rename). [`with_extension`](Self::with_extension)
/// names the files after what is in them, such as `json`.
#[derive(Debug, Clone)]
pub struct DirStore {
    root: PathBuf,
    extension: String,
}

impl DirStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            extension: "cell".into(),
        }
    }

    /// Ends the cells' file names with `.extension` instead of `.cell`.
    pub fn with_extension(mut self, extension: &str) -> Self {
        self.extension = extension.into();
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn level_dir(&self, level: &str) -> Result<PathBuf, StoreError> {
        let ok = !level.is_empty()
            && level != "."
            && level != ".."
            && level
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !ok {
            return Err(StoreError::BadLevelName(level.to_owned()));
        }
        Ok(self.root.join(level))
    }

    fn path(&self, level: &str, cell: Cell) -> Result<PathBuf, StoreError> {
        Ok(self.level_dir(level)?.join(format!(
            "{}.{}.{}.{}",
            cell.x, cell.y, cell.z, self.extension
        )))
    }
}

fn parse_cell_name(name: &str, extension: &str) -> Option<Cell> {
    let stem = name.strip_suffix(extension)?.strip_suffix('.')?;
    let mut parts = stem.split('.').map(|p| p.parse::<i32>().ok());
    let cell = Cell::new(parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(cell)
}

impl CellStore for DirStore {
    fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
        match fs::read(self.path(level, cell)?) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError> {
        let path = self.path(level, cell)?;
        fs::create_dir_all(path.parent().expect("level dir"))?;
        write_atomic(&path, bytes)?;
        Ok(())
    }

    fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError> {
        match fs::remove_file(self.path(level, cell)?) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
        let dir = self.level_dir(level)?;
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut cells = Vec::new();
        for entry in entries {
            let entry = entry?;
            if let Some(cell) = entry
                .file_name()
                .to_str()
                .and_then(|n| parse_cell_name(n, &self.extension))
            {
                cells.push(cell);
            }
        }
        cells.sort_unstable();
        Ok(cells)
    }
}

/// A codec paired with a store.
pub struct Persistence<C, S> {
    pub codec: C,
    pub store: S,
}

impl<C: CellCodec, S: CellStore> Persistence<C, S> {
    pub fn new(codec: C, store: S) -> Self {
        Self { codec, store }
    }

    pub fn save(&mut self, level: &str, cell: Cell, data: &C::Data) -> Result<(), StoreError> {
        let bytes = self.codec.encode(data);
        self.store.write(level, cell, &bytes)
    }

    pub fn load(&self, level: &str, cell: Cell) -> Result<Option<C::Data>, StoreError> {
        let Some(bytes) = self.store.read(level, cell)? else {
            return Ok(None);
        };
        self.codec
            .decode(&bytes)
            .map(Some)
            .map_err(|reason| StoreError::Corrupt {
                level: level.to_owned(),
                cell,
                reason,
            })
    }

    /// Loads a stored cell or builds it with `generate` (and saves nothing:
    /// generated cells are saved when they unload or the level saves).
    pub fn load_or(
        &self,
        level: &str,
        cell: Cell,
        generate: impl FnOnce(Cell) -> C::Data,
    ) -> Result<C::Data, StoreError> {
        Ok(match self.load(level, cell)? {
            Some(data) => data,
            None => generate(cell),
        })
    }

    /// Saves many cells in cell order.
    pub fn save_all<'a>(
        &mut self,
        level: &str,
        cells: impl IntoIterator<Item = (Cell, &'a C::Data)>,
    ) -> Result<usize, StoreError>
    where
        C::Data: 'a,
    {
        let mut cells: Vec<_> = cells.into_iter().collect();
        cells.sort_by_key(|(c, _)| *c);
        for (cell, data) in &cells {
            self.save(level, *cell, data)?;
        }
        Ok(cells.len())
    }
}
