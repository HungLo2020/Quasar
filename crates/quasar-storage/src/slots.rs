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
//! # In place
//!
//! With [`Slots::in_place`] a slot has no copies but only the newest save,
//! whose files stay where they are from one save to the next:
//!
//! ```text
//! worlds/
//!   north/
//!     level.dat        the game's own, never touched
//!     things/7.json    whatever is saved
//!     .quasar/
//!       save.json      the SaveInfo
//!       new/           files of a save that is being written
//!       next.json      its SaveInfo: from now on it counts
//! ```
//!
//! What changed is written to `new` first. When all of it is on the disk,
//! `next.json` makes it count, and the files move to their places. A program
//! that is stopped before that leaves the save before; after it, the next
//! look at the slot finishes the moves.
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
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// The file that makes a copy whole.
const INFO: &str = "save.json";
/// The file that a copy has until it is whole. Without one of the two, a
/// folder is not from here.
const UNFINISHED: &str = "unfinished";
/// The [`SaveInfo`] of a save in place whose files are not all in their
/// places yet.
const NEXT: &str = "next.json";
/// The folder with those files.
const NEW: &str = "new";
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
    /// Higher is newer. 0 for a save [in place](Slots::in_place).
    pub copy: u32,
    /// The folder with its files. They must not be changed in place, since
    /// other copies may share them.
    pub path: PathBuf,
    pub info: SaveInfo,
    /// What its picture is called among the files.
    picture: String,
}

impl Saved {
    /// The file of its picture, if it has one.
    pub fn picture(&self) -> Option<PathBuf> {
        self.info
            .files
            .contains_key(&self.picture)
            .then(|| self.path.join(&self.picture))
    }
}

/// The folder that holds the slots.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Slots {
    root: PathBuf,
    /// The folder in a slot for what a save in place needs besides its
    /// files.
    own: Option<String>,
}

impl<P: Into<PathBuf>> From<P> for Slots {
    fn from(root: P) -> Self {
        Self::new(root)
    }
}

fn wrong(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Whether it is the name of one file or folder.
fn is_plain(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(_)))
        && parts.next().is_none()
        && !name.contains(['/', '\\', ':'])
}

impl Slots {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            own: None,
        }
    }

    /// Every slot is one save that is updated where it is, instead of
    /// numbered copies: see [the module](self#in-place). `folder` is the name
    /// for a folder in each slot that this needs, such as `.quasar`.
    ///
    /// There is no older copy to go back to when the disk damages a file.
    /// Only one save of a slot can be written at a time.
    pub fn in_place(mut self, folder: impl Into<String>) -> Self {
        self.own = Some(folder.into());
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn folder(&self, slot: &str) -> io::Result<PathBuf> {
        if !is_plain(slot) || slot.starts_with('.') {
            return Err(wrong(format!("\"{slot}\" can't be the name of a slot")));
        }
        if let Some(own) = self.own.as_ref().filter(|own| !is_plain(own)) {
            return Err(wrong(format!("\"{own}\" can't be a folder in a slot")));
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
                // One that can't be read doesn't hide the others.
                found.extend(self.newest(&slot).ok().flatten());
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
        if self.own.is_some() {
            return Ok(self.newest(slot)?.into_iter().collect());
        }
        let numbers = numbers(&self.folder(slot)?)?;
        let whole = numbers.iter().rev().filter_map(|n| self.copy_at(slot, *n));
        Ok(whole.collect())
    }

    /// The newest copy in a slot that is whole. One [in
    /// place](Self::in_place) that a stopped program had not quite finished
    /// is finished first. There, files that were damaged since don't count
    /// against it, because there is no other copy:
    /// [`is_damaged`](Self::is_damaged) looks for them.
    pub fn newest(&self, slot: &str) -> io::Result<Option<Saved>> {
        let folder = self.folder(slot)?;
        if let Some(own) = &self.own {
            settle(&folder, own)?;
            let info = crate::read_json::<SaveInfo>(&folder.join(own).join(INFO));
            return Ok(info.ok().flatten().map(|info| Saved {
                slot: slot.to_owned(),
                copy: 0,
                path: folder,
                info,
                picture: format!("{own}/{PICTURE}"),
            }));
        }
        let numbers = numbers(&folder)?;
        Ok(numbers.iter().rev().find_map(|n| self.copy_at(slot, *n)))
    }

    /// Whether there is a newer copy than [`newest`](Self::newest) that is
    /// damaged, or whether anything of a save in place is.
    pub fn is_damaged(&self, slot: &str) -> io::Result<bool> {
        let folder = self.folder(slot)?;
        if let Some(own) = &self.own {
            settle(&folder, own)?;
            let info = folder.join(own).join(INFO);
            return Ok(info.exists() && whole(&folder, &info).is_none());
        }
        let saved = |n: &&u32| folder.join(folder_of(**n)).join(INFO).exists();
        let numbers = numbers(&folder)?;
        let last = numbers.iter().rev().find(saved);
        Ok(last.is_some_and(|n| self.copy_at(slot, *n).is_none()))
    }

    fn copy_at(&self, slot: &str, copy: u32) -> Option<Saved> {
        let path = self.root.join(slot).join(folder_of(copy));
        let info = whole(&path, &path.join(INFO))?;
        Some(Saved {
            slot: slot.to_owned(),
            copy,
            path,
            info,
            picture: PICTURE.to_owned(),
        })
    }

    /// Whether a save in `slot` can have a file with this name: it is one,
    /// and [in place](Self::in_place) nothing else is there. For a file that
    /// the save has already the answer is no.
    pub fn check(&self, slot: &str, file: &str) -> io::Result<()> {
        let folder = self.folder(slot)?;
        check_name(file, self.own.as_deref())?;
        match &self.own {
            Some(_) => check_free(&folder.join(file)),
            None => Ok(()),
        }
    }

    /// Starts a new copy in `slot`. `base` is the folder of the copy that
    /// it continues, for [`NewCopy::reuse`]; it may be one of another slot.
    pub fn begin(&self, slot: &str, base: Option<&Path>) -> io::Result<NewCopy> {
        let folder = self.folder(slot)?;
        fs::create_dir_all(&folder)?;
        if let Some(own) = &self.own {
            return NewCopy::in_place(folder, own.clone(), base);
        }
        let copy = numbers(&folder)?.last().map_or(1, |n| n + 1);
        let path = folder.join(folder_of(copy));
        fs::create_dir(&path)?;
        let new = NewCopy {
            folder,
            path,
            copy,
            base: base.map(Path::to_owned),
            own: None,
            before: None,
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
        copy.reuse_rest(|_| true)?;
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
        if let Some(own) = &self.own {
            delete_in_place(&folder, own)?;
            return remove_if_empty(&folder);
        }
        // The newest goes last: stopped in between, no older one takes its
        // place.
        for copy in numbers(&folder)? {
            if is_from_here(&folder.join(folder_of(copy))) {
                delete_copy(&folder, copy)?;
            }
        }
        sweep(&folder)?;
        remove_if_empty(&folder)
    }
}

/// Whether a file of a save can have this name. `own` is the folder that
/// one in place has for itself.
fn check_name(file: &str, own: Option<&str>) -> io::Result<()> {
    let mut parts = Path::new(file).components();
    if file.is_empty() || !parts.all(|c| matches!(c, Component::Normal(_))) {
        return Err(wrong(format!("\"{file}\" can't be a file of a save")));
    }
    let is_taken = match own {
        None => [INFO, UNFINISHED]
            .iter()
            .any(|f| f.eq_ignore_ascii_case(file)),
        Some(own) => {
            let first = file.split(['/', '\\']).next();
            first.is_some_and(|f| f.eq_ignore_ascii_case(own))
        }
    };
    match is_taken {
        true => Err(wrong(format!("a save has a \"{file}\" of its own"))),
        false => Ok(()),
    }
}

fn check_free(file: &Path) -> io::Result<()> {
    if fs::symlink_metadata(file).is_err() {
        return Ok(());
    }
    let kind = io::ErrorKind::AlreadyExists;
    let e = format!("{}: something else has this name", file.display());
    Err(io::Error::new(kind, e))
}

/// The info in `file`, if all files are in `folder` as it says.
fn whole(folder: &Path, file: &Path) -> Option<SaveInfo> {
    let info: SaveInfo = crate::read_json(file).ok()??;
    let is_whole = info.files.iter().all(|(file, length)| {
        fs::metadata(folder.join(file)).is_ok_and(|m| m.is_file() && m.len() == *length)
    });
    is_whole.then_some(info)
}

fn remove_if_empty(folder: &Path) -> io::Result<()> {
    match fs::remove_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => Ok(()),
        result => result,
    }
}

/// Removes a file that may be gone already.
fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Files are moved by one at a time: whoever looks at a slot also finishes a
/// save that is just being finished.
static MOVES: Mutex<()> = Mutex::new(());

/// Puts the files of a save in place that counts where they belong, if there
/// is one, and takes away those of the save before that it doesn't have.
fn settle(folder: &Path, own: &str) -> io::Result<()> {
    let own = folder.join(own);
    let next = own.join(NEXT);
    if !next.exists() {
        return Ok(());
    }
    let _alone = MOVES.lock().unwrap_or_else(PoisonError::into_inner);
    // Nothing in it means that the save is to go.
    let Some(info) = crate::read_json::<Option<SaveInfo>>(&next)? else {
        return Ok(());
    };
    let before = crate::read_json::<SaveInfo>(&own.join(INFO))?.unwrap_or_default();
    let new = own.join(NEW);
    let mut touched = BTreeSet::new();
    for file in files_in(&new)? {
        let to = folder.join(&file);
        let parent = to.parent().expect("it is in a folder");
        fs::create_dir_all(parent)?;
        fs::rename(new.join(&file), &to)?;
        touched.insert(parent.to_owned());
    }
    for file in before.files.keys() {
        if info.as_ref().is_some_and(|i| i.files.contains_key(file)) {
            continue;
        }
        let path = folder.join(file);
        remove(&path)?;
        // And the folders that only it was in.
        let mut above = path.ancestors().skip(1).take_while(|p| *p != folder);
        let left = above.find(|p| fs::remove_dir(p).is_err());
        touched.insert(left.unwrap_or(folder).to_owned());
    }
    touched.iter().for_each(|folder| sync_folder(folder));
    if info.is_none() {
        remove(&own.join(INFO))?;
        remove(&next)?;
        return fs::remove_dir_all(&own);
    }
    fs::rename(&next, own.join(INFO))?;
    sync_folder(&own);
    match fs::remove_dir_all(new) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Deletes a save in place.
fn delete_in_place(folder: &Path, own: &str) -> io::Result<()> {
    settle(folder, own)?;
    let place = folder.join(own);
    if place.join(NEW).exists() {
        fs::remove_dir_all(place.join(NEW))?;
    }
    if place.join(INFO).exists() {
        crate::write_json(&place.join(NEXT), &None::<SaveInfo>)?;
        sync_folder(&place);
        settle(folder, own)?;
    }
    Ok(())
}

/// All files in a folder and those below it, seen from there.
fn files_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut left = vec![PathBuf::new()];
    while let Some(below) = left.pop() {
        let entries = match fs::read_dir(folder.join(&below)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            let path = below.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                left.push(path);
            } else {
                found.push(path);
            }
        }
    }
    Ok(found)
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
    /// For a save in place: the folder in the slot that is not for files.
    /// `path` is where new files wait in it.
    own: Option<String>,
    /// The files of `base`, once somebody asked.
    before: Option<BTreeMap<String, u64>>,
    files: BTreeMap<String, u64>,
    finished: bool,
}

impl NewCopy {
    fn in_place(folder: PathBuf, own: String, base: Option<&Path>) -> io::Result<Self> {
        settle(&folder, &own)?;
        let path = folder.join(&own).join(NEW);
        // Of a save that never counted.
        if path.exists() {
            fs::remove_dir_all(&path)?;
        }
        fs::create_dir_all(&path)?;
        crate::remove_unfinished_saves(&folder.join(&own))?;
        sync_folder(&folder);
        Ok(Self {
            folder,
            path,
            copy: 0,
            base: base.map(Path::to_owned),
            own: Some(own),
            before: None,
            files: BTreeMap::new(),
            finished: false,
        })
    }

    /// What a file is called among those of the save.
    fn name_of(&self, file: &str) -> String {
        match &self.own {
            Some(own) if file == PICTURE => format!("{own}/{PICTURE}"),
            _ => file.to_owned(),
        }
    }

    /// The files of the save that this one continues.
    fn before(&mut self) -> io::Result<&BTreeMap<String, u64>> {
        if self.before.is_none() {
            let info = self.base.as_ref().map(|base| match &self.own {
                None => base.join(INFO),
                Some(own) => base.join(own).join(INFO),
            });
            let info = info.map(|file| crate::read_json::<SaveInfo>(&file));
            let info = info.transpose()?.flatten();
            self.before = Some(info.unwrap_or_default().files);
        }
        Ok(self.before.as_ref().expect("just set"))
    }

    fn place(&self, file: &str) -> io::Result<PathBuf> {
        if self.own.is_none() || file != self.name_of(PICTURE) {
            check_name(file, self.own.as_deref())?;
        }
        let path = self.path.join(file);
        fs::create_dir_all(path.parent().expect("it is in a folder"))?;
        Ok(path)
    }

    /// Writes a file of it. `file` may have folders in it: `blocks/1.json`.
    pub fn write(&mut self, file: &str, bytes: &[u8]) -> io::Result<()> {
        let file = &*self.name_of(file);
        let mut out = File::create_new(self.place(file)?)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        self.files.insert(file.to_owned(), bytes.len() as u64);
        Ok(())
    }

    /// Takes a file over from the copy that this one continues.
    pub fn reuse(&mut self, file: &str) -> io::Result<()> {
        let file = &*self.name_of(file);
        if self.own.is_some() && self.base.as_ref() == Some(&self.folder) {
            // It is where it belongs already.
            let length = self.before()?.get(file).copied().ok_or_else(|| {
                let kind = io::ErrorKind::NotFound;
                io::Error::new(kind, format!("{file}: not in the save before this one"))
            })?;
            self.files.insert(file.to_owned(), length);
            return Ok(());
        }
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

    /// Takes over all files of the copy that this one continues that were not
    /// written here and that `stays` says yes to: for a save that changes
    /// only some.
    pub fn reuse_rest(&mut self, stays: impl Fn(&str) -> bool) -> io::Result<()> {
        let rest: Vec<String> = self.before()?.keys().cloned().collect();
        for file in rest {
            if !self.files.contains_key(&file) && stays(&file) {
                self.reuse(&file)?;
            }
        }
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
        if let Some(own) = self.own.clone() {
            return self.finish_in_place(&own, &info);
        }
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

    fn finish_in_place(&mut self, own: &str, info: &SaveInfo) -> io::Result<PathBuf> {
        let place = self.folder.join(own);
        let before = crate::read_json::<SaveInfo>(&place.join(INFO))?.unwrap_or_default();
        // What can go wrong should do so before it counts.
        let mut folders = BTreeSet::from([self.path.clone()]);
        for file in files_in(&self.path)? {
            let name = file.to_string_lossy().replace('\\', "/");
            let to = self.folder.join(&file);
            if !before.files.contains_key(&name) {
                check_free(&to)?;
            }
            fs::create_dir_all(to.parent().expect("it is in a folder"))?;
            let new = self.path.join(&file);
            let above = new.ancestors().skip(1).take_while(|p| *p != place);
            folders.extend(above.map(Path::to_owned));
        }
        folders.iter().for_each(|folder| sync_folder(folder));
        sync_folder(&place);
        crate::write_json(&place.join(NEXT), info)?;
        self.finished = true;
        sync_folder(&place);
        settle(&self.folder, own)?;
        Ok(self.folder.clone())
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
