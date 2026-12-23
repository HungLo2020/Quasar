//! The list of projects that the launcher shows.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The person's own configuration folder for Quasar's tools
/// (`$XDG_CONFIG_HOME/quasar`, `~/.config/quasar` or `%APPDATA%\quasar`;
/// `QUASAR_CONFIG_DIR` is one to use instead).
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("QUASAR_CONFIG_DIR") {
        return Some(dir.into());
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("quasar"))
}

/// The project list the launcher shows, kept in the user's config folder
/// (`projects.json` in [`config_dir`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentProjects {
    /// Most recently opened first.
    pub projects: Vec<PathBuf>,
}

impl RecentProjects {
    /// The default file.
    pub fn default_path() -> Option<PathBuf> {
        Some(config_dir()?.join("projects.json"))
    }

    /// Reads the list; a missing or unreadable file is an empty list.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        crate::docs::save(path, (text + "\n").as_bytes())
    }

    /// Puts `root` first (once).
    pub fn touch(&mut self, root: &Path) {
        self.projects.retain(|p| p != root);
        self.projects.insert(0, root.to_path_buf());
        self.projects.truncate(32);
    }

    pub fn remove(&mut self, root: &Path) -> bool {
        let before = self.projects.len();
        self.projects.retain(|p| p != root);
        before != self.projects.len()
    }
}

/// Records `root` in the launcher's project list.
pub fn remember(root: &Path) {
    if let Some(path) = RecentProjects::default_path() {
        let mut list = RecentProjects::load(&path);
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        list.touch(&root);
        let _ = list.save(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_projects() {
        let mut r = RecentProjects::default();
        r.touch(Path::new("/a"));
        r.touch(Path::new("/b"));
        r.touch(Path::new("/a"));
        assert_eq!(r.projects, vec![PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(r.remove(Path::new("/b")));
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("p.json");
        r.save(&f).unwrap();
        assert_eq!(RecentProjects::load(&f), r);
    }
}
