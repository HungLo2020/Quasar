//! What makes files last through a power cut, not only through a crash of
//! the game: syncing their data, and the folders that hold their names.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Writes a whole file so that a crash leaves the old one or the new one: a
/// temporary file beside it, synced, then renamed over it. The name lasts
/// once its folder is synced ([`Folders`]).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        #[cfg(test)]
        faults::check(&tmp)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// The folders of a store in which names have changed since they were last
/// synced: files and folders that were created, replaced or removed.
#[derive(Debug, Clone, Default)]
pub(crate) struct Folders {
    /// Those that have been used for writing.
    used: BTreeSet<PathBuf>,
    unsynced: BTreeSet<PathBuf>,
}

impl Folders {
    /// Makes sure that `folder`, in `root`, is there to write in.
    pub(crate) fn enter(&mut self, root: &Path, folder: &Path) -> io::Result<()> {
        if !folder.is_dir() {
            // Noted first, so that it isn't lost if only some get made.
            let missing = folder.ancestors().take_while(|f| !f.is_dir());
            let parents = missing.filter_map(Path::parent).map(Path::to_owned);
            self.unsynced.extend(parents);
            fs::create_dir_all(folder)?;
        } else if self.used.contains(folder) {
            return Ok(());
        }
        // A game that ended before its sync may have left names here.
        self.unsynced.extend([root.to_owned(), folder.to_owned()]);
        self.used.insert(folder.to_owned());
        Ok(())
    }

    /// Names in `folder` change.
    pub(crate) fn change(&mut self, folder: &Path) {
        if !self.unsynced.contains(folder) {
            self.unsynced.insert(folder.to_owned());
        }
    }

    /// Makes the names last. What fails is tried again by the next call.
    pub(crate) fn sync(&mut self) -> io::Result<()> {
        while let Some(folder) = self.unsynced.first() {
            sync_folder(folder).map_err(|e| {
                let text = format!("can't sync the folder {}: {e}", folder.display());
                io::Error::new(e.kind(), text)
            })?;
            self.unsynced.pop_first();
        }
        Ok(())
    }
}

/// Makes the names in a folder durable. Does nothing where folders can't be
/// synced: on Windows, and on file systems that don't know it.
fn sync_folder(folder: &Path) -> io::Result<()> {
    // The parent of a relative path such as `saves`.
    let folder = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    #[cfg(test)]
    faults::check(folder)?;
    #[cfg(unix)]
    let result = File::open(folder).and_then(|folder| folder.sync_all());
    #[cfg(not(unix))]
    let result: io::Result<()> = {
        let _ = folder;
        Ok(())
    };
    match result {
        // The game removed the whole folder, and with it every name.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) =>
        {
            Ok(())
        }
        result => result,
    }
}

/// Lets tests see what gets synced, and make it fail.
#[cfg(test)]
pub(crate) mod faults {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, PoisonError};

    static SYNCED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static BROKEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    pub(super) fn check(path: &Path) -> io::Result<()> {
        let broken = BROKEN.lock().unwrap_or_else(PoisonError::into_inner);
        if broken.iter().any(|broken| broken == path) {
            return Err(io::Error::other("injected"));
        }
        let mut synced = SYNCED.lock().unwrap_or_else(PoisonError::into_inner);
        synced.push(path.to_owned());
        Ok(())
    }

    /// What was synced in `root` since the last call, relative to it.
    pub(crate) fn take_synced(root: &Path) -> Vec<String> {
        let mut synced = SYNCED.lock().unwrap_or_else(PoisonError::into_inner);
        let ours = synced.extract_if(.., |path| path.starts_with(root));
        ours.map(|path| path.strip_prefix(root).unwrap().display().to_string())
            .map(|path| path.replace('\\', "/"))
            .collect()
    }

    /// Syncing exactly this path fails until [`mend`].
    pub(crate) fn break_sync(path: &Path) {
        let mut broken = BROKEN.lock().unwrap_or_else(PoisonError::into_inner);
        broken.push(path.to_owned());
    }

    pub(crate) fn mend(path: &Path) {
        let mut broken = BROKEN.lock().unwrap_or_else(PoisonError::into_inner);
        broken.retain(|broken| broken != path);
    }
}

#[cfg(test)]
mod tests {
    use super::faults::{break_sync, mend, take_synced};
    use crate::*;
    use std::path::Path;

    const CELL: Cell = Cell::new(3, 0, 4);

    /// Writes, replaces and deletes a cell with a sync after each, and says
    /// what was synced.
    fn steps<S: CellStore>(mut store: S, top: &Path) -> [Vec<String>; 3] {
        store.write("level", CELL, b"one").unwrap();
        store.sync().unwrap();
        let first = take_synced(top);
        store.write("level", CELL, b"two").unwrap();
        store.sync().unwrap();
        let second = take_synced(top);
        assert!(store.delete("level", CELL).unwrap());
        store.sync().unwrap();
        let third = take_synced(top);
        store.sync().unwrap();
        assert!(take_synced(top).is_empty(), "nothing is left to sync");
        [first, second, third]
    }

    #[test]
    fn a_sync_covers_every_name_that_changed() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path();
        // `a/saves` and the folder of the level don't exist yet.
        let file = "a/saves/level/3.0.4.cell.tmp";
        let all = [file, "", "a", "a/saves", "a/saves/level"].map(str::to_owned);
        let level = vec!["a/saves/level".to_owned()];
        let expected = [all.to_vec(), vec![file.to_owned(), level[0].clone()], level];
        assert_eq!(steps(DirStore::new(top.join("a/saves")), top), expected);

        // The same through a worker, which syncs when it flushes.
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path();
        let worker = StoreWorker::new(DirStore::new(top.join("a/saves"))).unwrap();
        worker.save("level", CELL, b"one".to_vec());
        worker.flush().unwrap();
        assert_eq!(take_synced(top), expected[0]);
        worker.save("level", CELL, b"two".to_vec());
        worker.flush().unwrap();
        assert_eq!(take_synced(top), expected[1]);
        worker.delete("level", CELL);
        worker.flush().unwrap();
        assert_eq!(take_synced(top), expected[2]);

        // A region file is a name too; its cells are not.
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path();
        let [first, second, third] = steps(RegionStore::new(top.join("a/saves")), top);
        assert_eq!(first, all[1..]);
        assert!(second.is_empty() && third.is_empty());
    }

    #[test]
    fn many_cells_share_one_sync_of_their_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DirStore::new(dir.path());
        for x in 0..20 {
            store.write("level", Cell::column(x, 0), b"x").unwrap();
        }
        store.sync().unwrap();
        let synced = take_synced(dir.path());
        let folders: Vec<_> = synced.iter().filter(|s| !s.ends_with(".tmp")).collect();
        assert_eq!(folders, ["", "level"]);
    }

    #[test]
    fn names_an_earlier_game_left_are_synced() {
        let dir = tempfile::tempdir().unwrap();
        // This one ended without a sync.
        let mut store = DirStore::new(dir.path());
        store.write("level", CELL, b"one").unwrap();
        drop(store);
        take_synced(dir.path());
        let mut store = DirStore::new(dir.path());
        store.write("level", CELL, b"two").unwrap();
        store.sync().unwrap();
        let file = "level/3.0.4.cell.tmp";
        assert_eq!(take_synced(dir.path()), [file, "", "level"]);
        assert_eq!(store.read("level", CELL).unwrap().unwrap(), b"two");
        // Nor does it matter who deleted a cell.
        assert!(!store.delete("level", Cell::default()).unwrap());
        store.sync().unwrap();
        assert_eq!(take_synced(dir.path()), ["level"]);
    }

    #[test]
    fn a_failed_sync_is_told_and_tried_again() {
        for broken in ["", "a", "a/level"] {
            let dir = tempfile::tempdir().unwrap();
            let broken = dir.path().join(broken);
            break_sync(&broken);
            let mut store = DirStore::new(dir.path().join("a"));
            store.write("level", CELL, b"one").unwrap();
            for _ in 0..2 {
                let error = store.sync().unwrap_err().to_string();
                assert!(error.contains("injected"), "{error}");
                let name = broken.display().to_string();
                assert!(error.contains(name.trim_end_matches('/')), "{error}");
            }
            // It can be read, and isn't lost by the failure.
            assert_eq!(store.read("level", CELL).unwrap().unwrap(), b"one");
            mend(&broken);
            take_synced(dir.path());
            store.sync().unwrap();
            let synced = take_synced(dir.path());
            let name = broken.strip_prefix(dir.path()).unwrap();
            assert!(synced.contains(&name.display().to_string()), "{synced:?}");

            // A region store syncs the names of a new file at once.
            let dir = tempfile::tempdir().unwrap();
            let broken = dir.path().join(name);
            break_sync(&broken);
            let mut store = RegionStore::new(dir.path().join("a"));
            store.write("level", CELL, b"one").unwrap_err();
            store.sync().unwrap_err();
            // The file is there now, which must not hide the failure.
            store.write("level", CELL, b"one").unwrap();
            store.sync().unwrap_err();
            mend(&broken);
            store.sync().unwrap();
            assert_eq!(store.read("level", CELL).unwrap().unwrap(), b"one");
        }
    }

    #[test]
    fn a_worker_tells_about_a_failed_sync() {
        let dir = tempfile::tempdir().unwrap();
        let level = dir.path().join("level");
        break_sync(&level);
        let worker = StoreWorker::new(DirStore::new(dir.path())).unwrap();
        worker.save("level", CELL, b"one".to_vec());
        let error = worker.flush().unwrap_err();
        assert!(error.starts_with("can't sync the folder"), "{error}");
        assert_eq!(worker.take_errors().len(), 1);
        worker.flush().unwrap_err();
        worker.take_errors();
        mend(&level);
        worker.flush().unwrap();
    }

    #[test]
    fn data_that_does_not_sync_keeps_the_old_cell() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("level/3.0.4.cell.tmp");
        let mut store = DirStore::new(dir.path());
        store.write("level", CELL, b"old").unwrap();
        break_sync(&file);
        store.write("level", CELL, b"new").unwrap_err();
        assert_eq!(store.read("level", CELL).unwrap().unwrap(), b"old");
        assert_eq!(store.cells("level").unwrap(), [CELL]);
        mend(&file);
        store.write("level", CELL, b"new").unwrap();
        store.sync().unwrap();
        assert_eq!(store.read("level", CELL).unwrap().unwrap(), b"new");
    }

    #[test]
    fn a_folder_the_game_removed_is_no_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = DirStore::new(dir.path().join("world"));
        store.write("level", CELL, b"one").unwrap();
        std::fs::remove_dir_all(dir.path().join("world")).unwrap();
        store.sync().unwrap();
        // And it can be written again.
        store.write("level", CELL, b"two").unwrap();
        store.sync().unwrap();
        assert_eq!(store.read("level", CELL).unwrap().unwrap(), b"two");
    }
}
