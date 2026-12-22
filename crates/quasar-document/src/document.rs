//! The text itself: a rope with undo history and a log of recent changes.
use crate::format::{self, Decoded, FormatError, TextFormat};
use crate::map::{Follow, PositionMap};
use crate::selection::Selection;
use crate::width;
use ropey::Rope;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

/// The most bytes one document holds. A guard for memory: edits stay fast
/// at any size.
pub const MAX_BYTES: usize = 1024 * 1024 * 1024;
/// Undo history is trimmed, oldest first and whole steps at a time, beyond
/// this many bytes, steps or replacements. The newest step always stays.
const HISTORY_BYTES: usize = 64 * 1024 * 1024;
const HISTORY_STEPS: usize = 10_000;
const HISTORY_REPLACEMENTS: usize = 200_000;
/// The change log keeps this many changes and bytes of inserted text.
const LOG_CHANGES: usize = 4096;
const LOG_BYTES: usize = 8 * 1024 * 1024;
/// Typing continues an undo step when it follows within this time.
const TYPING_PAUSE: Duration = Duration::from_millis(1000);

/// A line and a column, both from 0. Columns count `char`s, so they mean
/// the same to a person, a script and an agent whatever the text encoding.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// One replacement: the bytes in `range` become `text`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self {
            range,
            text: text.into(),
        }
    }

    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self::new(at..at, text)
    }

    pub fn delete(range: Range<usize>) -> Self {
        Self::new(range, "")
    }
}

/// What an edit was, for grouping undo: a run of typing (or of deleting)
/// without a pause is undone together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Deleting,
    Other,
}

/// Why edits were refused. The document is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    /// A range reaches past the end, runs backwards or splits a character.
    BadRange,
    Overlap,
    /// The document would pass [`MAX_BYTES`].
    TooLarge,
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BadRange => "the edit's range is not in the text",
            Self::Overlap => "the edits overlap",
            Self::TooLarge => "the text would be larger than 1 GiB",
        })
    }
}

impl std::error::Error for EditError {}

/// One replacement that was made, with what others need to follow it:
/// language servers, highlighting, wrapped rows and other views. Offsets
/// and positions are in the text as it was just before this change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The bytes replaced.
    pub range: Range<usize>,
    /// What replaced them.
    pub text: Arc<str>,
    /// The range's ends as (line, UTF-16 column), as language servers
    /// count.
    pub start: (usize, usize),
    pub end: (usize, usize),
    /// Line breaks in `text`.
    pub new_breaks: usize,
}

impl Change {
    /// The first line touched, how many lines the replaced text spanned
    /// (at least one) and how many the new text spans.
    pub fn lines(&self) -> (usize, usize, usize) {
        (
            self.start.0,
            self.end.0 - self.start.0 + 1,
            self.new_breaks + 1,
        )
    }
}

#[derive(Clone, Debug)]
struct Replacement {
    start: usize,
    removed: String,
    inserted: String,
}

impl Replacement {
    fn bytes(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }
}

/// What one undo reverts.
#[derive(Clone, Debug)]
struct Step {
    /// In the order they were made.
    replacements: Vec<Replacement>,
    before: Vec<Selection>,
    after: Vec<Selection>,
    kind: EditKind,
    at: Instant,
    /// The content's identity on either side.
    from: u64,
    to: u64,
}

impl Step {
    fn bytes(&self) -> usize {
        self.replacements.iter().map(Replacement::bytes).sum()
    }
}

/// Text being edited. Offsets are bytes; line breaks are always `\n`
/// inside, and [`Document::to_bytes`] writes back the file's own encoding
/// and line endings.
#[derive(Clone, Debug)]
pub struct Document {
    text: Rope,
    /// How the text is stored on disk.
    format: TextFormat,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    history_bytes: usize,
    history_replacements: usize,
    /// Whether typing may still join the newest step.
    open: bool,
    version: u64,
    /// Identity of the content: undoing back to a state restores its value.
    content: u64,
    next_content: u64,
    saved: Option<u64>,
    saved_format: TextFormat,
    /// The changes that led to `version`, oldest first.
    log: VecDeque<Change>,
    log_bytes: usize,
}

impl Default for Document {
    fn default() -> Self {
        Self::new("")
    }
}

impl Document {
    /// A document holding `text`, counted as saved. `\r\n` and `\r` line
    /// endings are remembered.
    pub fn new(text: &str) -> Self {
        let (text, line_ending, mixed_line_endings) = format::normalize(text);
        Self::with_format(
            Rope::from_str(&text),
            TextFormat {
                line_ending,
                mixed_line_endings,
                ..TextFormat::default()
            },
        )
    }

    /// A document from a file's bytes, in whatever encoding they are in.
    /// Binary files are refused. The second value is something the person
    /// should know, such as an encoding that had to be guessed.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<(Self, Option<String>), FormatError> {
        Self::from_bytes_as(bytes, None)
    }

    /// [`Document::from_bytes`] reading the bytes as `encoding`.
    pub fn from_bytes_as(
        bytes: Vec<u8>,
        encoding: Option<&str>,
    ) -> Result<(Self, Option<String>), FormatError> {
        if bytes.len() > MAX_BYTES {
            return Err(FormatError::TooLarge);
        }
        let Decoded {
            text,
            format,
            notice,
        } = format::decode(bytes, encoding).map_err(|(e, _)| e)?;
        Ok((Self::with_format(Rope::from_str(&text), format), notice))
    }

    fn with_format(text: Rope, format: TextFormat) -> Self {
        Self {
            text,
            saved_format: format.clone(),
            format,
            undo: VecDeque::new(),
            redo: Vec::new(),
            history_bytes: 0,
            history_replacements: 0,
            open: false,
            version: 0,
            content: 0,
            next_content: 1,
            saved: Some(0),
            log: VecDeque::new(),
            log_bytes: 0,
        }
    }

    // ----- Reading -----

    /// A copy of the whole text, with `\n` line breaks. [`Document::slice`],
    /// [`Document::line`] and [`Document::rope`] copy less.
    pub fn text(&self) -> String {
        self.text.to_string()
    }

    /// The text as a rope. Cloning a rope is cheap, so a background thread
    /// can work on a snapshot.
    pub fn rope(&self) -> &Rope {
        &self.text
    }

    /// The bytes to write to the file: its encoding, byte-order mark and
    /// line endings.
    pub fn to_bytes(&self) -> Result<Vec<u8>, FormatError> {
        format::encode(&self.text, &self.format)
    }

    pub fn len(&self) -> usize {
        self.text.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The text in `range`, clamped into the document.
    pub fn slice(&self, range: Range<usize>) -> Cow<'_, str> {
        let start = self.floor(range.start);
        let end = self.floor(range.end).max(start);
        let slice = self.text.byte_slice(start..end);
        match slice.as_str() {
            Some(s) => Cow::Borrowed(s),
            None => Cow::Owned(slice.to_string()),
        }
    }

    /// Lines in the document: at least one, and an empty last one after a
    /// final line break.
    pub fn line_count(&self) -> usize {
        self.text.len_lines()
    }

    /// Line `i` without its line break; empty past the end.
    pub fn line(&self, i: usize) -> Cow<'_, str> {
        self.slice(self.line_range(i))
    }

    /// The bytes of line `i` without its line break.
    pub fn line_range(&self, i: usize) -> Range<usize> {
        let start = self.line_start(i);
        let end = if i + 1 < self.line_count() {
            self.line_start(i + 1) - 1
        } else {
            self.len()
        };
        start..end.max(start)
    }

    /// Where line `i` starts; the end of the text past the last line.
    pub fn line_start(&self, i: usize) -> usize {
        if i < self.line_count() {
            self.text.line_to_byte(i)
        } else {
            self.len()
        }
    }

    /// `char`s in line `i` without its line break.
    pub fn line_len(&self, i: usize) -> usize {
        let r = self.line_range(i);
        self.text.byte_to_char(r.end) - self.text.byte_to_char(r.start)
    }

    /// The line holding `offset`.
    pub fn line_of(&self, offset: usize) -> usize {
        self.text.byte_to_line(offset.min(self.len()))
    }

    /// The spaces and tabs line `i` starts with.
    pub fn indent_of(&self, i: usize) -> String {
        self.line(i)
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .collect()
    }

    /// The character at `offset`.
    pub fn char_at(&self, offset: usize) -> Option<char> {
        (offset < self.len()).then(|| self.text.char(self.text.byte_to_char(offset)))
    }

    /// The character just before `offset`.
    pub fn char_before(&self, offset: usize) -> Option<char> {
        let i = self.text.byte_to_char(offset.min(self.len()));
        i.checked_sub(1).map(|i| self.text.char(i))
    }

    // ----- Positions -----

    /// The offset of `pos`, clamped into its line and the document.
    pub fn offset(&self, pos: Pos) -> usize {
        let line = pos.line.min(self.line_count() - 1);
        let r = self.line_range(line);
        let start = self.text.byte_to_char(r.start);
        let end = self.text.byte_to_char(r.end);
        self.text
            .char_to_byte(start.saturating_add(pos.col).min(end))
    }

    /// The position of `offset`, clamped into the document.
    pub fn pos(&self, offset: usize) -> Pos {
        let offset = self.floor(offset);
        let line = self.text.byte_to_line(offset);
        Pos::new(
            line,
            self.text.byte_to_char(offset) - self.text.line_to_char(line),
        )
    }

    /// (line, UTF-16 column) of `offset`, as language servers count.
    pub fn utf16_pos(&self, offset: usize) -> (usize, usize) {
        let offset = self.floor(offset);
        let line = self.text.byte_to_line(offset);
        let units = |char: usize| self.text.char_to_utf16_cu(char);
        (
            line,
            units(self.text.byte_to_char(offset)) - units(self.text.line_to_char(line)),
        )
    }

    /// The offset of (line, UTF-16 column), clamped to the line.
    pub fn offset_of_utf16_pos(&self, line: usize, col: usize) -> usize {
        if line >= self.line_count() {
            return self.len();
        }
        let start = self.text.char_to_utf16_cu(self.text.line_to_char(line));
        let end_char = self.text.byte_to_char(self.line_range(line).end);
        let at = start
            .saturating_add(col)
            .min(self.text.char_to_utf16_cu(end_char));
        self.text.char_to_byte(self.text.utf16_cu_to_char(at))
    }

    /// UTF-16 units before `offset`, as input methods and screen readers
    /// count.
    pub fn utf16_len_to(&self, offset: usize) -> usize {
        self.text
            .char_to_utf16_cu(self.text.byte_to_char(self.floor(offset)))
    }

    /// The offset after `units` UTF-16 units; `None` past the end.
    pub fn offset_of_utf16(&self, units: usize) -> Option<usize> {
        (units <= self.text.len_utf16_cu())
            .then(|| self.text.char_to_byte(self.text.utf16_cu_to_char(units)))
    }

    /// The screen column of `offset` in its line, with tab stops every
    /// `tab` columns and wide characters taking two.
    pub fn display_col(&self, offset: usize, tab: usize) -> usize {
        let offset = self.floor(offset);
        let start = self.text.line_to_byte(self.text.byte_to_line(offset));
        width::rope_width(self.text.byte_slice(start..offset), tab)
    }

    /// The offset in line `line` shown at screen column `col`: the start of
    /// the character covering it, or the line's end.
    pub fn offset_at_display_col(&self, line: usize, col: usize, tab: usize) -> usize {
        let r = self.line_range(line);
        r.start + width::rope_column_offset(self.text.byte_slice(r.clone()), col, tab)
    }

    /// Whether `offset` is between two characters (or at an end).
    pub fn is_boundary(&self, offset: usize) -> bool {
        offset <= self.len() && self.floor(offset) == offset
    }

    /// The closest character boundary at or before `offset`.
    pub fn floor(&self, offset: usize) -> usize {
        let offset = offset.min(self.len());
        self.text.char_to_byte(self.text.byte_to_char(offset))
    }

    /// The end of the character a person sees after `offset` (an accented
    /// letter or an emoji sequence is one step).
    pub fn next_grapheme(&self, offset: usize) -> usize {
        let len = self.len();
        if offset >= len {
            return len;
        }
        let (mut chunk, mut chunk_start, _, _) = self.text.chunk_at_byte(offset);
        let mut cursor = GraphemeCursor::new(offset, len, true);
        loop {
            match cursor.next_boundary(chunk, chunk_start) {
                Ok(n) => return n.unwrap_or(len),
                Err(GraphemeIncomplete::NextChunk) => {
                    chunk_start += chunk.len();
                    chunk = self.text.chunk_at_byte(chunk_start).0;
                }
                Err(GraphemeIncomplete::PreContext(n)) => {
                    let (context, start, _, _) = self.text.chunk_at_byte(n - 1);
                    cursor.provide_context(&context[..n - start], start);
                }
                Err(_) => return (offset + 1).min(len),
            }
        }
    }

    /// The start of the character a person sees before `offset`.
    pub fn previous_grapheme(&self, offset: usize) -> usize {
        let offset = offset.min(self.len());
        if offset == 0 {
            return 0;
        }
        let (mut chunk, mut chunk_start, _, _) = self.text.chunk_at_byte(offset);
        let mut cursor = GraphemeCursor::new(offset, self.len(), true);
        loop {
            match cursor.prev_boundary(chunk, chunk_start) {
                Ok(n) => return n.unwrap_or(0),
                Err(GraphemeIncomplete::PrevChunk) => {
                    (chunk, chunk_start, _, _) = self.text.chunk_at_byte(chunk_start - 1);
                }
                Err(GraphemeIncomplete::PreContext(n)) => {
                    let (context, start, _, _) = self.text.chunk_at_byte(n - 1);
                    cursor.provide_context(&context[..n - start], start);
                }
                Err(_) => return offset - 1,
            }
        }
    }

    // ----- Editing -----

    /// Makes `edits`, given in any order with ranges in the text as it is
    /// now, as one undo step. `selections` are the cursors before the edit;
    /// undo gives them back. Returns where each replacement ended up, in
    /// the order given.
    ///
    /// Either every edit is made or none.
    pub fn apply(
        &mut self,
        edits: &[Edit],
        selections: &[Selection],
        kind: EditKind,
    ) -> Result<Vec<Range<usize>>, EditError> {
        let mut order: Vec<usize> = (0..edits.len()).collect();
        order.sort_by_key(|&i| (edits[i].range.start, edits[i].range.end));
        let mut size = self.len();
        for e in edits {
            let r = &e.range;
            if r.start > r.end || !self.is_boundary(r.start) || !self.is_boundary(r.end) {
                return Err(EditError::BadRange);
            }
            size -= r.len().min(size);
        }
        if order
            .windows(2)
            .any(|w| edits[w[0]].range.end > edits[w[1]].range.start)
        {
            return Err(EditError::Overlap);
        }
        let texts: Vec<Cow<'_, str>> = edits.iter().map(|e| format::normalize(&e.text).0).collect();
        if texts.iter().map(|t| t.len()).sum::<usize>() + size > MAX_BYTES {
            return Err(EditError::TooLarge);
        }
        let mut placed = vec![0..0; edits.len()];
        let mut shift = 0isize;
        for &i in &order {
            let r = &edits[i].range;
            let start = r.start.saturating_add_signed(shift);
            placed[i] = start..start + texts[i].len();
            shift += texts[i].len() as isize - r.len() as isize;
        }
        // From the last to the first, so earlier ranges stay valid.
        let mut replacements = Vec::with_capacity(edits.len());
        for &i in order.iter().rev() {
            let r = edits[i].range.clone();
            let removed = self.slice(r.clone()).into_owned();
            if removed == *texts[i] {
                continue;
            }
            self.replace(r.clone(), &texts[i]);
            replacements.push(Replacement {
                start: r.start,
                removed,
                inserted: texts[i].clone().into_owned(),
            });
        }
        if !replacements.is_empty() {
            self.record(replacements, selections, kind);
        }
        Ok(placed)
    }

    /// Replaces the whole text (a reload, a formatter's output) as one undo
    /// step, touching only the part that differs so cursors and colours
    /// elsewhere stay. Returns whether anything did.
    pub fn set_text(&mut self, text: &str, selections: &[Selection]) -> Result<bool, EditError> {
        let text = format::normalize(text).0;
        let old = self.text();
        let prefix: usize = old
            .chars()
            .zip(text.chars())
            .take_while(|&(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let suffix: usize = old[prefix..]
            .chars()
            .rev()
            .zip(text[prefix..].chars().rev())
            .take_while(|&(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        let edit = Edit::new(
            prefix..old.len() - suffix,
            &text[prefix..text.len() - suffix],
        );
        if edit.range.is_empty() && edit.text.is_empty() {
            return Ok(false);
        }
        self.apply(&[edit], selections, EditKind::Other)?;
        Ok(true)
    }

    /// Adds text at the end without an undo step and without counting as a
    /// change to save: output of a task or a log shown in an editor.
    pub fn append_output(&mut self, text: &str) -> Result<(), EditError> {
        let text = format::normalize(text).0;
        if self.len() + text.len() > MAX_BYTES {
            return Err(EditError::TooLarge);
        }
        if !text.is_empty() {
            let end = self.len();
            self.replace(end..end, &text);
        }
        Ok(())
    }

    fn replace(&mut self, r: Range<usize>, text: &str) {
        self.version += 1;
        let new_breaks = text.bytes().filter(|b| *b == b'\n').count();
        if text.len() > LOG_BYTES {
            self.log.clear();
            self.log_bytes = 0;
        } else {
            let (start, end) = (self.utf16_pos(r.start), self.utf16_pos(r.end));
            self.log.push_back(Change {
                range: r.clone(),
                text: text.into(),
                start,
                end,
                new_breaks,
            });
            self.log_bytes += text.len();
            while self.log.len() > LOG_CHANGES || self.log_bytes > LOG_BYTES {
                let first = self.log.pop_front().expect("over a limit, so not empty");
                self.log_bytes -= first.text.len();
            }
        }
        let first = self.text.byte_to_char(r.start);
        let last = self.text.byte_to_char(r.end);
        self.text.remove(first..last);
        self.text.insert(first, text);
    }

    fn record(&mut self, new: Vec<Replacement>, selections: &[Selection], kind: EditKind) {
        let now = Instant::now();
        let from = self.content;
        self.content = self.next_content;
        self.next_content += 1;
        for step in std::mem::take(&mut self.redo) {
            self.history_bytes -= step.bytes();
        }
        self.history_bytes += new.iter().map(Replacement::bytes).sum::<usize>();
        let after = {
            let mut map = PositionMap::new(new.iter().map(|r| {
                let end = r.start + r.removed.len();
                crate::map::Moved::new(r.start, end, &r.inserted)
            }));
            selections
                .iter()
                .map(|s| Selection {
                    anchor: map.map(Follow::After, s.anchor).unwrap_or(s.anchor),
                    head: map.map(Follow::After, s.head).unwrap_or(s.head),
                })
                .collect::<Vec<_>>()
        };
        let joins = self.open
            && kind != EditKind::Other
            && self.undo.back().is_some_and(|s| {
                s.kind == kind && now.duration_since(s.at) < TYPING_PAUSE && s.after == selections
            });
        self.open = kind != EditKind::Other;
        if joins {
            let step = self.undo.back_mut().expect("checked");
            // One cursor typing on grows one replacement.
            if let ([last], [next]) = (&mut step.replacements[..], &new[..])
                && next.removed.is_empty()
                && last.start + last.inserted.len() == next.start
            {
                last.inserted.push_str(&next.inserted);
            } else {
                self.history_replacements += new.len();
                step.replacements.extend(new);
            }
            step.after = after;
            step.at = now;
            step.to = self.content;
        } else {
            self.history_replacements += new.len();
            self.undo.push_back(Step {
                replacements: new,
                before: selections.to_vec(),
                after,
                kind,
                at: now,
                from,
                to: self.content,
            });
        }
        while self.undo.len() > 1
            && (self.undo.len() > HISTORY_STEPS
                || self.history_bytes > HISTORY_BYTES
                || self.history_replacements > HISTORY_REPLACEMENTS)
        {
            let old = self.undo.pop_front().expect("more than one");
            self.history_bytes -= old.bytes();
            self.history_replacements -= old.replacements.len();
        }
    }

    /// Records where the cursors were put after the newest edit, so redo
    /// restores them and typing on joins its undo step.
    pub fn set_selections_after(&mut self, selections: &[Selection]) {
        if let Some(step) = self.undo.back_mut() {
            step.after = selections.to_vec();
        }
    }

    /// Ends the current undo step: typing that follows starts a new one.
    pub fn end_step(&mut self) {
        self.open = false;
    }

    /// Undoes one step and returns the cursors from before it.
    pub fn undo(&mut self) -> Option<Vec<Selection>> {
        let step = self.undo.pop_back()?;
        for r in step.replacements.iter().rev() {
            self.replace(r.start..r.start + r.inserted.len(), &r.removed);
        }
        self.history_replacements -= step.replacements.len();
        self.content = step.from;
        self.open = false;
        let selections = step.before.clone();
        self.redo.push(step);
        Some(selections)
    }

    /// Redoes one step and returns the cursors from after it.
    pub fn redo(&mut self) -> Option<Vec<Selection>> {
        let step = self.redo.pop()?;
        for r in &step.replacements {
            self.replace(r.start..r.start + r.removed.len(), &r.inserted);
        }
        self.history_replacements += step.replacements.len();
        self.content = step.to;
        self.open = false;
        let selections = step.after.clone();
        self.undo.push_back(step);
        Some(selections)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    // ----- Following changes -----

    /// A number that grows with every change, undo and redo included.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The changes made since `version`, in order, or `None` when they are
    /// no longer known (start over from the whole text). Each follower
    /// keeps the version it last saw, so any number can follow.
    pub fn changes_since(&self, version: u64) -> Option<impl Iterator<Item = &Change> + Clone> {
        let missing = self.version.checked_sub(version)? as usize;
        let from = self.log.len().checked_sub(missing)?;
        Some(self.log.range(from..))
    }

    /// Where positions from `version` are now; `None` when the changes are
    /// no longer known.
    pub fn map_since(&self, version: u64) -> Option<PositionMap> {
        Some(PositionMap::of_changes(self.changes_since(version)?))
    }

    // ----- Saving -----

    /// Whether the text or its format differ from what was last saved.
    /// Undoing back to the saved text makes it unmodified again.
    pub fn is_modified(&self) -> bool {
        self.saved != Some(self.content) || self.format != self.saved_format
    }

    /// The text was written to its file.
    pub fn mark_saved(&mut self) {
        self.saved = Some(self.content);
        self.format.mixed_line_endings = false;
        self.saved_format = self.format.clone();
        self.open = false;
    }

    /// The text is on no disk (a restored draft, a deleted file).
    pub fn mark_unsaved(&mut self) {
        self.saved = None;
    }

    pub fn format(&self) -> &TextFormat {
        &self.format
    }

    /// Changes how the text is stored; refused when the encoding cannot
    /// store it.
    pub fn set_format(&mut self, format: TextFormat) -> Result<(), FormatError> {
        format::check(&self.text, &format)?;
        self.format = format;
        Ok(())
    }
}
