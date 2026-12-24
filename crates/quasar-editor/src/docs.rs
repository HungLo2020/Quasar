//! Documents besides the scene: tile maps, voxel structures,
//! animation clips and anything else an [`crate::EditorPlugin`] edits.
//!
//! A plugin registers a [`DocumentKind`] (a file suffix and a loader). The
//! editor opens files of that kind on demand and changes them only through
//! [`Document::apply`], one JSON operation at a time. Every operation
//! returns the operation that undoes it, so plugin edits share the scene's
//! undo history: `undo` and `redo` step through scene edits and document
//! edits in the order they happened. `doc.save` writes changed documents.
//!
//! **Files changed by someone else.** The editor remembers what each open
//! file held. `doc.save` refuses to overwrite another program's change
//! until `doc.save force=true` (keep mine) or `doc.reload` (take the
//! file's). [`Documents::check_disk`] (run by the window about once a
//! second, and by `doc.check`) reloads a document whose file changed when it
//! has no unsaved changes, and otherwise marks it in *conflict*.
//!
//! **Autosave and recovery.** [`Documents::autosave`] (the window runs it
//! every [`AUTOSAVE_SECONDS`] while something is unsaved, and `doc.autosave`
//! runs it now) writes each changed document to a recovery folder, never
//! over the file itself; see [`crate::recovery`].
use crate::recovery::{RecoveryInfo, Slot, Store};
use crate::watched::{Found, Watched, in_conflict};
use quasar_storage::{SaveError, SaveProblem};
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
    /// File name suffix, such as `.brushmap.json` or `.tmj`. Files of a
    /// kind without one are only opened by the name of the kind.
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

/// FNV-1a: stable across runs (recovery descriptions store it).
pub(crate) fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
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
                "{p} changed on disk under your unsaved edits: load it again to take the file's version, or save with force to keep yours"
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

struct Open {
    kind: String,
    live: bool,
    doc: Box<dyn Document>,
    /// Which contents it has: every new operation makes a new number, and
    /// undo and redo go back to the ones they had.
    state: u64,
    /// The last number given.
    last: u64,
    /// The number of the contents in the file, when it is one of these.
    saved: Option<u64>,
    disk: Watched,
    /// Takes back an operation that is only being tried.
    trial: Option<Value>,
    copy: Slot,
}

impl Open {
    fn is_dirty(&self) -> bool {
        self.saved != Some(self.state)
    }

    fn new_state(&mut self) -> u64 {
        self.last += 1;
        self.last
    }
}

/// A document's contents before and after an edit, see [`Open::state`].
pub(crate) type States = (u64, u64);

/// One step of the shared history.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Step {
    Scene,
    Doc {
        path: String,
        op: Value,
        undo: Value,
        states: States,
    },
}

/// Open documents and the order of scene and document edits.
#[derive(Default)]
pub struct Documents {
    kinds: Vec<DocumentKind>,
    open: BTreeMap<String, Open>,
    pub(crate) undo: Vec<Step>,
    pub(crate) redo: Vec<Step>,
    copies: Option<Store>,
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

/// Why the document `path` was not saved, and what to do about it.
fn refused(path: &str, e: &SaveError) -> String {
    match e.problem {
        SaveProblem::Removed => {
            format!("'{path}' is gone from disk: doc.save force=true writes it again")
        }
        _ if in_conflict(e) => format!(
            "'{path}' changed on disk since the editor read it: doc.reload takes the file's version, doc.save force=true keeps yours"
        ),
        _ => e.message.clone(),
    }
}

impl Drop for Documents {
    fn drop(&mut self) {
        for open in self.open.values().filter(|o| o.live) {
            quasar_assets::drafts::set(open.disk.path(), None);
        }
    }
}

impl Documents {
    /// Shows the scene the document's unsaved changes, or its file again.
    fn show(&self, path: &str) {
        if let Some(open) = self.open.get(path).filter(|o| o.live) {
            let unsaved = open.is_dirty() || open.trial.is_some();
            quasar_assets::drafts::set(
                open.disk.path(),
                unsaved.then(|| open.doc.save().ok()).flatten(),
            );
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
            .filter(|k| !k.suffix.is_empty() && path.ends_with(&k.suffix))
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
        self.open.get(path).is_some_and(Open::is_dirty)
    }

    pub fn any_dirty(&self) -> bool {
        self.open.values().any(Open::is_dirty)
    }

    /// Whether `path`'s file changed on disk under unsaved changes.
    pub fn has_conflict(&self, path: &str) -> bool {
        self.open.get(path).is_some_and(|o| o.disk.conflict())
    }

    /// The recovery copy an earlier editor left for `path`, if any.
    pub fn recovery(&self, path: &str) -> Option<&RecoveryInfo> {
        self.open.get(path).and_then(|o| o.copy.waiting.as_ref())
    }

    /// Deletes the recovery copies this editor wrote for changed documents
    /// (not the ones an earlier editor left, which are still offered).
    pub fn drop_copies(&mut self) {
        for (path, open) in &mut self.open {
            open.copy
                .remove(self.copies.as_ref(), &open.kind, Some(path));
        }
    }

    /// A changed document whose changes are in no recovery copy.
    pub(crate) fn without_copy(&self) -> Option<&str> {
        let changed = |(_, o): &(&String, &Open)| o.is_dirty() && !o.copy.holds(o.state);
        self.open.iter().find(changed).map(|(p, _)| p.as_str())
    }

    /// Where recovery copies go (`None` turns autosave off).
    pub fn set_recovery_dir(&mut self, dir: Option<PathBuf>) {
        self.copies = dir.map(|dir| Store { dir });
    }

    pub fn recovery_dir(&self) -> Option<&Path> {
        self.copies.as_ref().map(|s| s.dir.as_path())
    }

    pub(crate) fn copies(&self) -> Option<&Store> {
        self.copies.as_ref()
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
        let failed = |e| format!("{}: {e}", file.display());
        let mut disk = Watched::new(&file).map_err(failed)?;
        let bytes = std::fs::read(&file).map_err(failed)?;
        disk.read(&bytes);
        let doc = (kind.load)(&file, &bytes).map_err(|e| format!("{path}: {e}"))?;
        let copies = self.copies.as_ref();
        let waiting = copies.and_then(|s| s.find(&kind.name, Some(&path)));
        self.open.insert(
            path.clone(),
            Open {
                kind: kind.name,
                live: kind.live,
                trial: None,
                disk,
                doc,
                state: 0,
                last: 0,
                saved: Some(0),
                copy: Slot::new(waiting),
            },
        );
        Ok(path)
    }

    /// Applies `op` to an open document as a new edit; returns the operation
    /// that undoes it and the states before and after, or `None` when it
    /// changed nothing.
    pub(crate) fn apply(
        &mut self,
        path: &str,
        op: &Value,
    ) -> Result<Option<(Value, States)>, String> {
        let open = (self.open.get_mut(path)).ok_or_else(|| format!("'{path}' is not open"))?;
        let undo = open.doc.apply(op)?;
        if undo.is_null() {
            return Ok(None);
        }
        let before = open.state;
        open.state = open.new_state();
        let after = open.state;
        self.show(path);
        Ok(Some((undo, (before, after))))
    }

    /// Applies `op`, which leads back (or on again) to `state`; returns the
    /// operation that undoes it.
    pub(crate) fn step(&mut self, path: &str, op: &Value, state: u64) -> Result<Value, String> {
        let open = (self.open.get_mut(path)).ok_or_else(|| format!("'{path}' is not open"))?;
        let undo = open.doc.apply(op)?;
        open.state = state;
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
    /// read it is refused (see [`Documents::save_with`]); the others are
    /// written all the same.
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
                .filter(|(_, o)| o.is_dirty())
                .map(|(p, _)| p.clone())
                .collect(),
        };
        let mut written = Vec::new();
        let mut failed = Vec::new();
        for p in paths {
            let open = self.open.get_mut(&p).expect("listed above");
            let bytes = match open.doc.save() {
                Ok(bytes) => bytes,
                Err(e) => {
                    failed.push(format!("{p}: {e}"));
                    continue;
                }
            };
            if let Err(e) = open.disk.save(&bytes, force) {
                failed.push(refused(&p, &e));
                continue;
            }
            open.saved = Some(open.state);
            open.copy.remove(self.copies.as_ref(), &open.kind, Some(&p));
            self.show(&p);
            written.push(p);
        }
        if failed.is_empty() {
            Ok(written)
        } else {
            Err(failed.join("; "))
        }
    }

    /// Forgets `path`; refuses unsaved changes unless `discard`.
    pub fn close(&mut self, path: &str, discard: bool) -> Result<(), String> {
        let path = clean_path(path)?;
        if self.is_dirty(&path) && !discard {
            return Err(format!("'{path}' has unsaved changes"));
        }
        let mut open = self
            .open
            .remove(&path)
            .ok_or_else(|| format!("'{path}' is not open"))?;
        if open.live {
            quasar_assets::drafts::set(open.disk.path(), None);
        }
        open.copy
            .remove(self.copies.as_ref(), &open.kind, Some(&path));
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
            let change = match open.disk.poll(open.is_dirty()) {
                None => continue,
                Some(Found::Conflict) => DiskChange::Conflict,
                Some(Found::Missing) => DiskChange::Missing,
                // A file another program is still writing may not parse yet:
                // keep the old contents and try again on the next check.
                Some(Found::Newer) if self.reload(&path).is_err() => continue,
                Some(Found::Newer) => DiskChange::Reloaded,
            };
            changes.push(change(path));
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
        let file = open.disk.path();
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        self.replace(&path, &bytes)?;
        let open = self.open.get_mut(&path).expect("checked");
        open.disk.read(&bytes);
        open.saved = Some(open.state);
        self.show(&path);
        Ok(())
    }

    /// Replaces an open document's contents with `bytes` as an unsaved change
    /// and forgets its undo steps.
    fn replace(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let open = self
            .open
            .get(path)
            .ok_or_else(|| format!("'{path}' is not open"))?;
        let kind = self
            .kinds
            .iter()
            .find(|k| k.name == open.kind)
            .ok_or_else(|| format!("no document kind '{}'", open.kind))?;
        let doc = (kind.load)(open.disk.path(), bytes).map_err(|e| format!("{path}: {e}"))?;
        let open = self.open.get_mut(path).expect("checked");
        open.doc = doc;
        open.trial = None;
        open.state = open.new_state();
        self.show(path);
        self.forget_steps(path);
        Ok(())
    }

    /// Writes a recovery copy of every changed document not copied since
    /// its last change; returns their paths. Without a recovery folder it
    /// does nothing, and never while a copy that an earlier editor left of
    /// the document waits to be recovered or discarded.
    pub fn autosave(&mut self) -> Result<Vec<String>, String> {
        let Some(store) = &self.copies else {
            return Ok(Vec::new());
        };
        let mut written = Vec::new();
        for (path, open) in self.open.iter_mut().filter(|(_, o)| o.is_dirty()) {
            let copy = || {
                let base = open.disk.base().cloned();
                let info = RecoveryInfo::new(Some(path.clone()), &open.kind, base);
                Ok((info, open.doc.save()?))
            };
            if open.copy.write(store, open.state, copy)? {
                written.push(path.clone());
            }
        }
        Ok(written)
    }

    /// Loads the recovery copy of `path` as unsaved changes, or deletes it
    /// with `discard`. When the file changed after the changes in the copy
    /// were made, the document is in conflict with it.
    pub fn recover(&mut self, path: &str, discard: bool) -> Result<(), String> {
        let path = clean_path(path)?;
        let open = self
            .open
            .get(&path)
            .ok_or_else(|| format!("'{path}' is not open"))?;
        let Some(info) = open.copy.waiting.clone() else {
            return Err(format!("no recovery copy of '{path}'"));
        };
        let store = self.copies.clone();
        let store = store.ok_or("this editor keeps no recovery copies")?;
        if !discard {
            self.replace(&path, &store.read(&info.kind, Some(&path))?)?;
        }
        let open = self.open.get_mut(&path).expect("checked");
        open.copy.waiting = None;
        if discard {
            open.copy.remove(Some(&store), &info.kind, Some(&path));
            return Ok(());
        }
        open.disk.changes_of(info.base);
        // Recovered changes are unsaved: keep a copy until they are saved.
        self.autosave().map(drop)
    }

    /// Follows the files and folders under the asset `from`, which are now
    /// at `to` under `root`.
    pub(crate) fn renamed(&mut self, root: &Path, from: &str, to: &str) {
        let moved: Vec<(String, String)> = self
            .open
            .keys()
            .filter_map(|p| Some((p.clone(), crate::refs::renamed(p, from, to)?)))
            .collect();
        for (old, new) in moved {
            let mut open = self.open.remove(&old).expect("listed");
            if open.live {
                quasar_assets::drafts::set(open.disk.path(), None);
            }
            open.disk.rename(&root.join(&new));
            open.copy
                .rename(self.copies.as_ref(), &open.kind, Some(&old), Some(&new));
            self.open.insert(new.clone(), open);
            for step in self.undo.iter_mut().chain(&mut self.redo) {
                if let Step::Doc { path, .. } = step
                    && *path == old
                {
                    path.clone_from(&new);
                }
            }
            self.show(&new);
        }
    }

    /// `doc.list`'s result.
    pub fn list(&self) -> Value {
        Value::Array(
            self.open
                .iter()
                .map(|(p, o)| {
                    json!({"path": p, "kind": o.kind, "dirty": o.is_dirty(),
                           "conflict": o.disk.conflict(),
                           "recovery": o.copy.waiting.as_ref().map(|r| r.written),
                           "summary": o.doc.summary()})
                })
                .collect(),
        )
    }

    /// Forgets the steps of scene edits: another scene is open.
    pub(crate) fn forget_scene_steps(&mut self) {
        self.undo.retain(|s| *s != Step::Scene);
        self.redo.retain(|s| *s != Step::Scene);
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
