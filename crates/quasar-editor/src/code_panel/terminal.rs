//! The keys of the terminal and what it draws.
use super::{CellPaint, CodeColors, CodePanels, KeyFocus, req};
use crate::keys::KeyPress;
use crate::{ActionRequest, Editor};
use quasar_ui::Vec2;
use serde_json::json;

impl CodePanels {
    pub(super) fn term_cell(&self, p: Vec2) -> Option<(usize, f32)> {
        let rect = self.term_rect?;
        let (cw, ch) = self.cell;
        Some((
            ((p.y - rect.y - 4.0) / ch).floor().max(0.0) as usize,
            ((p.x - rect.x - 6.0) / cw).max(0.0),
        ))
    }

    /// Shows why something could not be sent to a terminal.
    pub(super) fn report<T>(&mut self, sent: std::io::Result<T>) {
        if let Err(e) = sent {
            self.status = Some(e.to_string());
        }
    }

    pub(super) fn term_key(
        &mut self,
        editor: &mut Editor,
        k: &KeyPress,
        perform: &mut dyn FnMut(&mut Editor, ActionRequest),
    ) {
        let chord = k.chord();
        let terms = crate::terminal::terminals(editor);
        match chord.as_str() {
            "ctrl+shift+c" => {
                if let Some(text) = terms.active().and_then(|t| t.selected_text()) {
                    self.clipboard_set(text);
                }
            }
            "ctrl+shift+v" | "shift+insert" => {
                if let (Some(text), Some(t)) = (self.clipboard_get(), terms.active_mut()) {
                    self.report(t.paste(&text));
                }
            }
            "ctrl+shift+t" => perform(editor, req("terminal.new", json!({}))),
            "shift+pageup" => {
                if let Some(t) = terms.active_mut() {
                    let n = t.size().1 as i32 - 1;
                    t.scroll(n);
                }
            }
            "shift+pagedown" => {
                if let Some(t) = terms.active_mut() {
                    let n = t.size().1 as i32 - 1;
                    t.scroll(-n);
                }
            }
            _ => {
                if let Some(t) = terms.active_mut() {
                    self.report(t.key(&crate::terminal::key(k)));
                }
            }
        }
    }

    /// What the terminal area draws.
    pub fn paint_term(&self, editor: &Editor, rect: quasar_ui::Rect) -> Vec<CellPaint> {
        use crate::terminal::Terminals;
        use quasar_terminal::{CursorShape, TermCell};
        let (cw, ch) = self.cell;
        let opaque = |[r, g, b]: [u8; 3]| [r, g, b, 255];
        let background = opaque(quasar_terminal::Palette::default().background);
        let mut out = vec![CellPaint::Rect {
            rect: [rect.x, rect.y, rect.width, rect.height],
            color: background,
        }];
        let Some(t) = editor.extension::<Terminals>().and_then(Terminals::active) else {
            return out;
        };
        let view = t.view();
        let (x0, y0) = (rect.x + 6.0, rect.y + 4.0);
        let sel = CodeColors::for_theme("dark").selection;
        for (l, cells) in view.lines.iter().enumerate() {
            let y = y0 + l as f32 * ch;
            if y + ch > rect.y + rect.height + 1.0 {
                break;
            }
            // Backgrounds in runs.
            let mut k = 0;
            while k < cells.len() {
                let shade = |c: &TermCell| if c.selected { sel } else { opaque(c.bg) };
                let bg = shade(&cells[k]);
                let mut e = k + 1;
                while e < cells.len() && shade(&cells[e]) == bg {
                    e += 1;
                }
                if bg != background {
                    out.push(CellPaint::Rect {
                        rect: [x0 + k as f32 * cw, y, (e - k) as f32 * cw, ch],
                        color: bg,
                    });
                }
                k = e;
            }
            // Text in runs of one colour.
            let mut k = 0;
            while k < cells.len() {
                let (fg, bold) = (cells[k].fg, cells[k].bold);
                let mut s = String::new();
                let mut e = k;
                while e < cells.len() && cells[e].fg == fg && cells[e].bold == bold {
                    s.push(cells[e].c);
                    e += 1;
                }
                let trimmed = s.trim_end();
                if !trimmed.trim().is_empty() {
                    out.push(CellPaint::Text {
                        at: [x0 + k as f32 * cw, y],
                        text: trimmed.to_owned(),
                        color: opaque(fg),
                        bold,
                    });
                }
                for (j, cell) in cells[k..e].iter().enumerate() {
                    if cell.underline {
                        out.push(CellPaint::Rect {
                            rect: [x0 + (k + j) as f32 * cw, y + ch - 2.0, cw, 1.0],
                            color: opaque(fg),
                        });
                    }
                }
                k = e;
            }
        }
        if let Some((l, c)) = view.cursor {
            let (x, y) = (x0 + c as f32 * cw, y0 + l as f32 * ch);
            let focused = self.focus == KeyFocus::Terminal;
            if focused
                && matches!(
                    view.cursor_shape,
                    CursorShape::Beam | CursorShape::Underline
                )
            {
                out.push(CellPaint::Rect {
                    rect: if view.cursor_shape == CursorShape::Beam {
                        [x, y, 2.0, ch]
                    } else {
                        [x, y + ch - 2.0, cw, 2.0]
                    },
                    color: [214, 219, 228, 200],
                });
            } else if focused && view.cursor_shape == CursorShape::Block {
                out.push(CellPaint::Rect {
                    rect: [x, y, cw, ch],
                    color: [214, 219, 228, 200],
                });
                if let Some(cell) = view.lines.get(l).and_then(|r| r.get(c))
                    && cell.c != ' '
                {
                    out.push(CellPaint::Text {
                        at: [x, y],
                        text: cell.c.to_string(),
                        color: background,
                        bold: cell.bold,
                    });
                }
            } else {
                for r in [
                    [x, y, cw, 1.0],
                    [x, y + ch - 1.0, cw, 1.0],
                    [x, y, 1.0, ch],
                    [x + cw - 1.0, y, 1.0, ch],
                ] {
                    out.push(CellPaint::Rect {
                        rect: r,
                        color: [214, 219, 228, 160],
                    });
                }
            }
        }
        if view.scrolled > 0 {
            let note = format!("scrolled back {} lines (Shift+PageDown)", view.scrolled);
            let x = rect.x + rect.width - note.chars().count() as f32 * cw - 12.0;
            out.push(CellPaint::Rect {
                rect: [
                    x - 6.0,
                    rect.y + 2.0,
                    note.chars().count() as f32 * cw + 12.0,
                    ch,
                ],
                color: [60, 70, 90, 230],
            });
            out.push(CellPaint::Text {
                at: [x, rect.y + 2.0],
                text: note,
                color: [230, 234, 240, 255],
                bold: false,
            });
        }
        out
    }
}
