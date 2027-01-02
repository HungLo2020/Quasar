//! Saves of one file wait for each other, so that what one checked is still
//! true when it writes.
use std::fs::{File, TryLockError};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a save waits for others. They take the time of one write.
const PATIENCE: Duration = Duration::from_secs(2);

/// The right to replace a file, for as long as it lives. The system takes it
/// back from a program that dies.
pub(crate) struct Turn {
    /// There was no file to take turns at. The first to make it wins, which
    /// [`tempfile::NamedTempFile::persist_noclobber`] decides.
    pub is_missing: bool,
    /// None where there are no locks.
    _lock: Option<File>,
}

/// Others didn't finish in time.
#[derive(Debug)]
pub(crate) struct Busy;

/// Waits for the lock of `file`. `false` where there are none.
fn wait(file: &File, until: Instant) -> Result<bool, Busy> {
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(true),
            Err(TryLockError::WouldBlock) if Instant::now() >= until => return Err(Busy),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
            Err(TryLockError::Error(_)) => return Ok(false),
        }
    }
}

impl Turn {
    fn without_lock(is_missing: bool) -> Self {
        Self {
            is_missing,
            _lock: None,
        }
    }

    /// Waits until no other save replaces the file at `path`, which is no
    /// link.
    pub fn take(path: &Path) -> Result<Self, Busy> {
        Self::take_until(path, Instant::now() + PATIENCE)
    }

    /// The lock is on the file itself, so it is the same one under all of its
    /// names, and nothing is left behind.
    #[cfg(unix)]
    fn take_until(path: &Path, until: Instant) -> Result<Self, Busy> {
        use std::os::unix::fs::MetadataExt;
        loop {
            let (file, ours) = match super::save::open_regular(path) {
                Ok(found) => found,
                Err(e) => return Ok(Self::without_lock(e.kind() == io::ErrorKind::NotFound)),
            };
            if !wait(&file, until)? {
                return Ok(Self::without_lock(false));
            }
            // Whoever had it may have put another file in its place.
            let same = std::fs::metadata(path)
                .is_ok_and(|now| (now.dev(), now.ino()) == (ours.dev(), ours.ino()));
            if same {
                return Ok(Self {
                    is_missing: false,
                    _lock: Some(file),
                });
            }
        }
    }

    /// Here a locked file can't be read or replaced, so the locks are files of
    /// their own among the user's temporary ones. All documents share a
    /// limited number of them, so that they don't pile up.
    #[cfg(not(unix))]
    fn take_until(path: &Path, until: Instant) -> Result<Self, Busy> {
        use std::hash::{Hash, Hasher};
        let real = match std::fs::canonicalize(path) {
            Ok(real) => real,
            Err(e) => return Ok(Self::without_lock(e.kind() == io::ErrorKind::NotFound)),
        };
        let mut hasher = siphasher::sip128::SipHasher13::new();
        real.hash(&mut hasher);
        let number = hasher.finish() % 4096;
        let folder = std::env::temp_dir().join("quasar-saving");
        let lock = std::fs::create_dir_all(&folder).and_then(|()| {
            let mut options = std::fs::OpenOptions::new();
            options.create(true).truncate(false).write(true);
            options.open(folder.join(format!("{number:04}.lock")))
        });
        let Ok(lock) = lock else {
            return Ok(Self::without_lock(false));
        };
        let has_locks = wait(&lock, until)?;
        Ok(Self {
            is_missing: !path.exists(),
            _lock: has_locks.then_some(lock),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Expect, FileVersion, SaveOptions, SaveProblem, save_file};
    use std::fs;
    use std::path::PathBuf;

    /// Two saves that expect the same contents, by these names of one file,
    /// while a third one has the turn. Gives what the file had in the end.
    fn race(names: [PathBuf; 2], expect: &Expect) -> (Vec<Result<(), SaveProblem>>, Vec<u8>) {
        let turn = Turn::take(&names[0]).unwrap();
        let results = std::thread::scope(|scope| {
            let save = |name: PathBuf, text: &'static [u8]| {
                let options = SaveOptions {
                    expect: expect.clone(),
                    backup: true,
                    ..SaveOptions::default()
                };
                let save = move || save_file(&name, text, &options);
                scope.spawn(move || save().map(drop).map_err(|e| e.problem))
            };
            let [a, b] = names.clone();
            let saves = [save(a, b"first"), save(b, b"second")];
            // Both have checked the file and wait.
            std::thread::sleep(Duration::from_millis(200));
            assert!(turn.is_missing || saves.iter().all(|s| !s.is_finished()));
            drop(turn);
            saves.map(|save| save.join().unwrap()).to_vec()
        });
        (results, fs::read(&names[0]).unwrap())
    }

    #[test]
    fn of_two_saves_at_once_one_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        let old = || Expect::Version(FileVersion::of(b"old"));
        let one = |(results, text): (Vec<Result<(), SaveProblem>>, Vec<u8>), refused| {
            let winner = results.iter().position(Result::is_ok).unwrap();
            assert_eq!(results[1 - winner], Err(refused));
            assert_eq!(text, [&b"first"[..], b"second"][winner]);
        };
        // The backup is from before the save that succeeded, whoever else
        // tried.
        let backup = |name: &str| {
            let at = dir.path().join(name);
            let found = fs::read(&at).ok();
            let _ = fs::write(at, b"older");
            found
        };
        fs::write(&file, b"old").unwrap();
        backup("a~");
        one(
            race([file.clone(), file.clone()], &old()),
            SaveProblem::Changed,
        );
        assert_eq!(backup("a~").as_deref(), Some(&b"old"[..]));
        // Nobody had the file yet.
        let new = dir.path().join("new");
        one(
            race([new.clone(), new], &Expect::Missing),
            SaveProblem::Exists,
        );
        assert!(!dir.path().join("new~").exists());
        // Written in place, by another name.
        let twin = dir.path().join("twin");
        fs::hard_link(&file, &twin).unwrap();
        fs::write(&file, b"old").unwrap();
        let names = if cfg!(unix) {
            [file, twin]
        } else {
            [file.clone(), file]
        };
        backup("twin~");
        let (results, text) = race(names.clone(), &old());
        let winner = results.iter().position(Result::is_ok).unwrap();
        one((results, text), SaveProblem::Changed);
        let of_winner = names[winner].file_name().unwrap().to_str().unwrap();
        for name in ["a", "twin"] {
            let of_it = if name == of_winner { "old" } else { "older" };
            let found = backup(&format!("{name}~"));
            assert_eq!(found.as_deref(), Some(of_it.as_bytes()));
        }
        let left = fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(left, 5, "no lock stays behind");
    }

    #[test]
    fn who_never_finishes_holds_up_only_careful_saves() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        fs::write(&file, b"old").unwrap();
        let _turn = Turn::take(&file).unwrap();
        let careful = SaveOptions {
            expect: Expect::Version(FileVersion::of(b"old")),
            ..SaveOptions::default()
        };
        let refused = save_file(&file, b"new", &careful).unwrap_err();
        assert_eq!(refused.problem, SaveProblem::Busy);
        assert_eq!(fs::read(&file).unwrap(), b"old");
        save_file(&file, b"new", &SaveOptions::default()).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
    }
}
