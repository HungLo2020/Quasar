//! The panels and how they are arranged.
use super::*;
pub use crate::code_panel::{CODE, TERMINAL};

pub const SCENE: &str = "Scene";
pub const VIEWPORT: &str = "Viewport";
pub const INSPECTOR: &str = "Inspector";
pub const ASSETS: &str = "Assets";
pub const CONSOLE: &str = "Console";
pub const HISTORY: &str = "History";
pub const PROFILER: &str = "Profiler";
pub const MEMORY: &str = "Memory";
/// Every panel.
pub const PANELS: [&str; 10] = [
    SCENE, VIEWPORT, INSPECTOR, ASSETS, CONSOLE, HISTORY, PROFILER, MEMORY, CODE, TERMINAL,
];

/// The default arrangement: Scene and Assets on the left, the viewport
/// above Console and History in the middle, the Inspector on the right.
pub fn default_layout() -> DockLayout {
    layout_with(&[])
}

/// The default layout with plugin panels as tabs beside the Console.
pub fn default_layout_for(editor: &Editor) -> DockLayout {
    let panels: Vec<&str> = editor
        .plugins()
        .panels
        .iter()
        .map(|p| p.title.as_str())
        .collect();
    layout_with(&panels)
}

pub(super) fn layout_with(extra: &[&str]) -> DockLayout {
    let mut bottom = vec![CONSOLE, TERMINAL, HISTORY, PROFILER, MEMORY];
    bottom.extend(extra.iter().filter(|p| !PANELS.contains(p)));
    DockLayout::new(DockNode::split(
        DockAxis::Horizontal,
        0.2,
        DockNode::split(
            DockAxis::Vertical,
            0.6,
            DockNode::tabs(&[SCENE]),
            DockNode::tabs(&[ASSETS]),
        ),
        DockNode::split(
            DockAxis::Horizontal,
            0.74,
            DockNode::split(
                DockAxis::Vertical,
                0.74,
                DockNode::tabs(&[VIEWPORT, CODE]),
                DockNode::tabs(&bottom),
            ),
            DockNode::tabs(&[INSPECTOR]),
        ),
    ))
}

/// A dock for the editor's panels: the viewport can't be closed or float;
/// other tabs dragged out of the window tear off into windows of their own.
pub(super) fn new_dock(layout: DockLayout) -> DockArea {
    let mut dock = DockArea::new(layout);
    dock.set_fixed(&[VIEWPORT]);
    dock.tear_off = true;
    dock
}

impl Workbench {
    /// Takes the editor's layout when it changed (an agent may set it).
    pub(super) fn sync_layout(&mut self, editor: &Editor) {
        if self.current_float.is_some() {
            return;
        }
        let source = &editor.state().layout;
        if self.layout_source.as_ref() == Some(source) {
            return;
        }
        let layout = if source.is_null() {
            default_layout_for(editor)
        } else {
            serde_json::from_value(source.clone()).unwrap_or_else(|e| {
                self.status = format!("layout ignored: {e}");
                default_layout_for(editor)
            })
        };
        self.dock.set_layout(layout);
        self.layout_source = Some(source.clone());
        self.generation += 1;
        self.sync_floats();
    }

    pub(super) fn dock_changed(&mut self, editor: &mut Editor, change: DockAreaEvent) {
        match change {
            DockAreaEvent::Redraw | DockAreaEvent::Maximized(_) => self.generation += 1,
            DockAreaEvent::Changed | DockAreaEvent::Activated(_) | DockAreaEvent::Closed(_) => {
                self.commit_layout(editor)
            }
            DockAreaEvent::TornOff { panel, at } => {
                if self.current_float.is_some() {
                    self.pending_tear = Some((panel, at));
                } else {
                    self.tear_from_main(editor, &panel, at);
                }
                self.generation += 1;
            }
        }
    }

    /// The panel under the pointer last frame, else the viewport.
    pub(super) fn focused_panel(&self) -> Option<String> {
        self.last_pointer
            .and_then(|p| self.dock.panel_at(p))
            .or_else(|| self.dock.is_open(VIEWPORT).then(|| VIEWPORT.to_owned()))
    }

    pub(super) fn commit_layout(&mut self, editor: &mut Editor) {
        if self.current_float.is_some() {
            // A float's own dock: its panels go back into the layout once
            // its update is over.
            self.float_dirty = true;
            self.generation += 1;
            return;
        }
        let layout = serde_json::to_value(self.dock.layout()).expect("layouts serialize");
        self.perform_action(editor, EditorAction::LayoutSet { layout });
        // The dock already shows it (and may be mid-drag).
        self.layout_source = Some(editor.state().layout.clone());
        self.generation += 1;
        self.sync_floats();
    }
}
