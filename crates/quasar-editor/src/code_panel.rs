//! The workbench's **Code** and **Terminal** panels: their widgets (file
//! tabs, the file tree, search and problem lists, the find bar), keyboard
//! and pointer handling, and what their text areas draw. Code is a
//! `quasar-text-view`; the terminal, pop-ups and the status row are
//! [`CellPaint`], monospace cells the window draws with an embedded DejaVu
//! Sans Mono.
//!
//! File-level operations (open, save, close, find, format, go to
//! definition) are editor actions, logged like every other action; typing
//! goes straight to the open file's buffer, as typing in a text field does.
mod build;
mod colors;
mod input;
mod paint;
#[cfg(feature = "terminal")]
mod terminal;

pub use colors::CodeColors;

use crate::code::workspace::CodeWorkspace;
use crate::{ActionRequest, Editor};
use quasar_ui::NodeId;
use std::path::PathBuf;
use std::time::Instant;

/// The panels' titles.
pub const CODE: &str = "Code";
pub const TERMINAL: &str = "Terminal";
/// `Widget::Custom` kinds of the two text areas.
pub const CODE_KIND: u64 = 0x5155_4544_434F; // "QUEDCO"
pub const TERM_KIND: u64 = 0x5155_4544_5445; // "QUEDTE"

/// Width of the side list, logical units.
const SIDE_WIDTH: f32 = 230.0;

/// One thing to draw in a text area, in window coordinates.
#[derive(Clone, Debug, PartialEq)]
pub enum CellPaint {
    Rect {
        rect: [f32; 4],
        color: [u8; 4],
    },
    /// Monospace text whose first cell's top-left is `at`.
    Text {
        at: [f32; 2],
        text: String,
        color: [u8; 4],
        bold: bool,
    },
}

/// Which panel takes the keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyFocus {
    #[default]
    None,
    Code,
    Terminal,
}

#[derive(Clone, Debug, PartialEq)]
enum SideRow {
    Folder(String),
    File(String),
    Hit {
        path: String,
        line: usize,
        col: usize,
    },
    Problem {
        path: PathBuf,
        line: usize,
        col: usize,
    },
}

/// A text field of the panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Find,
    Replace,
    GoTo,
    Search,
    Filter,
    Rename,
}

#[derive(Default)]
struct Parts {
    code: Option<NodeId>,
    term: Option<NodeId>,
    side: Option<NodeId>,
    rows: Vec<SideRow>,
    fields: Vec<(NodeId, Field)>,
}

/// What the panels built into one window's UI (the main window's, or a
/// floating panel window's): the workbench swaps these in while it works
/// on that window.
#[derive(Default)]
pub struct CodeSurface {
    parts: Parts,
    code_rect: Option<quasar_ui::Rect>,
    term_rect: Option<quasar_ui::Rect>,
}

/// Shared clipboard for the panels.
pub type SharedClipboard = std::sync::Arc<std::sync::Mutex<Box<dyn quasar_ui::Clipboard>>>;

/// A `quasar-ui` clipboard over a shared one (a `Ui` keeps its own box,
/// and the workbench makes a new `Ui` on every rebuild).
pub fn ui_clipboard(shared: &SharedClipboard) -> Box<dyn quasar_ui::Clipboard> {
    let (get, set) = (shared.clone(), shared.clone());
    Box::new(quasar_ui::FnClipboard::new(
        move || get.lock().ok()?.get(),
        move |text: String| {
            if let Ok(mut c) = set.lock() {
                c.set(text);
            }
        },
    ))
}

/// The panels' state, kept by the workbench.
pub struct CodePanels {
    parts: Parts,
    pub focus: KeyFocus,
    /// Monospace cell size in logical units (set by the window from its font).
    pub cell: (f32, f32),
    /// Quick-open filter for the file list.
    filter: String,
    rename_open: bool,
    /// The field to focus after the next rebuild.
    want_field: Option<Field>,
    /// Where the pointer rests over the code, and since when.
    rest: Option<([f32; 2], Instant, bool)>,
    /// The open hover came from the pointer resting (not Ctrl+K).
    pointer_hover: bool,
    /// What the input method had last frame.
    composing: (String, usize),
    /// The side list's width last build (with the gap).
    side_width: f32,
    pub clipboard: Option<SharedClipboard>,
    /// Rects of the text areas last frame.
    code_rect: Option<quasar_ui::Rect>,
    term_rect: Option<quasar_ui::Rect>,
    /// Scrolling over the terminal: for a program in it, and through its
    /// history.
    #[cfg(feature = "terminal")]
    term_wheel: [quasar_ui::WheelSteps; 2],
    /// Status shown in the workbench status line.
    pub status: Option<String>,
    /// The last message of a build that went there.
    build_seen: String,
}

impl Default for CodePanels {
    fn default() -> Self {
        Self {
            parts: Parts::default(),
            focus: KeyFocus::None,
            cell: (8.0, 17.0),
            filter: String::new(),
            rename_open: false,
            want_field: None,
            rest: None,
            pointer_hover: false,
            composing: (String::new(), 0),
            side_width: SIDE_WIDTH + 3.0,
            clipboard: None,
            code_rect: None,
            term_rect: None,
            #[cfg(feature = "terminal")]
            term_wheel: Default::default(),
            status: None,
            build_seen: String::new(),
        }
    }
}

fn req(name: &str, args: serde_json::Value) -> ActionRequest {
    ActionRequest::new(name, args)
}

impl CodePanels {
    pub fn code_node(&self) -> Option<NodeId> {
        self.parts.code
    }

    pub fn term_node(&self) -> Option<NodeId> {
        self.parts.term
    }

    /// Swaps what the panels built in this window's UI for `other`'s.
    pub fn swap_surface(&mut self, other: &mut CodeSurface) {
        std::mem::swap(&mut self.parts, &mut other.parts);
        std::mem::swap(&mut self.code_rect, &mut other.code_rect);
        std::mem::swap(&mut self.term_rect, &mut other.term_rect);
    }

    /// The code text area and terminal nodes another window's UI holds.
    pub fn surface_nodes(surface: &CodeSurface) -> (Option<NodeId>, Option<NodeId>) {
        (surface.parts.code, surface.parts.term)
    }

    /// Starts a rebuild of the panels' widgets.
    pub fn begin_build(&mut self) {
        self.parts = Parts::default();
    }

    /// A hash of what the panels' widgets show (not the text areas, which
    /// are drawn without rebuilding): a change rebuilds the workbench.
    pub fn ui_key(&self, editor: &Editor) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        if let Some(ws) = editor.extension::<CodeWorkspace>() {
            for f in &ws.files {
                f.path.hash(&mut h);
                f.is_dirty().hash(&mut h);
                f.replacing.hash(&mut h);
            }
            ws.active.hash(&mut h);
            (ws.side as u8).hash(&mut h);
            ws.search.hash(&mut h);
            ws.search_hits.len().hash(&mut h);
            ws.problems.len().hash(&mut h);
            ws.error_count().hash(&mut h);
            ws.find_open.hash(&mut h);
            ws.goto_open.hash(&mut h);
            // The buttons of the find bar carry what is typed in it.
            if ws.find_open
                && let Some(f) = ws.active_file()
            {
                let search = &f.find.search;
                (&search.query, &f.find.replace).hash(&mut h);
                (search.case_sensitive, search.whole_word, search.regex).hash(&mut h);
            }
            ws.expanded.hash(&mut h);
            ws.build.is_some().hash(&mut h);
        }
        #[cfg(feature = "terminal")]
        if let Some(t) = editor.extension::<crate::terminal::Terminals>() {
            t.revision.hash(&mut h);
            t.active.hash(&mut h);
            for term in &t.list {
                term.title().hash(&mut h);
                term.exit_code().hash(&mut h);
            }
        }
        self.filter.hash(&mut h);
        self.rename_open.hash(&mut h);
        h.finish()
    }

    /// A hash of what the text areas draw: a change redraws the window.
    pub fn paint_key(&self, editor: &Editor) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.focus as u8).hash(&mut h);
        if let Some(ws) = editor.extension::<CodeWorkspace>() {
            ws.revision.hash(&mut h);
            if let Some(f) = ws.active_file() {
                f.document().version().hash(&mut h);
                for s in f.selections() {
                    (s.anchor, s.head).hash(&mut h);
                }
                let (line, left) = f.view().scroll_position();
                (line.to_bits(), left.to_bits()).hash(&mut h);
                f.view().size().map(f32::to_bits).hash(&mut h);
                f.view().preedit().hash(&mut h);
                f.view().folds().hidden().hash(&mut h);
            }
            ws.lsp.as_ref().map(|l| l.client.status()).hash(&mut h);
            ws.build_status.hash(&mut h);
        }
        #[cfg(feature = "terminal")]
        if let Some(t) = editor.extension::<crate::terminal::Terminals>() {
            for term in &t.list {
                term.revision().hash(&mut h);
            }
        }
        h.finish()
    }

    /// The size of the text in the code area: all but the status row.
    fn view_size(&self, rect: quasar_ui::Rect) -> [f32; 2] {
        [rect.width, (rect.height - self.cell.1).max(self.cell.1)]
    }

    pub(crate) fn clipboard_get(&self) -> Option<String> {
        self.clipboard.as_ref().and_then(|c| c.lock().ok()?.get())
    }

    pub(crate) fn clipboard_set(&self, text: String) {
        if let Some(c) = &self.clipboard
            && let Ok(mut c) = c.lock()
        {
            c.set(text);
        }
    }
}
