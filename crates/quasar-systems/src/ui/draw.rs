//! What the UI looks like, as shapes for a renderer to draw in order.
use super::font::UiFont;
use super::tree::{Kind, Shown, Spec};
use quasar_components::ui::*;
use quasar_ui::{PaintMatrix, PaintedNode, Rect, TextMeasure, Ui, UiNode, Vec2, Widget};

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
        /// The part of it to show, in its pixels: left, top, width and
        /// height. All zero is all of it.
        area: [f32; 4],
        /// Whether pixels are blended.
        smooth: bool,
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

/// A shape and how it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct UiShapeItem {
    pub shape: UiShape,
    /// The part of the screen it may cover.
    pub clip: Rect,
    /// Turns and scales the shape, but not its clip.
    pub matrix: Option<PaintMatrix>,
    pub mask: Option<UiMask>,
    pub blend: UiBlend,
}

/// An image file whose alpha hides a shape ([`UiEffect::mask`]).
#[derive(Clone, Debug, PartialEq)]
pub struct UiMask {
    pub image: String,
    /// The part of it, as in [`UiShape::Picture`].
    pub area: [f32; 4],
    /// What it covers. Nothing shows outside.
    pub rect: Rect,
    /// Turns and scales `rect`.
    pub matrix: Option<PaintMatrix>,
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
    /// Items that are not drawn in their slot.
    pub held: Option<super::HeldStack>,
    pub shapes: Vec<UiShapeItem>,
    /// What is being painted: a node, or something in front of all of them.
    at: Option<PaintedNode<'a>>,
    mask: Option<UiMask>,
    blend: UiBlend,
    /// The part of it that shows.
    clip: Option<Rect>,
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
            held: None,
            shapes: Vec::new(),
            at: None,
            mask: None,
            blend: UiBlend::Alpha,
            clip: None,
        }
    }

    fn push(&mut self, shape: UiShape) {
        let color = match &shape {
            UiShape::Box { color, .. }
            | UiShape::Border { color, .. }
            | UiShape::Text { color, .. } => color,
            UiShape::Picture { tint, .. } => tint,
        };
        let clip = match (&self.at, self.clip) {
            (Some(node), None) => node.clip(),
            (Some(node), Some(part)) => node.clip_to(part),
            (None, _) => self.ui.viewport(),
        };
        if color[3] > 0.0 && clip.width > 0.0 && clip.height > 0.0 {
            self.shapes.push(UiShapeItem {
                shape,
                clip,
                matrix: self.at.as_ref().and_then(|node| node.matrix),
                mask: self.mask.clone(),
                blend: self.blend,
            });
        }
    }

    /// What comes next is in front of all nodes.
    pub fn in_front(&mut self) {
        (self.at, self.mask, self.blend) = (None, None, UiBlend::Alpha);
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
            area: [0.0; 4],
            smooth: true,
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
        let height = self.measure.measure(text, size * self.scale).y;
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
            let blend = std::mem::take(&mut self.blend);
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
            self.blend = blend;
        }
    }

    pub fn paint(
        &mut self,
        spec: &Spec,
        painted: PaintedNode<'a>,
        mask: Option<UiMask>,
        blend: UiBlend,
    ) {
        let (node, rect) = (painted.node, painted.entry.rect);
        (self.at, self.mask, self.blend) = (Some(painted), mask, blend);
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
                    let size = l.size * s;
                    let unit = self.measure.unit(&l.text, size);
                    let by = unit.unwrap_or((size / 14.0).max(1.0));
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
                    self.push(UiShape::Picture {
                        rect,
                        image: p.image.clone(),
                        area: p.area,
                        smooth: p.smooth,
                        tint: p.tint,
                        slice: p.slice,
                        scale: s,
                    });
                }
            }
            Kind::Slot(v) => {
                self.fill(rect, lit(v.color), v.radius);
                if v.selected {
                    self.push(UiShape::Border {
                        rect,
                        color: v.select_color,
                        radius: v.radius * s,
                        width: 3.0 * s,
                    });
                }
                let held = self.held.filter(|h| v.at == Some(h.from));
                let count = v.count - held.map_or(0, |h| h.count.min(v.count));
                if count > 0 {
                    self.items(v, rect, count, alpha);
                }
                self.focus(node, rect, v.radius);
            }
            Kind::Bar(b) => {
                self.fill(rect, b.back_color, b.radius);
                let full = Rect::new(rect.x, rect.y, rect.width * b.fraction(), rect.height);
                if full.width >= 1.0 {
                    // The full part keeps the bar's rounded corners.
                    self.clip = Some(full);
                    self.fill(rect, b.color, b.radius);
                    self.clip = None;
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
                let color = match self.ui.slider_editing() == Some(node.id) {
                    true => v.color,
                    false => [0.92, 0.94, 0.97, 1.0],
                };
                self.fill(knob, lit(color), knob.width / 2.0 / s);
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
                    let inner =
                        Rect::new(rect.x + pad, rect.y, rect.width - pad * 3.0, rect.height);
                    self.clip = Some(inner);
                    self.line(inner, text, c.size, color, UiAlign::Start);
                    self.clip = None;
                }
                let arrow = Rect::new(rect.x, rect.y, rect.width - pad, rect.height);
                self.line(arrow, "▾", c.size, color, UiAlign::End);
                self.focus(node, rect, 6.0);
            }
        }
    }

    /// What is in a slot, or picked up from one.
    fn items(&mut self, slot: &Shown, rect: Rect, count: u32, alpha: f32) {
        let inset = rect.width.min(rect.height) * 0.12;
        let inner = Rect::new(
            rect.x + inset,
            rect.y + inset,
            rect.width - inset * 2.0,
            rect.height - inset * 2.0,
        );
        let points = rect.height / self.scale;
        let white = [1.0, 1.0, 1.0, alpha];
        if slot.image.is_empty() {
            self.line(inner, &slot.letters, points * 0.3, white, UiAlign::Center);
        } else {
            // As large as fits in the slot, in its own shape.
            let shape = slot.area[2] / slot.area[3];
            let shape = if shape.is_finite() && shape > 0.0 {
                shape
            } else {
                1.0
            };
            let width = inner.width.min(inner.height * shape);
            let height = width / shape;
            self.push(UiShape::Picture {
                rect: Rect::new(
                    inner.x + (inner.width - width) / 2.0,
                    inner.y + (inner.height - height) / 2.0,
                    width,
                    height,
                ),
                image: slot.image.clone(),
                area: slot.area,
                smooth: slot.smooth,
                tint: white,
                slice: 0.0,
                scale: self.scale,
            });
        }
        if count > 1 {
            let size = points * 0.28;
            let tall = size * 1.3 * self.scale;
            let corner = Rect::new(
                rect.x,
                rect.bottom() - tall - inset * 0.3,
                rect.width - inset * 0.7,
                tall,
            );
            let text = count.to_string();
            let unit = self.measure.unit(&text, size * self.scale);
            let by = unit.unwrap_or(self.scale.max(1.0));
            let shadow = corner.translated(Vec2::new(by, by));
            self.line(
                shadow,
                &text,
                size,
                [0.0, 0.0, 0.0, 0.8 * alpha],
                UiAlign::End,
            );
            self.line(corner, &text, size, white, UiAlign::End);
        }
    }

    /// The bar of a panel that scrolls, over what is in it.
    pub fn scroll_bar(
        &mut self,
        panel: &UiPanel,
        bar: &quasar_ui::ShownScrollBar,
        painted: PaintedNode<'a>,
        mask: Option<UiMask>,
        blend: UiBlend,
    ) {
        (self.at, self.mask, self.blend) = (Some(painted), mask, blend);
        let color = shade(
            panel.scroll_bar_color,
            if bar.is_active { 0.14 } else { 0.0 },
        );
        self.fill(bar.thumb, color, panel.scroll_bar / 2.0);
    }

    /// Items that were picked up, in front of everything.
    pub fn held(&mut self, slot: &Shown, rect: Rect, count: u32) {
        self.items(slot, rect, count, 1.0);
    }

    /// A tip beside `beside`, moved so that all of it is on the screen.
    pub fn tip(&mut self, tip: &UiTip, beside: Rect) {
        const WIDTH: f32 = 340.0;
        let s = self.scale;
        let screen = self.ui.viewport();
        let pad = 10.0 * s;
        let widest = (WIDTH * s).min(screen.width - pad * 2.0);
        let parts = [
            (&tip.title, 18.0, [1.0, 1.0, 1.0, 1.0]),
            (&tip.text, 15.0, [0.78, 0.8, 0.85, 1.0]),
        ];
        let sizes = parts.map(|(text, size, _)| {
            if text.is_empty() {
                return Vec2::ZERO;
            }
            let style = quasar_ui::TextStyle::Body;
            self.measure.measure_wrapped(text, style, size * s, widest)
        });
        let between = if sizes.iter().all(|z| z.y > 0.0) {
            3.0 * s
        } else {
            0.0
        };
        let width = sizes[0].x.max(sizes[1].x) + pad * 2.0;
        let height = sizes[0].y + sizes[1].y + between + pad * 2.0;
        if height <= pad * 2.0 {
            return;
        }
        // On the right of it, or else on the left.
        let place = quasar_ui::TooltipPlacement::Right { gap: 0.0 };
        let rect = place.place(Vec2::ZERO, beside, Vec2::new(width, height), screen, s);
        let (x, y) = (rect.x, rect.y);
        self.fill(rect, [0.05, 0.06, 0.08, 0.96], 6.0);
        self.push(UiShape::Border {
            rect,
            color: [1.0, 1.0, 1.0, 0.25],
            radius: 6.0 * s,
            width: s.max(1.0),
        });
        let mut top = y + pad;
        for ((text, size, color), z) in parts.into_iter().zip(sizes) {
            if z.y > 0.0 {
                self.push(UiShape::Text {
                    rect: Rect::new(x + pad, top, width - pad * 2.0, z.y),
                    text: text.clone(),
                    size: size * s,
                    color,
                    align: UiAlign::Start,
                    wrap: true,
                });
                top += z.y + between;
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
        let inner = Rect::new(rect.x + pad, rect.y, rect.width - pad * 2.0, rect.height);
        let Widget::TextInput {
            text,
            cursor,
            anchor,
            ..
        } = &node.widget
        else {
            return;
        };
        self.clip = Some(inner);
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
        self.clip = None;
    }

    /// The open list of a [`UiChoice`], in front of everything.
    pub fn choices(&mut self, spec: &Spec, node: &UiNode, pointer: Option<quasar_ui::Vec2>) {
        let Kind::Choice(c) = &spec.kind else {
            return;
        };
        // Those in view.
        let rows: Vec<(usize, Rect)> = (0..c.options.len())
            .filter_map(|i| Some((i, self.ui.select_option_rect(node.id, i)?)))
            .collect();
        let (Some((_, first)), Some((_, last))) = (rows.first(), rows.last()) else {
            return;
        };
        let pad = 4.0 * self.scale;
        let list = Rect::new(
            first.x,
            first.y - pad,
            first.width,
            last.bottom() - first.y + pad * 2.0,
        );
        self.fill(list, [c.color[0], c.color[1], c.color[2], 1.0], 6.0);
        self.push(UiShape::Border {
            rect: list,
            color: with_alpha(c.text_color, 0.3),
            radius: 6.0 * self.scale,
            width: self.scale.max(1.0),
        });
        for (i, row) in rows {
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
                &c.options[i],
                c.size.min(super::ROW_HEIGHT * 0.7),
                c.text_color,
                UiAlign::Start,
            );
        }
    }
}
