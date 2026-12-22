//! Save slots: folders that hold a saved game each, several copies of it,
//! and never half of one.
//!
//! ```text
//! saves/
//!   my-world/
//!     000006/          the save before
//!     000007/
//!       world.json     whatever the game writes
//!       save.json      a SaveInfo, written last
//! ```
//!
//! Every save is a new copy beside the ones before. It only counts once its
//! `save.json` is there, which is written after everything else, so a game
//! that is stopped in the middle of a save still has the one before. Files
//! that did not change are shared between copies and take no time or space.
//!
//! Where the slots are is up to the game. They can stand among files of its
//! own, also inside a slot: only the numbered folders that were made here are
//! ever changed or deleted.
//!
//! ```
//! use quasar_storage::slots::{SaveInfo, Slots};
//!
//! # let folder = tempfile::tempdir().unwrap();
//! let slots = Slots::new(folder.path().join("saves"));
//! let mut copy = slots.begin("first", None)?;
//! copy.write("world.json", b"{\"coins\": 3}")?;
//! copy.finish(SaveInfo::new("My first world"), 3)?;
//!
//! let saved = slots.newest("first")?.expect("just saved");
//! assert_eq!(saved.info.name, "My first world");
//! assert_eq!(std::fs::read(saved.path.join("world.json"))?, b"{\"coins\": 3}");
//! # Ok::<(), std::io::Error>(())
//! ```

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The file that makes a copy whole.
const INFO: &str = "save.json";
/// The file that a copy has until it is whole. Without one of the two, a
/// folder is not from here.
const UNFINISHED: &str = "unfinished";
/// What a copy is called while it is being deleted, before its number.
const DELETED: &str = ".deleted-";
/// The picture of a save, if it has one.
pub const PICTURE: &str = "picture.png";

/// What a list of saves shows of one, and what it takes to load it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SaveInfo {
    /// What the player calls it.
    pub name: String,
    /// The game's own version of what it saves.
    pub version: u32,
    /// When it was saved, in seconds since 1970. [`NewCopy::finish`] sets
    /// it.
    pub saved_at: u64,
    /// How long it was played, in seconds.
    pub played: f64,
    /// Whether the game saved by itself.
    pub auto: bool,
    /// What else the game shows of it: the level, the day.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub details: BTreeMap<String, Value>,
    /// The files that belong to it and how long they are.
    /// [`NewCopy::finish`] sets it.
    pub files: BTreeMap<String, u64>,
}

impl SaveInfo {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

/// One copy of a saved game that is whole.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    /// The slot it is in.
    pub slot: String,
    /// Higher is newer.
    pub copy: u32,
    /// The folder with its files. They must not be changed in place, since
    /// other copies may share them.
    pub path: PathBuf,
    pub info: SaveInfo,
}

impl Saved {
    /// The file of its picture, if it has one.
    pub fn picture(&self) -> Option<PathBuf> {
        self.info
            .files
            .contains_key(PICTURE)
            .then(|| self.path.join(PICTURE))
    }
}

/// The folder that holds the slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slots {
    root: PathBuf,
}

fn wrong(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

impl Slots {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn folder(&self, slot: &str) -> io::Result<PathBuf> {
        let mut parts = Path::new(slot).components();
        let plain = matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none();
        if !plain || slot.starts_with('.') || slot.contains(['/', '\\', ':']) {
            return Err(wrong(format!("\"{slot}\" can't be the name of a slot")));
        }
        Ok(self.root.join(slot))
    }

    /// A slot that isn't taken, for a save that the player calls `name`:
    /// `my-world`, or `my-world-2`.
    pub fn free(&self, name: &str) -> String {
        let mut base = String::new();
        for c in name.chars() {
            if c.is_alphanumeric() {
                base.extend(c.to_lowercase());
            } else if !base.is_empty() && !base.ends_with('-') {
                base.push('-');
            }
            if base.len() > 40 {
                break;
            }
        }
        let base = match base.trim_end_matches('-') {
            "" => "save",
            base => base,
        };
        let mut slot = base.to_owned();
        let mut number = 2;
        while self.root.join(&slot).exists() {
            slot = format!("{base}-{number}");
            number += 1;
        }
        slot
    }

    /// The newest copy of every slot, the last saved first.
    pub fn list(&self) -> io::Result<Vec<Saved>> {
        let mut found = Vec::new();
        for slot in names(&self.root)? {
            if !slot.starts_with('.') {
                found.extend(self.newest(&slot)?);
            }
        }
        found.sort_by(|a, b| {
            let time = b.info.saved_at.cmp(&a.info.saved_at);
            time.then_with(|| a.slot.cmp(&b.slot))
        });
        Ok(found)
    }

    /// All copies in a slot that are whole, the newest first.
    pub fn copies(&self, slot: &str) -> io::Result<Vec<Saved>> {
        let numbers = numbers(&self.folder(slot)?)?;
        let whole = numbers.iter().rev().filter_map(|n| self.copy_at(slot, *n));
        Ok(whole.collect())
    }

    /// The newest copy in a slot that is whole.
    pub fn newest(&self, slot: &str) -> io::Result<Option<Saved>> {
        let numbers = numbers(&self.folder(slot)?)?;
        Ok(numbers.iter().rev().find_map(|n| self.copy_at(slot, *n)))
    }

    /// Whether there is a newer copy than [`newest`](Self::newest) that is
    /// damaged.
    pub fn is_damaged(&self, slot: &str) -> io::Result<bool> {
        let folder = self.folder(slot)?;
        let saved = |n: &&u32| folder.join(folder_of(**n)).join(INFO).exists();
        let numbers = numbers(&folder)?;
        let last = numbers.iter().rev().find(saved);
        Ok(last.is_some_and(|n| self.copy_at(slot, *n).is_none()))
    }

    fn copy_at(&self, slot: &str, copy: u32) -> Option<Saved> {
        let path = self.root.join(slot).join(folder_of(copy));
        let info: SaveInfo = crate::read_json(&path.join(INFO)).ok()??;
        let whole = info.files.iter().all(|(file, length)| {
            fs::metadata(path.join(file)).is_ok_and(|m| m.is_file() && m.len() == *length)
        });
        whole.then(|| Saved {
            slot: slot.to_owned(),
            copy,
            path,
            info,
        })
    }

    /// Starts a new copy in `slot`. `base` is the folder of the copy that
    /// it continues, for [`NewCopy::reuse`]; it may be one of another slot.
    pub fn begin(&self, slot: &str, base: Option<&Path>) -> io::Result<NewCopy> {
        let folder = self.folder(slot)?;
        fs::create_dir_all(&folder)?;
        let copy = numbers(&folder)?.last().map_or(1, |n| n + 1);
        let path = folder.join(folder_of(copy));
        fs::create_dir(&path)?;
        let new = NewCopy {
            folder,
            path,
            copy,
            base: base.map(Path::to_owned),
            files: BTreeMap::new(),
            finished: false,
        };
        File::create_new(new.path.join(UNFINISHED))?;
        Ok(new)
    }

    /// Copies the newest save of `from` to the slot `to`, which must be
    /// free, and calls it `name`.
    pub fn copy(&self, from: &str, to: &str, name: &str) -> io::Result<()> {
        let saved = self.newest(from)?;
        let saved = saved.ok_or_else(|| wrong(format!("there is no save in \"{from}\"")))?;
        if self.folder(to)?.exists() {
            return Err(wrong(format!("the slot \"{to}\" is taken")));
        }
        let mut copy = self.begin(to, Some(&saved.path))?;
        for file in saved.info.files.keys() {
            copy.reuse(file)?;
        }
        let at = saved.info.saved_at;
        let info = SaveInfo {
            name: name.to_owned(),
            ..saved.info
        };
        copy.finish_at(info, 1, at)?;
        Ok(())
    }

    /// Deletes all copies in a slot, and its folder if nothing else is in
    /// it. Files of the game's own beside the copies stay.
    pub fn delete(&self, slot: &str) -> io::Result<()> {
        let folder = self.folder(slot)?;
        // The newest goes last: stopped in between, no older one takes its
        // place.
        for copy in numbers(&folder)? {
            if is_from_here(&folder.join(folder_of(copy))) {
                delete_copy(&folder, copy)?;
            }
        }
        sweep(&folder)?;
        match fs::remove_dir(&folder) {
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
            result => result,
        }
    }
}

fn folder_of(copy: u32) -> String {
    format!("{copy:06}")
}

/// What is in a folder, by name. None when there is no such folder.
fn names(folder: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            names.extend(entry.file_name().into_string());
        }
    }
    names.sort();
    Ok(names)
}

fn is_from_here(copy: &Path) -> bool {
    copy.join(INFO).is_file() || copy.join(UNFINISHED).is_file()
}

/// Deletes a copy: first out of sight, all at once, so that no half of it
/// stays.
fn delete_copy(folder: &Path, copy: u32) -> io::Result<()> {
    let name = folder_of(copy);
    let gone = folder.join(format!("{DELETED}{name}"));
    if gone.exists() {
        fs::remove_dir_all(&gone)?;
    }
    fs::rename(folder.join(name), &gone)?;
    fs::remove_dir_all(gone)
}

/// Finishes deleting what a stopped program left.
fn sweep(folder: &Path) -> io::Result<()> {
    for name in names(folder)? {
        if name.strip_prefix(DELETED).and_then(number).is_some() {
            fs::remove_dir_all(folder.join(name))?;
        }
    }
    Ok(())
}

/// The number of the copy whose folder has this name.
fn number(name: &str) -> Option<u32> {
    name.parse().ok().filter(|n| folder_of(*n) == name)
}

/// The numbers of all folders in a slot that are called like copies, whole
/// or not, in order.
fn numbers(folder: &Path) -> io::Result<Vec<u32>> {
    let mut numbers: Vec<u32> = names(folder)?.iter().filter_map(|n| number(n)).collect();
    numbers.sort_unstable();
    Ok(numbers)
}

/// A copy that is being written. Dropped before [`finish`](Self::finish),
/// it is taken away again.
#[derive(Debug)]
pub struct NewCopy {
    folder: PathBuf,
    path: PathBuf,
    copy: u32,
    base: Option<PathBuf>,
    files: BTreeMap<String, u64>,
    finished: bool,
}

impl NewCopy {
    fn place(&self, file: &str) -> io::Result<PathBuf> {
        let mut parts = Path::new(file).components();
        if file.is_empty() || !parts.all(|c| matches!(c, Component::Normal(_))) {
            return Err(wrong(format!("\"{file}\" can't be a file of a save")));
        }
        if [INFO, UNFINISHED]
            .iter()
            .any(|f| f.eq_ignore_ascii_case(file))
        {
            return Err(wrong(format!("a save has a \"{file}\" of its own")));
        }
        let path = self.path.join(file);
        fs::create_dir_all(path.parent().expect("it is in a folder"))?;
        Ok(path)
    }

    /// Writes a file of it. `file` may have folders in it: `blocks/1.json`.
    pub fn write(&mut self, file: &str, bytes: &[u8]) -> io::Result<()> {
        let mut out = File::create_new(self.place(file)?)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        self.files.insert(file.to_owned(), bytes.len() as u64);
        Ok(())
    }

    /// Takes a file over from the copy that this one continues.
    pub fn reuse(&mut self, file: &str) -> io::Result<()> {
        let base = self.base.as_ref().ok_or_else(|| {
            let kind = io::ErrorKind::NotFound;
            io::Error::new(kind, format!("{file}: there is no copy before this one"))
        })?;
        let from = base.join(file);
        let to = self.place(file)?;
        // Not every disk can share a file.
        if fs::hard_link(&from, &to).is_err() {
            fs::copy(&from, &to)?;
            File::open(&to)?.sync_all()?;
        }
        self.files.insert(file.to_owned(), fs::metadata(&to)?.len());
        Ok(())
    }

    /// Makes it a save, the newest in its slot. The `keep` newest stay (at
    /// least this one), and the one it continues, which the game may still
    /// be reading from. Older ones go, with what was left of any that were
    /// never finished.
    pub fn finish(self, info: SaveInfo, keep: usize) -> io::Result<PathBuf> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        self.finish_at(info, keep, now.map_or(0, |t| t.as_secs()))
    }

    fn finish_at(mut self, mut info: SaveInfo, keep: usize, at: u64) -> io::Result<PathBuf> {
        info.saved_at = at;
        info.files = std::mem::take(&mut self.files);
        sync_folder(&self.path);
        crate::write_json(&self.path.join(INFO), &info)?;
        self.finished = true;
        fs::remove_file(self.path.join(UNFINISHED))?;
        sync_folder(&self.path);
        sync_folder(&self.folder);
        let mut whole = 1;
        for number in numbers(&self.folder)?.into_iter().rev() {
            if number >= self.copy {
                continue;
            }
            let path = self.folder.join(folder_of(number));
            if path.join(INFO).exists() {
                whole += 1;
                if whole <= keep || self.base.as_deref() == Some(&path) {
                    continue;
                }
            }
            if is_from_here(&path) {
                delete_copy(&self.folder, number)?;
            }
        }
        sweep(&self.folder)?;
        Ok(self.path.clone())
    }
}

impl Drop for NewCopy {
    fn drop(&mut self) {
        if !self.finished {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

/// Makes sure that the names in a folder survive a power cut, where that can
/// be done.
fn sync_folder(folder: &Path) {
    if let Ok(folder) = File::open(folder) {
        let _ = folder.sync_all();
    }
}
