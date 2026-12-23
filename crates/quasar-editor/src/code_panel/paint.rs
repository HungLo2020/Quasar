//! What the code area draws.
use super::{CellPaint, CodeColors, CodePanels, KeyFocus};
use crate::Editor;
use crate::code::view::CodeEditor;
use crate::code::workspace::CodeWorkspace;
use quasar_lsp::Severity;
use quasar_text_view::{Decorations, Paint};
use std::borrow::Cow;

impl CodePanels {
    /// The code itself, to draw under [`Self::paint_code`].
    pub fn paint_view(&self, editor: &Editor, rect: quasar_ui::Rect) -> Vec<Paint> {
        let theme = editor.state().theme.as_str();
        let c = CodeColors::for_theme(theme);
        let light = theme == "light";
        let Some(ws) = editor.extension::<CodeWorkspace>() else {
            return Vec::new();
        };
        let Some(f) = ws.active_file() else {
            return Vec::new();
        };
        let d = f.document();
        let mut colors = c.view();
        if self.focus != KeyFocus::Code {
            colors.cursor = c.dim;
        }
        let spans = |line: usize| {
            let spans = f.highlights().line(line).unwrap_or_default();
            spans
                .iter()
                .map(|s| (s.start as usize..s.end as usize, c.token(s.token, light)))
                .collect()
        };
        let mut view = Cow::Borrowed(f.view());
        let size = self.view_size(rect);
        if view.size() != size {
            // A picture of the editor, in which no frame has run.
            let view = view.to_mut();
            view.set_size(size);
            view.update(f.text_editor(), 0.0);
        }
        let shown = view.shown(d);
        let bytes = d.line_start(*shown.start())..d.line_start(*shown.end() + 1);
        let found = if ws.find_open {
            f.find_matches_in(bytes)
        } else {
            Vec::new()
        };
        let brackets = f.matching_bracket();
        let brackets = brackets.into_iter().flat_map(|(a, b)| [a, b]);
        // The worst first: a line has one mark.
        let mut problems: Vec<_> = f
            .diagnostics
            .iter()
            .filter(|p| p.end.line >= *shown.start() && p.start.line <= *shown.end())
            .map(|p| match p.severity {
                Severity::Error => (0, p, c.error),
                Severity::Warning => (1, p, c.warning),
                _ => (2, p, c.info),
            })
            .collect();
        problems.sort_by_key(|(rank, ..)| *rank);
        let with = Decorations {
            text: Some(&spans),
            under: found.into_iter().map(|r| (r, c.find)).collect(),
            over: brackets.map(|at| (at..at + 1, c.bracket)).collect(),
            underlines: problems
                .iter()
                .rev()
                .map(|(_, p, color)| (d.offset(p.start)..d.offset(p.end), *color))
                .collect(),
            marks: problems
                .iter()
                .map(|(_, p, color)| (p.start.line, *color))
                .collect(),
            hide_cursors: false,
        };
        view.paint(f.text_editor(), [rect.x, rect.y], &colors, &with)
    }

    /// Where a place in the file is in the window, when it shows: the left
    /// and top of its character.
    fn place(&self, f: &CodeEditor, rect: quasar_ui::Rect, at: usize) -> Option<(f32, f32)> {
        let [x, y, w, _] = f.view().caret_rect(f.text_editor(), at)?;
        Some((rect.x + x + w / 2.0, rect.y + y))
    }

    /// Where an input method's window belongs, in the window.
    pub fn ime_area(&self, editor: &Editor, rect: quasar_ui::Rect) -> Option<[f32; 4]> {
        if self.focus != KeyFocus::Code {
            return None;
        }
        let f = editor.extension::<CodeWorkspace>()?.active_file()?;
        let [x, y, w, h] = f.view().ime_area(f.text_editor());
        Some([rect.x + x, rect.y + y, w, h])
    }

    /// The code that shows, for a screen reader.
    pub fn access_text(
        &self,
        editor: &Editor,
        rect: quasar_ui::Rect,
    ) -> Option<quasar_ui::AccessTextArea> {
        let f = editor.extension::<CodeWorkspace>()?.active_file()?;
        Some(f.view().access_text(f.text_editor(), [rect.x, rect.y]))
    }

    /// What the code area draws over the code: pop-ups and the status row.
    pub fn paint_code(&self, editor: &Editor, rect: quasar_ui::Rect) -> Vec<CellPaint> {
        let theme = editor.state().theme.as_str();
        let c = CodeColors::for_theme(theme);
        let (cw, ch) = self.cell;
        let mut out = Vec::new();
        let text = |out: &mut Vec<CellPaint>, x: f32, y: f32, s: String, color: [u8; 4]| {
            if !s.is_empty() {
                out.push(CellPaint::Text {
                    at: [x, y],
                    text: s,
                    color,
                    bold: false,
                });
            }
        };
        let Some(ws) = editor.extension::<CodeWorkspace>() else {
            return out;
        };
        let status_y = rect.y + rect.height - ch;
        let Some(f) = ws.active_file() else {
            out.push(CellPaint::Rect {
                rect: [rect.x, rect.y, rect.width, rect.height],
                color: c.background,
            });
            let hint = [
                "No file open.",
                "",
                "Pick one in Files, or press Ctrl+P and type its name.",
                "F12 goes to a definition, Ctrl+Space completes, Ctrl+B runs cargo check.",
            ];
            for (k, l) in hint.iter().enumerate() {
                text(
                    &mut out,
                    rect.x + 24.0,
                    rect.y + 24.0 + k as f32 * ch,
                    (*l).to_owned(),
                    c.dim,
                );
            }
            self.paint_status(&mut out, ws, rect, &c);
            return out;
        };
        // Hover and completion popups.
        if let Some(h) = &ws.hover
            && ws.completion_shown() == 0
            && let Some((left, top)) = self.place(f, rect, f.document().offset(h.at))
        {
            let wrapped: Vec<String> = h.text.lines().flat_map(|l| wrap(l, 80)).take(14).collect();
            let width =
                wrapped.iter().map(|l| l.chars().count()).max().unwrap_or(0) as f32 * cw + 12.0;
            let height = wrapped.len() as f32 * ch + 8.0;
            let x = left.min(rect.x + rect.width - width).max(rect.x);
            let y = if top - height >= rect.y {
                top - height
            } else {
                top + ch
            };
            // A thin border keeps the popup apart from the code under it.
            out.push(CellPaint::Rect {
                rect: [x - 1.0, y - 1.0, width + 2.0, height + 2.0],
                color: c.line_number,
            });
            out.push(CellPaint::Rect {
                rect: [x, y, width, height],
                color: c.popup,
            });
            for (k, l) in wrapped.into_iter().enumerate() {
                text(&mut out, x + 6.0, y + 4.0 + k as f32 * ch, l, c.text);
            }
        }
        if let Some(comp) = &ws.completion {
            let head = f.primary().head;
            let typed = f.document().slice(comp.start.min(head)..head);
            let items = comp.filtered(&typed);
            let place = self.place(f, rect, comp.start.min(head));
            if let Some((left, line_top)) = place.filter(|_| !items.is_empty()) {
                let shown = items.len().min(10);
                let top = comp
                    .selected
                    .saturating_sub(shown - 1)
                    .min(items.len() - shown);
                let label_w = items
                    .iter()
                    .map(|i| i.label.chars().count())
                    .max()
                    .unwrap_or(4)
                    .min(40);
                let width = (label_w + 34) as f32 * cw;
                let x = left.min(rect.x + rect.width - width).max(rect.x);
                let mut y = line_top + ch;
                if y + shown as f32 * ch > status_y {
                    y = line_top - shown as f32 * ch;
                }
                out.push(CellPaint::Rect {
                    rect: [x - 1.0, y - 1.0, width + 2.0, shown as f32 * ch + 2.0],
                    color: c.line_number,
                });
                out.push(CellPaint::Rect {
                    rect: [x, y, width, shown as f32 * ch],
                    color: c.popup,
                });
                for (k, item) in items.iter().enumerate().skip(top).take(shown) {
                    let iy = y + (k - top) as f32 * ch;
                    if k == comp.selected.min(items.len() - 1) {
                        out.push(CellPaint::Rect {
                            rect: [x, iy, width, ch],
                            color: c.popup_selected,
                        });
                    }
                    text(
                        &mut out,
                        x + 4.0,
                        iy,
                        item.label.chars().take(40).collect(),
                        c.text,
                    );
                    let detail: String = if item.detail.is_empty() {
                        item.kind.clone()
                    } else {
                        item.detail.clone()
                    };
                    text(
                        &mut out,
                        x + (label_w + 2) as f32 * cw,
                        iy,
                        detail.chars().take(32).collect(),
                        c.dim,
                    );
                }
            }
        }
        self.paint_status(&mut out, ws, rect, &c);
        out
    }

    fn paint_status(
        &self,
        out: &mut Vec<CellPaint>,
        ws: &CodeWorkspace,
        rect: quasar_ui::Rect,
        c: &CodeColors,
    ) {
        let (cw, ch) = self.cell;
        let y = rect.y + rect.height - ch;
        out.push(CellPaint::Rect {
            rect: [rect.x, y, rect.width, ch],
            color: c.status,
        });
        let mut parts: Vec<String> = Vec::new();
        if let Some(f) = ws.active_file() {
            let p = f.cursor();
            parts.push(format!("Ln {}, Col {}", p.line + 1, p.col + 1));
            if f.selections().len() > 1 {
                parts.push(format!("{} cursors", f.selections().len()));
            }
            let rope = f.document().rope();
            let chars =
                |r: std::ops::Range<usize>| rope.byte_to_char(r.end) - rope.byte_to_char(r.start);
            let sel: usize = f.selections().iter().map(|s| chars(s.range())).sum();
            if sel > 0 {
                parts.push(format!("{sel} selected"));
            }
            parts.push(f.language().name().to_owned());
            if f.is_dirty() {
                parts.push("unsaved".into());
            } else if f.read_only {
                parts.push("read only".into());
            }
        }
        let (e, w) = ws.error_count();
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        parts.push(format!("{}, {}", plural(e, "error"), plural(w, "warning")));
        match &ws.lsp {
            Some(l) if !l.client.status().is_empty() => {
                parts.push(format!("rust-analyzer: {}", l.client.status()));
            }
            Some(_) => parts.push("rust-analyzer".into()),
            None if !ws.lsp_status.is_empty() => parts.push(ws.lsp_status.clone()),
            None => {}
        }
        if !ws.build_status.is_empty() {
            parts.push(ws.build_status.clone());
        }
        if let Some(s) = &self.status {
            parts.push(s.clone());
        }
        let line: String = parts.join("   ");
        let max = (rect.width / cw) as usize;
        out.push(CellPaint::Text {
            at: [rect.x + cw, y],
            text: line.chars().take(max.saturating_sub(2)).collect(),
            color: c.dim,
            bold: false,
        });
    }
}

/// Wraps a line at `width` characters, at spaces where it can.
fn wrap(line: &str, width: usize) -> Vec<String> {
    if line.chars().count() <= width {
        return vec![line.to_owned()];
    }
    let mut out = Vec::new();
    let mut rest = line;
    while rest.chars().count() > width {
        let end = rest
            .char_indices()
            .nth(width)
            .map_or(rest.len(), |(i, _)| i);
        let cut = &rest[..end];
        // Cut at the last space that fits, or right before one.
        let at = if rest[cut.len()..].starts_with(' ') {
            cut.len()
        } else {
            cut.rfind(' ')
                .filter(|&i| i > width / 3)
                .unwrap_or(cut.len())
        };
        out.push(rest[..at].to_owned());
        rest = rest[at..].trim_start();
    }
    out.push(rest.to_owned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_long_messages() {
        assert_eq!(wrap("aaa bbb ccc", 7), vec!["aaa bbb", "ccc"]);
    }
}
