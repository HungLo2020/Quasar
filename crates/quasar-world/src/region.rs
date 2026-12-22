//! A packed multi-cell store: many cells per container file.
//!
//! [`DirStore`](crate::DirStore) writes one file per cell, which for a large
//! streamed world means hundreds of thousands of small files.
//! [`RegionStore`] groups cells into region files of
//! [`RegionShape`] cells each (32 x 1 x 32 by default, for chunk columns).
//! The format is Quasar's own (not any game's); cell bytes come from the
//! game's codec, so compression stays the codec's choice.
//!
//! # File format (version 1)
//!
//! `<root>/<level>/r.<rx>.<ry>.<rz>.qreg`, all numbers little-endian:
//!
//! * Header, 32 bytes: magic `QREG`, version `u32`, the shape's x, y and z
//!   `u32`, the sector size `u32`, 8 reserved bytes.
//! * A table of one 24-byte entry per cell (x fastest, then z, then y):
//!   first sector `u32`, sector count `u32`, byte length `u32`, flags `u32`
//!   (bit 0: stored in the overflow file), timestamp `u64` (seconds since
//!   the Unix epoch of the last write). An entry of zeros is an empty cell.
//! * Cell data, each cell in a run of whole sectors after the table.
//!
//! A cell larger than [`RegionStore::max_in_region`] goes to its own
//! overflow file, `<root>/<level>/c.<x>.<y>.<z>.qcell`, and its entry only
//! carries the flag, length and timestamp.
//!
//! Writes are copy-on-write per cell: new data goes to a free run of
//! sectors that does not overlap the old one (reusing freed space before
//! growing the file), and only then does the table entry move to it, so a
//! crash mid-write leaves the old cell intact. A cell that grows past its
//! run is relocated the same way. [`CellStore::sync`] syncs open files.

use crate::cell::Cell;
use crate::store::{CellStore, StoreError, sync_dir, write_atomic};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 4] = b"QREG";
const VERSION: u32 = 1;
const HEADER: u64 = 32;
const ENTRY: u64 = 24;
const OVERFLOW: u32 = 1;

/// Cells per region file along each axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionShape {
    pub x: u32,
    pub y: u32,
    pub z: u32,
}

impl RegionShape {
    /// `x` by `z` chunk columns in one layer (Minecraft's regions are 32 x 32).
    pub const fn columns(x: u32, z: u32) -> Self {
        Self { x, y: 1, z }
    }

    fn cells(self) -> usize {
        (self.x * self.y * self.z) as usize
    }

    /// The region holding `cell` and the cell's index in its table.
    fn locate(self, cell: Cell) -> ([i32; 3], usize) {
        let (sx, sy, sz) = (self.x as i32, self.y as i32, self.z as i32);
        let region = [
            cell.x.div_euclid(sx),
            cell.y.div_euclid(sy),
            cell.z.div_euclid(sz),
        ];
        let (lx, ly, lz) = (
            cell.x.rem_euclid(sx) as usize,
            cell.y.rem_euclid(sy) as usize,
            cell.z.rem_euclid(sz) as usize,
        );
        (
            region,
            lx + lz * self.x as usize + ly * (self.x * self.z) as usize,
        )
    }

    fn cell_at(self, region: [i32; 3], index: usize) -> Cell {
        let plane = (self.x * self.z) as usize;
        let ly = index / plane;
        let lz = (index % plane) / self.x as usize;
        let lx = index % self.x as usize;
        Cell::new(
            region[0] * self.x as i32 + lx as i32,
            region[1] * self.y as i32 + ly as i32,
            region[2] * self.z as i32 + lz as i32,
        )
    }
}

impl Default for RegionShape {
    fn default() -> Self {
        Self::columns(32, 32)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Entry {
    sector: u32,
    sectors: u32,
    length: u32,
    flags: u32,
    timestamp: u64,
}

impl Entry {
    fn is_empty(&self) -> bool {
        self.length == 0 && self.flags == 0
    }

    fn encode(&self) -> [u8; ENTRY as usize] {
        let mut out = [0u8; ENTRY as usize];
        out[0..4].copy_from_slice(&self.sector.to_le_bytes());
        out[4..8].copy_from_slice(&self.sectors.to_le_bytes());
        out[8..12].copy_from_slice(&self.length.to_le_bytes());
        out[12..16].copy_from_slice(&self.flags.to_le_bytes());
        out[16..24].copy_from_slice(&self.timestamp.to_le_bytes());
        out
    }

    fn decode(bytes: &[u8]) -> Self {
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().expect("4"));
        Self {
            sector: u32_at(0),
            sectors: u32_at(4),
            length: u32_at(8),
            flags: u32_at(12),
            timestamp: u64::from_le_bytes(bytes[16..24].try_into().expect("8")),
        }
    }
}

struct Region {
    file: File,
    entries: Vec<Entry>,
    /// Sectors in use (the header's included).
    used: Vec<bool>,
    dirty: bool,
}

/// A [`CellStore`] that packs cells into region files (see the module docs).
pub struct RegionStore {
    root: PathBuf,
    shape: RegionShape,
    sector: u32,
    max_in_region: usize,
    open: BTreeMap<(String, [i32; 3]), Region>,
    max_open: usize,
}

fn corrupt(path: &Path, reason: &str) -> StoreError {
    StoreError::Io(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{}: {reason}", path.display()),
    ))
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl RegionStore {
    /// A store under `root` with 32 x 1 x 32 regions and 4 KiB sectors.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_shape(root, RegionShape::default(), 4096)
    }

    /// A store with its own region shape and sector size (both fixed for
    /// the life of the files; existing files must match).
    ///
    /// # Panics
    /// If an axis of `shape` is zero or `sector_size` is under 64.
    pub fn with_shape(root: impl Into<PathBuf>, shape: RegionShape, sector_size: u32) -> Self {
        assert!(shape.x > 0 && shape.y > 0 && shape.z > 0, "empty region");
        assert!(sector_size >= 64, "sector size under 64 bytes");
        Self {
            root: root.into(),
            shape,
            sector: sector_size,
            max_in_region: 255 * sector_size as usize,
            open: BTreeMap::new(),
            max_open: 64,
        }
    }

    /// Cells larger than this many bytes go to overflow files (default 255
    /// sectors).
    pub fn set_max_in_region(&mut self, bytes: usize) {
        self.max_in_region = bytes;
    }

    /// The overflow threshold.
    pub fn max_in_region(&self) -> usize {
        self.max_in_region
    }

    /// Region files kept open at once (default 64). Past it, an open file
    /// is synced and closed before another opens.
    pub fn set_max_open(&mut self, files: usize) {
        self.max_open = files.max(1);
    }

    /// The region shape.
    pub fn shape(&self) -> RegionShape {
        self.shape
    }

    /// The root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// When a stored cell was last written (seconds since the Unix epoch).
    pub fn timestamp(&mut self, level: &str, cell: Cell) -> Result<Option<u64>, StoreError> {
        let (region, index) = self.shape.locate(cell);
        let Some(region) = self.region(level, region, false)? else {
            return Ok(None);
        };
        let entry = region.entries[index];
        Ok((!entry.is_empty()).then_some(entry.timestamp))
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

    fn region_path(&self, level: &str, r: [i32; 3]) -> Result<PathBuf, StoreError> {
        Ok(self
            .level_dir(level)?
            .join(format!("r.{}.{}.{}.qreg", r[0], r[1], r[2])))
    }

    fn overflow_path(&self, level: &str, cell: Cell) -> Result<PathBuf, StoreError> {
        Ok(self
            .level_dir(level)?
            .join(format!("c.{}.{}.{}.qcell", cell.x, cell.y, cell.z)))
    }

    /// The header and the table, up to the first cell's data.
    fn table_bytes(&self) -> u64 {
        u64::from(self.table_sectors()) * u64::from(self.sector)
    }

    fn table_sectors(&self) -> u32 {
        let bytes = HEADER + ENTRY * self.shape.cells() as u64;
        bytes.div_ceil(u64::from(self.sector)) as u32
    }

    /// Opens (or with `create`, creates) a region file.
    fn region(
        &mut self,
        level: &str,
        r: [i32; 3],
        create: bool,
    ) -> Result<Option<&mut Region>, StoreError> {
        let key = (level.to_owned(), r);
        if !self.open.contains_key(&key) {
            let path = self.region_path(level, r)?;
            let region = match OpenOptions::new().read(true).write(true).open(&path) {
                // A crash while the file was being made. Nothing was in it yet:
                // the table is synced before the first cell goes in.
                Ok(file) if create && file.metadata()?.len() < self.table_bytes() => {
                    drop(file);
                    fs::remove_file(&path)?;
                    self.create_region(&path)?
                }
                Ok(file) => self.read_region(file, &path)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
                    fs::create_dir_all(path.parent().expect("level dir"))?;
                    self.create_region(&path)?
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            if self.open.len() >= self.max_open {
                let (first, region) = self.open.pop_first().expect("open region");
                if region.dirty {
                    region.file.sync_data()?;
                }
                drop(first);
            }
            self.open.insert(key.clone(), region);
        }
        Ok(self.open.get_mut(&key))
    }

    fn create_region(&self, path: &Path) -> Result<Region, StoreError> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)?;
        let table = self.table_sectors();
        let mut header = Vec::with_capacity((table * self.sector) as usize);
        header.extend_from_slice(MAGIC);
        for v in [
            VERSION,
            self.shape.x,
            self.shape.y,
            self.shape.z,
            self.sector,
        ] {
            header.extend_from_slice(&v.to_le_bytes());
        }
        header.resize((table * self.sector) as usize, 0);
        file.write_all(&header)?;
        file.sync_all()?;
        let level = path.parent().expect("level dir");
        sync_dir(level)?;
        sync_dir(&self.root)?;
        Ok(Region {
            file,
            entries: vec![Entry::default(); self.shape.cells()],
            used: vec![true; table as usize],
            dirty: false,
        })
    }

    fn read_region(&self, mut file: File, path: &Path) -> Result<Region, StoreError> {
        let mut header = [0u8; HEADER as usize];
        file.read_exact(&mut header)
            .map_err(|_| corrupt(path, "short header"))?;
        let u32_at = |i: usize| u32::from_le_bytes(header[i..i + 4].try_into().expect("4"));
        if &header[0..4] != MAGIC {
            return Err(corrupt(path, "not a Quasar region file"));
        }
        if u32_at(4) != VERSION {
            return Err(corrupt(path, "unknown version"));
        }
        if [u32_at(8), u32_at(12), u32_at(16)] != [self.shape.x, self.shape.y, self.shape.z]
            || u32_at(20) != self.sector
        {
            return Err(corrupt(path, "region shape or sector size differs"));
        }
        let mut table = vec![0u8; ENTRY as usize * self.shape.cells()];
        file.read_exact(&mut table)
            .map_err(|_| corrupt(path, "short table"))?;
        let entries: Vec<Entry> = table.chunks(ENTRY as usize).map(Entry::decode).collect();
        let sectors = file.metadata()?.len().div_ceil(u64::from(self.sector)) as usize;
        let mut used = vec![false; sectors.max(self.table_sectors() as usize)];
        used[..self.table_sectors() as usize].fill(true);
        for entry in &entries {
            if entry.flags & OVERFLOW == 0 && entry.sectors > 0 {
                let end = (entry.sector + entry.sectors) as usize;
                if entry.sector < self.table_sectors() || end > used.len() {
                    return Err(corrupt(path, "cell outside the file"));
                }
                used[entry.sector as usize..end].fill(true);
            }
        }
        Ok(Region {
            file,
            entries,
            used,
            dirty: false,
        })
    }

    fn write_entry(&self, region: &mut Region, index: usize) -> Result<(), StoreError> {
        region
            .file
            .seek(SeekFrom::Start(HEADER + ENTRY * index as u64))?;
        region.file.write_all(&region.entries[index].encode())?;
        region.dirty = true;
        Ok(())
    }
}

/// A free run of `count` sectors that avoids `[avoid.0, avoid.0+avoid.1)`:
/// the first fit, or the end of the file.
fn allocate(used: &[bool], count: u32, avoid: (u32, u32)) -> u32 {
    let count = count as usize;
    let blocked = |i: usize| used[i] || (i >= avoid.0 as usize && i < (avoid.0 + avoid.1) as usize);
    let mut run = 0;
    for i in 0..used.len() {
        if blocked(i) {
            run = 0;
        } else {
            run += 1;
            if run == count {
                return (i + 1 - count) as u32;
            }
        }
    }
    // Grow the file: extend the trailing free run, but never into `avoid`.
    let mut start = used.len();
    while start > 0 && !blocked(start - 1) {
        start -= 1;
    }
    start as u32
}

impl CellStore for RegionStore {
    fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
        // `read` takes `&self`, so it opens the file for this call instead of
        // using the cache (which `write` keeps up to date on disk).
        let (r, index) = self.shape.locate(cell);
        let path = self.region_path(level, r)?;
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut header = [0u8; HEADER as usize];
        file.read_exact(&mut header)
            .map_err(|_| corrupt(&path, "short header"))?;
        if &header[0..4] != MAGIC {
            return Err(corrupt(&path, "not a Quasar region file"));
        }
        file.seek(SeekFrom::Start(HEADER + ENTRY * index as u64))?;
        let mut raw = [0u8; ENTRY as usize];
        file.read_exact(&mut raw)
            .map_err(|_| corrupt(&path, "short table"))?;
        let entry = Entry::decode(&raw);
        if entry.is_empty() {
            return Ok(None);
        }
        if entry.flags & OVERFLOW != 0 {
            let bytes = fs::read(self.overflow_path(level, cell)?)?;
            if bytes.len() != entry.length as usize {
                return Err(corrupt(&path, "overflow file length differs"));
            }
            return Ok(Some(bytes));
        }
        file.seek(SeekFrom::Start(
            u64::from(entry.sector) * u64::from(self.sector),
        ))?;
        let mut bytes = vec![0u8; entry.length as usize];
        file.read_exact(&mut bytes)
            .map_err(|_| corrupt(&path, "cell data past the end"))?;
        Ok(Some(bytes))
    }

    fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError> {
        let length = u32::try_from(bytes.len()).map_err(|_| {
            StoreError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cell over 4 GiB",
            ))
        })?;
        let overflow = bytes.len() > self.max_in_region;
        let overflow_path = self.overflow_path(level, cell)?;
        if overflow {
            // Written atomically before the entry points at it.
            fs::create_dir_all(overflow_path.parent().expect("level dir"))?;
            write_atomic(&overflow_path, bytes)?;
            sync_dir(overflow_path.parent().expect("level dir"))?;
        }
        let sector = self.sector;
        let (r, index) = self.shape.locate(cell);
        let mut region = {
            let key = (level.to_owned(), r);
            self.region(level, r, true)?;
            self.open.remove(&key).expect("opened")
        };
        let old = region.entries[index];
        let mut entry = Entry {
            length,
            timestamp: now_seconds(),
            ..Entry::default()
        };
        let result = (|| {
            if overflow {
                entry.flags = OVERFLOW;
            } else {
                let count = length.div_ceil(sector).max(1);
                let avoid = if old.flags & OVERFLOW == 0 {
                    (old.sector, old.sectors)
                } else {
                    (0, 0)
                };
                let start = allocate(&region.used, count, avoid);
                let end = (start + count) as usize;
                if region.used.len() < end {
                    region.used.resize(end, false);
                }
                let mut padded = bytes.to_vec();
                padded.resize((count * sector) as usize, 0);
                region
                    .file
                    .seek(SeekFrom::Start(u64::from(start) * u64::from(sector)))?;
                region.file.write_all(&padded)?;
                region.used[start as usize..end].fill(true);
                entry.sector = start;
                entry.sectors = count;
            }
            region.entries[index] = entry;
            self.write_entry(&mut region, index)?;
            if old.flags & OVERFLOW == 0 && old.sectors > 0 {
                region.used[old.sector as usize..(old.sector + old.sectors) as usize].fill(false);
            }
            Ok::<(), StoreError>(())
        })();
        self.open.insert((level.to_owned(), r), region);
        result?;
        if !overflow && old.flags & OVERFLOW != 0 {
            let _ = fs::remove_file(&overflow_path);
        }
        Ok(())
    }

    fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError> {
        let (r, index) = self.shape.locate(cell);
        let overflow_path = self.overflow_path(level, cell)?;
        let key = (level.to_owned(), r);
        if self.region(level, r, false)?.is_none() {
            return Ok(false);
        }
        let mut region = self.open.remove(&key).expect("opened");
        let old = region.entries[index];
        let result = if old.is_empty() {
            Ok(false)
        } else {
            region.entries[index] = Entry::default();
            self.write_entry(&mut region, index).map(|()| {
                if old.flags & OVERFLOW == 0 {
                    region.used[old.sector as usize..(old.sector + old.sectors) as usize]
                        .fill(false);
                }
                true
            })
        };
        self.open.insert(key, region);
        if result.as_ref().is_ok_and(|deleted| *deleted) && old.flags & OVERFLOW != 0 {
            let _ = fs::remove_file(&overflow_path);
        }
        result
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
            let name = entry.file_name();
            let Some(r) = name.to_str().and_then(parse_region_name) else {
                continue;
            };
            let path = entry.path();
            let mut file = File::open(&path)?;
            let mut table = vec![0u8; (HEADER + ENTRY * self.shape.cells() as u64) as usize];
            file.read_exact(&mut table)
                .map_err(|_| corrupt(&path, "short table"))?;
            if &table[0..4] != MAGIC {
                return Err(corrupt(&path, "not a Quasar region file"));
            }
            for (index, raw) in table[HEADER as usize..].chunks(ENTRY as usize).enumerate() {
                if !Entry::decode(raw).is_empty() {
                    cells.push(self.shape.cell_at(r, index));
                }
            }
        }
        cells.sort_unstable();
        Ok(cells)
    }

    fn sync(&mut self) -> Result<(), StoreError> {
        for region in self.open.values_mut() {
            if region.dirty {
                region.file.sync_data()?;
                region.dirty = false;
            }
        }
        Ok(())
    }

    fn clear(&mut self, level: &str) -> Result<(), StoreError> {
        let dir = self.level_dir(level)?;
        self.open.retain(|(l, _), _| l != level);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().unwrap_or_default();
            // Only what this store wrote.
            let ours = parse_region_name(name).is_some()
                || (name.starts_with("c.")
                    && (name.ends_with(".qcell") || name.ends_with(".qcell.tmp")));
            if ours {
                fs::remove_file(entry.path())?;
            }
        }
        // Stays if something else is in it.
        let _ = fs::remove_dir(&dir);
        Ok(())
    }
}

fn parse_region_name(name: &str) -> Option<[i32; 3]> {
    let stem = name.strip_prefix("r.")?.strip_suffix(".qreg")?;
    let mut parts = stem.split('.').map(|p| p.parse::<i32>().ok());
    let r = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(r)
}

impl Drop for RegionStore {
    fn drop(&mut self) {
        let _ = self.sync();
    }
}
