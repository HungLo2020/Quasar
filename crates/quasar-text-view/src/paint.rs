//! What a view draws, as a flat list any renderer can go through.
use crate::view::{ShownRow, TextView};
use quasar_document::TextEditor;
use quasar_text::Glyph;
use std::ops::Range;

/// Red, green, blue and opacity.
pub type Color = [u8; 4];

/// One thing to draw. Draw them in order, clipped to the view.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// `[x, y, width, height]`.
    Fill { rect: [f32; 4], color: Color },
    /// A glyph, with `x` and `baseline` where it goes.
    Glyph { glyph: Glyph, color: Color },
}

/// The colours of a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewColors {
    pub background: Color,
    pub text: Color,
    pub gutter: Color,
    pub line_number: Color,
    /// The number of the cursor's line.
    pub current_number: Color,
    /// Behind the cursor's line, when nothing is selected.
    pub current_line: Color,
    pub selection: Color,
    pub cursor: Color,
    pub scroll_handle: Color,
}

impl ViewColors {
    pub const DARK: Self = Self {
        background: [30, 32, 38, 255],
        text: [214, 219, 228, 255],
        gutter: [34, 36, 43, 255],
        line_number: [96, 102, 116, 255],
        current_number: [214, 219, 228, 255],
        current_line: [40, 43, 51, 255],
        selection: [52, 78, 120, 255],
        cursor: [230, 236, 248, 255],
        scroll_handle: [120, 128, 145, 110],
    };
    pub const LIGHT: Self = Self {
        background: [250, 250, 250, 255],
        text: [40, 44, 52, 255],
        gutter: [240, 240, 242, 255],
        line_number: [150, 154, 162, 255],
        current_number: [40, 44, 52, 255],
        current_line: [236, 238, 244, 255],
        selection: [184, 212, 250, 255],
        cursor: [30, 60, 140, 255],
        scroll_handle: [110, 116, 130, 110],
    };
}

/// Colours a line of the document: ranges of its bytes, in order and apart.
pub type LineColors<'a> = dyn Fn(usize) -> Vec<(Range<usize>, Color)> + 'a;

/// What to draw with the text. Ranges are byte offsets in the document.
#[derive(Default)]
pub struct Decorations<'a> {
    /// Colours of the text, such as a syntax highlighter's.
    pub text: Option<&'a LineColors<'a>>,
    /// Backgrounds under the selection (search results).
    pub under: Vec<(Range<usize>, Color)>,
    /// Backgrounds over the selection (matching brackets).
    pub over: Vec<(Range<usize>, Color)>,
    /// Lines under the text (mistakes).
    pub underlines: Vec<(Range<usize>, Color)>,
    /// Marks in the gutter, by line.
    pub marks: Vec<(usize, Color)>,
    /// Leaves out the cursors: for the dark half of a blink, or while
    /// something else has the keyboard.
    pub hide_cursors: bool,
}

impl TextView {
    /// What to draw, with the view's top left corner at `origin`. Call
    /// [`TextView::update`] first in the frame.
    pub fn paint(
        &self,
        editor: &TextEditor,
        origin: [f32; 2],
        colors: &ViewColors,
        with: &Decorations,
    ) -> Vec<Paint> {
        let document = editor.document();
        let mut out = Painter {
            view: self,
            editor,
            origin: origin.map(f32::round),
            rows: self.shown_rows(document),
            out: Vec::with_capacity(4096),
        };
        let [width, height] = self.size;
        let gutter = self.gutter_width();
        let line_height = self.line_height();
        out.fill([0.0, 0.0, width, height], colors.background);
        let primary = editor.primary();
        let current = document.line_of(primary.head);
        if primary.is_empty() {
            for row in out.rows.clone() {
                if row.line == current {
                    let rect = [gutter, row.y, width - gutter, line_height];
                    out.fill(rect, colors.current_line);
                }
            }
        }
        out.ranges(&with.under, Look::Fill);
        let selected: Vec<(Range<usize>, Color)> = out
            .shown_selections()
            .map(|r| (r, colors.selection))
            .collect();
        out.ranges(&selected, Look::Selection);
        out.ranges(&with.over, Look::Fill);
        out.text(colors, with);
        out.ranges(&with.underlines, Look::Underline);
        out.folded(colors);
        if gutter > 0.0 {
            out.gutter(colors, with, current);
        }
        if !with.hide_cursors {
            out.cursors(colors);
        }
        if let Some((top, tall)) = self.scroll_handle(document) {
            let rect = [width - 9.0, top.round(), 7.0, tall.round()];
            out.fill(rect, colors.scroll_handle);
        }
        out.out
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Fill,
    /// Reaches past the ends of lines, to show that breaks are included.
    Selection,
    Underline,
}

struct Painter<'a> {
    view: &'a TextView,
    editor: &'a TextEditor,
    origin: [f32; 2],
    rows: Vec<ShownRow>,
    out: Vec<Paint>,
}

impl Painter<'_> {
    fn fill(&mut self, [x, y, width, height]: [f32; 4], color: Color) {
        if width > 0.0 && height > 0.0 && color[3] > 0 {
            let rect = [x + self.origin[0], y + self.origin[1], width, height];
            self.out.push(Paint::Fill { rect, color });
        }
    }

    /// The bytes of the document that show.
    fn shown(&self) -> Range<usize> {
        let document = self.editor.document();
        match (self.rows.first(), self.rows.last()) {
            (Some(a), Some(b)) => document.line_start(a.line)..document.line_range(b.line).end + 1,
            _ => 0..0,
        }
    }

    /// The selections that show and are not empty.
    fn shown_selections(&self) -> impl Iterator<Item = Range<usize>> + use<'_> {
        let shown = self.shown();
        let ranges = self.editor.selections().iter().map(|s| s.range());
        ranges.filter(move |r| !r.is_empty() && r.start < shown.end && r.end > shown.start)
    }

    fn ranges(&mut self, ranges: &[(Range<usize>, Color)], look: Look) {
        let (view, editor) = (self.view, self.editor);
        let document = editor.document();
        let shown = self.shown();
        let height = view.line_height();
        let left = view.text_left();
        for (range, color) in ranges {
            if range.start >= shown.end || range.end < shown.start {
                continue;
            }
            let first = document.line_of(range.start);
            let last = document.line_of(range.end);
            let from = self.rows.partition_point(|r| r.line < first);
            for i in from..self.rows.len() {
                let ShownRow { line, row, y } = self.rows[i];
                if line > last {
                    break;
                }
                let line_range = document.line_range(line);
                let (mut spans, right) = view.with_composed(editor, line, |l, composed| {
                    // Where a byte of the line is with composed text in it.
                    let place = |at: usize, end: bool| {
                        let at = at.clamp(l.start, l.start + l.len) - l.start;
                        if at > composed.start || (at == composed.start && !end) {
                            at + composed.len()
                        } else {
                            at
                        }
                    };
                    let bytes = place(range.start, false)..place(range.end, true);
                    let end = row + 1 == l.rows();
                    (l.spans(row, bytes), end.then(|| l.row_right(row)))
                });
                if look == Look::Selection
                    && let Some(right) = right
                    && range.start <= line_range.end
                    && range.end > line_range.end
                {
                    spans.push((right, right + (view.cell * 0.5).round()));
                }
                // Something to see for an empty place, as a mistake at the
                // end of a line.
                if spans.is_empty() && look != Look::Selection && first == last {
                    let (at_row, x) = view.place(editor, range.start);
                    if at_row == row {
                        spans.push((x, x + view.cell));
                    }
                }
                for (a, b) in spans {
                    let (a, b) = ((left + a).round(), (left + b).round());
                    let rect = match look {
                        Look::Underline => [a, y + height - 2.0, b - a, 2.0],
                        _ => [a, y, b - a, height],
                    };
                    self.fill(rect, *color);
                }
            }
        }
    }
    fn text(&mut self, colors: &ViewColors, with: &Decorations) {
        let (view, editor) = (self.view, self.editor);
        let left = view.text_left();
        let edges = (view.gutter_width() - left, view.size[0] - left);
        let height = view.line_height();
        let mut spans: (usize, Vec<(Range<usize>, Color)>) = (usize::MAX, Vec::new());
        for i in 0..self.rows.len() {
            let ShownRow { line, row, y } = self.rows[i];
            if spans.0 != line {
                spans = (line, with.text.map(|f| f(line)).unwrap_or_default());
            }
            let color_at = |byte: usize| {
                let i = spans.1.partition_point(|(r, _)| r.end <= byte);
                let span = spans.1.get(i).filter(|(r, _)| r.start <= byte);
                span.map_or(colors.text, |(_, color)| *color)
            };
            let origin = [self.origin[0] + left, self.origin[1] + y.round()];
            let mut lines = Vec::new();
            view.with_composed(editor, line, |l, composed| {
                let out = &mut self.out;
                l.glyphs(&mut view.engine(), &view.style, row, edges, |glyph| {
                    let at = glyph.byte_range.start;
                    let color = if composed.contains(&at) {
                        colors.text
                    } else if at >= composed.end {
                        color_at(at - composed.len())
                    } else {
                        color_at(at)
                    };
                    let mut glyph = glyph.clone();
                    glyph.x += origin[0];
                    glyph.baseline = (glyph.baseline + origin[1]).round();
                    out.push(Paint::Glyph { glyph, color });
                });
                if !composed.is_empty() {
                    lines = l.spans(row, composed);
                }
            });
            // Text being composed is underlined.
            for (a, b) in lines {
                self.fill([left + a, y + height - 2.0, b - a, 1.0], colors.text);
            }
        }
    }

    /// Glyphs of a short text with its left edge at `x`; returns its width.
    fn label(&mut self, text: &str, [x, y]: [f32; 2], color: Color) -> f32 {
        let mut style = self.view.style.clone();
        style.wrap = quasar_text::TextWrap::None;
        let Ok(layout) = self.view.engine().layout(text, &style, None) else {
            return 0.0;
        };
        for glyph in layout.glyphs() {
            let mut glyph = glyph.clone();
            glyph.x += self.origin[0] + x;
            glyph.baseline = (glyph.baseline + self.origin[1] + y).round();
            self.out.push(Paint::Glyph { glyph, color });
        }
        layout.width()
    }

    /// A box with dots after each line that has its region folded.
    fn folded(&mut self, colors: &ViewColors) {
        let (view, document) = (self.view, self.editor.document());
        if view.folds.is_empty() {
            return;
        }
        let height = view.line_height();
        for i in 0..self.rows.len() {
            let ShownRow { line, row, y } = self.rows[i];
            let last = self.rows.get(i + 1).is_none_or(|next| next.line != line);
            if !last || !view.folds.is_folded(document, line) {
                continue;
            }
            let right = view.with_line(document, line, |l| l.row_right(row));
            let x = (view.text_left() + right + view.cell).round();
            let dot = (height * 0.12).max(2.0).round();
            let middle = (y + height / 2.0).round();
            let tall = (height * 0.5).round();
            self.fill([x, middle - tall / 2.0, dot * 9.0, tall], colors.selection);
            for k in 0..3 {
                let at = x + dot * (2.0 + 2.0 * k as f32);
                self.fill([at, middle - dot / 2.0, dot, dot], colors.text);
            }
        }
    }

    fn gutter(&mut self, colors: &ViewColors, with: &Decorations, current: usize) {
        let (view, document) = (self.view, self.editor.document());
        let (width, height) = (view.gutter_width(), view.line_height());
        self.fill([0.0, 0.0, width, view.size[1]], colors.gutter);
        let right = if view.options.fold_marks { 2.0 } else { 1.0 } * view.cell;
        for i in 0..self.rows.len() {
            let ShownRow { line, row, y } = self.rows[i];
            if row > 0 {
                continue;
            }
            if let Some((_, color)) = with.marks.iter().find(|(l, _)| *l == line) {
                let rect = [2.0, (y + height * 0.3).round(), 4.0, (height * 0.4).round()];
                self.fill(rect, *color);
            }
            if view.options.line_numbers {
                let number = (line + 1).to_string();
                let color = if line == current {
                    colors.current_number
                } else {
                    colors.line_number
                };
                let x = width - right - view.cell * number.len() as f32;
                self.label(&number, [x, y], color);
            }
            if view.marked(document, line) {
                self.triangle(line, y, colors.line_number);
            }
        }
    }

    /// Points down beside an open region and right beside a folded one.
    fn triangle(&mut self, line: usize, y: f32, color: Color) {
        let view = self.view;
        let folded = view.folds.is_folded(self.editor.document(), line);
        let half = (view.cell * 0.4).clamp(2.0, 8.0).round() as i32;
        let x = (view.gutter_width() - view.cell).round();
        let y = (y + view.line_height() * 0.5).round();
        for step in 0..=half {
            let long = (2 * (half - step) + 1) as f32;
            let (across, along) = ((step - half) as f32, (step - half / 2) as f32);
            self.fill(
                if folded {
                    [x + along, y - (half - step) as f32, 1.0, long]
                } else {
                    [x + across.min(0.0), y + along, long, 1.0]
                },
                color,
            );
        }
    }

    fn cursors(&mut self, colors: &ViewColors) {
        let (view, editor) = (self.view, self.editor);
        let shown = self.shown();
        for s in editor.selections() {
            if !shown.contains(&s.head) {
                continue;
            }
            let Some(rect) = view.caret_rect(editor, s.head) else {
                continue;
            };
            if rect[0] < view.gutter_width() - 1.0 || rect[0] > view.size[0] {
                continue;
            }
            if s.head == editor.primary().head {
                self.composed_over(rect, colors);
            }
            self.fill(rect, colors.cursor);
        }
    }

    /// Text being composed in a line too long to be laid out again with
    /// it: over the text after the cursor.
    fn composed_over(&mut self, [x, y, _, height]: [f32; 4], colors: &ViewColors) {
        let (view, document) = (self.view, self.editor.document());
        let line = document.line_of(self.editor.primary().head);
        let long = document.line_range(line).len() > view.options.long_line;
        let Some(preedit) = view.preedit.as_ref().filter(|_| long) else {
            return;
        };
        let at = self.out.len();
        let width = self.label(&preedit.text, [x + 1.0, y], colors.text);
        let glyphs = self.out.split_off(at);
        self.fill([x, y, width + 2.0, height], colors.background);
        self.fill([x, y + height - 2.0, width + 2.0, 1.0], colors.text);
        self.out.extend(glyphs);
    }
}
