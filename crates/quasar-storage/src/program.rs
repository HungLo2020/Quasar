//! Standard folders of an installed program.
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

/// Where an installed desktop program keeps its files: the user's standard
/// folders, each with a folder for the program inside. Portable
/// games use [`GamePaths`](crate::GamePaths) instead.
///
/// | | Linux | macOS | Windows |
/// |---|---|---|---|
/// | `config` | `$XDG_CONFIG_HOME` or `~/.config` | `~/Library/Application Support` | `%APPDATA%` |
/// | `data` | `$XDG_DATA_HOME` or `~/.local/share` | `~/Library/Application Support` | `%APPDATA%` |
/// | `state` | `$XDG_STATE_HOME` or `~/.local/state` | `~/Library/Application Support` | `%LOCALAPPDATA%` |
/// | `cache` | `$XDG_CACHE_HOME` or `~/.cache` | `~/Library/Caches` | `%LOCALAPPDATA%` (in `cache`) |
///
/// The folders are not created here; [`write_atomic`](crate::write_atomic) and
/// [`write_json`](crate::write_json) create the ones they need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramPaths {
    /// Settings a person may read, edit or copy to another computer.
    pub config: PathBuf,
    /// Files the program cannot make again.
    pub data: PathBuf,
    /// What to remember between runs on this computer: window size, recent
    /// files, logs.
    pub state: PathBuf,
    /// Files the program can make again; the person may delete them.
    pub cache: PathBuf,
}

impl ProgramPaths {
    /// The folders for the program called `name`, one plain folder name such
    /// as `notes`.
    pub fn discover(name: &str) -> io::Result<Self> {
        Self::resolve(name, Platform::CURRENT, |key| std::env::var_os(key))
    }

    /// The folders for the running program, called after its file (without
    /// `.exe`).
    pub fn of_this_program() -> io::Result<Self> {
        let program = std::env::current_exe()?;
        let name = program.file_stem().and_then(|name| name.to_str());
        Self::discover(name.unwrap_or_default())
    }

    fn resolve(
        name: &str,
        platform: Platform,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> io::Result<Self> {
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', ':', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{name:?} is not a plain folder name"),
            ));
        }
        // The XDG rules: a relative path in these variables is ignored.
        let folder = |key: &str| {
            env(key)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let need = |key: &str| {
            folder(key).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{key} does not name a folder"),
                )
            })
        };
        Ok(match platform {
            Platform::Xdg => {
                let at = |key: &str, fallback: &str| -> io::Result<PathBuf> {
                    match folder(key) {
                        Some(path) => Ok(path.join(name)),
                        None => Ok(need("HOME")?.join(fallback).join(name)),
                    }
                };
                Self {
                    config: at("XDG_CONFIG_HOME", ".config")?,
                    data: at("XDG_DATA_HOME", ".local/share")?,
                    state: at("XDG_STATE_HOME", ".local/state")?,
                    cache: at("XDG_CACHE_HOME", ".cache")?,
                }
            }
            Platform::Mac => {
                let library = need("HOME")?.join("Library");
                let support = library.join("Application Support").join(name);
                Self {
                    config: support.clone(),
                    data: support.clone(),
                    state: support,
                    cache: library.join("Caches").join(name),
                }
            }
            Platform::Windows => {
                let roaming = need("APPDATA")?.join(name);
                let local = need("LOCALAPPDATA")?.join(name);
                Self {
                    config: roaming.clone(),
                    data: roaming,
                    cache: local.join("cache"),
                    state: local,
                }
            }
        })
    }
}

#[derive(Clone, Copy)]
#[allow(dead_code)] // each platform makes one of them; the tests make all
enum Platform {
    Xdg,
    Mac,
    Windows,
}

impl Platform {
    const CURRENT: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Mac
    } else {
        Self::Xdg
    };
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::path::Path;

    fn env(pairs: &'static [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        |key| {
            let pair = pairs.iter().find(|(k, _)| *k == key);
            pair.map(|(_, value)| (*value).into())
        }
    }

    #[test]
    fn linux_uses_the_standard_folders_and_moved_ones() {
        let paths = ProgramPaths::resolve("slate", Platform::Xdg, env(&[("HOME", "/home/a")]));
        let paths = paths.unwrap();
        assert_eq!(paths.config, Path::new("/home/a/.config/slate"));
        assert_eq!(paths.data, Path::new("/home/a/.local/share/slate"));
        assert_eq!(paths.state, Path::new("/home/a/.local/state/slate"));
        assert_eq!(paths.cache, Path::new("/home/a/.cache/slate"));
        let moved = env(&[
            ("HOME", "/home/a"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_CACHE_HOME", "relative/ignored"),
        ]);
        let paths = ProgramPaths::resolve("slate", Platform::Xdg, moved).unwrap();
        assert_eq!(paths.config, Path::new("/cfg/slate"));
        assert_eq!(paths.cache, Path::new("/home/a/.cache/slate"));
    }

    #[test]
    #[cfg(unix)]
    fn the_running_program_names_its_folders() {
        // Cargo calls this program quasar_storage-<hash>.
        let paths = ProgramPaths::of_this_program().unwrap();
        let name = paths.cache.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("quasar_storage-"), "{name}");
    }

    #[test]
    fn other_platforms_and_errors() {
        let mac = ProgramPaths::resolve("slate", Platform::Mac, env(&[("HOME", "/Users/a")]));
        assert_eq!(
            mac.unwrap().cache,
            Path::new("/Users/a/Library/Caches/slate")
        );
        let windows = env(&[("APPDATA", "/roaming"), ("LOCALAPPDATA", "/local")]);
        let windows = ProgramPaths::resolve("slate", Platform::Windows, windows).unwrap();
        assert_eq!(windows.config, Path::new("/roaming/slate"));
        assert_eq!(windows.cache, Path::new("/local/slate/cache"));
        let missing = ProgramPaths::resolve("slate", Platform::Xdg, env(&[])).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        for name in ["", "..", "a/b", ".hidden", "c:x"] {
            assert!(ProgramPaths::discover(name).is_err(), "{name:?}");
        }
    }
}
