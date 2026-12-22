//! Folding by indentation, which works in any language.
use crate::document::Document;
use crate::map::Follow;
use ropey::Rope;
use std::ops::RangeInclusive;

/// Lines looked at when deciding whether a line starts a fold.
const PROBE: usize = 2_000;
/// Lines looked back for the fold around a line.
const LOOK_BACK: usize = 5_000;

/// Columns of indentation; `None` for a blank line.
fn indent_width(rope: &Rope, line: usize, tab: usize) -> Option<usize> {
    let tab = tab.max(1);
    let mut width = 0;
    for c in rope.line(line).chars() {
        match c {
            ' ' => width += 1,
            '\t' => width += tab - width % tab,
            '\n' | '\r' => return None,
            _ => return Some(width),
        }
    }
    None
}

/// The last line folded under `line`: the lines after it that are indented
/// deeper, blank ones between them included. `None` when there are none.
pub fn fold_end(rope: &Rope, line: usize, tab: usize) -> Option<usize> {
    let base = indent_width(rope, line, tab)?;
    let mut end = None;
    for next in line + 1..rope.len_lines() {
        match indent_width(rope, next, tab) {
            None => {}
            Some(width) if width > base => end = Some(next),
            Some(_) => break,
        }
    }
    end
}

/// Whether `line` starts a fold, looking only at the next line that is not
/// blank. Cheap enough to ask for every visible line.
pub fn foldable(rope: &Rope, line: usize, tab: usize) -> bool {
    indent_width(rope, line, tab).is_some_and(|base| {
        (line + 1..rope.len_lines().min(line + 1 + PROBE))
            .find_map(|next| indent_width(rope, next, tab))
            .is_some_and(|width| width > base)
    })
}

/// The folded regions of one view of a document. Folds stay with their
/// first line as the text changes.
#[derive(Clone, Debug, Default)]
pub struct Folds {
    tab: usize,
    /// The document version the rest describes.
    version: u64,
    /// Start offsets of the lines whose region is folded.
    headers: Vec<usize>,
    /// Hidden lines: sorted and apart.
    hidden: Vec<RangeInclusive<usize>>,
}

impl Folds {
    /// Nothing folded; tabs indent to stops every `tab` columns.
    pub fn new(tab: usize) -> Self {
        Self {
            tab,
            ..Self::default()
        }
    }

    /// Follows edits to the document. The other methods do it themselves;
    /// call this before the `&self` ones when the document changed.
    pub fn update(&mut self, document: &Document) {
        if self.version == document.version() {
            return;
        }
        if let Some(mut map) = document.map_since(self.version) {
            self.headers = self
                .headers
                .iter()
                .filter_map(|&h| map.map(Follow::Line, h))
                .collect();
        } else {
            self.headers.clear();
        }
        self.version = document.version();
        self.rebuild(document);
    }

    fn rebuild(&mut self, document: &Document) {
        self.headers.sort_unstable();
        self.headers.dedup();
        let mut hidden: Vec<RangeInclusive<usize>> = Vec::new();
        self.headers.retain(|&h| {
            let line = document.line_of(h);
            if document.line_start(line) != h {
                return false;
            }
            let Some(end) = fold_end(document.rope(), line, self.tab) else {
                return false;
            };
            match hidden.last_mut() {
                Some(last) if line < *last.end() + 1 => {
                    *last = *last.start()..=end.max(*last.end());
                }
                _ => hidden.push(line + 1..=end),
            }
            true
        });
        self.hidden = hidden;
    }

    fn range_hiding(&self, line: usize) -> Option<&RangeInclusive<usize>> {
        let i = self.hidden.partition_point(|r| *r.end() < line);
        self.hidden.get(i).filter(|r| *r.start() <= line)
    }

    pub fn is_empty(&self) -> bool {
        self.headers.is_empty()
    }

    /// The hidden lines, in order and apart.
    pub fn hidden(&self) -> &[RangeInclusive<usize>] {
        &self.hidden
    }

    pub fn is_hidden(&self, line: usize) -> bool {
        self.range_hiding(line).is_some()
    }

    /// The first shown line at or after `line` (which may be one past the
    /// document's last).
    pub fn shown_from(&self, line: usize) -> usize {
        self.range_hiding(line).map_or(line, |r| r.end() + 1)
    }

    /// The last shown line at or before `line`.
    pub fn shown_to(&self, line: usize) -> usize {
        self.range_hiding(line).map_or(line, |r| r.start() - 1)
    }

    /// How many of the lines `from..to` are shown.
    pub fn shown_between(&self, from: usize, to: usize) -> usize {
        let hidden: usize = self
            .hidden
            .iter()
            .map(|r| (r.end() + 1).min(to).saturating_sub(*r.start().max(&from)))
            .sum();
        to.saturating_sub(from) - hidden
    }

    /// Whether the region under `line` is folded.
    pub fn is_folded(&self, document: &Document, line: usize) -> bool {
        self.headers
            .binary_search(&document.line_start(line))
            .is_ok()
    }

    /// The first line of the innermost region holding `line`, or `line`
    /// itself when it starts one.
    pub fn region_at(&self, document: &Document, line: usize) -> Option<usize> {
        let rope = document.rope();
        if foldable(rope, line, self.tab) {
            return Some(line);
        }
        (line.saturating_sub(LOOK_BACK)..line)
            .rev()
            .find(|&h| fold_end(rope, h, self.tab).is_some_and(|end| end >= line))
    }

    /// Folds the region at `line` and returns its first line, where the
    /// cursor belongs now; `None` when there is nothing to fold.
    pub fn fold(&mut self, document: &Document, line: usize) -> Option<usize> {
        self.update(document);
        let header = self.region_at(document, line)?;
        self.headers.push(document.line_start(header));
        self.rebuild(document);
        Some(header)
    }

    /// Unfolds the region starting at `line`; false when it was not folded.
    pub fn unfold(&mut self, document: &Document, line: usize) -> bool {
        self.update(document);
        let start = document.line_start(line);
        let had = self.headers.len();
        self.headers.retain(|&h| h != start);
        self.rebuild(document);
        self.headers.len() < had
    }

    /// Unfolds whatever hides `line`.
    pub fn reveal(&mut self, document: &Document, line: usize) {
        self.update(document);
        if !self.is_hidden(line) {
            return;
        }
        let (rope, tab) = (document.rope(), self.tab);
        self.headers.retain(|&h| {
            let header = document.line_of(h);
            header >= line || fold_end(rope, header, tab).is_none_or(|end| end < line)
        });
        self.rebuild(document);
    }

    /// Folds every outermost region.
    pub fn fold_all(&mut self, document: &Document) {
        self.version = document.version();
        self.headers.clear();
        let mut line = 0;
        while line < document.line_count() {
            line = match fold_end(document.rope(), line, self.tab) {
                Some(end) => {
                    self.headers.push(document.line_start(line));
                    end + 1
                }
                None => line + 1,
            };
        }
        self.rebuild(document);
    }

    pub fn unfold_all(&mut self) {
        self.headers.clear();
        self.hidden.clear();
    }
}
