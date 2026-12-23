//! Laid-out lines, kept between frames. They follow edits: only the lines
//! an edit touches are laid out again.
use crate::line::{CHUNK, Grid, Line, Shaped};
use quasar_document::{Document, WrapCache};
use quasar_text::{TextEngine, TextStyle};
use std::{collections::HashMap, sync::Arc};

/// Characters the kept lines may hold together: few in tests, to fill it
/// quickly.
const WEIGHT: usize = if cfg!(test) { 4_000 } else { 400_000 };
/// As many, when a frame needs them all: many long lines on a large screen.
const FRAME_WEIGHT: usize = 4 * WEIGHT;
const LINES: usize = 4_096;

/// What decides how a line is laid out.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Layout {
    pub style: TextStyle,
    /// Width to wrap at.
    pub wrap: Option<f32>,
    /// Lines of more bytes than this go on a grid.
    pub long_line: usize,
    pub cell: f32,
    /// Width of a space, which tab stops are counted in.
    pub space: f32,
}

impl Layout {
    fn cells(&self) -> usize {
        self.wrap
            .map_or(CHUNK, |w| ((w / self.cell) as usize).max(1))
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LineCache {
    /// The document version the lines describe.
    version: u64,
    layout: Option<Layout>,
    lines: HashMap<usize, (Arc<Line>, u64)>,
    weight: usize,
    clock: u64,
    /// `clock` at the start of this frame and of the one before it.
    frames: [u64; 2],
    wraps: WrapCache,
    /// Lines laid out so far, to test and measure.
    pub made: u64,
}

impl LineCache {
    pub fn clear(&mut self) {
        self.lines.clear();
        self.weight = 0;
    }

    /// Starts a frame: what it and the one before it use is kept.
    pub fn start_frame(&mut self) {
        self.frames = [self.clock, self.frames[0]];
    }

    fn follow(&mut self, document: &Document) {
        let version = std::mem::replace(&mut self.version, document.version());
        if version == document.version() {
            return;
        }
        let Some(changes) = document.changes_since(version) else {
            self.clear();
            self.wraps = WrapCache::default();
            return;
        };
        // Many cursors in a full cache: laying out what shows is quicker.
        if changes.clone().count() * self.lines.len() > 2_000_000 {
            return self.clear();
        }
        let old = std::mem::take(&mut self.lines);
        self.weight = 0;
        for (mut line, entry) in old {
            let kept = changes.clone().all(|change| {
                let (first, was, now) = change.lines();
                if line < first {
                    return true;
                }
                if line < first + was {
                    return false;
                }
                line = line + now - was;
                true
            });
            if kept {
                self.weight += entry.0.weight();
                self.lines.insert(line, entry);
            }
        }
    }

    pub fn line(
        &mut self,
        engine: &mut TextEngine,
        document: &Document,
        layout: &Layout,
        line: usize,
    ) -> Arc<Line> {
        self.follow(document);
        if self.layout.as_ref() != Some(layout) {
            self.clear();
            self.layout = Some(layout.clone());
        }
        self.clock += 1;
        if let Some((found, used)) = self.lines.get_mut(&line) {
            *used = self.clock;
            return found.clone();
        }
        self.made += 1;
        let range = document.line_range(line);
        let made = Arc::new(if range.len() > layout.long_line {
            let tab = usize::from(layout.style.tab_width);
            let rows = self.wraps.rows(document, line, layout.cells(), tab);
            Line::Grid(Grid::new(rows, layout.wrap.is_some(), layout.cell, tab))
        } else {
            let text = document.slice(range).into_owned();
            Line::Shaped(Shaped::new(engine, text, layout))
        });
        self.trim();
        self.weight += made.weight();
        self.lines.insert(line, (made.clone(), self.clock));
        made
    }

    /// Forgets the lines used longest ago once there are too many. Those of
    /// the last two frames would only have to be laid out again.
    fn trim(&mut self) {
        if self.weight < WEIGHT && self.lines.len() < LINES {
            return;
        }
        let mut used: Vec<u64> = self.lines.values().map(|(_, used)| *used).collect();
        used.sort_unstable();
        let mut last = used[used.len() / 2];
        if self.weight < FRAME_WEIGHT && self.lines.len() < LINES {
            last = last.min(self.frames[1]);
        }
        self.lines.retain(|_, (_, used)| *used > last);
        self.weight = self.lines.values().map(|(line, _)| line.weight()).sum();
    }
}
