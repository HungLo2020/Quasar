//! Documents besides the scene: tile maps, voxel structures, brush maps,
//! animation clips and anything else an [`crate::EditorPlugin`] edits.
//!
//! A plugin registers a [`DocumentKind`] (a file suffix and a loader). The
//! editor opens files of that kind on demand and changes them only through
//! [`Document::apply`], one JSON operation at a time. Every operation
//! returns the operation that undoes it, so plugin edits share the scene's
//! undo history: `undo` and `redo` step through scene edits and document
//! edits in the order they happened. `doc.save` writes changed documents.
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A document a plugin edits (see the module docs).
pub trait Document: Any + Send {
    /// Applies one operation and returns the operation that undoes it.
    /// A refused operation must leave the document unchanged.
    fn apply(&mut self, op: &Value) -> Result<Value, String>;
    /// The file's bytes.
    fn save(&self) -> Result<Vec<u8>, String>;
    /// A short JSON description for `doc.list`, panels and agents.
    fn summary(&self) -> Value {
        Value::Null
    }
    fn as_any(&self) -> &dyn Any;
}

/// Reads a document from its file (its path and bytes).
pub type DocumentLoader =
    Arc<dyn Fn(&Path, &[u8]) -> Result<Box<dyn Document>, String> + Send + Sync>;

/// A kind of document: files whose names end with `suffix`.
#[derive(Clone)]
pub struct DocumentKind {
    pub name: String,
    /// File name suffix, such as `.brushmap.json` or `.tmj`.
    pub suffix: String,
    pub load: DocumentLoader,
}

impl DocumentKind {
    pub fn new(
        name: impl Into<String>,
        suffix: impl Into<String>,
        load: impl Fn(&Path, &[u8]) -> Result<Box<dyn Document>, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            suffix: suffix.into(),
            load: Arc::new(load),
        }
    }
}

impl std::fmt::Debug for DocumentKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentKind")
            .field("name", &self.name)
            .field("suffix", &self.suffix)
            .finish_non_exhaustive()
    }
}

struct Open {
    kind: String,
    file: PathBuf,
    doc: Box<dyn Document>,
    /// Operations applied since opening, minus those undone.
    depth: i64,
    saved: i64,
}

/// One step of the shared history.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Step {
    Scene,
    Doc {
        path: String,
        op: Value,
        undo: Value,
    },
}

/// Open documents and the order of scene and document edits.
#[derive(Default)]
pub struct Documents {
    kinds: Vec<DocumentKind>,
    open: BTreeMap<String, Open>,
    pub(crate) undo: Vec<Step>,
    pub(crate) redo: Vec<Step>,
}

impl std::fmt::Debug for Documents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Documents")
            .field("kinds", &self.kinds)
            .field("open", &self.open.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// `path` with `/` separators, no `.` parts and nothing that leaves the
/// asset root.
pub fn clean_path(path: &str) -> Result<String, String> {
    let mut parts = Vec::new();
    let path = path.replace('\\', "/");
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => return Err(format!("'{path}' leaves the asset folder")),
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        return Err("empty document path".into());
    }
    Ok(parts.join("/"))
}

impl Documents {
    pub fn register(&mut self, kind: DocumentKind) -> Result<(), String> {
        if self.kinds.iter().any(|k| k.name == kind.name) {
            return Err(format!("document kind '{}' exists", kind.name));
        }
        self.kinds.push(kind);
        Ok(())
    }

    pub fn kinds(&self) -> &[DocumentKind] {
        &self.kinds
    }

    /// The kind for a file name (the longest matching suffix).
    pub fn kind_of(&self, path: &str) -> Option<&DocumentKind> {
        self.kinds
            .iter()
            .filter(|k| path.ends_with(&k.suffix))
            .max_by_key(|k| k.suffix.len())
    }

    pub fn is_open(&self, path: &str) -> bool {
        self.open.contains_key(path)
    }

    /// Open documents' paths.
    pub fn paths(&self) -> Vec<String> {
        self.open.keys().cloned().collect()
    }

    pub fn get(&self, path: &str) -> Option<&dyn Document> {
        self.open.get(path).map(|o| o.doc.as_ref())
    }

    /// The open document at `path` as its concrete type.
    pub fn get_as<T: Document>(&self, path: &str) -> Option<&T> {
        self.get(path)?.as_any().downcast_ref()
    }

    pub fn is_dirty(&self, path: &str) -> bool {
        self.open.get(path).is_some_and(|o| o.depth != o.saved)
    }

    pub fn any_dirty(&self) -> bool {
        self.open.values().any(|o| o.depth != o.saved)
    }

    /// Opens `path` (relative to `root`) if it is not open yet, as `kind`
    /// or the kind its name's suffix says.
    pub fn open(&mut self, root: &Path, path: &str, kind: Option<&str>) -> Result<String, String> {
        let path = clean_path(path)?;
        if let Some(open) = self.open.get(&path) {
            if let Some(k) = kind
                && open.kind != k
            {
                return Err(format!("'{path}' is open as a {}", open.kind));
            }
            return Ok(path);
        }
        let kind = match kind {
            Some(k) => self.kinds.iter().find(|x| x.name == k),
            None => self.kind_of(&path),
        }
        .ok_or_else(|| match kind {
            Some(k) => format!("no document kind '{k}'"),
            None => format!("no plugin edits '{path}' (give a kind)"),
        })?
        .clone();
        let file = root.join(&path);
        let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let doc = (kind.load)(&file, &bytes).map_err(|e| format!("{path}: {e}"))?;
        self.open.insert(
            path.clone(),
            Open {
                kind: kind.name,
                file,
                doc,
                depth: 0,
                saved: 0,
            },
        );
        Ok(path)
    }

    /// Applies `op` to an open document; returns its undo operation.
    pub(crate) fn apply(&mut self, path: &str, op: &Value, forward: bool) -> Result<Value, String> {
        let open = self
            .open
            .get_mut(path)
            .ok_or_else(|| format!("'{path}' is not open"))?;
        let undo = open.doc.apply(op)?;
        open.depth += if forward { 1 } else { -1 };
        Ok(undo)
    }

    /// Writes `path` (or every changed document); returns the paths written.
    pub fn save(&mut self, path: Option<&str>) -> Result<Vec<String>, String> {
        let paths: Vec<String> = match path {
            Some(p) => {
                let p = clean_path(p)?;
                if !self.open.contains_key(&p) {
                    return Err(format!("'{p}' is not open"));
                }
                vec![p]
            }
            None => self
                .open
                .iter()
                .filter(|(_, o)| o.depth != o.saved)
                .map(|(p, _)| p.clone())
                .collect(),
        };
        for p in &paths {
            let open = self.open.get_mut(p).expect("listed above");
            let bytes = open.doc.save()?;
            if let Some(dir) = open.file.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            std::fs::write(&open.file, bytes)
                .map_err(|e| format!("{}: {e}", open.file.display()))?;
            open.saved = open.depth;
        }
        Ok(paths)
    }

    /// Forgets `path`; refuses unsaved changes unless `discard`.
    pub fn close(&mut self, path: &str, discard: bool) -> Result<(), String> {
        let path = clean_path(path)?;
        if self.is_dirty(&path) && !discard {
            return Err(format!("'{path}' has unsaved changes"));
        }
        self.open
            .remove(&path)
            .ok_or_else(|| format!("'{path}' is not open"))?;
        self.undo
            .retain(|s| !matches!(s, Step::Doc { path: p, .. } if *p == path));
        self.redo
            .retain(|s| !matches!(s, Step::Doc { path: p, .. } if *p == path));
        Ok(())
    }

    /// `doc.list`'s result.
    pub fn list(&self) -> Value {
        Value::Array(
            self.open
                .iter()
                .map(|(p, o)| {
                    json!({"path": p, "kind": o.kind, "dirty": o.depth != o.saved,
                           "summary": o.doc.summary()})
                })
                .collect(),
        )
    }

    /// Makes the step list agree with the scene's own undo depth: scene
    /// edits made since the last call are appended (and clear the redo
    /// list), steps for scene edits that no longer exist are dropped.
    pub(crate) fn reconcile(&mut self, scene_undo: usize) {
        let mut scene = self.undo.iter().filter(|s| **s == Step::Scene).count();
        if scene_undo > scene {
            for _ in scene..scene_undo {
                self.undo.push(Step::Scene);
            }
            self.redo.clear();
        }
        while scene > scene_undo {
            if let Some(i) = self.undo.iter().rposition(|s| *s == Step::Scene) {
                self.undo.remove(i);
            }
            scene -= 1;
        }
    }
}
