//! The asset browser: files under an asset root, as the paths scenes use.
use std::path::{Path, PathBuf};

/// One asset file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetEntry {
    /// Relative path with `/` separators (how scenes reference it).
    pub path: String,
    pub bytes: u64,
    /// Whether it is a scene document (`.scene.json`), usable as a prefab.
    pub scene: bool,
}

/// What an asset becomes when it is added to a scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placeable {
    /// A scene (`.scene.json`): a prefab instance.
    Scene,
    /// A model (`.glb`, `.gltf`): a node with a `Mesh`.
    Model,
    /// A picture (`.png`): a node with a `Sprite`.
    Picture,
}

impl Placeable {
    /// What the file at `path` can become, going by its extension.
    pub fn of(path: &str) -> Option<Self> {
        let path = path.to_ascii_lowercase();
        if path.ends_with(".scene.json") {
            Some(Self::Scene)
        } else if path.ends_with(".glb") || path.ends_with(".gltf") {
            Some(Self::Model)
        } else if path.ends_with(".png") {
            Some(Self::Picture)
        } else {
            None
        }
    }
}

/// A PNG file's width and height, from its header.
pub fn png_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut head = [0; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    let number = |i: usize| Some(u32::from_be_bytes(head[i..i + 4].try_into().ok()?));
    let size = (number(16)?, number(20)?);
    (head.starts_with(b"\x89PNG\r\n\x1a\n") && size.0 > 0 && size.1 > 0).then_some(size)
}

/// Lists the files under an asset root (hidden files and folders skipped),
/// sorted by path, optionally filtered by a substring.
#[derive(Clone, Debug)]
pub struct AssetBrowser {
    root: PathBuf,
    entries: Vec<AssetEntry>,
}

impl AssetBrowser {
    /// Scans `root` (a missing root lists nothing).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let mut browser = Self {
            root: root.into(),
            entries: Vec::new(),
        };
        browser.refresh();
        browser
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Scans the root again.
    pub fn refresh(&mut self) {
        fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<AssetEntry>) {
            let Ok(read) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    if depth < 16 {
                        walk(root, &path, depth + 1, out);
                    }
                } else if let Ok(rel) = path.strip_prefix(root) {
                    let rel = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    out.push(AssetEntry {
                        scene: rel.ends_with(".scene.json"),
                        path: rel,
                        bytes: meta.len(),
                    });
                }
            }
        }
        self.entries.clear();
        let root = self.root.clone();
        walk(&root, &root, 0, &mut self.entries);
        self.entries.sort_by(|a, b| a.path.cmp(&b.path));
    }

    /// Every asset, sorted by path.
    pub fn entries(&self) -> &[AssetEntry] {
        &self.entries
    }

    /// Assets whose path contains `filter` (case-insensitive).
    pub fn filtered(&self, filter: &str) -> Vec<&AssetEntry> {
        let filter = filter.to_lowercase();
        self.entries
            .iter()
            .filter(|e| e.path.to_lowercase().contains(&filter))
            .collect()
    }
}
