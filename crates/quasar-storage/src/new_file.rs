//! Files that arrive in pieces.
use crate::disk;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

/// A file that appears under its name only once it is complete, for contents
/// that come in pieces, such as a download. Until [`finish`](Self::finish) it
/// is a temporary file in the same folder, and dropping it deletes that. What
/// a killed program leaves behind goes with
/// [`remove_unfinished_saves`](crate::remove_unfinished_saves).
#[derive(Debug)]
pub struct NewFile {
    file: tempfile::NamedTempFile,
    path: PathBuf,
}

/// How [`NewFile::finish_with`] puts a file in its place.
///
/// The default is what [`NewFile::finish`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FinishOptions {
    /// Replaces a file that has the name already. Without it that file stays,
    /// also if it appears at the very last moment, and the new one waits in
    /// [`FinishError::NotPlaced`].
    pub replace: bool,
    /// Makes sure that the name survives a power cut, and not only the
    /// contents. It syncs every folder above the file, which costs a few
    /// writes to the disk. Not every system can do it: on Windows the result
    /// is always [`FinishError::NotDurable`], with
    /// [`ErrorKind::Unsupported`](io::ErrorKind::Unsupported).
    pub durable: bool,
}

impl Default for FinishOptions {
    fn default() -> Self {
        Self {
            replace: true,
            durable: false,
        }
    }
}

/// Why [`NewFile::finish_with`] failed, and what there is now.
#[derive(Debug)]
pub enum FinishError {
    /// Nothing changed under the name. The file still has all its contents:
    /// finish it again, maybe under another name ([`NewFile::set_name`]), or
    /// drop it to delete it. With `replace` off, an
    /// [`ErrorKind::AlreadyExists`](io::ErrorKind::AlreadyExists) means that
    /// the name is taken.
    NotPlaced { file: NewFile, error: io::Error },
    /// The file is in its place and whole, but a power cut could still take
    /// its name away. Don't write it again, only sync again.
    NotDurable(NotDurable),
}

/// A finished file whose name may not survive a power cut yet.
#[derive(Debug)]
pub struct NotDurable {
    path: PathBuf,
    error: io::Error,
}

impl NotDurable {
    /// Where the file is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Why its name could not be synced.
    pub fn error(&self) -> &io::Error {
        &self.error
    }

    /// Tries again to sync the name.
    pub fn sync(self) -> Result<(), Self> {
        let path = self.path;
        sync_names(&path).map_err(|error| Self { path, error })
    }
}

impl FinishError {
    /// What went wrong.
    pub fn error(&self) -> &io::Error {
        match self {
            Self::NotPlaced { error, .. } => error,
            Self::NotDurable(left) => &left.error,
        }
    }
}

impl fmt::Display for FinishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPlaced { file, error } => {
                write!(f, "{} was not written: {error}", file.path.display())
            }
            Self::NotDurable(left) => left.fmt(f),
        }
    }
}

impl fmt::Display for NotDurable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { path, error } = self;
        let path = path.display();
        write!(
            f,
            "{path} is written, but may not survive a power cut: {error}"
        )
    }
}

impl std::error::Error for NotDurable {}

impl std::error::Error for FinishError {}

/// Drops a file that is not in its place.
impl From<FinishError> for io::Error {
    fn from(error: FinishError) -> Self {
        io::Error::new(error.error().kind(), error.to_string())
    }
}

impl NewFile {
    /// Starts a file that will be at `path`, and makes the folders above it.
    pub fn create(path: &Path) -> io::Result<Self> {
        let folder = folder_of(path);
        fs::create_dir_all(folder)?;
        let file = disk::unfinished(folder, &mut tempfile::Builder::new())?;
        let path = path.to_owned();
        Ok(Self { file, path })
    }

    /// Where the file will be.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Chooses another name in the same folder, for example because the first
    /// one is taken. A path, `..` or nothing at all isn't a name: that gives an
    /// [`ErrorKind::InvalidInput`](io::ErrorKind::InvalidInput), and the file
    /// keeps its name and contents.
    pub fn set_name(&mut self, name: impl AsRef<OsStr>) -> io::Result<()> {
        let name = name.as_ref();
        let mut parts = Path::new(name).components();
        // `a/` and `./a` have one normal part, too.
        if !matches!(parts.next(), Some(Component::Normal(only)) if only == name) {
            let text = format!("{name:?} is not the name of a file in a folder");
            return Err(io::Error::new(io::ErrorKind::InvalidInput, text));
        }
        self.path = folder_of(&self.path).join(name);
        Ok(())
    }

    /// Waits until everything written is on the disk. [`finish`](Self::finish)
    /// does it too, and is quick if this was called just before.
    pub fn sync(&self) -> io::Result<()> {
        #[cfg(test)]
        faults::check(&self.path)?;
        self.file.as_file().sync_all()
    }

    /// Puts the file in its place. A file that was there is replaced at once.
    pub fn finish(self) -> io::Result<()> {
        Ok(self.finish_with(FinishOptions::default())?)
    }

    /// Puts the file in its place, without replacing another one or so that
    /// its name survives a power cut.
    ///
    /// ```
    /// use quasar_storage::{FinishError, FinishOptions, NewFile};
    /// use std::io::{ErrorKind, Write};
    ///
    /// # let folder = tempfile::tempdir()?;
    /// # let folder = folder.path();
    /// # std::fs::write(folder.join("backup.zip"), "older")?;
    /// let mut file = NewFile::create(&folder.join("backup.zip"))?;
    /// file.write_all(b"many pieces")?;
    /// let options = FinishOptions { replace: false, durable: true };
    /// match file.finish_with(options) {
    ///     Ok(()) => {}
    ///     Err(FinishError::NotPlaced { mut file, error })
    ///         if error.kind() == ErrorKind::AlreadyExists =>
    ///     {
    ///         file.set_name("backup-2.zip")?;
    /// #       let options = FinishOptions { durable: cfg!(unix), ..options };
    ///         file.finish_with(options)?;
    ///     }
    ///     Err(error) => return Err(error.into()),
    /// }
    /// # assert_eq!(std::fs::read(folder.join("backup.zip"))?, b"older");
    /// # assert_eq!(std::fs::read(folder.join("backup-2.zip"))?, b"many pieces");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn finish_with(self, options: FinishOptions) -> Result<(), FinishError> {
        if let Err(error) = self.sync() {
            return Err(FinishError::NotPlaced { file: self, error });
        }
        let Self { file, path } = self;
        let placed = if options.replace {
            file.persist(&path)
        } else {
            file.persist_noclobber(&path)
        };
        if let Err(tempfile::PersistError { file, error }) = placed {
            let file = Self { file, path };
            return Err(FinishError::NotPlaced { file, error });
        }
        if options.durable {
            let left = sync_names(&path).map_err(|error| NotDurable { path, error });
            return left.map_err(FinishError::NotDurable);
        }
        Ok(())
    }
}

impl Write for NewFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn folder_of(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Makes the name of a file last through a power cut, and those of the
/// folders above it: nobody knows which of them are new and not synced yet.
#[cfg(unix)]
fn sync_names(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let folder = fs::canonicalize(folder_of(path))?;
    let disk = fs::metadata(&folder)?.dev();
    for above in folder.ancestors() {
        // The name of a disk isn't on that disk.
        if fs::metadata(above)?.dev() != disk {
            break;
        }
        #[cfg(test)]
        faults::check(above)?;
        match fs::File::open(above).and_then(|folder| folder.sync_all()) {
            // One that only others may read, such as `/home`, isn't new.
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied && above != folder => {}
            Err(e) => {
                let text = format!("can't sync the folder {}: {e}", above.display());
                return Err(io::Error::new(e.kind(), text));
            }
            Ok(()) => {}
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn sync_names(_: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "folders can't be synced on this system",
    ))
}

/// Lets tests see what gets synced, and make it fail.
#[cfg(test)]
mod faults {
    use std::cell::RefCell;
    use std::io;
    use std::path::{Path, PathBuf};

    thread_local! {
        pub static SYNCED: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
        pub static BROKEN: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    pub fn check(path: &Path) -> io::Result<()> {
        SYNCED.with_borrow_mut(|synced| synced.push(path.to_owned()));
        match BROKEN.with_borrow(|broken| broken.as_deref() == Some(path)) {
            true => Err(io::Error::other("injected")),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEEP: FinishOptions = FinishOptions {
        replace: false,
        durable: false,
    };
    const DURABLE: FinishOptions = FinishOptions {
        replace: false,
        durable: true,
    };

    fn new(path: &Path, bytes: &[u8]) -> NewFile {
        let mut file = NewFile::create(path).unwrap();
        file.write_all(bytes).unwrap();
        file
    }

    fn names(folder: &Path) -> Vec<String> {
        let all = fs::read_dir(folder).unwrap();
        let mut all: Vec<_> = all
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn a_taken_name_keeps_its_file_and_the_new_one_waits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        // Both start while the name is free.
        let (first, second) = (new(&path, b"one"), new(&path, b"two"));
        first.finish_with(KEEP).unwrap();
        let Err(FinishError::NotPlaced { mut file, error }) = second.finish_with(KEEP) else {
            panic!("it replaced the first one");
        };
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"one");
        for wrong in ["", ".", "..", "/b", "../b", "x/b", "b/", "./b", "x/../b"] {
            let error = file.set_name(wrong).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{wrong}");
            assert_eq!(file.path(), path);
        }
        #[cfg(windows)]
        for wrong in ["C:b", r"C:\b", r"x\b", r"\b"] {
            assert!(file.set_name(wrong).is_err(), "{wrong}");
        }
        file.set_name("b").unwrap();
        assert_eq!(file.path(), dir.path().join("b"));
        file.finish_with(KEEP).unwrap();
        assert_eq!(fs::read(dir.path().join("b")).unwrap(), b"two");
        // Giving up leaves nothing behind, and a plain finish replaces.
        drop(new(&path, b"three").finish_with(KEEP).unwrap_err());
        drop(new(&path, b"half"));
        assert_eq!(names(dir.path()), ["a", "b"]);
        new(&path, b"four").finish().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"four");
    }

    #[cfg(unix)]
    #[test]
    fn a_name_need_not_be_text() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let mut file = new(&dir.path().join("a"), b"one");
        let name = OsStr::from_bytes(b"b\xff..");
        file.set_name(name).unwrap();
        assert_eq!(file.path().file_name(), Some(name));
        // Not every disk takes one.
        if file.finish_with(KEEP).is_ok() {
            assert_eq!(fs::read(dir.path().join(name)).unwrap(), b"one");
        }
    }

    #[test]
    fn only_one_of_many_threads_gets_the_name() {
        let dir = tempfile::tempdir().unwrap();
        for round in 0..20 {
            let path = dir.path().join(round.to_string());
            let start = std::sync::Barrier::new(4);
            let won: Vec<u8> = std::thread::scope(|scope| {
                let all = [0u8, 1, 2, 3].map(|i| {
                    let (path, start) = (&path, &start);
                    scope.spawn(move || {
                        let file = new(path, &[i; 100_000]);
                        start.wait();
                        file.finish_with(KEEP).is_ok().then_some(i)
                    })
                });
                all.into_iter().filter_map(|t| t.join().unwrap()).collect()
            });
            assert_eq!(won.len(), 1);
            assert!(fs::read(&path).unwrap() == [won[0]; 100_000]);
        }
        assert_eq!(names(dir.path()).len(), 20);
    }

    #[test]
    fn contents_that_do_not_sync_are_not_placed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        fs::write(&path, b"old").unwrap();
        faults::BROKEN.set(Some(path.clone()));
        let error = new(&path, b"new").finish_with(FinishOptions::default());
        let Err(FinishError::NotPlaced { file, error }) = error else {
            panic!("{error:?}");
        };
        assert_eq!(error.to_string(), "injected");
        assert_eq!(fs::read(&path).unwrap(), b"old");
        faults::BROKEN.set(None);
        file.finish().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }

    #[cfg(unix)]
    #[test]
    fn a_durable_finish_syncs_every_folder_above() {
        let dir = tempfile::tempdir().unwrap();
        let top = fs::canonicalize(dir.path()).unwrap();
        let path = top.join("new/deep/a");
        let file = new(&path, b"one");
        faults::SYNCED.take();
        file.finish_with(KEEP).unwrap();
        assert_eq!(faults::SYNCED.take(), [path.as_path()], "no folder");
        fs::remove_file(&path).unwrap();
        new(&path, b"one").finish_with(DURABLE).unwrap();
        let synced = faults::SYNCED.take();
        let expected = [
            path.clone(),
            top.join("new/deep"),
            top.join("new"),
            top.clone(),
        ];
        assert_eq!(synced[..4], expected);

        // The file is there, and only the name is tried again.
        faults::BROKEN.set(Some(top.clone()));
        let path = top.join("new/deep/b");
        let error = new(&path, b"two").finish_with(DURABLE).unwrap_err();
        assert!(error.to_string().contains("is written"), "{error}");
        let FinishError::NotDurable(left) = error else {
            panic!("{error:?}");
        };
        assert_eq!(fs::read(left.path()).unwrap(), b"two");
        let left = left.sync().unwrap_err();
        assert_eq!(left.error().to_string(), "injected");
        faults::BROKEN.set(None);
        left.sync().unwrap();
        assert_eq!(names(&top.join("new/deep")), ["a", "b"]);
    }

    #[cfg(not(unix))]
    #[test]
    fn a_system_that_cannot_sync_folders_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        let error = new(&path, b"one").finish_with(DURABLE).unwrap_err();
        assert_eq!(error.error().kind(), io::ErrorKind::Unsupported);
        assert!(matches!(error, FinishError::NotDurable(_)));
        assert_eq!(fs::read(&path).unwrap(), b"one");
    }
}
