//! Several sources stacked over the same paths: a base game with packs and
//! mods on top.
use crate::{AssetError, AssetErrorKind, AssetPath, AssetSource, SharedSource};
use std::{
    collections::BTreeSet,
    fmt,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
    sync::Arc,
};

type HideRule = Arc<dyn Fn(&AssetPath) -> bool + Send + Sync>;

/// One source in a [`LayeredSource`], with its name and the paths it hides.
/// Cloning shares the source.
#[derive(Clone)]
pub struct Layer {
    name: String,
    source: SharedSource,
    hides: Vec<HideRule>,
}

impl Layer {
    /// A layer that hides nothing.
    pub fn new(name: impl Into<String>, source: Arc<dyn AssetSource>) -> Self {
        Self {
            name: name.into(),
            source,
            hides: Vec::new(),
        }
    }

    /// Hides matching paths of the layers below, as if they were not there.
    /// This layer's own files stay. In `pattern`, `*` stands for any part of
    /// a name, `?` for one character and `**` for any number of folders:
    /// `textures/old_*`, `music/**`, `**/*.ogg`.
    pub fn hide(self, pattern: impl AsRef<str>) -> Result<Self, AssetError> {
        // Something that is no path could never match.
        let pattern = AssetPath::parse(pattern)?;
        Ok(self.hide_if(move |path| matches(pattern.as_str(), path.as_str())))
    }

    /// Hides the paths of the layers below for which `rule` is true.
    pub fn hide_if(mut self, rule: impl Fn(&AssetPath) -> bool + Send + Sync + 'static) -> Self {
        self.hides.push(Arc::new(rule));
        self
    }

    /// The layer's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Where its files come from.
    pub fn source(&self) -> &Arc<dyn AssetSource> {
        &self.source
    }

    /// Whether it hides `path` of the layers below.
    pub fn hides(&self, path: &AssetPath) -> bool {
        self.hides.iter().any(|rule| rule(path))
    }
}

impl fmt::Debug for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Layer")
            .field("name", &self.name)
            .field("source", &self.source.name())
            .field("hides", &self.hides.len())
            .finish()
    }
}

/// Whether `path` matches `pattern`, folder by folder.
pub(crate) fn matches(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    wildcard(
        &pattern,
        &path,
        |part| *part == "**",
        |part, name| {
            let part: Vec<char> = part.chars().collect();
            let name: Vec<char> = name.chars().collect();
            wildcard(&part, &name, |c| *c == '*', |a, b| *a == '?' || a == b)
        },
    )
}

/// Matches with one kind of "any number of these". Only the last one met is
/// ever retried, so the time is bounded by the product of the lengths.
fn wildcard<A, B>(
    pattern: &[A],
    input: &[B],
    any: impl Fn(&A) -> bool,
    one: impl Fn(&A, &B) -> bool,
) -> bool {
    let (mut p, mut i) = (0, 0);
    let mut retry = None;
    while i < input.len() {
        if pattern.get(p).is_some_and(&any) {
            p += 1;
            retry = Some((p, i));
        } else if pattern.get(p).is_some_and(|part| one(part, &input[i])) {
            p += 1;
            i += 1;
        } else if let Some((after, from)) = retry {
            p = after;
            i = from + 1;
            retry = Some((after, i));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(any)
}

/// One layer's bytes for a path that several may have.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetCopy {
    /// The layer's name (the source's, outside a stack).
    pub layer: String,
    /// The file.
    pub bytes: Vec<u8>,
}

/// What came of reading one layer's file, for a merge that goes on without
/// the copies that can't be read.
#[derive(Debug)]
pub struct CopyResult {
    /// The layer's name (the source's, outside a stack).
    pub layer: String,
    /// The name of the source in the layer, such as its folder.
    pub source: String,
    /// The file, or why it can't be read.
    pub bytes: Result<Vec<u8>, AssetError>,
}

/// Resource packs: several sources stacked under one mount. Reads come from
/// the highest layer that has the file, so a pack overrides individual
/// files of the layers below it. A layer can also [hide](Layer::hide) files
/// below it.
///
/// Cloning is cheap and shares the sources. To change the stack of a running
/// game, change a clone and hand it to
/// [`AssetServer::remount`](crate::AssetServer::remount), which reloads only
/// what differs:
///
/// ```
/// use quasar_assets::{AssetServer, BytesLoader, Layer, LayeredSource, MemorySource};
/// use std::sync::Arc;
///
/// let mut base = MemorySource::new("base");
/// base.insert("textures/stone.png", "plain")?;
/// base.insert("textures/old_brick.png", "plain")?;
/// let mut pack = MemorySource::new("pack");
/// pack.insert("textures/stone.png", "mossy")?;
///
/// let mut stack = LayeredSource::new("game");
/// stack.push("base", Arc::new(base));
/// stack.push_layer(Layer::new("pack", Arc::new(pack)).hide("textures/old_*")?);
///
/// let mut server = AssetServer::new();
/// server.register(BytesLoader);
/// server.mount("", Arc::new(stack.clone()))?;
/// assert_eq!(server.load::<BytesLoader>("textures/stone.png")?.as_slice(), b"mossy");
/// assert_eq!(server.list("textures", false)?.len(), 1);
///
/// // The player turns the pack off.
/// stack.remove("pack");
/// let changed = server.remount("", Arc::new(stack))?;
/// assert_eq!(changed.paths[0].as_str(), "textures/stone.png");
/// assert_eq!(server.list("textures", false)?.len(), 2);
/// # Ok::<(), quasar_assets::AssetError>(())
/// ```
#[derive(Clone, Debug)]
pub struct LayeredSource {
    name: String,
    layers: Vec<Layer>,
}

impl LayeredSource {
    /// An empty stack.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            layers: Vec::new(),
        }
    }

    /// A stack of `layers`, lowest first.
    pub fn from_layers(name: impl Into<String>, layers: impl IntoIterator<Item = Layer>) -> Self {
        Self {
            name: name.into(),
            layers: layers.into_iter().collect(),
        }
    }

    /// Adds a layer above the others.
    pub fn push(&mut self, name: impl Into<String>, source: Arc<dyn AssetSource>) -> &mut Self {
        self.push_layer(Layer::new(name, source))
    }

    /// Adds a layer above the others, with its hide rules.
    pub fn push_layer(&mut self, layer: Layer) -> &mut Self {
        self.layers.push(layer);
        self
    }

    /// Removes a layer by name. Returns whether it was there.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.layers.len();
        self.layers.retain(|layer| layer.name != name);
        before != self.layers.len()
    }

    /// Layer names, lowest first.
    pub fn layers(&self) -> impl Iterator<Item = &str> {
        self.layers.iter().map(|layer| layer.name.as_str())
    }

    /// The layers, lowest first, to look at or put in another order.
    pub fn layers_mut(&mut self) -> &mut Vec<Layer> {
        &mut self.layers
    }

    /// The layer a path is read from.
    pub fn provider(&self, path: &AssetPath) -> Option<&str> {
        self.find(path).map(|layer| layer.name.as_str())
    }

    fn find(&self, path: &AssetPath) -> Option<&Layer> {
        for layer in self.layers.iter().rev() {
            if layer.source.exists(path) {
                return Some(layer);
            }
            if layer.hides(path) {
                break;
            }
        }
        None
    }

    /// What `read` gets from the highest layer that has the file. Reading is
    /// also how to find out whether a layer has it, so that it is looked up once.
    fn read_with(
        &self,
        path: &AssetPath,
        read: impl Fn(&dyn AssetSource) -> Result<Vec<u8>, AssetError>,
    ) -> Result<Vec<u8>, AssetError> {
        for layer in self.layers.iter().rev() {
            match read(&*layer.source) {
                Ok(bytes) => return Ok(bytes),
                Err(e) if e.kind() == AssetErrorKind::NotFound => {}
                // It has the file, but it can't be read.
                Err(e) if layer.source.exists(path) => return Err(e),
                Err(_) => {}
            }
            if layer.hides(path) {
                break;
            }
        }
        Err(AssetError::at(
            AssetErrorKind::NotFound,
            path,
            "in no layer",
        ))
    }
}

impl AssetSource for LayeredSource {
    fn name(&self) -> &str {
        &self.name
    }
    fn read(&self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        self.read_with(path, |source| source.read(path))
    }
    fn read_limited(&self, path: &AssetPath, max_bytes: usize) -> Result<Vec<u8>, AssetError> {
        self.read_with(path, |source| source.read_limited(path, max_bytes))
    }
    fn exists(&self, path: &AssetPath) -> bool {
        self.find(path).is_some()
    }
    fn list(
        &self,
        folder: Option<&AssetPath>,
        recursive: bool,
    ) -> Result<Vec<AssetPath>, AssetError> {
        let mut visible = BTreeSet::new();
        for layer in &self.layers {
            if !layer.hides.is_empty() {
                visible.retain(|path| !layer.hides(path));
            }
            visible.extend(layer.source.list(folder, recursive)?);
        }
        Ok(visible.into_iter().collect())
    }
    fn folders(&self, folder: Option<&AssetPath>) -> Result<Vec<AssetPath>, AssetError> {
        let mut all = BTreeSet::new();
        for layer in &self.layers {
            all.extend(layer.source.folders(folder)?);
        }
        if self.layers.iter().any(|layer| !layer.hides.is_empty()) {
            // Not those of which nothing is left.
            let mut left = Vec::new();
            for folder in all {
                if !self.list(Some(&folder), true)?.is_empty() {
                    left.push(folder);
                }
            }
            return Ok(left);
        }
        Ok(all.into_iter().collect())
    }
    fn stamp(&self, path: &AssetPath) -> Option<u64> {
        // A layer above that gets the file is a change too.
        for layer in self.layers.iter().rev() {
            if let Some(stamp) = layer.source.stamp(path) {
                let mut hasher = DefaultHasher::new();
                (&layer.name, stamp).hash(&mut hasher);
                return Some(hasher.finish());
            }
            if layer.hides(path) {
                break;
            }
        }
        None
    }
    /// Where it is read from, or the lowest layer that is a folder.
    fn disk_path(&self, path: &AssetPath) -> Option<PathBuf> {
        match self.find(path) {
            Some(layer) => layer.source.disk_path(path),
            None => self.layers.iter().find_map(|l| l.source.disk_path(path)),
        }
    }
    fn as_layers(&self) -> Option<&LayeredSource> {
        Some(self)
    }
}

/// A file of one layer.
pub(crate) struct Found<'a> {
    pub layer: &'a str,
    pub source: &'a SharedSource,
}

/// The sources that have `path`, highest first, also through stacks in
/// stacks. With `first_only`, just the one it is read from.
pub(crate) fn copies<'a>(
    source: &'a SharedSource,
    name: Option<&'a str>,
    path: &AssetPath,
    first_only: bool,
    out: &mut Vec<Found<'a>>,
) {
    let Some(stack) = source.as_layers() else {
        if source.exists(path) {
            let layer = name.unwrap_or_else(|| source.name());
            out.push(Found { layer, source });
        }
        return;
    };
    for layer in stack.layers.iter().rev() {
        let before = out.len();
        copies(&layer.source, Some(&layer.name), path, first_only, out);
        if (first_only && out.len() > before) || layer.hides(path) {
            return;
        }
    }
}

/// Every filesystem root of a source, also inside stacks.
#[cfg(feature = "hot-reload")]
pub(crate) fn watch_roots(source: &dyn AssetSource, out: &mut Vec<std::path::PathBuf>) {
    match source.as_layers() {
        Some(stack) => {
            for layer in &stack.layers {
                watch_roots(&*layer.source, out);
            }
        }
        None => out.extend(source.watch_root().map(ToOwned::to_owned)),
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn patterns() {
        for (pattern, path, expected) in [
            ("a/b.png", "a/b.png", true),
            ("a/b.png", "a/b.pngx", false),
            ("a/b.png", "x/a/b.png", false),
            ("a", "a/b", false),
            ("a/*", "a/b", true),
            ("a/*", "a/b/c", false),
            ("a/old_*", "a/old_", true),
            ("a/old_*", "a/old_x.png", true),
            ("a/old_*", "a/new_old_x.png", false),
            ("*_n.png", "stone_n.png", true),
            ("*a*b*", "xxabab", true),
            ("*a*b*", "xxbbaa", false),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("é?", "éß", true),
            ("a/**", "a/b", true),
            ("a/**", "a/b/c/d", true),
            ("a/**", "ab/c", false),
            ("**", "a/b/c", true),
            ("**/*.ogg", "x.ogg", true),
            ("**/*.ogg", "a/b/x.ogg", true),
            ("**/*.ogg", "a/b/x.wav", false),
            ("a/**/c", "a/c", true),
            ("a/**/c", "a/x/c/y/c", true),
            ("a/**/c", "a/x/c/y", false),
            ("a**b", "axb", true),
        ] {
            assert_eq!(matches(pattern, path), expected, "{pattern} on {path}");
        }
        // Many stars take no exponential time.
        let stars = "*a".repeat(200);
        assert!(!matches(&stars, &"a".repeat(199)));
    }
}
