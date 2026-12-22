//! What the UI looks like, as shapes for a renderer to draw in order.
use super::font::UiFont;
use super::tree::{Kind, Spec};
use quasar_components::ui::*;
use quasar_ui::{LayoutEntry, Rect, Ui, UiNode, Widget};

/// One thing to draw. Lengths are in pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum UiShape {
    /// A filled box.
    Box {
        rect: Rect,
        color: [f32; 4],
        radius: f32,
    },
    /// A line along the inside of a box's edge.
    Border {
        rect: Rect,
        color: [f32; 4],
        radius: f32,
        width: f32,
    },
    /// An image file of the asset folder.
    Picture {
        rect: Rect,
        image: String,
        tint: [f32; 4],
        /// Pixels of the image at each edge that are not stretched.
        slice: f32,
        /// How many pixels on the screen one of those is.
        scale: f32,
    },
    /// Text, from the top of `rect`.
    Text {
        rect: Rect,
        text: String,
        size: f32,
        color: [f32; 4],
        align: UiAlign,
        /// Goes on in the next line at the width of `rect`.
        wrap: bool,
    },
}

/// A shape and the part of the screen it may cover.
#[derive(Clone, Debug, PartialEq)]
pub struct UiShapeItem {
    pub shape: UiShape,
    pub clip: Rect,
}

/// All of the UI, back to front.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiDrawing {
    /// The size of the screen it was laid out for, in pixels.
    pub size: [u32; 2],
    pub font: UiFont,
    pub shapes: Vec<UiShapeItem>,
}

fn with_alpha(mut color: [f32; 4], alpha: f32) -> [f32; 4] {
    color[3] *= alpha;
    color
}

/// Between `color` and white (or black, for a negative `by`).
fn shade(color: [f32; 4], by: f32) -> [f32; 4] {
    let toward = if by > 0.0 { 1.0 } else { 0.0 };
    let mix = |c: f32| c + (toward - c) * by.abs();
    [mix(color[0]), mix(color[1]), mix(color[2]), color[3]]
}

const DISABLED: f32 = 0.4;

pub(super) struct Painter<'a> {
    pub ui: &'a Ui,
    pub measure: &'a super::font::Measure,
    pub scale: f32,
    pub focus_color: [f32; 4],
    /// Whether the focused control is marked.
    pub mark_focus: bool,
    pub shapes: Vec<UiShapeItem>,
    clip: Rect,
}

impl<'a> Painter<'a> {
    pub fn new(
        ui: &'a Ui,
        measure: &'a super::font::Measure,
        scale: f32,
        focus_color: [f32; 4],
        mark_focus: bool,
    ) -> Self {
        Self {
            ui,
            measure,
            scale,
            focus_color,
            mark_focus,
            shapes: Vec::new(),
            clip: Rect::ZERO,
        }
    }

    fn push(&mut self, shape: UiShape) {
        let color = match &shape {
            UiShape::Box { color, .. }
            | UiShape::Border { color, .. }
            | UiShape::Text { color, .. } => color,
            UiShape::Picture { tint, .. } => tint,
        };
        if color[3] > 0.0 && self.clip.width > 0.0 && self.clip.height > 0.0 {
            self.shapes.push(UiShapeItem {
                shape,
                clip: self.clip,
            });
        }
    }

    fn fill(&mut self, rect: Rect, color: [f32; 4], radius: f32) {
        self.push(UiShape::Box {
            rect,
            color,
            radius: radius * self.scale,
        });
    }

    fn picture(&mut self, rect: Rect, image: &str, tint: [f32; 4], slice: f32) {
        self.push(UiShape::Picture {
            rect,
            image: image.to_owned(),
            tint,
            slice,
            scale: self.scale,
        });
    }

    /// One line of text, in the middle of the height of `rect`.
    fn line(&mut self, rect: Rect, text: &str, size: f32, color: [f32; 4], align: UiAlign) {
        if text.is_empty() {
            return;
        }
        let height = size * self.scale * super::font::LINE_HEIGHT;
        self.push(UiShape::Text {
            rect: Rect::new(
                rect.x,
                rect.y + (rect.height - height) / 2.0,
                rect.width,
                height,
            ),
            text: text.to_owned(),
            size: size * self.scale,
            color,
            align,
            wrap: false,
        });
    }

    fn focus(&mut self, node: &UiNode, rect: Rect, radius: f32) {
        if self.mark_focus && node.state.focus_t > 0.5 {
            let out = 3.0 * self.scale;
            self.push(UiShape::Border {
                rect: Rect::new(
                    rect.x - out,
                    rect.y - out,
                    rect.width + out * 2.0,
                    rect.height + out * 2.0,
                ),
                color: self.focus_color,
                radius: radius * self.scale + out,
                width: 2.0 * self.scale,
            });
        }
    }

    pub fn paint(&mut self, spec: &Spec, node: &UiNode, entry: &LayoutEntry) {
        self.clip = entry.paint_clip;
        let rect = entry.rect;
        let state = node.state;
        let alpha = if node.enabled { 1.0 } else { DISABLED };
        let lit = |color: [f32; 4]| {
            let by = match (node.enabled, state.pressed, state.hovered) {
                (true, true, _) => -0.2,
                (true, _, true) => 0.14,
                _ => 0.0,
            };
            with_alpha(shade(color, by), alpha)
        };
        let s = self.scale;
        match &spec.kind {
            Kind::Panel(p) => {
                if p.image.is_empty() {
                    self.fill(rect, p.color, p.radius);
                } else {
                    self.picture(rect, &p.image, p.color, p.slice);
                }
                if p.border > 0.0 {
                    self.push(UiShape::Border {
                        rect,
                        color: p.border_color,
                        radius: p.radius * s,
                        width: p.border * s,
                    });
                }
            }
            Kind::Label(l) => {
                let text = |rect, color| UiShape::Text {
                    rect,
                    text: l.text.clone(),
                    size: l.size * s,
                    color,
                    align: l.align,
                    wrap: l.wrap,
                };
                if l.shadow {
                    let by = (l.size * s / 14.0).max(1.0);
                    self.push(text(
                        rect.translated(quasar_ui::Vec2::new(by, by)),
                        [0.0, 0.0, 0.0, l.color[3] * 0.7],
                    ));
                }
                self.push(text(rect, l.color));
            }
            Kind::Button(b) => {
                if b.image.is_empty() {
                    self.fill(rect, lit(b.color), b.radius);
                } else {
                    self.picture(rect, &b.image, lit(b.color), b.slice);
                }
                let color = with_alpha(b.text_color, alpha);
                self.line(rect, &b.text, b.size, color, UiAlign::Center);
                self.focus(node, rect, b.radius);
            }
            Kind::Picture(p) => {
                if p.image.is_empty() {
                    self.fill(rect, p.tint, 0.0);
                } else {
                    self.picture(rect, &p.image, p.tint, p.slice);
                }
            }
            Kind::Bar(b) => {
                self.fill(rect, b.back_color, b.radius);
                let full = Rect::new(rect.x, rect.y, rect.width * b.fraction(), rect.height);
                if full.width >= 1.0 {
                    // The full part keeps the bar's rounded corners.
                    let clip = self.clip;
                    self.clip = clip.intersection(full);
                    self.fill(rect, b.color, b.radius);
                    self.clip = clip;
                }
            }
            Kind::Slider(v) => {
                let (track, knob) = (6.0 * s, rect.height.min(20.0 * s));
                let line = Rect::new(
                    rect.x,
                    rect.y + (rect.height - track) / 2.0,
                    rect.width,
                    track,
                );
                self.fill(line, with_alpha(v.back_color, alpha), 3.0);
                let range = v.max - v.min;
                let part = if range > 0.0 {
                    ((v.value - v.min) / range).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let x = rect.x + (rect.width - knob).max(0.0) * part;
                let until = Rect::new(rect.x, line.y, x + knob / 2.0 - rect.x, track);
                self.fill(until, with_alpha(v.color, alpha), 3.0);
                let knob = Rect::new(x, rect.y + (rect.height - knob) / 2.0, knob, knob);
                self.fill(knob, lit([0.92, 0.94, 0.97, 1.0]), knob.width / 2.0 / s);
                self.focus(node, rect, 6.0);
            }
            Kind::Toggle(t) => {
                let height = t.size * 1.2 * s;
                let track = Rect::new(
                    rect.x,
                    rect.y + (rect.height - height) / 2.0,
                    height * 1.8,
                    height,
                );
                let color = if t.on { t.color } else { t.back_color };
                self.fill(track, lit(color), t.size * 0.6);
                let inset = 3.0 * s;
                let knob = height - inset * 2.0;
                let x = if t.on {
                    track.right() - inset - knob
                } else {
                    track.x + inset
                };
                let white = with_alpha([1.0, 1.0, 1.0, 1.0], alpha);
                self.fill(
                    Rect::new(x, track.y + inset, knob, knob),
                    white,
                    knob / 2.0 / s,
                );
                let left = track.width + t.size * 0.6 * s;
                self.line(
                    Rect::new(rect.x + left, rect.y, rect.width - left, rect.height),
                    &t.text,
                    t.size,
                    with_alpha(t.text_color, alpha),
                    UiAlign::Start,
                );
                self.focus(node, rect, 6.0);
            }
            Kind::TextBox(t) => self.text_box(t, node, rect, alpha),
            Kind::Choice(c) => {
                self.fill(rect, lit(c.color), 6.0);
                let pad = c.size * 0.6 * s;
                let color = with_alpha(c.text_color, alpha);
                if let Some(text) = c.options.get(c.chosen as usize) {
                    let clip = self.clip;
                    let inner =
                        Rect::new(rect.x + pad, rect.y, rect.width - pad * 3.0, rect.height);
                    self.clip = clip.intersection(inner);
                    self.line(inner, text, c.size, color, UiAlign::Start);
                    self.clip = clip;
                }
                let arrow = Rect::new(rect.x, rect.y, rect.width - pad, rect.height);
                self.line(arrow, "▾", c.size, color, UiAlign::End);
                self.focus(node, rect, 6.0);
            }
        }
    }

    fn text_box(&mut self, t: &UiTextBox, node: &UiNode, rect: Rect, alpha: f32) {
        self.fill(rect, with_alpha(t.back_color, alpha), 6.0);
        let focused = node.state.focus_t > 0.5;
        self.push(UiShape::Border {
            rect,
            color: if focused {
                self.focus_color
            } else {
                with_alpha(
                    t.text_color,
                    if node.state.hovered { 0.45 } else { 0.25 } * alpha,
                )
            },
            radius: 6.0 * self.scale,
            width: if focused { 2.0 } else { 1.0 } * self.scale,
        });
        let pad = super::TEXT_BOX_PADDING * self.scale;
        let clip = self.clip;
        let inner = Rect::new(rect.x + pad, rect.y, rect.width - pad * 2.0, rect.height);
        self.clip = clip.intersection(inner);
        let Widget::TextInput {
            text,
            cursor,
            anchor,
            ..
        } = &node.widget
        else {
            return;
        };
        let shown = super::tree::shown_text(text, t.password);
        let line = Rect::new(inner.x - node.text_scroll, rect.y, 1.0, rect.height);
        let preedit = !node.preedit.is_empty();
        if text.is_empty() && !preedit {
            let color = with_alpha(t.text_color, 0.45 * alpha);
            self.line(inner, &t.hint, t.size, color, UiAlign::Start);
        }
        let size = t.size * self.scale;
        let at = |i: usize| self.measure.caret(&shown, size, i);
        let (from, to) = (at(*anchor.min(cursor)), at(*anchor.max(cursor)));
        let caret = at(*cursor);
        let tall = size * 1.3;
        let top = rect.y + (rect.height - tall) / 2.0;
        if focused && to > from {
            self.fill(
                Rect::new(line.x + from, top, to - from, tall),
                [0.3, 0.55, 1.0, 0.5],
                0.0,
            );
        }
        self.line(
            line,
            &shown,
            t.size,
            with_alpha(t.text_color, alpha),
            UiAlign::Start,
        );
        if focused {
            let x = line.x + caret;
            // Text still being composed (an input method) is underlined.
            let color = self.focus_color;
            self.line(
                Rect::new(x, rect.y, 1.0, rect.height),
                &node.preedit,
                t.size,
                color,
                UiAlign::Start,
            );
            if !preedit && self.ui.caret_visible(node.id) {
                self.fill(
                    Rect::new(x, top, (1.5 * self.scale).max(1.0), tall),
                    t.text_color,
                    0.0,
                );
            }
        }
        self.clip = clip;
    }

    /// The open list of a [`UiChoice`], in front of everything.
    pub fn choices(&mut self, spec: &Spec, node: &UiNode, pointer: Option<quasar_ui::Vec2>) {
        let Kind::Choice(c) = &spec.kind else {
            return;
        };
        let rows: Vec<Rect> = (0..c.options.len())
            .map_while(|i| self.ui.select_option_rect(node.id, i))
            .collect();
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
            return;
        };
        let pad = 4.0 * self.scale;
        let list = Rect::new(
            first.x,
            first.y - pad,
            first.width,
            last.bottom() - first.y + pad * 2.0,
        );
        self.clip = self.ui.viewport();
        self.fill(list, [c.color[0], c.color[1], c.color[2], 1.0], 6.0);
        self.push(UiShape::Border {
            rect: list,
            color: with_alpha(c.text_color, 0.3),
            radius: 6.0 * self.scale,
            width: self.scale.max(1.0),
        });
        for (i, (row, text)) in rows.iter().zip(&c.options).enumerate() {
            let under = pointer.is_some_and(|p| row.contains(p));
            let chosen = i == c.chosen as usize;
            if under || chosen {
                let inset = Rect::new(row.x + pad, row.y, row.width - pad * 2.0, row.height);
                let color = with_alpha(c.text_color, if under { 0.22 } else { 0.1 });
                self.fill(inset, color, 4.0);
            }
            let left = c.size * 0.6 * self.scale;
            self.line(
                Rect::new(row.x + left, row.y, row.width - left * 2.0, row.height),
                text,
                c.size.min(super::ROW_HEIGHT * 0.7),
                c.text_color,
                UiAlign::Start,
            );
        }
    }
}
