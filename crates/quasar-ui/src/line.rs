//! Standalone single-line text editing.
//!
//! [`Widget::TextInput`](crate::Widget::TextInput) keeps its text, cursor
//! and focus in a persistent [`Ui`](crate::Ui) tree. A UI that rebuilds its
//! widgets every frame (immediate-mode style) cannot keep that state, so
//! [`LineEditor`] offers the same editing as a value the game owns: feed it
//! the frame's [`UiInput`] and it applies typing, IME commits, cursor
//! movement (by grapheme where the measure supports it), Home/End,
//! selection with Shift, select-all, Backspace, Delete, undo and redo. Caret and
//! selection positions come from the [`TextMeasure`], so they are exact for
//! shaped, proportional fonts.
//!
//! ```
//! use quasar_ui::{MonospaceMeasure, LineEditor, UiInput};
//!
//! let mut line = LineEditor::new("spawn");
//! let typed = UiInput { text: " drone".into(), ..UiInput::default() };
//! let edit = line.apply(&typed, &MonospaceMeasure);
//! assert!(edit.changed);
//! assert_eq!(line.text(), "spawn drone");
//! assert!(line.apply(&UiInput { activate: true, ..UiInput::default() }, &MonospaceMeasure).submitted);
//! ```
use crate::history::{EditKind, TextHistory};
use crate::{Clipboard, HistoryLimits, TextMeasure, TextStyle, UiInput};

/// What one [`LineEditor::apply`] call did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineEdit {
    /// The text changed.
    pub changed: bool,
    /// The cursor or selection moved (or the text changed).
    pub moved: bool,
    /// Enter / activate was pressed.
    pub submitted: bool,
    /// Escape / cancel was pressed.
    pub cancelled: bool,
    /// Up (-1) or down (+1) was pressed, for history or suggestions.
    pub vertical: i8,
    /// Next / previous (Tab) was pressed, for completion.
    pub tab: i8,
}

/// An editable line of text with a cursor and selection, owned by the
/// game. Indices are in characters.
#[derive(Clone, Debug, Default)]
pub struct LineEditor {
    text: String,
    cursor: usize,
    anchor: usize,
    max_len: usize,
    filter: Option<CharFilter>,
    rules: LineRules,
    /// Horizontal scroll (physical units) kept by [`Self::scroll_to_caret`].
    scroll: f32,
    /// Bumped whenever the text, cursor or selection changes, so a game
    /// can restart its caret blink from the last edit.
    revision: u64,
    /// The last pointer press `(time, index)`, for double-click.
    last_press: Option<(f64, usize)>,
    history: TextHistory,
}

impl PartialEq for LineEditor {
    /// Compares text, cursor, selection, limit and scroll (not the filter
    /// or click history
    /// and what can be undone).
    fn eq(&self, other: &Self) -> bool {
        (
            &self.text,
            self.cursor,
            self.anchor,
            self.max_len,
            self.scroll,
        ) == (
            &other.text,
            other.cursor,
            other.anchor,
            other.max_len,
            other.scroll,
        )
    }
}

impl LineEditor {
    /// `text` with the cursor at its end and no length limit.
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let end = text.chars().count();
        Self {
            text,
            cursor: end,
            anchor: end,
            max_len: usize::MAX,
            filter: None,
            rules: LineRules::DEFAULT,
            scroll: 0.0,
            revision: 0,
            last_press: None,
            history: TextHistory::default(),
        }
    }
    /// How much can be undone. Use [`HistoryLimits::NONE`] for a password.
    pub fn with_history(mut self, limits: HistoryLimits) -> Self {
        self.history.set_limits(limits);
        self
    }
    /// Takes the newest edit back, with the cursor and selection from before
    /// it. Returns whether there was one. [`Self::apply`] does this for
    /// [`UiInput::undo`]; text set with [`Self::set_text`] can't be undone.
    pub fn undo(&mut self) -> bool {
        self.step_history(TextHistory::undo)
    }
    /// Does the edit taken back last again.
    pub fn redo(&mut self) -> bool {
        self.step_history(TextHistory::redo)
    }
    pub fn can_undo(&self) -> bool {
        self.history.can_undo(&self.text)
    }
    pub fn can_redo(&self) -> bool {
        self.history.can_redo(&self.text)
    }
    pub(crate) fn history(&self) -> (&TextHistory, &str) {
        (&self.history, &self.text)
    }
    pub(crate) fn step_history(
        &mut self,
        step: fn(&mut TextHistory, &mut String) -> Option<(usize, usize)>,
    ) -> bool {
        let carets = step(&mut self.history, &mut self.text);
        if let Some(carets) = carets {
            (self.cursor, self.anchor) = carets;
            self.revision += 1;
        }
        carets.is_some()
    }
    /// Accepts only typed or pasted characters for which `filter` returns
    /// true (for example [`filter_digits`]).
    pub fn with_filter(mut self, filter: CharFilter) -> Self {
        self.filter = Some(filter);
        self
    }
    /// Replaces or removes the character filter.
    pub fn set_filter(&mut self, filter: Option<CharFilter>) {
        self.filter = filter;
    }
    /// Which characters separate words for word moves, Ctrl+Backspace and
    /// Ctrl+Delete and double-click selection (default
    /// `char::is_whitespace`; `|ch| ch == ' '` for an editor that only splits
    /// on spaces, or one that also counts punctuation for code).
    pub fn with_word_boundary(mut self, is_separator: fn(char) -> bool) -> Self {
        self.rules.is_separator = is_separator;
        self
    }
    /// How pasted line breaks and tabs are treated (default
    /// [`PastePolicy::LinesToSpaces`]).
    pub fn with_paste_policy(mut self, paste: PastePolicy) -> Self {
        self.rules.paste = paste;
        self
    }
    /// Which modifier moves and deletes by word (default
    /// [`WordModifier::ControlOrAlt`]).
    pub fn with_word_modifier(mut self, modifier: WordModifier) -> Self {
        self.rules.word_modifier = modifier;
        self
    }
    /// The editing rules in use.
    pub fn rules(&self) -> LineRules {
        self.rules
    }
    /// Replaces all editing rules at once.
    pub fn set_rules(&mut self, rules: LineRules) {
        self.rules = rules;
    }
    /// Counts edits and caret moves. Restart a caret blink when it changes
    /// (see [`caret_blink_visible`]).
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// The horizontal scroll offset in physical units: draw the text at
    /// `field_x - scroll()` and the caret at `field_x - scroll() + caret_x`.
    pub fn scroll(&self) -> f32 {
        self.scroll
    }
    /// Scrolls so the caret stays inside a field `width` units wide, as
    /// `Ui` does for its text fields, and returns the new offset.
    pub fn scroll_to_caret(
        &mut self,
        measure: &dyn TextMeasure,
        style: TextStyle,
        size: f32,
        width: f32,
    ) -> f32 {
        let caret = self.caret_x(measure, style, size);
        let total = line_caret_x(measure, &self.text, style, size, self.text.chars().count());
        self.scroll = scroll_for_caret(self.scroll, caret, total, width);
        self.scroll
    }
    /// A pointer press at character `index` (from [`Self::index_at`]) at
    /// `time` seconds: places the cursor, extends the selection with
    /// `shift`, and selects the word on a double-click.
    pub fn press(&mut self, index: usize, shift: bool, time: f64) -> LineEdit {
        let index = index.min(self.text.chars().count());
        let double = self.last_press.is_some_and(|(at, i)| {
            i == index && time - at >= 0.0 && time - at <= DOUBLE_CLICK_SECONDS
        });
        let word = double && !shift;
        self.last_press = (!word).then_some((time, index));
        self.place(index, shift, word)
    }
    /// Puts the caret at `index`, or selects the word there.
    pub(crate) fn place(&mut self, index: usize, shift: bool, word: bool) -> LineEdit {
        let before = (self.cursor, self.anchor);
        if word {
            (self.anchor, self.cursor) = word_at_by(&self.text, index, self.rules.is_separator);
        } else {
            self.cursor = index.min(self.text.chars().count());
            if !shift {
                self.anchor = self.cursor;
            }
        }
        self.moved_from(before)
    }
    /// The pointer dragged to `index` with the button held: extends the
    /// selection from the press.
    pub fn drag(&mut self, index: usize) -> LineEdit {
        let before = (self.cursor, self.anchor);
        self.cursor = index.min(self.text.chars().count());
        self.moved_from(before)
    }
    fn moved_from(&mut self, before: (usize, usize)) -> LineEdit {
        let moved = before != (self.cursor, self.anchor);
        if moved {
            self.revision += 1;
        }
        LineEdit {
            moved,
            ..LineEdit::default()
        }
    }
    /// Limits the text to `max_len` characters.
    pub fn with_max_len(mut self, max_len: usize) -> Self {
        self.max_len = max_len;
        self
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn cursor(&self) -> usize {
        self.cursor
    }
    pub fn anchor(&self) -> usize {
        self.anchor
    }
    /// The selected character range `(start, end)`; empty when equal.
    pub fn selection(&self) -> (usize, usize) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }
    pub fn selected_text(&self) -> &str {
        let (start, end) = self.selection();
        &self.text[byte_index(&self.text, start)..byte_index(&self.text, end)]
    }
    /// Replaces the text and puts the cursor at its end. Other text than
    /// before forgets what could be undone.
    pub fn set_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if text != self.text {
            self.history.clear();
        }
        self.text = text;
        self.cursor = self.text.chars().count();
        self.anchor = self.cursor;
        self.revision += 1;
    }
    /// Moves the cursor (clamped), collapsing the selection.
    pub fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.text.chars().count());
        self.anchor = self.cursor;
        self.revision += 1;
    }
    pub fn clear(&mut self) {
        self.set_text(String::new());
    }
    /// Takes the text out, leaving the editor empty (for "submit").
    pub fn take(&mut self) -> String {
        let text = std::mem::take(&mut self.text);
        self.history.clear();
        self.cursor = 0;
        self.anchor = 0;
        self.revision += 1;
        text
    }

    /// Applies one frame of input. Copy, cut and paste requests are ignored;
    /// use [`Self::apply_with_clipboard`] to serve them.
    pub fn apply(&mut self, input: &UiInput, measure: &dyn TextMeasure) -> LineEdit {
        self.apply_inner(input, measure, None)
    }

    /// Applies one frame of input, serving [`UiInput::copy`],
    /// [`UiInput::cut`] and [`UiInput::paste`] through `clipboard`.
    pub fn apply_with_clipboard(
        &mut self,
        input: &UiInput,
        measure: &dyn TextMeasure,
        clipboard: &mut dyn Clipboard,
    ) -> LineEdit {
        self.apply_inner(input, measure, Some(clipboard))
    }

    fn apply_inner(
        &mut self,
        input: &UiInput,
        measure: &dyn TextMeasure,
        clipboard: Option<&mut dyn Clipboard>,
    ) -> LineEdit {
        let before = (self.cursor, self.anchor);
        let changed = edit_line(
            &mut self.text,
            &mut self.cursor,
            &mut self.anchor,
            self.max_len,
            self.filter,
            &self.rules,
            input,
            measure,
            clipboard.map(|clipboard| (clipboard, false)),
            &mut self.history,
        );
        if input.activate {
            self.history.seal();
        }
        let moved = changed || before != (self.cursor, self.anchor);
        if moved {
            self.revision += 1;
        }
        LineEdit {
            changed,
            moved,
            submitted: input.activate,
            cancelled: input.cancel,
            vertical: i8::from(input.down) - i8::from(input.up),
            tab: i8::from(input.next) - i8::from(input.previous),
        }
    }

    /// Caret x offset (physical units) from the start of the text, using
    /// the measure's shaped caret when it has one.
    pub fn caret_x(&self, measure: &dyn TextMeasure, style: TextStyle, size: f32) -> f32 {
        line_caret_x(measure, &self.text, style, size, self.cursor)
    }
    /// Selection span `(x, width)` in physical units, if any. In text that
    /// mixes writing directions the selection can have several parts, which
    /// [`TextMeasure::selection_spans`] gives; this one reaches over them all.
    pub fn selection_x(
        &self,
        measure: &dyn TextMeasure,
        style: TextStyle,
        size: f32,
    ) -> Option<(f32, f32)> {
        let (start, end) = self.selection();
        (start != end).then(|| {
            let spans = measure.selection_spans(&self.text, style, size, start, end);
            let left = spans.iter().map(|(x, _)| *x).reduce(f32::min);
            let right = spans.iter().map(|(x, width)| x + width).reduce(f32::max);
            let left = left.unwrap_or(0.0);
            (left, right.unwrap_or(left) - left)
        })
    }
    /// Cursor index nearest to `x` (physical units from the text start),
    /// for click-to-place.
    pub fn index_at(
        &self,
        measure: &dyn TextMeasure,
        style: TextStyle,
        size: f32,
        x: f32,
    ) -> usize {
        index_at(measure, &self.text, style, size, x)
    }
    /// Selects the whole text, with the cursor at its end.
    pub fn select_all(&mut self) {
        self.cursor = self.text.chars().count();
        self.anchor = 0;
        self.revision += 1;
    }
}

/// The caret position in one line of text nearest to `x`.
pub(crate) fn index_at(
    measure: &dyn TextMeasure,
    text: &str,
    style: TextStyle,
    size: f32,
    x: f32,
) -> usize {
    if let Some(index) = measure.caret_index(text, style, size, x) {
        return index.min(text.chars().count());
    }
    let mut best = (0usize, f32::INFINITY);
    for index in 0..=text.chars().count() {
        let distance = (line_caret_x(measure, text, style, size, index) - x).abs();
        if distance < best.1 {
            best = (index, distance);
        }
    }
    best.0
}

/// What a text field shows for `text`: a password as asterisks.
pub(crate) fn shown_text(text: &str, password: bool) -> std::borrow::Cow<'_, str> {
    if password {
        "*".repeat(text.chars().count()).into()
    } else {
        text.into()
    }
}

/// The caret's x in one line of text, for a position at most its length.
pub(crate) fn line_caret_x<M: TextMeasure + ?Sized>(
    measure: &M,
    text: &str,
    style: TextStyle,
    size: f32,
    index: usize,
) -> f32 {
    let index = index.min(text.chars().count());
    measure
        .caret_x(text, style, size, index)
        .unwrap_or_else(|| {
            let prefix = &text[..byte_index(text, index)];
            measure.measure_style(prefix, style, size).x
        })
}

/// Decides which typed or pasted characters a text field accepts; control
/// characters are always rejected. See [`LineEditor::with_filter`] and
/// [`crate::Ui::set_text_filter`].
pub type CharFilter = fn(char) -> bool;

/// Accepts ASCII digits only, for numeric fields.
pub fn filter_digits(ch: char) -> bool {
    ch.is_ascii_digit()
}

/// How pasted text with line breaks and tabs goes into a single line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PastePolicy {
    /// `\n` and `\t` become spaces and `\r` is dropped.
    #[default]
    LinesToSpaces,
    /// Line breaks and tabs are removed (`a\nb` pastes as `ab`), as filters
    /// that drop disallowed characters do; the character filter then
    /// applies.
    DropBreaks,
    /// Only the text before the first line break is pasted; tabs become
    /// spaces.
    FirstLine,
    /// Line breaks are kept and tabs become four spaces, for text of several
    /// lines ([`Widget::TextArea`](crate::Widget::TextArea)).
    KeepLines,
}

impl PastePolicy {
    /// `text` as this policy pastes it.
    pub fn apply(self, text: &str) -> String {
        match self {
            Self::LinesToSpaces => text
                .chars()
                .map(|ch| if ch == '\n' || ch == '\t' { ' ' } else { ch })
                .filter(|ch| *ch != '\r')
                .collect(),
            Self::DropBreaks => text
                .chars()
                .filter(|ch| !matches!(ch, '\n' | '\r' | '\t'))
                .collect(),
            Self::FirstLine => text
                .split(['\n', '\r'])
                .next()
                .unwrap_or_default()
                .replace('\t', " "),
            Self::KeepLines => text
                .replace("\r\n", "\n")
                .replace('\r', "\n")
                .replace('\t', "    "),
        }
    }
}

/// Which modifier key makes arrows, Backspace and Delete act on words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WordModifier {
    /// Ctrl, or Alt as on macOS-style bindings.
    #[default]
    ControlOrAlt,
    /// Ctrl only; Alt+arrow moves by character.
    Control,
    /// Alt only.
    Alt,
}

/// Editing rules that differ between games and toolkits
/// ([`LineEditor::set_rules`]). The default is Quasar's: whitespace splits
/// words, pasted breaks become spaces, and Ctrl or Alt moves by word.
#[derive(Clone, Copy, Debug)]
pub struct LineRules {
    /// Whether a character separates words.
    pub is_separator: fn(char) -> bool,
    pub paste: PastePolicy,
    pub word_modifier: WordModifier,
}

impl LineRules {
    pub const DEFAULT: Self = Self {
        is_separator: char::is_whitespace,
        paste: PastePolicy::LinesToSpaces,
        word_modifier: WordModifier::ControlOrAlt,
    };
}

impl Default for LineRules {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The start of the word before `index`: skips whitespace backwards, then
/// the word.
pub fn previous_word(text: &str, index: usize) -> usize {
    previous_word_by(text, index, char::is_whitespace)
}

/// [`previous_word`] with a game-defined separator test.
pub fn previous_word_by(text: &str, index: usize, is_separator: fn(char) -> bool) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = index.min(chars.len());
    while i > 0 && is_separator(chars[i - 1]) {
        i -= 1;
    }
    while i > 0 && !is_separator(chars[i - 1]) {
        i -= 1;
    }
    i
}

/// The start of the next word after `index`: skips the rest of the word,
/// then whitespace.
pub fn next_word(text: &str, index: usize) -> usize {
    next_word_by(text, index, char::is_whitespace)
}

/// [`next_word`] with a game-defined separator test.
pub fn next_word_by(text: &str, index: usize, is_separator: fn(char) -> bool) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = index.min(chars.len());
    while i < chars.len() && !is_separator(chars[i]) {
        i += 1;
    }
    while i < chars.len() && is_separator(chars[i]) {
        i += 1;
    }
    i
}

/// The word around `index` as a character range, for double-click: a run
/// of non-whitespace, or of whitespace when `index` sits in one.
pub fn word_at(text: &str, index: usize) -> (usize, usize) {
    word_at_by(text, index, char::is_whitespace)
}

/// [`word_at`] with a game-defined separator test.
pub fn word_at_by(text: &str, index: usize, is_separator: fn(char) -> bool) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let i = index.min(chars.len() - 1);
    let space = is_separator(chars[i]);
    let mut start = i;
    while start > 0 && is_separator(chars[start - 1]) == space {
        start -= 1;
    }
    let mut end = i + 1;
    while end < chars.len() && is_separator(chars[end]) == space {
        end += 1;
    }
    (start, end)
}

/// Two presses within this many seconds on the same character select a
/// word ([`LineEditor::press`]). It is also the interval a [`crate::Ui`]
/// starts with ([`crate::DoubleClick`]).
pub const DOUBLE_CLICK_SECONDS: f64 = 0.4;

/// The scroll that keeps a caret at `caret` inside `width`, starting from
/// `scroll`, for text `total` wide.
pub(crate) fn scroll_for_caret(scroll: f32, caret: f32, total: f32, width: f32) -> f32 {
    let width = width.max(1.0);
    let mut scroll = scroll;
    if caret - scroll < 0.0 {
        scroll = caret;
    } else if caret - scroll > width {
        scroll = caret - width;
    }
    scroll.clamp(0.0, (total - width).max(0.0))
}

/// Whether a blinking caret shows `age` seconds after the last edit or
/// caret move: on for the first half of each `period`. A usual
/// period is 0.6 to 1 s.
pub fn caret_blink_visible(age: f64, period: f64) -> bool {
    if period.is_nan() || period <= 0.0 || !age.is_finite() || age < 0.0 {
        return true;
    }
    age % period < period * 0.5
}

pub(crate) fn byte_index(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(index, _)| index)
}

/// The editing rules shared by [`LineEditor`] and `TextInput`. Returns
/// whether the text changed. `clipboard` serves copy, cut and paste; the
/// flag marks a password field, which never copies or cuts its text.
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_line(
    text: &mut String,
    cursor_field: &mut usize,
    anchor_field: &mut usize,
    max_len: usize,
    filter: Option<CharFilter>,
    rules: &LineRules,
    input: &UiInput,
    measure: &dyn TextMeasure,
    clipboard: Option<(&mut dyn Clipboard, bool)>,
    history: &mut TextHistory,
) -> bool {
    let mut changed = false;
    if input.undo
        && let Some(carets) = history.undo(text)
    {
        (*cursor_field, *anchor_field) = carets;
        changed = true;
    }
    if input.redo
        && let Some(carets) = history.redo(text)
    {
        (*cursor_field, *anchor_field) = carets;
        changed = true;
    }
    let mut char_len = text.chars().count();
    let mut cursor = (*cursor_field).min(char_len);
    let mut anchor = (*anchor_field).min(char_len);
    let modifiers = input.active_modifiers();
    let shift = modifiers.shift;
    // Ctrl (Alt on macOS-style bindings) moves and deletes by word.
    let word = match rules.word_modifier {
        WordModifier::ControlOrAlt => modifiers.control || modifiers.alt,
        WordModifier::Control => modifiers.control,
        WordModifier::Alt => modifiers.alt,
    };
    let sep = rules.is_separator;
    let mut pasted = String::new();
    if let Some((clipboard, password)) = clipboard {
        let (start, end) = (cursor.min(anchor), cursor.max(anchor));
        if (input.copy || input.cut) && start != end && !password {
            let selected = text[byte_index(text, start)..byte_index(text, end)].to_owned();
            clipboard.set(selected);
            if input.cut {
                let (start_byte, end_byte) = (byte_index(text, start), byte_index(text, end));
                history.replace(
                    text,
                    start_byte..end_byte,
                    "",
                    EditKind::Whole,
                    (cursor, anchor),
                    (start, start),
                );
                cursor = start;
                anchor = start;
                char_len = text.chars().count();
                changed = true;
            }
        }
        if input.paste
            && let Some(text) = clipboard.get()
        {
            pasted = rules.paste.apply(&text);
        }
    }
    if input.select_all {
        cursor = char_len;
        anchor = 0;
    }
    if input.home {
        cursor = 0;
        if !shift {
            anchor = 0;
        }
    }
    if input.end {
        cursor = char_len;
        if !shift {
            anchor = char_len;
        }
    }
    if input.left {
        cursor = if word {
            previous_word_by(text, cursor, sep)
        } else if !shift && cursor != anchor {
            // To the end of the selection.
            cursor.min(anchor)
        } else {
            measure.previous_boundary(text, cursor)
        };
        if !shift {
            anchor = cursor;
        }
    }
    if input.right {
        cursor = if word {
            next_word_by(text, cursor, sep)
        } else if !shift && cursor != anchor {
            cursor.max(anchor)
        } else {
            measure.next_boundary(text, cursor)
        };
        if !shift {
            anchor = cursor;
        }
    }
    if input.backspace || input.delete {
        let kind = if cursor != anchor || word {
            EditKind::Whole
        } else {
            EditKind::Erasing
        };
        let (start, end) = if cursor != anchor {
            (cursor.min(anchor), cursor.max(anchor))
        } else if input.backspace && cursor > 0 {
            let start = if word {
                previous_word_by(text, cursor, sep)
            } else {
                measure.previous_boundary(text, cursor)
            };
            (start, cursor)
        } else if input.delete && cursor < char_len {
            let end = if word {
                next_word_by(text, cursor, sep)
            } else {
                measure.next_boundary(text, cursor)
            };
            (cursor, end)
        } else {
            (cursor, cursor)
        };
        if start != end {
            let start_byte = byte_index(text, start);
            let end_byte = byte_index(text, end);
            history.replace(
                text,
                start_byte..end_byte,
                "",
                kind,
                (cursor, anchor),
                (start, start),
            );
            cursor = start;
            anchor = start;
            changed = true;
        }
    }
    let kind = if pasted.is_empty() {
        EditKind::Typing
    } else {
        EditKind::Whole
    };
    let typed = if pasted.is_empty() {
        input.text.as_str()
    } else {
        pasted.push_str(&input.text);
        pasted.as_str()
    };
    if !typed.is_empty() {
        let (start, end) = (cursor.min(anchor), cursor.max(anchor));
        let start_byte = byte_index(text, start);
        let end_byte = byte_index(text, end);
        // Room left once the selection is replaced; input beyond it is
        // truncated (so a field limited to N holds exactly N characters).
        let room = max_len.saturating_sub(text.chars().count().saturating_sub(end - start));
        let filtered: String = typed
            .chars()
            .filter(|ch| {
                if *ch == '\n' {
                    rules.paste == PastePolicy::KeepLines
                } else {
                    !ch.is_control() && filter.is_none_or(|accept| accept(*ch))
                }
            })
            .take(room)
            .collect();
        if !filtered.is_empty() {
            let after = start + filtered.chars().count();
            history.replace(
                text,
                start_byte..end_byte,
                &filtered,
                kind,
                (cursor, anchor),
                (after, after),
            );
            (cursor, anchor) = (after, after);
            changed = true;
        }
    }
    *cursor_field = cursor.min(text.chars().count());
    *anchor_field = anchor.min(text.chars().count());
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MonospaceMeasure, Vec2};

    struct Proportional;
    impl TextMeasure for Proportional {
        fn measure(&self, text: &str, size: f32) -> Vec2 {
            // 'i' is narrow, 'w' wide, everything else average.
            let width: f32 = text
                .chars()
                .map(|c| match c {
                    'i' | 'l' => 0.3,
                    'w' | 'm' => 0.9,
                    _ => 0.6,
                })
                .sum();
            Vec2::new(width * size, size)
        }
    }

    fn input(edit: impl FnOnce(&mut UiInput)) -> UiInput {
        let mut input = UiInput::default();
        edit(&mut input);
        input
    }

    #[test]
    fn edits_like_a_text_field() {
        let m = &MonospaceMeasure;
        let mut line = LineEditor::new("hello").with_max_len(8);
        assert_eq!(line.cursor(), 5);
        line.apply(&input(|i| i.home = true), m);
        line.apply(&input(|i| i.text = ">".into()), m);
        assert_eq!(line.text(), ">hello");
        line.apply(&input(|i| i.end = true), m);
        line.apply(&input(|i| i.text = " world".into()), m);
        assert_eq!(line.text(), ">hello w", "max length");
        let edit = line.apply(&input(|i| i.backspace = true), m);
        assert!(edit.changed && edit.moved);
        line.apply(
            &input(|i| {
                i.left = true;
                i.shift = true;
            }),
            m,
        );
        assert_eq!(line.selected_text(), " ");
        line.apply(&input(|i| i.delete = true), m);
        assert_eq!(line.text(), ">hello");
        line.apply(&input(|i| i.select_all = true), m);
        line.apply(&input(|i| i.text = "x".into()), m);
        assert_eq!(line.text(), "x");
        let control = line.apply(&input(|i| i.text = "\u{8}".into()), m);
        assert!(!control.changed, "control characters are dropped");
        let keys = line.apply(
            &input(|i| {
                i.up = true;
                i.next = true;
                i.cancel = true;
            }),
            m,
        );
        assert_eq!((keys.vertical, keys.tab, keys.cancelled), (-1, 1, true));
        assert_eq!(line.take(), "x");
        assert_eq!(line.text(), "");
    }

    #[test]
    fn games_set_word_boundaries_paste_and_the_word_modifier() {
        let m = &MonospaceMeasure;
        let ctrl = |i: &mut UiInput| i.modifiers.control = true;
        // Default: a tab separates words.
        let mut line = LineEditor::new("ab\tcd ef");
        line.apply(&input(|i| (ctrl(i), i.left = true).1), m);
        line.apply(&input(|i| (ctrl(i), i.left = true).1), m);
        assert_eq!(line.cursor(), 3);
        // Only spaces separate: the tab stays inside the word.
        let mut line = LineEditor::new("ab\tcd ef").with_word_boundary(|ch| ch == ' ');
        line.apply(&input(|i| (ctrl(i), i.left = true).1), m);
        line.apply(&input(|i| (ctrl(i), i.left = true).1), m);
        assert_eq!(line.cursor(), 0);
        line.apply(&input(|i| (ctrl(i), i.delete = true).1), m);
        assert_eq!(line.text(), "ef");
        line.press(0, false, 0.0);
        line.set_text("ab\tcd ef");
        line.press(1, false, 1.0);
        line.press(1, false, 1.1);
        assert_eq!(line.selected_text(), "ab\tcd", "double-click word");
        // Paste policies.
        for (policy, expected) in [
            (PastePolicy::LinesToSpaces, "a b c"),
            (PastePolicy::DropBreaks, "abc"),
            (PastePolicy::FirstLine, "a"),
        ] {
            let mut clipboard = crate::MemoryClipboard::default();
            crate::Clipboard::set(&mut clipboard, "a\r\nb\tc".to_owned());
            let mut line = LineEditor::new("").with_paste_policy(policy);
            line.apply_with_clipboard(&input(|i| i.paste = true), m, &mut clipboard);
            assert_eq!(line.text(), expected, "{policy:?}");
        }
        // Ctrl only: Alt+Left moves one character.
        let mut line = LineEditor::new("ab cd").with_word_modifier(WordModifier::Control);
        line.apply(&input(|i| (i.modifiers.alt = true, i.left = true).1), m);
        assert_eq!(line.cursor(), 4);
        line.apply(&input(|i| (ctrl(i), i.left = true).1), m);
        assert_eq!(line.cursor(), 3);
    }

    #[test]
    fn carets_are_measured_for_proportional_fonts() {
        let mut line = LineEditor::new("iiwm");
        line.set_cursor(2);
        let size = 10.0;
        assert!((line.caret_x(&Proportional, TextStyle::Body, size) - 6.0).abs() < 1e-4);
        line.set_cursor(4);
        assert!((line.caret_x(&Proportional, TextStyle::Body, size) - 24.0).abs() < 1e-4);
        assert_eq!(line.index_at(&Proportional, TextStyle::Body, size, 14.0), 3);
        line.apply(
            &UiInput {
                home: true,
                shift: true,
                ..UiInput::default()
            },
            &Proportional,
        );
        let (x, width) = line
            .selection_x(&Proportional, TextStyle::Body, size)
            .unwrap();
        assert!(x.abs() < 1e-4 && (width - 24.0).abs() < 1e-4);
    }
}
