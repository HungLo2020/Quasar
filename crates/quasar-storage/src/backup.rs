//! The copy of a document from before the last save.
use crate::disk::unfinished;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use tempfile::TempPath;

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push("~");
    path.with_file_name(name)
}

/// What a file has now, as its backup. Unless the save is [done](Self::done),
/// the backup from before comes back.
pub(crate) struct Backup {
    at: PathBuf,
    /// The backup from before, under another name.
    before: Option<TempPath>,
    is_done: bool,
}

impl Backup {
    /// Copies the file at `path` in one step. A link where the backup goes is
    /// replaced, not followed.
    pub fn make(path: &Path, folder: &Path) -> io::Result<Self> {
        let mut file = fs::File::open(path)?;
        let mut copy = unfinished(folder, &mut tempfile::Builder::new())?;
        io::copy(&mut file, &mut copy)?;
        let permissions = file.metadata()?.permissions();
        copy.as_file().set_permissions(permissions)?;
        copy.as_file().sync_all()?;
        let at = backup_path(path);
        let before = match fs::symlink_metadata(&at) {
            Ok(meta) if meta.is_dir() => {
                let what = format!("the backup {} is a folder", at.display());
                return Err(io::Error::other(what));
            }
            Ok(_) => Some(set_aside(&at, folder)?),
            Err(_) => None,
        };
        let backup = Self {
            at,
            before,
            is_done: false,
        };
        // From here on, a failure brings back the one from before.
        copy.persist(&backup.at).map_err(|e| e.error)?;
        Ok(backup)
    }

    /// The file is saved.
    pub fn done(mut self) {
        self.is_done = true;
    }
}

/// Gives a backup a second name, or another one where there are no links. It
/// is one that nobody cleans up.
fn set_aside(at: &Path, folder: &Path) -> io::Result<TempPath> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".before-");
    let aside = builder.make_in(folder, |to| match fs::hard_link(at, to) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => fs::rename(at, to),
        linked => linked,
    })?;
    Ok(aside.into_temp_path())
}

impl Drop for Backup {
    fn drop(&mut self) {
        if self.is_done {
            return;
        }
        match self.before.take() {
            Some(before) => {
                // Rather under the other name than gone.
                if let Err(e) = before.persist(&self.at) {
                    let _ = e.path.keep();
                }
            }
            None => drop(fs::remove_file(&self.at)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_that_fails_leaves_the_backup_from_before() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let count = || fs::read_dir(dir.path()).unwrap().count();
        fs::write(at("a"), b"two").unwrap();
        drop(Backup::make(&at("a"), dir.path()).unwrap());
        assert_eq!(count(), 1, "there was none");
        fs::write(at("a~"), b"one").unwrap();
        let backup = Backup::make(&at("a"), dir.path()).unwrap();
        assert_eq!(fs::read(at("a~")).unwrap(), b"two");
        drop(backup);
        assert_eq!(fs::read(at("a~")).unwrap(), b"one");
        Backup::make(&at("a"), dir.path()).unwrap().done();
        assert_eq!(fs::read(at("a~")).unwrap(), b"two");
        assert_eq!(count(), 2);
        // A folder is not a backup.
        fs::remove_file(at("a~")).unwrap();
        fs::create_dir(at("a~")).unwrap();
        fs::write(at("a~/mine"), b"mine").unwrap();
        assert!(Backup::make(&at("a"), dir.path()).is_err());
        assert_eq!(fs::read(at("a~/mine")).unwrap(), b"mine");
        assert_eq!(count(), 2);
    }
}
