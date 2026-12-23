//! The view: its size, what part of the document it shows, and where
//! everything in it is.
use crate::{
    cache::{Layout, LineCache},
    line::{At, Line, Shaped},
};
use quasar_document::{Document, Folds, Follow, Selection, TextEditor};
use quasar_text::{TextEngine, TextResult, TextStyle, TextWrap};
use std::{
    cell::RefCell,
    ops::Range,
    sync::{Arc, Mutex, MutexGuard},
};

/// Fonts shared by views, their painter and whatever else shapes text.
pub type SharedFonts = Arc<Mutex<TextEngine>>;

/// Lines of more bytes than this are laid out on a grid of cells, left to
/// right, instead of being shaped whole.
pub const LONG_LINE: usize = 10_000;
/// How fast smooth scrolling closes the distance, per second.
const GLIDE: f32 = 22.0;
/// Width of the scroll bar.
const BAR: f32 = 12.0;
/// Shortest scroll bar handle.
const HANDLE: f32 = 24.0;

/// What a view shows besides the text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewOptions {
    /// Breaks lines at the view's width; otherwise it scrolls sideways.
    pub wrap: bool,
    pub line_numbers: bool,
    /// Marks to fold and unfold by, right of the line numbers.
    pub fold_marks: bool,
    pub scroll_bar: bool,
    /// Lines of more bytes than this go on a grid of cells.
    pub long_line: usize,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            wrap: false,
            line_numbers: true,
            fold_marks: true,
            scroll_bar: true,
            long_line: LONG_LINE,
        }
    }
}

/// The part of the view a point is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Text,
    /// Line numbers and marks.
    Gutter,
    /// The mark that folds or unfolds this point's line.
    FoldMark,
    ScrollBar,
}

/// What is at a point of the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub area: Area,
    pub line: usize,
    /// The nearest place in the text, as a byte offset.
    pub offset: usize,
    /// The point is on the text itself, not right of its line or below the
    /// last one.
    pub on_text: bool,
}

/// Text an input method is composing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Preedit {
    pub text: String,
    /// Byte the input method's cursor is at.
    pub cursor: usize,
}

/// Where vertical moves aim, one for each cursor.
#[derive(Clone, Debug, Default)]
pub(crate) struct Goals {
    pub x: Vec<f32>,
    pub at: Vec<Selection>,
}

/// One row that shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShownRow {
    pub line: usize,
    pub row: usize,
    pub y: f32,
}

/// A view of a [`TextEditor`]'s document. Call [`TextView::update`] once a
/// frame, and send commands through [`TextView::run`] so that the cursor
/// moves by what is on screen and stays in view.
///
/// Places are in pixels from the view's top left corner. A document can
/// have several views, and a view stays with one document: make a new one
/// for another. A clone shows the same place, and then goes its own way.
#[derive(Clone, Debug)]
pub struct TextView {
    fonts: SharedFonts,
    pub(crate) style: TextStyle,
    pub(crate) options: ViewOptions,
    pub(crate) size: [f32; 2],
    /// Width of a digit, and of a cell in very long lines.
    pub(crate) cell: f32,
    space: f32,
    pub(crate) lines: RefCell<LineCache>,
    pub(crate) folds: Folds,
    /// The document version the fields below describe.
    version: u64,
    line_count: usize,
    /// The first line that shows and how many pixels of it are above the
    /// view.
    pub(crate) top: usize,
    top_at: usize,
    pub(crate) above: f32,
    pub(crate) left: f32,
    /// The right end of the longest line seen.
    right: f32,
    /// What smooth scrolling still has to go.
    glide: [f32; 2],
    pub(crate) preedit: Option<Preedit>,
    composed: RefCell<Option<(ComposedKey, Arc<Line>)>>,
    pub(crate) goals: Goals,
    pub(crate) grabbed: Option<f32>,
    #[cfg(feature = "ui")]
    pub(crate) runs: RefCell<crate::access::Runs>,
}

/// What the line being composed in was laid out from.
type ComposedKey = (u64, usize, Preedit, Layout);

impl TextView {
    /// A view that draws with `fonts` in `style`. The size and line height
    /// are in physical pixels.
    pub fn new(fonts: SharedFonts, style: TextStyle) -> TextResult<Self> {
        let mut view = Self {
            fonts,
            style: TextStyle::default(),
            options: ViewOptions::default(),
            size: [800.0, 600.0],
            cell: 8.0,
            space: 8.0,
            lines: RefCell::default(),
            folds: Folds::new(4),
            version: 0,
            line_count: 1,
            top: 0,
            top_at: 0,
            above: 0.0,
            left: 0.0,
            right: 0.0,
            glide: [0.0; 2],
            preedit: None,
            composed: RefCell::default(),
            goals: Goals::default(),
            grabbed: None,
            #[cfg(feature = "ui")]
            runs: RefCell::default(),
        };
        view.set_style(style)?;
        Ok(view)
    }

    // ----- Settings -----

    pub fn fonts(&self) -> &SharedFonts {
        &self.fonts
    }

    pub(crate) fn engine(&self) -> MutexGuard<'_, TextEngine> {
        self.fonts.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn style(&self) -> &TextStyle {
        &self.style
    }

    /// Changes the font, its size or the line height. Wrapping and tab
    /// stops are the view's and the editor's.
    pub fn set_style(&mut self, style: TextStyle) -> TextResult<()> {
        let mut engine = self.engine();
        let digit = engine.measure("0", &style)?.0;
        // Beside something, as blanks at an end do not count.
        let space = engine.measure("0 0", &style)?.0 - 2.0 * digit;
        drop(engine);
        self.cell = style.cell.unwrap_or(digit).max(1.0);
        self.space = style.cell.unwrap_or(space).max(1.0);
        // The same place stays at the top.
        self.above *= style.line_height / self.style.line_height;
        let tab = self.style.tab_width;
        self.style = style.with_tab_width(tab);
        self.right = 0.0;
        self.set_wrap_style();
        Ok(())
    }

    fn set_wrap_style(&mut self) {
        self.style.wrap = if self.options.wrap {
            TextWrap::WordOrGlyph
        } else {
            TextWrap::None
        };
    }

    pub fn options(&self) -> &ViewOptions {
        &self.options
    }

    pub fn set_options(&mut self, options: ViewOptions) {
        if options.wrap != self.options.wrap {
            self.above = 0.0;
            self.left = 0.0;
        }
        self.options = options;
        self.set_wrap_style();
    }

    pub fn size(&self) -> [f32; 2] {
        self.size
    }

    pub fn set_size(&mut self, size: [f32; 2]) {
        self.size = size.map(|s| s.max(1.0));
    }

    pub fn line_height(&self) -> f32 {
        self.style.line_height
    }

    /// Width of the line numbers and marks.
    pub fn gutter_width(&self) -> f32 {
        let mut cells = 0;
        if self.options.line_numbers {
            // Room for three digits, so that short files do not jump, and a
            // space on each side.
            cells += (self.line_count.max(1).ilog10() as usize + 1).max(3) + 2;
        }
        if self.options.fold_marks {
            cells += if self.options.line_numbers { 1 } else { 2 };
        }
        // Whole pixels, so that text beside it stays sharp.
        (cells as f32 * self.cell).ceil()
    }

    /// Where text starts when not scrolled sideways, and its width.
    fn text_area(&self) -> (f32, f32) {
        let left = self.gutter_width();
        let bar = if self.options.scroll_bar { BAR } else { 0.0 };
        (left, (self.size[0] - left - bar).max(self.cell))
    }

    /// Where a line's left edge is now.
    pub(crate) fn text_left(&self) -> f32 {
        self.text_area().0 - self.left.round()
    }

    /// Whole rows that fit.
    pub fn rows(&self) -> usize {
        ((self.size[1] / self.line_height()) as usize).max(1)
    }

    // ----- Following the document -----

    /// Follows the editor's changes and moves smooth scrolling on by `dt`
    /// seconds. True while there is more to come: draw another frame.
    pub fn update(&mut self, editor: &TextEditor, dt: f32) -> bool {
        self.lines.get_mut().start_frame();
        self.sync(editor);
        if self.glide == [0.0; 2] {
            return false;
        }
        let part = 1.0 - (-dt.max(0.0) * GLIDE).exp();
        let step = self
            .glide
            .map(|left| if left.abs() < 1.0 { left } else { left * part });
        self.glide = [self.glide[0] - step[0], self.glide[1] - step[1]];
        let before = (self.top, self.above, self.left);
        self.scroll(editor.document(), step);
        if self.glide == [0.0; 2] {
            // Many small steps end on a whole pixel.
            self.above = self.above.round();
            self.left = self.left.round();
            self.scroll(editor.document(), [0.0; 2]);
        }
        if before == (self.top, self.above, self.left) && dt > 0.0 {
            self.glide = [0.0; 2];
        }
        self.glide != [0.0; 2]
    }

    /// Whether smooth scrolling is under way.
    pub fn is_scrolling(&self) -> bool {
        self.glide != [0.0; 2]
    }

    /// Follows the document without moving on in time. Everything that
    /// takes the view as `&mut` does this itself.
    pub fn sync(&mut self, editor: &TextEditor) {
        let document = editor.document();
        let tab = editor.options.tab_width.clamp(1, 64) as u16;
        if tab != self.style.tab_width {
            self.style.tab_width = tab;
            self.folds = Folds::new(usize::from(tab));
            self.folds.update(document);
        }
        if self.version != document.version() || self.line_count != document.line_count() {
            let at = match document.map_since(self.version) {
                Some(mut map) => map.map(Follow::LineKept, self.top_at),
                None => None,
            };
            if let Some(at) = at {
                self.top = document.line_of(at);
            }
            self.version = document.version();
            self.line_count = document.line_count();
        }
        self.folds.update(document);
        self.settle(document);
    }

    /// Keeps the scroll position inside the document.
    fn settle(&mut self, document: &Document) {
        let last = document.line_count() - 1;
        self.top = self.folds.shown_to(self.top.min(last));
        self.top_at = document.line_start(self.top);
        // The last row can be scrolled up to the top, and no further.
        let end = self.folds.shown_from(self.top + 1) > last;
        let least = if end { self.line_height() } else { 0.001 };
        let tall = self.height_of(document, self.top);
        self.above = self.above.clamp(0.0, (tall - least).max(0.0));
        let most = self.widest(document);
        self.left = self.left.clamp(0.0, most);
    }

    /// How far it can scroll sideways, going by the lines seen so far.
    fn widest(&mut self, document: &Document) -> f32 {
        if self.options.wrap {
            return 0.0;
        }
        let area = self.text_area().1;
        for line in self.shown_lines(document) {
            let right = self.with_line(document, line.0, |l| l.width());
            self.right = self.right.max(right);
        }
        (self.right + self.cell * 4.0 - area).max(0.0)
    }

    // ----- Lines -----

    fn layout(&self) -> Layout {
        Layout {
            style: self.style.clone(),
            wrap: self
                .options
                .wrap
                .then(|| (self.text_area().1 - 2.0).max(self.cell)),
            long_line: self.options.long_line,
            cell: self.cell,
            space: self.space,
        }
    }

    pub(crate) fn line(&self, document: &Document, line: usize) -> Arc<Line> {
        let layout = self.layout();
        let mut engine = self.engine();
        self.lines
            .borrow_mut()
            .line(&mut engine, document, &layout, line)
    }

    /// Calls `f` with a line of the document as laid out.
    pub(crate) fn with_line<R>(
        &self,
        document: &Document,
        line: usize,
        f: impl FnOnce(At) -> R,
    ) -> R {
        let laid_out = self.line(document, line);
        let range = document.line_range(line);
        f(At {
            line: &laid_out,
            document,
            start: range.start,
            len: range.len(),
        })
    }

    /// As [`Self::with_line`], with text being composed in place: `at` and
    /// `len` say which bytes of the line are not in the document.
    pub(crate) fn with_composed<R>(
        &self,
        editor: &TextEditor,
        line: usize,
        f: impl FnOnce(At, Range<usize>) -> R,
    ) -> R {
        let document = editor.document();
        let head = editor.primary().head;
        let range = document.line_range(line);
        let preedit = self
            .preedit
            .as_ref()
            .filter(|_| document.line_of(head) == line && range.len() <= self.options.long_line);
        let Some(preedit) = preedit else {
            return self.with_line(document, line, |l| f(l, 0..0));
        };
        let at = head - range.start;
        let key = (document.version(), head, preedit.clone(), self.layout());
        let mut kept = self.composed.borrow_mut();
        let found = kept.as_ref().filter(|(k, _)| *k == key);
        let laid_out = match found {
            Some((_, line)) => line.clone(),
            None => {
                let mut text = document.slice(range.clone()).into_owned();
                text.insert_str(at, &preedit.text);
                let made = Shaped::new(&mut self.engine(), text, &key.3);
                let made = Arc::new(Line::Shaped(made));
                *kept = Some((key, made.clone()));
                made
            }
        };
        drop(kept);
        let place = At {
            line: &laid_out,
            document,
            start: range.start,
            len: range.len(),
        };
        f(place, at..at + preedit.text.len())
    }

    fn height_of(&self, document: &Document, line: usize) -> f32 {
        self.with_line(document, line, |l| l.rows()) as f32 * self.line_height()
    }

    /// The lines that show at least in part, and where each begins.
    pub(crate) fn shown_lines(&self, document: &Document) -> Vec<(usize, f32)> {
        let count = document.line_count();
        let mut line = self.top.min(count - 1);
        let mut y = -self.above.round();
        let mut out = Vec::with_capacity(self.rows() + 2);
        while line < count && y < self.size[1] {
            out.push((line, y));
            y += self.height_of(document, line);
            line = self.folds.shown_from(line + 1);
        }
        out
    }

    /// The lines that show, first to last (folded ones between them too).
    pub fn shown(&self, document: &Document) -> std::ops::RangeInclusive<usize> {
        let lines = self.shown_lines(document);
        let last = lines.last().map_or(self.top, |(line, _)| *line);
        self.top.min(last)..=last
    }

    /// The lines that show at least in part, as ranges apart: what a syntax
    /// highlighter has to colour.
    pub fn shown_ranges(&self, document: &Document) -> Vec<Range<usize>> {
        let mut out: Vec<Range<usize>> = Vec::new();
        for (line, _) in self.shown_lines(document) {
            match out.last_mut() {
                Some(last) if last.end == line => last.end += 1,
                _ => out.push(line..line + 1),
            }
        }
        out
    }

    /// Whether a place in the text is on screen; its row's top if so.
    fn y_of(&self, document: &Document, line: usize, row: usize) -> Option<f32> {
        let (_, y) = self
            .shown_lines(document)
            .into_iter()
            .find(|(l, _)| *l == line)?;
        let y = y + row as f32 * self.line_height();
        (y > -self.line_height() && y < self.size[1]).then_some(y)
    }

    /// Where the cursor would be drawn at a byte offset: `[x, y, width,
    /// height]`, or `None` when that row does not show. x may be outside
    /// the view.
    pub fn caret_rect(&self, editor: &TextEditor, offset: usize) -> Option<[f32; 4]> {
        let document = editor.document();
        let line = document.line_of(offset);
        if self.folds.is_hidden(line) {
            return None;
        }
        let (row, x) = self.place(editor, offset);
        let y = self.y_of(document, line, row)?;
        Some([
            (self.text_left() + x).round() - 1.0,
            y,
            2.0,
            self.line_height(),
        ])
    }

    /// The row of its line a place in the text is on, and its x from the
    /// line's left. The main cursor is inside the text being composed.
    pub(crate) fn place(&self, editor: &TextEditor, offset: usize) -> (usize, f32) {
        let primary = editor.primary().head == offset;
        let line = editor.document().line_of(offset);
        self.with_composed(editor, line, |l, composed| {
            let at = offset - l.start;
            l.caret(match &self.preedit {
                Some(p) if primary && !composed.is_empty() => at + p.cursor,
                _ if at > composed.start => at + composed.len(),
                _ => at,
            })
        })
    }

    /// Where an input method's window belongs: beside the main cursor, kept
    /// inside the view.
    pub fn ime_area(&self, editor: &TextEditor) -> [f32; 4] {
        let line = self.line_height();
        let [x, y, w, h] = self
            .caret_rect(editor, editor.primary().head)
            .unwrap_or([0.0, 0.0, 2.0, line]);
        let x = x.clamp(0.0, (self.size[0] - w).max(0.0));
        let y = y.clamp(0.0, (self.size[1] - h).max(0.0));
        [x, y, w, h]
    }

    /// What is at a point.
    pub fn hit(&self, editor: &TextEditor, point: [f32; 2]) -> Hit {
        let document = editor.document();
        let rows = self.shown_rows(document);
        let line_height = self.line_height();
        // Above the view is its first row, below it the last.
        let row = rows
            .iter()
            .take_while(|r| r.y <= point[1])
            .last()
            .or(rows.first())
            .copied()
            .unwrap_or(ShownRow {
                line: self.top,
                row: 0,
                y: 0.0,
            });
        let x = point[0] - self.text_left();
        let (offset, right) = self.with_composed(editor, row.line, |l, composed| {
            let row = row.row.min(l.rows() - 1);
            let at = l.hit(row, x);
            let at = if at >= composed.end {
                at - composed.len()
            } else {
                at.min(composed.start)
            };
            (l.start + at, l.row_right(row))
        });
        let gutter = self.gutter_width();
        let marks = if self.options.fold_marks {
            self.cell * 2.0
        } else {
            0.0
        };
        let area = if self.options.scroll_bar && point[0] >= self.size[0] - BAR {
            Area::ScrollBar
        } else if point[0] >= gutter {
            Area::Text
        } else if point[0] >= gutter - marks {
            Area::FoldMark
        } else {
            Area::Gutter
        };
        Hit {
            area,
            line: row.line,
            offset,
            on_text: x >= 0.0 && x < right && point[1] < row.y + line_height,
        }
    }

    pub(crate) fn shown_rows(&self, document: &Document) -> Vec<ShownRow> {
        let height = self.line_height();
        let mut out = Vec::with_capacity(self.rows() + 2);
        for (line, top) in self.shown_lines(document) {
            let rows = self.with_line(document, line, |l| l.rows());
            let first = (-top / height).max(0.0) as usize;
            for row in first..rows {
                let y = top + row as f32 * height;
                if y >= self.size[1] {
                    break;
                }
                out.push(ShownRow { line, row, y });
            }
        }
        out
    }

    // ----- Scrolling -----

    /// Scrolls at once by `[right, down]` pixels.
    pub fn scroll_by(&mut self, editor: &TextEditor, by: [f32; 2]) {
        self.sync(editor);
        self.glide = [0.0; 2];
        self.scroll(editor.document(), by);
    }

    /// Scrolls smoothly by `[right, down]` pixels, over the next calls of
    /// [`TextView::update`]. Adds to a scroll under way, as turning a wheel
    /// further does.
    pub fn glide_by(&mut self, by: [f32; 2]) {
        for (left, by) in self.glide.iter_mut().zip(by) {
            // Turning the other way answers at once.
            if *left * by < 0.0 {
                *left = 0.0;
            }
            *left += by;
        }
    }

    fn scroll(&mut self, document: &Document, by: [f32; 2]) {
        self.left += by[0];
        let height = self.line_height();
        let far = self.size[1] * 20.0 + 1000.0;
        // A leap counts the lines on the way as one row each instead of
        // laying them all out.
        if by[1].abs() > far {
            let lines = (by[1].abs() / height) as usize;
            self.top = self.lines_away(document, self.top, lines, by[1] > 0.0);
        } else {
            self.above += by[1];
        }
        while self.above < 0.0 {
            if self.top == 0 {
                self.above = 0.0;
                break;
            }
            self.top = self.folds.shown_to(self.top - 1);
            self.above += self.height_of(document, self.top);
        }
        loop {
            let tall = self.height_of(document, self.top);
            let next = self.folds.shown_from(self.top + 1);
            if self.above < tall || next >= document.line_count() {
                break;
            }
            self.above -= tall;
            self.top = next;
        }
        self.settle(document);
    }

    /// The shown line `count` shown lines below or above `line`.
    fn lines_away(&self, document: &Document, line: usize, count: usize, down: bool) -> usize {
        let last = document.line_count() - 1;
        let folds = &self.folds;
        // By halves over the lines between, as folds hide some of them.
        if down {
            let (mut low, mut high) = (line, last);
            while low < high {
                let middle = low + (high - low).div_ceil(2);
                if folds.shown_between(line, middle) <= count {
                    low = middle;
                } else {
                    high = middle - 1;
                }
            }
            folds.shown_to(low)
        } else {
            let (mut low, mut high) = (0, line);
            while low < high {
                let middle = low + (high - low) / 2;
                if folds.shown_between(middle, line) <= count {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            folds.shown_to(low)
        }
    }

    /// The first line that shows, with how much of it is above the view as
    /// a fraction, and the scroll to the right in pixels.
    pub fn scroll_position(&self) -> (f32, f32) {
        // Rows of a wrapped line count as parts of it.
        let within = self.above / self.line_height();
        (self.top as f32 + within.min(0.999), self.left)
    }

    /// Puts `line` at the top of the view.
    pub fn scroll_to_line(&mut self, editor: &TextEditor, line: usize) {
        self.sync(editor);
        self.glide = [0.0; 2];
        self.top = line.min(editor.document().line_count() - 1);
        self.above = 0.0;
        self.settle(editor.document());
    }

    /// Scrolls just enough to show the main cursor, unfolding its line.
    pub fn reveal(&mut self, editor: &TextEditor) {
        let head = editor.primary().head;
        self.reveal_offset(editor, head);
    }

    /// Scrolls just enough to show a place in the text.
    pub fn reveal_offset(&mut self, editor: &TextEditor, offset: usize) {
        self.sync(editor);
        let document = editor.document();
        let line = document.line_of(offset);
        self.folds.reveal(document, line);
        self.settle(document);
        let (row, x) = self.place(editor, offset);
        let height = self.line_height();
        let y = self
            .shown_lines(document)
            .into_iter()
            .find(|(l, _)| *l == line)
            .map(|(_, y)| y + row as f32 * height);
        let above = match y {
            Some(y) => y < 0.0,
            None => line < self.top,
        };
        if above {
            self.glide = [0.0; 2];
            self.top = line;
            self.above = row as f32 * height;
        } else if y.is_none_or(|y| y + height > self.size[1]) {
            self.glide = [0.0; 2];
            self.put_at(document, line, row, (self.size[1] - height).max(0.0));
        }
        if !self.options.wrap {
            let (_, width) = self.text_area();
            let margin = (self.cell * 4.0).min(width / 4.0);
            if x < self.left {
                self.left = (x - margin).max(0.0);
                self.glide[0] = 0.0;
            } else if x > self.left + width - self.cell {
                self.left = x - width + margin;
                self.glide[0] = 0.0;
            }
        }
        self.settle(document);
    }

    /// Scrolls so that the main cursor is a third down the view, unless it
    /// shows already and `always` is false.
    pub fn center(&mut self, editor: &TextEditor, always: bool) {
        self.sync(editor);
        let document = editor.document();
        let head = editor.primary().head;
        let line = document.line_of(head);
        self.folds.reveal(document, line);
        if always || self.caret_rect(editor, head).is_none() {
            let row = self.with_line(document, line, |l| l.caret(head - l.start).0);
            self.glide = [0.0; 2];
            self.put_at(document, line, row, (self.size[1] / 3.0).floor());
        }
        self.reveal(editor);
    }

    /// Scrolls so that a row is `y` pixels down the view.
    fn put_at(&mut self, document: &Document, line: usize, row: usize, y: f32) {
        self.top = line;
        self.above = row as f32 * self.line_height() - y;
        while self.above < 0.0 {
            if self.top == 0 {
                self.above = 0.0;
                break;
            }
            self.top = self.folds.shown_to(self.top - 1);
            self.above += self.height_of(document, self.top);
        }
    }

    /// The scroll bar's handle: its top and height in pixels. `None` while
    /// everything fits.
    pub fn scroll_handle(&self, document: &Document) -> Option<(f32, f32)> {
        let count = document.line_count();
        let total = self.folds.shown_between(0, count) as f32;
        let lines = self.shown_lines(document);
        let whole = lines.len() as f32;
        if !self.options.scroll_bar
            || (self.top == 0 && self.above == 0.0 && {
                let end = lines
                    .last()
                    .map_or(0.0, |(line, y)| y + self.height_of(document, *line));
                whole >= total && end <= self.size[1]
            })
        {
            return None;
        }
        let track = self.size[1];
        let tall = (track * whole / (total + whole)).clamp(HANDLE.min(track), track);
        let part = self.above / self.height_of(document, self.top).max(1.0);
        let at = (self.folds.shown_between(0, self.top) as f32 + part) / (total - 1.0).max(1.0);
        Some(((track - tall) * at.min(1.0), tall))
    }

    /// Scrolls so that the scroll bar's handle has its top at `y`.
    pub fn drag_handle(&mut self, editor: &TextEditor, y: f32) {
        self.sync(editor);
        let document = editor.document();
        let Some((_, tall)) = self.scroll_handle(document) else {
            return;
        };
        let part = (y / (self.size[1] - tall).max(1.0)).clamp(0.0, 1.0);
        let total = self.folds.shown_between(0, document.line_count());
        let at = part * (total - 1) as f32;
        self.glide = [0.0; 2];
        self.top = self.lines_away(document, 0, at as usize, true);
        self.above = at.fract() * self.height_of(document, self.top);
        self.settle(document);
    }

    // ----- Folding -----

    pub fn folds(&self) -> &Folds {
        &self.folds
    }

    /// Folds the region at `line`, or unfolds it. Cursors inside move to
    /// its first line.
    pub fn toggle_fold(&mut self, editor: &mut TextEditor, line: usize) {
        self.sync(editor);
        if !self.folds.unfold(editor.document(), line) {
            self.folds.fold(editor.document(), line);
        }
        self.leave_folds(editor);
    }

    pub fn fold_all(&mut self, editor: &mut TextEditor) {
        self.sync(editor);
        self.folds.fold_all(editor.document());
        self.leave_folds(editor);
    }

    pub fn unfold_all(&mut self, editor: &TextEditor) {
        self.folds.unfold_all();
        self.sync(editor);
    }

    /// Moves cursors out of hidden lines, to the end of the line above.
    fn leave_folds(&mut self, editor: &mut TextEditor) {
        let document = editor.document();
        let hidden = |at: usize| self.folds.is_hidden(document.line_of(at));
        if editor.selections().iter().any(|s| hidden(s.head)) {
            let out = |s: &Selection| {
                if !hidden(s.head) {
                    return *s;
                }
                let line = self.folds.shown_to(document.line_of(s.head));
                Selection::caret(document.line_range(line).end)
            };
            let selections = editor.selections().iter().map(out).collect();
            editor.set_selections(selections);
        }
        self.settle(editor.document());
    }

    // ----- Input methods -----

    /// Shows text an input method is composing at the main cursor, without
    /// putting it in the document; empty when it is done. `cursor` is a
    /// character of it. Text it commits is typed like any other.
    pub fn set_preedit(&mut self, editor: &mut TextEditor, text: &str, cursor: usize) {
        if text.is_empty() {
            self.preedit = None;
            return;
        }
        // Composing over a selection replaces it.
        if self.preedit.is_none() && editor.selections().iter().any(|s| !s.is_empty()) {
            editor.run(quasar_document::TextCommand::Insert {
                text: String::new(),
            });
        }
        let cursor = text
            .char_indices()
            .nth(cursor)
            .map_or(text.len(), |(i, _)| i);
        // Never more than a line.
        let text = text.replace(['\n', '\r'], " ");
        self.preedit = Some(Preedit { text, cursor });
        self.reveal(editor);
    }

    /// The text being composed.
    pub fn preedit(&self) -> Option<&str> {
        self.preedit.as_ref().map(|p| p.text.as_str())
    }

    /// Lines laid out since the view was made, to test and measure.
    pub fn lines_laid_out(&self) -> u64 {
        self.lines.borrow().made
    }
}
