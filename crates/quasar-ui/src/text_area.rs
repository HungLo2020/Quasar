//! [`Widget::TextArea`]: a text box of several lines.
//!
//! Its text wraps at the box's width. The wrapped lines are kept in the node
//! until the text, width or font changes. A layout reads the text once to see
//! whether it changed, and only the lines in view are drawn.
use crate::line::{LineRules, PastePolicy, byte_index, edit_line, index_at, line_caret_x};
use crate::math::{Edges, Rect, Vec2};
use crate::{NodeId, TextMeasure, TextStyle, Ui, UiEvent, UiFrame, UiInput, UiNode, Widget};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

const RULES: LineRules = LineRules {
    paste: PastePolicy::KeepLines,
    ..LineRules::DEFAULT
};

/// The wrapped lines of a text area, as character ranges. A line's end
/// leaves out the line break or the spaces it was broken at.
#[derive(Clone, Debug, Default)]
pub(crate) struct AreaLines {
    pub lines: Vec<(usize, usize)>,
    pub line_height: f32,
    key: u64,
    /// Where Up and Down try to keep the caret.
    goal: Option<f32>,
}

impl AreaLines {
    /// The line the caret at `index` is on.
    pub fn line_of(&self, index: usize) -> usize {
        self.lines
            .partition_point(|(start, _)| *start <= index)
            .saturating_sub(1)
    }
}

/// Breaks `text` at `width` between words, and inside a word only when the
/// word alone is wider.
fn wrap(text: &str, width: f32, measure: impl Fn(&str) -> f32) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    // Words repeat in ordinary text, so remember how wide each one is.
    let mut widths: HashMap<&str, f32> = HashMap::new();
    let mut start = 0;
    for paragraph in text.split('\n') {
        let mut at = start; // characters
        let mut line = start;
        let mut end = start;
        let mut used = 0.0;
        for piece in paragraph.split_inclusive(char::is_whitespace) {
            let word = piece.trim_end();
            let word_width = *widths.entry(word).or_insert_with(|| measure(word));
            let word_chars = word.chars().count();
            if used > 0.0 && used + word_width > width {
                lines.push((line, end));
                line = at;
                used = 0.0;
            }
            if word_width > width {
                // Too wide for any line: break between characters.
                for (index, ch) in (at..).zip(word.chars()) {
                    let mut buffer = [0; 4];
                    let ch_width = measure(ch.encode_utf8(&mut buffer));
                    if used > 0.0 && used + ch_width > width {
                        lines.push((line, index));
                        line = index;
                        used = 0.0;
                    }
                    used += ch_width;
                }
            } else {
                used += word_width;
            }
            if word_chars > 0 {
                end = at + word_chars;
            }
            if piece.len() > word.len() {
                used += *widths
                    .entry(&piece[word.len()..])
                    .or_insert_with(|| measure(&piece[word.len()..]));
            }
            at += piece.chars().count();
        }
        // Spaces typed at the end of the last line still belong to it.
        lines.push((line, at));
        start = at + 1;
    }
    lines
}

fn slice(text: &str, (start, end): (usize, usize)) -> &str {
    let from = byte_index(text, start);
    &text[from..from + byte_index(&text[from..], end.saturating_sub(start))]
}

/// What a text area shows of one line.
pub(crate) struct AreaRow<'a> {
    pub text: &'a str,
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
        text.hash(&mut hasher);
        // Never 0, which is a node that has not been wrapped.
        let key = hasher.finish() | 1;
        let wrapped = (node.area.key != key).then(|| {
            wrap(text, inner.width, |part| {
                measure.measure_style(part, TextStyle::Body, size).x
            })
        });
        let node = self.nodes.get_mut(&id).expect("found above");
        if let Some(lines) = wrapped {
            node.area.key = key;
            node.area.line_height = probe.y.max(1.0);
            node.area.lines = lines;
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
            .map(|(index, range)| AreaRow {
                text: slice(text, *range),
                range: *range,
                top: inner.y + index as f32 * height - node.scroll.y,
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
        let range = *node.area.lines.get(row)?;
        let size = self.text_size(node, TextStyle::Body) * self.scale;
        let line = slice(text, range);
        let x = line_caret_x(measure, line, TextStyle::Body, size, cursor - range.0);
        let height = node.area.line_height;
        Some(Rect::new(
            inner.x + x.min(inner.width - 1.0),
            inner.y + row as f32 * height - node.scroll.y,
            1.0,
            height,
        ))
    }

    /// The character nearest to `pointer`.
    pub(crate) fn area_index_at(
        &self,
        id: NodeId,
        pointer: Vec2,
        measure: &dyn TextMeasure,
    ) -> Option<usize> {
        let rect = self.layout.iter().find(|entry| entry.id == id)?.rect;
        let node = self.nodes.get(&id)?;
        let inner = self.area_inner(rect);
        let row = ((pointer.y - inner.y + node.scroll.y) / node.area.line_height.max(1.0))
            .floor()
            .max(0.0) as usize;
        self.area_index_in_row(node, row, pointer.x - inner.x, measure)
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
        let range = *node
            .area
            .lines
            .get(row.min(node.area.lines.len().checked_sub(1)?))?;
        let size = self.text_size(node, TextStyle::Body) * self.scale;
        let line = slice(text, range);
        Some(range.0 + index_at(measure, line, TextStyle::Body, size, x))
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
        );
        let action = *action;
        let value = (changed || submit).then(|| text.clone());
        node.caret_epoch = time;
        node.area.goal = goal;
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
        let range = *node.area.lines.get(row)?;
        let goal = node.area.goal.unwrap_or_else(|| {
            let size = self.text_size(node, TextStyle::Body) * self.scale;
            let line = slice(text, range);
            line_caret_x(measure, line, TextStyle::Body, size, cursor - range.0)
        });
        let last = node.area.lines.len() as i64 - 1;
        let target = row as i64 + by;
        // Past the first or last line the caret goes to the end of the text.
        let index = if target < 0 && row == 0 {
            0
        } else if target > last && row as i64 == last {
            text.chars().count()
        } else {
            self.area_index_in_row(node, target.clamp(0, last) as usize, goal, measure)?
        };
        self.move_area_caret(id, index, shift);
        Some(goal)
    }

    fn area_line_end(&mut self, id: NodeId, end: bool, shift: bool) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        let Widget::TextArea { cursor, .. } = &node.widget else {
            return;
        };
        if let Some(line) = node.area.lines.get(node.area.line_of(*cursor)) {
            let index = match end {
                false => line.0,
                // A word broken over two lines: its end is the next line.
                true if self.area_line_starts(id, line.1) && line.1 > line.0 => line.1 - 1,
                true => line.1,
            };
            self.move_area_caret(id, index, shift);
        }
    }

    fn area_line_starts(&self, id: NodeId, index: usize) -> bool {
        self.nodes.get(&id).is_some_and(|node| {
            let lines = &node.area.lines;
            lines.binary_search_by_key(&index, |line| line.0).is_ok()
        })
    }

    pub(crate) fn move_area_caret(&mut self, id: NodeId, index: usize, shift: bool) {
        let time = self.time;
        if let Some(node) = self.nodes.get_mut(&id)
            && let Widget::TextArea { cursor, anchor, .. } = &mut node.widget
        {
            if *cursor != index {
                node.caret_epoch = time;
            }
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
        let Some(index) = self.area_index_at(id, pointer, measure) else {
            return;
        };
        self.move_area_caret(id, index, shift);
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
        let ranges = wrap(text, width, |part| part.chars().count() as f32);
        ranges.into_iter().map(|range| slice(text, range)).collect()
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

    #[test]
    fn a_caret_belongs_to_the_line_it_starts() {
        let area = AreaLines {
            lines: vec![(0, 7), (8, 13), (14, 14)],
            ..AreaLines::default()
        };
        assert_eq!(area.line_of(0), 0);
        assert_eq!(area.line_of(7), 0);
        assert_eq!(area.line_of(8), 1);
        assert_eq!(area.line_of(14), 2);
        assert_eq!(area.line_of(99), 2);
    }
}
