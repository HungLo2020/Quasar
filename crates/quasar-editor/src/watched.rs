//! A file that is open in the editor and that other programs may change.
use quasar_storage::{Expect, FileVersion, FileWatch, SaveError, SaveOptions, SaveProblem};
use std::path::Path;

/// Remembers what the file held when the editor read or wrote it, so that
/// saving never replaces what another program wrote since.
#[derive(Clone, Debug)]
pub(crate) struct Watched {
    watch: FileWatch,
    /// The contents that the editor's changes were made to; `None` when
    /// there was no file.
    base: Option<FileVersion>,
    conflict: bool,
}

/// What [`Watched::poll`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// The file has other contents and nothing is unsaved: read it again,
    /// and say so with [`Watched::read`].
    Newer,
    /// The file changed under unsaved changes.
    Conflict,
    /// The file is gone.
    Missing,
}

impl Watched {
    /// `path`, as it is now.
    pub(crate) fn new(path: &Path) -> std::io::Result<Self> {
        let watch = FileWatch::new(path)?;
        Ok(Self {
            base: watch.version().cloned(),
            watch,
            conflict: false,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        self.watch.path()
    }

    /// The contents that the editor's changes were made to.
    pub(crate) fn base(&self) -> Option<&FileVersion> {
        self.base.as_ref()
    }

    /// The editor has read `bytes` from the file.
    pub(crate) fn read(&mut self, bytes: &[u8]) {
        self.base = Some(FileVersion::of(bytes));
        self.conflict = false;
    }

    /// The editor holds changes that were made to `base`: a conflict when
    /// the file has other contents.
    pub(crate) fn changes_of(&mut self, base: Option<FileVersion>) {
        self.base = base;
        self.conflict = self.differs();
    }

    /// The file, as it is, has another name now.
    pub(crate) fn rename(&mut self, path: &Path) {
        if let Ok(watch) = FileWatch::new(path) {
            self.watch = watch;
        }
    }

    fn differs(&self) -> bool {
        self.watch.version() != self.base.as_ref()
    }

    /// Whether another program changed the file under unsaved changes.
    pub(crate) fn conflict(&self) -> bool {
        self.conflict
    }

    /// Looks at the file. A conflict and a missing file are told once. Costs
    /// one `stat` when nothing changed.
    pub(crate) fn poll(&mut self, unsaved: bool) -> Option<Found> {
        // A file that can't be read now may be readable next time.
        self.watch.check().ok()?;
        if !self.differs() {
            self.conflict = false;
            return None;
        }
        let found = match self.watch.version() {
            None => Found::Missing,
            Some(_) if unsaved => Found::Conflict,
            Some(_) => return Some(Found::Newer),
        };
        (!std::mem::replace(&mut self.conflict, true)).then_some(found)
    }

    /// Writes the file; refused when another program changed it since the
    /// editor read it, unless `force`.
    pub(crate) fn save(&mut self, bytes: &[u8], force: bool) -> Result<(), SaveError> {
        let expect = match force {
            true => Expect::Anything,
            false => self.base.clone().into(),
        };
        let options = SaveOptions {
            expect,
            ..SaveOptions::default()
        };
        match quasar_storage::save_file(self.path(), bytes, &options) {
            Ok(version) => {
                self.base = Some(version);
                self.conflict = false;
                let _ = self.watch.check();
                Ok(())
            }
            Err(e) => {
                self.conflict |= in_conflict(&e);
                Err(e)
            }
        }
    }
}

/// Whether `e` says that another program changed the file.
pub(crate) fn in_conflict(e: &SaveError) -> bool {
    use SaveProblem as P;
    matches!(e.problem, P::Changed | P::Removed | P::Exists)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_by_others_are_noticed_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        std::fs::write(&path, "one").unwrap();
        let mut file = Watched::new(&path).unwrap();
        assert_eq!(file.poll(false), None);
        // Refused without anyone having looked at the file before.
        std::fs::write(&path, "their two").unwrap();
        let refused = file.save(b"my two", false).unwrap_err();
        assert!(in_conflict(&refused) && file.conflict());
        assert_eq!(std::fs::read(&path).unwrap(), b"their two");
        // With nothing unsaved it is only newer, until it is read.
        assert_eq!(file.poll(false), Some(Found::Newer));
        assert_eq!(file.poll(false), Some(Found::Newer));
        file.read(b"their two");
        assert_eq!((file.poll(false), file.conflict()), (None, false));
        // Told once; the same contents again are no conflict.
        std::fs::write(&path, "three").unwrap();
        assert_eq!(file.poll(true), Some(Found::Conflict));
        assert_eq!((file.poll(true), file.conflict()), (None, true));
        std::fs::write(&path, "their two").unwrap();
        assert_eq!((file.poll(true), file.conflict()), (None, false));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(file.poll(true), Some(Found::Missing));
        assert!(file.save(b"mine", false).is_err());
        file.save(b"mine", true).unwrap();
        assert_eq!((file.poll(false), file.conflict()), (None, false));
    }
}
