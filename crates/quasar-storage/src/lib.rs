//! Where portable games ([`GamePaths`]) and installed programs
//! ([`ProgramPaths`]) keep their files, and atomic JSON persistence.
mod disk;
mod program;
mod save;
mod saver;
pub mod slots;
pub use disk::{free_space, remove_unfinished_saves};
pub use program::ProgramPaths;
pub use save::{
    Expect, FileChange, FileVersion, FileWatch, SaveError, SaveOptions, SaveProblem, save_file,
};
pub use saver::FileSaver;

use serde::{Serialize, de::DeserializeOwned};
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// The folders of a portable game, which keeps everything in one place.
#[derive(Debug, Clone)]
pub struct GamePaths {
    pub root: PathBuf,
    pub app: PathBuf,
    pub save: PathBuf,
    pub config: PathBuf,
    pub shared_config: PathBuf,
    pub cache: PathBuf,
}

impl GamePaths {
    /// A launcher can set `GAME_DIR` for the root, and `GAME_APP_DIR`,
    /// `GAME_SAVE_DIR`, `GAME_CONFIG_DIR`, `GAME_SHARED_CONFIG_DIR` and
    /// `GAME_CACHE_DIR` for single folders. Without them, packaged `app/bin/<game>` resolves relative to the
    /// executable, regardless of working directory. An optional development root
    /// lets checkouts keep their data outside Cargo's build directory.
    pub fn discover(development_root: Option<&Path>) -> io::Result<Self> {
        Self::resolve(&std::env::current_exe()?, development_root, |key| {
            std::env::var_os(key)
        })
    }

    fn resolve(
        executable: &Path,
        development_root: Option<&Path>,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> io::Result<Self> {
        let bin = executable
            .parent()
            .ok_or_else(|| io::Error::other("executable has no parent"))?;
        let packaged_root = bin
            .parent()
            .filter(|app| {
                bin.file_name().is_some_and(|n| n == "bin")
                    && app.file_name().is_some_and(|n| n == "app")
            })
            .and_then(Path::parent);
        let root = env("GAME_DIR").map(PathBuf::from).unwrap_or_else(|| {
            packaged_root
                .or(development_root)
                .unwrap_or(bin)
                .to_path_buf()
        });
        let location =
            |key: &str, fallback: PathBuf| env(key).map(PathBuf::from).unwrap_or(fallback);
        let config = location("GAME_CONFIG_DIR", root.join("data/config"));
        Ok(Self {
            app: location("GAME_APP_DIR", root.join("app")),
            save: location("GAME_SAVE_DIR", root.join("data/save")),
            shared_config: location("GAME_SHARED_CONFIG_DIR", config.join("shared")),
            cache: location("GAME_CACHE_DIR", root.join("data/cache")),
            config,
            root,
        })
    }
}

/// Missing files return None; corrupt/unsupported data must be handled by the
/// caller, rather than silently overwritten with defaults.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// A file that appears under its name only once it is complete, for contents
/// that come in pieces, such as a download. Until [`finish`](Self::finish) it
/// is a temporary file in the same folder, and dropping it deletes that. What
/// a killed program leaves behind goes with [`remove_unfinished_saves`].
#[derive(Debug)]
pub struct NewFile {
    file: tempfile::NamedTempFile,
    path: PathBuf,
}

impl NewFile {
    /// Starts a file that will be at `path`, and makes the folders above it.
    pub fn create(path: &Path) -> io::Result<Self> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let file = disk::unfinished(parent, &mut tempfile::Builder::new())?;
        let path = path.to_owned();
        Ok(Self { file, path })
    }

    /// Waits until everything written is on the disk. [`finish`](Self::finish)
    /// does it too, and is quick if this was called just before.
    pub fn sync(&self) -> io::Result<()> {
        self.file.as_file().sync_all()
    }

    /// Puts the file in its place. A file that was there is replaced at once.
    pub fn finish(self) -> io::Result<()> {
        self.sync()?;
        self.file.persist(&self.path).map_err(|error| error.error)?;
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

/// Atomically replace a file with already serialized bytes. The temporary file is
/// created beside the destination and synced before replacement. The new file
/// does not keep the old one's permissions, and a link is replaced: for files
/// that belong to the user rather than to the program, use [`save_file`].
/// For contents that come in pieces there is [`NewFile`].
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = NewFile::create(path)?;
    file.write_all(bytes)?;
    file.finish()
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packaged_paths_and_overrides_do_not_depend_on_cwd() {
        let paths = GamePaths::resolve(
            Path::new("/games/Pong/app/bin/pong"),
            Some(Path::new("/dev")),
            |_| None,
        )
        .unwrap();
        assert_eq!(paths.save, Path::new("/games/Pong/data/save"));
        let paths = GamePaths::resolve(
            Path::new("/dev/target/debug/pong"),
            Some(Path::new("/dev")),
            |key| match key {
                "GAME_DIR" => Some("/moved/Pong".into()),
                "GAME_CONFIG_DIR" => Some("/override/config".into()),
                _ => None,
            },
        )
        .unwrap();
        assert_eq!(paths.shared_config, Path::new("/override/config/shared"));
        assert_eq!(paths.save, Path::new("/moved/Pong/data/save"));
    }

    #[test]
    fn atomic_replacement_and_corrupt_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data/save/test.json");
        assert!(read_json::<Vec<u32>>(&path).unwrap().is_none());
        write_json(&path, &vec![1, 2]).unwrap();
        write_json(&path, &vec![3]).unwrap();
        assert_eq!(read_json::<Vec<u32>>(&path).unwrap(), Some(vec![3]));
        fs::write(&path, "broken").unwrap();
        assert!(read_json::<Vec<u32>>(&path).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "broken");
    }
}
