//! How each widget paints itself, for [`Ui::paint`].
use crate::math::{Edges, Rect, Vec2};
use crate::paint::{PaintCommand, fill_rounded, format_slider_value, key_cap, line_top};
use crate::theme::{Color, TextStyle};
use crate::widget::{LayoutEntry, Paint, RichKind, Widget};
use crate::{TextMeasure, Ui, UiNode};

/// A node to paint, and what to paint it with.
pub(crate) struct Painted<'a> {
    pub(crate) node: &'a UiNode,
    pub(crate) entry: &'a LayoutEntry,
    pub(crate) measure: &'a dyn TextMeasure,
    pub(crate) paint: &'a Paint,
}

impl Ui {
    /// The widget's own visuals, between the style background and border.
    pub(crate) fn paint_widget(
        &self,
        node: &UiNode,
        entry: &LayoutEntry,
        measure: &dyn TextMeasure,
        out: &mut Vec<PaintCommand>,
    ) {
        let enabled = node.enabled || !node.widget.focusable();
        let (colors, style) = (node.colors.as_ref(), node.style.as_ref());
        let paint = &Paint::new(&self.theme, colors, style, enabled);
        let at = &Painted {
            node,
            entry,
            measure,
            paint,
        };
        match &node.widget {
            Widget::Panel { .. } => self.paint_panel(at, out),
            Widget::Label { .. } => self.paint_label(at, out),
            Widget::Button { .. } => self.paint_button(at, out),
            Widget::Slider { .. } => self.paint_slider(at, out),
            Widget::Checkbox { .. } => self.paint_checkbox(at, out),
            Widget::Select { .. } => self.paint_select(at, out),
            Widget::Tabs { .. } => self.paint_tabs(at, out),
            Widget::TextInput { .. } => self.paint_text_input(at, out),
            Widget::NumberInput { .. } => self.paint_number(at, out),
            Widget::TextArea { .. } => self.paint_area(at, out),
            Widget::Section { .. } => self.paint_section(at, out),
            Widget::Splitter { .. } => self.paint_splitter(at, out),
            Widget::Progress { .. } => self.paint_progress(at, out),
            Widget::Image { .. } => self.paint_image(at, out),
            Widget::List { .. } => self.paint_rows(at, out),
            Widget::Binding { .. } => self.paint_binding(at, out),
            Widget::RichText { .. } => self.paint_rich_text(at, out),
            Widget::Spacer => {}
            Widget::Custom { .. } => self.paint_custom(at, out),
            Widget::VirtualList { .. } => self.paint_virtual_list(at, out),
        }
    }

    pub(crate) fn paint_outline(&self, rect: Rect, color: Color, out: &mut Vec<PaintCommand>) {
        out.push(PaintCommand::Border {
            rect,
            width: self.theme.focus_width * self.scale,
            color,
        });
    }

    fn paint_panel(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted { node, entry, .. } = at;
        let theme = &self.theme;
        let sprites = &self.theme.sprites;
        let scale = self.scale;
        let rect = entry.rect;
        if let Some(slice) = self.sprite_for(node, &sprites.panel)
            && (node.sprites.is_some() || node.style.is_none())
        {
            out.push(PaintCommand::slice(rect, slice, scale));
        } else if node.style.is_none() {
            let color = if node.modal {
                theme.panel
            } else {
                theme.panel_alt
            };
            out.push(PaintCommand::Rect { rect, color });
            if node.modal && theme.modal_outline {
                self.paint_outline(rect, theme.focus, out);
            }
        }
    }

    fn paint_label(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::Label {
            text, style, wrap, ..
        } = &node.widget
        else {
            return;
        };
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let small = self.text_size(node, TextStyle::Small) * self.scale;
        let heading = self.text_size(node, TextStyle::Heading) * self.scale;
        let rect = entry.rect;
        let size = match style {
            TextStyle::Heading => heading,
            TextStyle::Body => font,
            TextStyle::Small | TextStyle::Dim => small,
        };
        let text = self.resolve_text(text);
        let rect = self.paint_label_icon(out, node, rect, text, paint.color(*style));
        let line_height = measure.measure_style("M", *style, size).y;
        let lines = match wrap {
            crate::LabelWrap::None => text.split('\n').map(str::to_owned).collect(),
            crate::LabelWrap::Word => measure.wrap_lines(text, *style, size, rect.width + 0.5),
            crate::LabelWrap::Shorten { lines } => {
                crate::shorten_lines(measure, text, *style, size, rect.width, *lines)
            }
        };
        let total = line_height * lines.len() as f32;
        let top = rect.y + (rect.height - total).max(0.0) * 0.5;
        for (index, line) in lines.iter().enumerate() {
            self.text(
                out,
                rect.x,
                top + index as f32 * line_height,
                line,
                size,
                *style,
                paint.color(*style),
            );
        }
    }

    fn paint_button(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::Button { text, .. } = &node.widget else {
            return;
        };
        let theme = &self.theme;
        let sprites = &self.theme.sprites;
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let rect = entry.rect;
        let sprite = self.sprite_for(node, &sprites.button);
        self.paint_button_box(out, node, rect, paint, sprite);
        let text = self.resolve_text(text);
        let mut text_rect = rect;
        if node.icon.is_some() {
            let width = measure.measure_style(text, TextStyle::Body, font).x;
            // Text that is cut or slides leaves the icon in the button.
            let width = match node.text_overflow {
                crate::TextOverflow::Keep => width,
                _ => width.min((rect.width - self.icon_room(node, text).x).max(0.0)),
            };
            text_rect = self.paint_button_icon(out, node, rect, text, width, paint.text);
        }
        let look = (TextStyle::Body, font);
        let fitted = self.fit_centered(node, measure, text, look, text_rect);
        let y = line_top(measure, rect, look.0, font);
        self.fitted(out, entry, &fitted, y, look, paint.text);
        if sprite.is_none() && node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_slider(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::Slider {
            label,
            value,
            min,
            max,
            step,
            ..
        } = &node.widget
        else {
            return;
        };
        let theme = &self.theme;
        let sprites = &self.theme.sprites;
        let scale = self.scale;
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let small = self.text_size(node, TextStyle::Small) * self.scale;
        let rect = entry.rect;
        let fraction = if *max > *min {
            ((*value - *min) / (*max - *min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let inner = rect.inset(Edges::all(theme.control_inset * scale));
        let editing = self.slider_editing() == Some(node.id);
        let focused = node.state.focus_t > 0.5;
        let track_sprite = node.sprites.as_ref().unwrap_or(&sprites.slider_track);
        let track_sprite = track_sprite.for_state(
            node.enabled,
            node.state.pressed,
            node.state.hovered,
            focused && !editing,
        );
        if let Some(slice) = track_sprite {
            out.push(PaintCommand::slice(rect, slice, scale));
            let handle = self.slider_handle(rect);
            let handle_rect = Rect::new(
                rect.x + (rect.width - handle.x).max(0.0) * fraction,
                rect.y + (rect.height - handle.y) * 0.5,
                handle.x,
                handle.y,
            );
            match sprites.slider_handle.for_state(
                node.enabled,
                node.state.pressed,
                node.state.hovered,
                focused && (editing || !self.waits_for_editing(node.id)),
            ) {
                Some(slice) => out.push(PaintCommand::slice(handle_rect, slice, scale)),
                None => out.push(PaintCommand::Rect {
                    rect: handle_rect,
                    color: paint.accent,
                }),
            }
        } else {
            let track = Rect::new(
                inner.x,
                inner.y + inner.height - 5.0 * scale,
                inner.width,
                4.0 * scale,
            );
            out.push(PaintCommand::Rect {
                rect: track,
                color: paint.track,
            });
            out.push(PaintCommand::Rect {
                rect: Rect::new(track.x, track.y, track.width * fraction, track.height),
                color: paint.fill,
            });
            let knob = 6.0 * scale;
            out.push(PaintCommand::Rect {
                rect: Rect::new(
                    track.x + track.width * fraction - knob * 0.5,
                    track.y - knob * 0.5,
                    knob,
                    knob,
                ),
                color: if node.state.focus_t > 0.5 {
                    theme.focus
                } else {
                    paint.accent
                },
            });
        }
        let label = self.resolve_text(label);
        if node.slider.centered {
            let look = (TextStyle::Body, font);
            let fitted = self.fit_centered(node, measure, label, look, rect);
            let y = line_top(measure, rect, look.0, font);
            self.fitted(out, entry, &fitted, y, look, paint.text);
        } else {
            let look = (TextStyle::Small, small);
            let value_text = format_slider_value(*value, *step);
            let room = self.slider_label_room(measure, inner, &value_text, small);
            let fitted = self.fit_text(node, measure, label, look, inner.x, room, false);
            self.fitted(out, entry, &fitted, inner.y, look, paint.dim_text);
            let width = measure.measure_style(&value_text, look.0, small).x;
            self.text(
                out,
                inner.right() - width,
                inner.y,
                &value_text,
                small,
                TextStyle::Small,
                paint.text,
            );
        }
        if track_sprite.is_none() && node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_checkbox(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::Checkbox { label, checked, .. } = &node.widget else {
            return;
        };
        let theme = &self.theme;
        let sprites = &self.theme.sprites;
        let scale = self.scale;
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let rect = entry.rect;
        let box_size = (entry.rect.height - 4.0 * scale).max(8.0);
        let box_rect = Rect::new(entry.rect.x, entry.rect.y + 2.0 * scale, box_size, box_size);
        let checked_sprite = if *checked && !node.mixed {
            self.sprite_for(node, &sprites.checkbox_checked)
                .filter(|_| node.sprites.is_none())
        } else {
            None
        };
        let sprite = checked_sprite.or_else(|| self.sprite_for(node, &sprites.checkbox));
        if let Some(slice) = sprite {
            out.push(PaintCommand::slice(box_rect, slice, scale));
            if *checked && checked_sprite.is_none() && sprites.checkbox_checked.is_empty() {
                out.push(PaintCommand::Rect {
                    rect: box_rect.inset(Edges::all(3.0 * scale)),
                    color: paint.fill,
                });
            }
        } else {
            out.push(PaintCommand::Rect {
                rect: box_rect,
                color: paint.track,
            });
            if *checked && !node.mixed {
                out.push(PaintCommand::Rect {
                    rect: Rect::new(
                        box_rect.x + 3.0 * scale,
                        box_rect.y + 3.0 * scale,
                        box_size - 6.0 * scale,
                        box_size - 6.0 * scale,
                    ),
                    color: paint.fill,
                });
            }
        }
        if node.mixed {
            out.push(PaintCommand::Rect {
                rect: Rect::new(
                    box_rect.x + 3.0 * scale,
                    box_rect.center().y - scale,
                    box_size - 6.0 * scale,
                    2.0 * scale,
                ),
                color: paint.fill,
            });
        }
        let look = (TextStyle::Body, font);
        let x = box_rect.x + box_rect.width + 6.0 * scale;
        let room = Rect::new(x, rect.y, (rect.right() - x).max(0.0), rect.height);
        let label = self.resolve_text(label);
        self.fitted(
            out,
            entry,
            &self.fit_text(node, measure, label, look, x, room, false),
            line_top(measure, rect, look.0, font),
            look,
            paint.text,
        );
        if sprite.is_none() && node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_select(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::Select {
            label,
            options,
            selected,
            ..
        } = &node.widget
        else {
            return;
        };
        let theme = &self.theme;
        let scale = self.scale;
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let padding = self.theme.padding * self.scale;
        let rect = entry.rect;
        let sprite = self.select_sprite(node);
        self.paint_button_box(out, node, rect, paint, sprite);
        let top = line_top(measure, rect, TextStyle::Body, font);
        let label = self.resolve_text(label);
        self.text(
            out,
            rect.x + padding,
            top,
            label,
            font,
            TextStyle::Body,
            paint.text,
        );
        // A down-pointing chevron says the options open in a list.
        let chevron = 14.0 * scale;
        for step in 0..4 {
            let half = (4.0 - step as f32) * scale;
            out.push(PaintCommand::Rect {
                rect: Rect::new(
                    rect.x + rect.width - padding - 4.0 * scale - half,
                    rect.y + rect.height * 0.5 - 2.0 * scale + step as f32 * 1.5 * scale,
                    half * 2.0,
                    1.5 * scale,
                ),
                color: paint.dim_text,
            });
        }
        if let Some(option) = options.get(*selected) {
            let text = if node.mixed {
                "—"
            } else {
                self.resolve_text(option)
            };
            // At the right of its label, or in the label's place.
            let left = if label.is_empty() {
                padding
            } else {
                let width = measure.measure_style(text, TextStyle::Body, font).x;
                rect.width - width - padding - chevron
            };
            self.text(
                out,
                rect.x + left,
                top,
                text,
                font,
                TextStyle::Body,
                paint.accent,
            );
        }
        if sprite.is_none() && node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_tabs(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::Tabs { tabs, selected, .. } = &node.widget else {
            return;
        };
        let theme = &self.theme;
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let rect = entry.rect;
        let width = rect.width / tabs.len().max(1) as f32;
        for (index, tab) in tabs.iter().enumerate() {
            let tab_rect = Rect::new(rect.x + index as f32 * width, rect.y, width, rect.height);
            if index == *selected {
                out.push(PaintCommand::Rect {
                    rect: tab_rect,
                    color: theme.selection,
                });
            }
            let look = (TextStyle::Body, font);
            let text = self.resolve_text(tab);
            self.fitted(
                out,
                entry,
                &self.fit_centered(node, measure, text, look, tab_rect),
                line_top(measure, tab_rect, look.0, font),
                look,
                if index == *selected {
                    paint.accent
                } else {
                    paint.dim_text
                },
            );
        }
        if node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_text_input(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::TextInput {
            text,
            placeholder,
            cursor,
            anchor,
            password,
            ..
        } = &node.widget
        else {
            return;
        };
        let theme = &self.theme;
        let sprites = &self.theme.sprites;
        let scale = self.scale;
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let padding = self.theme.padding * self.scale;
        let rect = entry.rect;
        let sprite = self.sprite_for(node, &sprites.text_input);
        match sprite {
            Some(slice) => out.push(PaintCommand::slice(rect, slice, scale)),
            None => out.push(PaintCommand::Rect {
                rect,
                color: paint.track,
            }),
        }
        let shown = crate::line::shown_text(text, *password);
        // The hint gives way to what is typed, also with an input
        // method.
        let (value, color, scroll) = if !text.is_empty() {
            (&*shown, paint.text, node.text_scroll)
        } else if node.preedit.is_empty() {
            // It sits between dim text and the field, so that it never
            // reads as a typed value.
            let color = paint.dim_text.lerp(paint.track, 0.45);
            (self.resolve_text(placeholder), color, 0.0)
        } else {
            ("", paint.text, 0.0)
        };
        let inner = Rect::new(
            rect.x + padding,
            rect.y + padding * 0.5,
            (rect.width - padding * 2.0).max(0.0),
            (rect.height - padding).max(0.0),
        );
        let origin = Vec2::new(
            rect.x + padding - scroll,
            line_top(measure, rect, TextStyle::Body, font),
        );
        let count = shown.chars().count();
        let x_of =
            |index: usize| crate::line::line_caret_x(measure, &shown, TextStyle::Body, font, index);
        let cursor_index = (*cursor).min(count);
        let anchor_index = (*anchor).min(count);
        let mut selected = Vec::new();
        if cursor_index != anchor_index && node.state.focus_t > 0.01 {
            let from = cursor_index.min(anchor_index);
            let to = cursor_index.max(anchor_index);
            let spans = measure.selection_spans(&shown, TextStyle::Body, font, from, to);
            let place = |(x, width)| Rect::new(origin.x + x, inner.y, width, inner.height);
            selected.extend(spans.into_iter().map(place));
        }
        let over = theme.text_selection.over_text;
        out.push(PaintCommand::PushClip(inner.intersection(entry.clip)));
        for selected in selected.iter().filter(|_| !over) {
            self.paint_selection(*selected, out);
        }
        self.text(out, origin.x, origin.y, value, font, TextStyle::Body, color);
        for selected in selected.iter().filter(|_| over) {
            self.paint_selection(*selected, out);
        }
        let caret_offset = x_of(cursor_index);
        let caret = Rect::new(origin.x + caret_offset, inner.y, 1.0, inner.height);
        let caret_visible = node.state.focus_t > 0.5 && self.caret_visible(node.id);
        if caret_visible {
            self.paint_caret(caret, out);
        }
        if node.state.focus_t > 0.5 {
            let line = measure.measure_style("M", TextStyle::Body, font).y;
            let at = Rect::new(caret.x, origin.y, 0.0, line);
            let preedit = crate::line::shown_text(&node.preedit, *password);
            self.paint_preedit(&preedit, at, inner, font, paint, measure, out);
        }
        out.push(PaintCommand::TextField {
            id: node.id,
            inner,
            scroll,
            text_origin: origin,
            cursor: cursor_index,
            anchor: anchor_index,
            caret,
            caret_visible,
            caret_age: self.caret_age(node.id).unwrap_or(0.0),
        });
        out.push(PaintCommand::PopClip);
        if sprite.is_none() && node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_section(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::Section { title, open, .. } = &node.widget else {
            return;
        };
        let theme = &self.theme;
        let sprites = &self.theme.sprites;
        let scale = self.scale;
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let padding = self.theme.padding * self.scale;
        let rect = entry.rect;
        let sprite = self.sprite_for(node, &sprites.button);
        match sprite {
            Some(slice) => out.push(PaintCommand::slice(rect, slice, scale)),
            None if node.state.hovered || node.state.focus_t > 0.5 => {
                fill_rounded(out, rect, paint.button_hover, paint.radius * scale)
            }
            None => {}
        }
        let center = Vec2::new(rect.x + padding + 4.0 * scale, rect.center().y);
        arrow(out, center, *open, scale, paint.dim_text);
        let x = center.x + 4.0 * scale + padding;
        self.text(
            out,
            x,
            line_top(measure, rect, TextStyle::Body, font),
            &crate::shorten_text(
                measure,
                self.resolve_text(title),
                TextStyle::Body,
                font,
                rect.right() - x,
            ),
            font,
            TextStyle::Body,
            paint.text,
        );
        if sprite.is_none() && node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_progress(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node, entry, paint, ..
        } = at;
        let Widget::Progress { label, value, max } = &node.widget else {
            return;
        };
        let sprites = &self.theme.sprites;
        let scale = self.scale;
        let small = self.text_size(node, TextStyle::Small) * self.scale;
        let padding = self.theme.padding * self.scale;
        let rect = entry.rect;
        let fill_rect = self.progress_fill(rect, *value, *max);
        match self.sprite_for(node, &sprites.progress_track) {
            Some(slice) => out.push(PaintCommand::slice(rect, slice, scale)),
            None => out.push(PaintCommand::Rect {
                rect,
                color: paint.track,
            }),
        }
        match sprites
            .progress_fill
            .for_state(node.enabled, false, false, false)
        {
            Some(slice) if fill_rect.width > 0.0 => {
                out.push(PaintCommand::slice(fill_rect, slice, scale))
            }
            Some(_) => {}
            None => out.push(PaintCommand::Rect {
                rect: fill_rect,
                color: paint.fill,
            }),
        }
        self.text(
            out,
            rect.x + padding,
            rect.y + padding,
            self.resolve_text(label),
            small,
            TextStyle::Small,
            paint.text,
        );
    }

    fn paint_image(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node, entry, paint, ..
        } = at;
        let Widget::Image {
            image,
            source,
            tint,
            ..
        } = &node.widget
        else {
            return;
        };
        let rect = entry.rect;
        if let Some(picture) = &node.picture {
            self.paint_picture(out, node, picture, rect, paint.track);
            return;
        }
        out.push(PaintCommand::Sprite {
            image: *image,
            rect,
            source: *source,
            tint: *tint,
        });
    }

    fn paint_rows(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::List {
            items,
            selected,
            scroll,
            ..
        } = &node.widget
        else {
            return;
        };
        let theme = &self.theme;
        let sprites = &self.theme.sprites;
        let scale = self.scale;
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let padding = self.theme.padding * self.scale;
        let rect = entry.rect;
        match self.sprite_for(node, &sprites.list) {
            Some(slice) => out.push(PaintCommand::slice(rect, slice, scale)),
            None => out.push(PaintCommand::Rect {
                rect,
                color: theme.panel,
            }),
        }
        let row = theme.row_height * scale;
        let visible = crate::ui::list_visible_rows(rect.height, row);
        for (index, item) in items.iter().enumerate().skip(*scroll).take(visible) {
            let row_rect = Rect::new(
                rect.x,
                rect.y + (index - *scroll) as f32 * row,
                rect.width,
                row,
            );
            if index == *selected {
                out.push(PaintCommand::Rect {
                    rect: row_rect,
                    color: theme.selection,
                });
            }
            let text = self.resolve_text(item);
            let chosen = index == *selected;
            if self.paint_list_row(
                out, node, row_rect, index, text, chosen, font, measure, paint.text,
            ) {
                continue;
            }
            let shown = crate::shorten_text(
                measure,
                text,
                TextStyle::Body,
                font,
                rect.width - padding * 2.0,
            );
            self.text(
                out,
                row_rect.x + padding,
                line_top(measure, row_rect, TextStyle::Body, font),
                &shown,
                font,
                TextStyle::Body,
                paint.text,
            );
        }
        self.paint_list_drop(out, node, rect, *scroll);
        if node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_binding(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::Binding { label, value, .. } = &node.widget else {
            return;
        };
        let theme = &self.theme;
        let font = self.text_size(node, TextStyle::Body) * self.scale;
        let padding = self.theme.padding * self.scale;
        let rect = entry.rect;
        let sprite = self.select_sprite(node);
        self.paint_button_box(out, node, rect, paint, sprite);
        self.text(
            out,
            rect.x + padding,
            rect.y + padding,
            self.resolve_text(label),
            font,
            TextStyle::Body,
            paint.text,
        );
        self.text(
            out,
            rect.x + rect.width - measure.measure_style(value, TextStyle::Body, font).x - padding,
            rect.y + padding,
            value,
            font,
            TextStyle::Body,
            paint.accent,
        );
        if sprite.is_none() && node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_rich_text(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::RichText { style, wrap, .. } = &node.widget else {
            return;
        };
        let scale = self.scale;
        let size = self.text_size(node, *style) * scale;
        let limit = match wrap {
            crate::LabelWrap::None => f32::INFINITY,
            crate::LabelWrap::Word | crate::LabelWrap::Shorten { .. } => entry.rect.width,
        };
        let layout = self.rich_layout(node, measure, limit, scale);
        let top = entry.rect.y + (entry.rect.height - layout.size.y).max(0.0) * 0.5;
        let color = paint.color(*style);
        for item in &layout.items {
            let (x, y) = (entry.rect.x + item.x, top + item.y);
            match &item.kind {
                RichKind::Text(run, own, look) => {
                    let color = own.unwrap_or(color);
                    self.text_look(out, x, y, run, size, *style, color, *look);
                }
                RichKind::Key(label) => {
                    let cap = Rect::new(x, y, item.width, item.height);
                    key_cap(out, cap, paint, scale);
                    self.centered_text(out, measure, cap, label, size, *style, color);
                }
                RichKind::Image { image, source } => out.push(PaintCommand::Sprite {
                    image: *image,
                    rect: Rect::new(x, y, item.width, item.height),
                    source: *source,
                    tint: Color::WHITE,
                }),
            }
        }
    }

    fn paint_custom(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted { node, entry, .. } = at;
        let Widget::Custom { kind, .. } = &node.widget else {
            return;
        };
        let theme = &self.theme;
        let scale = self.scale;
        let rect = entry.rect;
        if let Some(sprites) = &node.sprites
            && let Some(slice) = sprites.for_state(
                node.enabled,
                node.state.pressed,
                node.state.hovered,
                node.state.focus_t > 0.5,
            )
        {
            out.push(PaintCommand::slice(rect, slice, scale));
        }
        out.push(PaintCommand::Custom {
            id: node.id,
            kind: *kind,
            rect,
            state: node.state,
            focused: self.focus == Some(node.id),
            enabled: node.enabled,
        });
        if node.widget.focusable() && node.state.focus_t > 0.5 && node.sprites.is_none() {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    fn paint_virtual_list(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted { node, entry, .. } = at;
        let Widget::VirtualList {
            row_height,
            selected,
            ..
        } = &node.widget
        else {
            return;
        };
        let theme = &self.theme;
        let sprites = &self.theme.sprites;
        let scale = self.scale;
        let rect = entry.rect;
        match self.sprite_for(node, &sprites.list) {
            Some(slice) => out.push(PaintCommand::slice(rect, slice, scale)),
            None => out.push(PaintCommand::Rect {
                rect,
                color: theme.panel,
            }),
        }
        if node.slots.is_some() {
            self.paint_row_slots(at, out);
            return;
        }
        let row = row_height * scale;
        let hovered_row = self
            .last_pointer
            .filter(|_| node.state.hovered || self.pointer_hover == Some(node.id))
            .and_then(|pointer| self.virtual_row_at(node.id, pointer));
        if let Some(range) = self.visible_rows(node.id) {
            for index in range {
                let row_rect = Rect::new(
                    rect.x,
                    rect.y + index as f32 * row - node.scroll.y,
                    rect.width,
                    row,
                );
                let is_selected = *selected == Some(index);
                if is_selected {
                    out.push(PaintCommand::Rect {
                        rect: row_rect,
                        color: theme.selection,
                    });
                }
                out.push(PaintCommand::ListRow {
                    id: node.id,
                    index,
                    rect: row_rect,
                    selected: is_selected,
                    hovered: hovered_row == Some(index),
                });
            }
        }
        if node.state.focus_t > 0.01 {
            self.paint_outline(rect, theme.focus, out);
        }
    }

    /// The box behind typed text.
    fn paint_text_box(
        &self,
        node: &UiNode,
        rect: Rect,
        paint: &Paint,
        out: &mut Vec<PaintCommand>,
    ) {
        match self.sprite_for(node, &self.theme.sprites.text_input) {
            Some(slice) => out.push(PaintCommand::slice(rect, slice, self.scale)),
            None => out.push(PaintCommand::Rect {
                rect,
                color: paint.track,
            }),
        }
    }

    fn paint_focus(&self, node: &UiNode, rect: Rect, out: &mut Vec<PaintCommand>) {
        if node.state.focus_t > 0.01
            && self
                .sprite_for(node, &self.theme.sprites.text_input)
                .is_none()
        {
            out.push(PaintCommand::Border {
                rect,
                width: self.theme.focus_width * self.scale,
                color: self.theme.focus,
            });
        }
    }

    fn paint_number(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::NumberInput {
            label,
            value,
            min,
            max,
            decimals,
            ..
        } = &node.widget
        else {
            return;
        };
        let rect = entry.rect;
        let theme = &self.theme;
        let scale = self.scale;
        let padding = theme.padding * scale;
        let size = self.text_size(node, TextStyle::Body) * scale;
        let line = measure.measure_style("M", TextStyle::Body, size).y;
        let y = line_top(measure, rect, TextStyle::Body, size);
        let label = self.resolve_text(label);
        let parts = self.number_parts(rect, !label.is_empty());
        let room = parts.field.x - rect.x - padding;
        let label = crate::shorten_text(measure, label, TextStyle::Body, size, room);
        self.text(out, rect.x, y, &label, size, TextStyle::Body, paint.text);

        self.paint_text_box(node, parts.field, paint, out);
        let edit = self.number_edit.as_ref().filter(|edit| edit.id == node.id);
        let shown = match edit {
            Some(edit) => edit.line.text().to_owned(),
            None => crate::number::format_number(*value, *decimals),
        };
        let inner = parts.field.inset(Edges {
            left: padding,
            right: padding,
            top: 0.0,
            bottom: 0.0,
        });
        let x = inner.x - edit.map_or(0.0, |edit| edit.line.scroll());
        out.push(PaintCommand::PushClip(inner.intersection(entry.clip)));
        let selected = edit
            .and_then(|edit| edit.line.selection_x(measure, TextStyle::Body, size))
            .map(|(from, width)| Rect::new(x + from, y, width, line));
        let over = theme.text_selection.over_text;
        if let Some(selected) = selected.filter(|_| !over) {
            self.paint_selection(selected, out);
        }
        self.text(out, x, y, &shown, size, TextStyle::Body, paint.text);
        if let Some(selected) = selected.filter(|_| over) {
            self.paint_selection(selected, out);
        }
        if let Some(edit) = edit {
            let caret = edit.line.caret_x(measure, TextStyle::Body, size);
            let caret = Rect::new((x + caret).min(inner.right() - 1.0), y, 1.0, line);
            self.paint_caret(caret, out);
        }
        out.push(PaintCommand::PopClip);

        for (part, vertical, usable) in [
            (parts.less, false, *value > *min),
            (parts.more, true, *value < *max),
        ] {
            let over = node.state.hovered && self.last_pointer.is_some_and(|p| part.contains(p));
            let fill = if over && node.state.pressed {
                paint.button_active
            } else if over {
                paint.button_hover
            } else {
                paint.button
            };
            out.push(PaintCommand::Rect {
                rect: part,
                color: fill,
            });
            let color = if usable { paint.text } else { theme.disabled };
            // A minus, and a second bar across it for the plus.
            let (long, thin) = (9.0 * scale, 1.5 * scale);
            let center = part.center();
            let mut bar = |width: f32, height: f32| {
                out.push(PaintCommand::Rect {
                    rect: Rect::new(
                        center.x - width * 0.5,
                        center.y - height * 0.5,
                        width,
                        height,
                    ),
                    color,
                });
            };
            bar(long, thin);
            if vertical {
                bar(thin, long);
            }
        }
        let whole = Rect::new(
            parts.field.x,
            rect.y,
            rect.right() - parts.field.x,
            rect.height,
        );
        self.paint_focus(node, whole, out);
    }

    fn paint_area(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node,
            entry,
            measure,
            paint,
        } = at;
        let Widget::TextArea {
            text,
            placeholder,
            cursor,
            anchor,
            ..
        } = &node.widget
        else {
            return;
        };
        let theme = &self.theme;
        let size = self.text_size(node, TextStyle::Body) * self.scale;
        let inner = self.area_inner(entry.rect);
        self.paint_text_box(node, entry.rect, paint, out);
        out.push(PaintCommand::PushClip(inner.intersection(entry.clip)));
        if text.is_empty() && node.preedit.is_empty() {
            let color = paint.dim_text.lerp(paint.track, 0.45);
            let hint = measure.wrap_lines(
                self.resolve_text(placeholder),
                TextStyle::Body,
                size,
                inner.width,
            );
            for (index, line) in hint.iter().enumerate() {
                let y = inner.y + index as f32 * node.area.line_height;
                self.text(out, inner.x, y, line, size, TextStyle::Body, color);
            }
        }
        let focused = node.state.focus_t > 0.01;
        let over = theme.text_selection.over_text;
        let selected = (*cursor.min(anchor), *cursor.max(anchor));
        for row in self.area_rows(node, entry.rect) {
            let (start, end) = row.range;
            let mut marked = Vec::new();
            if focused && selected.0 <= end && selected.1 > start && selected.0 != selected.1 {
                let at = |index: usize| index.clamp(start, end) - start + row.lead;
                let (from, to) = (at(selected.0), at(selected.1));
                marked = measure.selection_spans(&row.text, TextStyle::Body, size, from, to);
                if selected.1 > end {
                    // The line break is selected too.
                    match marked.last_mut() {
                        Some((_, width)) => *width += size * 0.3,
                        None => marked.push((0.0, size * 0.3)),
                    }
                }
            }
            let height = node.area.line_height;
            let place = |(x, width)| Rect::new(inner.x + x, row.top, width, height);
            let marked: Vec<Rect> = marked.into_iter().map(place).collect();
            for marked in marked.iter().filter(|_| !over) {
                self.paint_selection(*marked, out);
            }
            self.text(
                out,
                inner.x,
                row.top,
                &row.text,
                size,
                TextStyle::Body,
                paint.text,
            );
            for marked in marked.iter().filter(|_| over) {
                self.paint_selection(*marked, out);
            }
        }
        if node.state.focus_t > 0.5
            && let Some(caret) = self.area_caret(node, entry.rect, measure)
        {
            if self.caret_visible(node.id) {
                self.paint_caret(caret, out);
            }
            self.paint_preedit(&node.preedit, caret, inner, size, paint, measure, out);
        }
        out.push(PaintCommand::PopClip);
        self.paint_focus(node, entry.rect, out);
    }

    /// What an input method is composing, from the caret `at` on and over the
    /// text after it. At the end of the field it moves back to be seen.
    #[allow(clippy::too_many_arguments)]
    fn paint_preedit(
        &self,
        text: &str,
        at: Rect,
        inner: Rect,
        size: f32,
        paint: &Paint,
        measure: &dyn TextMeasure,
        out: &mut Vec<PaintCommand>,
    ) {
        if text.is_empty() {
            return;
        }
        let width = measure.measure_style(text, TextStyle::Body, size).x;
        let x = at.x.min(inner.right() - width).max(inner.x);
        let mut place = Rect::new(x, at.y, width, at.height);
        out.push(PaintCommand::Rect {
            rect: place,
            color: paint.track,
        });
        self.text(out, x, at.y, text, size, TextStyle::Body, paint.accent);
        place.y = place.bottom() - self.scale;
        place.height = self.scale;
        out.push(PaintCommand::Rect {
            rect: place,
            color: paint.accent,
        });
    }
}

/// A small triangle: pointing down when `open`, right otherwise.
pub(crate) fn arrow(
    out: &mut Vec<PaintCommand>,
    center: Vec2,
    open: bool,
    scale: f32,
    color: Color,
) {
    let step = 1.0 * scale;
    for index in 0..5 {
        let along = (index as f32 - 2.5) * step;
        let half = (5.0 - index as f32) * scale * 0.9;
        let rect = if open {
            Rect::new(center.x - half, center.y + along, half * 2.0, step)
        } else {
            Rect::new(center.x + along, center.y - half, step, half * 2.0)
        };
        out.push(PaintCommand::Rect { rect, color });
    }
}
