//! The workbench's **Code** and **Terminal** panels: their widgets (file
//! tabs, the file tree, search and problem lists, the find bar), keyboard
//! and pointer handling, and what their text areas draw ([`CellPaint`],
//! monospace cells the window draws with an embedded DejaVu Sans Mono).
//!
//! File-level operations (open, save, close, find, format, go to
//! definition) are editor actions, logged like every other action; typing
//! goes straight to the open file's buffer, as typing in a text field does.
use crate::ActionRequest;
use crate::Editor;
use crate::code::view::ViewCommand;
use crate::code::workspace::{CodeWorkspace, SidePane, workspace};
use crate::keys::KeyPress;
use quasar_document::{Motion, Pos, TextCommand, grapheme_width};
use quasar_lsp::Severity;
use quasar_syntax::Token;
use quasar_ui::{
    ActionId, Edges, LayoutItem, Length, NodeId, PanelLayout, StackDirection, TextStyle, Ui,
    UiEvent, UiText, UiValue, Vec2, Widget, WidgetColors,
};
use serde_json::json;
use std::path::PathBuf;
use std::time::{Duration, Instant};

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
    /// The side list's width last build (with the gap).
    side_width: f32,
    pub clipboard: Option<SharedClipboard>,
    /// Rects of the text areas last frame.
    code_rect: Option<quasar_ui::Rect>,
    term_rect: Option<quasar_ui::Rect>,
    /// Status shown in the workbench status line.
    pub status: Option<String>,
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
            side_width: SIDE_WIDTH + 3.0,
            clipboard: None,
            code_rect: None,
            term_rect: None,
            status: None,
        }
    }
}

fn hstack(gap: f32) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Horizontal,
            gap,
        },
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    }
}

fn vstack(gap: f32, padding: Edges) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap,
        },
        padding,
        clip: true,
        scrollable: false,
    }
}

fn button(text: &str, action: ActionId) -> Widget {
    Widget::Button {
        text: UiText::literal(text),
        action: Some(action),
    }
}

fn text_input(text: &str, placeholder: &str) -> Widget {
    Widget::TextInput {
        text: text.to_owned(),
        placeholder: UiText::literal(placeholder),
        cursor: text.chars().count(),
        anchor: text.chars().count(),
        max_len: 4096,
        password: false,
        action: None,
    }
}

fn w(text: &str) -> f32 {
    text.chars().count() as f32 * 8.0 + 18.0
}

fn req(name: &str, args: serde_json::Value) -> ActionRequest {
    ActionRequest::new(name, args)
}

/// Colours of the code area for an editor theme.
#[derive(Clone, Copy, Debug)]
pub struct CodeColors {
    pub background: [u8; 4],
    pub gutter: [u8; 4],
    pub line_number: [u8; 4],
    pub current_line: [u8; 4],
    pub selection: [u8; 4],
    pub cursor: [u8; 4],
    pub find: [u8; 4],
    pub bracket: [u8; 4],
    pub popup: [u8; 4],
    pub popup_selected: [u8; 4],
    pub status: [u8; 4],
    pub text: [u8; 4],
    pub dim: [u8; 4],
    pub error: [u8; 4],
    pub warning: [u8; 4],
    pub info: [u8; 4],
}

impl CodeColors {
    pub fn for_theme(name: &str) -> Self {
        if name == "light" {
            Self {
                background: [250, 250, 250, 255],
                gutter: [240, 240, 242, 255],
                line_number: [150, 154, 162, 255],
                current_line: [236, 238, 244, 255],
                selection: [184, 212, 250, 255],
                cursor: [30, 60, 140, 255],
                find: [250, 220, 130, 255],
                bracket: [200, 205, 215, 255],
                popup: [255, 255, 255, 255],
                popup_selected: [210, 225, 250, 255],
                status: [232, 234, 238, 255],
                text: [40, 44, 52, 255],
                dim: [120, 124, 132, 255],
                error: [210, 40, 40, 255],
                warning: [200, 140, 0, 255],
                info: [40, 120, 200, 255],
            }
        } else {
            let deep = name == "midnight";
            Self {
                background: if deep {
                    [14, 17, 26, 255]
                } else {
                    [30, 32, 38, 255]
                },
                gutter: if deep {
                    [18, 21, 32, 255]
                } else {
                    [34, 36, 43, 255]
                },
                line_number: [96, 102, 116, 255],
                current_line: if deep {
                    [24, 28, 42, 255]
                } else {
                    [40, 43, 51, 255]
                },
                selection: [52, 78, 120, 255],
                cursor: [230, 236, 248, 255],
                find: [110, 90, 30, 255],
                bracket: [72, 78, 92, 255],
                popup: [44, 47, 56, 255],
                popup_selected: [56, 84, 130, 255],
                status: if deep {
                    [20, 24, 36, 255]
                } else {
                    [38, 41, 49, 255]
                },
                text: [214, 219, 228, 255],
                dim: [130, 136, 150, 255],
                error: [240, 90, 90, 255],
                warning: [230, 180, 70, 255],
                info: [100, 170, 240, 255],
            }
        }
    }

    /// The colour of a token.
    pub fn token(&self, t: Token, light: bool) -> [u8; 4] {
        if light {
            return match t {
                Token::Keyword => [160, 30, 140, 255],
                Token::Type => [20, 110, 150, 255],
                Token::Function => [40, 80, 200, 255],
                Token::Macro => [140, 60, 200, 255],
                Token::String => [60, 130, 40, 255],
                Token::Escape => [200, 100, 20, 255],
                Token::Number | Token::Constant => [180, 90, 10, 255],
                Token::Comment => [130, 136, 146, 255],
                Token::DocComment => [90, 130, 100, 255],
                Token::Attribute => [140, 110, 20, 255],
                Token::Lifetime => [170, 60, 60, 255],
                Token::Property => [170, 40, 60, 255],
                Token::Heading => [40, 80, 200, 255],
                Token::Emphasis => [160, 30, 140, 255],
                Token::Tag => [170, 40, 60, 255],
                Token::Inserted => [40, 120, 50, 255],
                Token::Deleted => [180, 40, 40, 255],
                Token::Operator | Token::Punctuation => [80, 86, 96, 255],
                Token::Plain => self.text,
            };
        }
        match t {
            Token::Keyword => [198, 120, 221, 255],
            Token::Type => [229, 192, 123, 255],
            Token::Function => [97, 175, 239, 255],
            Token::Macro => [86, 182, 194, 255],
            Token::String => [152, 195, 121, 255],
            Token::Escape => [209, 154, 102, 255],
            Token::Number | Token::Constant => [209, 154, 102, 255],
            Token::Comment => [110, 118, 134, 255],
            Token::DocComment => [130, 160, 130, 255],
            Token::Attribute => [220, 200, 120, 255],
            Token::Lifetime => [224, 108, 117, 255],
            Token::Property => [224, 108, 117, 255],
            Token::Heading => [97, 175, 239, 255],
            Token::Emphasis => [198, 120, 221, 255],
            Token::Tag => [224, 108, 117, 255],
            Token::Inserted => [152, 195, 121, 255],
            Token::Deleted => [224, 108, 117, 255],
            Token::Operator => [171, 178, 191, 255],
            Token::Punctuation => [150, 156, 170, 255],
            Token::Plain => self.text,
        }
    }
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
                f.scroll_line.to_bits().hash(&mut h);
                f.scroll_col.to_bits().hash(&mut h);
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

    /// Builds a panel's widgets into `content`. `cmd` turns an action
    /// request into a button action.
    pub fn build(
        &mut self,
        ui: &mut Ui,
        content: NodeId,
        panel: &str,
        editor: &Editor,
        cmd: &mut dyn FnMut(ActionRequest) -> ActionId,
        row: f32,
    ) {
        match panel {
            CODE => self.build_code(ui, content, editor, cmd, row),
            TERMINAL => self.build_terminal(ui, content, editor, cmd, row),
            _ => {}
        }
        if let Some(field) = self.want_field.take()
            && let Some((node, _)) = self.parts.fields.iter().find(|(_, f)| *f == field)
        {
            ui.focus(Some(*node));
        } else if self.focus == KeyFocus::Code
            && let Some(n) = self.parts.code
        {
            ui.focus(Some(n));
        } else if self.focus == KeyFocus::Terminal
            && let Some(n) = self.parts.term
        {
            ui.focus(Some(n));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn field(
        &mut self,
        ui: &mut Ui,
        parent: NodeId,
        text: &str,
        placeholder: &str,
        width: Length,
        field: Field,
        row: f32,
    ) -> NodeId {
        let n = ui
            .add_child(
                parent,
                text_input(text, placeholder),
                LayoutItem::size(width, Length::Fixed(row)),
            )
            .expect("parent exists");
        self.parts.fields.push((n, field));
        n
    }

    fn build_code(
        &mut self,
        ui: &mut Ui,
        content: NodeId,
        editor: &Editor,
        cmd: &mut dyn FnMut(ActionRequest) -> ActionId,
        row: f32,
    ) {
        let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
        let add = |ui: &mut Ui, parent: NodeId, widget: Widget, item: LayoutItem| {
            ui.add_child(parent, widget, item).expect("parent exists")
        };
        let Some(ws) = editor.extension::<CodeWorkspace>() else {
            add(
                ui,
                content,
                Widget::Label {
                    text: UiText::literal("Code editor starting..."),
                    style: TextStyle::Dim,
                    wrap: Default::default(),
                    max_width: None,
                },
                line,
            );
            return;
        };
        let theme = ui.theme().clone();
        // Tabs and tools.
        let bar = add(ui, content, hstack(2.0), line);
        for (i, f) in ws.files.iter().enumerate() {
            let name = f
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let label = if f.is_dirty() {
                format!("{name} ●")
            } else {
                name
            };
            let a = cmd(req("code.panel", json!({"activate": i})));
            let b = add(
                ui,
                bar,
                button(&label, a),
                LayoutItem::size(Length::Fixed(w(&label)), Length::Fixed(row)),
            );
            if ws.active == Some(i) {
                let _ = ui.set_colors(
                    b,
                    Some(WidgetColors {
                        background: Some(theme.button_active),
                        ..WidgetColors::default()
                    }),
                );
            }
            let x = cmd(req("code.close", json!({"path": ws.relative(&f.path)})));
            add(
                ui,
                bar,
                button("×", x),
                LayoutItem::size(Length::Fixed(18.0), Length::Fixed(row)),
            );
        }
        add(
            ui,
            bar,
            Widget::Spacer,
            LayoutItem::size(Length::Fill, Length::Fixed(row)),
        );
        let (errors, warnings) = ws.error_count();
        let problems = format!("Problems {errors}/{warnings}");
        // Another program changed the file under unsaved edits.
        let choices = [
            ("Keep mine", req("code.save", json!({"force": true}))),
            ("Take the file's", req("code.reload", json!({}))),
        ];
        let conflict = ws.active_file().is_some_and(|f| f.conflict());
        for (text, request) in [
            (
                "Files",
                req(
                    "code.panel",
                    json!({"side": if ws.side == SidePane::Files { "hidden" } else { "files" }}),
                ),
            ),
            (
                "Search",
                req(
                    "code.panel",
                    json!({"side": if ws.side == SidePane::Search { "hidden" } else { "search" }}),
                ),
            ),
            (
                problems.as_str(),
                req(
                    "code.panel",
                    json!({"side": if ws.side == SidePane::Problems { "hidden" } else { "problems" }}),
                ),
            ),
            ("Check", req("build.check", json!({}))),
            ("Format", req("code.format", json!({}))),
            ("Save", req("code.save", json!({}))),
        ]
        .into_iter()
        .chain(choices.into_iter().filter(|_| conflict))
        {
            let a = cmd(request);
            let b = add(
                ui,
                bar,
                button(text, a),
                LayoutItem::size(Length::Fixed(w(text)), Length::Fixed(row)),
            );
            let on = matches!(
                (text, ws.side),
                ("Files", SidePane::Files) | ("Search", SidePane::Search)
            ) || text.starts_with("Problems") && ws.side == SidePane::Problems
                || text == "Check" && ws.build.is_some();
            if on {
                let _ = ui.set_colors(
                    b,
                    Some(WidgetColors {
                        background: Some(theme.button_active),
                        ..WidgetColors::default()
                    }),
                );
            }
        }
        // Side list and code area.
        let body = add(ui, content, hstack(3.0), LayoutItem::fill());
        if ws.side != SidePane::Hidden {
            // Search hits and problems are long lines: give them more room.
            let total = self.code_rect.map_or(900.0, |r| r.width) + self.side_width;
            let width = match ws.side {
                SidePane::Problems | SidePane::Search => (total * 0.42).clamp(SIDE_WIDTH, 620.0),
                _ => SIDE_WIDTH,
            };
            self.side_width = width + 3.0;
            let side = add(
                ui,
                body,
                vstack(3.0, Edges::ZERO),
                LayoutItem::size(Length::Fixed(width), Length::Fill),
            );
            let mut items = Vec::new();
            match ws.side {
                SidePane::Files => {
                    let filter = self.filter.clone();
                    self.field(
                        ui,
                        side,
                        &filter,
                        "go to file (Ctrl+P)",
                        Length::Fill,
                        Field::Filter,
                        row,
                    );
                    if filter.is_empty() {
                        for (path, depth, dir, open) in ws.tree() {
                            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                            let icon = match (dir, open) {
                                (true, true) => "▾ ",
                                (true, false) => "▸ ",
                                _ => "  ",
                            };
                            items.push(UiText::literal(format!(
                                "{}{icon}{name}",
                                "  ".repeat(depth)
                            )));
                            self.parts.rows.push(if dir {
                                SideRow::Folder(path)
                            } else {
                                SideRow::File(path)
                            });
                        }
                    } else {
                        let mut scored: Vec<(i64, String)> = ws
                            .all_files()
                            .into_iter()
                            .filter_map(|p| {
                                crate::code::workspace::fuzzy(
                                    &p.to_lowercase(),
                                    &filter.to_lowercase(),
                                )
                                .map(|s| (s, p))
                            })
                            .collect();
                        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                        for (_, p) in scored.into_iter().take(200) {
                            items.push(UiText::literal(p.clone()));
                            self.parts.rows.push(SideRow::File(p));
                        }
                    }
                }
                SidePane::Search => {
                    let q = ws.search.clone();
                    self.field(
                        ui,
                        side,
                        &q,
                        "search the project",
                        Length::Fill,
                        Field::Search,
                        row,
                    );
                    for hit in &ws.search_hits {
                        items.push(UiText::literal(format!(
                            "{}:{}  {}",
                            hit.path,
                            hit.line + 1,
                            hit.text
                        )));
                        self.parts.rows.push(SideRow::Hit {
                            path: hit.path.clone(),
                            line: hit.line,
                            col: hit.col,
                        });
                    }
                }
                SidePane::Problems => {
                    let status = if ws.build_status.is_empty() {
                        "Check runs cargo check".to_owned()
                    } else {
                        ws.build_status.clone()
                    };
                    add(
                        ui,
                        side,
                        Widget::Label {
                            text: UiText::literal(status),
                            style: TextStyle::Small,
                            wrap: Default::default(),
                            max_width: None,
                        },
                        line,
                    );
                    for p in &ws.problems {
                        let mark = match p.diagnostic.severity {
                            Severity::Error => "✗",
                            Severity::Warning => "⚠",
                            _ => "·",
                        };
                        let first = p.diagnostic.message.lines().next().unwrap_or("");
                        let file = ws.relative(&p.path);
                        let file = file.rsplit('/').next().unwrap_or(&file).to_owned();
                        items.push(UiText::literal(format!(
                            "{mark} {first}  ({file}:{})",
                            p.diagnostic.start.line + 1
                        )));
                        self.parts.rows.push(SideRow::Problem {
                            path: p.path.clone(),
                            line: p.diagnostic.start.line,
                            col: p.diagnostic.start.col,
                        });
                    }
                }
                SidePane::Hidden => {}
            }
            let n = items.len();
            self.parts.side = Some(add(
                ui,
                side,
                Widget::List {
                    items,
                    selected: n,
                    scroll: 0,
                    action: None,
                },
                LayoutItem::fill(),
            ));
        }
        if ws.side == SidePane::Hidden {
            self.side_width = 0.0;
        }
        let main = add(ui, body, vstack(2.0, Edges::ZERO), LayoutItem::fill());
        self.parts.code = Some(add(
            ui,
            main,
            Widget::Custom {
                kind: CODE_KIND,
                size: Vec2::new(64.0, 64.0),
                focusable: true,
            },
            LayoutItem::fill(),
        ));
        // Find, go to line and rename bars.
        if let Some(f) = ws.active_file() {
            if ws.find_open {
                let bar = add(ui, main, hstack(3.0), line);
                let q = f.find.search.query.clone();
                self.field(ui, bar, &q, "find", Length::Fixed(220.0), Field::Find, row);
                let n = f.find_matches().map_or(0, |m| m.len());
                let count = format!("{n} found");
                add(
                    ui,
                    bar,
                    Widget::Label {
                        text: UiText::literal(count.clone()),
                        style: TextStyle::Small,
                        wrap: Default::default(),
                        max_width: None,
                    },
                    LayoutItem::size(Length::Fixed(w(&count)), Length::Fixed(row)),
                );
                let path = ws.relative(&f.path);
                for (text, request) in [
                    (
                        "▲",
                        req(
                            "code.find",
                            json!({"path": path, "query": q, "backward": true, "case_sensitive": f.find.search.case_sensitive, "whole_word": f.find.search.whole_word}),
                        ),
                    ),
                    (
                        "▼",
                        req(
                            "code.find",
                            json!({"path": path, "query": q, "case_sensitive": f.find.search.case_sensitive, "whole_word": f.find.search.whole_word}),
                        ),
                    ),
                ] {
                    let a = cmd(request);
                    add(
                        ui,
                        bar,
                        button(text, a),
                        LayoutItem::size(Length::Fixed(24.0), Length::Fixed(row)),
                    );
                }
                if f.replacing {
                    let r = f.find.replace.clone();
                    self.field(
                        ui,
                        bar,
                        &r,
                        "replace",
                        Length::Fixed(180.0),
                        Field::Replace,
                        row,
                    );
                    for (text, all) in [("Replace", false), ("All", true)] {
                        let a = cmd(req(
                            "code.find",
                            json!({"path": path, "query": q, "replace": r, "all": all, "case_sensitive": f.find.search.case_sensitive, "whole_word": f.find.search.whole_word}),
                        ));
                        add(
                            ui,
                            bar,
                            button(text, a),
                            LayoutItem::size(Length::Fixed(w(text)), Length::Fixed(row)),
                        );
                    }
                }
                let a = cmd(req("code.panel", json!({"find": false})));
                add(
                    ui,
                    bar,
                    Widget::Spacer,
                    LayoutItem::size(Length::Fill, Length::Fixed(row)),
                );
                add(
                    ui,
                    bar,
                    button("×", a),
                    LayoutItem::size(Length::Fixed(22.0), Length::Fixed(row)),
                );
            }
            if ws.goto_open {
                let bar = add(ui, main, hstack(3.0), line);
                self.field(
                    ui,
                    bar,
                    "",
                    "go to line",
                    Length::Fixed(160.0),
                    Field::GoTo,
                    row,
                );
            }
            if self.rename_open {
                let bar = add(ui, main, hstack(3.0), line);
                let word = quasar_document::word_at(f.document(), f.primary().head);
                let current = f.document().slice(word);
                self.field(
                    ui,
                    bar,
                    &current,
                    "new name",
                    Length::Fixed(220.0),
                    Field::Rename,
                    row,
                );
                add(
                    ui,
                    bar,
                    Widget::Label {
                        text: UiText::literal("Enter renames everywhere"),
                        style: TextStyle::Small,
                        wrap: Default::default(),
                        max_width: None,
                    },
                    LayoutItem::size(Length::Fill, Length::Fixed(row)),
                );
            }
        }
    }

    #[allow(unused_variables)]
    fn build_terminal(
        &mut self,
        ui: &mut Ui,
        content: NodeId,
        editor: &Editor,
        cmd: &mut dyn FnMut(ActionRequest) -> ActionId,
        row: f32,
    ) {
        let add = |ui: &mut Ui, parent: NodeId, widget: Widget, item: LayoutItem| {
            ui.add_child(parent, widget, item).expect("parent exists")
        };
        let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
        #[cfg(not(feature = "terminal"))]
        {
            add(
                ui,
                content,
                Widget::Label {
                    text: UiText::literal("This editor was built without the terminal feature."),
                    style: TextStyle::Dim,
                    wrap: Default::default(),
                    max_width: None,
                },
                line,
            );
        }
        #[cfg(feature = "terminal")]
        {
            let theme = ui.theme().clone();
            let bar = add(ui, content, hstack(2.0), line);
            if let Some(terms) = editor.extension::<crate::terminal::Terminals>() {
                for (i, t) in terms.list.iter().enumerate() {
                    let mut title = t.title();
                    if title.chars().count() > 28 {
                        let tail: Vec<char> = title.chars().rev().take(27).collect();
                        title = format!("…{}", tail.into_iter().rev().collect::<String>());
                    }
                    let mut label = format!("{}: {title}", i + 1);
                    if t.exit_code().is_some() {
                        label.push_str(" (exited)");
                    }
                    let a = cmd(req("terminal.select", json!({"id": i})));
                    let b = add(
                        ui,
                        bar,
                        button(&label, a),
                        LayoutItem::size(Length::Fixed(w(&label)), Length::Fixed(row)),
                    );
                    if terms.active == i {
                        let _ = ui.set_colors(
                            b,
                            Some(WidgetColors {
                                background: Some(theme.button_active),
                                ..WidgetColors::default()
                            }),
                        );
                    }
                    let x = cmd(req("terminal.close", json!({"id": i})));
                    add(
                        ui,
                        bar,
                        button("×", x),
                        LayoutItem::size(Length::Fixed(18.0), Length::Fixed(row)),
                    );
                }
            }
            let a = cmd(req("terminal.new", json!({})));
            add(
                ui,
                bar,
                button("+ Terminal", a),
                LayoutItem::size(Length::Fixed(w("+ Terminal")), Length::Fixed(row)),
            );
            add(
                ui,
                bar,
                Widget::Spacer,
                LayoutItem::size(Length::Fill, Length::Fixed(row)),
            );
            self.parts.term = Some(add(
                ui,
                content,
                Widget::Custom {
                    kind: TERM_KIND,
                    size: Vec2::new(64.0, 64.0),
                    focusable: true,
                },
                LayoutItem::fill(),
            ));
        }
    }

    /// Handles a widget event of the panels. Returns whether it was theirs.
    /// `perform` runs an action request as the workbench does.
    pub fn handle(
        &mut self,
        editor: &mut Editor,
        event: &UiEvent,
        perform: &mut dyn FnMut(&mut Editor, ActionRequest),
    ) -> bool {
        let field = |id: &NodeId| {
            self.parts
                .fields
                .iter()
                .find(|(n, _)| n == id)
                .map(|(_, f)| *f)
        };
        match event {
            UiEvent::Changed {
                id,
                value: UiValue::UInt(row),
            } if Some(*id) == self.parts.side => {
                let Some(r) = self.parts.rows.get(*row as usize).cloned() else {
                    return true;
                };
                match r {
                    SideRow::Folder(p) => {
                        perform(editor, req("code.panel", json!({"toggle_folder": p})))
                    }
                    SideRow::File(p) => {
                        perform(editor, req("code.open", json!({"path": p})));
                        self.focus = KeyFocus::Code;
                    }
                    SideRow::Hit { path, line, col } => {
                        perform(
                            editor,
                            req(
                                "code.open",
                                json!({"path": path, "line": line + 1, "col": col + 1}),
                            ),
                        );
                        self.focus = KeyFocus::Code;
                    }
                    SideRow::Problem { path, line, col } => {
                        let rel = workspace(editor).relative(&path);
                        perform(
                            editor,
                            req(
                                "code.open",
                                json!({"path": rel, "line": line + 1, "col": col + 1}),
                            ),
                        );
                        self.focus = KeyFocus::Code;
                    }
                }
                true
            }
            UiEvent::TextChanged { id, text } => match field(id) {
                Some(Field::Find) => {
                    let ws = workspace(editor);
                    if let Some(f) = ws.active_file_mut() {
                        f.find.search.query = text.clone();
                        f.find_here();
                    }
                    ws.touch();
                    true
                }
                Some(Field::Replace) => {
                    if let Some(f) = workspace(editor).active_file_mut() {
                        f.find.replace = text.clone();
                    }
                    true
                }
                Some(Field::Filter) => {
                    self.filter = text.clone();
                    self.want_field = Some(Field::Filter);
                    true
                }
                Some(_) => true,
                None => false,
            },
            UiEvent::Submitted { id, text } => match field(id) {
                Some(Field::Find) => {
                    let path = {
                        let ws = workspace(editor);
                        ws.active_file()
                            .map(|f| f.path.clone())
                            .map(|p| ws.relative(&p))
                    };
                    if let Some(path) = path {
                        let f = workspace(editor).active_file().expect("active");
                        let args = json!({"path": path, "query": text, "case_sensitive": f.find.search.case_sensitive, "whole_word": f.find.search.whole_word});
                        perform(editor, req("code.find", args));
                    }
                    self.want_field = Some(Field::Find);
                    true
                }
                Some(Field::Replace) => {
                    let ws = workspace(editor);
                    if let Some(f) = ws.active_file() {
                        let args = json!({"path": ws.relative(&f.path), "query": f.find.search.query, "replace": text});
                        perform(editor, req("code.find", args));
                    }
                    self.want_field = Some(Field::Replace);
                    true
                }
                Some(Field::GoTo) => {
                    if let Ok(n) = text.trim().parse::<usize>() {
                        let ws = workspace(editor);
                        if let Some(i) = ws.active {
                            ws.edit(i, TextCommand::GoToLine { line: n });
                        }
                        ws.goto_open = false;
                        ws.touch();
                    }
                    self.focus = KeyFocus::Code;
                    true
                }
                Some(Field::Search) => {
                    perform(editor, req("code.search", json!({"query": text})));
                    self.want_field = Some(Field::Search);
                    true
                }
                Some(Field::Filter) => {
                    let mut scored: Vec<(i64, String)> = workspace(editor)
                        .all_files()
                        .into_iter()
                        .filter_map(|p| {
                            crate::code::workspace::fuzzy(&p.to_lowercase(), &text.to_lowercase())
                                .map(|s| (s, p))
                        })
                        .collect();
                    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                    if let Some((_, p)) = scored.into_iter().next() {
                        perform(editor, req("code.open", json!({"path": p})));
                        self.filter.clear();
                        self.focus = KeyFocus::Code;
                    }
                    true
                }
                Some(Field::Rename) => {
                    self.rename_open = false;
                    perform(editor, req("code.rename", json!({"name": text})));
                    self.focus = KeyFocus::Code;
                    true
                }
                None => false,
            },
            UiEvent::PointerPressed { id, .. } => {
                // A press anywhere else takes the keyboard away.
                if Some(*id) == self.parts.code {
                    self.focus = KeyFocus::Code;
                } else if Some(*id) == self.parts.term {
                    self.focus = KeyFocus::Terminal;
                } else {
                    self.focus = KeyFocus::None;
                }
                false
            }
            _ => false,
        }
    }

    /// Takes the keyboard when the pointer pressed outside the text areas
    /// (on widgets that do not report presses).
    pub fn pointer_pressed_at(&mut self, p: Vec2) {
        let inside = |r: Option<quasar_ui::Rect>| r.is_some_and(|r| r.contains(p));
        self.focus = if inside(self.code_rect) {
            KeyFocus::Code
        } else if inside(self.term_rect) {
            KeyFocus::Terminal
        } else {
            KeyFocus::None
        };
    }

    /// Code-area coordinates of a window point: (line, col).
    fn code_cell(&self, editor: &mut Editor, p: Vec2) -> Option<(usize, usize)> {
        let rect = self.code_rect?;
        let (cw, ch) = self.cell;
        let ws = workspace(editor);
        let f = ws.active_file()?;
        let gutter = gutter_cols(f.document().line_count()) as f32 * cw;
        let line = (f.scroll_line.floor() + ((p.y - rect.y) / ch).floor()).max(0.0) as usize;
        let line = line.min(f.document().line_count() - 1);
        let x = ((p.x - rect.x - gutter) / cw + f.scroll_col)
            .round()
            .max(0.0) as usize;
        Some((line, f.col_at(line, x)))
    }

    #[cfg(feature = "terminal")]
    fn term_cell(&self, p: Vec2) -> Option<(usize, f32)> {
        let rect = self.term_rect?;
        let (cw, ch) = self.cell;
        Some((
            ((p.y - rect.y - 4.0) / ch).floor().max(0.0) as usize,
            ((p.x - rect.x - 6.0) / cw).max(0.0),
        ))
    }

    /// Pointer input in the text areas (from the frame's events).
    pub fn pointer(&mut self, editor: &mut Editor, ui: &Ui, events: &[UiEvent]) {
        #[cfg(feature = "terminal")]
        use quasar_terminal::{Pointer, PointerKind};
        use quasar_ui::viewport::{ViewportEvent, viewport_events};
        if let Some(node) = self.parts.code {
            let origin = node_rect(ui, node)
                .map(|r| Vec2::new(r.x, r.y))
                .unwrap_or(Vec2::ZERO);
            for e in viewport_events(events, node) {
                match e {
                    ViewportEvent::Pressed {
                        button: quasar_ui::PointerButton::Primary,
                        position,
                        modifiers,
                        clicks,
                    } => {
                        self.focus = KeyFocus::Code;
                        let p = origin + position;
                        let Some((line, col)) = self.code_cell(editor, p) else {
                            continue;
                        };
                        let ws = workspace(editor);
                        ws.completion = None;
                        ws.hover = None;
                        if let Some(i) = ws.active {
                            ws.edit(
                                i,
                                TextCommand::Click {
                                    line,
                                    col,
                                    clicks,
                                    extend: modifiers.shift,
                                    add: modifiers.alt,
                                },
                            );
                            if (modifiers.control || modifiers.super_key) && clicks == 1 {
                                crate::code::lsp::ensure(ws);
                                if let Some(lsp) = ws.lsp.as_mut() {
                                    lsp.definition(&ws.files[i]);
                                }
                            }
                        }
                    }
                    ViewportEvent::Dragged {
                        button: quasar_ui::PointerButton::Primary,
                        position,
                        ..
                    } => {
                        let p = origin + position;
                        // Dragging past the edge scrolls.
                        let Some((line, col)) = self.code_cell(editor, p) else {
                            continue;
                        };
                        let ws = workspace(editor);
                        if let Some(i) = ws.active {
                            ws.edit(i, TextCommand::Drag { line, col });
                        }
                    }
                    ViewportEvent::Scrolled {
                        delta, modifiers, ..
                    } => {
                        let ws = workspace(editor);
                        if let Some(i) = ws.active {
                            let (lines, cols) = if modifiers.shift {
                                (0.0, -delta.y * 6.0)
                            } else {
                                (-delta.y * 3.0, -delta.x * 6.0)
                            };
                            ws.files[i].run(ViewCommand::Scroll { lines, cols });
                            ws.hover = None;
                            ws.touch();
                        }
                    }
                    _ => {}
                }
            }
        }
        #[cfg(feature = "terminal")]
        if let Some(node) = self.parts.term {
            let origin = node_rect(ui, node)
                .map(|r| Vec2::new(r.x, r.y))
                .unwrap_or(Vec2::ZERO);
            for e in viewport_events(events, node) {
                let (position, modifiers, button, kind) = match e {
                    ViewportEvent::Pressed {
                        button,
                        position,
                        modifiers,
                        ..
                    } => (position, modifiers, button, PointerKind::Press),
                    ViewportEvent::Dragged {
                        button,
                        position,
                        modifiers,
                        ..
                    } => (position, modifiers, button, PointerKind::Drag),
                    ViewportEvent::Released {
                        button,
                        position,
                        modifiers,
                    } => (position, modifiers, button, PointerKind::Release),
                    ViewportEvent::Scrolled {
                        delta,
                        position,
                        modifiers,
                    } => (
                        position,
                        modifiers,
                        quasar_ui::PointerButton::Primary,
                        if delta.y > 0.0 {
                            PointerKind::WheelUp
                        } else {
                            PointerKind::WheelDown
                        },
                    ),
                };
                let Some((line, col)) = self.term_cell(origin + position) else {
                    continue;
                };
                let Some(t) = crate::terminal::terminals(editor).active_mut() else {
                    break;
                };
                if kind == PointerKind::Press {
                    self.focus = KeyFocus::Terminal;
                }
                // A program that asked for the mouse gets it, unless Shift
                // is held or a selection is being made.
                let event = Pointer {
                    kind,
                    button: match button {
                        quasar_ui::PointerButton::Secondary => 2,
                        quasar_ui::PointerButton::Middle => 1,
                        _ => 0,
                    },
                    line,
                    col: col as usize,
                    ctrl: modifiers.control,
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                };
                if !t.is_selecting() && t.pointer(event).unwrap_or(false) {
                    continue;
                }
                match e {
                    ViewportEvent::Pressed {
                        button: quasar_ui::PointerButton::Primary,
                        clicks,
                        ..
                    } => t.select_start(line, col, clicks),
                    ViewportEvent::Pressed {
                        button: quasar_ui::PointerButton::Middle,
                        ..
                    } => {
                        if let Some(text) = self.clipboard_get() {
                            self.report(t.paste(&text));
                        }
                    }
                    ViewportEvent::Dragged { .. } => t.select_to(line, col),
                    ViewportEvent::Released { .. } if t.is_selecting() => {
                        t.select_end();
                        if let Some(text) = t.selected_text() {
                            // Copy on select, as terminals do.
                            self.clipboard_set(text);
                        }
                    }
                    ViewportEvent::Scrolled { delta, .. } => {
                        t.scroll((delta.y * 3.0).round() as i32);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Shows why something could not be sent to a terminal.
    #[cfg(feature = "terminal")]
    fn report<T>(&mut self, sent: std::io::Result<T>) {
        if let Err(e) = sent {
            self.status = Some(e.to_string());
        }
    }

    fn clipboard_get(&self) -> Option<String> {
        self.clipboard.as_ref().and_then(|c| c.lock().ok()?.get())
    }

    fn clipboard_set(&self, text: String) {
        if let Some(c) = &self.clipboard
            && let Ok(mut c) = c.lock()
        {
            c.set(text);
        }
    }

    /// Per-frame upkeep: sizes, background work, hover after the pointer
    /// rests. `code`/`term` are the text areas' rects this frame.
    pub fn update(&mut self, editor: &mut Editor, ui: &Ui, pointer: Option<Vec2>) {
        self.code_rect = self.parts.code.and_then(|n| node_rect(ui, n));
        self.term_rect = self.parts.term.and_then(|n| node_rect(ui, n));
        let (cw, ch) = self.cell;
        let ws = workspace(editor);
        ws.poll();
        if !ws.files.is_empty() {
            crate::code::lsp::ensure(ws);
        }
        if let Some(rect) = self.code_rect
            && let Some(f) = ws.active_file_mut()
        {
            let gutter = gutter_cols(f.document().line_count()) as f32 * cw;
            let lines = ((rect.height / ch).floor() as usize).saturating_sub(1);
            let cols = ((rect.width - gutter) / cw).floor() as usize;
            f.set_view(lines.max(1), cols.max(4));
        }
        // Hover after the pointer rests on code for 0.6 s (in the window
        // that shows the code: another window leaves it alone).
        match (pointer, self.code_rect) {
            (_, None) => {}
            (Some(p), Some(r)) if r.contains(p) && self.focus != KeyFocus::Terminal => {
                let key = [p.x, p.y];
                match &mut self.rest {
                    Some((at, since, asked)) if *at == key => {
                        if !*asked && since.elapsed() > Duration::from_millis(600) {
                            *asked = true;
                            if let Some((line, col)) = self.code_cell(editor, p) {
                                let ws = workspace(editor);
                                let at = Pos::new(line, col);
                                // Over an error or warning, show its message
                                // (what the person wants to read there).
                                let problem = ws.active.and_then(|i| {
                                    let f = &ws.files[i];
                                    (col < f.document().line_len(line).max(1))
                                        .then(|| diagnostics_at(&f.diagnostics, at))
                                        .flatten()
                                });
                                if ws.completion_shown() > 0 {
                                } else if let Some(text) = problem {
                                    ws.hover = Some(crate::code::workspace::HoverInfo { at, text });
                                    ws.touch();
                                    self.pointer_hover = true;
                                } else if let (Some(i), Some(lsp)) = (ws.active, ws.lsp.as_mut()) {
                                    let file = &ws.files[i];
                                    // Only over words, not past the line's end.
                                    if col < file.document().line_len(line) {
                                        lsp.hover(file, at);
                                        self.pointer_hover = true;
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        self.rest = Some((key, Instant::now(), false));
                        let ws = workspace(editor);
                        if ws.hover.take().is_some() {
                            ws.touch();
                        }
                    }
                }
            }
            _ => {
                self.rest = None;
                // A hover the pointer asked for goes when the pointer leaves.
                if self.pointer_hover {
                    self.pointer_hover = false;
                    let ws = workspace(editor);
                    if ws.hover.take().is_some() {
                        ws.touch();
                    }
                }
            }
        }
        #[cfg(feature = "terminal")]
        {
            let terms = crate::terminal::terminals(editor);
            terms.poll();
            if let Some(rect) = self.term_rect
                && let Some(t) = terms.active_mut()
            {
                let cols = ((rect.width - 12.0) / cw).floor().max(10.0) as usize;
                let lines = ((rect.height - 8.0) / ch).floor().max(3.0) as usize;
                t.resize(cols, lines);
            }
            // The panel opens a shell the first time it is shown.
            if self.parts.term.is_some() && terms.list.is_empty() {
                let root = editor
                    .project_root()
                    .map(std::path::Path::to_path_buf)
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_default();
                let terms = crate::terminal::terminals(editor);
                if let Err(e) = terms.open(&root, Vec::new()) {
                    self.status = Some(e);
                }
            }
        }
    }

    /// Whether a workbench shortcut should still run while a panel has the
    /// keyboard.
    pub fn allows_shortcut(&self, chord: &str) -> bool {
        match self.focus {
            KeyFocus::None => true,
            _ => matches!(chord, "ctrl+shift+p" | "f1" | "f5" | "f6" | "f7" | "f8"),
        }
    }

    /// Keys for the panel that has the keyboard. Returns whether they were
    /// taken.
    pub fn keys(
        &mut self,
        editor: &mut Editor,
        keys: &[KeyPress],
        perform: &mut dyn FnMut(&mut Editor, ActionRequest),
    ) -> bool {
        match self.focus {
            KeyFocus::None => false,
            KeyFocus::Code => {
                for k in keys {
                    self.code_key(editor, k, perform);
                }
                !keys.is_empty()
            }
            KeyFocus::Terminal => {
                #[cfg(feature = "terminal")]
                for k in keys {
                    self.term_key(editor, k, perform);
                }
                !keys.is_empty()
            }
        }
    }

    #[cfg(feature = "terminal")]
    fn term_key(
        &mut self,
        editor: &mut Editor,
        k: &KeyPress,
        perform: &mut dyn FnMut(&mut Editor, ActionRequest),
    ) {
        let chord = k.chord();
        let terms = crate::terminal::terminals(editor);
        match chord.as_str() {
            "ctrl+shift+c" => {
                if let Some(text) = terms.active().and_then(|t| t.selected_text()) {
                    self.clipboard_set(text);
                }
            }
            "ctrl+shift+v" | "shift+insert" => {
                if let (Some(text), Some(t)) = (self.clipboard_get(), terms.active_mut()) {
                    self.report(t.paste(&text));
                }
            }
            "ctrl+shift+t" => perform(editor, req("terminal.new", json!({}))),
            "shift+pageup" => {
                if let Some(t) = terms.active_mut() {
                    let n = t.size().1 as i32 - 1;
                    t.scroll(n);
                }
            }
            "shift+pagedown" => {
                if let Some(t) = terms.active_mut() {
                    let n = t.size().1 as i32 - 1;
                    t.scroll(-n);
                }
            }
            _ => {
                if let Some(t) = terms.active_mut() {
                    self.report(t.key(&crate::terminal::key(k)));
                }
            }
        }
    }

    fn code_key(
        &mut self,
        editor: &mut Editor,
        k: &KeyPress,
        perform: &mut dyn FnMut(&mut Editor, ActionRequest),
    ) {
        let chord = k.chord();
        let ws = workspace(editor);
        let Some(i) = ws.active else {
            if chord == "ctrl+p" {
                ws.side = SidePane::Files;
                self.want_field = Some(Field::Filter);
                ws.touch();
            }
            return;
        };
        // The completion popup takes navigation keys (only while it shows:
        // a list the cursor has left must not swallow Enter).
        if ws.completion.is_some() && ws.completion_shown() == 0 {
            ws.completion = None;
        }
        if let Some(c) = &ws.completion {
            let typed = {
                let f = &ws.files[i];
                f.document().slice(c.start..f.primary().head)
            };
            let n = c.filtered(&typed).len();
            match chord.as_str() {
                "up" => {
                    let c = ws.completion.as_mut().expect("open");
                    c.selected = (c.selected + n.max(1) - 1) % n.max(1);
                    ws.touch();
                    return;
                }
                "down" => {
                    let c = ws.completion.as_mut().expect("open");
                    c.selected = (c.selected + 1) % n.max(1);
                    ws.touch();
                    return;
                }
                "enter" | "tab" => {
                    let item = c
                        .filtered(&typed)
                        .get(c.selected.min(n.saturating_sub(1)))
                        .map(|i| (*i).clone());
                    let start = c.start;
                    ws.completion = None;
                    if let Some(item) = item {
                        crate::code::lsp::accept(ws, i, &item, start);
                    }
                    return;
                }
                "escape" => {
                    ws.completion = None;
                    ws.touch();
                    return;
                }
                _ => {}
            }
        }
        let typed_text = (!k.ctrl && !(k.alt && k.key.chars().count() == 1))
            .then(|| match (k.key.as_str(), &k.text) {
                ("space", _) => Some(" ".to_owned()),
                (_, Some(t)) if !t.is_empty() && !t.chars().all(char::is_control) => {
                    Some(t.clone())
                }
                _ => None,
            })
            .flatten();
        if let Some(text) = typed_text {
            ws.edit(i, TextCommand::Type { text: text.clone() });
            // Completion: refilter while open; ask after `.`, `::` or the
            // second letter of a word.
            let f = &ws.files[i];
            let head = f.primary().head;
            let (_, word) = f.typed_word();
            let after_path = f.document().slice(head.saturating_sub(2)..head) == "::";
            if let Some(c) = &ws.completion {
                if head < c.start || !text.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    ws.completion = None;
                } else {
                    let c = ws.completion.as_mut().expect("open");
                    c.selected = 0;
                }
            }
            if ws.completion.is_none()
                && f.selections().len() == 1
                && (text == "."
                    || after_path
                    || (word.chars().count() == 2
                        && text.chars().all(|c| c.is_alphanumeric() || c == '_')))
                && let Some(lsp) = ws.lsp.as_mut()
            {
                lsp.complete(&ws.files[i]);
            }
            return;
        }
        let cmd = |c: TextCommand| Some(c);
        let mv = |motion: Motion| {
            Some(TextCommand::Move {
                motion,
                select: k.shift,
            })
        };
        let command = match chord.as_str() {
            "enter" | "shift+enter" => cmd(TextCommand::Newline),
            "backspace" | "shift+backspace" => cmd(TextCommand::Backspace),
            "ctrl+backspace" => cmd(TextCommand::DeleteWordLeft),
            "delete" => cmd(TextCommand::Delete),
            "ctrl+delete" => cmd(TextCommand::DeleteWordRight),
            "tab" => cmd(TextCommand::Indent),
            "shift+tab" => cmd(TextCommand::Outdent),
            "left" | "shift+left" => mv(Motion::Left),
            "right" | "shift+right" => mv(Motion::Right),
            "up" | "shift+up" => mv(Motion::Up),
            "down" | "shift+down" => mv(Motion::Down),
            "ctrl+left" | "ctrl+shift+left" => mv(Motion::WordLeft),
            "ctrl+right" | "ctrl+shift+right" => mv(Motion::WordRight),
            "home" | "shift+home" => mv(Motion::LineStart),
            "end" | "shift+end" => mv(Motion::LineEnd),
            "ctrl+home" | "ctrl+shift+home" => mv(Motion::DocStart),
            "ctrl+end" | "ctrl+shift+end" => mv(Motion::DocEnd),
            "pageup" | "shift+pageup" => mv(Motion::PageUp),
            "pagedown" | "shift+pagedown" => mv(Motion::PageDown),
            "ctrl+shift+\\" | "ctrl+m" => mv(Motion::MatchingBracket),
            "alt+up" => cmd(TextCommand::MoveLines { down: false }),
            "alt+down" => cmd(TextCommand::MoveLines { down: true }),
            "ctrl+alt+up" => cmd(TextCommand::AddCursor { down: false }),
            "ctrl+alt+down" => cmd(TextCommand::AddCursor { down: true }),
            "ctrl+a" => cmd(TextCommand::SelectAll),
            "ctrl+l" => cmd(TextCommand::SelectLine),
            "ctrl+d" => cmd(TextCommand::AddNextOccurrence),
            "ctrl+/" | "ctrl+shift+/" => cmd(TextCommand::ToggleComment),
            "ctrl+shift+d" | "alt+shift+down" => cmd(TextCommand::DuplicateLines),
            "ctrl+shift+k" => cmd(TextCommand::DeleteLines),
            "ctrl+z" => cmd(TextCommand::Undo),
            "ctrl+shift+z" | "ctrl+y" => cmd(TextCommand::Redo),
            "escape" => {
                ws.hover = None;
                ws.find_open = false;
                ws.goto_open = false;
                self.rename_open = false;
                cmd(TextCommand::Collapse)
            }
            _ => None,
        };
        if let Some(c) = command {
            ws.edit(i, c);
            if ws.completion.is_some() && matches!(chord.as_str(), "backspace" | "left" | "right") {
                let f = &ws.files[i];
                if ws
                    .completion
                    .as_ref()
                    .is_some_and(|c| f.primary().head < c.start)
                {
                    ws.completion = None;
                }
            }
            return;
        }
        let path = ws.relative(&ws.files[i].path);
        match chord.as_str() {
            "ctrl+c" => {
                let text = ws.files[i].copy_text();
                self.clipboard_set(text);
            }
            "ctrl+x" => {
                let text = ws.files[i].cut();
                ws.sync_lsp(i);
                ws.touch();
                self.clipboard_set(text);
            }
            "ctrl+v" => {
                if let Some(text) = self.clipboard_get() {
                    let ws = workspace(editor);
                    ws.files[i].paste(&text);
                    ws.sync_lsp(i);
                    ws.touch();
                }
            }
            "ctrl+s" => perform(editor, req("code.save", json!({"path": path}))),
            "ctrl+shift+s" => perform(editor, req("code.save", json!({"all": true}))),
            "ctrl+w" => perform(editor, req("code.close", json!({"path": path}))),
            "ctrl+tab" | "ctrl+pagedown" => {
                let n = ws.files.len();
                perform(editor, req("code.panel", json!({"activate": (i + 1) % n})));
            }
            "ctrl+shift+tab" | "ctrl+pageup" => {
                let n = ws.files.len();
                perform(
                    editor,
                    req("code.panel", json!({"activate": (i + n - 1) % n})),
                );
            }
            "ctrl+f" | "ctrl+h" => {
                let sel = ws.files[i].selected_text();
                if !sel.is_empty() && !sel.contains('\n') {
                    ws.files[i].find.search.query = sel;
                }
                perform(
                    editor,
                    req(
                        "code.panel",
                        json!({"find": true, "replace": chord == "ctrl+h"}),
                    ),
                );
                self.want_field = Some(Field::Find);
            }
            "f3" | "shift+f3" => {
                let f = &ws.files[i];
                let args = json!({"path": path, "query": f.find.search.query, "backward": k.shift, "case_sensitive": f.find.search.case_sensitive, "whole_word": f.find.search.whole_word});
                if !f.find.search.query.is_empty() {
                    perform(editor, req("code.find", args));
                }
            }
            "ctrl+g" => {
                perform(editor, req("code.panel", json!({"goto": true})));
                self.want_field = Some(Field::GoTo);
            }
            "ctrl+p" => {
                perform(editor, req("code.panel", json!({"side": "files"})));
                self.want_field = Some(Field::Filter);
            }
            "ctrl+shift+f" => {
                let sel = ws.files[i].selected_text();
                if !sel.is_empty() && !sel.contains('\n') {
                    perform(editor, req("code.search", json!({"query": sel})));
                } else {
                    perform(editor, req("code.panel", json!({"side": "search"})));
                }
                self.want_field = Some(Field::Search);
            }
            "ctrl+space" => {
                crate::code::lsp::ensure(ws);
                match ws.lsp.as_mut() {
                    Some(lsp) => lsp.complete(&ws.files[i]),
                    None => self.status = Some(ws.lsp_status.clone()),
                }
            }
            "ctrl+k" => {
                self.pointer_hover = false;
                let file = &ws.files[i];
                if let Some(text) = diagnostics_at(&file.diagnostics, file.cursor()) {
                    ws.hover = Some(crate::code::workspace::HoverInfo {
                        at: file.cursor(),
                        text,
                    });
                    ws.touch();
                    return;
                }
                if let Some(lsp) = ws.lsp.as_mut() {
                    lsp.hover(file, file.cursor());
                }
            }
            "f12" => perform(editor, req("code.definition", json!({"wait": false}))),
            "shift+f12" => {
                if let Some(lsp) = ws.lsp.as_mut() {
                    lsp.references(&ws.files[i]);
                }
            }
            "f2" => {
                self.rename_open = true;
                self.want_field = Some(Field::Rename);
                ws.touch();
            }
            "ctrl+shift+i" | "alt+shift+f" => {
                perform(editor, req("code.format", json!({"path": path})))
            }
            "ctrl+b" => perform(editor, req("build.check", json!({}))),
            _ => {}
        }
    }

    /// What the code area draws.
    pub fn paint_code(&self, editor: &Editor, rect: quasar_ui::Rect) -> Vec<CellPaint> {
        let theme = editor.state().theme.as_str();
        let c = CodeColors::for_theme(theme);
        let light = theme == "light";
        let (cw, ch) = self.cell;
        let mut out = vec![CellPaint::Rect {
            rect: [rect.x, rect.y, rect.width, rect.height],
            color: c.background,
        }];
        let text = |out: &mut Vec<CellPaint>, x: f32, y: f32, s: String, color: [u8; 4]| {
            if !s.is_empty() {
                out.push(CellPaint::Text {
                    at: [x, y],
                    text: s,
                    color,
                    bold: false,
                });
            }
        };
        let Some(ws) = editor.extension::<CodeWorkspace>() else {
            return out;
        };
        let status_y = rect.y + rect.height - ch;
        let Some(f) = ws.active_file() else {
            let hint = [
                "No file open.",
                "",
                "Pick one in Files, or press Ctrl+P and type its name.",
                "F12 goes to a definition, Ctrl+Space completes, Ctrl+B runs cargo check.",
            ];
            for (k, l) in hint.iter().enumerate() {
                text(
                    &mut out,
                    rect.x + 24.0,
                    rect.y + 24.0 + k as f32 * ch,
                    (*l).to_owned(),
                    c.dim,
                );
            }
            self.paint_status(&mut out, ws, rect, &c);
            return out;
        };
        let lines = f.document().line_count();
        let gcols = gutter_cols(lines);
        let gutter = gcols as f32 * cw;
        out.push(CellPaint::Rect {
            rect: [rect.x, rect.y, gutter, rect.height - ch],
            color: c.gutter,
        });
        let first = f.scroll_line.floor() as usize;
        let rows = ((rect.height - ch) / ch).ceil() as usize;
        let last = (first + rows).min(lines);
        let x0 = rect.x + gutter - f.scroll_col * cw;
        let focused = self.focus == KeyFocus::Code;
        let primary = f.cursor();
        let y_of = |l: usize| rect.y + (l - first) as f32 * ch;
        let col_x = |l: usize, col: usize| x0 + f.display_col(Pos::new(l, col)) as f32 * cw;
        // Current line.
        if primary.line >= first && primary.line < last && f.primary().is_empty() {
            out.push(CellPaint::Rect {
                rect: [rect.x + gutter, y_of(primary.line), rect.width - gutter, ch],
                color: c.current_line,
            });
        }
        // Find matches on screen.
        if ws.find_open {
            let shown = f.document().line_start(first)..f.document().line_start(last);
            for m in f.find_matches_in(shown) {
                let (a, b) = (f.document().pos(m.start), f.document().pos(m.end));
                if a.line >= first && a.line < last && a.line == b.line {
                    out.push(CellPaint::Rect {
                        rect: [
                            col_x(a.line, a.col),
                            y_of(a.line),
                            (col_x(a.line, b.col) - col_x(a.line, a.col)).max(2.0),
                            ch,
                        ],
                        color: c.find,
                    });
                }
            }
        }
        // Selections.
        for s in f.selections() {
            if s.is_empty() {
                continue;
            }
            let r = s.range();
            let (a, b) = (f.document().pos(r.start), f.document().pos(r.end));
            for l in a.line.max(first)..=b.line.min(last.saturating_sub(1)) {
                if l < first || l >= last {
                    continue;
                }
                let from = if l == a.line { col_x(l, a.col) } else { x0 };
                let to = if l == b.line {
                    col_x(l, b.col)
                } else {
                    col_x(l, f.document().line_len(l)) + cw * 0.5
                };
                out.push(CellPaint::Rect {
                    rect: [
                        from.max(rect.x + gutter),
                        y_of(l),
                        (to - from.max(rect.x + gutter)).max(0.0),
                        ch,
                    ],
                    color: c.selection,
                });
            }
        }
        // Matching brackets.
        if let Some((a, b)) = f.matching_bracket() {
            for o in [a, b] {
                let p = f.document().pos(o);
                if p.line >= first && p.line < last {
                    out.push(CellPaint::Rect {
                        rect: [col_x(p.line, p.col), y_of(p.line), cw, ch],
                        color: c.bracket,
                    });
                }
            }
        }
        // Text.
        let max_cols = ((rect.width - gutter) / cw).ceil() as usize + 1;
        let skip = f.scroll_col.floor() as usize;
        for l in first..last {
            let y = y_of(l);
            let line = f.document().line(l);
            // One entry per screen column, with the byte its character
            // starts at; a tab or a wide character leaves blanks after it.
            let mut cols: Vec<(char, usize)> = Vec::new();
            for (at, chr) in line.char_indices() {
                if cols.len() >= skip + max_cols {
                    break;
                }
                let width = grapheme_width(chr.encode_utf8(&mut [0; 4]), cols.len(), f.tab_width());
                if width > 0 {
                    cols.push((if chr == '\t' { ' ' } else { chr }, at));
                    cols.extend(std::iter::repeat_n((' ', at), width - 1));
                }
            }
            let spans = f.highlights().line(l).unwrap_or_default();
            let token_at = |byte: usize| {
                let i = spans.partition_point(|s| s.end as usize <= byte);
                spans
                    .get(i)
                    .filter(|s| s.start as usize <= byte)
                    .map_or(Token::Plain, |s| s.token)
            };
            let mut run = String::new();
            let mut run_color = c.text;
            let mut run_x = x0 + skip as f32 * cw;
            for (k, (chr, src)) in cols.iter().enumerate().skip(skip).take(max_cols) {
                let color = c.token(token_at(*src), light);
                if color != run_color && !run.is_empty() {
                    text(&mut out, run_x, y, std::mem::take(&mut run), run_color);
                    run_x = x0 + k as f32 * cw;
                }
                if run.is_empty() {
                    run_x = x0 + k as f32 * cw;
                }
                run_color = color;
                run.push(*chr);
            }
            text(&mut out, run_x, y, run, run_color);
        }
        // Diagnostics: underline and a gutter mark.
        for d in &f.diagnostics {
            let color = match d.severity {
                Severity::Error => c.error,
                Severity::Warning => c.warning,
                _ => c.info,
            };
            for l in d.start.line.max(first)..=d.end.line.min(last.saturating_sub(1)) {
                if l >= last {
                    break;
                }
                let from = if l == d.start.line {
                    col_x(l, d.start.col)
                } else {
                    x0
                };
                let mut to = if l == d.end.line {
                    col_x(l, d.end.col)
                } else {
                    col_x(l, f.document().line_len(l))
                };
                if to <= from {
                    to = from + cw;
                }
                out.push(CellPaint::Rect {
                    rect: [
                        from.max(rect.x + gutter),
                        y_of(l) + ch - 2.0,
                        to - from.max(rect.x + gutter),
                        2.0,
                    ],
                    color,
                });
            }
            if d.start.line >= first && d.start.line < last {
                out.push(CellPaint::Rect {
                    rect: [rect.x + 2.0, y_of(d.start.line) + ch * 0.3, 4.0, ch * 0.4],
                    color,
                });
            }
        }
        // Line numbers.
        for l in first..last {
            let n = format!("{:>w$}", l + 1, w = gcols - 2);
            let color = if l == primary.line {
                c.text
            } else {
                c.line_number
            };
            text(&mut out, rect.x + cw, y_of(l), n, color);
        }
        // Cursors.
        for s in f.selections() {
            let p = f.document().pos(s.head);
            if p.line >= first && p.line < last {
                let x = col_x(p.line, p.col);
                if x >= rect.x + gutter - 1.0 {
                    let color = if focused { c.cursor } else { c.dim };
                    out.push(CellPaint::Rect {
                        rect: [x - 1.0, y_of(p.line), 2.0, ch],
                        color,
                    });
                }
            }
        }
        // Hover and completion popups.
        if let Some(h) = &ws.hover
            && ws.completion_shown() == 0
            && h.at.line >= first
            && h.at.line < last
        {
            let wrapped: Vec<String> = h.text.lines().flat_map(|l| wrap(l, 80)).take(14).collect();
            let width =
                wrapped.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f32 * cw + 12.0;
            let height = wrapped.len() as f32 * ch + 8.0;
            let x = col_x(h.at.line, h.at.col)
                .min(rect.x + rect.width - width)
                .max(rect.x);
            let below = y_of(h.at.line) + ch;
            let y = if y_of(h.at.line) - height >= rect.y {
                y_of(h.at.line) - height
            } else {
                below
            };
            // A thin border keeps the popup apart from the code under it.
            out.push(CellPaint::Rect {
                rect: [x - 1.0, y - 1.0, width + 2.0, height + 2.0],
                color: c.line_number,
            });
            out.push(CellPaint::Rect {
                rect: [x, y, width, height],
                color: c.popup,
            });
            for (k, l) in wrapped.into_iter().enumerate() {
                text(&mut out, x + 6.0, y + 4.0 + k as f32 * ch, l, c.text);
            }
        }
        if let Some(comp) = &ws.completion {
            let head = f.primary().head;
            let typed = f.document().slice(comp.start.min(head)..head);
            let items = comp.filtered(&typed);
            if !items.is_empty() {
                let shown = items.len().min(10);
                let top = comp
                    .selected
                    .saturating_sub(shown - 1)
                    .min(items.len() - shown);
                let label_w = items
                    .iter()
                    .map(|i| i.label.chars().count())
                    .max()
                    .unwrap_or(4)
                    .min(40);
                let width = (label_w + 34) as f32 * cw;
                let at = f.document().pos(comp.start.min(head));
                let x = col_x(at.line, at.col)
                    .min(rect.x + rect.width - width)
                    .max(rect.x);
                let mut y = y_of(at.line.max(first)) + ch;
                if y + shown as f32 * ch > status_y {
                    y = y_of(at.line.max(first)) - shown as f32 * ch;
                }
                out.push(CellPaint::Rect {
                    rect: [x - 1.0, y - 1.0, width + 2.0, shown as f32 * ch + 2.0],
                    color: c.line_number,
                });
                out.push(CellPaint::Rect {
                    rect: [x, y, width, shown as f32 * ch],
                    color: c.popup,
                });
                for (k, item) in items.iter().enumerate().skip(top).take(shown) {
                    let iy = y + (k - top) as f32 * ch;
                    if k == comp.selected.min(items.len() - 1) {
                        out.push(CellPaint::Rect {
                            rect: [x, iy, width, ch],
                            color: c.popup_selected,
                        });
                    }
                    text(
                        &mut out,
                        x + 4.0,
                        iy,
                        item.label.chars().take(40).collect(),
                        c.text,
                    );
                    let detail: String = if item.detail.is_empty() {
                        item.kind.clone()
                    } else {
                        item.detail.clone()
                    };
                    text(
                        &mut out,
                        x + (label_w + 2) as f32 * cw,
                        iy,
                        detail.chars().take(32).collect(),
                        c.dim,
                    );
                }
            }
        }
        self.paint_status(&mut out, ws, rect, &c);
        out
    }

    fn paint_status(
        &self,
        out: &mut Vec<CellPaint>,
        ws: &CodeWorkspace,
        rect: quasar_ui::Rect,
        c: &CodeColors,
    ) {
        let (cw, ch) = self.cell;
        let y = rect.y + rect.height - ch;
        out.push(CellPaint::Rect {
            rect: [rect.x, y, rect.width, ch],
            color: c.status,
        });
        let mut parts: Vec<String> = Vec::new();
        if let Some(f) = ws.active_file() {
            let p = f.cursor();
            parts.push(format!("Ln {}, Col {}", p.line + 1, p.col + 1));
            if f.selections().len() > 1 {
                parts.push(format!("{} cursors", f.selections().len()));
            }
            let rope = f.document().rope();
            let chars =
                |r: std::ops::Range<usize>| rope.byte_to_char(r.end) - rope.byte_to_char(r.start);
            let sel: usize = f.selections().iter().map(|s| chars(s.range())).sum();
            if sel > 0 {
                parts.push(format!("{sel} selected"));
            }
            parts.push(f.language().name().to_owned());
            if f.is_dirty() {
                parts.push("unsaved".into());
            }
        }
        let (e, w) = ws.error_count();
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        parts.push(format!("{}, {}", plural(e, "error"), plural(w, "warning")));
        match &ws.lsp {
            Some(l) if !l.client.status().is_empty() => {
                parts.push(format!("rust-analyzer: {}", l.client.status()));
            }
            Some(_) => parts.push("rust-analyzer".into()),
            None if !ws.lsp_status.is_empty() => parts.push(ws.lsp_status.clone()),
            None => {}
        }
        if !ws.build_status.is_empty() {
            parts.push(ws.build_status.clone());
        }
        if let Some(s) = &self.status {
            parts.push(s.clone());
        }
        let line: String = parts.join("   ");
        let max = (rect.width / cw) as usize;
        out.push(CellPaint::Text {
            at: [rect.x + cw, y],
            text: line.chars().take(max.saturating_sub(2)).collect(),
            color: c.dim,
            bold: false,
        });
    }

    /// What the terminal area draws.
    #[cfg(feature = "terminal")]
    pub fn paint_term(&self, editor: &Editor, rect: quasar_ui::Rect) -> Vec<CellPaint> {
        use crate::terminal::Terminals;
        use quasar_terminal::{CursorShape, TermCell};
        let (cw, ch) = self.cell;
        let opaque = |[r, g, b]: [u8; 3]| [r, g, b, 255];
        let background = opaque(quasar_terminal::Palette::default().background);
        let mut out = vec![CellPaint::Rect {
            rect: [rect.x, rect.y, rect.width, rect.height],
            color: background,
        }];
        let Some(t) = editor.extension::<Terminals>().and_then(Terminals::active) else {
            return out;
        };
        let view = t.view();
        let (x0, y0) = (rect.x + 6.0, rect.y + 4.0);
        let sel = CodeColors::for_theme("dark").selection;
        for (l, cells) in view.lines.iter().enumerate() {
            let y = y0 + l as f32 * ch;
            if y + ch > rect.y + rect.height + 1.0 {
                break;
            }
            // Backgrounds in runs.
            let mut k = 0;
            while k < cells.len() {
                let shade = |c: &TermCell| if c.selected { sel } else { opaque(c.bg) };
                let bg = shade(&cells[k]);
                let mut e = k + 1;
                while e < cells.len() && shade(&cells[e]) == bg {
                    e += 1;
                }
                if bg != background {
                    out.push(CellPaint::Rect {
                        rect: [x0 + k as f32 * cw, y, (e - k) as f32 * cw, ch],
                        color: bg,
                    });
                }
                k = e;
            }
            // Text in runs of one colour.
            let mut k = 0;
            while k < cells.len() {
                let (fg, bold) = (cells[k].fg, cells[k].bold);
                let mut s = String::new();
                let mut e = k;
                while e < cells.len() && cells[e].fg == fg && cells[e].bold == bold {
                    s.push(cells[e].c);
                    e += 1;
                }
                let trimmed = s.trim_end();
                if !trimmed.trim().is_empty() {
                    out.push(CellPaint::Text {
                        at: [x0 + k as f32 * cw, y],
                        text: trimmed.to_owned(),
                        color: opaque(fg),
                        bold,
                    });
                }
                for (j, cell) in cells[k..e].iter().enumerate() {
                    if cell.underline {
                        out.push(CellPaint::Rect {
                            rect: [x0 + (k + j) as f32 * cw, y + ch - 2.0, cw, 1.0],
                            color: opaque(fg),
                        });
                    }
                }
                k = e;
            }
        }
        if let Some((l, c)) = view.cursor {
            let (x, y) = (x0 + c as f32 * cw, y0 + l as f32 * ch);
            let focused = self.focus == KeyFocus::Terminal;
            if focused
                && matches!(
                    view.cursor_shape,
                    CursorShape::Beam | CursorShape::Underline
                )
            {
                out.push(CellPaint::Rect {
                    rect: if view.cursor_shape == CursorShape::Beam {
                        [x, y, 2.0, ch]
                    } else {
                        [x, y + ch - 2.0, cw, 2.0]
                    },
                    color: [214, 219, 228, 200],
                });
            } else if focused && view.cursor_shape == CursorShape::Block {
                out.push(CellPaint::Rect {
                    rect: [x, y, cw, ch],
                    color: [214, 219, 228, 200],
                });
                if let Some(cell) = view.lines.get(l).and_then(|r| r.get(c))
                    && cell.c != ' '
                {
                    out.push(CellPaint::Text {
                        at: [x, y],
                        text: cell.c.to_string(),
                        color: background,
                        bold: cell.bold,
                    });
                }
            } else {
                for r in [
                    [x, y, cw, 1.0],
                    [x, y + ch - 1.0, cw, 1.0],
                    [x, y, 1.0, ch],
                    [x + cw - 1.0, y, 1.0, ch],
                ] {
                    out.push(CellPaint::Rect {
                        rect: r,
                        color: [214, 219, 228, 160],
                    });
                }
            }
        }
        if view.scrolled > 0 {
            let note = format!("scrolled back {} lines (Shift+PageDown)", view.scrolled);
            let x = rect.x + rect.width - note.chars().count() as f32 * cw - 12.0;
            out.push(CellPaint::Rect {
                rect: [
                    x - 6.0,
                    rect.y + 2.0,
                    note.chars().count() as f32 * cw + 12.0,
                    ch,
                ],
                color: [60, 70, 90, 230],
            });
            out.push(CellPaint::Text {
                at: [x, rect.y + 2.0],
                text: note,
                color: [230, 234, 240, 255],
                bold: false,
            });
        }
        out
    }
}

/// Columns of the gutter for `lines` lines (digits, a mark and padding).
pub fn gutter_cols(lines: usize) -> usize {
    lines.max(1).to_string().len().max(3) + 3
}

/// Wraps a line at `width` characters, at spaces where it can.
fn wrap(line: &str, width: usize) -> Vec<String> {
    if line.chars().count() <= width {
        return vec![line.to_owned()];
    }
    let mut out = Vec::new();
    let mut rest = line;
    while rest.chars().count() > width {
        let end = rest
            .char_indices()
            .nth(width)
            .map_or(rest.len(), |(i, _)| i);
        let cut = &rest[..end];
        // Cut at the last space that fits, or right before one.
        let at = if rest[cut.len()..].starts_with(' ') {
            cut.len()
        } else {
            cut.rfind(' ')
                .filter(|&i| i > width / 3)
                .unwrap_or(cut.len())
        };
        out.push(rest[..at].to_owned());
        rest = rest[at..].trim_start();
    }
    out.push(rest.to_owned());
    out
}

/// A node's rect from the last layout.
fn node_rect(ui: &Ui, node: NodeId) -> Option<quasar_ui::Rect> {
    ui.layout_entries()
        .iter()
        .find(|e| e.id == node)
        .map(|e| e.rect)
}

/// The messages of the diagnostics under `at`, most severe first.
fn diagnostics_at(diagnostics: &[crate::code::view::Diagnostic], at: Pos) -> Option<String> {
    let key = |p: Pos| (p.line, p.col);
    let mut hits: Vec<&crate::code::view::Diagnostic> = diagnostics
        .iter()
        .filter(|d| {
            let end = if d.end == d.start {
                Pos::new(d.start.line, d.start.col + 1)
            } else {
                d.end
            };
            key(d.start) <= key(at) && key(at) <= key(end)
        })
        .collect();
    if hits.is_empty() {
        return None;
    }
    hits.sort_by_key(|d| d.severity as u8);
    let text = hits
        .iter()
        .map(|d| {
            let kind = match d.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                _ => "note",
            };
            let source = if d.source.is_empty() {
                String::new()
            } else {
                format!(" ({})", d.source)
            };
            format!("{kind}{source}: {}", d.message)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_and_gutters() {
        assert_eq!(wrap("aaa bbb ccc", 7), vec!["aaa bbb", "ccc"]);
        assert_eq!(gutter_cols(5), 6);
        assert_eq!(gutter_cols(12345), 8);
    }
}
