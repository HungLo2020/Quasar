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
    /// A tile map (`.tmj`, `.tilemap.json`): a node with a `TileMap`.
    TileMap,
    /// Particle effects (`.particles.json`): a node with `Particles`.
    Particles,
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
        } else if path.ends_with(".tmj") || path.ends_with(".tilemap.json") {
            Some(Self::TileMap)
        } else if path.ends_with(".particles.json") {
            Some(Self::Particles)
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

/// An animation clip in a model file.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Clip {
    /// What `Animation.clip` calls it; empty for one without a name.
    pub name: String,
    pub seconds: f64,
}

/// The JSON of a glTF model: all of a `.gltf`, the first part of a `.glb`.
fn gltf_json(path: &Path) -> Result<serde_json::Value, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut head = [0; 20];
    let binary = file.read_exact(&mut head).is_ok() && head.starts_with(b"glTF");
    let json = if binary {
        let length = u32::from_le_bytes([head[12], head[13], head[14], head[15]]);
        if &head[16..] != b"JSON" {
            return Err("not a glTF 2.0 file".into());
        }
        let mut json = Vec::new();
        (file.take(length.into()).read_to_end(&mut json)).map_err(|e| e.to_string())?;
        json
    } else {
        std::fs::read(path).map_err(|e| e.to_string())?
    };
    serde_json::from_slice(&json).map_err(|e| format!("not a glTF model: {e}"))
}

/// The animation clips in the model (`.glb`, `.gltf`) at `path`, in the
/// file's order.
pub fn clips(path: &Path) -> Result<Vec<Clip>, String> {
    let model = gltf_json(path)?;
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    let clip = |clip: &serde_json::Value| {
        let end = |sampler: &serde_json::Value| {
            let times = usize::try_from(sampler["input"].as_u64()?).ok()?;
            model["accessors"][times]["max"][0].as_f64()
        };
        Clip {
            name: clip["name"].as_str().unwrap_or_default().to_owned(),
            seconds: (list(&clip["samplers"]).iter())
                .filter_map(end)
                .fold(0.0, f64::max),
        }
    };
    Ok(list(&model["animations"]).iter().map(clip).collect())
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
