//! Recovery copies of the scene.
//!
//! While the scene has unsaved changes, the window writes a copy of it to
//! the recovery folder (the same one [`crate::docs`] uses: `.quasar/recovery`
//! in the project) every [`crate::docs::AUTOSAVE_SECONDS`]; `scene.autosave`
//! writes one now. The scene's own file is never touched. Saving the scene,
//! opening another one, or closing the window normally deletes the copy, so
//! a copy that is still there when the scene is opened again was left by an
//! editor that stopped without saving (a crash, a killed process, a power
//! cut). The editor then offers it ([`Editor::scene_recovery`], `recovery`
//! in `editor.state`, and a dialog in the window): `scene.recover` loads it
//! as unsaved changes, `scene.recover discard=true` deletes it.
//!
//! [`Editor::scene_recovery`]: crate::Editor::scene_recovery
use crate::docs::{hash_bytes, write_atomic};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The name recovery copies of a scene without a file are kept under.
const UNTITLED: &str = "untitled";

/// A scene recovery copy's description, stored next to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SceneRecovery {
    /// The scene file the copy belongs to (`None`: a scene never saved).
    pub scene: Option<PathBuf>,
    /// Seconds since the Unix epoch when the copy was written.
    pub written: u64,
    /// How many nodes the copy holds.
    pub nodes: usize,
}

impl SceneRecovery {
    /// How long ago the copy was written, in words ("3 minutes ago").
    pub fn age(&self) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let s = now.saturating_sub(self.written);
        let (n, unit) = match s {
            0..60 => return "just now".into(),
            60..3600 => (s / 60, "minute"),
            3600..86_400 => (s / 3600, "hour"),
            _ => (s / 86_400, "day"),
        };
        format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
    }
}

/// The copy and its description for a scene path.
fn files(dir: &Path, scene: Option<&Path>) -> (PathBuf, PathBuf) {
    let key = scene.map_or_else(|| UNTITLED.to_owned(), |p| p.display().to_string());
    let stem: String = scene
        .and_then(|p| p.file_name())
        .map_or(UNTITLED.into(), |n| n.to_string_lossy().into_owned())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '~'
            }
        })
        .collect();
    let name = format!("scene~{stem}.{:016x}", hash_bytes(key.as_bytes()));
    (
        dir.join(format!("{name}.data")),
        dir.join(format!("{name}.json")),
    )
}

/// Writes a recovery copy of `text` for the scene at `scene`.
pub fn write(dir: &Path, scene: Option<&Path>, text: &str, nodes: usize) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (data, meta) = files(dir, scene);
    write_atomic(&data, text.as_bytes())?;
    let info = SceneRecovery {
        scene: scene.map(Path::to_path_buf),
        written: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        nodes,
    };
    let json = serde_json::to_vec_pretty(&info).map_err(|e| e.to_string())?;
    write_atomic(&meta, &json)
}

/// The recovery copy left for the scene at `scene`, if there is one.
pub fn find(dir: &Path, scene: Option<&Path>) -> Option<SceneRecovery> {
    let (data, meta) = files(dir, scene);
    let info: SceneRecovery = serde_json::from_slice(&std::fs::read(meta).ok()?).ok()?;
    (info.scene.as_deref() == scene && data.is_file()).then_some(info)
}

/// The scene text of the recovery copy for `scene`.
pub fn read(dir: &Path, scene: Option<&Path>) -> Result<String, String> {
    let (data, _) = files(dir, scene);
    std::fs::read_to_string(&data).map_err(|e| format!("{}: {e}", data.display()))
}

/// Deletes the recovery copy for `scene` (nothing if there is none).
pub fn remove(dir: &Path, scene: Option<&Path>) {
    let (data, meta) = files(dir, scene);
    let _ = std::fs::remove_file(meta);
    let _ = std::fs::remove_file(data);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_round_trip_per_scene() {
        let dir = std::env::temp_dir().join(format!("quasar-recovery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = Path::new("/game/scenes/main.scene");
        let b = Path::new("/game/scenes/other.scene");
        assert_eq!(find(&dir, Some(a)), None);
        write(&dir, Some(a), "scene a", 3).unwrap();
        write(&dir, None, "untitled", 1).unwrap();
        let info = find(&dir, Some(a)).unwrap();
        assert_eq!(info.scene.as_deref(), Some(a));
        assert_eq!(info.nodes, 3);
        assert_eq!(info.age(), "just now");
        assert_eq!(read(&dir, Some(a)).unwrap(), "scene a");
        assert_eq!(find(&dir, Some(b)), None);
        assert_eq!(read(&dir, None).unwrap(), "untitled");
        remove(&dir, Some(a));
        assert_eq!(find(&dir, Some(a)), None);
        assert!(find(&dir, None).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ages_read_naturally() {
        let at = |ago: u64| SceneRecovery {
            scene: None,
            written: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
                - ago,
            nodes: 0,
        };
        assert_eq!(at(61).age(), "1 minute ago");
        assert_eq!(at(7300).age(), "2 hours ago");
        assert_eq!(at(3 * 86_400).age(), "3 days ago");
    }
}
