//! One open file in the code editor: its buffer, selections (several
//! cursors at once), scrolling, find and replace, and every editing
//! command as a [`CodeCommand`] — the same value whether it came from a
//! key, the mouse, the console or an agent.
use super::buffer::{Buffer, Edit, EditKind, Pos, char_slice};
use super::syntax::{Highlighter, Language};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// A selection: `anchor` stays, `head` is the cursor. Empty when equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// A direction for cursor moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    /// First non-blank character, then column 0.
    LineStart,
    LineEnd,
    PageUp,
    PageDown,
    DocStart,
    DocEnd,
    /// The bracket matching the one at the cursor.
    MatchingBracket,
}

/// Every editing command. Serialized as `{"op": "...", ...}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum CodeCommand {
    /// Types text at every cursor (pairs brackets and quotes, skips over
    /// a closer that is already there).
    Type {
        text: String,
    },
    /// Inserts text exactly (paste, completion).
    Insert {
        text: String,
    },
    /// Enter: a new line with the indentation it needs.
    Newline,
    Backspace,
    Delete,
    DeleteWordLeft,
    DeleteWordRight,
    Move {
        motion: Motion,
        #[serde(default)]
        select: bool,
    },
    /// Selects everything.
    SelectAll,
    /// Selects the cursor's line (again: the next line too).
    SelectLine,
    /// Adds a cursor at the next occurrence of the selection (or selects
    /// the word under the cursor first).
    AddNextOccurrence,
    /// Adds a cursor on the line above or below.
    AddCursor {
        down: bool,
    },
    /// Back to one cursor.
    Collapse,
    Indent,
    Outdent,
    ToggleComment,
    DuplicateLines,
    MoveLines {
        down: bool,
    },
    DeleteLines,
    Undo,
    Redo,
    /// Places the cursor (`clicks` 2 selects a word, 3 a line; `add` keeps
    /// the other cursors, `extend` extends the selection).
    Click {
        line: usize,
        col: usize,
        #[serde(default)]
        clicks: u32,
        #[serde(default)]
        extend: bool,
        #[serde(default)]
        add: bool,
    },
    /// Drags the primary selection's head.
    Drag {
        line: usize,
        col: usize,
    },
    /// Scrolls by lines (and columns).
    Scroll {
        lines: f32,
        #[serde(default)]
        cols: f32,
    },
    GoToLine {
        line: usize,
    },
    /// Replaces the selected ranges (or the whole file) with text, as one
    /// undo step (formatting, completion edits).
    Replace {
        edits: Vec<ReplaceEdit>,
    },
}

/// A text replacement by positions, for [`CodeCommand::Replace`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaceEdit {
    pub start: Pos,
    pub end: Pos,
    pub text: String,
}

/// How bad a diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

/// A problem in the file (from rust-analyzer or `cargo check`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub start: Pos,
    pub end: Pos,
    pub severity: Severity,
    pub message: String,
    #[serde(default)]
    pub source: String,
}

/// Find (and replace) in one file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindState {
    pub query: String,
    pub replace: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// Whether the find bar shows the replace field.
    pub replacing: bool,
}

/// Spaces per indent level.
pub const INDENT: usize = 4;

/// One open file.
#[derive(Clone, Debug)]
pub struct CodeEditor {
    pub path: PathBuf,
    pub buffer: Buffer,
    pub highlight: Highlighter,
    /// Cursors; the last is the primary one.
    pub selections: Vec<Selection>,
    /// Column kept across vertical moves.
    goal: Option<usize>,
    /// First line shown (fractional while scrolling smoothly).
    pub scroll_line: f32,
    pub scroll_col: f32,
    /// Lines and columns that fit in the panel (set when drawn).
    pub view_lines: usize,
    pub view_cols: usize,
    pub diagnostics: Vec<Diagnostic>,
    pub find: FindState,
    /// Modified time of the file when loaded or saved.
    pub disk_mtime: Option<std::time::SystemTime>,
    /// Buffer version last sent to the language server.
    pub lsp_version: u64,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl CodeEditor {
    pub fn new(path: impl Into<PathBuf>, text: &str) -> Self {
        let path = path.into();
        Self {
            highlight: Highlighter::new(Language::for_path(&path)),
            path,
            buffer: Buffer::new(text),
            selections: vec![Selection::caret(0)],
            goal: None,
            scroll_line: 0.0,
            scroll_col: 0.0,
            view_lines: 40,
            view_cols: 120,
            diagnostics: Vec::new(),
            find: FindState::default(),
            disk_mtime: None,
            lsp_version: u64::MAX,
        }
    }

    /// Opens a file from disk.
    pub fn open(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut e = Self::new(path, &text);
        e.disk_mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        Ok(e)
    }

    /// Writes the buffer to its file.
    pub fn save(&mut self) -> Result<(), String> {
        let mut text = self.buffer.text();
        if !text.ends_with('\n') && !text.is_empty() {
            text.push('\n');
            // Keep the buffer in step with the file.
            let len = self.buffer.len();
            self.buffer.replace(&Edit {
                range: len..len,
                text: "\n".into(),
            });
            self.highlight
                .invalidate(self.buffer.line_count().saturating_sub(2));
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&self.path, text).map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.buffer.mark_saved();
        self.disk_mtime = std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok();
        Ok(())
    }

    pub fn language(&self) -> Language {
        self.highlight.lang
    }

    pub fn text(&self) -> String {
        self.buffer.text()
    }

    pub fn primary(&self) -> Selection {
        *self.selections.last().expect("always one selection")
    }

    /// The primary cursor's position.
    pub fn cursor(&self) -> Pos {
        self.buffer.pos(self.primary().head)
    }

    /// The selected text of the primary selection.
    pub fn selected_text(&self) -> String {
        self.buffer.slice(self.primary().range())
    }

    /// Every selection's text joined by newlines (copy).
    pub fn copy_text(&self) -> String {
        let mut sels = self.selections.clone();
        sels.sort_by_key(|s| s.range().start);
        if sels.iter().all(Selection::is_empty) {
            // Copy whole lines when nothing is selected.
            let mut out = String::new();
            for s in &sels {
                let line = self.buffer.pos(s.head).line;
                out.push_str(self.buffer.line(line));
                out.push('\n');
            }
            return out;
        }
        sels.iter()
            .map(|s| self.buffer.slice(s.range()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Cuts: copies and deletes the selections (whole lines when empty).
    pub fn cut(&mut self) -> String {
        let text = self.copy_text();
        if self.selections.iter().all(Selection::is_empty) {
            self.run(CodeCommand::DeleteLines);
        } else {
            self.edit_selections(|_, _| String::new(), EditKind::Other);
        }
        text
    }

    /// Pastes `text` (one line per cursor when the counts match).
    pub fn paste(&mut self, text: &str) {
        let parts: Vec<&str> = text.split('\n').collect();
        let n = self.selections.len();
        if n > 1 && parts.len() == n {
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by_key(|&i| self.selections[i].range().start);
            let mut texts = vec![String::new(); n];
            for (k, &i) in order.iter().enumerate() {
                texts[i] = parts[k].to_owned();
            }
            let edits: Vec<Edit> = self
                .selections
                .iter()
                .zip(texts)
                .map(|(s, t)| Edit {
                    range: s.range(),
                    text: t,
                })
                .collect();
            self.apply_edits(edits, EditKind::Other, true);
        } else {
            self.run(CodeCommand::Insert { text: text.into() });
        }
    }

    fn sels_as_ranges(&self) -> Vec<Range<usize>> {
        self.selections.iter().map(|s| s.anchor..s.head).collect()
    }

    /// Applies edits; `collapse` puts each cursor after its edit, else the
    /// selections are mapped through.
    fn apply_edits(&mut self, edits: Vec<Edit>, kind: EditKind, collapse: bool) {
        if edits.is_empty() {
            return;
        }
        let first_line = edits
            .iter()
            .map(|e| self.buffer.pos(e.range.start).line)
            .min()
            .unwrap_or(0);
        let ranges = self.sels_as_ranges();
        let mapped = self.buffer.apply(edits, &ranges, kind);
        self.selections = mapped
            .into_iter()
            .map(|r| {
                if collapse {
                    Selection::caret(r.end)
                } else {
                    Selection {
                        anchor: r.start,
                        head: r.end,
                    }
                }
            })
            .collect();
        self.merge_selections();
        self.highlight.invalidate(first_line);
        self.goal = None;
    }

    /// Replaces each selection's range with `f(editor, selection)`.
    fn edit_selections(&mut self, f: impl Fn(&Self, &Selection) -> String, kind: EditKind) {
        let edits: Vec<Edit> = self
            .selections
            .iter()
            .map(|s| Edit {
                range: s.range(),
                text: f(self, s),
            })
            .collect();
        self.apply_edits(edits, kind, true);
    }

    fn merge_selections(&mut self) {
        if self.selections.len() < 2 {
            return;
        }
        let primary = self.primary();
        let mut sels = std::mem::take(&mut self.selections);
        sels.sort_by_key(|s| s.range().start);
        let mut out: Vec<Selection> = Vec::with_capacity(sels.len());
        for s in sels {
            if let Some(last) = out.last_mut() {
                let (a, b) = (last.range(), s.range());
                if b.start < a.end || (a.is_empty() && b.is_empty() && a.start == b.start) {
                    let range = a.start.min(b.start)..a.end.max(b.end);
                    *last = Selection {
                        anchor: range.start,
                        head: range.end,
                    };
                    continue;
                }
            }
            out.push(s);
        }
        // Keep the primary last.
        if let Some(i) = out
            .iter()
            .position(|s| s.range().contains(&primary.head) || s.head == primary.head)
        {
            let p = out.remove(i);
            out.push(p);
        }
        self.selections = out;
    }

    fn line_indent(&self, line: usize) -> String {
        self.buffer
            .line(line)
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect()
    }

    fn first_non_blank(&self, line: usize) -> usize {
        self.buffer
            .line(line)
            .chars()
            .take_while(|c| c.is_whitespace())
            .count()
    }

    fn move_offset(&self, at: usize, motion: Motion, goal: &mut Option<usize>) -> usize {
        let b = &self.buffer;
        let p = b.pos(at);
        let vertical = |lines: isize, goal: &mut Option<usize>| {
            let col = *goal.get_or_insert(p.col);
            let line = (p.line as isize + lines).clamp(0, b.line_count() as isize - 1) as usize;
            if (lines < 0 && p.line == 0) || (lines > 0 && p.line + 1 == b.line_count()) {
                return if lines < 0 { 0 } else { b.len() };
            }
            b.offset(Pos::new(line, col))
        };
        match motion {
            Motion::Left => at.saturating_sub(1),
            Motion::Right => (at + 1).min(b.len()),
            Motion::Up => vertical(-1, goal),
            Motion::Down => vertical(1, goal),
            Motion::PageUp => vertical(-(self.view_lines.max(2) as isize - 1), goal),
            Motion::PageDown => vertical(self.view_lines.max(2) as isize - 1, goal),
            Motion::WordLeft => {
                let mut o = at;
                while o > 0 && b.char_at(o - 1).is_some_and(char::is_whitespace) {
                    o -= 1;
                }
                if o > 0 && b.char_at(o - 1).is_some_and(is_word) {
                    while o > 0 && b.char_at(o - 1).is_some_and(is_word) {
                        o -= 1;
                    }
                } else {
                    o = o.saturating_sub(1);
                }
                o
            }
            Motion::WordRight => {
                let mut o = at;
                let n = b.len();
                while o < n && b.char_at(o).is_some_and(char::is_whitespace) {
                    o += 1;
                }
                if o < n && b.char_at(o).is_some_and(is_word) {
                    while o < n && b.char_at(o).is_some_and(is_word) {
                        o += 1;
                    }
                } else if o < n {
                    o += 1;
                }
                o
            }
            Motion::LineStart => {
                let fnb = self.first_non_blank(p.line);
                b.offset(Pos::new(p.line, if p.col == fnb { 0 } else { fnb }))
            }
            Motion::LineEnd => b.offset(Pos::new(p.line, usize::MAX)),
            Motion::DocStart => 0,
            Motion::DocEnd => b.len(),
            Motion::MatchingBracket => self.matching_bracket(at).map_or(at, |(_, m)| m),
        }
    }

    /// The bracket at or just before `at` and its match, as offsets.
    pub fn matching_bracket(&self, at: usize) -> Option<(usize, usize)> {
        let b = &self.buffer;
        let try_at = |o: usize| -> Option<(usize, usize)> {
            let c = b.char_at(o)?;
            let (open, close, forward) = match c {
                '(' => ('(', ')', true),
                '[' => ('[', ']', true),
                '{' => ('{', '}', true),
                ')' => ('(', ')', false),
                ']' => ('[', ']', false),
                '}' => ('{', '}', false),
                _ => return None,
            };
            // Ignore brackets inside strings and comments.
            let skip = |o: usize| {
                let p = b.pos(o);
                matches!(
                    self.highlight.token_at(p.line, p.col),
                    super::syntax::Token::String
                        | super::syntax::Token::Comment
                        | super::syntax::Token::DocComment
                )
            };
            if skip(o) {
                return None;
            }
            let mut depth = 0i32;
            // Bounded search keeps huge files responsive.
            let limit = 200_000;
            if forward {
                let end = (o + limit).min(b.len());
                for k in o..end {
                    match b.char_at(k) {
                        Some(x) if x == open && !skip(k) => depth += 1,
                        Some(x) if x == close && !skip(k) => {
                            depth -= 1;
                            if depth == 0 {
                                return Some((o, k));
                            }
                        }
                        _ => {}
                    }
                }
            } else {
                let start = o.saturating_sub(limit);
                for k in (start..=o).rev() {
                    match b.char_at(k) {
                        Some(x) if x == close && !skip(k) => depth += 1,
                        Some(x) if x == open && !skip(k) => {
                            depth -= 1;
                            if depth == 0 {
                                return Some((o, k));
                            }
                        }
                        _ => {}
                    }
                }
            }
            None
        };
        try_at(at).or_else(|| at.checked_sub(1).and_then(try_at))
    }

    /// The word around `at`.
    pub fn word_at(&self, at: usize) -> Range<usize> {
        let b = &self.buffer;
        let mut a = at;
        while a > 0 && b.char_at(a - 1).is_some_and(is_word) {
            a -= 1;
        }
        let mut z = at;
        while b.char_at(z).is_some_and(is_word) {
            z += 1;
        }
        a..z
    }

    fn lines_of_selections(&self) -> Vec<usize> {
        let mut lines = Vec::new();
        for s in &self.selections {
            let r = s.range();
            let (a, mut z) = (self.buffer.pos(r.start).line, self.buffer.pos(r.end));
            // A selection ending at column 0 does not include that line.
            if z.col == 0 && z.line > a {
                z.line -= 1;
            }
            lines.extend(a..=z.line);
        }
        lines.sort_unstable();
        lines.dedup();
        lines
    }

    /// Makes sure the primary cursor is on screen.
    pub fn reveal(&mut self) {
        let p = self.cursor();
        let lines = self.view_lines.max(1) as f32;
        if (p.line as f32) < self.scroll_line {
            self.scroll_line = p.line as f32;
        } else if p.line as f32 >= self.scroll_line + lines - 1.0 {
            self.scroll_line = p.line as f32 - lines + 2.0;
        }
        let cols = self.view_cols.max(8) as f32;
        let col = self.display_col(p) as f32;
        if col < self.scroll_col {
            self.scroll_col = (col - 4.0).max(0.0);
        } else if col >= self.scroll_col + cols - 2.0 {
            self.scroll_col = col - cols + 6.0;
        }
        self.clamp_scroll();
    }

    /// Puts the primary cursor's line near the middle of the view.
    pub fn center(&mut self) {
        let p = self.cursor();
        self.scroll_line = p.line as f32 - (self.view_lines as f32 / 3.0).floor();
        self.clamp_scroll();
        self.reveal();
    }

    fn clamp_scroll(&mut self) {
        let max = self.buffer.line_count().saturating_sub(1) as f32;
        self.scroll_line = self.scroll_line.clamp(0.0, max);
        self.scroll_col = self.scroll_col.max(0.0);
    }

    /// The screen column of `p` (tabs expand to [`INDENT`]).
    pub fn display_col(&self, p: Pos) -> usize {
        let mut col = 0;
        for c in self.buffer.line(p.line).chars().take(p.col) {
            col = if c == '\t' {
                (col / INDENT + 1) * INDENT
            } else {
                col + 1
            };
        }
        col
    }

    /// The column of screen column `x` on `line`.
    pub fn col_at(&self, line: usize, x: usize) -> usize {
        let mut col = 0;
        for (i, c) in self.buffer.line(line).chars().enumerate() {
            let next = if c == '\t' {
                (col / INDENT + 1) * INDENT
            } else {
                col + 1
            };
            if x < next && x * 2 < col + next {
                return i;
            }
            if x < next {
                return i + 1;
            }
            col = next;
        }
        self.buffer.line_len(line)
    }

    /// Runs one command. Returns whether the text changed.
    pub fn run(&mut self, command: CodeCommand) -> bool {
        let before = self.buffer.version();
        let keep_goal = matches!(
            command,
            CodeCommand::Move {
                motion: Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown,
                ..
            } | CodeCommand::AddCursor { .. }
        );
        let saved_goal = self.goal;
        match command {
            CodeCommand::Type { text } => self.type_text(&text),
            CodeCommand::Insert { text } => {
                self.edit_selections(|_, _| text.clone(), EditKind::Other);
            }
            CodeCommand::Newline => self.newline(),
            CodeCommand::Backspace => self.backspace(),
            CodeCommand::Delete => self.delete_with(Motion::Right),
            CodeCommand::DeleteWordLeft => self.delete_with(Motion::WordLeft),
            CodeCommand::DeleteWordRight => self.delete_with(Motion::WordRight),
            CodeCommand::Move { motion, select } => {
                let mut goal = saved_goal;
                let sels: Vec<Selection> = self
                    .selections
                    .iter()
                    .map(|s| {
                        // Left/Right on a selection collapse it to its side.
                        if !select
                            && !s.is_empty()
                            && matches!(motion, Motion::Left | Motion::Right)
                        {
                            let r = s.range();
                            return Selection::caret(if motion == Motion::Left {
                                r.start
                            } else {
                                r.end
                            });
                        }
                        let mut g = goal;
                        let head = self.move_offset(s.head, motion, &mut g);
                        goal = g;
                        Selection {
                            anchor: if select { s.anchor } else { head },
                            head,
                        }
                    })
                    .collect();
                self.selections = sels;
                self.merge_selections();
                self.goal = goal;
                self.buffer.close_step();
            }
            CodeCommand::SelectAll => {
                self.selections = vec![Selection {
                    anchor: 0,
                    head: self.buffer.len(),
                }];
            }
            CodeCommand::SelectLine => {
                let sels = self
                    .selections
                    .iter()
                    .map(|s| {
                        let r = s.range();
                        let a = self.buffer.pos(r.start).line;
                        let mut z = self.buffer.pos(r.end);
                        if !s.is_empty() && z.col == 0 {
                            z.line = z.line.saturating_sub(1);
                        }
                        let end_line = if s.is_empty() { a } else { z.line + 1 };
                        let end = if end_line + 1 < self.buffer.line_count() + 1
                            && end_line < self.buffer.line_count()
                        {
                            self.buffer.offset(Pos::new(end_line, 0))
                        } else {
                            self.buffer.len()
                        };
                        let end = if s.is_empty() {
                            if a + 1 < self.buffer.line_count() {
                                self.buffer.offset(Pos::new(a + 1, 0))
                            } else {
                                self.buffer.len()
                            }
                        } else {
                            end
                        };
                        Selection {
                            anchor: self.buffer.offset(Pos::new(a, 0)),
                            head: end,
                        }
                    })
                    .collect();
                self.selections = sels;
                self.merge_selections();
            }
            CodeCommand::AddNextOccurrence => self.add_next_occurrence(),
            CodeCommand::AddCursor { down } => {
                let p = self.primary();
                let mut goal = saved_goal;
                let head = self.move_offset(
                    p.head,
                    if down { Motion::Down } else { Motion::Up },
                    &mut goal,
                );
                self.goal = goal;
                if head != p.head {
                    self.selections.push(Selection::caret(head));
                    self.merge_selections();
                }
            }
            CodeCommand::Collapse => {
                let p = self.primary();
                self.selections = vec![Selection::caret(p.head)];
            }
            CodeCommand::Indent => self.indent(),
            CodeCommand::Outdent => self.outdent(),
            CodeCommand::ToggleComment => self.toggle_comment(),
            CodeCommand::DuplicateLines => self.duplicate_lines(),
            CodeCommand::MoveLines { down } => self.move_lines(down),
            CodeCommand::DeleteLines => self.delete_lines(),
            CodeCommand::Undo => {
                if let Some(sels) = self.buffer.undo() {
                    self.after_history(sels);
                }
            }
            CodeCommand::Redo => {
                if let Some(sels) = self.buffer.redo() {
                    self.after_history(sels);
                }
            }
            CodeCommand::Click {
                line,
                col,
                clicks,
                extend,
                add,
            } => {
                let at = self.buffer.offset(Pos::new(line, col));
                let sel = match clicks {
                    2 => {
                        let w = self.word_at(at);
                        Selection {
                            anchor: w.start,
                            head: w.end,
                        }
                    }
                    n if n >= 3 => {
                        let next = if line + 1 < self.buffer.line_count() {
                            self.buffer.offset(Pos::new(line + 1, 0))
                        } else {
                            self.buffer.len()
                        };
                        Selection {
                            anchor: self.buffer.offset(Pos::new(line, 0)),
                            head: next,
                        }
                    }
                    _ if extend => Selection {
                        anchor: self.primary().anchor,
                        head: at,
                    },
                    _ => Selection::caret(at),
                };
                if add {
                    self.selections.push(sel);
                    self.merge_selections();
                } else {
                    self.selections = vec![sel];
                }
                self.buffer.close_step();
            }
            CodeCommand::Drag { line, col } => {
                let at = self.buffer.offset(Pos::new(line, col));
                if let Some(p) = self.selections.last_mut() {
                    p.head = at;
                }
            }
            CodeCommand::Scroll { lines, cols } => {
                self.scroll_line += lines;
                self.scroll_col += cols;
                self.clamp_scroll();
                return false;
            }
            CodeCommand::GoToLine { line } => {
                let line = line.max(1) - 1;
                let at = self.buffer.offset(Pos::new(
                    line,
                    self.first_non_blank(line.min(self.buffer.line_count() - 1)),
                ));
                self.selections = vec![Selection::caret(at)];
                self.center();
                return false;
            }
            CodeCommand::Replace { edits } => {
                let edits: Vec<Edit> = edits
                    .into_iter()
                    .map(|e| Edit {
                        range: self.buffer.offset(e.start)..self.buffer.offset(e.end),
                        text: e.text,
                    })
                    .collect();
                // Keep cursors where they were, mapped through the edits.
                self.apply_edits(edits, EditKind::Other, false);
            }
        }
        // A vertical move keeps the column it aims for; anything else
        // starts from the cursor again.
        if !keep_goal {
            self.goal = None;
        }
        self.reveal();
        self.buffer.version() != before
    }

    fn after_history(&mut self, sels: Vec<Range<usize>>) {
        self.selections = if sels.is_empty() {
            vec![Selection::caret(self.primary().head.min(self.buffer.len()))]
        } else {
            sels.into_iter()
                .map(|r| Selection {
                    anchor: r.start.min(self.buffer.len()),
                    head: r.end.min(self.buffer.len()),
                })
                .collect()
        };
        self.highlight.invalidate(0);
    }

    fn type_text(&mut self, text: &str) {
        let mut chars = text.chars();
        let single = match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        };
        let pairs = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"')];
        if let Some(c) = single {
            // Typing a closer that is already next: step over it.
            if (")]}\"".contains(c))
                && self
                    .selections
                    .iter()
                    .all(|s| s.is_empty() && self.buffer.char_at(s.head) == Some(c))
            {
                self.selections = self
                    .selections
                    .iter()
                    .map(|s| Selection::caret(s.head + 1))
                    .collect();
                self.buffer.close_step();
                return;
            }
            if let Some(&(open, close)) = pairs.iter().find(|(o, _)| *o == c) {
                let lang = self.language();
                let all_wrap = self.selections.iter().all(|s| !s.is_empty());
                if all_wrap {
                    // Wrap selections in the pair.
                    let edits: Vec<Edit> = self
                        .selections
                        .iter()
                        .map(|s| Edit {
                            range: s.range(),
                            text: format!("{open}{}{close}", self.buffer.slice(s.range())),
                        })
                        .collect();
                    self.apply_edits(edits, EditKind::Other, true);
                    return;
                }
                let pair_ok = lang != super::syntax::Language::Plain
                    && lang != super::syntax::Language::Markdown
                    && self.selections.iter().all(|s| {
                        let next = self.buffer.char_at(s.head);
                        let prev = s.head.checked_sub(1).and_then(|o| self.buffer.char_at(o));
                        let next_ok = next.is_none_or(|n| n.is_whitespace() || ")]};,".contains(n));
                        // A quote right after a word char is probably closing one.
                        let prev_ok = c != '"' || prev.is_none_or(|p| !is_word(p) && p != '"');
                        next_ok && prev_ok
                    });
                if pair_ok {
                    let edits: Vec<Edit> = self
                        .selections
                        .iter()
                        .map(|s| Edit {
                            range: s.range(),
                            text: format!("{open}{close}"),
                        })
                        .collect();
                    self.apply_edits(edits, EditKind::Typing, true);
                    self.selections = self
                        .selections
                        .iter()
                        .map(|s| Selection::caret(s.head - 1))
                        .collect();
                    let ranges = self.sels_as_ranges();
                    self.buffer.set_after(&ranges);
                    return;
                }
            }
        }
        let text = text.to_owned();
        self.edit_selections(move |_, _| text.clone(), EditKind::Typing);
        // Typing a closing brace on a blank line outdents it.
        if single == Some('}') {
            let edits: Vec<Edit> = self
                .selections
                .iter()
                .filter_map(|s| {
                    let p = self.buffer.pos(s.head);
                    let line = self.buffer.line(p.line);
                    let before = char_slice(line, 0, p.col.saturating_sub(1));
                    (before.chars().all(|c| c == ' ') && before.len() >= INDENT).then(|| {
                        let start = self.buffer.offset(Pos::new(p.line, 0));
                        Edit {
                            range: start..start + INDENT,
                            text: String::new(),
                        }
                    })
                })
                .collect();
            self.apply_edits(edits, EditKind::Typing, false);
        }
    }

    fn newline(&mut self) {
        let edits: Vec<Edit> = self
            .selections
            .iter()
            .map(|s| {
                let r = s.range();
                let p = self.buffer.pos(r.start);
                let mut indent = self.line_indent(p.line);
                let before = char_slice(self.buffer.line(p.line), 0, p.col)
                    .trim_end()
                    .to_owned();
                let opener = before.ends_with(['{', '(', '[']);
                if opener {
                    indent.push_str(&" ".repeat(INDENT));
                }
                let next = self.buffer.char_at(r.end);
                let between = opener && next.is_some_and(|n| "})]".contains(n));
                let text = if between {
                    let outer = self.line_indent(p.line);
                    format!("\n{indent}\u{0}\n{outer}")
                } else {
                    format!("\n{indent}")
                };
                // Trailing spaces before the cursor are dropped.
                let trim = char_slice(self.buffer.line(p.line), 0, p.col).len()
                    - char_slice(self.buffer.line(p.line), 0, p.col)
                        .trim_end()
                        .len();
                let trim_chars = char_slice(self.buffer.line(p.line), 0, p.col)
                    .chars()
                    .rev()
                    .take_while(|c| *c == ' ')
                    .count()
                    .min(trim);
                let start = if before.is_empty() {
                    r.start
                } else {
                    r.start - trim_chars
                };
                Edit {
                    range: start..r.end,
                    text,
                }
            })
            .collect();
        // `\0` marks where the cursor goes between a pair.
        let marks: Vec<bool> = edits.iter().map(|e| e.text.contains('\u{0}')).collect();
        let edits: Vec<Edit> = edits
            .into_iter()
            .map(|e| Edit {
                range: e.range,
                text: e.text.replace('\u{0}', ""),
            })
            .collect();
        let mut sorted = edits.clone();
        sorted.sort_by_key(|e| e.range.start);
        self.apply_edits(edits, EditKind::Other, true);
        if marks.iter().any(|m| *m) {
            // Move each marked cursor back to the end of its middle line.
            let sels: Vec<Selection> = self
                .selections
                .iter()
                .map(|s| {
                    let p = self.buffer.pos(s.head);
                    if p.line > 0
                        && self
                            .buffer
                            .line(p.line)
                            .trim()
                            .chars()
                            .next()
                            .is_some_and(|c| "})]".contains(c))
                        && self.buffer.line(p.line - 1).trim().is_empty()
                    {
                        Selection::caret(self.buffer.offset(Pos::new(p.line - 1, usize::MAX)))
                    } else {
                        *s
                    }
                })
                .collect();
            self.selections = sels;
        }
    }

    fn backspace(&mut self) {
        if self.selections.iter().any(|s| !s.is_empty()) {
            self.edit_selections(|_, _| String::new(), EditKind::Deleting);
            return;
        }
        let edits: Vec<Edit> = self
            .selections
            .iter()
            .filter(|s| s.head > 0)
            .map(|s| {
                let at = s.head;
                let p = self.buffer.pos(at);
                let prev = self.buffer.char_at(at - 1);
                let next = self.buffer.char_at(at);
                // Inside an empty pair: delete both.
                if matches!(
                    (prev, next),
                    (Some('('), Some(')'))
                        | (Some('['), Some(']'))
                        | (Some('{'), Some('}'))
                        | (Some('"'), Some('"'))
                ) {
                    return Edit {
                        range: at - 1..at + 1,
                        text: String::new(),
                    };
                }
                // In leading spaces: back to the previous indent stop.
                let line = self.buffer.line(p.line);
                let lead = char_slice(line, 0, p.col);
                if p.col > 0 && lead.chars().all(|c| c == ' ') {
                    let back = (p.col - 1) % INDENT + 1;
                    return Edit {
                        range: at - back..at,
                        text: String::new(),
                    };
                }
                Edit {
                    range: at - 1..at,
                    text: String::new(),
                }
            })
            .collect();
        self.apply_edits(edits, EditKind::Deleting, true);
    }

    fn delete_with(&mut self, motion: Motion) {
        if self.selections.iter().any(|s| !s.is_empty()) {
            self.edit_selections(|_, _| String::new(), EditKind::Deleting);
            return;
        }
        let edits: Vec<Edit> = self
            .selections
            .iter()
            .map(|s| {
                let mut g = None;
                let to = self.move_offset(s.head, motion, &mut g);
                Edit {
                    range: s.head.min(to)..s.head.max(to),
                    text: String::new(),
                }
            })
            .filter(|e| !e.range.is_empty())
            .collect();
        self.apply_edits(edits, EditKind::Deleting, true);
    }

    fn add_next_occurrence(&mut self) {
        let p = self.primary();
        if p.is_empty() {
            let w = self.word_at(p.head);
            if !w.is_empty() {
                let last = self.selections.len() - 1;
                self.selections[last] = Selection {
                    anchor: w.start,
                    head: w.end,
                };
            }
            return;
        }
        let needle = self.buffer.slice(p.range());
        let text = self.buffer.text().replace("\r\n", "\n");
        let chars: Vec<char> = text.chars().collect();
        let n: Vec<char> = needle.chars().collect();
        let taken: Vec<Range<usize>> = self.selections.iter().map(Selection::range).collect();
        let start = p.range().end;
        let total = chars.len();
        for k in 0..total {
            let at = (start + k) % total.max(1);
            if at + n.len() <= total
                && chars[at..at + n.len()] == n[..]
                && !taken.iter().any(|r| r.start == at)
            {
                self.selections.push(Selection {
                    anchor: at,
                    head: at + n.len(),
                });
                self.merge_selections();
                return;
            }
        }
    }

    fn indent(&mut self) {
        if self.selections.iter().all(Selection::is_empty) {
            let edits: Vec<Edit> = self
                .selections
                .iter()
                .map(|s| {
                    let col = self.display_col(self.buffer.pos(s.head));
                    let n = INDENT - col % INDENT;
                    Edit {
                        range: s.head..s.head,
                        text: " ".repeat(n),
                    }
                })
                .collect();
            self.apply_edits(edits, EditKind::Typing, true);
            return;
        }
        let edits: Vec<Edit> = self
            .lines_of_selections()
            .into_iter()
            .filter(|&l| !self.buffer.line(l).is_empty())
            .map(|l| {
                let at = self.buffer.offset(Pos::new(l, 0));
                Edit {
                    range: at..at,
                    text: " ".repeat(INDENT),
                }
            })
            .collect();
        self.shift_lines(edits);
    }

    fn outdent(&mut self) {
        let edits: Vec<Edit> = self
            .lines_of_selections()
            .into_iter()
            .filter_map(|l| {
                let line = self.buffer.line(l);
                let n = if line.starts_with('\t') {
                    1
                } else {
                    line.chars().take(INDENT).take_while(|c| *c == ' ').count()
                };
                (n > 0).then(|| {
                    let at = self.buffer.offset(Pos::new(l, 0));
                    Edit {
                        range: at..at + n,
                        text: String::new(),
                    }
                })
            })
            .collect();
        self.shift_lines(edits);
    }

    /// Applies line-start edits, keeping selections over the same text.
    fn shift_lines(&mut self, edits: Vec<Edit>) {
        if edits.is_empty() {
            return;
        }
        let first = edits
            .iter()
            .map(|e| self.buffer.pos(e.range.start).line)
            .min()
            .unwrap_or(0);
        let ranges = self.sels_as_ranges();
        let mapped = self.buffer.apply(edits.clone(), &ranges, EditKind::Other);
        // `apply` moves a position at a line start to after the inserted
        // indent; keep an anchor at column 0 there.
        self.selections = mapped
            .into_iter()
            .zip(ranges)
            .map(|(m, r)| {
                let keep_zero = |old: usize, new: usize| {
                    if self.buffer_pos_was_line_start(old, &edits) {
                        let p = self.buffer.pos(new);
                        self.buffer.offset(Pos::new(p.line, 0))
                    } else {
                        new
                    }
                };
                Selection {
                    anchor: keep_zero(r.start, m.start),
                    head: m.end,
                }
            })
            .collect();
        self.highlight.invalidate(first);
    }

    fn buffer_pos_was_line_start(&self, old: usize, edits: &[Edit]) -> bool {
        edits
            .iter()
            .any(|e| e.range.start == old && e.range.is_empty())
    }

    fn toggle_comment(&mut self) {
        let Some(prefix) = self.language().line_comment() else {
            return;
        };
        let lines: Vec<usize> = self
            .lines_of_selections()
            .into_iter()
            .filter(|&l| !self.buffer.line(l).trim().is_empty())
            .collect();
        if lines.is_empty() {
            return;
        }
        let all = lines
            .iter()
            .all(|&l| self.buffer.line(l).trim_start().starts_with(prefix));
        let min_indent = lines
            .iter()
            .map(|&l| self.first_non_blank(l))
            .min()
            .unwrap_or(0);
        let edits: Vec<Edit> = lines
            .iter()
            .map(|&l| {
                let start = self.buffer.offset(Pos::new(l, 0));
                if all {
                    let fnb = self.first_non_blank(l);
                    let rest = char_slice(self.buffer.line(l), fnb, usize::MAX);
                    let n =
                        prefix.chars().count() + usize::from(rest[prefix.len()..].starts_with(' '));
                    Edit {
                        range: start + fnb..start + fnb + n,
                        text: String::new(),
                    }
                } else {
                    Edit {
                        range: start + min_indent..start + min_indent,
                        text: format!("{prefix} "),
                    }
                }
            })
            .collect();
        self.apply_edits(edits, EditKind::Other, false);
    }

    fn line_block(&self) -> (usize, usize) {
        let lines = self.lines_of_selections();
        (lines[0], *lines.last().expect("one"))
    }

    fn duplicate_lines(&mut self) {
        let (a, z) = self.line_block();
        let text: Vec<&str> = (a..=z).map(|l| self.buffer.line(l)).collect();
        let block = text.join("\n");
        let at = self.buffer.offset(Pos::new(z, usize::MAX));
        let n = block.chars().count() + 1;
        let sels = self.selections.clone();
        self.buffer.apply(
            vec![Edit {
                range: at..at,
                text: format!("\n{block}"),
            }],
            &self.sels_as_ranges(),
            EditKind::Other,
        );
        // Selections move to the copy.
        self.selections = sels
            .iter()
            .map(|s| Selection {
                anchor: s.anchor + n,
                head: s.head + n,
            })
            .collect();
        self.highlight.invalidate(a);
    }

    fn move_lines(&mut self, down: bool) {
        let (a, z) = self.line_block();
        if (down && z + 1 >= self.buffer.line_count()) || (!down && a == 0) {
            return;
        }
        let block: Vec<String> = (a..=z).map(|l| self.buffer.line(l).to_owned()).collect();
        let (from, to, other, delta): (usize, usize, String, isize) = if down {
            let other = self.buffer.line(z + 1).to_owned();
            let n = other.chars().count() as isize + 1;
            (a, z + 1, other, n)
        } else {
            let other = self.buffer.line(a - 1).to_owned();
            let n = -(other.chars().count() as isize + 1);
            (a - 1, z, other, n)
        };
        let start = self.buffer.offset(Pos::new(from, 0));
        let end = self.buffer.offset(Pos::new(to, usize::MAX));
        let text = if down {
            format!("{other}\n{}", block.join("\n"))
        } else {
            format!("{}\n{other}", block.join("\n"))
        };
        let sels = self.selections.clone();
        self.buffer.apply(
            vec![Edit {
                range: start..end,
                text,
            }],
            &self.sels_as_ranges(),
            EditKind::Other,
        );
        self.selections = sels
            .iter()
            .map(|s| Selection {
                anchor: (s.anchor as isize + delta) as usize,
                head: (s.head as isize + delta) as usize,
            })
            .collect();
        self.highlight.invalidate(from);
    }

    fn delete_lines(&mut self) {
        let lines = self.lines_of_selections();
        // Contiguous blocks, deleted with their newline.
        let mut edits = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            let a = lines[i];
            let mut z = a;
            while i + 1 < lines.len() && lines[i + 1] == z + 1 {
                i += 1;
                z = lines[i];
            }
            i += 1;
            let (start, end) = if z + 1 < self.buffer.line_count() {
                (
                    self.buffer.offset(Pos::new(a, 0)),
                    self.buffer.offset(Pos::new(z + 1, 0)),
                )
            } else if a > 0 {
                (
                    self.buffer.offset(Pos::new(a - 1, usize::MAX)),
                    self.buffer.len(),
                )
            } else {
                (0, self.buffer.len())
            };
            edits.push(Edit {
                range: start..end,
                text: String::new(),
            });
        }
        self.apply_edits(edits, EditKind::Other, true);
    }

    /// Every match of the find query, as offsets.
    pub fn find_matches(&self) -> Vec<Range<usize>> {
        find_in(&self.buffer, &self.find)
    }

    /// Selects the next (or previous) match after the primary cursor.
    pub fn find_next(&mut self, backward: bool) -> Option<Range<usize>> {
        let matches = self.find_matches();
        let at = self.primary().range();
        let hit = if backward {
            matches
                .iter()
                .rev()
                .find(|m| m.start < at.start)
                .or(matches.last())
        } else {
            matches
                .iter()
                .find(|m| m.start > at.start || (m.start == at.start && at.is_empty()))
                .or(matches.first())
        }?
        .clone();
        self.selections = vec![Selection {
            anchor: hit.start,
            head: hit.end,
        }];
        self.center();
        Some(hit)
    }

    /// Replaces the current match (when selected) and finds the next.
    pub fn replace_one(&mut self) -> bool {
        let sel = self.primary().range();
        let is_match = self.find_matches().contains(&sel);
        if is_match {
            let text = self.find.replace.clone();
            self.apply_edits(vec![Edit { range: sel, text }], EditKind::Other, true);
        }
        self.find_next(false);
        is_match
    }

    /// Replaces every match; returns how many.
    pub fn replace_all(&mut self) -> usize {
        let matches = self.find_matches();
        let n = matches.len();
        let text = self.find.replace.clone();
        let edits = matches
            .into_iter()
            .map(|range| Edit {
                range,
                text: text.clone(),
            })
            .collect();
        self.apply_edits(edits, EditKind::Other, true);
        if let Some(last) = self.selections.last().copied() {
            self.selections = vec![last];
        }
        n
    }

    /// The file changed on disk: reload it when the buffer has no unsaved
    /// changes. Returns whether it reloaded.
    pub fn reload_if_changed(&mut self) -> Result<bool, String> {
        let mtime = std::fs::metadata(&self.path)
            .and_then(|m| m.modified())
            .ok();
        if mtime.is_none() || mtime == self.disk_mtime {
            return Ok(false);
        }
        if self.buffer.is_dirty() {
            return Ok(false);
        }
        let text = std::fs::read_to_string(&self.path).map_err(|e| e.to_string())?;
        if text.replace("\r\n", "\n") != self.buffer.text().replace("\r\n", "\n") {
            let head = self.primary().head;
            self.buffer.set_text(&text);
            self.buffer.mark_saved();
            let at = head.min(self.buffer.len());
            self.selections = vec![Selection::caret(at)];
            self.highlight.invalidate(0);
        }
        self.disk_mtime = mtime;
        Ok(true)
    }
}

/// Every match of `find` in `buffer`.
pub fn find_in(buffer: &Buffer, find: &FindState) -> Vec<Range<usize>> {
    if find.query.is_empty() {
        return Vec::new();
    }
    let fold = |s: &str| {
        if find.case_sensitive {
            s.to_owned()
        } else {
            s.to_lowercase()
        }
    };
    let query: Vec<char> = fold(&find.query).chars().collect();
    let mut out = Vec::new();
    let mut base = 0;
    for line in buffer.lines() {
        let folded: Vec<char> = if find.case_sensitive {
            line.chars().collect()
        } else {
            // Lowercasing can change lengths; fall back per char.
            line.chars()
                .map(|c| c.to_lowercase().next().unwrap_or(c))
                .collect()
        };
        let n = query.len();
        let mut k = 0;
        while k + n <= folded.len() {
            if folded[k..k + n] == query[..] {
                let ok = !find.whole_word
                    || ((k == 0 || !is_word(folded[k - 1]))
                        && (k + n == folded.len() || !is_word(folded[k + n])));
                if ok {
                    out.push(base + k..base + k + n);
                    k += n.max(1);
                    continue;
                }
            }
            k += 1;
        }
        base += folded.len() + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str) -> CodeEditor {
        CodeEditor::new("x.rs", text)
    }

    fn at(e: &mut CodeEditor, line: usize, col: usize) {
        e.run(CodeCommand::Click {
            line,
            col,
            clicks: 1,
            extend: false,
            add: false,
        });
    }

    fn ty(e: &mut CodeEditor, s: &str) {
        for c in s.chars() {
            if c == '\n' {
                e.run(CodeCommand::Newline);
            } else {
                e.run(CodeCommand::Type {
                    text: c.to_string(),
                });
            }
        }
    }

    #[test]
    fn typing_pairs_and_auto_indent() {
        let mut e = ed("");
        ty(&mut e, "fn main() {\nlet x = (1, 2);");
        assert_eq!(e.text(), "fn main() {\n    let x = (1, 2);\n}");
        // Typing a closer that is already there steps over it.
        let mut p = ed("");
        ty(&mut p, "f(x)");
        assert_eq!(p.text(), "f(x)");
        // Typing after stepping over `)` is a new undo step.
        e.run(CodeCommand::Undo);
        assert_eq!(e.text(), "fn main() {\n    let x = (1, 2)\n}");
        e.run(CodeCommand::Undo);
        assert_eq!(e.text(), "fn main() {\n    \n}");
    }

    #[test]
    fn enter_between_braces_opens_a_block() {
        let mut e = ed("fn f() {}");
        at(&mut e, 0, 8);
        e.run(CodeCommand::Newline);
        assert_eq!(e.text(), "fn f() {\n    \n}");
        assert_eq!(e.cursor(), Pos::new(1, 4));
    }

    #[test]
    fn backspace_deletes_pairs_and_indents() {
        let mut e = ed("");
        ty(&mut e, "(");
        assert_eq!(e.text(), "()");
        e.run(CodeCommand::Backspace);
        assert_eq!(e.text(), "");
        let mut e = ed("        x");
        at(&mut e, 0, 8);
        e.run(CodeCommand::Backspace);
        assert_eq!(e.text(), "    x");
    }

    #[test]
    fn multi_cursor_editing() {
        let mut e = ed("let a = 1;\nlet a2 = a;\nprint(a);");
        at(&mut e, 0, 4);
        e.run(CodeCommand::AddNextOccurrence); // selects `a`
        e.run(CodeCommand::AddNextOccurrence); // `a` in `a2`
        e.run(CodeCommand::AddNextOccurrence);
        assert_eq!(e.selections.len(), 3);
        e.run(CodeCommand::Type { text: "b".into() });
        assert_eq!(e.text(), "let b = 1;\nlet b2 = b;\nprint(a);");
        e.run(CodeCommand::Undo);
        assert_eq!(e.text(), "let a = 1;\nlet a2 = a;\nprint(a);");
    }

    #[test]
    fn add_cursor_below_and_type() {
        let mut e = ed("a\nb\nc");
        at(&mut e, 0, 0);
        e.run(CodeCommand::AddCursor { down: true });
        e.run(CodeCommand::AddCursor { down: true });
        e.run(CodeCommand::Type { text: "-".into() });
        assert_eq!(e.text(), "-a\n-b\n-c");
    }

    #[test]
    fn comment_indent_duplicate_move_delete() {
        let mut e = ed("fn a() {\n    x();\n}");
        e.run(CodeCommand::SelectAll);
        e.run(CodeCommand::ToggleComment);
        assert_eq!(e.text(), "// fn a() {\n//     x();\n// }");
        e.run(CodeCommand::ToggleComment);
        assert_eq!(e.text(), "fn a() {\n    x();\n}");
        e.run(CodeCommand::Indent);
        assert_eq!(e.text(), "    fn a() {\n        x();\n    }");
        e.run(CodeCommand::Outdent);
        assert_eq!(e.text(), "fn a() {\n    x();\n}");
        at(&mut e, 1, 2);
        e.run(CodeCommand::DuplicateLines);
        assert_eq!(e.text(), "fn a() {\n    x();\n    x();\n}");
        assert_eq!(e.cursor(), Pos::new(2, 2));
        e.run(CodeCommand::MoveLines { down: false });
        e.run(CodeCommand::MoveLines { down: false });
        assert_eq!(e.text(), "    x();\nfn a() {\n    x();\n}");
        e.run(CodeCommand::DeleteLines);
        assert_eq!(e.text(), "fn a() {\n    x();\n}");
    }

    #[test]
    fn word_moves_and_selection() {
        let mut e = ed("foo.bar(baz)");
        at(&mut e, 0, 0);
        e.run(CodeCommand::Move {
            motion: Motion::WordRight,
            select: false,
        });
        assert_eq!(e.cursor().col, 3);
        e.run(CodeCommand::Move {
            motion: Motion::WordRight,
            select: true,
        });
        assert_eq!(e.selected_text(), ".");
        e.run(CodeCommand::Click {
            line: 0,
            col: 5,
            clicks: 2,
            extend: false,
            add: false,
        });
        assert_eq!(e.selected_text(), "bar");
        e.run(CodeCommand::Move {
            motion: Motion::LineEnd,
            select: false,
        });
        e.run(CodeCommand::Move {
            motion: Motion::MatchingBracket,
            select: false,
        });
        assert_eq!(e.cursor().col, 7);
    }

    #[test]
    fn vertical_moves_keep_the_goal_column() {
        let mut e = ed("abcdef\nab\nabcdef");
        at(&mut e, 0, 5);
        e.run(CodeCommand::Move {
            motion: Motion::Down,
            select: false,
        });
        assert_eq!(e.cursor(), Pos::new(1, 2));
        e.run(CodeCommand::Move {
            motion: Motion::Down,
            select: false,
        });
        assert_eq!(e.cursor(), Pos::new(2, 5));
    }

    #[test]
    fn find_and_replace() {
        let mut e = ed("Spin spin SPIN spinner");
        e.find.query = "spin".into();
        assert_eq!(e.find_matches().len(), 4);
        e.find.whole_word = true;
        assert_eq!(e.find_matches().len(), 3);
        e.find.case_sensitive = true;
        assert_eq!(e.find_matches(), vec![5..9]);
        e.find.case_sensitive = false;
        e.find.replace = "turn".into();
        assert_eq!(e.replace_all(), 3);
        assert_eq!(e.text(), "turn turn turn spinner");
    }

    #[test]
    fn copy_cut_paste() {
        let mut e = ed("one\ntwo");
        at(&mut e, 0, 1);
        assert_eq!(e.copy_text(), "one\n");
        let cut = e.cut();
        assert_eq!(cut, "one\n");
        assert_eq!(e.text(), "two");
        e.paste("x");
        assert!(e.text().contains('x'));
    }

    #[test]
    fn closing_brace_outdents() {
        let mut e = ed("fn f() {\n    x\n    ");
        at(&mut e, 2, 4);
        ty(&mut e, "}");
        assert_eq!(e.text(), "fn f() {\n    x\n}");
    }
}
