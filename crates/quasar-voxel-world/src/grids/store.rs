//! Grids on disk, saved all or nothing.
use super::{GridIndex, GridPlace, GridRecord};
use quasar_voxel::{GridId, GridTransform};
use quasar_world::{Cell, CellStore, RegionShape, RegionStore, StoreError, sync_dir, write_atomic};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const JOURNAL: &str = "commit.journal";
const INDEX: &str = "index.jsonl";
const MAGIC: &[u8; 4] = b"QGJ1";

/// Why grids could not be saved or loaded.
#[derive(Debug)]
pub enum GridError {
    Store(StoreError),
    /// Something the game handed over can't be saved. Nothing was.
    Refused {
        grid: GridId,
        reason: String,
    },
    /// A grid's file can't be read. Other grids are not affected.
    Unreadable {
        grid: GridId,
        reason: String,
    },
    /// The save is safe on disk but could not be put in its place yet. That
    /// is tried again before anything else is read or written, and when the
    /// store is opened.
    Unfinished(StoreError),
}

impl fmt::Display for GridError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "{e}"),
            Self::Refused { grid, reason } => write!(f, "grid {} can't be saved: {reason}", grid.0),
            Self::Unreadable { grid, reason } => {
                write!(f, "grid {} can't be read: {reason}", grid.0)
            }
            Self::Unfinished(e) => write!(f, "a save of grids is not finished yet: {e}"),
        }
    }
}

impl std::error::Error for GridError {}

impl From<StoreError> for GridError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<io::Error> for GridError {
    fn from(e: io::Error) -> Self {
        Self::Store(e.into())
    }
}

enum Bytes {
    Ready(Arc<Vec<u8>>),
    Later(Box<dyn FnOnce() -> Vec<u8> + Send>),
}

#[derive(Default)]
struct Change {
    /// Forget the chunks that were stored before.
    clear: bool,
    /// `Some(None)` removes the grid.
    record: Option<Option<GridRecord>>,
    chunks: BTreeMap<Cell, Option<Bytes>>,
}

/// Changes of any number of grids that are saved together: after a crash
/// either all of them are there or none.
///
/// What belongs together goes in one commit: both halves of a grid that
/// broke, or two joined grids. Give only the chunks that changed.
#[derive(Default)]
pub struct GridCommit {
    grids: BTreeMap<GridId, Change>,
}

impl GridCommit {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.grids.is_empty()
    }

    pub(super) fn changes(&self, grid: GridId) -> bool {
        self.grids.contains_key(&grid)
    }

    /// The grids it changes, by number.
    pub fn grids(&self) -> impl Iterator<Item = GridId> {
        self.grids.keys().copied()
    }

    fn of(&mut self, grid: GridId) -> &mut Change {
        self.grids.entry(grid).or_default()
    }

    /// Saves where a grid is and what it does. Its stored chunks stay.
    pub fn put(&mut self, record: GridRecord) -> &mut Self {
        let grid = record.id;
        self.of(grid).record = Some(Some(record));
        self
    }

    /// Like [`put`](Self::put) for a grid that is given whole: chunks that
    /// were stored before and are not in this commit are gone.
    pub fn put_whole(&mut self, record: GridRecord) -> &mut Self {
        self.of(record.id).clear = true;
        self.put(record)
    }

    /// Saves a chunk, as the bytes of any codec such as
    /// [`GridChunkCodec`](super::GridChunkCodec).
    pub fn chunk(&mut self, grid: GridId, chunk: Cell, bytes: Vec<u8>) -> &mut Self {
        let chunks = &mut self.of(grid).chunks;
        chunks.insert(chunk, Some(Bytes::Ready(Arc::new(bytes))));
        self
    }

    /// Like [`chunk`](Self::chunk), with the bytes made when it is saved: on
    /// the background thread of a [`GridSaver`](super::GridSaver).
    pub fn chunk_with(
        &mut self,
        grid: GridId,
        chunk: Cell,
        bytes: impl FnOnce() -> Vec<u8> + Send + 'static,
    ) -> &mut Self {
        let chunks = &mut self.of(grid).chunks;
        chunks.insert(chunk, Some(Bytes::Later(Box::new(bytes))));
        self
    }

    /// Removes a chunk, one that became empty.
    pub fn remove_chunk(&mut self, grid: GridId, chunk: Cell) -> &mut Self {
        self.of(grid).chunks.insert(chunk, None);
        self
    }

    /// Removes a grid with all its chunks.
    pub fn remove(&mut self, grid: GridId) -> &mut Self {
        let change = Change {
            clear: true,
            record: Some(None),
            chunks: BTreeMap::new(),
        };
        self.grids.insert(grid, change);
        self
    }

    /// Puts what `later` does on top of this, as one commit.
    pub(super) fn append(&mut self, later: GridCommit) {
        for (grid, change) in later.grids {
            let all = self.of(grid);
            if change.clear {
                all.clear = true;
                all.chunks.clear();
            }
            if change.record.is_some() {
                all.record = change.record;
            }
            all.chunks.extend(change.chunks);
        }
    }

    /// Checks everything that can be wrong with it.
    pub(super) fn check(&self, index: &GridIndex) -> Result<(), GridError> {
        for (grid, change) in &self.grids {
            let wrong = match &change.record {
                Some(Some(record)) => record.check().err(),
                Some(None) if !change.chunks.is_empty() => Some("it was removed".to_owned()),
                None if !index.contains(*grid) => Some("it has no record".to_owned()),
                _ => None,
            };
            if let Some(reason) = wrong {
                return Err(GridError::Refused {
                    grid: *grid,
                    reason,
                });
            }
        }
        Ok(())
    }

    /// Makes the index as it will be after this.
    pub(super) fn foresee(&self, index: &mut GridIndex) {
        for (grid, change) in &self.grids {
            match &change.record {
                Some(Some(record)) => index.set(*grid, record.into()),
                Some(None) => drop(index.remove(*grid)),
                None => {}
            }
        }
    }

    /// What goes in the journal. Bytes that are still to be made are made,
    /// once.
    fn entries(&mut self) -> Vec<Entry> {
        let entry = |(grid, change): (&GridId, &mut Change)| Entry {
            grid: *grid,
            clear: change.clear,
            record: change
                .record
                .as_ref()
                .map(|r| r.as_ref().map(GridRecord::to_json)),
            chunks: change
                .chunks
                .iter_mut()
                .map(|(at, chunk)| (*at, chunk.as_mut().map(Bytes::made)))
                .collect(),
        };
        self.grids.iter_mut().map(entry).collect()
    }
}

impl Bytes {
    fn made(&mut self) -> Arc<Vec<u8>> {
        if let Self::Later(make) = self {
            let make = std::mem::replace(make, Box::new(Vec::new));
            *self = Self::Ready(Arc::new(make()));
        }
        match self {
            Self::Ready(bytes) => bytes.clone(),
            Self::Later(_) => unreachable!("made above"),
        }
    }
}

/// A grid's part of the journal.
#[derive(Serialize, Deserialize)]
struct Entry {
    grid: GridId,
    clear: bool,
    record: Option<Option<String>>,
    chunks: Vec<(Cell, Option<Arc<Vec<u8>>>)>,
}

/// A line of the index file. Later lines count.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Line {
    Next(u64),
    Grid(GridId, GridPlace),
    Gone(GridId),
}

/// A grid as it was saved.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredGrid {
    pub record: GridRecord,
    /// The bytes of its chunks, in cell order.
    pub chunks: Vec<(Cell, Vec<u8>)>,
}

/// Keeps grids: one folder for the grids of all scenes.
///
/// ```text
/// grids/
///   records/7.json     where grid 7 is, in which scene, its bodies, joints
///   chunks/7/...       its blocks, in any CellStore
///   index.jsonl        all grids by scene and place; made again if lost
///   commit.journal     only there while something is saved
/// ```
///
/// A grid's chunks stay in the same place for its whole life. Taking it to
/// another scene only changes its record.
///
/// [`commit`](Self::commit) first writes everything to the journal. Once
/// that is complete the save counts, and a crash after that is made good
/// when the store is opened again. A crash before leaves what was there.
///
/// It works on the calling thread; [`GridSaver`](super::GridSaver) runs it
/// in the background. Only one program may have the folder open.
pub struct GridStore<S> {
    root: PathBuf,
    chunks: S,
    index: GridIndex,
    /// Lines in the index file.
    lines: usize,
    problems: Vec<(GridId, String)>,
    /// A journal is waiting to be put in place.
    unfinished: bool,
    #[cfg(test)]
    pub(super) crash_after: Option<usize>,
}

impl GridStore<RegionStore> {
    /// A store with its chunks in region files, a file for every 8 x 8 x 8
    /// chunks of a grid.
    pub fn open_regions(root: impl Into<PathBuf>) -> Result<Self, GridError> {
        let root = root.into();
        let shape = RegionShape { x: 8, y: 8, z: 8 };
        let chunks = RegionStore::with_shape(root.join("chunks"), shape, 512);
        Self::open(root, chunks)
    }
}

impl<S: CellStore> GridStore<S> {
    /// Opens the grids in `root`, finishing a save that was interrupted.
    /// `chunks` keeps the chunks, with a grid's number as the level name.
    pub fn open(root: impl Into<PathBuf>, chunks: S) -> Result<Self, GridError> {
        let root = root.into();
        fs::create_dir_all(root.join("records"))?;
        let mut store = Self {
            root,
            chunks,
            index: GridIndex::default(),
            lines: 0,
            problems: Vec::new(),
            unfinished: false,
            #[cfg(test)]
            crash_after: None,
        };
        store.read_index()?;
        store.unfinished = store.journal().exists();
        store.finish()?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The store of the chunks, to read.
    pub fn chunks(&self) -> &S {
        &self.chunks
    }

    pub fn index(&self) -> &GridIndex {
        &self.index
    }

    /// A number for a new grid that no other had. Skipped numbers do no
    /// harm.
    pub fn allocate_id(&mut self) -> GridId {
        self.index.allocate_id()
    }

    /// Grids whose record could not be read, and why. Their files are left
    /// alone. Every other grid is there.
    pub fn problems(&self) -> &[(GridId, String)] {
        &self.problems
    }

    pub(super) fn is_unfinished(&self) -> bool {
        self.unfinished
    }

    fn journal(&self) -> PathBuf {
        self.root.join(JOURNAL)
    }

    fn record_path(&self, grid: GridId) -> PathBuf {
        self.root.join("records").join(format!("{}.json", grid.0))
    }

    fn level(grid: GridId) -> String {
        grid.0.to_string()
    }

    /// In tests: stops here as if the program had ended.
    fn step(&mut self) -> Result<(), StoreError> {
        #[cfg(test)]
        if let Some(left) = &mut self.crash_after {
            if *left == 0 {
                return Err(io::Error::other("crash").into());
            }
            *left -= 1;
        }
        Ok(())
    }

    /// Saves everything in `commit`, or nothing of it.
    pub fn commit(&mut self, mut commit: GridCommit) -> Result<(), GridError> {
        self.save(&mut commit)
    }

    /// Like [`commit`](Self::commit), leaving the commit to be tried again.
    pub(super) fn save(&mut self, commit: &mut GridCommit) -> Result<(), GridError> {
        self.finish()?;
        if commit.is_empty() {
            return Ok(());
        }
        commit.check(&self.index)?;
        let entries = commit.entries();
        let mut bytes = MAGIC.to_vec();
        bytes.extend([0; 8]);
        let mut bytes = postcard::to_extend(&entries, bytes).expect("plain data");
        let sum = checksum(&bytes[12..]);
        bytes[4..12].copy_from_slice(&sum.to_le_bytes());
        self.step()?;
        write_atomic(&self.journal(), &bytes)?;
        // From here on it will be saved, now or later.
        self.unfinished = true;
        let done = sync_dir(&self.root)
            .map_err(StoreError::from)
            .and_then(|()| self.put_in_place(entries));
        done.map_err(GridError::Unfinished)
    }

    /// Puts a journal in place that is still there.
    pub(super) fn finish(&mut self) -> Result<(), GridError> {
        if !self.unfinished {
            return Ok(());
        }
        let bytes = fs::read(self.journal()).map_err(|e| GridError::Unfinished(e.into()))?;
        let Some(entries) = read_journal(&bytes) else {
            // It is renamed to its place only when complete, so the disk has
            // lost it. What was saved before is still there.
            let aside = self.root.join(format!("{JOURNAL}.damaged"));
            fs::rename(self.journal(), aside)?;
            self.unfinished = false;
            return Ok(());
        };
        self.put_in_place(entries).map_err(GridError::Unfinished)
    }

    /// Does what the journal says. Doing it again changes nothing.
    fn put_in_place(&mut self, entries: Vec<Entry>) -> Result<(), StoreError> {
        for entry in &entries {
            let level = Self::level(entry.grid);
            if entry.clear {
                self.step()?;
                self.chunks.clear(&level)?;
            }
            for (at, bytes) in &entry.chunks {
                self.step()?;
                match bytes {
                    Some(bytes) => self.chunks.write(&level, *at, bytes)?,
                    None => drop(self.chunks.delete(&level, *at)?),
                }
            }
        }
        self.step()?;
        self.chunks.sync()?;
        let mut lines = Vec::new();
        for entry in &entries {
            let Some(record) = &entry.record else {
                continue;
            };
            self.step()?;
            let path = self.record_path(entry.grid);
            self.problems.retain(|(grid, _)| *grid != entry.grid);
            match record {
                Some(text) => {
                    // Most grids are parked where they were.
                    if fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
                        write_atomic(&path, text.as_bytes())?;
                    }
                    let record = GridRecord::from_json(text)
                        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    let place = GridPlace::from(&record);
                    if self.index.get(entry.grid) != Some(&place) {
                        lines.push(Line::Grid(entry.grid, place.clone()));
                        self.index.set(entry.grid, place);
                    }
                }
                None => {
                    match fs::remove_file(&path) {
                        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                        _ => {}
                    }
                    self.index.remove(entry.grid);
                    // Its number stays taken.
                    self.index.skip_to(entry.grid.0.saturating_add(1));
                    lines.push(Line::Next(self.index.next()));
                    lines.push(Line::Gone(entry.grid));
                }
            }
        }
        sync_dir(&self.root.join("records"))?;
        self.step()?;
        self.write_index(&lines)?;
        self.step()?;
        fs::remove_file(self.journal())?;
        self.unfinished = false;
        sync_dir(&self.root)?;
        Ok(())
    }

    /// Reads a grid with all its chunks; `None` if there is none.
    pub fn load(&mut self, grid: GridId) -> Result<Option<StoredGrid>, GridError> {
        let Some(record) = self.record(grid)? else {
            return Ok(None);
        };
        let level = Self::level(grid);
        let mut chunks = Vec::new();
        for at in self.chunks.cells(&level)? {
            if let Some(bytes) = self.chunks.read(&level, at)? {
                chunks.push((at, bytes));
            }
        }
        Ok(Some(StoredGrid { record, chunks }))
    }

    /// Reads a grid without its chunks.
    pub fn record(&mut self, grid: GridId) -> Result<Option<GridRecord>, GridError> {
        self.finish()?;
        let result = match self.read_record(grid) {
            Ok(record) => record,
            Err(GridError::Unreadable { grid, reason }) => {
                if self.problems.iter().all(|(id, _)| *id != grid) {
                    self.problems.push((grid, reason.clone()));
                }
                return Err(GridError::Unreadable { grid, reason });
            }
            Err(e) => return Err(e),
        };
        // Someone may have changed or deleted the file.
        match &result {
            Some(record) => {
                let place = GridPlace::from(record);
                if self.index.get(grid) != Some(&place) {
                    self.index.set(grid, place.clone());
                    self.write_index(&[Line::Grid(grid, place)])?;
                }
            }
            None if self.index.remove(grid).is_some() => self.write_index(&[Line::Gone(grid)])?,
            None => {}
        }
        Ok(result)
    }

    fn read_record(&self, grid: GridId) -> Result<Option<GridRecord>, GridError> {
        let unreadable = |reason| GridError::Unreadable { grid, reason };
        let text = match fs::read(self.record_path(grid)) {
            Ok(bytes) => String::from_utf8(bytes).map_err(|e| unreadable(e.to_string()))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let record = GridRecord::from_json(&text).map_err(unreadable)?;
        if record.id != grid {
            let reason = format!("it says it is grid {}", record.id.0);
            return Err(unreadable(reason));
        }
        Ok(Some(record))
    }

    /// Reads one chunk's bytes.
    pub fn chunk(&mut self, grid: GridId, chunk: Cell) -> Result<Option<Vec<u8>>, GridError> {
        self.finish()?;
        Ok(self.chunks.read(&Self::level(grid), chunk)?)
    }

    /// Takes a stored grid to another scene, and with it every grid that
    /// hangs on it by joints, which keep their places around it. All of them
    /// arrive or none does, and no chunk is touched. Joints to the old scene
    /// itself come off. Returns the grids that went.
    pub fn transfer(
        &mut self,
        grid: GridId,
        scene: &str,
        to: GridTransform,
    ) -> Result<Vec<GridId>, GridError> {
        self.finish()?;
        let mut records = Vec::new();
        for id in self.index.joined(grid) {
            records.extend(self.record(id)?);
        }
        let Some(from) = records.iter().find(|r| r.id == grid).map(|r| r.transform) else {
            let reason = "there is no such grid".to_owned();
            return Err(GridError::Refused { grid, reason });
        };
        let mut commit = GridCommit::new();
        for mut record in records {
            if record.scene != scene {
                let holds = |j: &super::JointRecord| j.a.grid.is_some() && j.b.grid.is_some();
                record.joints.retain(holds);
            }
            record.carry(&from, &to);
            record.scene = scene.to_owned();
            commit.put(record);
        }
        let went = commit.grids().collect();
        self.commit(commit)?;
        Ok(went)
    }

    fn listed(&self) -> io::Result<Vec<GridId>> {
        let mut all = Vec::new();
        for entry in fs::read_dir(self.root.join("records"))? {
            let name = entry?.file_name();
            let number = name.to_str().and_then(|n| n.strip_suffix(".json"));
            all.extend(number.and_then(|n| n.parse().ok()).map(GridId));
        }
        all.sort_unstable();
        Ok(all)
    }

    fn read_index(&mut self) -> Result<(), GridError> {
        let text = match fs::read(self.root.join(INDEX)) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let mut is_whole = text.is_empty() || text.ends_with('\n');
        for line in text.lines() {
            self.lines += 1;
            match serde_json::from_str(line) {
                Ok(Line::Next(next)) => self.index.skip_to(next),
                Ok(Line::Grid(grid, place)) => self.index.set(grid, place),
                Ok(Line::Gone(grid)) => drop(self.index.remove(grid)),
                Err(_) => is_whole = false,
            }
        }
        if !is_whole {
            return self.rebuild_index();
        }
        // The files count, whatever the index says.
        let listed = self.listed()?;
        let known: Vec<_> = self.index.iter().map(|(id, _)| id).collect();
        for grid in known {
            if listed.binary_search(&grid).is_err() {
                self.index.remove(grid);
            }
        }
        let new: Vec<_> = listed
            .into_iter()
            .filter(|g| !self.index.contains(*g))
            .collect();
        self.take_in(new)
    }

    fn take_in(&mut self, grids: Vec<GridId>) -> Result<(), GridError> {
        for grid in grids {
            self.index.skip_to(grid.0.saturating_add(1));
            match self.read_record(grid) {
                Ok(Some(record)) => self.index.set(grid, (&record).into()),
                Ok(None) => {}
                Err(GridError::Unreadable { grid, reason }) => self.problems.push((grid, reason)),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Makes the index again from the grids' records. That happens by itself
    /// when it is lost or damaged, or when files came or went; call it after
    /// changing records by hand.
    pub fn rebuild_index(&mut self) -> Result<(), GridError> {
        let next = self.index.next();
        self.index = GridIndex::default();
        self.index.skip_to(next);
        self.problems.clear();
        self.take_in(self.listed()?)?;
        self.write_whole_index()?;
        Ok(())
    }

    fn write_index(&mut self, lines: &[Line]) -> Result<(), StoreError> {
        if lines.is_empty() {
            return Ok(());
        }
        let path = self.root.join(INDEX);
        if self.lines + lines.len() > 2 * self.index.len() + 1024 || !path.exists() {
            return self.write_whole_index();
        }
        let mut file = OpenOptions::new().append(true).open(path)?;
        file.write_all(&written(lines))?;
        file.sync_all()?;
        self.lines += lines.len();
        Ok(())
    }

    fn write_whole_index(&mut self) -> Result<(), StoreError> {
        let mut lines = vec![Line::Next(self.index.next())];
        lines.extend(self.index.iter().map(|(id, p)| Line::Grid(id, p.clone())));
        write_atomic(&self.root.join(INDEX), &written(&lines))?;
        sync_dir(&self.root)?;
        self.lines = lines.len();
        Ok(())
    }
}

fn written(lines: &[Line]) -> Vec<u8> {
    let mut out = Vec::new();
    for line in lines {
        serde_json::to_writer(&mut out, line).expect("plain data");
        out.push(b'\n');
    }
    out
}

fn read_journal(bytes: &[u8]) -> Option<Vec<Entry>> {
    let rest = bytes.strip_prefix(MAGIC)?;
    let (sum, rest) = rest.split_first_chunk::<8>()?;
    if checksum(rest) != u64::from_le_bytes(*sum) {
        return None;
    }
    postcard::from_bytes(rest).ok()
}

/// FNV-1a.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |sum, b| {
        (sum ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grids::{JointEnd, JointRecord};
    use quasar_math::{DQuat, DVec3, IVec3};
    use quasar_world::MemoryStore;

    fn record(id: u64, scene: &str, x: f64) -> GridRecord {
        let at = GridTransform::new(DVec3::new(x, 0.0, 0.0), DQuat::IDENTITY);
        let mut record = GridRecord::new(GridId(id), scene, at);
        record.bounds = Some([IVec3::ZERO, IVec3::splat(15)]);
        record
    }

    fn cell(x: i32) -> Cell {
        Cell::new(x, 0, 0)
    }

    /// Everything in the folder.
    fn all(root: &Path) -> Vec<StoredGrid> {
        let mut store = GridStore::open_regions(root).unwrap();
        assert!(store.problems().is_empty());
        assert!(!store.journal().exists());
        let ids: Vec<_> = store.index().iter().map(|(id, _)| id).collect();
        let load = |id| store.load(id).unwrap().unwrap();
        let grids: Vec<StoredGrid> = ids.into_iter().map(load).collect();
        for grid in &grids {
            let place = GridPlace::from(&grid.record);
            assert_eq!(store.index().get(grid.record.id), Some(&place));
        }
        grids
    }

    fn first() -> GridCommit {
        let mut commit = GridCommit::new();
        commit.put(record(1, "land", 0.0));
        commit.chunk(GridId(1), cell(0), vec![1; 700]);
        commit.chunk(GridId(1), cell(1), vec![2; 100]);
        commit.put(record(2, "land", 50.0));
        commit.chunk(GridId(2), cell(0), vec![3; 5]);
        commit
    }

    /// Grid 1 breaks: a part becomes grid 3. Grid 2 is gone.
    fn second() -> GridCommit {
        let mut commit = GridCommit::new();
        commit.put(record(1, "land", 7.0));
        commit.chunk(GridId(1), cell(0), vec![4; 2000]);
        commit.remove_chunk(GridId(1), cell(1));
        commit.put_whole(record(3, "moon", 9.0));
        commit.chunk_with(GridId(3), cell(0), || vec![5; 900]);
        commit.remove(GridId(2));
        commit
    }

    #[test]
    fn a_crash_at_any_point_leaves_the_old_or_the_new() {
        let before = {
            let dir = tempfile::tempdir().unwrap();
            let mut store = GridStore::open_regions(dir.path()).unwrap();
            store.commit(first()).unwrap();
            drop(store);
            all(dir.path())
        };
        assert_eq!(before.len(), 2);
        let mut after = None;
        let (mut old, mut new) = (0, 0);
        for steps in 0.. {
            let dir = tempfile::tempdir().unwrap();
            let mut store = GridStore::open_regions(dir.path()).unwrap();
            store.commit(first()).unwrap();
            store.crash_after = Some(steps);
            let result = store.commit(second());
            drop(store);
            // It may stop again while it recovers.
            for again in 0..3 {
                let shape = RegionShape { x: 8, y: 8, z: 8 };
                let chunks = RegionStore::with_shape(dir.path().join("chunks"), shape, 512);
                let mut store = GridStore {
                    root: dir.path().into(),
                    chunks,
                    index: GridIndex::default(),
                    lines: 0,
                    problems: Vec::new(),
                    unfinished: true,
                    crash_after: Some(again),
                };
                if store.journal().exists() {
                    store.read_index().unwrap();
                    assert!(store.finish().is_err());
                }
            }
            let now = all(dir.path());
            if now == before {
                assert!(matches!(result, Err(GridError::Store(_))));
                old += 1;
            } else {
                let after = after.get_or_insert_with(|| now.clone());
                assert_eq!(&now, after);
                new += 1;
            }
            if result.is_ok() {
                break;
            }
            let decided = matches!(result, Err(GridError::Unfinished(_)));
            assert_eq!(decided, now != before);
        }
        assert!(old >= 1 && new >= 8, "{old} {new}");
        let after = after.unwrap();
        assert_eq!(after.len(), 2);
        assert_eq!(after[0].chunks, [(cell(0), vec![4; 2000])]);
        assert_eq!(after[1].record.scene, "moon");
    }

    #[test]
    fn a_store_goes_on_after_a_save_that_failed() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = GridStore::open(dir.path(), MemoryStore::new()).unwrap();
        store.commit(first()).unwrap();
        store.crash_after = Some(3);
        assert!(matches!(
            store.commit(second()),
            Err(GridError::Unfinished(_))
        ));
        assert!(store.load(GridId(1)).is_err(), "never a mix");
        store.crash_after = None;
        let grid = store.load(GridId(1)).unwrap().unwrap();
        assert_eq!(grid.chunks, [(cell(0), vec![4; 2000])]);
        assert_eq!(store.load(GridId(2)).unwrap(), None);
    }

    #[test]
    fn unreadable_grids_are_skipped_and_a_lost_index_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = GridStore::open_regions(dir.path()).unwrap();
        store.commit(first()).unwrap();
        store.commit(second()).unwrap();
        let index: Vec<_> = store.index().iter().map(|(a, b)| (a, b.clone())).collect();
        assert_eq!(store.allocate_id(), GridId(4));
        drop(store);
        let path = dir.path().join(INDEX);
        let whole = fs::read(&path).unwrap();
        let damage: [&dyn Fn(); 4] = [
            &|| fs::remove_file(&path).unwrap(),
            &|| fs::write(&path, &whole[..whole.len() - 9]).unwrap(),
            &|| fs::write(&path, b"").unwrap(),
            &|| fs::write(&path, [&[0xff, 0, b'{'], &whole[..]].concat()).unwrap(),
        ];
        for damage in damage {
            damage();
            let store = GridStore::open_regions(dir.path()).unwrap();
            let now: Vec<_> = store.index().iter().map(|(a, b)| (a, b.clone())).collect();
            assert_eq!(now, index);
        }

        fs::write(dir.path().join("records/3.json"), "{ \"format\":").unwrap();
        fs::write(dir.path().join("records/12.json"), "").unwrap();
        let mut store = GridStore::open_regions(dir.path()).unwrap();
        assert!(matches!(
            store.load(GridId(3)),
            Err(GridError::Unreadable { .. })
        ));
        assert!(store.load(GridId(1)).unwrap().is_some());
        let bad: Vec<_> = store.problems().iter().map(|(id, _)| id.0).collect();
        assert_eq!(bad, [12, 3]);
        assert_eq!(store.allocate_id(), GridId(13), "12 still has its file");
        // Saving over it heals it.
        store.commit(second()).unwrap();
        assert_eq!(store.problems().len(), 1);
        assert!(store.load(GridId(3)).unwrap().is_some());
    }

    #[test]
    fn what_cannot_be_saved_is_refused_whole() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = GridStore::open_regions(dir.path()).unwrap();
        let mut commit = first();
        let mut lost = record(5, "land", f64::NAN);
        lost.bounds = None;
        commit.put(lost);
        assert!(matches!(
            store.commit(commit),
            Err(GridError::Refused {
                grid: GridId(5),
                ..
            })
        ));
        assert!(store.index().is_empty());
        let mut commit = GridCommit::new();
        commit.chunk(GridId(8), cell(0), vec![1]);
        assert!(store.commit(commit).is_err(), "a chunk of no grid");
    }

    #[test]
    fn grids_change_scenes_with_what_hangs_on_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = GridStore::open_regions(dir.path()).unwrap();
        let mut commit = first();
        let mut crane = record(2, "land", 50.0);
        let end = |grid: Option<u64>| JointEnd {
            grid: grid.map(GridId),
            ..JointEnd::default()
        };
        for a in [Some(1), None] {
            crane.joints.push(JointRecord {
                a: end(a),
                b: end(Some(2)),
                ..JointRecord::default()
            });
        }
        commit.put(crane);
        store.commit(commit).unwrap();
        let chunks = |root: &Path| {
            let file = root.join("chunks/1/r.0.0.0.qreg");
            (
                fs::read(&file).unwrap(),
                fs::metadata(&file).unwrap().modified().unwrap(),
            )
        };
        let before = chunks(dir.path());
        let to = GridTransform::new(
            DVec3::new(0.0, 100.0, 0.0),
            DQuat::from_rotation_y(std::f64::consts::PI),
        );
        let went = store.transfer(GridId(1), "moon", to).unwrap();
        assert_eq!(went, [GridId(1), GridId(2)]);
        assert_eq!(chunks(dir.path()), before, "no chunk was written");
        let crane = store.record(GridId(2)).unwrap().unwrap();
        assert_eq!(crane.scene, "moon");
        assert!((crane.transform.position - DVec3::new(-50.0, 100.0, 0.0)).length() < 1e-9);
        assert_eq!(crane.joints.len(), 1, "the one to the ground came off");
        assert!(store.index().near("land", DVec3::ZERO, 1e6).is_empty());
        assert_eq!(store.index().near("moon", DVec3::ZERO, 1e6).len(), 2);
        assert!(store.transfer(GridId(77), "moon", to).is_err());
    }
}
