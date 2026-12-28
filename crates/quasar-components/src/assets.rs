//! Where a game's asset files are.
use quasar_assets::AssetFiles;
use quasar_ecs::prelude::*;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;

/// Where images, models, sounds, scenes' prefabs and all other assets are read
/// from (a resource; the folder `assets` in the working directory when
/// missing). It is a folder, a packed file, or a stack with packs and mods on
/// top: see [`AssetFiles`]. [`AssetFiles::set`] changes it while the game runs.
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct AssetRoot(pub AssetFiles);

impl AssetRoot {
    /// The files in a folder.
    pub fn folder(path: impl Into<PathBuf>) -> Self {
        Self(AssetFiles::folder(path))
    }
}

impl Default for AssetRoot {
    fn default() -> Self {
        Self::folder("assets")
    }
}

impl Deref for AssetRoot {
    type Target = AssetFiles;
    fn deref(&self) -> &AssetFiles {
        &self.0
    }
}

type Read = Arc<dyn Fn(&AssetFiles, &str) + Send + Sync>;

/// What can read asset files before they are needed, on another thread, so
/// that a scene doesn't stop the game when it appears (a resource). The
/// plugins for drawing and sound add theirs; a game adds its own for files
/// that take long.
#[derive(Resource, Clone, Default)]
pub struct Preloads(Vec<(Vec<String>, Read)>);

impl Preloads {
    /// Adds `read` for files with one of the endings (`"png"`, or
    /// `"model.json"`). It keeps
    /// what it made of a file where the game will look for it, in a
    /// [`ReadAhead`](quasar_assets::ReadAhead) for one.
    pub fn add(
        &mut self,
        endings: &[&str],
        read: impl Fn(&AssetFiles, &str) + Send + Sync + 'static,
    ) {
        let endings = endings.iter().map(|e| e.to_ascii_lowercase()).collect();
        self.0.push((endings, Arc::new(read)));
    }

    fn of(&self, path: &str) -> impl Iterator<Item = &Read> {
        let path = path.to_ascii_lowercase();
        let has = move |ending: &String| {
            let name = path.strip_suffix(ending.as_str());
            name.is_some_and(|name| name.ends_with('.'))
        };
        let all = self.0.iter();
        all.filter(move |(endings, _)| endings.iter().any(&has))
            .map(|(_, read)| read)
    }

    /// Whether anything reads files like `path`.
    pub fn knows(&self, path: &str) -> bool {
        self.of(path).next().is_some()
    }

    /// Reads the file at `path`.
    pub fn read(&self, files: &AssetFiles, path: &str) {
        self.of(path).for_each(|read| read(files, path));
    }
}
