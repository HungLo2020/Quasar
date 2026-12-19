//! A text buffer for the code editor: lines of text addressed by character
//! offsets or (line, column) positions, edited by replacing ranges, with
//! grouped undo and redo.
//!
//! Offsets and columns count Unicode scalar values (`char`s). Lines end in
//! `\n`; a file's `\r\n` endings are remembered and written back.
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// A (line, column) position; both start at 0, columns count `char`s.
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

/// One replacement: the characters in `range` become `text`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

/// An undo step: edits (applied in order) and the selections before and
/// after them.
#[derive(Clone, Debug, PartialEq)]
struct Step {
    /// Inverse edits, applied in order to undo.
    undo: Vec<Edit>,
    /// The edits themselves, applied in order to redo.
    redo: Vec<Edit>,
    before: Vec<Range<usize>>,
    after: Vec<Range<usize>>,
    /// What kind of typing made it, for merging runs of typing into one step.
    kind: EditKind,
    at: std::time::Instant,
}

/// What an edit was, for undo grouping: runs of typed characters (or of
/// deletions) within a second merge into one undo step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Deleting,
    Other,
}

/// Line endings of a loaded file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
}

/// The text.
#[derive(Clone, Debug)]
pub struct Buffer {
    lines: Vec<String>,
    /// Character offset of each line's start, plus one past the end.
    starts: Vec<usize>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Bumped by every change (edits, undo, redo).
    version: u64,
    /// `version` when last saved (or loaded).
    saved: u64,
    pub ending: LineEnding,
    /// Whether the last undo step may still take more typing.
    open: bool,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::new("")
    }
}

impl Buffer {
    /// A buffer holding `text` (`\r\n` is read as `\n` and remembered).
    pub fn new(text: &str) -> Self {
        let ending = if text.contains("\r\n") {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        };
        let text = text.replace("\r\n", "\n");
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let mut b = Self {
            lines,
            starts: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            version: 0,
            saved: 0,
            ending,
            open: false,
        };
        b.reindex(0);
        b
    }

    fn reindex(&mut self, from_line: usize) {
        self.starts.truncate(from_line);
        let mut at = if from_line == 0 {
            0
        } else {
            self.starts[from_line - 1] + self.lines[from_line - 1].chars().count() + 1
        };
        for line in &self.lines[from_line..] {
            self.starts.push(at);
            at += line.chars().count() + 1;
        }
        // One past the end: the last line has no newline.
        self.starts.push(at - 1);
    }

    /// The whole text with the file's line endings.
    pub fn text(&self) -> String {
        let sep = match self.ending {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        };
        self.lines.join(sep)
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, i: usize) -> &str {
        self.lines.get(i).map_or("", String::as_str)
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Characters in line `i` (without its newline).
    pub fn line_len(&self, i: usize) -> usize {
        if i + 1 < self.starts.len() {
            let end = if i + 1 == self.lines.len() {
                self.starts[i + 1]
            } else {
                self.starts[i + 1] - 1
            };
            end - self.starts[i]
        } else {
            0
        }
    }

    /// Characters in the buffer (newlines count one).
    pub fn len(&self) -> usize {
        *self.starts.last().unwrap_or(&0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Changed since loaded or last [`Buffer::mark_saved`].
    pub fn is_dirty(&self) -> bool {
        self.version != self.saved
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.version;
        self.open = false;
    }

    /// The offset of `pos`, clamped into the buffer.
    pub fn offset(&self, pos: Pos) -> usize {
        let line = pos.line.min(self.lines.len() - 1);
        self.starts[line] + pos.col.min(self.line_len(line))
    }

    /// The position of `offset`, clamped into the buffer.
    pub fn pos(&self, offset: usize) -> Pos {
        let offset = offset.min(self.len());
        let line = match self.starts[..self.lines.len()].binary_search(&offset) {
            Ok(l) => l,
            Err(l) => l - 1,
        };
        Pos::new(line, offset - self.starts[line])
    }

    /// The character at `offset` (`\n` between lines).
    pub fn char_at(&self, offset: usize) -> Option<char> {
        if offset >= self.len() {
            return None;
        }
        let p = self.pos(offset);
        if p.col == self.line_len(p.line) {
            Some('\n')
        } else {
            self.lines[p.line].chars().nth(p.col)
        }
    }

    /// The text in `range`.
    pub fn slice(&self, range: Range<usize>) -> String {
        let (a, b) = (self.pos(range.start), self.pos(range.end.max(range.start)));
        if a.line == b.line {
            return char_slice(&self.lines[a.line], a.col, b.col).to_owned();
        }
        let mut out = char_slice(&self.lines[a.line], a.col, usize::MAX).to_owned();
        for line in &self.lines[a.line + 1..b.line] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        out.push_str(char_slice(&self.lines[b.line], 0, b.col));
        out
    }

    /// Replaces `edit.range` with `edit.text` and returns the inverse edit.
    /// No undo record is made; see [`Buffer::apply`].
    pub fn replace(&mut self, edit: &Edit) -> Edit {
        let start = edit.range.start.min(self.len());
        let end = edit.range.end.clamp(start, self.len());
        let removed = self.slice(start..end);
        let (a, b) = (self.pos(start), self.pos(end));
        let text = edit.text.replace("\r\n", "\n");
        let head = char_slice(&self.lines[a.line], 0, a.col).to_owned();
        let tail = char_slice(&self.lines[b.line], b.col, usize::MAX).to_owned();
        let mut new: Vec<String> = text.split('\n').map(str::to_owned).collect();
        new[0].insert_str(0, &head);
        new.last_mut().expect("split gives one").push_str(&tail);
        self.lines.splice(a.line..=b.line, new);
        self.reindex(a.line);
        self.version += 1;
        Edit {
            range: start..start + text.chars().count(),
            text: removed,
        }
    }

    /// Applies `edits` (each range in the text as it is before any of
    /// them, non-overlapping) as one undo step, and maps `selections`
    /// through them. Returns the mapped selections.
    pub fn apply(
        &mut self,
        mut edits: Vec<Edit>,
        selections: &[Range<usize>],
        kind: EditKind,
    ) -> Vec<Range<usize>> {
        edits.sort_by_key(|e| (e.range.start, e.range.end));
        // Apply from the end so earlier ranges stay valid; record the
        // inverses in forward order with their final ranges.
        let mut inverse = Vec::with_capacity(edits.len());
        for e in edits.iter().rev() {
            inverse.push(self.replace(e));
        }
        inverse.reverse();
        // Inverse ranges are in pre-edit coordinates of later edits; shift
        // each by the growth of the edits before it.
        let mut shift: isize = 0;
        for (inv, e) in inverse.iter_mut().zip(&edits) {
            let len = inv.range.len();
            let start = (e.range.start as isize + shift) as usize;
            inv.range = start..start + len;
            shift += len as isize - e.range.len() as isize;
        }
        let after: Vec<Range<usize>> = selections.iter().map(|s| map_range(s, &edits)).collect();
        // Redo edits must apply in order to the text as each was left by
        // the previous one, the same coordinates as the inverses' starts.
        let redo: Vec<Edit> = edits
            .iter()
            .zip(&inverse)
            .map(|(e, inv)| Edit {
                range: inv.range.start..inv.range.start + e.range.len(),
                text: e.text.clone(),
            })
            .collect();
        // Undo applies inverses from the last to the first.
        let undo: Vec<Edit> = inverse.into_iter().rev().collect();
        let now = std::time::Instant::now();
        let merge = self.open
            && kind != EditKind::Other
            && self.undo.last().is_some_and(|s| {
                s.kind == kind
                    && now.duration_since(s.at).as_millis() < 1000
                    && s.after == selections
            });
        if merge {
            let last = self.undo.last_mut().expect("checked");
            let mut undo = undo;
            undo.extend(std::mem::take(&mut last.undo));
            last.undo = undo;
            last.redo.extend(redo);
            last.after = after.clone();
            last.at = now;
        } else {
            self.undo.push(Step {
                undo,
                redo,
                before: selections.to_vec(),
                after: after.clone(),
                kind,
                at: now,
            });
        }
        self.open = kind != EditKind::Other;
        self.redo.clear();
        after
    }

    /// Corrects the selections recorded after the last step (when the
    /// caller moved the cursors after applying it), so typing still merges.
    pub fn set_after(&mut self, selections: &[Range<usize>]) {
        if let Some(last) = self.undo.last_mut() {
            last.after = selections.to_vec();
        }
    }

    /// Ends the current undo step so the next typing starts a new one.
    pub fn close_step(&mut self) {
        self.open = false;
    }

    /// Undoes the last step; returns the selections from before it.
    pub fn undo(&mut self) -> Option<Vec<Range<usize>>> {
        let step = self.undo.pop()?;
        for e in &step.undo {
            self.replace(e);
        }
        let before = step.before.clone();
        self.redo.push(step);
        self.open = false;
        Some(before)
    }

    /// Redoes the last undone step; returns the selections after it.
    pub fn redo(&mut self) -> Option<Vec<Range<usize>>> {
        let step = self.redo.pop()?;
        for e in &step.redo {
            self.replace(e);
        }
        let after = step.after.clone();
        self.undo.push(step);
        self.open = false;
        Some(after)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Replaces the whole text (a reload from disk) as one undo step.
    pub fn set_text(&mut self, text: &str) {
        let len = self.len();
        self.apply(
            vec![Edit {
                range: 0..len,
                text: text.replace("\r\n", "\n"),
            }],
            &[],
            EditKind::Other,
        );
    }
}

/// Maps a range through sorted, non-overlapping edits: a position inside
/// a replaced range moves to the end of its replacement.
pub fn map_range(r: &Range<usize>, edits: &[Edit]) -> Range<usize> {
    map_offset(r.start, edits)..map_offset(r.end, edits)
}

pub fn map_offset(o: usize, edits: &[Edit]) -> usize {
    let mut shift: isize = 0;
    for e in edits {
        let len = e.text.chars().count() as isize;
        if o < e.range.start {
            break;
        }
        if o <= e.range.end {
            return (e.range.start as isize + shift + len) as usize;
        }
        shift += len - e.range.len() as isize;
    }
    (o as isize + shift) as usize
}

/// The `char`s `from..to` of `s` (clamped).
pub fn char_slice(s: &str, from: usize, to: usize) -> &str {
    let mut idx = s
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(s.len()));
    let a = idx.by_ref().nth(from).unwrap_or(s.len());
    if to == usize::MAX {
        return &s[a..];
    }
    let b = if to > from {
        idx.nth(to - from - 1).unwrap_or(s.len())
    } else {
        a
    };
    &s[a..b.max(a)]
}

/// The byte index of char column `col` in `s` (clamped to the end).
pub fn byte_of(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_and_offsets() {
        let b = Buffer::new("ab\ncdé\n\nx");
        assert_eq!(b.line_count(), 4);
        assert_eq!(b.len(), 9);
        assert_eq!(b.offset(Pos::new(1, 2)), 5);
        assert_eq!(b.pos(5), Pos::new(1, 2));
        assert_eq!(b.pos(7), Pos::new(2, 0));
        assert_eq!(b.pos(9), Pos::new(3, 1));
        assert_eq!(b.pos(99), Pos::new(3, 1));
        assert_eq!(b.char_at(2), Some('\n'));
        assert_eq!(b.char_at(5), Some('é'));
        assert_eq!(b.slice(1..8), "b\ncdé\n\n");
        assert_eq!(b.line_len(1), 3);
    }

    #[test]
    fn replace_and_inverse() {
        let mut b = Buffer::new("hello\nworld");
        let inv = b.replace(&Edit {
            range: 3..8,
            text: "P\nQ\nR".into(),
        });
        assert_eq!(b.text(), "helP\nQ\nRrld");
        b.replace(&inv);
        assert_eq!(b.text(), "hello\nworld");
    }

    #[test]
    fn multi_edit_undo_redo() {
        let mut b = Buffer::new("a\nb\nc");
        let sel = b.apply(
            vec![
                Edit {
                    range: 0..0,
                    text: "// ".into(),
                },
                Edit {
                    range: 4..4,
                    text: "// ".into(),
                },
                Edit {
                    range: 2..2,
                    text: "// ".into(),
                },
            ],
            &[1..1, 3..3, 5..5],
            EditKind::Other,
        );
        assert_eq!(b.text(), "// a\n// b\n// c");
        assert_eq!(sel, vec![4..4, 9..9, 14..14]);
        let before = b.undo().unwrap();
        assert_eq!(b.text(), "a\nb\nc");
        assert_eq!(before, vec![1..1, 3..3, 5..5]);
        b.redo().unwrap();
        assert_eq!(b.text(), "// a\n// b\n// c");
        assert!(b.is_dirty());
    }

    #[test]
    fn typing_merges_into_one_step() {
        let mut b = Buffer::new("");
        let mut sel: Vec<std::ops::Range<usize>> = std::iter::once(0..0).collect();
        for (i, c) in "fn main".chars().enumerate() {
            sel = b.apply(
                vec![Edit {
                    range: i..i,
                    text: c.to_string(),
                }],
                &sel,
                EditKind::Typing,
            );
        }
        assert_eq!(b.text(), "fn main");
        b.undo();
        assert_eq!(b.text(), "");
        assert!(!b.can_undo());
    }

    #[test]
    fn crlf_round_trips() {
        let b = Buffer::new("a\r\nb\r\n");
        assert_eq!(b.line_count(), 3);
        assert_eq!(b.text(), "a\r\nb\r\n");
    }

    #[test]
    fn char_slices() {
        assert_eq!(char_slice("héllo", 1, 3), "él");
        assert_eq!(char_slice("héllo", 3, usize::MAX), "lo");
        assert_eq!(char_slice("hé", 5, 9), "");
        assert_eq!(byte_of("hé!", 2), 3);
    }
}
