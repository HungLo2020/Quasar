//! Commands, and moving the cursors by what is on screen: up and down over
//! rows of wrapped lines, past folds, keeping the place sideways in pixels.
use crate::view::{Area, Goals, TextView};
use quasar_document::{
    Document, MAX_SELECTIONS, Motion, Selection, TextCommand, TextEditor, merge_selections,
};

/// A place on screen: a line, a row of it.
type Spot = (usize, usize);

impl TextView {
    /// Runs a command on the editor and shows the cursor. Returns whether
    /// the text changed.
    ///
    /// Moving up, down and by pages goes by the rows on screen; with
    /// wrapping, so do Home and End. All else is as in
    /// [`TextEditor::run_with`], which says what `quoted` is for.
    pub fn run_with(
        &mut self,
        editor: &mut TextEditor,
        command: TextCommand,
        quoted: &dyn Fn(usize) -> bool,
    ) -> bool {
        self.sync(editor);
        use TextCommand as C;
        let mut changed = false;
        match command {
            C::Move { motion, select } if self.moves(motion) => {
                self.move_cursors(editor, motion, select);
            }
            C::AddCursor { down } => self.add_cursor(editor, down),
            C::SelectAll => {
                // Everything is selected: stay where the person is reading.
                editor.run_with(command, quoted);
                self.sync(editor);
                return false;
            }
            C::GoToLine { .. } => {
                editor.run_with(command, quoted);
                self.center(editor, true);
                return false;
            }
            command => changed = editor.run_with(command, quoted),
        }
        self.reveal(editor);
        changed
    }

    /// [`TextView::run_with`] taking every bracket as code.
    pub fn run(&mut self, editor: &mut TextEditor, command: TextCommand) -> bool {
        self.run_with(editor, command, &|_| false)
    }

    /// The motions that depend on the view.
    fn moves(&self, motion: Motion) -> bool {
        match motion {
            Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown => true,
            Motion::LineStart | Motion::LineEnd => self.options.wrap,
            _ => false,
        }
    }

    fn move_cursors(&mut self, editor: &mut TextEditor, motion: Motion, select: bool) {
        let document = editor.document();
        let vertical = !matches!(motion, Motion::LineStart | Motion::LineEnd);
        let old = editor.selections();
        // Moving on in the same way keeps aiming for the same places.
        let kept = self.goals.x.len() == old.len() && self.goals.at == old;
        let mut goals = Goals::default();
        let mut next = Vec::with_capacity(old.len());
        for (i, s) in old.iter().enumerate() {
            let line = document.line_of(s.head);
            let (row, x) = self.with_line(document, line, |l| l.caret(s.head - l.start));
            let x = if kept { self.goals.x[i] } else { x };
            let head = if vertical {
                self.up_or_down(document, (line, row), x, motion)
            } else {
                self.row_end(document, s.head, (line, row), motion == Motion::LineEnd)
            };
            goals.x.push(x);
            next.push(Selection {
                anchor: if select { s.anchor } else { head },
                head,
            });
        }
        let (count, page) = (next.len(), self.page());
        editor.set_selections(next);
        editor.document_mut().end_step();
        if vertical && editor.selections().len() == count {
            // Joining puts them in order; without it the order is ours.
            goals.at = editor.selections().to_vec();
            self.goals = goals;
        }
        if matches!(motion, Motion::PageUp | Motion::PageDown) {
            let by = page as f32 * self.line_height();
            let by = if motion == Motion::PageUp { -by } else { by };
            self.scroll_by(editor, [0.0, by]);
        }
    }

    /// Rows a page moves by: one stays to read on from.
    fn page(&self) -> usize {
        (self.rows().max(2) - 1).max(1)
    }

    fn up_or_down(&self, document: &Document, from: Spot, x: f32, motion: Motion) -> usize {
        let down = matches!(motion, Motion::Down | Motion::PageDown);
        let rows = match motion {
            Motion::PageUp | Motion::PageDown => self.page(),
            _ => 1,
        };
        let mut spot = from;
        for step in 0..rows {
            match self.next_row(document, spot, down) {
                Some(next) => spot = next,
                // At the edge of the document: its very end.
                None if step == 0 && down => return document.len(),
                None if step == 0 => return 0,
                None => break,
            }
        }
        self.with_line(document, spot.0, |l| l.start + l.hit(spot.1, x))
    }

    /// The row below or above on screen.
    fn next_row(&self, document: &Document, (line, row): Spot, down: bool) -> Option<Spot> {
        let rows = |line| self.with_line(document, line, |l| l.rows());
        if down {
            if row + 1 < rows(line) {
                return Some((line, row + 1));
            }
            let next = self.folds.shown_from(line + 1);
            (next < document.line_count()).then_some((next, 0))
        } else if row > 0 {
            Some((line, row - 1))
        } else {
            let before = self.folds.shown_to(line.checked_sub(1)?);
            Some((before, rows(before) - 1))
        }
    }

    /// Home and End in a wrapped line: first the row's end, then the
    /// line's.
    fn row_end(&self, document: &Document, at: usize, (line, row): Spot, end: bool) -> usize {
        let (edge, last) = self.with_line(document, line, |l| {
            if end {
                (l.start + l.hit(row, f32::MAX), row + 1 == l.rows())
            } else {
                (l.start + l.row_bytes(row).start, row == 0)
            }
        });
        if !last && edge != at {
            return edge;
        }
        let range = document.line_range(line);
        if end {
            return range.end;
        }
        let text = document.line(line);
        let first = range.start + (text.len() - text.trim_start().len());
        if at == first { range.start } else { first }
    }

    fn add_cursor(&mut self, editor: &mut TextEditor, down: bool) {
        let document = editor.document();
        let mut selections = editor.selections().to_vec();
        // From the outermost cursor on that side.
        let heads = selections.iter().map(|s| s.head);
        let Some(edge) = (if down { heads.max() } else { heads.min() }) else {
            return;
        };
        let line = document.line_of(edge);
        let (row, x) = self.with_line(document, line, |l| l.caret(edge - l.start));
        let aim = self.goals.x.first().copied();
        let x = aim.filter(|_| self.goals.at == selections).unwrap_or(x);
        let Some(spot) = self.next_row(document, (line, row), down) else {
            return;
        };
        if selections.len() >= MAX_SELECTIONS {
            return;
        }
        let at = self.with_line(document, spot.0, |l| l.start + l.hit(spot.1, x));
        selections.push(Selection::caret(at));
        merge_selections(&mut selections);
        editor.set_selections(selections);
        let at = editor.selections().to_vec();
        self.goals = Goals {
            x: vec![x; at.len()],
            at,
        };
    }

    // ----- The pointer -----

    /// The main button went down. `clicks` counts quick ones (two select a
    /// word, three a line); `extend` moves the end of the selection, `add`
    /// adds a cursor. Marks in the gutter fold, and the scroll bar scrolls.
    pub fn press(
        &mut self,
        editor: &mut TextEditor,
        point: [f32; 2],
        clicks: u32,
        extend: bool,
        add: bool,
    ) {
        self.sync(editor);
        let hit = self.hit(editor, point);
        match hit.area {
            Area::ScrollBar => {
                let Some((top, tall)) = self.scroll_handle(editor.document()) else {
                    return;
                };
                let within = point[1] - top;
                // Beside the handle: it comes to the pointer.
                let grab = if (0.0..tall).contains(&within) {
                    within
                } else {
                    tall / 2.0
                };
                self.grabbed = Some(grab);
                self.drag_handle(editor, point[1] - grab);
                return;
            }
            Area::FoldMark if self.marked(editor.document(), hit.line) => {
                self.toggle_fold(editor, hit.line);
                return;
            }
            _ => {}
        }
        // On a line number: the whole line.
        let clicks = if hit.area == Area::Text { clicks } else { 3 };
        let pos = editor.document().pos(hit.offset);
        editor.run(TextCommand::Click {
            line: pos.line,
            col: pos.col,
            clicks,
            extend,
            add,
        });
        if clicks < 3 {
            self.reveal(editor);
        }
    }

    /// The pointer moved with the main button held since
    /// [`TextView::press`]. Past an edge of the view it scrolls.
    pub fn drag(&mut self, editor: &mut TextEditor, point: [f32; 2]) {
        self.sync(editor);
        if let Some(grab) = self.grabbed {
            self.drag_handle(editor, point[1] - grab);
            return;
        }
        let height = self.line_height();
        if point[1] < 0.0 {
            self.scroll_by(editor, [0.0, point[1].max(-height * 3.0)]);
        } else if point[1] > self.size[1] {
            self.scroll_by(editor, [0.0, (point[1] - self.size[1]).min(height * 3.0)]);
        }
        let hit = self.hit(editor, [point[0], point[1].clamp(0.0, self.size[1] - 1.0)]);
        let pos = editor.document().pos(hit.offset);
        editor.run(TextCommand::Drag {
            line: pos.line,
            col: pos.col,
        });
        if point[0] < self.gutter_width() || point[0] > self.size[0] {
            self.reveal(editor);
        }
    }

    /// The main button came up.
    pub fn release(&mut self) {
        self.grabbed = None;
    }

    /// Whether a line shows a fold mark.
    pub(crate) fn marked(&self, document: &Document, line: usize) -> bool {
        self.options.fold_marks
            && quasar_document::foldable(document.rope(), line, usize::from(self.style.tab_width))
    }
}
