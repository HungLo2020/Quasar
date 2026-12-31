//! [`Widget::TextArea`]: a text box of several lines.
//!
//! Its text wraps at the box's width. The wrapped lines are kept in the node
//! until the text, width or font changes. A layout reads the text once to see
//! whether it changed, wraps the paragraphs that did, and only the lines in
//! view are drawn.
use crate::line::{LineRules, PastePolicy, byte_index, edit_line, index_at, line_caret_x};
use crate::math::{Edges, Rect, Vec2};
use crate::{
    NodeId, TextMeasure, TextStyle, Ui, UiEvent, UiFrame, UiInput, UiNode, Widget, WrapRules,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

const RULES: LineRules = LineRules {
    paste: PastePolicy::KeepLines,
    ..LineRules::DEFAULT
};

/// One line as it is shown: its characters, without the line break or the
/// spaces it was broken at.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Row {
    pub start: usize,
    pub end: usize,
    /// An invisible sign that gives the line the writing direction of its
    /// paragraph, when it starts with a word in the other direction.
    mark: Option<char>,
}

impl Row {
    /// Its text, and how many characters come before the row's own.
    fn shown<'a>(&self, text: &'a str) -> (Cow<'a, str>, usize) {
        let own = slice(text, (self.start, self.end));
        match self.mark {
            None => (own.into(), 0),
            Some(mark) => (format!("{mark}{own}").into(), 1),
        }
    }
}

/// A part of the text between two line breaks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Paragraph {
    hash: u64,
    chars: usize,
    rows: usize,
}

/// The wrapped lines of a text area.
#[derive(Clone, Debug, Default)]
pub(crate) struct AreaLines {
    pub lines: Vec<Row>,
    pub line_height: f32,
    paragraphs: Vec<Paragraph>,
    /// Fingerprints of the font and width, and of the text.
    key: (u64, u64),
    /// Where Up and Down try to keep the caret.
    goal: Option<f32>,
    /// The caret is at the end of a line that goes on in the next one, and
    /// not at the start of that.
    at_end: bool,
}

impl AreaLines {
    /// The line the caret at `index` is on.
    pub fn line_of(&self, index: usize) -> usize {
        let row = self
            .lines
            .partition_point(|row| row.start <= index)
            .saturating_sub(1);
        if self.at_end && row > 0 && self.lines[row - 1].end == index {
            return row - 1;
        }
        row
    }

    /// Whether line `row` ends in the middle of a word, so that its end is
    /// also the start of the next.
    fn goes_on(&self, row: usize) -> bool {
        match (self.lines.get(row), self.lines.get(row + 1)) {
            (Some(row), Some(next)) => row.end == next.start,
            _ => false,
        }
    }

    /// Wraps the paragraphs of `text` that are not the same as before.
    fn wrap(&mut self, text: &str, width: f32, wrapper: &mut Wrapper<'_>) {
        let parts: Vec<&str> = text.split('\n').collect();
        let hashes: Vec<u64> = parts.iter().map(|part| fingerprint(part)).collect();
        let old = &self.paragraphs;
        let same = |(old, new): &(&Paragraph, &u64)| old.hash == **new;
        let before = old.iter().zip(&hashes).take_while(same).count();
        let left = old.len().min(hashes.len()) - before;
        let pairs = old.iter().rev().zip(hashes.iter().rev());
        let after = pairs.take(left).take_while(same).count();

        let count = |part: &[Paragraph]| {
            let chars: usize = part.iter().map(|p| p.chars + 1).sum();
            (chars, part.iter().map(|p| p.rows).sum::<usize>())
        };
        let (mut at, first_row) = count(&old[..before]);
        let (gone_chars, gone_rows) = count(&old[before..old.len() - after]);
        let moved_from = at + gone_chars;
        let (mut rows, mut paragraphs) = (Vec::new(), Vec::new());
        for index in before..parts.len() - after {
            let first = rows.len();
            let chars = wrapper.paragraph(parts[index], at, width, &mut rows);
            paragraphs.push(Paragraph {
                hash: hashes[index],
                chars,
                rows: rows.len() - first,
            });
            at += chars + 1;
        }
        let changed = first_row..first_row + gone_rows;
        if at != moved_from {
            for row in &mut self.lines[changed.end..] {
                row.start = row.start - moved_from + at;
                row.end = row.end - moved_from + at;
            }
        }
        self.lines.splice(changed, rows);
        let end = self.paragraphs.len() - after;
        self.paragraphs.splice(before..end, paragraphs);
    }
}

fn fingerprint(text: &str) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// Whether a line may break at `c`, which then belongs to no line.
fn is_space(c: char) -> bool {
    c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}')
}

struct Wrapper<'a> {
    /// Without `text` there are only spaces to break at.
    #[cfg_attr(not(feature = "text"), allow(dead_code))]
    rules: WrapRules,
    measure: &'a dyn Fn(&str) -> f32,
    /// How wide each word is: they repeat in ordinary text.
    widths: HashMap<String, f32>,
}

impl<'a> Wrapper<'a> {
    fn new(rules: WrapRules, measure: &'a dyn Fn(&str) -> f32) -> Self {
        Self {
            rules,
            measure,
            widths: HashMap::new(),
        }
    }

    fn width(&mut self, word: &str) -> f32 {
        if let Some(width) = self.widths.get(word) {
            return *width;
        }
        let width = (self.measure)(word);
        self.widths.insert(word.to_owned(), width);
        width
    }

    /// Where a line may break in `text`, and its end.
    fn breaks(&self, text: &str) -> Vec<usize> {
        #[cfg(feature = "text")]
        if self.rules == WrapRules::Unicode {
            let mut breaks = quasar_text::line_breaks(text);
            breaks.push(text.len());
            return breaks;
        }
        let spaces = text.char_indices().filter(|(_, c)| is_space(*c));
        let mut breaks: Vec<usize> = spaces.map(|(at, c)| at + c.len_utf8()).collect();
        if breaks.last() != Some(&text.len()) {
            breaks.push(text.len());
        }
        breaks
    }

    /// Where the characters of `word` start, and its end.
    fn characters(&self, word: &str) -> Vec<usize> {
        #[cfg(feature = "text")]
        if self.rules == WrapRules::Unicode {
            let starts = quasar_text::grapheme_starts(word);
            return starts.chain([word.len()]).collect();
        }
        let starts = word.char_indices().map(|(at, _)| at);
        starts.chain([word.len()]).collect()
    }

    /// Breaks `text`, whose first character is number `start`, between words,
    /// and inside a word only when the word alone is wider. Returns how many
    /// characters it has.
    fn paragraph(&mut self, text: &str, start: usize, width: f32, rows: &mut Vec<Row>) -> usize {
        #[cfg(feature = "text")]
        let first = rows.len();
        let mut push = |start, end| {
            rows.push(Row {
                start,
                end,
                mark: None,
            });
        };
        let mut at = start; // characters
        let mut line = start;
        let mut end = start;
        let mut used = 0.0;
        let mut from = 0;
        for to in self.breaks(text) {
            let piece = &text[from..to];
            from = to;
            let word = piece.trim_end_matches(is_space);
            let word_width = self.width(word);
            let word_chars = word.chars().count();
            if used > 0.0 && used + word_width > width {
                push(line, end);
                line = at;
                used = 0.0;
            }
            if word_width > width {
                used = self.long_word(word, width, |chars| {
                    push(line, line + chars);
                    line += chars;
                });
            } else {
                used += word_width;
            }
            if word_chars > 0 {
                end = at + word_chars;
            }
            if piece.len() > word.len() {
                used += self.width(&piece[word.len()..]);
            }
            at += word_chars + piece[word.len()..].chars().count();
        }
        // Spaces typed at the end of the last line still belong to it.
        push(line, at);
        #[cfg(feature = "text")]
        if self.rules == WrapRules::Unicode && !text.is_ascii() {
            give_direction(text, start, &mut rows[first..]);
        }
        at - start
    }

    /// Breaks a word that is wider than the box: as many characters in each
    /// line as fit, at least one. Calls `line` with the length of each line
    /// but the last, and returns how wide that is.
    fn long_word(&self, word: &str, width: f32, mut line: impl FnMut(usize)) -> f32 {
        let starts = self.characters(word);
        let (mut at, mut guess) = (0, 8);
        loop {
            let left = starts.len() - 1 - at;
            let part = |count: usize| &word[starts[at]..starts[at + count]];
            let count = most(left, guess, |count| (self.measure)(part(count)) <= width);
            if count == left {
                return (self.measure)(part(left));
            }
            line(part(count).chars().count());
            at += count;
            guess = count;
        }
    }
}

/// The largest number from 1 to `limit` that `fits`, or 1 if none does. It
/// looks near `guess` first, so that it only asks about numbers of that size.
fn most(limit: usize, guess: usize, fits: impl Fn(usize) -> bool) -> usize {
    // `low` fits and `high` does not.
    let (mut low, mut high) = (1, limit + 1);
    let mut next = guess.clamp(1, limit);
    let mut step = 1;
    while high - low > 1 {
        if next == 1 || fits(next) {
            low = next;
            next = if high > limit {
                (low + step).min(limit)
            } else {
                low + (high - low) / 2
            };
        } else {
            high = next;
            next = if low == 1 && high > step + 1 {
                high - step
            } else {
                low + (high - low) / 2
            };
        }
        step *= 2;
    }
    low
}

/// Lines that start with a word in the other direction than their paragraph
/// get a sign that turns them round.
#[cfg(feature = "text")]
fn give_direction(text: &str, start: usize, rows: &mut [Row]) {
    let Some(rtl) = quasar_text::reads_rtl(text) else {
        return;
    };
    let (mut at, mut rest) = (start, text);
    for row in rows {
        rest = &rest[byte_index(rest, row.start - at)..];
        at = row.start;
        let own = &rest[..byte_index(rest, row.end - at)];
        if quasar_text::reads_rtl(own).is_some_and(|own| own != rtl) {
            row.mark = Some(if rtl { '\u{200f}' } else { '\u{200e}' });
        }
    }
}

fn slice(text: &str, (start, end): (usize, usize)) -> &str {
    let from = byte_index(text, start);
    &text[from..from + byte_index(&text[from..], end.saturating_sub(start))]
}

/// What a text area shows of one line.
pub(crate) struct AreaRow<'a> {
    pub text: Cow<'a, str>,
    /// How many characters of `text` come before the line's own.
    pub lead: usize,
    pub range: (usize, usize),
    pub top: f32,
}

impl Ui {
    /// The part of a text area that holds text.
    pub(crate) fn area_inner(&self, rect: Rect) -> Rect {
        let padding = self.theme.padding * self.scale;
        rect.inset(Edges {
            left: padding,
            right: padding,
            top: padding * 0.5,
            bottom: padding * 0.5,
        })
    }

    /// Natural height of a text area that shows `rows` lines.
    pub(crate) fn area_height(&self, node: &UiNode, rows: u32, measure: &dyn TextMeasure) -> f32 {
        let size = self.text_size(node, TextStyle::Body) * self.scale;
        let line = measure.measure_style("M", TextStyle::Body, size).y;
        line * rows.max(1) as f32 + self.theme.padding * self.scale
    }

    /// Works out the wrapped lines again if anything they depend on changed.
    pub(crate) fn wrap_area(&mut self, id: NodeId, measure: &dyn TextMeasure) {
        let Some(rect) = self
            .layout
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.rect)
        else {
            return;
        };
        let inner = self.area_inner(rect);
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        let Widget::TextArea { text, .. } = &node.widget else {
            return;
        };
        let size = self.text_size(node, TextStyle::Body) * self.scale;
        let probe = measure.measure_style("Mil", TextStyle::Body, size);
        let mut hasher = std::hash::DefaultHasher::new();
        for number in [inner.width, size, probe.x, probe.y] {
            number.to_bits().hash(&mut hasher);
        }
        let rules = measure.wrap_rules();
        std::mem::discriminant(&rules).hash(&mut hasher);
        let key = (hasher.finish(), fingerprint(text));
        let node = self.nodes.get_mut(&id).expect("found above");
        let Widget::TextArea { text, .. } = &node.widget else {
            return;
        };
        let area = &mut node.area;
        if area.lines.is_empty() || area.key != key {
            if area.key.0 != key.0 {
                area.paragraphs.clear();
                area.lines.clear();
            }
            area.key = key;
            area.line_height = probe.y.max(1.0);
            let width = |part: &str| measure.measure_style(part, TextStyle::Body, size).x;
            area.wrap(text, inner.width, &mut Wrapper::new(rules, &width));
        }
        let content = Vec2::new(
            rect.width,
            node.area.lines.len() as f32 * node.area.line_height + (rect.height - inner.height),
        );
        node.scroll.x = 0.0;
        node.scroll.y = node.scroll.y.clamp(0.0, (content.y - rect.height).max(0.0));
        self.content_sizes.insert(id, content);
    }

    /// The lines of a text area in view, for painting.
    pub(crate) fn area_rows<'a>(&'a self, node: &'a UiNode, rect: Rect) -> Vec<AreaRow<'a>> {
        let Widget::TextArea { text, .. } = &node.widget else {
            return Vec::new();
        };
        let inner = self.area_inner(rect);
        let height = node.area.line_height.max(1.0);
        let first = (node.scroll.y / height).floor().max(0.0) as usize;
        let count = (inner.height / height).ceil() as usize + 1;
        node.area
            .lines
            .iter()
            .enumerate()
            .skip(first)
            .take(count)
            .map(|(index, row)| {
                let (text, lead) = row.shown(text);
                AreaRow {
                    text,
                    lead,
                    range: (row.start, row.end),
                    top: inner.y + index as f32 * height - node.scroll.y,
                }
            })
            .collect()
    }

    /// The caret rectangle of a text area, in physical units.
    pub(crate) fn area_caret(
        &self,
        node: &UiNode,
        rect: Rect,
        measure: &dyn TextMeasure,
    ) -> Option<Rect> {
        let Widget::TextArea { text, cursor, .. } = &node.widget else {
            return None;
        };
        let inner = self.area_inner(rect);
        let row = node.area.line_of(*cursor);
        let line = *node.area.lines.get(row)?;
        let size = self.text_size(node, TextStyle::Body) * self.scale;
        let (shown, lead) = line.shown(text);
        let index = lead + cursor - line.start;
        let x = line_caret_x(measure, &shown, TextStyle::Body, size, index);
        let height = node.area.line_height;
        Some(Rect::new(
            inner.x + x.min(inner.width - 1.0),
            inner.y + row as f32 * height - node.scroll.y,
            1.0,
            height,
        ))
    }

    /// The character nearest to `pointer`, and its line.
    pub(crate) fn area_index_at(
        &self,
        id: NodeId,
        pointer: Vec2,
        measure: &dyn TextMeasure,
    ) -> Option<(usize, usize)> {
        let rect = self.layout.iter().find(|entry| entry.id == id)?.rect;
        let node = self.nodes.get(&id)?;
        let inner = self.area_inner(rect);
        let row = ((pointer.y - inner.y + node.scroll.y) / node.area.line_height.max(1.0))
            .floor()
            .max(0.0) as usize;
        let row = row.min(node.area.lines.len().checked_sub(1)?);
        let index = self.area_index_in_row(node, row, pointer.x - inner.x, measure)?;
        Some((index, row))
    }

    fn area_index_in_row(
        &self,
        node: &UiNode,
        row: usize,
        x: f32,
        measure: &dyn TextMeasure,
    ) -> Option<usize> {
        let Widget::TextArea { text, .. } = &node.widget else {
            return None;
        };
        let line = *node.area.lines.get(row)?;
        let size = self.text_size(node, TextStyle::Body) * self.scale;
        let (shown, lead) = line.shown(text);
        let index = index_at(measure, &shown, TextStyle::Body, size, x);
        Some(line.start + index.saturating_sub(lead))
    }

    /// Scrolls the least amount that shows the caret.
    pub(crate) fn show_area_caret(&mut self, id: NodeId) {
        let Some(rect) = self
            .layout
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.rect)
        else {
            return;
        };
        let inner = self.area_inner(rect);
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        let Widget::TextArea { cursor, .. } = &node.widget else {
            return;
        };
        let height = node.area.line_height;
        let top = node.area.line_of(*cursor) as f32 * height;
        let total = node.area.lines.len() as f32 * height;
        node.scroll.y = node
            .scroll
            .y
            .min(top)
            .max(top + height - inner.height)
            .clamp(0.0, (total - inner.height).max(0.0));
    }

    /// Keys and typing for the focused text area. Enter breaks the line and
    /// Ctrl+Enter submits.
    pub(crate) fn area_keys(
        &mut self,
        id: NodeId,
        input: &UiInput,
        measure: &dyn TextMeasure,
        frame: &mut UiFrame,
    ) {
        self.wrap_area(id, measure);
        let modifiers = input.active_modifiers();
        let submit = input.activate && modifiers.control;
        let mut edit = input.clone();
        if input.activate && !submit {
            edit.text.insert(0, '\n');
        }
        // Up, Down, PageUp, PageDown, Home and End go by wrapped lines.
        // Ctrl+Home and Ctrl+End reach the ends of the text.
        let vertical = i64::from(input.down) - i64::from(input.up)
            + (i64::from(input.page_down) - i64::from(input.page_up)) * self.area_page(id);
        let mut goal = None;
        if vertical != 0 {
            goal = self.area_vertical(id, vertical, modifiers.shift, measure);
        }
        if (input.home || input.end) && !modifiers.control {
            edit.home = false;
            edit.end = false;
            self.area_line_end(id, input.end, modifiers.shift);
        }
        let time = self.time;
        let Ui {
            nodes, clipboard, ..
        } = self;
        let Some(node) = nodes.get_mut(&id) else {
            return;
        };
        let filter = node.text_filter;
        let Widget::TextArea {
            text,
            cursor,
            anchor,
            max_len,
            action,
            ..
        } = &mut node.widget
        else {
            return;
        };
        let navigated = (*cursor, *anchor);
        let changed = edit_line(
            text,
            cursor,
            anchor,
            *max_len,
            filter,
            &RULES,
            &edit,
            measure,
            Some((clipboard.as_mut(), false)),
            &mut node.history,
        );
        if submit {
            node.history.seal();
        }
        let action = *action;
        let value = (changed || submit).then(|| text.clone());
        node.caret_epoch = time;
        node.area.goal = goal;
        node.area.at_end &= !changed && navigated == (*cursor, *anchor);
        if changed {
            node.edited = true;
            frame.events.push(UiEvent::TextChanged {
                id,
                text: value.clone().unwrap_or_default(),
            });
            self.wrap_area(id, measure);
        }
        if submit {
            self.set_edited(id, false);
            frame.events.push(UiEvent::Submitted {
                id,
                text: value.unwrap_or_default(),
            });
            if let Some(action) = action {
                frame.events.push(UiEvent::Pressed(action));
            }
        }
        self.show_area_caret(id);
    }

    /// Lines PageUp and PageDown move by.
    fn area_page(&self, id: NodeId) -> i64 {
        let height = self
            .layout
            .iter()
            .find(|entry| entry.id == id)
            .map_or(0.0, |entry| self.area_inner(entry.rect).height);
        let line = self
            .nodes
            .get(&id)
            .map_or(1.0, |node| node.area.line_height.max(1.0));
        ((height / line).floor() as i64 - 1).max(1)
    }

    /// Moves the caret `by` lines and returns the x it aims for.
    fn area_vertical(
        &mut self,
        id: NodeId,
        by: i64,
        shift: bool,
        measure: &dyn TextMeasure,
    ) -> Option<f32> {
        let node = self.nodes.get(&id)?;
        let Widget::TextArea { text, cursor, .. } = &node.widget else {
            return None;
        };
        let row = node.area.line_of(*cursor);
        let line = *node.area.lines.get(row)?;
        let goal = node.area.goal.unwrap_or_else(|| {
            let size = self.text_size(node, TextStyle::Body) * self.scale;
            let (shown, lead) = line.shown(text);
            let index = lead + cursor - line.start;
            line_caret_x(measure, &shown, TextStyle::Body, size, index)
        });
        let last = node.area.lines.len() as i64 - 1;
        let target = row as i64 + by;
        // Past the first or last line the caret goes to the end of the text.
        let target_row = target.clamp(0, last) as usize;
        let index = if target < 0 && row == 0 {
            0
        } else if target > last && row as i64 == last {
            text.chars().count()
        } else {
            self.area_index_in_row(node, target_row, goal, measure)?
        };
        self.move_area_caret(id, index, target_row, shift);
        Some(goal)
    }

    fn area_line_end(&mut self, id: NodeId, end: bool, shift: bool) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        let Widget::TextArea { cursor, .. } = &node.widget else {
            return;
        };
        let row = node.area.line_of(*cursor);
        if let Some(line) = node.area.lines.get(row) {
            let index = if end { line.end } else { line.start };
            self.move_area_caret(id, index, row, shift);
        }
    }

    /// Puts the caret at `index` on line `row`: the end of one line can be
    /// the start of the next.
    pub(crate) fn move_area_caret(&mut self, id: NodeId, index: usize, row: usize, shift: bool) {
        let time = self.time;
        if let Some(node) = self.nodes.get_mut(&id)
            && let Widget::TextArea { cursor, anchor, .. } = &mut node.widget
        {
            if *cursor != index {
                node.caret_epoch = time;
            }
            let ends = node.area.lines.get(row).is_some_and(|row| row.end == index);
            node.area.at_end = ends && node.area.goes_on(row);
            *cursor = index;
            if !shift {
                *anchor = index;
            }
        }
    }

    /// A press in a text area (already focused); `word` for a double-click.
    pub(crate) fn press_area(
        &mut self,
        id: NodeId,
        pointer: Vec2,
        shift: bool,
        word: bool,
        measure: &dyn TextMeasure,
    ) {
        let Some((index, row)) = self.area_index_at(id, pointer, measure) else {
            return;
        };
        self.move_area_caret(id, index, row, shift);
        if let Some(node) = self.nodes.get_mut(&id) {
            node.area.goal = None;
            if word
                && !shift
                && let Widget::TextArea {
                    text,
                    cursor,
                    anchor,
                    ..
                } = &mut node.widget
            {
                (*anchor, *cursor) = crate::word_at(text, index);
            }
        }
        self.text_drag = (!word || shift).then_some(id);
        self.show_area_caret(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, width: f32) -> Vec<&str> {
        let mut area = AreaLines::default();
        let measure = |part: &str| part.chars().count() as f32;
        area.wrap(text, width, &mut Wrapper::new(WrapRules::Spaces, &measure));
        let rows = area.lines.iter();
        rows.map(|row| slice(text, (row.start, row.end))).collect()
    }

    #[test]
    fn lines_break_between_words_and_at_line_breaks() {
        assert_eq!(lines("one two three", 7.0), ["one two", "three"]);
        assert_eq!(lines("one\n\ntwo", 7.0), ["one", "", "two"]);
        assert_eq!(lines("", 7.0), [""]);
        assert_eq!(lines("one\n", 7.0), ["one", ""]);
        assert_eq!(lines("abcdefghij kl", 4.0), ["abcd", "efgh", "ij", "kl"]);
        assert_eq!(lines("a  ", 7.0), ["a  "]);
        assert_eq!(lines("é ü ñ", 3.0), ["é ü", "ñ"]);
    }

    /// After any edit the lines are the same as if all were wrapped anew.
    #[test]
    fn wrapping_what_changed_gives_the_same_lines() {
        let mut seed = 3u64;
        let mut random = |below: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % below
        };
        let measure = |part: &str| part.chars().count() as f32;
        let mut text: Vec<char> = "one two\n\nthree four five\nsix".chars().collect();
        let mut area = AreaLines::default();
        for _ in 0..3000 {
            let at = random(text.len() + 1);
            let end = (at + random(6)).min(text.len());
            let new = ["", "\n", "ab c", "é\nwöörterbuch", " ", "x\n\ny"][random(6)];
            text.splice(at..end, new.chars());
            let whole: String = text.iter().collect();
            let mut wrapper = Wrapper::new(WrapRules::Spaces, &measure);
            area.wrap(&whole, 6.0, &mut wrapper);
            let mut anew = AreaLines::default();
            anew.wrap(&whole, 6.0, &mut wrapper);
            assert_eq!(area.lines, anew.lines, "{whole:?}");
            assert_eq!(area.paragraphs, anew.paragraphs);
        }
    }

    #[test]
    fn the_most_that_fits_is_found_from_any_guess() {
        for limit in 1..40 {
            for fitting in 0..=limit {
                for guess in 1..50 {
                    let found = most(limit, guess, |n| n <= fitting);
                    assert_eq!(found, fitting.max(1), "{limit} {guess}");
                }
            }
        }
    }

    #[test]
    fn a_caret_belongs_to_the_line_it_starts() {
        let row = |(start, end)| Row {
            start,
            end,
            mark: None,
        };
        let area = AreaLines {
            lines: [(0, 7), (8, 13), (14, 14)].map(row).to_vec(),
            ..AreaLines::default()
        };
        assert_eq!(area.line_of(0), 0);
        assert_eq!(area.line_of(7), 0);
        assert_eq!(area.line_of(8), 1);
        assert_eq!(area.line_of(14), 2);
        assert_eq!(area.line_of(99), 2);
    }
}
