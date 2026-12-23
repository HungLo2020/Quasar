//! What the tools for block worlds and landscapes share: both edit a file
//! that a component of a scene node names.
use crate::plugin::PanelItem;
use crate::{ActionRequest, Editor};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

/// How often files are looked at for changes.
pub const LOOK: Duration = Duration::from_secs(1);

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// A path in `folder` of the asset files that no file has yet, named after a
/// node.
pub fn free_file(root: &Path, folder: &str, node: &str, suffix: &str) -> String {
    let safe = |c: char| if c.is_alphanumeric() { c } else { '-' };
    let name: String = node.chars().map(safe).collect();
    let first = format!("{folder}/{name}{suffix}");
    let numbered = (2_u32..).map(|n| format!("{folder}/{name}-{n}{suffix}"));
    std::iter::once(first)
        .chain(numbered)
        .find(|f| !root.join(f).exists())
        .expect("numbers don't run out")
}

/// A button that changes a setting of a tool.
pub fn set_button(tool: &str, label: impl Into<String>, on: bool, settings: Value) -> PanelItem {
    let request = json!({"tool": tool, "settings": settings});
    PanelItem::toggle(label, on, ActionRequest::new("tool.set", request))
}

pub fn tool_button(editor: &Editor, tool: &str, label: &str) -> PanelItem {
    PanelItem::toggle(
        label,
        editor.state().tool.as_deref() == Some(tool),
        ActionRequest::new("tool.select", json!({ "tool": tool })),
    )
}
