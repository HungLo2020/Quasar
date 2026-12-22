//! What a screen reader reads (feature `ui`): the rows on screen and the
//! cursor's, with where each character is.
use crate::view::{ShownRow, TextView};
use quasar_document::{Selection, TextEditor};
use quasar_ui::{AccessTextArea, AccessTextPlace, AccessTextRun, Rect};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Characters in one run; platforms count them in a byte.
const RUN: usize = 200;

/// The runs last given to the screen reader, to understand its answers.
#[derive(Clone, Debug, Default)]
pub(crate) struct Runs {
    version: u64,
    /// The bytes of the document each run covers.
    bytes: Vec<Range<usize>>,
}

impl TextView {
    /// What to give [`quasar_ui::Ui::set_access_text`], with the view's top
    /// left corner at `origin` in the window.
    pub fn access_text(&self, editor: &TextEditor, origin: [f32; 2]) -> AccessTextArea {
        let document = editor.document();
        let mut rows = self.shown_rows(document);
        let head = editor.primary().head;
        let line = document.line_of(head);
        if !self.folds.is_hidden(line) {
            let row = self.with_line(document, line, |l| l.row_of(head - l.start));
            let place = |r: &ShownRow| (r.line, r.row);
            let at = rows.partition_point(|r| place(r) < (line, row));
            if rows.get(at).map(place) != Some((line, row)) {
                // Off screen, just above or below it.
                let y = if at == 0 {
                    -self.line_height()
                } else {
                    self.size[1]
                };
                rows.insert(at, ShownRow { line, row, y });
            }
        }
        let mut area = AccessTextArea::default();
        let mut bytes = Vec::new();
        for row in rows {
            self.runs(editor, row, origin, &mut area, &mut bytes);
        }
        let place = |at: usize| {
            let run = bytes.partition_point(|r| r.end <= at).min(bytes.len() - 1);
            let within = at.saturating_sub(bytes[run].start);
            let mut end = 0;
            let before = area.runs[run].lengths.iter().take_while(|l| {
                end += usize::from(**l);
                end <= within
            });
            AccessTextPlace {
                run,
                character: before.count(),
            }
        };
        if !bytes.is_empty() {
            let s = editor.primary();
            area.selection = Some((place(s.anchor), place(s.head)));
        }
        *self.runs.borrow_mut() = Runs {
            version: document.version(),
            bytes,
        };
        area
    }

    fn runs(
        &self,
        editor: &TextEditor,
        ShownRow { line, row, y }: ShownRow,
        origin: [f32; 2],
        area: &mut AccessTextArea,
        starts: &mut Vec<Range<usize>>,
    ) {
        let document = editor.document();
        let left = origin[0] + self.text_left();
        let last_line = line + 1 == document.line_count();
        self.with_line(document, line, |l| {
            let bytes = l.row_bytes(row);
            let ends = row + 1 == l.rows();
            // Of a line on a grid that is one endless row, what shows.
            let edge = |x: f32| l.hit(row, x - self.text_left());
            let shown = if bytes.len() > self.options.long_line {
                edge(0.0).max(bytes.start)..edge(self.size[0]).min(bytes.end)
            } else {
                bytes.clone()
            };
            let text = l.text(shown.clone());
            let mut characters: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
            let full = shown.end == bytes.end;
            if ends && full && !last_line {
                characters.push((text.len(), "\n"));
            }
            let mut words: Vec<usize> = text
                .split_word_bound_indices()
                .filter(|(_, w)| !w.chars().all(char::is_whitespace))
                .map(|(i, _)| i)
                .collect();
            words.dedup();
            let end = l.row_right(row);
            let empty = characters.is_empty();
            let mut parts: Vec<&[(usize, &str)]> = characters.chunks(RUN).collect();
            if empty {
                parts.push(&[]);
            }
            for (k, part) in parts.into_iter().enumerate() {
                let mut run = AccessTextRun {
                    continues: k > 0,
                    ..AccessTextRun::default()
                };
                let from = shown.start + part.first().map_or(0, |(i, _)| *i);
                let mut edges = Vec::with_capacity(part.len());
                for (n, (i, c)) in part.iter().enumerate() {
                    let at = shown.start + i;
                    let span = if *c == "\n" {
                        (end, end)
                    } else {
                        let spans = l.spans(row, at..at + c.len());
                        spans.first().copied().unwrap_or((end, end))
                    };
                    edges.push(span);
                    run.text.push_str(c);
                    run.lengths.push(c.len().min(255) as u8);
                    if words.binary_search(i).is_ok() {
                        run.words.push(n as u8);
                    }
                }
                let x0 = edges.iter().map(|e| e.0).fold(f32::MAX, f32::min).min(1e9);
                let x0 = if edges.is_empty() { 0.0 } else { x0 };
                let x1 = edges.iter().map(|e| e.1).fold(x0, f32::max);
                run.rtl = edges.len() > 1 && edges[0].0 > edges[1].0;
                for (a, b) in edges {
                    run.positions.push(if run.rtl { x1 - b } else { a - x0 });
                    run.widths.push(b - a);
                }
                run.bounds = Rect::new(left + x0, origin[1] + y, x1 - x0, self.line_height());
                let start = l.start + from;
                starts.push(start..start + run.text.len());
                area.runs.push(run);
            }
        });
    }

    /// Does what [`quasar_ui::UiEvent::TextSelected`] asks.
    pub fn select_places(
        &mut self,
        editor: &mut TextEditor,
        anchor: AccessTextPlace,
        focus: AccessTextPlace,
    ) {
        let runs = self.runs.borrow().clone();
        if runs.version != editor.document().version() {
            return;
        }
        let offset = |place: AccessTextPlace| {
            let bytes = runs.bytes.get(place.run)?;
            let text = editor.document().slice(bytes.clone());
            let before = text.graphemes(true).take(place.character).map(str::len);
            Some(bytes.start + before.sum::<usize>())
        };
        if let (Some(anchor), Some(head)) = (offset(anchor), offset(focus)) {
            editor.set_selections(vec![Selection { anchor, head }]);
            self.reveal(editor);
        }
    }
}
