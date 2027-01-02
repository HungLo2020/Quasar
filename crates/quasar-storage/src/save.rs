//! Saving the user's own files: a failed save leaves the old contents, the
//! file stays what it was (permissions, owner, links), and changes made by
//! other programs are noticed instead of overwritten.
use crate::backup::Backup;
use crate::disk::unfinished;
use crate::turn::Turn;
use serde::{Deserialize, Serialize};
use siphasher::sip128::{Hasher128, SipHasher13};
use std::{
    fmt, fs,
    hash::Hasher,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tempfile::{NamedTempFile, PersistError};

/// Which contents a file had: its length and a checksum. The same contents
/// give the same version in every run, so it can be stored.
///
/// It notices accidents, not forgeries: the checksum is not a cryptographic
/// one.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileVersion {
    len: u64,
    checksum: String,
}

impl FileVersion {
    /// The version of a file with these contents.
    pub fn of(bytes: &[u8]) -> Self {
        let mut hasher = SipHasher13::new();
        hasher.write(bytes);
        Self::from_hash(bytes.len() as u64, &hasher)
    }

    /// The version of a file now, read piece by piece; `None` when there is
    /// no file.
    pub fn read(path: &Path) -> io::Result<Option<Self>> {
        let mut file = match open_regular(path) {
            Ok((file, _)) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut hasher = SipHasher13::new();
        let mut buffer = vec![0; 64 * 1024];
        let mut len = 0;
        loop {
            match file.read(&mut buffer) {
                Ok(0) => return Ok(Some(Self::from_hash(len, &hasher))),
                Ok(n) => {
                    hasher.write(&buffer[..n]);
                    len += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    fn from_hash(len: u64, hasher: &SipHasher13) -> Self {
        Self {
            len,
            checksum: format!("{:032x}", hasher.finish128().as_u128()),
        }
    }

    /// The length of the contents in bytes.
    #[expect(clippy::len_without_is_empty, reason = "it is not a collection")]
    pub fn len(&self) -> u64 {
        self.len
    }
}

/// Opens a file for reading if it is an ordinary one. This never waits, as
/// opening a pipe would.
pub(crate) fn open_regular(path: &Path) -> io::Result<(fs::File, fs::Metadata)> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other(format!(
            "{} is not an ordinary file",
            path.display()
        )));
    }
    Ok((file, meta))
}

/// What a file must look like for [`save_file`] to write it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Expect {
    /// Anything: what is there is replaced.
    #[default]
    Anything,
    /// There is no such file yet.
    Missing,
    /// The contents the program last read or wrote.
    Version(FileVersion),
}

impl From<Option<FileVersion>> for Expect {
    /// `None`, as [`FileVersion::read`] gives it, means there is no file.
    fn from(version: Option<FileVersion>) -> Self {
        version.map_or(Self::Missing, Self::Version)
    }
}

/// How [`save_file`] saves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveOptions {
    pub expect: Expect,
    /// Also replace a file that the user has marked read-only. Ask first.
    pub replace_read_only: bool,
    /// Keep the previous contents beside the file, with `~` after its name. A
    /// save that fails leaves the backup from before.
    pub backup: bool,
}

/// Why a file was not saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveProblem {
    /// Another program changed the file.
    Changed,
    /// Another program deleted the file.
    Removed,
    /// A file is there that was not there before.
    Exists,
    /// The file is marked read-only; see [`SaveOptions::replace_read_only`].
    ReadOnly,
    /// Another program was saving the file for too long. Try again.
    Busy,
    /// The user may not write there.
    NotAllowed,
    /// The disk is full, or the user may not have more of it. See
    /// [`free_space`](crate::free_space).
    DiskFull,
    /// Anything else.
    Failed,
}

impl SaveProblem {
    /// What an error of the system means for a save, also one of
    /// [`write_atomic`](crate::write_atomic) or [`slots`](crate::slots).
    pub fn of(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied => Self::NotAllowed,
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Failed,
        }
    }
}

/// A save that did not happen. The file has its old contents, unless the
/// message says otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveError {
    pub problem: SaveProblem,
    pub message: String,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SaveError {}

fn error(path: &Path, problem: SaveProblem, what: impl fmt::Display) -> SaveError {
    SaveError {
        problem,
        message: format!("{}: {what}", path.display()),
    }
}

fn io_error(path: &Path, e: &io::Error) -> SaveError {
    let problem = SaveProblem::of(e);
    match problem {
        SaveProblem::NotAllowed => error(path, problem, "not allowed to write here"),
        SaveProblem::DiskFull => error(path, problem, "the disk is full"),
        _ => error(path, problem, e),
    }
}

/// Saves `bytes` as the file at `path`, and gives its new version.
///
/// - The new contents are written beside the file and then take its place,
///   so a full disk or a crash leaves the old contents.
/// - Permissions, owner and extended attributes stay. A symbolic link is
///   followed. A file with several hard links keeps them; it has to be
///   written in place, and a copy of the old contents is kept beside it
///   until that is done.
/// - [`SaveOptions::expect`] refuses to overwrite what another program wrote
///   since. It is checked right before the file is replaced.
/// - Saves of one file by this function wait for each other, in all programs
///   of the user on this computer. Of several that expect the same contents
///   one succeeds, and the others find [`SaveProblem::Changed`].
///
/// A program that writes the file in another way doesn't wait. What it writes
/// in the moment between the check and the replacing is lost; no system can
/// rule that out. Neither do other computers on a shared folder wait, nor
/// disks without locks.
///
/// Missing folders are made.
pub fn save_file(
    path: &Path,
    bytes: &[u8],
    options: &SaveOptions,
) -> Result<FileVersion, SaveError> {
    save(path, bytes, options).map(|saved| saved.version)
}

/// What a save has written.
struct Saved {
    version: FileVersion,
    /// The file itself, even if another one has its name by now.
    seen: Option<Seen>,
}

impl Saved {
    fn new(bytes: &[u8], file: &fs::File) -> Self {
        Self {
            version: FileVersion::of(bytes),
            seen: file.metadata().ok().map(|meta| Seen::of(&meta)),
        }
    }
}

fn save(path: &Path, bytes: &[u8], options: &SaveOptions) -> Result<Saved, SaveError> {
    let path = &follow_links(path).map_err(|e| io_error(path, &e))?;
    let fail = |e: io::Error| io_error(path, &e);
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(folder).map_err(fail)?;
    let old = match fs::metadata(path) {
        Ok(meta) if !meta.is_file() => {
            return Err(error(path, SaveProblem::Failed, "not an ordinary file"));
        }
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return write_new(path, folder, bytes, options);
        }
        Err(e) => return Err(fail(e)),
    };
    if !may_write(path, &old) {
        if !owned(&old) {
            return Err(error(
                path,
                SaveProblem::NotAllowed,
                "not allowed to write here",
            ));
        }
        if !options.replace_read_only {
            return Err(error(
                path,
                SaveProblem::ReadOnly,
                "the file is marked read-only",
            ));
        }
    }
    check(path, &options.expect)?;
    if links(&old) == 1
        && let Some(done) = replace(path, folder, bytes, &old, options)?
    {
        return Ok(done);
    }
    write_in_place(path, folder, bytes, options, &old)
}

/// Waits for other saves of the file. Who writes over anything doesn't wait
/// forever.
fn take_turn(path: &Path, expect: &Expect) -> Result<Option<Turn>, SaveError> {
    match Turn::take(path) {
        Ok(turn) => Ok(Some(turn)),
        Err(_) if *expect == Expect::Anything => Ok(None),
        Err(_) => Err(error(
            path,
            SaveProblem::Busy,
            "another program is saving the file",
        )),
    }
}

/// The backup that `options` ask for, made by whoever has the turn.
fn back_up(path: &Path, folder: &Path, options: &SaveOptions) -> Result<Option<Backup>, SaveError> {
    let backup = options.backup.then(|| Backup::make(path, folder));
    backup.transpose().map_err(|e| io_error(path, &e))
}

/// Gives a new file its name. Who expects no file never replaces one, whatever
/// was there a moment ago.
fn give_name(
    new: NamedTempFile,
    path: &Path,
    expect: &Expect,
    is_missing: bool,
) -> Result<fs::File, PersistError> {
    match is_missing || *expect == Expect::Missing {
        true => new.persist_noclobber(path),
        false => new.persist(path),
    }
}

/// Gives a whole new file its name, if what the options expect still holds.
fn publish(
    mut new: NamedTempFile,
    path: &Path,
    folder: &Path,
    bytes: &[u8],
    options: &SaveOptions,
) -> Result<Saved, SaveError> {
    let expect = &options.expect;
    let saved = Saved::new(bytes, new.as_file());
    loop {
        let turn = take_turn(path, expect)?;
        check(path, expect)?;
        let is_missing = turn.as_ref().is_some_and(|turn| turn.is_missing);
        let backup = match is_missing || *expect == Expect::Missing {
            true => None,
            false => back_up(path, folder, options)?,
        };
        let Err(lost) = give_name(new, path, expect, is_missing) else {
            backup.into_iter().for_each(Backup::done);
            return Ok(saved);
        };
        let exists = lost.error.kind() == io::ErrorKind::AlreadyExists;
        match expect {
            // Somebody else has just made it: now it is replaced.
            Expect::Anything if is_missing && exists => new = lost.file,
            // Not every disk can do it without replacing.
            Expect::Anything if is_missing => {
                let placed = lost.file.persist(path);
                return placed.map(|_| saved).map_err(|e| io_error(path, &e.error));
            }
            _ if exists => return Err(exists_now(path)),
            _ => return Err(io_error(path, &lost.error)),
        }
    }
}

fn exists_now(path: &Path) -> SaveError {
    error(
        path,
        SaveProblem::Exists,
        "there is a file with this name now",
    )
}

/// Where a path leads after its links. The file itself may be missing.
fn follow_links(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_path_buf();
    // The number of links Linux follows.
    for _ in 0..40 {
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let to = fs::read_link(&path)?;
                path = path.parent().unwrap_or(Path::new("")).join(to);
            }
            _ => return Ok(path),
        }
    }
    Err(io::Error::other("too many links lead to each other"))
}

fn check(path: &Path, expect: &Expect) -> Result<(), SaveError> {
    let changed = || {
        error(
            path,
            SaveProblem::Changed,
            "another program changed the file",
        )
    };
    match expect {
        Expect::Anything => Ok(()),
        Expect::Missing if fs::symlink_metadata(path).is_ok() => Err(exists_now(path)),
        Expect::Missing => Ok(()),
        Expect::Version(expected) => {
            // Another length needs no reading.
            if fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() != expected.len) {
                return Err(changed());
            }
            match FileVersion::read(path).map_err(|e| io_error(path, &e))? {
                None => Err(error(
                    path,
                    SaveProblem::Removed,
                    "another program deleted the file",
                )),
                Some(now) if now != *expected => Err(changed()),
                Some(_) => Ok(()),
            }
        }
    }
}

fn write_new(
    path: &Path,
    folder: &Path,
    bytes: &[u8],
    options: &SaveOptions,
) -> Result<Saved, SaveError> {
    let fail = |e: io::Error| io_error(path, &e);
    check(path, &options.expect)?;
    // Temporary files are private; a new document gets the usual
    // permissions, less what the user's mask takes away.
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let mut new = unfinished(folder, &mut builder).map_err(fail)?;
    new.write_all(bytes).map_err(fail)?;
    new.as_file().sync_all().map_err(fail)?;
    let saved = publish(new, path, folder, bytes, options)?;
    sync_folder(folder);
    Ok(saved)
}

/// Puts a new file in the old one's place. `None` when the new file could
/// not get everything the old one has, or the folder takes no new files.
fn replace(
    path: &Path,
    folder: &Path,
    bytes: &[u8],
    old: &fs::Metadata,
    options: &SaveOptions,
) -> Result<Option<Saved>, SaveError> {
    let fail = |e: io::Error| io_error(path, &e);
    let mut new = match unfinished(folder, &mut tempfile::Builder::new()) {
        Ok(new) => new,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(None),
        Err(e) => return Err(fail(e)),
    };
    if !take_after(path, old, new.as_file()).map_err(fail)? {
        return Ok(None);
    }
    new.write_all(bytes).map_err(fail)?;
    new.as_file().sync_all().map_err(fail)?;
    // Windows does not replace a read-only file.
    #[cfg(windows)]
    let _ = set_writable(path, old);
    let placed = publish(new, path, folder, bytes, options);
    #[cfg(windows)]
    let _ = fs::set_permissions(path, old.permissions());
    let saved = placed?;
    sync_folder(folder);
    Ok(Some(saved))
}

/// Overwrites the file itself. The old contents wait beside it (or among the
/// temporary files, where the folder takes no new ones) until that is done.
fn write_in_place(
    path: &Path,
    folder: &Path,
    bytes: &[u8],
    options: &SaveOptions,
    old: &fs::Metadata,
) -> Result<Saved, SaveError> {
    let fail = |e: io::Error| io_error(path, &e);
    let unlocked = !may_write(path, old);
    if unlocked {
        set_writable(path, old).map_err(fail)?;
    }
    let result = (|| {
        let _turn = take_turn(path, &options.expect)?;
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(fail)?;
        let mut before = tempfile::Builder::new();
        before.prefix(".before-");
        let mut kept = before
            .tempfile_in(folder)
            .or_else(|_| before.tempfile())
            .map_err(fail)?;
        io::copy(&mut file, &mut kept).map_err(fail)?;
        kept.as_file().sync_all().map_err(fail)?;
        check(path, &options.expect)?;
        let backup = back_up(path, folder, options)?;
        let write = overwrite(&mut file, &mut { bytes });
        let Err(e) = write else {
            backup.into_iter().for_each(Backup::done);
            return Ok(Saved::new(bytes, &file));
        };
        let restored = kept
            .seek(SeekFrom::Start(0))
            .and_then(|_| overwrite(&mut file, &mut kept));
        match restored {
            Ok(()) => Err(fail(e)),
            Err(_) => {
                let place = kept.keep().map(|(_, at)| at.display().to_string());
                Err(error(
                    path,
                    SaveProblem::Failed,
                    match place {
                        Ok(at) => format!("{e}. The old contents are in {at}"),
                        Err(lost) => format!("{e}, and the old contents are lost: {lost}"),
                    },
                ))
            }
        }
    })();
    if unlocked {
        let _ = fs::set_permissions(path, old.permissions());
    }
    result
}

fn overwrite(file: &mut fs::File, from: &mut impl Read) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    file.set_len(0)?;
    io::copy(from, file)?;
    file.sync_all()
}

/// Makes the change of names itself last through a power cut.
pub(crate) fn sync_folder(folder: &Path) {
    #[cfg(unix)]
    if let Ok(folder) = fs::File::open(folder) {
        let _ = folder.sync_all();
    }
    #[cfg(not(unix))]
    let _ = folder;
}

fn set_writable(path: &Path, old: &fs::Metadata) -> io::Result<()> {
    let mut permissions = old.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(permissions.mode() | 0o200);
    }
    #[cfg(not(unix))]
    #[expect(
        clippy::permissions_set_readonly_false,
        reason = "there are no groups to open it to here"
    )]
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions)
}

#[cfg(unix)]
fn may_write(path: &Path, _meta: &fs::Metadata) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` ends with a zero byte and lives through the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}
#[cfg(not(unix))]
fn may_write(_path: &Path, meta: &fs::Metadata) -> bool {
    !meta.permissions().readonly()
}

#[cfg(unix)]
fn owned(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: `geteuid` only returns a number.
    meta.uid() == unsafe { libc::geteuid() }
}
#[cfg(not(unix))]
fn owned(_meta: &fs::Metadata) -> bool {
    true
}

#[cfg(unix)]
fn links(meta: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::nlink(meta)
}
#[cfg(not(unix))]
fn links(_meta: &fs::Metadata) -> u64 {
    1
}

/// Gives `new` the owner, permissions and attributes of the old file.
/// `false` when it cannot have all of them.
fn take_after(path: &Path, old: &fs::Metadata, new: &fs::File) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let made = new.metadata()?;
        if (old.uid(), old.gid()) != (made.uid(), made.gid())
            && std::os::unix::fs::fchown(new, Some(old.uid()), Some(old.gid())).is_err()
        {
            return Ok(false);
        }
    }
    #[cfg(target_os = "linux")]
    if !copy_attributes(path, new) {
        return Ok(false);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = path;
    // Last: a change of owner can take permissions away. On Windows the
    // read-only mark would stop the replacing, so it is set after that.
    #[cfg(not(windows))]
    new.set_permissions(old.permissions())?;
    #[cfg(windows)]
    let _ = (old, new);
    Ok(true)
}

/// Extended attributes: access lists, security labels, the user's own.
#[cfg(target_os = "linux")]
fn copy_attributes(from: &Path, to: &fs::File) -> bool {
    use std::{
        ffi::CString,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
        ptr::null_mut,
    };
    let Ok(from) = CString::new(from.as_os_str().as_bytes()) else {
        return true;
    };
    // SAFETY, for every call here: the names end with a zero byte, and each
    // buffer is as long as the length given with it.
    let size = unsafe { libc::listxattr(from.as_ptr(), null_mut(), 0) };
    let Ok(size @ 1..) = usize::try_from(size) else {
        return true;
    };
    let mut names = vec![0u8; size];
    let size = unsafe { libc::listxattr(from.as_ptr(), names.as_mut_ptr().cast(), size) };
    names.truncate(usize::try_from(size).unwrap_or(0));
    for name in names.split(|b| *b == 0).filter(|n| !n.is_empty()) {
        let Ok(name) = CString::new(name) else {
            continue;
        };
        let size = unsafe { libc::getxattr(from.as_ptr(), name.as_ptr(), null_mut(), 0) };
        let Ok(size) = usize::try_from(size) else {
            continue;
        };
        let mut value = vec![0u8; size];
        let size = unsafe {
            libc::getxattr(
                from.as_ptr(),
                name.as_ptr(),
                value.as_mut_ptr().cast(),
                size,
            )
        };
        let Ok(size) = usize::try_from(size) else {
            continue;
        };
        let set = unsafe {
            libc::fsetxattr(
                to.as_raw_fd(),
                name.as_ptr(),
                value.as_ptr().cast(),
                size,
                0,
            )
        };
        if set != 0 {
            return false;
        }
    }
    true
}

/// What [`FileWatch::check`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChange {
    /// The contents are others than before.
    Changed,
    /// The file is gone.
    Removed,
}

/// Notices when another program changes a file. Checking is cheap enough for
/// many files a second: the contents are only read again when the file's
/// time or size changed, or for the first seconds after that. A file written
/// with the same contents counts as unchanged.
///
/// It also remembers the [base](Self::base): the contents that the program's
/// own text was made from. [`Self::save`] only replaces those, however often
/// [`Self::check`] has seen others. Whoever edits the file answers a change
/// with one of these:
///
/// - [`Self::read`] loads the file again and drops the own text.
/// - [`Self::accept`] keeps the own text: the next save may replace what the
///   last check has seen. A change after that is refused again.
/// - [`Self::overwrite`] saves over whatever is there.
#[derive(Clone, Debug)]
pub struct FileWatch {
    path: PathBuf,
    seen: Option<Seen>,
    version: Option<FileVersion>,
    base: Option<FileVersion>,
}

impl FileWatch {
    /// Watches from what the file holds now. A missing file can be watched
    /// too: that it appears is a change.
    pub fn new(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let seen = Seen::at(&path);
        let version = FileVersion::read(&path)?;
        Ok(Self {
            path,
            seen,
            base: version.clone(),
            version,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The contents last seen or saved; `None` when there was no file.
    pub fn version(&self) -> Option<&FileVersion> {
        self.version.as_ref()
    }

    /// The contents that the program's own text was made from, which
    /// [`Self::save`] expects; `None` when there was no file.
    pub fn base(&self) -> Option<&FileVersion> {
        self.base.as_ref()
    }

    /// For text that was made from other contents, such as a draft from the
    /// last run.
    pub fn set_base(&mut self, base: Option<FileVersion>) {
        self.base = base;
    }

    /// Whether the last check has seen other contents than the base, so that
    /// a save would be refused.
    pub fn is_outdated(&self) -> bool {
        self.version != self.base
    }

    /// Reads the file and makes what it has now the base. `None` when there is
    /// no file; then a save makes it.
    pub fn read(&mut self) -> io::Result<Option<Vec<u8>>> {
        let seen = Seen::at(&self.path);
        let bytes = match open_regular(&self.path) {
            Ok((mut file, _)) => {
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                Some(bytes)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        self.seen = seen;
        self.version = bytes.as_deref().map(FileVersion::of);
        self.accept();
        Ok(bytes)
    }

    /// The next save may replace what the last check has seen.
    pub fn accept(&mut self) {
        self.base.clone_from(&self.version);
    }

    /// What changed since the last call. Each change is told once. The base
    /// stays.
    pub fn check(&mut self) -> io::Result<Option<FileChange>> {
        let seen = Seen::at(&self.path);
        let is_same = seen == self.seen && seen.is_some() == self.version.is_some();
        if is_same && !self.seen.as_ref().is_some_and(Seen::is_fresh) {
            return Ok(None);
        }
        let version = FileVersion::read(&self.path)?;
        self.seen = seen;
        if version == self.version {
            return Ok(None);
        }
        self.version = version;
        Ok(Some(match self.version {
            Some(_) => FileChange::Changed,
            None => FileChange::Removed,
        }))
    }

    /// Saves over the base (whatever `options` expects), so a change by
    /// another program is refused, also one that a check has told. The new
    /// contents are the base then, and are not reported as a change.
    pub fn save(&mut self, bytes: &[u8], options: &SaveOptions) -> Result<(), SaveError> {
        self.save_expecting(bytes, options, self.base.clone().into())
    }

    /// Saves over whatever is there.
    pub fn overwrite(&mut self, bytes: &[u8], options: &SaveOptions) -> Result<(), SaveError> {
        self.save_expecting(bytes, options, Expect::Anything)
    }

    fn save_expecting(
        &mut self,
        bytes: &[u8],
        options: &SaveOptions,
        expect: Expect,
    ) -> Result<(), SaveError> {
        let options = SaveOptions {
            expect,
            ..options.clone()
        };
        let saved = save(&self.path, bytes, &options)?;
        self.saved(saved);
        Ok(())
    }

    /// Another program may have written the file again by now: the next check
    /// sees that it is not the one from here.
    fn saved(&mut self, saved: Saved) {
        self.version = Some(saved.version);
        self.seen = saved.seen;
        self.accept();
    }
}

/// What changes when a file is written.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    time: SystemTime,
    len: u64,
    /// Which file it is, on Unix.
    id: u64,
}

impl Seen {
    fn at(path: &Path) -> Option<Self> {
        fs::metadata(path).ok().map(|meta| Self::of(&meta))
    }

    fn of(meta: &fs::Metadata) -> Self {
        Self {
            time: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            len: meta.len(),
            #[cfg(unix)]
            id: std::os::unix::fs::MetadataExt::ino(meta),
            #[cfg(not(unix))]
            id: 0,
        }
    }

    /// Whether the file is so new that another write could still get the same
    /// time. Disks count in steps of up to two seconds.
    fn is_fresh(&self) -> bool {
        let now = SystemTime::now();
        let age = now.duration_since(self.time);
        age.unwrap_or_else(|e| e.duration()) < Duration::from_secs(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(expect: Expect) -> SaveOptions {
        SaveOptions {
            expect,
            ..SaveOptions::default()
        }
    }

    #[test]
    fn a_watch_notices_who_wrote_right_after_its_own_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        let mut watch = FileWatch::new(&path).unwrap();
        // The same length, and maybe the same time.
        type Other = fn(&Path);
        let others: [(Other, FileChange); 3] = [
            (
                |path| fs::write(path, b"theirs").unwrap(),
                FileChange::Changed,
            ),
            (
                |path| {
                    save_file(path, b"theirs", &SaveOptions::default()).unwrap();
                },
                FileChange::Changed,
            ),
            (|path| fs::remove_file(path).unwrap(), FileChange::Removed),
        ];
        for (other, change) in others {
            let saved = save(&path, b"my own", &SaveOptions::default()).unwrap();
            other(&path);
            watch.saved(saved);
            assert_eq!(watch.check().unwrap(), Some(change));
            assert_eq!(watch.check().unwrap(), None);
            assert_eq!(watch.base(), Some(&FileVersion::of(b"my own")));
            assert!(watch.save(b"again", &SaveOptions::default()).is_err());
        }
        // Nobody else, or the same contents.
        let saved = save(&path, b"my own", &SaveOptions::default()).unwrap();
        fs::write(&path, b"my own").unwrap();
        watch.saved(saved);
        assert_eq!(watch.check().unwrap(), None);
        // A file with two names keeps its identity.
        #[cfg(unix)]
        {
            fs::hard_link(&path, dir.path().join("b")).unwrap();
            let saved = save(&path, b"my two", &SaveOptions::default()).unwrap();
            save_file(
                &dir.path().join("b"),
                b"theirs",
                &with(Expect::Version(FileVersion::of(b"my two"))),
            )
            .unwrap();
            watch.saved(saved);
            assert_eq!(watch.check().unwrap(), Some(FileChange::Changed));
        }
    }

    #[test]
    fn a_new_file_never_takes_the_place_of_another() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        // It was there, then it wasn't, and now it is again.
        for is_missing in [false, true] {
            fs::write(&path, b"theirs").unwrap();
            let new = unfinished(dir.path(), &mut tempfile::Builder::new()).unwrap();
            let lost = give_name(new, &path, &Expect::Missing, is_missing).unwrap_err();
            assert_eq!(lost.error.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&path).unwrap(), b"theirs");
        }
        let refused = save_file(&path, b"mine", &with(Expect::Missing)).unwrap_err();
        assert_eq!(refused.problem, SaveProblem::Exists);
    }
}
