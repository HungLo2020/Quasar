//! One open file in the code editor: its text and cursors
//! ([`TextEditor`]), colours, scrolling, find and problems. Every editing
//! command is a [`CodeCommand`], the same value whether it came from a key,
//! the mouse, the console or an agent.
use crate::watched::{Found, Watched, in_conflict};
use quasar_document::{
    Document, Edit, EditKind, FindState, Pos, Rope, Selection, TextCommand, TextEditor,
    matching_bracket,
};
use quasar_lsp::Severity;
use quasar_storage::FileVersion;
use quasar_syntax::{Highlights, Language};
use quasar_text_view::{TextView, ViewOptions};
use quasar_ui::AccessTextPlace;
use serde::{Deserialize, Serialize, de::Error};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// An editing command, or one that only moves the view. As JSON it is
/// `{"op": "...", ...}`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum CodeCommand {
    View(ViewCommand),
    Text(TextCommand),
}

/// A command that changes what is seen of the file.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ViewCommand {
    /// Scrolls by lines and columns.
    Scroll {
        lines: f32,
        #[serde(default)]
        cols: f32,
    },
    /// Folds the region at a line (the cursor's without one), or unfolds
    /// it.
    ToggleFold {
        #[serde(default)]
        line: Option<usize>,
    },
    FoldAll,
    UnfoldAll,
}

impl ViewCommand {
    const OPS: [&str; 4] = ["scroll", "toggle_fold", "fold_all", "unfold_all"];
}

impl CodeCommand {
    /// Whether it is there to change the text.
    pub fn edits(&self) -> bool {
        use TextCommand as T;
        match self {
            Self::View(_) => false,
            Self::Text(command) => !matches!(
                command,
                T::Move { .. }
                    | T::SelectAll
                    | T::SelectLine
                    | T::AddNextOccurrence
                    | T::SelectAllOccurrences
                    | T::AddCursor { .. }
                    | T::SelectRectangle { .. }
                    | T::Collapse
                    | T::Click { .. }
                    | T::Drag { .. }
                    | T::GoToLine { .. }
            ),
        }
    }
}

impl From<TextCommand> for CodeCommand {
    fn from(c: TextCommand) -> Self {
        Self::Text(c)
    }
}

impl From<ViewCommand> for CodeCommand {
    fn from(c: ViewCommand) -> Self {
        Self::View(c)
    }
}

impl<'de> Deserialize<'de> for CodeCommand {
    // By hand, so that a mistake is named instead of "no variant matched".
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        let op = v["op"].as_str().unwrap_or_default();
        if ViewCommand::OPS.contains(&op) {
            serde_json::from_value(v).map(Self::View)
        } else {
            serde_json::from_value(v).map(Self::Text)
        }
        .map_err(D::Error::custom)
    }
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

/// One open file.
#[derive(Debug)]
pub struct CodeEditor {
    pub path: PathBuf,
    /// The text, its cursors and undo history. Change it through
    /// [`CodeEditor::run`] and the other methods, which keep the colours
    /// and the scroll position in step.
    editor: TextEditor,
    highlights: Highlights,
    /// What shows of the text, and where.
    view: TextView,
    pub diagnostics: Vec<Diagnostic>,
    pub find: FindState,
    /// Whether the find bar shows the replace field.
    pub replacing: bool,
    /// A file outside the project: it is shown, and not changed.
    pub read_only: bool,
    /// The file as it was when loaded or saved; `None` for text that was
    /// not read from one.
    disk: Option<Watched>,
    /// Another program changed the file under unsaved edits, so saving was
    /// refused.
    conflict: bool,
}

impl CodeEditor {
    pub fn new(path: impl Into<PathBuf>, text: &str) -> Self {
        Self::with_document(path.into(), Document::new(text))
    }

    fn with_document(path: PathBuf, document: Document) -> Self {
        let language = Language::for_path(&path);
        let mut editor = TextEditor::new(document);
        editor.options = language.editor_options();
        let mut e = Self {
            highlights: Highlights::new(language),
            path,
            editor,
            view: super::fonts::view(),
            diagnostics: Vec::new(),
            find: FindState::default(),
            replacing: false,
            read_only: false,
            disk: None,
            conflict: false,
        };
        e.refresh();
        e
    }

    /// Opens a file from disk.
    pub fn open(path: &Path) -> Result<Self, String> {
        let disk = Watched::new(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let document = read(path)?;
        let mut e = Self::with_document(path.to_path_buf(), document);
        e.disk = Some(disk);
        Ok(e)
    }

    /// Fails for a file that is only shown.
    pub fn writable(&self) -> Result<(), String> {
        if self.read_only {
            let path = self.path.display();
            return Err(format!("{path} is outside the project: it is only shown"));
        }
        Ok(())
    }

    /// Writes the text to its file, in the encoding and with the line
    /// endings it had. Refused when another program changed the file since
    /// it was read, unless `force`; see [`Self::conflict`].
    pub fn save(&mut self, force: bool) -> Result<(), String> {
        self.writable()?;
        let d = self.document();
        if !d.is_empty() && d.char_before(d.len()) != Some('\n') {
            let at = d.len();
            let selections = self.selections().to_vec();
            let _ = self.editor.document_mut().apply(
                &[Edit::insert(at, "\n")],
                &selections,
                EditKind::Other,
            );
            self.editor.set_selections(selections);
            self.refresh();
        }
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", self.path.display());
        let bytes = self.document().to_bytes().map_err(|e| failed(&e))?;
        if self.disk.is_none() {
            // It was never read: a file that is there now is another's.
            let mut disk = Watched::new(&self.path).map_err(|e| failed(&e))?;
            disk.changes_of(None);
            self.disk = Some(disk);
        }
        let disk = self.disk.as_mut().expect("just set");
        match disk.save(&bytes, force) {
            Ok(()) => {
                self.conflict = false;
                self.editor.document_mut().mark_saved();
                Ok(())
            }
            Err(e) => {
                self.conflict = in_conflict(&e);
                Err(if self.conflict {
                    format!(
                        "{e} since it was opened: code.reload takes the file's text, code.save force=true keeps yours"
                    )
                } else {
                    e.message
                })
            }
        }
    }

    /// The contents of the file that the unsaved changes were made to.
    pub(crate) fn base(&self) -> Option<FileVersion> {
        self.disk.as_ref()?.base().cloned()
    }

    /// Its unsaved text was typed over `base`, before the editor stopped.
    /// Saving is refused when the file has other contents now.
    pub(crate) fn changes_of(&mut self, base: Option<FileVersion>) {
        if let Some(disk) = &mut self.disk {
            disk.changes_of(base);
            self.conflict = disk.conflict();
        }
    }

    /// Whether saving was refused because another program changed the file.
    pub fn conflict(&self) -> bool {
        self.conflict
    }

    /// The file was given another name; its language may change with it.
    pub fn set_path(&mut self, path: PathBuf) {
        let language = Language::for_path(&path);
        self.path = path;
        if let Some(disk) = &mut self.disk {
            disk.rename(&self.path);
        }
        if language != self.language() {
            self.editor.options = language.editor_options();
            self.highlights.set_language(language);
            self.refresh();
        }
    }

    // ----- Reading -----

    pub fn document(&self) -> &Document {
        self.editor.document()
    }

    pub fn language(&self) -> Language {
        self.highlights.language()
    }

    /// The colours of the lines on screen.
    pub fn highlights(&self) -> &Highlights {
        &self.highlights
    }

    /// The whole text, with `\n` line endings.
    pub fn text(&self) -> String {
        self.document().text()
    }

    /// Whether there are changes to save.
    pub fn is_dirty(&self) -> bool {
        self.document().is_modified()
    }

    /// The cursors; the last is the primary one.
    pub fn selections(&self) -> &[Selection] {
        self.editor.selections()
    }

    pub fn primary(&self) -> Selection {
        self.editor.primary()
    }

    /// The primary cursor's position.
    pub fn cursor(&self) -> Pos {
        self.editor.cursor()
    }

    /// The selected text of the primary selection.
    pub fn selected_text(&self) -> String {
        self.editor.selected_text()
    }

    /// Every selection's text joined by newlines (copy).
    pub fn copy_text(&self) -> String {
        self.editor.copy_text()
    }

    /// The word being typed at the primary cursor, up to it, and where it
    /// starts.
    pub fn typed_word(&self) -> (usize, Cow<'_, str>) {
        let head = self.primary().head;
        let start = quasar_document::word_at(self.document(), head).start;
        (start, self.document().slice(start..head))
    }

    /// The bracket at the primary cursor and its partner, as offsets.
    pub fn matching_bracket(&self) -> Option<(usize, usize)> {
        let quoted = quoted(self.document().rope(), &self.highlights);
        matching_bracket(self.document(), self.primary().head, &quoted)
    }

    /// The text and its cursors, to draw with [`Self::view`].
    pub fn text_editor(&self) -> &TextEditor {
        &self.editor
    }

    // ----- Editing -----

    /// Runs one command. Returns whether the text changed.
    pub fn run(&mut self, command: impl Into<CodeCommand>) -> bool {
        let command = command.into();
        if self.read_only && command.edits() {
            return false;
        }
        let command = match command {
            CodeCommand::Text(command) => command,
            CodeCommand::View(command) => {
                match command {
                    ViewCommand::Scroll { lines, cols } => {
                        let (width, height) = super::fonts::CELL;
                        self.view
                            .scroll_by(&self.editor, [cols * width, lines * height]);
                    }
                    ViewCommand::ToggleFold { line } => {
                        let line = line.unwrap_or_else(|| self.cursor().line);
                        self.view.toggle_fold(&mut self.editor, line);
                    }
                    ViewCommand::FoldAll => self.view.fold_all(&mut self.editor),
                    ViewCommand::UnfoldAll => self.view.unfold_all(&self.editor),
                }
                self.refresh();
                return false;
            }
        };
        let text = self.document().rope().clone();
        let changed =
            self.view
                .run_with(&mut self.editor, command, &quoted(&text, &self.highlights));
        self.refresh();
        changed
    }

    /// Cuts: copies and deletes the selections (whole lines when empty).
    pub fn cut(&mut self) -> String {
        if self.read_only {
            return self.copy_text();
        }
        let text = self.editor.cut();
        self.reveal();
        text
    }

    /// Pastes `text` (one line per cursor when the counts match).
    pub fn paste(&mut self, text: &str) {
        if !self.read_only {
            self.editor.paste(text);
        }
        self.reveal();
    }

    /// Puts the one cursor at `at`, near the middle of the view.
    pub fn go_to(&mut self, at: Pos) {
        let offset = self.document().offset(at);
        self.editor.set_selections(vec![Selection::caret(offset)]);
        self.center();
    }

    pub fn select(&mut self, selections: Vec<Selection>) {
        self.editor.set_selections(selections);
        self.reveal();
    }

    /// Replaces the whole text as one undoable edit that only touches the
    /// part that differs. Returns whether anything did.
    pub fn set_text(&mut self, text: &str) -> bool {
        !self.read_only && self.take_text(text)
    }

    fn take_text(&mut self, text: &str) -> bool {
        let changed = self.editor.set_text(text);
        self.refresh();
        changed
    }

    /// The file changed on disk: reloads it when there are no unsaved
    /// changes. Returns whether it did.
    pub fn reload_if_changed(&mut self) -> Result<bool, String> {
        if self.is_dirty() {
            return Ok(false);
        }
        let found = self.disk.as_mut().and_then(|disk| disk.poll(false));
        if found != Some(Found::Newer) {
            return Ok(false);
        }
        self.reload()?;
        Ok(true)
    }

    /// Takes the file's text, also over unsaved edits. This can be undone.
    pub fn reload(&mut self) -> Result<(), String> {
        let disk = Watched::new(&self.path).map_err(|e| format!("{}: {e}", self.path.display()))?;
        let new = read(&self.path)?;
        self.take_text(&new.text());
        let document = self.editor.document_mut();
        let _ = document.set_format(new.format().clone());
        document.mark_saved();
        self.disk = Some(disk);
        self.conflict = false;
        Ok(())
    }

    // ----- Finding -----

    /// Every match of the find query, as offsets. Fails on a wrong regular
    /// expression.
    pub fn find_matches(&self) -> Result<Vec<std::ops::Range<usize>>, String> {
        let d = self.document();
        self.find
            .search
            .find_all(d.rope(), 0..d.len(), |_| true)
            .map_err(|e| e.to_string())
    }

    /// The matches in a part of the text, to draw.
    pub fn find_matches_in(&self, range: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
        self.find
            .search
            .find_all(self.document().rope(), range, |_| true)
            .unwrap_or_default()
    }

    /// Selects the next (or previous) match after the primary cursor.
    pub fn find_next(&mut self, backward: bool) -> Option<std::ops::Range<usize>> {
        let found = self.editor.find(&self.find.search, backward)?;
        self.center();
        Some(found)
    }

    /// Selects the match at or after the primary selection's start: finding
    /// while the query is typed.
    pub fn find_here(&mut self) {
        let start = self.primary().range().start;
        self.editor.set_selections(vec![Selection::caret(start)]);
        self.find_next(false);
    }

    /// Replaces the current match (when selected) and finds the next.
    pub fn replace_one(&mut self) -> bool {
        let replaced = !self.read_only && self.editor.replace_one(&self.find);
        self.center();
        replaced
    }

    /// Replaces every match; returns how many.
    pub fn replace_all(&mut self) -> usize {
        if self.read_only {
            return 0;
        }
        let n = self.editor.replace_all(&self.find);
        self.reveal();
        n
    }

    // ----- The view -----

    pub fn view(&self) -> &TextView {
        &self.view
    }

    /// Once a frame: the area's size in pixels, and `dt` seconds on for
    /// smooth scrolling. `wrap` breaks long lines at the area's width.
    pub fn update_view(&mut self, size: [f32; 2], wrap: bool, dt: f32) {
        let options = *self.view.options();
        if options.wrap != wrap {
            let options = ViewOptions { wrap, ..options };
            self.view.set_options(options);
        }
        if self.view.size() != size {
            let shown = self.view.caret_rect(&self.editor, self.primary().head);
            self.view.set_size(size);
            // A cursor that showed still does in a smaller area.
            if shown.is_some() {
                self.view.reveal(&self.editor);
            }
        }
        self.view.update(&self.editor, dt);
        self.refresh();
    }

    /// Scrolls smoothly by pixels to the right and down.
    pub fn glide_by(&mut self, by: [f32; 2]) {
        self.view.glide_by(by);
    }

    /// The main button went down in the area, at a point from its top left
    /// corner. As in [`TextView::press`].
    pub fn press(&mut self, point: [f32; 2], clicks: u32, extend: bool, add: bool) {
        self.view
            .press(&mut self.editor, point, clicks, extend, add);
        self.refresh();
    }

    pub fn drag(&mut self, point: [f32; 2]) {
        self.view.drag(&mut self.editor, point);
        self.refresh();
    }

    pub fn release(&mut self) {
        self.view.release();
    }

    /// Shows what an input method is composing ([`TextView::set_preedit`]).
    pub fn compose(&mut self, text: &str, cursor: usize) {
        self.view.set_preedit(&mut self.editor, text, cursor);
        self.refresh();
    }

    /// Selects what a screen reader asked for.
    pub fn select_places(&mut self, anchor: AccessTextPlace, focus: AccessTextPlace) {
        self.view.select_places(&mut self.editor, anchor, focus);
        self.refresh();
    }

    /// Makes sure the primary cursor is on screen.
    pub fn reveal(&mut self) {
        self.view.reveal(&self.editor);
        self.refresh();
    }

    /// Puts the primary cursor's line near the middle of the view.
    pub fn center(&mut self) {
        self.view.center(&self.editor, true);
        self.refresh();
    }

    /// Follows the text and colours what shows.
    fn refresh(&mut self) {
        self.view.sync(&self.editor);
        let document = self.editor.document();
        self.highlights
            .update(document, &self.view.shown_ranges(document));
    }
}

/// Reads a text file; its encoding and line endings are found out and kept.
fn read(path: &Path) -> Result<Document, String> {
    let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let bytes = std::fs::read(path).map_err(|e| failed(&e))?;
    let (document, _) = Document::from_bytes(bytes).map_err(|e| failed(&e))?;
    Ok(document)
}

/// Whether an offset is in a string or a comment, as far as coloured.
fn quoted<'a>(text: &'a Rope, highlights: &'a Highlights) -> impl Fn(usize) -> bool + 'a {
    |offset| {
        let line = text.byte_to_line(offset);
        highlights
            .token_at(line, offset - text.line_to_byte(line))
            .is_quoted()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_document::Motion;

    fn ed(text: &str) -> CodeEditor {
        CodeEditor::new("x.rs", text)
    }

    fn at(e: &mut CodeEditor, line: usize, col: usize) {
        e.run(TextCommand::Click {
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
                e.run(TextCommand::Newline);
            } else {
                e.run(TextCommand::Type {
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
        e.run(TextCommand::Undo);
        assert_eq!(e.text(), "fn main() {\n    let x = (1, 2)\n}");
        e.run(TextCommand::Undo);
        assert_eq!(e.text(), "fn main() {\n    \n}");
    }

    #[test]
    fn enter_between_braces_opens_a_block() {
        let mut e = ed("fn f() {}");
        at(&mut e, 0, 8);
        e.run(TextCommand::Newline);
        assert_eq!(e.text(), "fn f() {\n    \n}");
        assert_eq!(e.cursor(), Pos::new(1, 4));
    }

    #[test]
    fn backspace_deletes_pairs_and_indents() {
        let mut e = ed("");
        ty(&mut e, "(");
        assert_eq!(e.text(), "()");
        e.run(TextCommand::Backspace);
        assert_eq!(e.text(), "");
        let mut e = ed("        x");
        at(&mut e, 0, 8);
        e.run(TextCommand::Backspace);
        assert_eq!(e.text(), "    x");
    }

    #[test]
    fn multi_cursor_editing() {
        let mut e = ed("let a = 1;\nlet a2 = a;\nprint(a);");
        at(&mut e, 0, 4);
        e.run(TextCommand::AddNextOccurrence); // selects `a`
        e.run(TextCommand::AddNextOccurrence); // `a` in `a2`
        e.run(TextCommand::AddNextOccurrence);
        assert_eq!(e.selections().len(), 3);
        e.run(TextCommand::Type { text: "b".into() });
        assert_eq!(e.text(), "let b = 1;\nlet b2 = b;\nprint(a);");
        e.run(TextCommand::Undo);
        assert_eq!(e.text(), "let a = 1;\nlet a2 = a;\nprint(a);");
    }

    #[test]
    fn add_cursor_below_and_type() {
        let mut e = ed("a\nb\nc");
        at(&mut e, 0, 0);
        e.run(TextCommand::AddCursor { down: true });
        e.run(TextCommand::AddCursor { down: true });
        e.run(TextCommand::Type { text: "-".into() });
        assert_eq!(e.text(), "-a\n-b\n-c");
    }

    #[test]
    fn comment_indent_duplicate_move_delete() {
        let mut e = ed("fn a() {\n    x();\n}");
        e.run(TextCommand::SelectAll);
        e.run(TextCommand::ToggleComment);
        assert_eq!(e.text(), "// fn a() {\n//     x();\n// }");
        e.run(TextCommand::ToggleComment);
        assert_eq!(e.text(), "fn a() {\n    x();\n}");
        e.run(TextCommand::Indent);
        assert_eq!(e.text(), "    fn a() {\n        x();\n    }");
        e.run(TextCommand::Outdent);
        assert_eq!(e.text(), "fn a() {\n    x();\n}");
        at(&mut e, 1, 2);
        e.run(TextCommand::DuplicateLines);
        assert_eq!(e.text(), "fn a() {\n    x();\n    x();\n}");
        assert_eq!(e.cursor(), Pos::new(2, 2));
        e.run(TextCommand::MoveLines { down: false });
        e.run(TextCommand::MoveLines { down: false });
        assert_eq!(e.text(), "    x();\nfn a() {\n    x();\n}");
        e.run(TextCommand::DeleteLines);
        assert_eq!(e.text(), "fn a() {\n    x();\n}");
    }

    #[test]
    fn word_moves_and_selection() {
        let mut e = ed("foo.bar(baz)");
        at(&mut e, 0, 0);
        e.run(TextCommand::Move {
            motion: Motion::WordRight,
            select: false,
        });
        assert_eq!(e.cursor().col, 3);
        e.run(TextCommand::Move {
            motion: Motion::WordRight,
            select: true,
        });
        assert_eq!(e.selected_text(), ".");
        e.run(TextCommand::Click {
            line: 0,
            col: 5,
            clicks: 2,
            extend: false,
            add: false,
        });
        assert_eq!(e.selected_text(), "bar");
        e.run(TextCommand::Move {
            motion: Motion::LineEnd,
            select: false,
        });
        e.run(TextCommand::Move {
            motion: Motion::MatchingBracket,
            select: false,
        });
        assert_eq!(e.cursor().col, 7);
    }

    #[test]
    fn vertical_moves_keep_the_goal_column() {
        let mut e = ed("abcdef\nab\nabcdef");
        at(&mut e, 0, 5);
        e.run(TextCommand::Move {
            motion: Motion::Down,
            select: false,
        });
        assert_eq!(e.cursor(), Pos::new(1, 2));
        e.run(TextCommand::Move {
            motion: Motion::Down,
            select: false,
        });
        assert_eq!(e.cursor(), Pos::new(2, 5));
    }

    #[test]
    fn find_and_replace() {
        let mut e = ed("Spin spin SPIN spinner");
        e.find.search.query = "spin".into();
        assert_eq!(e.find_matches().unwrap().len(), 4);
        e.find.search.whole_word = true;
        assert_eq!(e.find_matches().unwrap().len(), 3);
        e.find.search.case_sensitive = true;
        assert_eq!(e.find_matches().unwrap(), vec![5..9]);
        e.find.search.case_sensitive = false;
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
