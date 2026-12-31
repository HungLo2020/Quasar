//! A document with cursors, edited by commands.
use crate::document::{Document, Edit, EditKind, Pos};
use crate::map::{Follow, PositionMap};
use crate::search::Search;
use crate::selection::{MAX_SELECTIONS, Selection, merge_selections};
use crate::typing::{self, Pairs, Typed};
use serde::{Deserialize, Serialize};
use std::ops::{Range, RangeInclusive};

/// Where a cursor moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    /// The first character that is not a space, then column 0.
    LineStart,
    LineEnd,
    PageUp,
    PageDown,
    DocStart,
    DocEnd,
    /// The bracket matching the one at the cursor.
    MatchingBracket,
}

/// Every editing command. A key, a menu, a script and an agent use the same
/// ones; as JSON they are `{"op": "type", "text": "x"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TextCommand {
    /// Types text at every cursor, pairing brackets and quotes.
    Type {
        text: String,
    },
    /// Inserts text exactly as it is (a paste, a completion).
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
        /// Keep what is selected and extend it.
        #[serde(default)]
        select: bool,
    },
    SelectAll,
    /// Selects the cursor's line, then the next one too.
    SelectLine,
    /// Selects the word at the cursor, then adds a cursor at each next
    /// place the selected text occurs.
    AddNextOccurrence,
    /// A cursor at every place the selected text (or the word at the
    /// cursor) occurs.
    SelectAllOccurrences,
    /// Adds a cursor on the line above or below.
    AddCursor {
        down: bool,
    },
    /// Selects a rectangle of text: one selection on each line.
    SelectRectangle {
        from: Pos,
        to: Pos,
    },
    /// Back to one cursor.
    Collapse,
    Indent,
    Outdent,
    /// Comments the selected lines, or uncomments them when all are.
    ToggleComment,
    DuplicateLines,
    MoveLines {
        down: bool,
    },
    DeleteLines,
    Undo,
    Redo,
    /// Puts the cursor somewhere. Two clicks select a word and three a
    /// line; `add` keeps the other cursors (or removes one that is already
    /// there) and `extend` extends the selection.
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
    /// Drags the newest selection's end.
    Drag {
        line: usize,
        col: usize,
    },
    /// Goes to a line, counted from 1.
    GoToLine {
        line: usize,
    },
    /// Makes several replacements as one undo step (a formatter, a rename).
    Replace {
        edits: Vec<ReplaceEdit>,
    },
}

/// A replacement by position, for [`TextCommand::Replace`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaceEdit {
    pub start: Pos,
    pub end: Pos,
    pub text: String,
}

/// How typing and indenting work in this text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorOptions {
    /// Columns of one indentation level.
    pub indent: usize,
    /// Indent with tab characters instead of spaces.
    pub tabs: bool,
    /// Columns between tab stops.
    pub tab_width: usize,
    pub pairs: Pairs,
    /// Enter after a colon indents, as in Python.
    pub indent_after_colon: bool,
    /// What starts a comment, for [`TextCommand::ToggleComment`].
    pub line_comment: Option<String>,
    /// Lines [`Motion::PageUp`] and [`Motion::PageDown`] move by.
    pub page: usize,
}

impl Default for EditorOptions {
    fn default() -> Self {
        Self {
            indent: 4,
            tabs: false,
            tab_width: 4,
            pairs: Pairs::default(),
            indent_after_colon: false,
            line_comment: None,
            page: 20,
        }
    }
}

impl EditorOptions {
    /// One level of indentation.
    pub fn indent_unit(&self) -> String {
        if self.tabs {
            "\t".into()
        } else {
            " ".repeat(self.indent)
        }
    }
}

/// What to find and what to replace it with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FindState {
    #[serde(flatten)]
    pub search: Search,
    pub replace: String,
}

/// A document and its cursors. Everything a person does goes through
/// [`TextEditor::run`].
#[derive(Clone, Debug)]
pub struct TextEditor {
    document: Document,
    /// The newest one, the primary, is last. Never empty.
    selections: Vec<Selection>,
    /// Screen column aimed for across vertical moves.
    goal: Option<usize>,
    pub options: EditorOptions,
}

impl Default for TextEditor {
    fn default() -> Self {
        Self::new(Document::default())
    }
}

impl TextEditor {
    pub fn new(document: Document) -> Self {
        Self {
            document,
            selections: vec![Selection::default()],
            goal: None,
            options: EditorOptions::default(),
        }
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    /// The document, to save it or change its format. After editing it
    /// here, put the cursors where they belong with
    /// [`TextEditor::set_selections`].
    pub fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    /// The cursors; the primary one is last.
    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    /// Replaces the cursors: clamped into the text, joined where they
    /// overlap, the last one primary. None at all leaves one at the start.
    pub fn set_selections(&mut self, mut selections: Vec<Selection>) {
        for s in &mut selections {
            s.anchor = self.document.floor(s.anchor);
            s.head = self.document.floor(s.head);
        }
        merge_selections(&mut selections);
        if selections.is_empty() {
            selections.push(Selection::default());
        }
        self.selections = selections;
        self.goal = None;
    }

    /// The newest cursor.
    pub fn primary(&self) -> Selection {
        *self.selections.last().expect("never empty")
    }

    /// Where the newest cursor is.
    pub fn cursor(&self) -> Pos {
        self.document.pos(self.primary().head)
    }

    /// The text of the newest selection.
    pub fn selected_text(&self) -> String {
        self.document.slice(self.primary().range()).into_owned()
    }

    /// What Copy puts on the clipboard: every selection, one to a line, or
    /// the cursors' whole lines when nothing is selected.
    pub fn copy_text(&self) -> String {
        let mut ranges: Vec<Range<usize>> = self.selections.iter().map(Selection::range).collect();
        ranges.sort_by_key(|r| r.start);
        if ranges.iter().all(Range::is_empty) {
            let mut lines: Vec<usize> = ranges
                .iter()
                .map(|r| self.document.line_of(r.start))
                .collect();
            lines.dedup();
            return lines
                .into_iter()
                .map(|l| format!("{}\n", self.document.line(l)))
                .collect();
        }
        let texts: Vec<_> = ranges.into_iter().map(|r| self.document.slice(r)).collect();
        texts.join("\n")
    }

    /// Cut: deletes what [`TextEditor::copy_text`] gives and returns it.
    pub fn cut(&mut self) -> String {
        let text = self.copy_text();
        if self.selections.iter().all(Selection::is_empty) {
            self.run(TextCommand::DeleteLines);
        } else {
            self.run(TextCommand::Insert {
                text: String::new(),
            });
        }
        text
    }

    /// Paste: one line for each cursor when there are as many lines as
    /// cursors, else the whole text at each.
    pub fn paste(&mut self, text: &str) {
        let text = crate::format::normalize(text).0;
        let lines: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
        if self.selections.len() < 2 || lines.len() != self.selections.len() {
            self.run(TextCommand::Insert { text: text.into() });
            return;
        }
        let mut order: Vec<usize> = (0..lines.len()).collect();
        order.sort_by_key(|&i| self.selections[i].range().start);
        let mut typed = vec![Typed::plain(0..0, ""); lines.len()];
        for (line, i) in lines.into_iter().zip(order) {
            typed[i] = Typed::plain(self.selections[i].range(), line);
        }
        self.put(typed, EditKind::Other);
        self.goal = None;
    }

    /// Runs one command; returns whether the text changed.
    pub fn run(&mut self, command: TextCommand) -> bool {
        self.run_with(command, &|_| false)
    }

    /// [`TextEditor::run`] knowing which offsets are in strings and
    /// comments, so [`Motion::MatchingBracket`] passes over brackets there.
    pub fn run_with(&mut self, command: TextCommand, quoted: &dyn Fn(usize) -> bool) -> bool {
        let before = self.document.version();
        let goal = self.goal.take();
        use TextCommand as C;
        match command {
            C::Type { text } => self.type_text(&text),
            C::Insert { text } => {
                let text = crate::format::normalize(&text).0;
                let typed = self.typed(|_, r| Typed::plain(r, &text));
                self.put(typed, EditKind::Other);
            }
            C::Newline => {
                let unit = self.options.indent_unit();
                let colon = self.options.indent_after_colon;
                let typed = self.typed(|d, r| typing::enter(d, r, &unit, colon));
                self.put(typed, EditKind::Other);
            }
            C::Backspace => self.backspace(),
            C::Delete => self.delete(Motion::Right),
            C::DeleteWordLeft => self.delete(Motion::WordLeft),
            C::DeleteWordRight => self.delete(Motion::WordRight),
            C::Move { motion, select } => self.move_cursors(motion, select, goal, quoted),
            C::SelectAll => self.selections = vec![Selection::of(0..self.document.len())],
            C::SelectLine => {
                let d = &self.document;
                let lines = |s: &Selection| {
                    let r = lines_of(d, s);
                    // A line that is selected already takes the next one in.
                    let full = !s.is_empty() && s.range().end == d.line_start(r.end() + 1);
                    let end = r.end() + 1 + usize::from(full);
                    Selection::of(d.line_start(*r.start())..d.line_start(end))
                };
                let selections = self.selections.iter().map(lines).collect();
                self.set_selections(selections);
            }
            C::AddNextOccurrence => self.add_next_occurrence(),
            C::SelectAllOccurrences => self.select_all_occurrences(),
            C::AddCursor { down } => {
                // From the outermost cursor on that side.
                let heads = self.selections.iter().map(|s| s.head);
                let edge = if down { heads.max() } else { heads.min() }.expect("never empty");
                let motion = if down { Motion::Down } else { Motion::Up };
                let (at, goal) = self.moved(edge, motion, goal, quoted);
                if self.document.line_of(at) != self.document.line_of(edge)
                    && self.selections.len() < MAX_SELECTIONS
                {
                    self.selections.push(Selection::caret(at));
                    merge_selections(&mut self.selections);
                }
                self.goal = goal;
            }
            C::SelectRectangle { from, to } => self.select_rectangle(from, to),
            C::Collapse => self.selections = vec![Selection::caret(self.primary().head)],
            C::Indent => self.indent(),
            C::Outdent => self.outdent(),
            C::ToggleComment => self.toggle_comment(),
            C::DuplicateLines => self.duplicate_lines(),
            C::MoveLines { down } => self.move_lines(down),
            C::DeleteLines => self.delete_lines(),
            C::Undo => {
                if let Some(selections) = self.document.undo() {
                    self.set_selections(selections);
                }
            }
            C::Redo => {
                if let Some(selections) = self.document.redo() {
                    self.set_selections(selections);
                }
            }
            C::Click {
                line,
                col,
                clicks,
                extend,
                add,
            } => self.click(Pos::new(line, col), clicks, extend, add),
            C::Drag { line, col } => {
                let at = self.document.offset(Pos::new(line, col));
                if let Some(primary) = self.selections.last_mut() {
                    primary.head = at;
                }
            }
            C::GoToLine { line } => {
                let line = line.clamp(1, self.document.line_count()) - 1;
                let at = typing::first_non_blank(&self.document, line);
                self.selections = vec![Selection::caret(self.document.offset(at))];
            }
            C::Replace { edits } => {
                let edits: Vec<Edit> = edits
                    .into_iter()
                    .map(|e| {
                        let start = self.document.offset(e.start);
                        Edit::new(start..self.document.offset(e.end).max(start), e.text)
                    })
                    .collect();
                self.edit(&edits, EditKind::Other);
            }
        }
        let changed = self.document.version() != before;
        if !changed {
            // The cursors moved: typing on starts a new undo step.
            self.document.end_step();
        }
        changed
    }

    // ----- Editing at every cursor -----

    fn typed(&self, f: impl Fn(&Document, Range<usize>) -> Typed) -> Vec<Typed> {
        self.selections
            .iter()
            .map(|s| f(&self.document, s.range()))
            .collect()
    }

    /// Makes one edit for each cursor, in the cursors' order, and puts each
    /// cursor where its edit says.
    /// Returns whether it did.
    fn put(&mut self, typed: Vec<Typed>, kind: EditKind) -> bool {
        let typed = join_overlaps(typed);
        let edits: Vec<Edit> = typed.iter().map(|t| t.edit.clone()).collect();
        // Refused only when the text would pass 1 GiB: nothing changes.
        let Ok(placed) = self.document.apply(&edits, &self.selections, kind) else {
            return false;
        };
        self.selections = typed
            .iter()
            .zip(placed)
            .map(|(t, r)| {
                let head = r.start + t.head;
                Selection {
                    anchor: t.anchor.map_or(head, |a| r.start + a),
                    head,
                }
            })
            .collect();
        merge_selections(&mut self.selections);
        self.document.set_selections_after(&self.selections);
        true
    }

    /// Makes edits that are not at the cursors, which stay with their text.
    fn edit(&mut self, edits: &[Edit], kind: EditKind) {
        let version = self.document.version();
        if self.document.apply(edits, &self.selections, kind).is_err() {
            return;
        }
        if let Some(mut map) = self.document.map_since(version) {
            for s in &mut self.selections {
                *s = map.selection(*s);
            }
        } else {
            for s in &mut self.selections {
                s.anchor = self.document.floor(s.anchor);
                s.head = self.document.floor(s.head);
            }
        }
        merge_selections(&mut self.selections);
        self.document.set_selections_after(&self.selections);
    }

    fn type_text(&mut self, text: &str) {
        let text = crate::format::normalize(text).0;
        let mut chars = text.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        let pairs = self.options.pairs.clone();
        let typed = self.typed(|d, r| {
            // Stepping over a closer wins over lining one up.
            let line_up = single
                .filter(|&c| r.is_empty() && d.char_at(r.start) != Some(c))
                .and_then(|c| typing::line_up_closer(d, r.start, c));
            line_up.unwrap_or_else(|| typing::type_text(d, r, &text, &pairs))
        });
        if typed.iter().all(|t| t.edit.text.is_empty()) && !text.is_empty() {
            // Every cursor steps over what is there: nothing to undo.
            for (s, t) in self.selections.iter_mut().zip(typed) {
                *s = Selection::caret(t.edit.range.start + t.head);
            }
            return;
        }
        let wraps = typed.iter().any(|t| t.anchor.is_some());
        let kind = if wraps {
            EditKind::Other
        } else {
            EditKind::Typing
        };
        self.put(typed, kind);
    }

    fn backspace(&mut self) {
        let options = self.options.clone();
        let some = self.selections.iter().any(|s| !s.is_empty());
        let typed = self.typed(|d, r| {
            let at = r.start;
            if some || at == 0 {
                return Typed::plain(r, "");
            }
            if let Some(pair) = typing::pair_around(d, at, &options.pairs) {
                return Typed::plain(pair, "");
            }
            // In leading spaces: back to the previous indentation stop.
            let line = d.line_start(d.line_of(at));
            let before = d.slice(line..at);
            if !before.is_empty() && !options.tabs && before.bytes().all(|b| b == b' ') {
                let back = (before.len() - 1) % options.indent.max(1) + 1;
                return Typed::plain(at - back..at, "");
            }
            // One code point at a time, so an accent typed last goes first.
            let size = d.char_before(at).map_or(0, char::len_utf8);
            let start = if size > 1 && d.char_before(at).is_some_and(is_joined) {
                d.previous_grapheme(at)
            } else {
                at - size
            };
            Typed::plain(start..at, "")
        });
        self.put(typed, EditKind::Deleting);
    }

    fn delete(&mut self, motion: Motion) {
        let some = self.selections.iter().any(|s| !s.is_empty());
        let typed = self.typed(|d, r| {
            let at = r.start;
            match motion {
                _ if some => Typed::plain(r, ""),
                Motion::WordLeft => Typed::plain(typing::word_left(d, at)..at, ""),
                Motion::WordRight => Typed::plain(at..typing::word_right(d, at), ""),
                _ => Typed::plain(at..d.next_grapheme(at), ""),
            }
        });
        self.put(typed, EditKind::Deleting);
    }

    // ----- Moving -----

    /// Where `motion` takes a cursor at `at`, and the column it aims for.
    fn moved(
        &self,
        at: usize,
        motion: Motion,
        goal: Option<usize>,
        quoted: &dyn Fn(usize) -> bool,
    ) -> (usize, Option<usize>) {
        let d = &self.document;
        let vertical = |lines: isize| {
            let col = goal.unwrap_or_else(|| d.display_col(at, self.options.tab_width));
            let line = d.line_of(at);
            let last = d.line_count() - 1;
            let to = line.saturating_add_signed(lines).min(last);
            let to = if to == line && lines < 0 {
                0
            } else if to == line {
                d.len()
            } else {
                d.offset_at_display_col(to, col, self.options.tab_width)
            };
            (to, Some(col))
        };
        let page = self.options.page.max(2) as isize - 1;
        let line = d.line_of(at);
        let to = match motion {
            Motion::Up => return vertical(-1),
            Motion::Down => return vertical(1),
            Motion::PageUp => return vertical(-page),
            Motion::PageDown => return vertical(page),
            Motion::Left => d.previous_grapheme(at),
            Motion::Right => d.next_grapheme(at),
            Motion::WordLeft => typing::word_left(d, at),
            Motion::WordRight => typing::word_right(d, at),
            Motion::LineStart => {
                let text = d.offset(typing::first_non_blank(d, line));
                if at == text { d.line_start(line) } else { text }
            }
            Motion::LineEnd => d.line_range(line).end,
            Motion::DocStart => 0,
            Motion::DocEnd => d.len(),
            Motion::MatchingBracket => {
                typing::matching_bracket(d, at, quoted).map_or(at, |(_, partner)| partner)
            }
        };
        (to, None)
    }

    fn move_cursors(
        &mut self,
        motion: Motion,
        select: bool,
        goal: Option<usize>,
        quoted: &dyn Fn(usize) -> bool,
    ) {
        let one = self.selections.len() == 1;
        let mut next_goal = None;
        let mut selections = Vec::with_capacity(self.selections.len());
        for s in &self.selections {
            // Left and Right first go to that end of a selection.
            if !select && !s.is_empty() && matches!(motion, Motion::Left | Motion::Right) {
                let r = s.range();
                let left = motion == Motion::Left;
                selections.push(Selection::caret(if left { r.start } else { r.end }));
                continue;
            }
            // With several cursors each keeps its own column.
            let (head, aim) = self.moved(s.head, motion, goal.filter(|_| one), quoted);
            next_goal = aim.filter(|_| one);
            selections.push(Selection {
                anchor: if select { s.anchor } else { head },
                head,
            });
        }
        self.selections = selections;
        merge_selections(&mut self.selections);
        self.goal = next_goal;
    }

    fn click(&mut self, pos: Pos, clicks: u32, extend: bool, add: bool) {
        let d = &self.document;
        let at = d.offset(pos);
        let new = match clicks {
            2 => Selection::of(typing::word_at(d, at)),
            3.. => {
                let line = d.line_of(at);
                Selection::of(d.line_start(line)..d.line_start(line + 1))
            }
            _ if extend => Selection {
                anchor: self.primary().anchor,
                head: at,
            },
            _ => Selection::caret(at),
        };
        if extend {
            self.selections.pop();
        } else if !add {
            self.selections.clear();
        } else if clicks < 2 && self.selections.len() > 1 {
            // Clicking a cursor again takes it away.
            let had = self.selections.len();
            self.selections.retain(|s| *s != new);
            if self.selections.len() < had {
                return;
            }
        }
        self.selections.push(new);
        merge_selections(&mut self.selections);
    }

    // ----- Occurrences and columns -----

    fn occurrence_search(&self) -> Search {
        Search {
            query: self.selected_text(),
            case_sensitive: true,
            ..Search::default()
        }
    }

    /// Selects the word at the primary cursor; false when it already had a
    /// selection or there is no word.
    fn select_word(&mut self) -> bool {
        let word = typing::word_at(&self.document, self.primary().head);
        let select = self.primary().is_empty() && !word.is_empty();
        if select && let Some(primary) = self.selections.last_mut() {
            *primary = Selection::of(word);
        }
        select
    }

    fn add_next_occurrence(&mut self) {
        if self.select_word() || self.primary().is_empty() {
            return;
        }
        if self.selections.len() >= MAX_SELECTIONS {
            return;
        }
        let search = self.occurrence_search();
        let rope = self.document.rope();
        let mut taken: Vec<usize> = self.selections.iter().map(|s| s.range().start).collect();
        taken.sort_unstable();
        let mut from = self.primary().range().end;
        // Past every occurrence that has a cursor, at most.
        for _ in 0..=taken.len() {
            let Ok(Some(found)) = search.find_next(rope, from) else {
                return;
            };
            if taken.binary_search(&found.start).is_err() {
                self.selections.push(Selection::of(found));
                merge_selections(&mut self.selections);
                return;
            }
            from = found.end;
        }
    }

    fn select_all_occurrences(&mut self) {
        self.select_word();
        let primary = self.primary();
        if primary.is_empty() {
            return;
        }
        let mut room = MAX_SELECTIONS;
        let found =
            self.occurrence_search()
                .find_all(self.document.rope(), 0..self.document.len(), |_| {
                    room -= 1;
                    room > 0
                });
        self.selections = found
            .unwrap_or_default()
            .into_iter()
            .map(Selection::of)
            .filter(|s| s.range() != primary.range())
            .collect();
        self.selections.push(primary);
        merge_selections(&mut self.selections);
    }

    fn select_rectangle(&mut self, from: Pos, to: Pos) {
        let (d, tab) = (&self.document, self.options.tab_width);
        let col = |p: Pos| d.display_col(d.offset(p), tab);
        let (a, b) = (col(from), col(to));
        let last = d.line_count() - 1;
        let (first, end) = (from.line.min(last), to.line.min(last));
        let row = |line: usize| Selection {
            anchor: d.offset_at_display_col(line, a, tab),
            head: d.offset_at_display_col(line, b, tab),
        };
        // The primary cursor is on the line dragged to.
        let rows = first.abs_diff(end).min(MAX_SELECTIONS - 1);
        self.selections = (0..=rows)
            .rev()
            .map(|i| row(if first <= end { end - i } else { end + i }))
            .collect();
    }

    // ----- Lines -----

    /// The lines the selections touch, in order.
    fn lines(&self) -> Vec<usize> {
        let mut lines: Vec<usize> = self
            .selections
            .iter()
            .flat_map(|s| lines_of(&self.document, s))
            .collect();
        lines.sort_unstable();
        lines.dedup();
        lines
    }

    fn indent(&mut self) {
        let options = self.options.clone();
        if self.selections.iter().all(Selection::is_empty) {
            let typed = self.typed(|d, r| {
                if options.tabs {
                    return Typed::plain(r, "\t");
                }
                let indent = options.indent.max(1);
                let col = d.display_col(r.start, options.tab_width);
                Typed::plain(r, &" ".repeat(indent - col % indent))
            });
            self.put(typed, EditKind::Typing);
            return;
        }
        let unit = options.indent_unit();
        let edits: Vec<Edit> = self
            .lines()
            .into_iter()
            .filter(|&l| !self.document.line_range(l).is_empty())
            .map(|l| Edit::insert(self.document.line_start(l), unit.as_str()))
            .collect();
        self.shift_lines(&edits);
    }

    fn outdent(&mut self) {
        let edits: Vec<Edit> = self
            .lines()
            .into_iter()
            .filter_map(|l| {
                let line = self.document.line(l);
                let n = if line.starts_with('\t') {
                    1
                } else {
                    let spaces = line.bytes().take_while(|b| *b == b' ').count();
                    spaces.min(self.options.indent)
                };
                let start = self.document.line_start(l);
                (n > 0).then(|| Edit::delete(start..start + n))
            })
            .collect();
        self.shift_lines(&edits);
    }

    /// Changes at line starts; a selection starting at one keeps covering
    /// the whole line.
    fn shift_lines(&mut self, edits: &[Edit]) {
        let old = self.selections.clone();
        let version = self.document.version();
        if self
            .document
            .apply(edits, &self.selections, EditKind::Other)
            .is_err()
        {
            return;
        }
        let mut map = self.document.map_since(version).unwrap_or_default();
        self.selections = old
            .into_iter()
            .map(|s| {
                let r = s.range();
                let start = if s.is_empty() {
                    Follow::After
                } else {
                    Follow::Before
                };
                let start = map.map(start, r.start).unwrap_or(r.start);
                let end = map.map(Follow::After, r.end).unwrap_or(r.end);
                let end = if r.end == r.start { start } else { end };
                if s.head >= s.anchor {
                    Selection::of(start..end)
                } else {
                    Selection {
                        anchor: end,
                        head: start,
                    }
                }
            })
            .collect();
        self.document.set_selections_after(&self.selections);
    }

    fn toggle_comment(&mut self) {
        let Some(prefix) = self.options.line_comment.clone() else {
            return;
        };
        let d = &self.document;
        let lines: Vec<(usize, String)> = self
            .lines()
            .into_iter()
            .map(|l| (d.line_start(l), d.line(l).into_owned()))
            .filter(|(_, line)| !line.trim().is_empty())
            .collect();
        let indent = |line: &str| line.len() - line.trim_start().len();
        let Some(least) = lines.iter().map(|(_, line)| indent(line)).min() else {
            return;
        };
        let all = lines
            .iter()
            .all(|(_, line)| line.trim_start().starts_with(&prefix));
        let edits: Vec<Edit> = lines
            .iter()
            .map(|(start, line)| {
                if all {
                    let at = start + indent(line);
                    let space = line.trim_start()[prefix.len()..].starts_with(' ');
                    Edit::delete(at..at + prefix.len() + usize::from(space))
                } else {
                    Edit::insert(start + least, format!("{prefix} "))
                }
            })
            .collect();
        self.edit(&edits, EditKind::Other);
    }

    /// The first and last line the selections touch.
    fn line_block(&self) -> (usize, usize) {
        let lines = self.lines();
        (lines[0], lines[lines.len() - 1])
    }

    fn duplicate_lines(&mut self) {
        let (first, last) = self.line_block();
        let block = self.document.line_start(first)..self.document.line_range(last).end;
        let copy = format!("\n{}", self.document.slice(block.clone()));
        let by = copy.len() as isize;
        self.apply_shifted(Edit::insert(block.end, copy), by);
    }

    fn move_lines(&mut self, down: bool) {
        let (first, last) = self.line_block();
        let d = &self.document;
        if (down && last + 1 == d.line_count()) || (!down && first == 0) {
            return;
        }
        let block = d.slice(d.line_start(first)..d.line_range(last).end);
        let (edit, by) = if down {
            let other = d.line(last + 1);
            let range = d.line_start(first)..d.line_range(last + 1).end;
            let by = other.len() as isize + 1;
            (Edit::new(range, format!("{other}\n{block}")), by)
        } else {
            let other = d.line(first - 1);
            let range = d.line_start(first - 1)..d.line_range(last).end;
            let by = -(other.len() as isize) - 1;
            (Edit::new(range, format!("{block}\n{other}")), by)
        };
        self.apply_shifted(edit, by);
    }

    /// Makes an edit that moves the selected lines by `by` bytes.
    fn apply_shifted(&mut self, edit: Edit, by: isize) {
        if self
            .document
            .apply(&[edit], &self.selections, EditKind::Other)
            .is_err()
        {
            return;
        }
        for s in &mut self.selections {
            s.anchor = s.anchor.saturating_add_signed(by);
            s.head = s.head.saturating_add_signed(by);
        }
        self.document.set_selections_after(&self.selections);
    }

    fn delete_lines(&mut self) {
        let d = &self.document;
        let lines = self.lines();
        let edits: Vec<Edit> = lines
            .chunk_by(|a, b| a + 1 == *b)
            .map(|block| {
                let (first, last) = (block[0], block[block.len() - 1]);
                let mut range = d.line_start(first)..d.line_start(last + 1);
                if last + 1 == d.line_count() {
                    // The last line goes with the line break before it.
                    range.start = range.start.saturating_sub(1);
                }
                Edit::delete(range)
            })
            .collect();
        self.edit(&edits, EditKind::Other);
        let heads = self.selections.iter();
        self.selections = heads.map(|s| Selection::caret(s.head)).collect();
        merge_selections(&mut self.selections);
        self.document.set_selections_after(&self.selections);
    }

    // ----- Finding -----

    /// Selects the next match after the cursor (or the one before it),
    /// going around the end. Nothing is selected when there is none or the
    /// pattern is wrong.
    pub fn find(&mut self, search: &Search, backward: bool) -> Option<Range<usize>> {
        let r = self.primary().range();
        let rope = self.document.rope();
        let found = if backward {
            search.find_previous(rope, r.start)
        } else {
            search.find_next(rope, r.end)
        };
        let found = found.ok().flatten()?;
        self.set_selections(vec![Selection::of(found.clone())]);
        self.document.end_step();
        Some(found)
    }

    /// Replaces the selected match and selects the next one. When no match
    /// is selected, only selects the next. Returns whether it replaced. A
    /// match whose replacement is too large (over 16 MiB) stays selected.
    pub fn replace_one(&mut self, find: &FindState) -> bool {
        let r = self.primary().range();
        let rope = self.document.rope();
        let Ok(edit) = find.search.replacement(rope, r, &find.replace) else {
            return false;
        };
        let replaced = edit.is_some();
        if let Some(edit) = edit {
            let one = vec![self.primary()];
            let before = std::mem::replace(&mut self.selections, one);
            let typed = Typed::plain(edit.range, &edit.text);
            if !self.put(vec![typed], EditKind::Other) {
                self.selections = before;
                return false;
            }
        }
        self.find(&find.search, false);
        replaced
    }

    /// Replaces every match in one undo step; returns how many there were.
    pub fn replace_all(&mut self, find: &FindState) -> usize {
        let edits = find
            .search
            .replacements(self.document.rope(), 0..self.document.len(), &find.replace)
            .unwrap_or_default();
        self.edit(&edits, EditKind::Other);
        edits.len()
    }

    /// Replaces the whole text, such as after the file changed on disk.
    /// Cursors stay where they were in the parts that did not change.
    pub fn set_text(&mut self, text: &str) -> bool {
        let version = self.document.version();
        let changed = self
            .document
            .set_text(text, &self.selections)
            .unwrap_or(false);
        let mut map: PositionMap = self.document.map_since(version).unwrap_or_default();
        let selections = self.selections.iter().map(|s| map.selection(*s)).collect();
        self.set_selections(selections);
        self.document.set_selections_after(&self.selections);
        changed
    }
}

/// Whether deleting `c` alone could leave half of what looks like one
/// character: a joiner, a modifier or a flag letter.
fn is_joined(c: char) -> bool {
    matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{1f1e6}'..='\u{1f1ff}')
}

/// The lines `s` touches; one ending at the start of a line leaves it out.
fn lines_of(d: &Document, s: &Selection) -> RangeInclusive<usize> {
    let r = s.range();
    let (first, last) = (d.line_of(r.start), d.line_of(r.end));
    if last > first && d.line_start(last) == r.end {
        first..=last - 1
    } else {
        first..=last
    }
}

/// Cursors close together can ask for overlapping edits (deleting a word
/// from both its ends). Those become one edit; the primary stays last.
fn join_overlaps(typed: Vec<Typed>) -> Vec<Typed> {
    if typed.len() < 2 {
        return typed;
    }
    let primary = typed.len() - 1;
    let mut order: Vec<usize> = (0..typed.len()).collect();
    order.sort_by_key(|&i| (typed[i].edit.range.start, typed[i].edit.range.end));
    let mut out: Vec<(Typed, bool)> = Vec::with_capacity(typed.len());
    for i in order {
        let next = &typed[i];
        if let Some((last, has_primary)) = out.last_mut() {
            let (a, b) = (&mut last.edit.range, &next.edit.range);
            if b.start < a.end || *a == *b {
                a.end = a.end.max(b.end);
                *has_primary |= i == primary;
                continue;
            }
        }
        out.push((next.clone(), i == primary));
    }
    let at = out.iter().position(|(_, p)| *p).unwrap_or(0);
    let last = out.remove(at);
    out.push(last);
    out.into_iter().map(|(t, _)| t).collect()
}
