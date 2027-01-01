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
//! sectors, and only then does the table entry move to it, so a game that
//! crashes in the middle of a write leaves the old cell or the new one.
//!
//! [`CellStore::sync`] makes it all last through a power cut too. Until
//! then the table on the disk may still point at the old data, so the old
//! run of sectors, or the old overflow file, is only given up after a sync.
//! A file that would grow while a quarter of it waits for that is synced at
//! once.

use crate::cell::Cell;
use crate::durable::{Folders, write_atomic};
use crate::store::{CellStore, StoreError, level_dir};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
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
    /// `x` by `z` chunk columns in one layer.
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

    /// The sectors of a cell in the region file. `None` if there are none,
    /// or they can't be.
    fn run(&self) -> Option<Range<usize>> {
        let end = self.sector.checked_add(self.sectors)?;
        (self.sectors > 0).then_some(self.sector as usize..end as usize)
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
    /// Runs of sectors that are free after the next sync.
    freed: Vec<Range<usize>>,
    /// Overflow files that can go after the next sync.
    outdated: Vec<PathBuf>,
}

impl Region {
    fn sync(&mut self) -> io::Result<()> {
        if self.dirty {
            self.file.sync_data()?;
            self.dirty = false;
        }
        for run in self.freed.drain(..) {
            self.used[run].fill(false);
        }
        for file in self.outdated.drain(..) {
            let _ = fs::remove_file(file);
        }
        Ok(())
    }

    /// Gives up what a cell had, once that is safe.
    fn release(&mut self, old: Entry, overflow_path: &Path) {
        if old.flags & OVERFLOW != 0 {
            self.outdated.push(overflow_path.to_owned());
        } else if let Some(run) = old.run() {
            self.freed.push(run);
        }
    }

    /// A free run of `count` sectors, at the end of the file if there is no
    /// other. It may lie past `used`.
    fn allocate(&mut self, count: u32) -> io::Result<u32> {
        let start = free_run(&self.used, count);
        let grows = (start + count) as usize > self.used.len();
        let freed: usize = self.freed.iter().map(Range::len).sum();
        if !grows || freed * 4 < self.used.len() {
            return Ok(start);
        }
        self.sync()?;
        Ok(free_run(&self.used, count))
    }
}

/// A [`CellStore`] that packs cells into region files (see the module docs).
pub struct RegionStore {
    root: PathBuf,
    shape: RegionShape,
    sector: u32,
    max_in_region: usize,
    open: BTreeMap<(String, [i32; 3]), Region>,
    max_open: usize,
    folders: Folders,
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
            folders: Folders::default(),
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

    fn region_path(&self, level: &str, r: [i32; 3]) -> Result<PathBuf, StoreError> {
        Ok(level_dir(&self.root, level)?.join(format!("r.{}.{}.{}.qreg", r[0], r[1], r[2])))
    }

    fn overflow_path(&self, level: &str, cell: Cell) -> Result<PathBuf, StoreError> {
        Ok(level_dir(&self.root, level)?.join(format!("c.{}.{}.{}.qcell", cell.x, cell.y, cell.z)))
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
            if create {
                let level = path.parent().expect("level dir");
                self.folders.enter(&self.root, level)?;
            }
            let region = match self.open_file(&path, true)? {
                Some(file) => self.read_region(file, &path)?,
                None if create => {
                    // One that a crash cut short.
                    if path.exists() {
                        fs::remove_file(&path)?;
                    }
                    self.create_region(&path)?
                }
                None => return Ok(None),
            };
            if self.open.len() >= self.max_open {
                let mut first = self.open.first_entry().expect("open region");
                first.get_mut().sync()?;
                first.remove();
            }
            self.open.insert(key.clone(), region);
        }
        Ok(self.open.get_mut(&key))
    }

    fn create_region(&mut self, path: &Path) -> Result<Region, StoreError> {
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
        self.folders.change(path.parent().expect("level dir"));
        self.folders.sync()?;
        Ok(Region {
            file,
            entries: vec![Entry::default(); self.shape.cells()],
            used: vec![true; table as usize],
            dirty: false,
            freed: Vec::new(),
            outdated: Vec::new(),
        })
    }

    /// Opens a region file and checks that it is one of this store's.
    /// `None` when there is none, or when a crash cut it short while it was
    /// made: nothing was in it yet, because the table is synced before the
    /// first cell goes in.
    fn open_file(&self, path: &Path, write: bool) -> Result<Option<File>, StoreError> {
        let mut file = match OpenOptions::new().read(true).write(write).open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let length = file.metadata()?.len();
        if length < HEADER {
            return Ok(None);
        }
        let mut header = [0u8; HEADER as usize];
        file.read_exact(&mut header)?;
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
        Ok((length >= self.table_bytes()).then_some(file))
    }

    /// The table of a file from [`open_file`](Self::open_file).
    fn read_table(&self, file: &mut File) -> io::Result<Vec<Entry>> {
        let mut table = vec![0u8; ENTRY as usize * self.shape.cells()];
        file.seek(SeekFrom::Start(HEADER))?;
        file.read_exact(&mut table)?;
        Ok(table.chunks(ENTRY as usize).map(Entry::decode).collect())
    }

    fn read_region(&self, mut file: File, path: &Path) -> Result<Region, StoreError> {
        let entries = self.read_table(&mut file)?;
        let sectors = file.metadata()?.len().div_ceil(u64::from(self.sector)) as usize;
        let table = self.table_sectors() as usize;
        let mut used = vec![false; sectors];
        used[..table].fill(true);
        for entry in &entries {
            if entry.flags & OVERFLOW == 0 && entry.sectors > 0 {
                let run = entry.run().filter(|run| run.start >= table);
                let run = run.and_then(|run| used.get_mut(run));
                run.ok_or_else(|| corrupt(path, "cell outside the file"))?
                    .fill(true);
            }
        }
        Ok(Region {
            file,
            entries,
            used,
            dirty: false,
            freed: Vec::new(),
            outdated: Vec::new(),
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

/// The first free run of `count` sectors, or the one that starts with the free
/// sectors at the end of the file and goes on past it.
fn free_run(used: &[bool], count: u32) -> u32 {
    let mut run = 0;
    for (i, used) in used.iter().enumerate() {
        run = if *used { 0 } else { run + 1 };
        if run == count {
            return i as u32 + 1 - count;
        }
    }
    used.len() as u32 - run
}

impl CellStore for RegionStore {
    fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
        // `read` takes `&self`, so it opens the file for this call instead of
        // using the cache (which `write` keeps up to date in the file).
        let (r, index) = self.shape.locate(cell);
        let path = self.region_path(level, r)?;
        let Some(mut file) = self.open_file(&path, false)? else {
            return Ok(None);
        };
        file.seek(SeekFrom::Start(HEADER + ENTRY * index as u64))?;
        let mut raw = [0u8; ENTRY as usize];
        file.read_exact(&mut raw)?;
        let entry = Entry::decode(&raw);
        if entry.is_empty() {
            return Ok(None);
        }
        if entry.flags & OVERFLOW != 0 {
            // The file is replaced whole, before the entry is: its own length
            // is the right one, also after a crash in between.
            return Ok(Some(fs::read(self.overflow_path(level, cell)?)?));
        }
        let sector = u64::from(self.sector);
        let start = u64::from(entry.sector) * sector;
        let length = u64::from(entry.length);
        if start < self.table_bytes()
            || length > u64::from(entry.sectors) * sector
            || start + length > file.metadata()?.len()
        {
            return Err(corrupt(&path, "cell outside the file"));
        }
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = vec![0u8; entry.length as usize];
        file.read_exact(&mut bytes)?;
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
            let folder = overflow_path.parent().expect("level dir");
            self.folders.enter(&self.root, folder)?;
            self.folders.change(folder);
            write_atomic(&overflow_path, bytes)?;
            self.folders.sync()?;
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
                let start = region.allocate(count)?;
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
            region.release(old, &overflow_path);
            if overflow {
                region.outdated.retain(|file| *file != overflow_path);
            }
            Ok::<(), StoreError>(())
        })();
        self.open.insert((level.to_owned(), r), region);
        result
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
                region.release(old, &overflow_path);
                true
            })
        };
        self.open.insert(key, region);
        result
    }

    fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
        let dir = level_dir(&self.root, level)?;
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
            let Some(mut file) = self.open_file(&entry.path(), false)? else {
                continue;
            };
            for (index, entry) in self.read_table(&mut file)?.iter().enumerate() {
                if !entry.is_empty() {
                    cells.push(self.shape.cell_at(r, index));
                }
            }
        }
        cells.sort_unstable();
        Ok(cells)
    }

    fn sync(&mut self) -> Result<(), StoreError> {
        self.folders.sync()?;
        for region in self.open.values_mut() {
            region.sync()?;
        }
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
