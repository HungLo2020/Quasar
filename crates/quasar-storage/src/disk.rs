//! Room on the disk, and the files that wait beside others until they are
//! whole.
use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::Path;
use tempfile::{Builder, NamedTempFile};

/// What a file is called while it is written: `.saving-Ab3dE9.tmp`.
const UNFINISHED: (&str, &str) = (".saving-", ".tmp");

/// How many bytes the user can still write on the disk that holds `path`.
/// The path may be missing yet: the nearest folder above it counts.
///
/// Another program can fill the disk at any time, so a save can fail with
/// [`SaveProblem::DiskFull`](crate::SaveProblem::DiskFull) all the same. Ask
/// now and then, for example after a save, to warn before it is too late.
pub fn free_space(path: &Path) -> io::Result<u64> {
    let path = std::path::absolute(path)?;
    let folder = path.ancestors().find(|p| p.is_dir());
    free_in(folder.ok_or(io::ErrorKind::NotFound)?)
}

#[cfg(unix)]
#[allow(clippy::unnecessary_cast, reason = "the sizes differ between systems")]
fn free_in(folder: &Path) -> io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes())?;
    let mut disk = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `folder` ends with a zero byte, and both live through the
    // call. Zeros are a valid `statvfs`.
    let disk = unsafe {
        if libc::statvfs(folder.as_ptr(), disk.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        disk.assume_init()
    };
    Ok((disk.f_bavail as u64).saturating_mul(disk.f_frsize as u64))
}

#[cfg(windows)]
fn free_in(folder: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let folder: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    let none = std::ptr::null_mut();
    // SAFETY: `folder` ends with a zero, both live through the call, and the
    // numbers that nobody asks for may be null.
    match unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut free, none, none) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(free),
    }
}

/// A new file in `folder` that is to take the place of another one. It is
/// locked for as long as it is open, so that [`remove_unfinished_saves`]
/// leaves it alone.
pub(crate) fn unfinished(
    folder: &Path,
    builder: &mut Builder<'_, '_>,
) -> io::Result<NamedTempFile> {
    builder.prefix(UNFINISHED.0).suffix(UNFINISHED.1);
    loop {
        let file = builder.tempfile_in(folder)?;
        // Not every disk has locks. There nothing is ever cleaned up.
        let is_ours = !matches!(file.as_file().try_lock(), Err(TryLockError::WouldBlock));
        // Somebody may have cleaned it up before it was locked.
        if is_ours && file.path().exists() {
            return Ok(file);
        }
    }
}

/// Deletes the files in `folder` that programs were still writing with
/// [`save_file`](crate::save_file), [`write_atomic`](crate::write_atomic) or
/// [`write_json`](crate::write_json) when they were killed, and says how
/// many. They are called `.saving-` and something, and none of them ever
/// counted. Those that a program is writing now stay, and folders inside are
/// not looked at.
///
/// Call it when a folder with saves is opened. [`Slots`](crate::slots::Slots)
/// clean up by themselves.
///
/// A file with several hard links is written in place, with its old contents
/// in a file called `.before-` and something. Those may be the only ones
/// left, so they are never deleted here.
pub fn remove_unfinished_saves(folder: &Path) -> io::Result<usize> {
    let entries = match fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        entries => entries?,
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let is_file = entry.file_type().is_ok_and(|t| t.is_file());
        if is_file && is_unfinished(&entry.file_name()) {
            removed += usize::from(remove_if_left(&entry.path()));
        }
    }
    Ok(removed)
}

fn is_unfinished(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with(UNFINISHED.0) && name.ends_with(UNFINISHED.1)
}

fn remove_if_left(path: &Path) -> bool {
    // Its writer has it locked until it is done, or gone.
    let file = File::open(path);
    file.is_ok_and(|file| file.try_lock().is_ok() && fs::remove_file(path).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SaveOptions, save_file, write_atomic};

    #[test]
    fn free_space_is_that_of_the_disk_below() {
        let dir = tempfile::tempdir().unwrap();
        let free = free_space(dir.path()).unwrap();
        assert!(free > 0);
        let missing = free_space(&dir.path().join("saves/first/world.json")).unwrap();
        // Other programs write in the meantime.
        assert!(missing.abs_diff(free) < free / 2 + (1 << 30));
        assert!(free_space(Path::new("not-there-yet")).is_ok());
    }

    #[test]
    fn only_what_nobody_writes_any_more_is_cleaned_up() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        assert_eq!(remove_unfinished_saves(&at("missing")).unwrap(), 0);
        write_atomic(&at("a"), b"a").unwrap();
        save_file(&at("b"), b"b", &SaveOptions::default()).unwrap();
        let kept = [".saving-notes", ".before-AbCdEf", ".tmpAbCdEf", "x.tmp"];
        for name in kept {
            fs::write(at(name), b"mine").unwrap();
        }
        fs::create_dir(at(".saving-folder.tmp")).unwrap();
        // A program that was killed, and one that still writes.
        fs::write(at(".saving-AbCdEf.tmp"), b"half").unwrap();
        let writing = unfinished(dir.path(), &mut Builder::new()).unwrap();
        assert_eq!(remove_unfinished_saves(dir.path()).unwrap(), 1);
        assert!(!at(".saving-AbCdEf.tmp").exists() && writing.path().exists());
        writing.persist(at("c")).unwrap();
        assert_eq!(remove_unfinished_saves(dir.path()).unwrap(), 0);
        let names = kept.iter().chain(&["a", "b", "c", ".saving-folder.tmp"]);
        assert!(names.clone().all(|name| at(name).exists()));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), names.count());
    }

    /// Saving goes on while another thread cleans up all the time.
    #[test]
    fn cleaning_up_never_disturbs_a_save() {
        let dir = tempfile::tempdir().unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        let order = std::sync::atomic::Ordering::Relaxed;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(order) {
                    remove_unfinished_saves(dir.path()).unwrap();
                }
            });
            let mut result = Ok(());
            for i in 0..300u32 {
                let bytes = i.to_le_bytes();
                result = write_atomic(&dir.path().join("file"), &bytes);
                if result.is_err() {
                    break;
                }
            }
            done.store(true, order);
            result.unwrap();
        });
        assert_eq!(
            fs::read(dir.path().join("file")).unwrap(),
            299u32.to_le_bytes()
        );
    }
}
