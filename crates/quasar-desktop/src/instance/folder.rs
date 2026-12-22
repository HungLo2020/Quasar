//! The private folder a program's running copy is found through.
use std::{
    io::{Error, ErrorKind, Result},
    path::PathBuf,
};

/// Creates the folder where needed and makes sure that nobody else can open
/// it: whoever can write there could pose as the running copy.
pub fn for_program(id: &str) -> Result<PathBuf> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    if id.is_empty() || id.starts_with('.') || !id.chars().all(allowed) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("\"{id}\" cannot name a program"),
        ));
    }
    private(id)
}

#[cfg(unix)]
fn private(id: &str) -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let me = rustix::process::geteuid().as_raw();
    let folder = match std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir).join(id),
        None => std::env::temp_dir().join(format!("{id}-{me}")),
    };
    match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    // Someone else may have made it first in a shared temporary folder.
    let found = std::fs::symlink_metadata(&folder)?;
    if !found.is_dir() || found.uid() != me || found.mode() & 0o077 != 0 {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            format!("{} is open to other people", folder.display()),
        ));
    }
    Ok(folder)
}

#[cfg(not(unix))]
fn private(id: &str) -> Result<PathBuf> {
    // The person's own application data, which others cannot read.
    let data = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "LOCALAPPDATA is not set"))?;
    let folder = PathBuf::from(data).join(id).join("instance");
    std::fs::create_dir_all(&folder)?;
    Ok(folder)
}
