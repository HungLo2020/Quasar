//! Documents besides the scene: tile maps, voxel structures, brush maps,
//! animation clips and anything else an [`crate::EditorPlugin`] edits.
//!
//! A plugin registers a [`DocumentKind`] (a file suffix and a loader). The
//! editor opens files of that kind on demand and changes them only through
//! [`Document::apply`], one JSON operation at a time. Every operation
//! returns the operation that undoes it, so plugin edits share the scene's
//! undo history: `undo` and `redo` step through scene edits and document
//! edits in the order they happened. `doc.save` writes changed documents.
//!
//! **Files changed by someone else.** The editor remembers each open
//! file's size, time and content hash. [`Documents::check_disk`] (run by
//! the window about once a second, and by `doc.check`) reloads a document
//! whose file changed when it has no unsaved changes, and otherwise marks
//! it in *conflict*: `doc.save` then refuses to overwrite the other
//! change until `doc.save force=true` (keep mine) or `doc.reload` (take
//! the file's).
//!
//! **Autosave and recovery.** [`Documents::autosave`] (the window runs it
//! every [`AUTOSAVE_SECONDS`] while something is unsaved, and `doc.autosave`
//! runs it now) writes each changed document to a recovery folder, never
//! over the file itself. Saving or closing a document deletes its
//! recovery copy. If the editor stops with unsaved changes, opening the
//! file again reports `recovery` in `doc.list`; `doc.recover` loads the
//! recovered contents as unsaved changes, `doc.recover discard=true`
//! deletes them.
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How often the window writes recovery copies of unsaved documents.
pub const AUTOSAVE_SECONDS: f32 = 20.0;

/// A document a plugin edits (see the module docs).
pub trait Document: Any + Send {
    /// Applies one operation and returns the operation that undoes it.
    /// A refused operation must leave the document unchanged. One that
    /// changes nothing may return null; it then is no undo step.
    fn apply(&mut self, op: &Value) -> Result<Value, String>;
    /// The file's bytes.
    fn save(&self) -> Result<Vec<u8>, String>;
    /// A short JSON description for `doc.list`, panels and agents.
    fn summary(&self) -> Value {
        Value::Null
    }
    fn as_any(&self) -> &dyn Any;
}

/// Reads a document from its file's path and bytes. Use the bytes: they
/// may come from a recovery copy rather than the file.
pub type DocumentLoader =
    Arc<dyn Fn(&Path, &[u8]) -> Result<Box<dyn Document>, String> + Send + Sync>;

/// A kind of document: files whose names end with `suffix`.
#[derive(Clone)]
pub struct DocumentKind {
    pub name: String,
    /// File name suffix, such as `.brushmap.json` or `.tmj`.
    pub suffix: String,
    pub load: DocumentLoader,
    /// The panel to show when one is opened in the window.
    pub panel: Option<String>,
    /// The scene shows unsaved changes, see [`DocumentKind::live`].
    pub live: bool,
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
            panel: None,
            live: false,
        }
    }

    /// For files that `quasar-systems` reads, such as tile maps: the scene
    /// that is being edited, and the game that is played in the editor, show
    /// what is not saved yet.
    #[must_use]
    pub fn live(mut self) -> Self {
        self.live = true;
        self
    }

    /// Names the panel that edits these documents.
    #[must_use]
    pub fn with_panel(mut self, panel: impl Into<String>) -> Self {
        self.panel = Some(panel.into());
        self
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

/// What a file on disk looked like when the editor last read or wrote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiskStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    hash: u64,
}

/// FNV-1a: stable across runs (recovery descriptions store it).
pub(crate) fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn stamp_of(file: &Path, bytes: &[u8]) -> DiskStamp {
    let meta = std::fs::metadata(file).ok();
    DiskStamp {
        len: bytes.len() as u64,
        modified: meta.and_then(|m| m.modified().ok()),
        hash: hash_bytes(bytes),
    }
}

/// What [`Documents::check_disk`] found for one document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiskChange {
    /// The file changed and the document had no unsaved changes: it now
    /// shows the file's new contents (its undo steps are gone).
    Reloaded(String),
    /// The file changed while the document has unsaved changes.
    Conflict(String),
    /// The file was deleted or can no longer be read.
    Missing(String),
}

impl DiskChange {
    pub fn path(&self) -> &str {
        match self {
            Self::Reloaded(p) | Self::Conflict(p) | Self::Missing(p) => p,
        }
    }

    /// A line for the status bar or log.
    pub fn message(&self) -> String {
        match self {
            Self::Reloaded(p) => format!("{p} changed on disk; reloaded"),
            Self::Conflict(p) => format!(
                "{p} changed on disk under your unsaved edits: doc.reload takes the file's version, doc.save force=true keeps yours"
            ),
            Self::Missing(p) => format!("{p} was deleted or moved on disk"),
        }
    }

    pub fn to_json(&self) -> Value {
        let kind = match self {
            Self::Reloaded(_) => "reloaded",
            Self::Conflict(_) => "conflict",
            Self::Missing(_) => "missing",
        };
        json!({"path": self.path(), "change": kind})
    }
}

/// A recovery copy's description, stored next to it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RecoveryInfo {
    /// The document's path under the asset root.
    pub path: String,
    pub kind: String,
    /// The content hash of the file the unsaved changes were made to.
    pub base_hash: u64,
    /// Seconds since the Unix epoch when the copy was written.
    pub written: u64,
}

struct Open {
    kind: String,
    live: bool,
    file: PathBuf,
    doc: Box<dyn Document>,
    /// Operations applied since opening, minus those undone.
    depth: i64,
    saved: i64,
    /// The file as last read or written.
    disk: Option<DiskStamp>,
    /// The file changed (or went) on disk under unsaved changes.
    conflict: bool,
    /// `depth` when this editor last wrote a recovery copy.
    autosaved: Option<i64>,
    /// Takes back an operation that is only being tried.
    trial: Option<Value>,
    /// A recovery copy left by an earlier editor, not yet recovered.
    recovery: Option<RecoveryInfo>,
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
    recovery_dir: Option<PathBuf>,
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

/// The recovery copy and its description for a document path.
fn recovery_files(dir: &Path, path: &str) -> (PathBuf, PathBuf) {
    let name: String = path
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '~'
            }
        })
        .collect();
    let name = format!("{name}.{:016x}", hash_bytes(path.as_bytes()));
    (
        dir.join(format!("{name}.data")),
        dir.join(format!("{name}.json")),
    )
}

fn read_recovery_info(dir: &Path, path: &str) -> Option<RecoveryInfo> {
    let (data, meta) = recovery_files(dir, path);
    let info: RecoveryInfo = serde_json::from_slice(&std::fs::read(meta).ok()?).ok()?;
    (info.path == path && data.is_file()).then_some(info)
}

fn remove_recovery(dir: &Path, path: &str) {
    let (data, meta) = recovery_files(dir, path);
    let _ = std::fs::remove_file(meta);
    let _ = std::fs::remove_file(data);
}

/// Writes one of the editor's own files; a crash leaves the previous copy.
pub(crate) fn write_atomic(file: &Path, bytes: &[u8]) -> Result<(), String> {
    quasar_storage::write_atomic(file, bytes).map_err(|e| format!("{}: {e}", file.display()))
}

/// Saves one of the project's files, making its folder. A failure leaves
/// the old contents.
pub(crate) fn save(file: &Path, bytes: &[u8]) -> Result<(), String> {
    quasar_storage::save_file(file, bytes, &Default::default())
        .map(drop)
        .map_err(|e| e.message)
}

/// Lets the game's systems read `content` in place of `file`.
fn draft(file: &Path, content: Option<Vec<u8>>) {
    #[cfg(any(
        feature = "content",
        feature = "gui",
        feature = "terrain",
        feature = "voxel"
    ))]
    quasar_systems::drafts::set(file, content);
    #[cfg(not(any(
        feature = "content",
        feature = "gui",
        feature = "terrain",
        feature = "voxel"
    )))]
    let _ = (file, content);
}

impl Drop for Documents {
    fn drop(&mut self) {
        for open in self.open.values().filter(|o| o.live) {
            draft(&open.file, None);
        }
    }
}

impl Documents {
    /// Shows the scene the document's unsaved changes, or its file again.
    fn show(&self, path: &str) {
        if let Some(open) = self.open.get(path).filter(|o| o.live) {
            let unsaved = open.depth != open.saved || open.trial.is_some();
            draft(&open.file, unsaved.then(|| open.doc.save().ok()).flatten());
        }
    }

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

    /// Whether `path`'s file changed on disk under unsaved changes.
    pub fn has_conflict(&self, path: &str) -> bool {
        self.open.get(path).is_some_and(|o| o.conflict)
    }

    /// The recovery copy an earlier editor left for `path`, if any.
    pub fn recovery(&self, path: &str) -> Option<&RecoveryInfo> {
        self.open.get(path).and_then(|o| o.recovery.as_ref())
    }

    /// Deletes the recovery copies this editor wrote for changed documents
    /// (not the ones an earlier editor left, which are still offered).
    pub fn drop_copies(&mut self) {
        let Some(dir) = &self.recovery_dir else {
            return;
        };
        for (path, open) in &mut self.open {
            if open.autosaved.take().is_some() && open.recovery.is_none() {
                remove_recovery(dir, path);
            }
        }
    }

    /// Where recovery copies go (`None` turns autosave off).
    pub fn set_recovery_dir(&mut self, dir: Option<PathBuf>) {
        self.recovery_dir = dir;
    }

    pub fn recovery_dir(&self) -> Option<&Path> {
        self.recovery_dir.as_deref()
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
        let recovery = self
            .recovery_dir
            .as_deref()
            .and_then(|dir| read_recovery_info(dir, &path))
            .filter(|r| r.kind == kind.name);
        self.open.insert(
            path.clone(),
            Open {
                kind: kind.name,
                live: kind.live,
                trial: None,
                disk: Some(stamp_of(&file, &bytes)),
                file,
                doc,
                depth: 0,
                saved: 0,
                conflict: false,
                autosaved: None,
                recovery,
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
        if undo.is_null() && forward {
            return Ok(undo);
        }
        open.depth += if forward { 1 } else { -1 };
        self.show(path);
        Ok(undo)
    }

    /// Applies `op` for as long as a field is dragged, in place of the last
    /// one that was tried. It is no change to undo or save.
    pub(crate) fn try_out(&mut self, path: &str, op: &Value) -> Result<(), String> {
        self.end_trial();
        let open = (self.open.get_mut(path)).ok_or_else(|| format!("'{path}' is not open"))?;
        let undo = open.doc.apply(op)?;
        if !undo.is_null() {
            open.trial = Some(undo);
            self.show(path);
        }
        Ok(())
    }

    pub(crate) fn is_trying(&self) -> bool {
        self.open.values().any(|o| o.trial.is_some())
    }

    /// Takes back what was only tried. Returns whether there was something.
    pub(crate) fn end_trial(&mut self) -> bool {
        let tried: Vec<String> = (self.open.iter())
            .filter(|(_, o)| o.trial.is_some())
            .map(|(p, _)| p.clone())
            .collect();
        for path in &tried {
            if let Some(open) = self.open.get_mut(path)
                && let Some(undo) = open.trial.take()
            {
                let _ = open.doc.apply(&undo);
            }
            self.show(path);
        }
        !tried.is_empty()
    }

    /// Writes `path` (or every changed document); returns the paths
    /// written. A document whose file changed on disk since the editor
    /// read it is refused (see [`Documents::save_with`]).
    pub fn save(&mut self, path: Option<&str>) -> Result<Vec<String>, String> {
        self.save_with(path, false)
    }

    /// [`Documents::save`]; with `force`, also over changes made on disk.
    pub fn save_with(&mut self, path: Option<&str>, force: bool) -> Result<Vec<String>, String> {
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
        if !force && let Some(p) = paths.iter().find(|p| self.open[*p].conflict) {
            return Err(format!(
                "'{p}' changed on disk since the editor read it: doc.reload takes the file's version, doc.save force=true keeps yours"
            ));
        }
        for p in &paths {
            let open = self.open.get_mut(p).expect("listed above");
            let bytes = open.doc.save()?;
            save(&open.file, &bytes)?;
            open.saved = open.depth;
            open.disk = Some(stamp_of(&open.file, &bytes));
            open.conflict = false;
            open.autosaved = None;
            if open.recovery.is_none()
                && let Some(dir) = &self.recovery_dir
            {
                remove_recovery(dir, p);
            }
            self.show(p);
        }
        Ok(paths)
    }

    /// Forgets `path`; refuses unsaved changes unless `discard`.
    pub fn close(&mut self, path: &str, discard: bool) -> Result<(), String> {
        let path = clean_path(path)?;
        if self.is_dirty(&path) && !discard {
            return Err(format!("'{path}' has unsaved changes"));
        }
        let open = self
            .open
            .remove(&path)
            .ok_or_else(|| format!("'{path}' is not open"))?;
        if open.live {
            draft(&open.file, None);
        }
        // A copy an earlier editor left stays until it is recovered or
        // discarded; this editor's own copy goes with the changes.
        if open.recovery.is_none()
            && let Some(dir) = &self.recovery_dir
        {
            remove_recovery(dir, &path);
        }
        self.forget_steps(&path);
        Ok(())
    }

    fn forget_steps(&mut self, path: &str) {
        self.undo
            .retain(|s| !matches!(s, Step::Doc { path: p, .. } if p == path));
        self.redo
            .retain(|s| !matches!(s, Step::Doc { path: p, .. } if p == path));
    }

    /// Compares every open document's file with what the editor last read
    /// or wrote (see the module docs). Cheap when nothing changed: one
    /// `stat` per document.
    pub fn check_disk(&mut self) -> Vec<DiskChange> {
        let mut changes = Vec::new();
        let paths: Vec<String> = self.open.keys().cloned().collect();
        for path in paths {
            let open = self.open.get_mut(&path).expect("listed");
            let Some(known) = open.disk else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(&open.file) else {
                if !open.conflict {
                    open.conflict = true;
                    changes.push(DiskChange::Missing(path));
                }
                continue;
            };
            let modified = meta.modified().ok();
            if meta.len() == known.len && modified == known.modified {
                continue;
            }
            let Ok(bytes) = std::fs::read(&open.file) else {
                continue;
            };
            let now = stamp_of(&open.file, &bytes);
            if now.hash == known.hash {
                // Touched, not changed.
                open.disk = Some(now);
                if open.conflict && open.depth == open.saved {
                    open.conflict = false;
                }
                continue;
            }
            if open.depth != open.saved {
                // Keep the old hash: the file still differs from what the
                // edits were made to.
                open.disk = Some(DiskStamp {
                    hash: known.hash,
                    ..now
                });
                if !open.conflict {
                    open.conflict = true;
                    changes.push(DiskChange::Conflict(path));
                }
                continue;
            }
            // A file another program is still writing may not parse yet:
            // keep the old contents and try again on the next check.
            if self.replace(&path, &bytes, false).is_ok() {
                changes.push(DiskChange::Reloaded(path));
            }
        }
        changes
    }

    /// Reads `path` from its file again, dropping unsaved changes and its
    /// undo steps.
    pub fn reload(&mut self, path: &str) -> Result<(), String> {
        let path = clean_path(path)?;
        let open = self
            .open
            .get(&path)
            .ok_or_else(|| format!("'{path}' is not open"))?;
        let bytes =
            std::fs::read(&open.file).map_err(|e| format!("{}: {e}", open.file.display()))?;
        self.replace(&path, &bytes, false)
    }

    /// Replaces an open document's contents with `bytes` (its file's, or
    /// a recovery copy's when `unsaved`) and forgets its undo steps.
    fn replace(&mut self, path: &str, bytes: &[u8], unsaved: bool) -> Result<(), String> {
        let open = self
            .open
            .get(path)
            .ok_or_else(|| format!("'{path}' is not open"))?;
        let kind = self
            .kinds
            .iter()
            .find(|k| k.name == open.kind)
            .ok_or_else(|| format!("no document kind '{}'", open.kind))?;
        let doc = (kind.load)(&open.file, bytes).map_err(|e| format!("{path}: {e}"))?;
        let open = self.open.get_mut(path).expect("checked");
        open.doc = doc;
        open.trial = None;
        open.depth = 0;
        open.saved = if unsaved { -1 } else { 0 };
        open.autosaved = None;
        if !unsaved {
            open.disk = Some(stamp_of(&open.file, bytes));
            open.conflict = false;
        }
        self.show(path);
        self.forget_steps(path);
        Ok(())
    }

    /// Writes a recovery copy of every changed document not copied since
    /// its last change; returns their paths. Without a recovery folder it
    /// does nothing.
    pub fn autosave(&mut self) -> Result<Vec<String>, String> {
        let Some(dir) = self.recovery_dir.clone() else {
            return Ok(Vec::new());
        };
        let mut written = Vec::new();
        for (path, open) in &mut self.open {
            if open.depth == open.saved || open.autosaved == Some(open.depth) {
                continue;
            }
            let bytes = open.doc.save()?;
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let (data, meta) = recovery_files(&dir, path);
            let info = RecoveryInfo {
                path: path.clone(),
                kind: open.kind.clone(),
                base_hash: open.disk.map_or(0, |d| d.hash),
                written: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
            };
            // The contents first, then the description that points at them.
            write_atomic(&data, &bytes)?;
            write_atomic(
                &meta,
                &serde_json::to_vec_pretty(&info).map_err(|e| e.to_string())?,
            )?;
            open.autosaved = Some(open.depth);
            // This editor's copy replaces an earlier editor's.
            open.recovery = None;
            written.push(path.clone());
        }
        Ok(written)
    }

    /// Loads the recovery copy of `path` as unsaved changes, or deletes it
    /// with `discard`.
    pub fn recover(&mut self, path: &str, discard: bool) -> Result<(), String> {
        let path = clean_path(path)?;
        let dir = self
            .recovery_dir
            .clone()
            .ok_or("this editor keeps no recovery copies")?;
        let open = self
            .open
            .get(&path)
            .ok_or_else(|| format!("'{path}' is not open"))?;
        if open.recovery.is_none() {
            return Err(format!("no recovery copy of '{path}'"));
        }
        if !discard {
            let (data, _) = recovery_files(&dir, &path);
            let bytes = std::fs::read(&data).map_err(|e| format!("{}: {e}", data.display()))?;
            self.replace(&path, &bytes, true)?;
        }
        if let Some(open) = self.open.get_mut(&path) {
            open.recovery = None;
        }
        // Recovered changes are unsaved: keep a copy until they are saved.
        remove_recovery(&dir, &path);
        if !discard {
            self.autosave()?;
        }
        Ok(())
    }

    /// `doc.list`'s result.
    pub fn list(&self) -> Value {
        Value::Array(
            self.open
                .iter()
                .map(|(p, o)| {
                    json!({"path": p, "kind": o.kind, "dirty": o.depth != o.saved,
                           "conflict": o.conflict, "recovery": o.recovery.as_ref().map(|r| r.written),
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
