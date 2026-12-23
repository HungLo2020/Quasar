//! Recovery copies: unsaved work that survives a crash.
//!
//! While the scene or a document ([`crate::docs`]) has unsaved changes, the
//! window writes a copy of it to the recovery folder (`.quasar/recovery` in
//! the project) every [`crate::docs::AUTOSAVE_SECONDS`]; `scene.autosave`
//! and `doc.autosave` write one now. The files themselves are never touched.
//! Saving, or dropping the changes on purpose, deletes the copy, so a copy
//! that is still there when the file is opened again was left by an editor
//! that stopped without saving (a crash, a killed process, a power cut). The
//! editor then offers it ([`Editor::scene_recovery`] and
//! [`Documents::recovery`]; `recovery` in `editor.state` and `doc.list`):
//! `scene.recover` and `doc.recover` load it as unsaved changes, and with
//! `discard=true` delete it. Until one of the two is done, no other copy is
//! written over it.
//!
//! [`Editor::scene_recovery`]: crate::Editor::scene_recovery
//! [`Documents::recovery`]: crate::docs::Documents::recovery
use crate::docs::{hash_bytes, write_atomic};
use quasar_storage::FileVersion;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// [`RecoveryInfo::kind`] of a scene.
pub const SCENE: &str = "scene";

/// The name recovery copies of a scene without a file are kept under.
const UNTITLED: &str = "untitled";

/// A recovery copy's description, stored next to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryInfo {
    /// The scene file, or the document's path under the asset root; `None`
    /// for a scene never saved.
    #[serde(alias = "scene")]
    pub path: Option<String>,
    /// The document kind, or [`SCENE`].
    #[serde(default = "scene_kind")]
    pub kind: String,
    /// The contents of the file that the unsaved changes were made to;
    /// `None` when there was no file.
    #[serde(default)]
    pub base: Option<FileVersion>,
    /// Seconds since the Unix epoch when the copy was written.
    pub written: u64,
    /// How many nodes the copy of a scene holds.
    #[serde(default)]
    pub nodes: usize,
}

fn scene_kind() -> String {
    SCENE.into()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl RecoveryInfo {
    /// The description of a copy written now.
    pub fn new(path: Option<String>, kind: &str, base: Option<FileVersion>) -> Self {
        Self {
            path,
            kind: kind.to_owned(),
            base,
            written: now(),
            nodes: 0,
        }
    }

    /// How long ago the copy was written, in words ("3 minutes ago").
    pub fn age(&self) -> String {
        let s = now().saturating_sub(self.written);
        let (n, unit) = match s {
            0..60 => return "just now".into(),
            60..3600 => (s / 60, "minute"),
            3600..86_400 => (s / 3600, "hour"),
            _ => (s / 86_400, "day"),
        };
        format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
    }
}

/// The folder that recovery copies are kept in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    /// The copy of `path` and its description.
    fn files(&self, kind: &str, path: Option<&str>) -> (PathBuf, PathBuf) {
        let key = path.unwrap_or(UNTITLED);
        let (prefix, shown) = match kind {
            SCENE => ("scene~", key.rsplit(['/', '\\']).next().unwrap_or(key)),
            _ => ("", key),
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
        let shown = shown.replace(|c| !plain(c), "~");
        let name = format!("{prefix}{shown}.{:016x}", hash_bytes(key.as_bytes()));
        (
            self.dir.join(format!("{name}.data")),
            self.dir.join(format!("{name}.json")),
        )
    }

    /// Where the contents of the copy of `path` are.
    pub fn file(&self, kind: &str, path: Option<&str>) -> PathBuf {
        self.files(kind, path).0
    }

    /// Writes a copy, in place of an earlier one.
    pub fn write(&self, info: &RecoveryInfo, bytes: &[u8]) -> Result<(), String> {
        let (data, meta) = self.files(&info.kind, info.path.as_deref());
        // The contents first, then the description that points at them.
        write_atomic(&data, bytes)?;
        let json = serde_json::to_vec_pretty(info).map_err(|e| e.to_string())?;
        write_atomic(&meta, &json)
    }

    /// The copy left of `path`, if there is one.
    pub fn find(&self, kind: &str, path: Option<&str>) -> Option<RecoveryInfo> {
        let (data, meta) = self.files(kind, path);
        let info: RecoveryInfo = serde_json::from_slice(&std::fs::read(meta).ok()?).ok()?;
        (info.path.as_deref() == path && info.kind == kind && data.is_file()).then_some(info)
    }

    /// The contents of the copy of `path`.
    pub fn read(&self, kind: &str, path: Option<&str>) -> Result<Vec<u8>, String> {
        let data = self.file(kind, path);
        std::fs::read(&data).map_err(|e| format!("{}: {e}", data.display()))
    }

    /// Deletes the copy of `path` (nothing if there is none).
    pub fn remove(&self, kind: &str, path: Option<&str>) {
        let (data, meta) = self.files(kind, path);
        let _ = std::fs::remove_file(meta);
        let _ = std::fs::remove_file(data);
    }
}

/// The recovery copy of one thing that is open.
#[derive(Clone, Debug, Default)]
pub(crate) struct Slot {
    /// A copy that an earlier editor left and nobody has looked at yet. It
    /// is neither written over nor deleted until it is taken or discarded.
    pub(crate) waiting: Option<RecoveryInfo>,
    /// Which state of the contents this editor's copy holds.
    written: Option<u64>,
}

impl Slot {
    pub(crate) fn new(waiting: Option<RecoveryInfo>) -> Self {
        Self {
            waiting,
            written: None,
        }
    }

    /// Whether this editor's copy holds state number `state`.
    pub(crate) fn holds(&self, state: u64) -> bool {
        self.written == Some(state)
    }

    /// Writes a copy of state number `state`, unless there is one already or
    /// an earlier editor's waits. Returns whether it wrote one.
    pub(crate) fn write(
        &mut self,
        store: &Store,
        state: u64,
        copy: impl FnOnce() -> Result<(RecoveryInfo, Vec<u8>), String>,
    ) -> Result<bool, String> {
        if self.waiting.is_some() || self.holds(state) {
            return Ok(false);
        }
        let (info, bytes) = copy()?;
        store.write(&info, &bytes)?;
        self.written = Some(state);
        Ok(true)
    }

    /// The changes were saved or given up: this editor's copy goes.
    pub(crate) fn remove(&mut self, store: Option<&Store>, kind: &str, path: Option<&str>) {
        self.written = None;
        if self.waiting.is_none()
            && let Some(store) = store
        {
            store.remove(kind, path);
        }
    }

    /// The file was given another name.
    pub(crate) fn rename(
        &mut self,
        store: Option<&Store>,
        kind: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) {
        if let (Some(waiting), Some(store)) = (&mut self.waiting, store) {
            let moved = RecoveryInfo {
                path: to.map(str::to_owned),
                ..waiting.clone()
            };
            let copied = store
                .read(kind, from)
                .and_then(|bytes| store.write(&moved, &bytes));
            if copied.is_err() {
                // It is found again under its old name.
                self.waiting = None;
                return;
            }
            *waiting = moved;
            store.remove(kind, from);
        } else {
            self.remove(store, kind, from);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_round_trip_per_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            dir: dir.path().join("recovery"),
        };
        let a = Some("/game/scenes/main.scene");
        let info =
            |path: Option<&str>, kind| RecoveryInfo::new(path.map(str::to_owned), kind, None);
        assert_eq!(store.find(SCENE, a), None);
        store.write(&info(a, SCENE), b"scene a").unwrap();
        store.write(&info(None, SCENE), b"untitled").unwrap();
        store.write(&info(a, "map"), b"map a").unwrap();
        assert_eq!(store.find(SCENE, a).unwrap().age(), "just now");
        assert_eq!(store.read(SCENE, a).unwrap(), b"scene a");
        assert_eq!(store.read("map", a).unwrap(), b"map a");
        assert_eq!(store.find("clip", a), None);
        assert_eq!(store.find(SCENE, Some("/game/scenes/other.scene")), None);
        assert_eq!(store.read(SCENE, None).unwrap(), b"untitled");
        store.remove(SCENE, a);
        assert_eq!(store.find(SCENE, a), None);
        assert!(store.find(SCENE, None).is_some() && store.find("map", a).is_some());
    }

    #[test]
    fn a_waiting_copy_is_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            dir: dir.path().into(),
        };
        let path = Some("a.map");
        let copy = |text: &'static str| {
            move || {
                let info = RecoveryInfo::new(path.map(str::to_owned), "map", None);
                Ok((info, text.as_bytes().to_vec()))
            }
        };
        let mut slot = Slot::default();
        assert_eq!(slot.write(&store, 1, copy("one")), Ok(true));
        assert_eq!(slot.write(&store, 1, copy("one")), Ok(false));
        assert_eq!(slot.write(&store, 2, copy("two")), Ok(true));
        // The next editor finds it.
        let mut next = Slot::new(store.find("map", path));
        assert_eq!(next.write(&store, 1, copy("other")), Ok(false));
        next.remove(Some(&store), "map", path);
        assert_eq!(store.read("map", path).unwrap(), b"two");
        next.rename(Some(&store), "map", path, Some("b.map"));
        assert_eq!(store.read("map", Some("b.map")).unwrap(), b"two");
        assert_eq!(store.find("map", path), None);
        next.waiting = None;
        next.remove(Some(&store), "map", Some("b.map"));
        assert_eq!(store.find("map", Some("b.map")), None);
    }

    #[test]
    fn ages_read_naturally() {
        let at = |ago: u64| RecoveryInfo {
            written: now() - ago,
            ..RecoveryInfo::new(None, SCENE, None)
        };
        assert_eq!(at(61).age(), "1 minute ago");
        assert_eq!(at(7300).age(), "2 hours ago");
        assert_eq!(at(3 * 86_400).age(), "3 days ago");
    }
}
