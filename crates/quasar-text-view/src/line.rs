//! One line of the document as it is drawn: rows of positioned characters.
//!
//! Lines are shaped by `quasar-text`, whatever the font or script. A very
//! long line (minified code, a log without breaks) would take too long to
//! shape on every edit, so it is laid out on a grid of cells and only what
//! shows is shaped.
use crate::cache::Layout;
use quasar_document::{Document, grapheme_width};
use quasar_text::{Glyph, TextEngine, TextLayout, TextStyle};
use std::{borrow::Cow, ops::Range, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;

/// Cells a grid line without wrapping is divided into, so that finding a
/// column reads one piece and not the whole line.
pub(crate) const CHUNK: usize = 4096;
/// Characters of a grid line shaped together.
const BLOCK: usize = 64;

/// Characters drawn as one unit: a letter with its accents, a ligature, an
/// emoji. `x0..x1` is where, in pixels from the left of the line.
#[derive(Clone, Debug)]
struct Cluster {
    bytes: Range<usize>,
    x0: f32,
    x1: f32,
    rtl: bool,
}

#[derive(Clone, Debug)]
struct ShapedRow {
    /// Where the row starts in the line's text; it ends where the next one
    /// starts.
    start: usize,
    clusters: Range<usize>,
    glyphs: Range<usize>,
}

/// A shaped line.
#[derive(Clone, Debug)]
pub(crate) struct Shaped {
    text: String,
    rows: Vec<ShapedRow>,
    /// In the order drawn, left to right.
    clusters: Vec<Cluster>,
    glyphs: Vec<Glyph>,
    width: f32,
}

/// A line on a grid of cells.
#[derive(Clone, Debug)]
pub(crate) struct Grid {
    rows: Arc<Vec<quasar_document::Row>>,
    /// Each entry of `rows` is a row on screen; otherwise they are pieces
    /// of a single one.
    wrapped: bool,
    cell: f32,
    tab: usize,
}

#[derive(Clone, Debug)]
pub(crate) enum Line {
    Shaped(Shaped),
    Grid(Grid),
}

/// Control characters would be taken for line breaks or draw as boxes: they
/// become blanks of the same length in bytes.
fn drawable(text: &str) -> Cow<'_, str> {
    let odd = |c: char| (c.is_control() && c != '\t') || matches!(c, '\u{2028}' | '\u{2029}');
    if !text.contains(odd) {
        return Cow::Borrowed(text);
    }
    let blank = |c: char| match c.len_utf8() {
        _ if !odd(c) => c,
        1 => ' ',
        2 => '\u{a0}',
        _ => '\u{2003}',
    };
    Cow::Owned(text.chars().map(blank).collect())
}

impl Shaped {
    pub fn new(engine: &mut TextEngine, text: String, layout: &Layout) -> Self {
        let (style, width) = (&layout.style, layout.wrap);
        let tab_stop = layout.space * f32::from(style.tab_width);
        let shaped = engine.shape(&drawable(&text), style, width).ok();
        let mut line = Self {
            text,
            rows: Vec::new(),
            clusters: Vec::new(),
            glyphs: Vec::new(),
            width: 0.0,
        };
        if let Some(layout) = shaped {
            line.take(&layout, style, tab_stop);
        }
        if line.rows.is_empty() {
            line.rows.push(ShapedRow {
                start: 0,
                clusters: 0..0,
                glyphs: 0..0,
            });
        }
        line.rows[0].start = 0;
        line
    }

    fn take(&mut self, layout: &TextLayout, style: &TextStyle, tab_stop: f32) {
        let glyphs = layout.glyphs();
        let mut next = 0;
        for row in layout.lines() {
            let count = glyphs[next..]
                .iter()
                .take_while(|g| (g.line_top - row.top).abs() < 0.5)
                .count();
            let own = &glyphs[next..next + count];
            next += count;
            let first = (self.clusters.len(), self.glyphs.len());
            // The cluster of each glyph.
            let mut of = Vec::with_capacity(count);
            for g in own {
                match self.clusters[first.0..].last_mut() {
                    Some(c) if c.bytes == g.byte_range => {
                        c.x0 = c.x0.min(g.x);
                        c.x1 = c.x1.max(g.x + g.width);
                    }
                    _ => self.clusters.push(Cluster {
                        bytes: g.byte_range.clone(),
                        x0: g.x,
                        x1: g.x + g.width,
                        rtl: g.rtl,
                    }),
                }
                of.push(self.clusters.len() - 1 - first.0);
                let mut g = g.clone();
                g.baseline -= row.top;
                self.glyphs.push(g);
            }
            let moved = self.settle(first.0, style, tab_stop);
            for (g, k) in self.glyphs[first.1..].iter_mut().zip(of) {
                g.x += moved.get(k).copied().unwrap_or(0.0);
            }
            let clusters = first.0..self.clusters.len();
            let start = self.clusters[clusters.clone()]
                .iter()
                .map(|c| c.bytes.start)
                .min()
                .unwrap_or(0);
            let right = self.clusters[clusters.clone()].iter().map(|c| c.x1);
            self.width = right.fold(self.width, f32::max);
            self.rows.push(ShapedRow {
                start,
                clusters,
                glyphs: first.1..self.glyphs.len(),
            });
        }
    }

    /// Puts tabs at their stops and, on a grid, everything in whole cells;
    /// returns how far each cluster from `first` on moved.
    fn settle(&mut self, first: usize, style: &TextStyle, tab_stop: f32) -> Vec<f32> {
        let clusters = &mut self.clusters[first..];
        let tabs = self.text.contains('\t');
        // Lines that start from the right are listed from there.
        let from_left = clusters.windows(2).all(|c| c[0].x0 <= c[1].x0);
        if !from_left || !(tabs || style.cell.is_some()) {
            return Vec::new();
        }
        let mut x = 0.0;
        let place = |c: &mut Cluster| {
            let text = &self.text[c.bytes.clone()];
            let own = c.x1 - c.x0;
            let width = if text == "\t" {
                // A little over, for rounding errors.
                ((x / tab_stop + 0.01).floor() + 1.0) * tab_stop - x
            } else if let Some(cell) = style.cell {
                let cells: usize = text.graphemes(true).map(|g| grapheme_width(g, 0, 1)).sum();
                (own / cell - 0.2).ceil().max(cells as f32) * cell
            } else {
                own
            };
            let by = x - c.x0;
            (c.x0, c.x1) = (x, x + width);
            x += width;
            by
        };
        clusters.iter_mut().map(place).collect()
    }

    /// Where the edge before byte `at` of a cluster is drawn.
    fn edge(&self, c: &Cluster, at: usize) -> f32 {
        let part = if at <= c.bytes.start {
            0.0
        } else if at >= c.bytes.end {
            1.0
        } else {
            let text = &self.text[c.bytes.clone()];
            let within = at - c.bytes.start;
            let before = text.grapheme_indices(true).take_while(|(i, _)| *i < within);
            before.count() as f32 / text.graphemes(true).count().max(1) as f32
        };
        if c.rtl {
            c.x1 - (c.x1 - c.x0) * part
        } else {
            c.x0 + (c.x1 - c.x0) * part
        }
    }

    fn clusters(&self, row: usize) -> &[Cluster] {
        &self.clusters[self.rows[row].clusters.clone()]
    }

    fn caret_x(&self, row: usize, at: usize) -> f32 {
        let clusters = self.clusters(row);
        if let Some(c) = clusters.iter().find(|c| c.bytes.contains(&at)) {
            return self.edge(c, at);
        }
        // Past the row's last character, or at a blank it was broken at.
        let last = clusters
            .iter()
            .filter(|c| c.bytes.end <= at)
            .max_by_key(|c| c.bytes.end);
        last.map_or(0.0, |c| self.edge(c, at))
    }

    fn hit(&self, row: usize, x: f32) -> usize {
        let clusters = self.clusters(row);
        let right = clusters.iter().map(|c| c.x1).fold(0.0, f32::max);
        let x = x.clamp(0.0, right);
        let far = |c: &&Cluster| (c.x0 - x).max(x - c.x1).max(0.0);
        let Some(c) = clusters.iter().min_by(|a, b| far(a).total_cmp(&far(b))) else {
            return self.rows[row].start;
        };
        let text = &self.text[c.bytes.clone()];
        let steps = text.grapheme_indices(true).map(|(i, _)| c.bytes.start + i);
        let away = |at: &usize| (self.edge(c, *at) - x).abs();
        steps
            .chain([c.bytes.end])
            .min_by(|a, b| away(a).total_cmp(&away(b)))
            .unwrap_or(c.bytes.start)
    }

    fn spans(&self, row: usize, range: Range<usize>) -> Vec<(f32, f32)> {
        let mut out: Vec<(f32, f32)> = Vec::new();
        for c in self.clusters(row) {
            let (from, to) = (c.bytes.start.max(range.start), c.bytes.end.min(range.end));
            if from >= to {
                continue;
            }
            let (a, b) = (self.edge(c, from), self.edge(c, to));
            let (a, b) = (a.min(b), a.max(b));
            match out.last_mut() {
                Some(last) if (last.1 - a).abs() < 0.5 => last.1 = b,
                _ => out.push((a, b)),
            }
        }
        out
    }
}

/// A line together with where it is in the document.
#[derive(Clone, Copy)]
pub(crate) struct At<'a> {
    pub line: &'a Line,
    pub document: &'a Document,
    /// The line's bytes in the document.
    pub start: usize,
    pub len: usize,
}

impl At<'_> {
    /// Rows on screen.
    pub fn rows(&self) -> usize {
        match self.line {
            Line::Shaped(s) => s.rows.len(),
            Line::Grid(g) if g.wrapped => g.rows.len(),
            Line::Grid(_) => 1,
        }
    }

    /// Bytes of the line as laid out (with text being composed in it).
    pub fn laid_out(&self) -> usize {
        match self.line {
            Line::Shaped(s) => s.text.len(),
            Line::Grid(_) => self.len,
        }
    }

    /// The bytes of a row.
    pub fn row_bytes(&self, row: usize) -> Range<usize> {
        let end = self.laid_out();
        match self.line {
            Line::Shaped(s) => {
                s.rows[row].start..s.rows.get(row + 1).map_or(end, |next| next.start)
            }
            Line::Grid(g) if g.wrapped => g.rows[row].start..g.rows[row].end,
            Line::Grid(_) => 0..end,
        }
    }

    /// The row byte `at` is on: at a break, the later one.
    pub fn row_of(&self, at: usize) -> usize {
        let after = match self.line {
            Line::Shaped(s) => s.rows.partition_point(|r| r.start <= at),
            Line::Grid(g) if g.wrapped => g.rows.partition_point(|r| r.start <= at),
            Line::Grid(_) => 1,
        };
        after.max(1) - 1
    }

    /// The row and x of the cursor before byte `at`.
    pub fn caret(&self, at: usize) -> (usize, f32) {
        let row = self.row_of(at);
        let x = match self.line {
            Line::Shaped(s) => s.caret_x(row, at),
            Line::Grid(g) => {
                let piece = &g.rows[g.piece_at(at)];
                let col = self.advance(g, piece.start..at, piece.col);
                let left = if g.wrapped { piece.col } else { 0 };
                (col - left) as f32 * g.cell
            }
        };
        (row, x)
    }

    /// The byte nearest to `x` on a row.
    pub fn hit(&self, row: usize, x: f32) -> usize {
        let row = row.min(self.rows() - 1);
        let at = match self.line {
            Line::Shaped(s) => s.hit(row, x),
            Line::Grid(g) => {
                let cells = (x / g.cell).max(0.0);
                let (piece, target) = if g.wrapped {
                    (row, cells + g.rows[row].col as f32)
                } else {
                    let after = g.rows.partition_point(|r| r.col as f32 <= cells);
                    (after.max(1) - 1, cells)
                };
                let piece = g.rows[piece];
                let text = self.text(piece.start..piece.end);
                let mut col = piece.col;
                let mut at = piece.end;
                for (i, c) in text.grapheme_indices(true) {
                    let w = grapheme_width(c, col, g.tab);
                    if target < col as f32 + w as f32 / 2.0 {
                        at = piece.start + i;
                        break;
                    }
                    col += w;
                }
                at
            }
        };
        // The end of a wrapped row is the start of the next: stay on this
        // one.
        let bytes = self.row_bytes(row);
        if at >= bytes.end && row + 1 < self.rows() {
            let text = self.text(bytes.clone());
            let last = text.grapheme_indices(true).next_back();
            return bytes.start + last.map_or(0, |(i, _)| i);
        }
        at
    }

    /// Where the bytes in `range` are on a row, as `(left, right)` pairs.
    pub fn spans(&self, row: usize, range: Range<usize>) -> Vec<(f32, f32)> {
        match self.line {
            Line::Shaped(s) => s.spans(row, range),
            Line::Grid(_) => {
                let bytes = self.row_bytes(row);
                let (from, to) = (bytes.start.max(range.start), bytes.end.min(range.end));
                if from >= to {
                    return Vec::new();
                }
                let left = self.caret(from).1;
                let right = if to == bytes.end && row + 1 < self.rows() {
                    // The cursor there is on the next row.
                    left + self.width_of(from..to)
                } else {
                    self.caret(to).1
                };
                vec![(left, right)]
            }
        }
    }

    /// Where the row's text ends.
    pub fn row_right(&self, row: usize) -> f32 {
        match self.line {
            Line::Shaped(s) => s.clusters(row).iter().map(|c| c.x1).fold(0.0, f32::max),
            Line::Grid(g) if g.wrapped => self.width_of(g.rows[row].start..g.rows[row].end),
            Line::Grid(_) => self.caret(self.len).1,
        }
    }

    pub fn width(&self) -> f32 {
        match self.line {
            Line::Shaped(s) => s.width,
            Line::Grid(g) if g.wrapped => 0.0,
            Line::Grid(_) => self.caret(self.len).1,
        }
    }

    fn width_of(&self, range: Range<usize>) -> f32 {
        let Line::Grid(g) = self.line else {
            return 0.0;
        };
        let piece = &g.rows[g.piece_at(range.start)];
        let from = self.advance(g, piece.start..range.start, piece.col);
        (self.advance(g, range, from) - from) as f32 * g.cell
    }

    /// The column after `range`, which starts at column `col`.
    fn advance(&self, g: &Grid, range: Range<usize>, col: usize) -> usize {
        let text = self.text(range);
        text.graphemes(true)
            .fold(col, |col, c| col + grapheme_width(c, col, g.tab))
    }

    /// Bytes of the line as laid out.
    pub fn text(&self, range: Range<usize>) -> Cow<'_, str> {
        match self.line {
            Line::Shaped(s) => Cow::Borrowed(&s.text[range]),
            Line::Grid(_) => self
                .document
                .slice(self.start + range.start..self.start + range.end),
        }
    }

    /// The glyphs of a row between `left` and `right`: x from the left of
    /// the line, baseline from the top of the row.
    pub fn glyphs(
        &self,
        engine: &mut TextEngine,
        style: &TextStyle,
        row: usize,
        (left, right): (f32, f32),
        mut draw: impl FnMut(&Glyph),
    ) {
        let g = match self.line {
            Line::Shaped(s) => {
                // Marks may reach over their neighbours, so a margin.
                let near = style.size * 2.0;
                s.glyphs[s.rows[row].glyphs.clone()]
                    .iter()
                    .filter(|g| g.x + g.width >= left - near && g.x <= right + near)
                    .for_each(draw);
                return;
            }
            Line::Grid(g) => g,
        };
        let bytes = self.row_bytes(row);
        let from = self.hit(row, left).max(bytes.start);
        // Blocks start at fixed places, so scrolling finds them shaped.
        let piece = if g.wrapped { row } else { g.piece_at(from) };
        let left_col = if g.wrapped { g.rows[row].col } else { 0 };
        let mut col = g.rows[piece].col;
        let mut at = g.rows[piece].start;
        while at < bytes.end && (col - left_col) as f32 * g.cell <= right {
            let window = self
                .document
                .floor(self.start + (at + BLOCK * 8).min(bytes.end))
                - self.start;
            let text = self.text(at..window);
            let mut parts: Vec<(usize, &str)> = text.grapheme_indices(true).take(BLOCK).collect();
            // The window may have cut its last character in two.
            if parts.len() < BLOCK && at + text.len() < bytes.end && parts.len() > 1 {
                parts.pop();
            }
            let Some(end) = parts.last().map(|(i, c)| i + c.len()) else {
                break;
            };
            let place = |(i, c): (usize, &str)| {
                let cell = (i, col);
                col += grapheme_width(c, col, g.tab);
                cell
            };
            let cells: Vec<(usize, usize)> = parts.into_iter().map(place).collect();
            if (col - left_col) as f32 * g.cell >= left {
                self.block(
                    engine,
                    style,
                    g,
                    &text[..end],
                    at,
                    &cells,
                    left_col,
                    &mut draw,
                );
            }
            at += end;
        }
    }

    /// Shapes some characters and puts each in its cell.
    #[allow(clippy::too_many_arguments)]
    fn block(
        &self,
        engine: &mut TextEngine,
        style: &TextStyle,
        g: &Grid,
        text: &str,
        at: usize,
        cells: &[(usize, usize)],
        left_col: usize,
        draw: &mut impl FnMut(&Glyph),
    ) {
        let Ok(layout) = engine.layout(&drawable(text), style, None) else {
            return;
        };
        let cell_of = |byte: usize| cells.partition_point(|(i, _)| *i <= byte).max(1) - 1;
        // Where shaping put the left edge of each character.
        let mut lefts = vec![f32::MAX; cells.len()];
        for glyph in layout.glyphs() {
            let k = cell_of(glyph.byte_range.start);
            lefts[k] = lefts[k].min(glyph.x);
        }
        for glyph in layout.glyphs() {
            let k = cell_of(glyph.byte_range.start);
            let mut placed = glyph.clone();
            placed.x += (cells[k].1 - left_col) as f32 * g.cell - lefts[k];
            placed.baseline -= glyph.line_top;
            placed.byte_range = at + glyph.byte_range.start..at + glyph.byte_range.end;
            draw(&placed);
        }
    }
}

impl Grid {
    pub fn new(rows: Arc<Vec<quasar_document::Row>>, wrapped: bool, cell: f32, tab: usize) -> Self {
        Self {
            rows,
            wrapped,
            cell,
            tab,
        }
    }

    fn piece_at(&self, at: usize) -> usize {
        self.rows.partition_point(|r| r.start <= at).max(1) - 1
    }
}

impl Line {
    /// How much memory it takes, roughly, in characters.
    pub fn weight(&self) -> usize {
        match self {
            Line::Shaped(s) => s.glyphs.len() + 16,
            Line::Grid(_) => 16,
        }
    }
}
