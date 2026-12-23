//! Rows of soft-wrapped lines, for drawing, clicking and moving the cursor.
use crate::document::{Change, Document};
use crate::width::grapheme_width;
use ropey::RopeSlice;
use std::{borrow::Cow, collections::HashMap, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;

/// One visual row of a line: a byte range within the line and the display
/// column (measured from the line start) at which it begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub start: usize,
    pub end: usize,
    pub col: usize,
}

fn cells(line: &str) -> Box<dyn Iterator<Item = (usize, usize, bool)> + '_> {
    // (byte offset, grapheme byte length, is whitespace)
    if line.is_ascii() {
        Box::new(
            line.bytes()
                .enumerate()
                // Classified like the grapheme path below, so a re-wrapped window
                // agrees with the whole line whichever path each takes.
                .map(|(i, b)| (i, 1, char::from(b).is_whitespace())),
        )
    } else {
        Box::new(
            line.grapheme_indices(true)
                .map(|(i, g)| (i, g.len(), g.chars().all(char::is_whitespace))),
        )
    }
}

/// Split a line (without its line break) into rows at most `width` columns
/// wide, breaking after whitespace when a row contains any.
///
/// [`WrapCache`] keeps the result for lines shown again and again.
pub fn wrap_line(line: &str, width: usize, tab: usize) -> Vec<Row> {
    Wrapped::new(line, width, tab).rows.to_vec()
}

/// Bytes past an edit scanned for the rows to line up again before the
/// rest of the line is read.
const WINDOW: usize = 64 * 1024;

/// A wrapped line and where scanning stood when each row began, so an edit
/// re-wraps only the rows it can change.
#[derive(Clone, Debug)]
struct Wrapped {
    rows: Arc<Vec<Row>>,
    /// Per row: the cell whose overflow began it and the column before it.
    resume: Vec<(usize, usize)>,
    /// The line may contain a tab, whose width depends on its column.
    tabs: bool,
}

/// Continue wrapping with `row` open, at line byte `base` (the start of
/// `text`) and column `x`. `resumed` means the cell at `base` already broke
/// `row` off the previous one. Returns true when `converged` accepts a new
/// row (given it, its cell, the column before it and the cell's end); that
/// row is then left to the caller.
#[allow(clippy::too_many_arguments)]
fn scan(
    text: &str,
    base: usize,
    len: usize,
    mut row: Row,
    mut x: usize,
    resumed: bool,
    width: usize,
    tab: usize,
    rows: &mut Vec<Row>,
    resume: &mut Vec<(usize, usize)>,
    mut converged: impl FnMut(&Row, usize, usize, usize) -> bool,
) -> bool {
    // Last break opportunity within the current row: (byte, column).
    let mut breakpoint: Option<(usize, usize)> = None;
    let mut check = !resumed;
    for (j, size, space) in cells(text) {
        let i = base + j;
        let w = grapheme_width(&text[j..j + size], x, tab);
        if check && x + w - row.col > width && i > row.start {
            let (start, col) = breakpoint
                .filter(|(b, _)| *b > row.start && *b <= i)
                .unwrap_or((i, x));
            row.end = start;
            rows.push(row);
            row = Row {
                start,
                end: len,
                col,
            };
            breakpoint = None;
            if converged(&row, i, x, i + size) {
                return true;
            }
            resume.push((i, x));
        }
        check = true;
        x += w;
        if space {
            breakpoint = Some((i + size, x));
        }
    }
    row.end = len;
    rows.push(row);
    false
}

impl Wrapped {
    fn new(line: &str, width: usize, tab: usize) -> Self {
        let (width, tab) = (width.max(1), tab.max(1));
        let mut rows = vec![];
        let mut resume = vec![(0, 0)];
        let first = Row {
            start: 0,
            end: line.len(),
            col: 0,
        };
        let never = |_: &Row, _, _, _| false;
        scan(
            line,
            0,
            line.len(),
            first,
            0,
            false,
            width,
            tab,
            &mut rows,
            &mut resume,
            never,
        );
        Self {
            rows: Arc::new(rows),
            resume,
            tabs: line.contains('\t'),
        }
    }

    /// The rows after the bytes `lo..hi` of the wrapped text became
    /// `lo..hi + delta` of `line` (the whole new line, without its break).
    /// Rows before the change are kept, and once a row begins at the same
    /// place in the unchanged text after it, the rest are shifted copies.
    fn edited(
        &self,
        line: RopeSlice,
        lo: usize,
        hi: usize,
        delta: isize,
        width: usize,
        tab: usize,
    ) -> Self {
        let (width, tab) = (width.max(1), tab.max(1));
        let len = line.len_bytes();
        let changed_end = hi.saturating_add_signed(delta);
        // The row before the last one begun before the change: its break
        // decision may read the cell the change touches.
        let begun = self.resume.partition_point(|(cell, _)| *cell < lo);
        let restart = begun.saturating_sub(2);
        let (cell, x) = self.resume[restart];
        let row = Row {
            start: self.rows[restart].start,
            end: len,
            col: self.rows[restart].col,
        };
        let text = |from: usize, to: usize| -> Cow<'_, str> {
            let slice = line.byte_slice(from..to);
            match slice.as_str() {
                Some(s) => Cow::Borrowed(s),
                None => Cow::Owned(slice.to_string()),
            }
        };
        let mut tabs = self.tabs;
        let mut attempt = |to: usize| {
            let mut rows = self.rows[..restart].to_vec();
            let mut resume = self.resume[..=restart].to_vec();
            let window = text(cell, to);
            tabs |= window[..changed_end.clamp(cell, to) - cell].contains('\t');
            let tail = std::cell::Cell::new(None);
            let converged = |row: &Row, i: usize, x: usize, end: usize| {
                if row.start < changed_end || end >= to && to < len {
                    return false;
                }
                let old_start = row.start.checked_add_signed(-delta);
                let Some(m) =
                    old_start.and_then(|s| self.rows.binary_search_by_key(&s, |r| r.start).ok())
                else {
                    return false;
                };
                let (old_cell, old_x) = self.resume[m];
                let old = self.rows[m];
                let dcol = row.col as isize - old.col as isize;
                let lined_up = i.checked_add_signed(-delta) == Some(old_cell)
                    && x - row.col == old_x - old.col
                    && (!self.tabs || dcol.rem_euclid(tab as isize) == 0);
                if lined_up {
                    tail.set(Some((m, dcol)));
                }
                lined_up
            };
            let done = scan(
                &window,
                cell,
                len,
                row,
                x,
                restart > 0,
                width,
                tab,
                &mut rows,
                &mut resume,
                converged,
            );
            if let (true, Some((m, dcol))) = (done, tail.get()) {
                let shift = |n: usize, by: isize| n.saturating_add_signed(by);
                rows.extend(self.rows[m..].iter().map(|r| Row {
                    start: shift(r.start, delta),
                    end: shift(r.end, delta),
                    col: shift(r.col, dcol),
                }));
                resume.extend(
                    self.resume[m..]
                        .iter()
                        .map(|(i, x)| (shift(*i, delta), shift(*x, dcol))),
                );
                return Some((rows, resume));
            }
            (to == len).then_some((rows, resume))
        };
        // Usually the rows line up again soon after the change.
        let near =
            line.char_to_byte(line.byte_to_char(changed_end.saturating_add(WINDOW).min(len)));
        let (rows, resume) = attempt(near).or_else(|| attempt(len)).unwrap();
        Self {
            rows: Arc::new(rows),
            resume,
            tabs,
        }
    }
}

/// Lines kept wrapped, and rows they may hold together (the line in use is
/// kept even when it alone holds more).
const ENTRIES: usize = 128;
const ROWS: usize = 131_072;

/// Wrapped lines of one document, kept between frames and cursor moves.
/// They follow edits: lines an edit does not touch keep their rows, and a
/// line edited inside is wrapped again only around the change, so typing in
/// a line of many megabytes stays fast.
#[derive(Clone, Debug, Default)]
pub struct WrapCache {
    /// The document version the entries describe.
    version: u64,
    /// By (line, width, tab width).
    entries: HashMap<(usize, usize, usize), Entry>,
}

#[derive(Clone, Debug)]
struct Entry {
    start: usize,
    len: usize,
    wrapped: Wrapped,
    /// Bytes `lo..hi` of the wrapped text since became `lo..hi + delta`.
    changed: Option<(usize, usize, isize)>,
}

impl Entry {
    /// Follows a change; false when it changes where the line ends.
    fn follow(&mut self, line: &mut usize, change: &Change) -> bool {
        let r = &change.range;
        let old_breaks = change.end.0 - change.start.0;
        let delta = change.text.len() as isize - r.len() as isize;
        if r.end < self.start {
            self.start = self.start.saturating_add_signed(delta);
            *line = *line + change.new_breaks - old_breaks;
            return true;
        }
        if r.start > self.start + self.len {
            return true;
        }
        if old_breaks > 0 || change.new_breaks > 0 {
            return false;
        }
        // Within the line: widen the changed span to cover this change.
        let (a, b) = (r.start - self.start, r.end - self.start);
        self.changed = Some(match self.changed {
            None => (a, b, delta),
            Some((lo, hi, before)) => {
                let end = hi.saturating_add_signed(before).max(b);
                (
                    lo.min(a),
                    end.saturating_add_signed(-before),
                    before + delta,
                )
            }
        });
        self.len = self.len.saturating_add_signed(delta);
        true
    }
}

impl WrapCache {
    fn follow(&mut self, document: &Document) {
        let version = std::mem::replace(&mut self.version, document.version());
        if version == document.version() {
            return;
        }
        let Some(changes) = document.changes_since(version) else {
            self.entries.clear();
            return;
        };
        self.entries = std::mem::take(&mut self.entries)
            .into_iter()
            .filter_map(|((mut line, width, tab), mut entry)| {
                changes
                    .clone()
                    .all(|change| entry.follow(&mut line, change))
                    .then_some(((line, width, tab), entry))
            })
            .collect();
    }

    /// The rows of `line` at most `width` columns wide. Use one cache for
    /// each document.
    pub fn rows(
        &mut self,
        document: &Document,
        line: usize,
        width: usize,
        tab: usize,
    ) -> Arc<Vec<Row>> {
        self.follow(document);
        let range = document.line_range(line);
        let key = (line, width, tab);
        if let Some(entry) = self
            .entries
            .get_mut(&key)
            .filter(|e| e.start == range.start && e.len == range.len())
        {
            if let Some((lo, hi, delta)) = entry.changed.take() {
                let text = document.rope().byte_slice(range);
                entry.wrapped = entry.wrapped.edited(text, lo, hi, delta, width, tab);
            }
            return entry.wrapped.rows.clone();
        }
        let wrapped = Wrapped::new(&document.slice(range.clone()), width, tab);
        let rows = wrapped.rows.clone();
        let held: usize = self.entries.values().map(|e| e.wrapped.rows.len()).sum();
        if self.entries.len() >= ENTRIES || held + rows.len() > ROWS {
            self.entries.clear();
        }
        self.entries.insert(
            key,
            Entry {
                start: range.start,
                len: range.len(),
                wrapped,
                changed: None,
            },
        );
        rows
    }
}

/// Index of the row that displays a byte offset. A position at a row
/// boundary belongs to the following row, except at the end of the line.
pub fn row_of(rows: &[Row], offset: usize) -> usize {
    rows.iter().rposition(|r| r.start <= offset).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Edit, EditKind};

    fn replace(d: &mut Document, range: std::ops::Range<usize>, text: &str) {
        d.apply(&[Edit::new(range, text)], &[], EditKind::Other)
            .unwrap();
    }

    #[test]
    fn wraps_at_whitespace_and_hard_breaks_long_words() {
        let r = wrap_line("hello world again", 11, 4);
        let text: Vec<_> = r
            .iter()
            .map(|r| &"hello world again"[r.start..r.end])
            .collect();
        assert_eq!(text, ["hello ", "world again"]);
        assert_eq!(r[1].col, 6);
        let r = wrap_line("abcdefghij", 4, 4);
        assert_eq!(r.len(), 3);
        assert_eq!((r[2].start, r[2].col), (8, 8));
        assert_eq!(
            wrap_line("", 10, 4),
            [Row {
                start: 0,
                end: 0,
                col: 0
            }]
        );
        let wide = wrap_line("猫猫猫", 4, 4);
        assert_eq!(wide.len(), 2);
        assert_eq!(row_of(&wide, 6), 1);
        assert_eq!(row_of(&wide, 9), 1);
    }

    /// Wrapping in the simplest way, which always starts at the first row:
    /// to compare with.
    fn reference(line: &str, width: usize, tab: usize) -> Vec<Row> {
        let width = width.max(1);
        let tab = tab.max(1);
        let mut rows = vec![];
        let mut row = Row {
            start: 0,
            end: line.len(),
            col: 0,
        };
        let mut x = 0;
        let mut breakpoint: Option<(usize, usize)> = None;
        for (i, len, space) in cells(line) {
            let g = &line[i..i + len];
            let w = grapheme_width(g, x, tab);
            if x + w - row.col > width && i > row.start {
                let (start, col) = breakpoint
                    .filter(|(b, _)| *b > row.start && *b <= i)
                    .unwrap_or((i, x));
                row.end = start;
                rows.push(row);
                row = Row {
                    start,
                    end: line.len(),
                    col,
                };
                breakpoint = None;
            }
            x += w;
            if space {
                breakpoint = Some((i + len, x));
            }
        }
        rows.push(row);
        rows
    }

    fn xorshift(mut seed: u64) -> impl FnMut(usize) -> usize {
        move |n| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        }
    }

    #[test]
    fn rewrapped_ascii_windows_of_non_ascii_lines_break_at_the_same_spaces() {
        // The edit is far from the only non-ASCII character, so the window
        // re-wrapped around it is ASCII while the whole line is not.
        let line = format!("é {}", "abc\u{c}defgh\u{b}ij ".repeat(200));
        let mut d = Document::new(&line);
        let mut cache = WrapCache::default();
        cache.rows(&d, 0, 5, 4);
        let at = d.len() - 40;
        replace(&mut d, at..at, "xy");
        assert_eq!(*cache.rows(&d, 0, 5, 4), reference(&d.text(), 5, 4));
    }

    #[test]
    fn cached_rows_follow_edits_and_match_a_fresh_wrap() {
        let pieces = [
            "a",
            "bc",
            " ",
            "\t",
            "猫",
            "é",
            "e\u{301}",
            "\u{301}",
            "👍",
            "\u{1f3fd}",
            "  ",
            "word ",
            "\u{b}",
            "\u{c}",
            "\n",
        ];
        let mut next = xorshift(0x9e37_79b9_7f4a_7c15);
        let mut cache = WrapCache::default();
        let mut d = Document::new("start of the text\n\tsecond line");
        for round in 0..1500 {
            let len = d.len();
            let a = d.floor(next(len + 1));
            let b = d.floor((a + next(8)).min(len)).max(a);
            let text: String = (0..next(6))
                .map(|_| pieces[next(pieces.len() - usize::from(round % 9 != 0))])
                .collect();
            replace(&mut d, a..b, &text);
            for line in 0..d.line_count() {
                for (width, tab) in [(7, 4), (3, 3), (1, 2)] {
                    assert_eq!(
                        *cache.rows(&d, line, width, tab),
                        reference(&d.line(line), width, tab),
                        "round {round} line {line} width {width}"
                    );
                }
            }
        }
    }

    #[test]
    fn edits_reuse_rows_of_other_lines_and_rewrap_long_lines_identically() {
        let mut d = Document::new(&format!(
            "first line here\n{}\nlast line",
            "ab\tcd 猫 efg ".repeat(20_000)
        ));
        let mut cache = WrapCache::default();
        let first = cache.rows(&d, 0, 10, 4);
        let last = cache.rows(&d, 2, 10, 4);
        cache.rows(&d, 1, 10, 4);
        let mut next = xorshift(42);
        for _ in 0..20 {
            // Edits in the long line, near its start, middle or end.
            let (start, end) = (d.line_start(1), d.line_range(1).end);
            let at = d.floor(start + next(end - start));
            let text = ["x", "\t", "", "猫 ", "  "][next(5)];
            let removed = d.floor((at + next(4)).min(end));
            replace(&mut d, at..removed, text);
            let (rows, fresh) = (cache.rows(&d, 1, 10, 4), reference(&d.line(1), 10, 4));
            let differs = rows.iter().zip(&fresh).position(|(a, b)| a != b);
            assert_eq!((rows.len(), differs), (fresh.len(), None));
        }
        let long = cache.rows(&d, 1, 10, 4);
        assert!(Arc::ptr_eq(&first, &cache.rows(&d, 0, 10, 4)));
        assert!(Arc::ptr_eq(&last, &cache.rows(&d, 2, 10, 4)));
        // A new line above shifts the others without re-wrapping them.
        replace(&mut d, 15..15, "\nnew");
        assert!(Arc::ptr_eq(&long, &cache.rows(&d, 2, 10, 4)));
        assert!(Arc::ptr_eq(&last, &cache.rows(&d, 3, 10, 4)));
        // Editing a line re-wraps it; joining lines drops both.
        replace(&mut d, 4..4, "a much longer first line");
        assert_eq!(*cache.rows(&d, 0, 10, 4), reference(&d.line(0), 10, 4));
        assert!(!Arc::ptr_eq(&first, &cache.rows(&d, 0, 10, 4)));
        let start = d.line_start(3);
        replace(&mut d, start - 1..start, "");
        assert_eq!(*cache.rows(&d, 2, 10, 4), reference(&d.line(2), 10, 4));
    }
}
