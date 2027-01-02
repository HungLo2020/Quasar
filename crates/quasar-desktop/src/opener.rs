//! Opens files, folders and links in the person's own programs.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

/// Why nothing was opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// There is no such file or folder, or it can't be reached.
    NoFile(PathBuf, String),
    /// It is not a link that other programs open: `https://example.org` and
    /// `mailto:someone@example.org` are.
    NoLink(String),
    /// The system has no program for it, or could not start one.
    Failed(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoFile(path, why) => write!(f, "{}: {why}", path.display()),
            Self::NoLink(link) => write!(f, "\"{link}\" is not a link"),
            Self::Failed(why) => write!(f, "no program could open it: {why}"),
        }
    }
}
impl std::error::Error for OpenError {}

/// Opens things in the program the person uses for them: a folder in the file
/// manager, a picture in the viewer, a link in the browser.
///
/// `Ok` means that the system took it. Whether a window then appears, nobody
/// says. It waits at most a quarter of a second to hear of a failure.
///
/// It opens whatever it is given. Opening a program runs it, and some schemes
/// do more than show a page, so decide first what to open: for links that come
/// from other people, usually only `https`, and only after asking.
#[derive(Clone, Debug)]
pub struct Opener {
    /// What was asked for, in a test.
    recorded: Option<Arc<Mutex<Vec<String>>>>,
}

impl Opener {
    /// The system's own way.
    pub fn system() -> Self {
        Self { recorded: None }
    }

    /// Opens nothing, and remembers what it was asked for: for tests and for
    /// agents. Errors are the same as with [`Opener::system`], except that
    /// there is always a program.
    pub fn recorded() -> Self {
        Self {
            recorded: Some(Arc::default()),
        }
    }

    /// What a [`recorded`](Self::recorded) opener was asked for, in order.
    /// Clones share it.
    pub fn opened(&self) -> Vec<String> {
        let all = self.recorded.as_ref();
        all.map(|all| all.lock().unwrap_or_else(PoisonError::into_inner).clone())
            .unwrap_or_default()
    }

    /// Opens a file or folder that exists. A path is always a path here, also
    /// one that looks like a link or an option.
    pub fn open_path(&self, path: &Path) -> Result<(), OpenError> {
        let no_file = |e: std::io::Error| OpenError::NoFile(path.to_owned(), e.to_string());
        let full = std::path::absolute(path).map_err(no_file)?;
        full.metadata().map_err(no_file)?;
        match &self.recorded {
            Some(all) => record(all, full.display().to_string()),
            None => open::that_detached(full).map_err(failed)?,
        }
        Ok(())
    }

    /// Opens a link, which starts with a scheme such as `https:`. Files are
    /// for [`open_path`](Self::open_path), so `file:` is refused.
    pub fn open_link(&self, link: &str) -> Result<(), OpenError> {
        if !is_link(link) {
            return Err(OpenError::NoLink(link.to_owned()));
        }
        match &self.recorded {
            Some(all) => record(all, link.to_owned()),
            None => open::that_detached(link).map_err(failed)?,
        }
        Ok(())
    }
}

fn record(all: &Mutex<Vec<String>>, what: String) {
    all.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(what);
}

fn failed(e: std::io::Error) -> OpenError {
    OpenError::Failed(e.to_string())
}

/// Whether `link` is a scheme, a colon and something after it. One letter is
/// a drive on Windows.
fn is_link(link: &str) -> bool {
    let Some((scheme, rest)) = link.split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && (scheme.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        && !scheme.eq_ignore_ascii_case("file")
        && !rest.is_empty()
        && !link.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_links_are_links() {
        let opener = Opener::recorded();
        for link in [
            "https://example.org/a?b=c&d=%20#e",
            "mailto:someone@example.org",
            "steam://run/480",
        ] {
            opener.open_link(link).unwrap();
        }
        assert_eq!(opener.opened().len(), 3);
        for text in [
            "",
            "example.org",
            "https:",
            ":a",
            "C:\\Windows",
            "-h",
            "/etc/passwd",
            "file:///etc/passwd",
            "FILE:a",
            "https://example.org/a b",
            "https://example.org\n",
            "1a:b",
        ] {
            let error = opener.open_link(text).unwrap_err();
            assert_eq!(error, OpenError::NoLink(text.into()));
        }
        assert_eq!(opener.clone().opened().len(), 3);
    }

    #[test]
    fn a_path_is_a_path_whatever_it_looks_like() {
        let folder = std::env::temp_dir().join(format!("quasar-opener-{}", std::process::id()));
        // Windows allows no colon.
        let name = if cfg!(windows) {
            "ä b %20"
        } else {
            "ä b:%20"
        };
        let file = folder.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&file, "").unwrap();
        let opener = Opener::recorded();
        opener.open_path(&folder).unwrap();
        opener.open_path(&file).unwrap();
        let gone = opener.open_path(&folder.join("gone"));
        assert!(matches!(gone, Err(OpenError::NoFile(path, _)) if path.ends_with("gone")));
        assert!(opener.open_path(Path::new("")).is_err());
        let opened = [&folder, &file].map(|path| path.display().to_string());
        assert_eq!(opener.opened(), opened);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
