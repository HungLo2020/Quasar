//! Renderer-neutral paint list.
//!
//! [`Ui::paint`] turns the laid-out tree into an ordered list of
//! [`PaintCommand`]s: filled rectangles, outlines, sprites, nine-slice
//! sprites, text runs, clip pushes and pops, and slots for content the game
//! draws itself (custom nodes, virtual-list rows, drag previews). Widget
//! visuals stay in Quasar while the game picks the backend: a game with its
//! own GUI renderer draws the list with its own font and sprites, and the
//! optional `render2d` [`crate::UiRenderer`] is just another consumer of the
//! same list.
//!
//! Positions and sizes are physical units, like [`crate::LayoutEntry`].
//! Text runs are placed with the [`TextMeasure`] passed to `paint`, which
//! should be the measure the game draws with and the one given to
//! [`Ui::update`]. A text run's `position` is the top-left of its line box
//! and `size` its font size.
use crate::math::{Rect, Vec2};
use crate::overflow::Fitted;
use crate::paint_scope::{Blend, PaintMatrix, PaintScopes};
use crate::pointer::DragPayload;
use crate::sprite::{SpriteSlice, SpriteStyle};
use crate::theme::{Color, TextStyle};
use crate::widget::{Gradient, LayoutEntry, NodeId, Paint, RichKind, TextLook, WidgetState};
use crate::{TextMeasure, Ui, UiNode};

/// One drawing step. Draw in list order.
#[derive(Clone, Debug, PartialEq)]
pub enum PaintCommand {
    /// A filled rectangle.
    Rect {
        rect: Rect,
        color: Color,
    },
    /// A filled rectangle with a colour per corner.
    Gradient {
        rect: Rect,
        gradient: Gradient,
    },
    /// A rectangle outline `width` units thick, drawn inside `rect` as four
    /// bars: top, bottom, left, right.
    Border {
        rect: Rect,
        width: f32,
        color: Color,
    },
    /// A textured rectangle. `source` is in the texture's units (`None`:
    /// the whole texture). `image` is the game's texture id.
    Sprite {
        image: u64,
        rect: Rect,
        source: Option<Rect>,
        tint: Color,
    },
    /// A nine-slice sprite; [`crate::nine_slice`] cuts it into sprites with
    /// borders at `slice.insets * scale`. Its `source` is always given: a
    /// slice of a whole texture is painted as a [`PaintCommand::Sprite`].
    NineSlice {
        rect: Rect,
        slice: SpriteSlice,
        scale: f32,
    },
    /// A single line of text.
    Text {
        text: String,
        position: Vec2,
        size: f32,
        style: TextStyle,
        color: Color,
        look: TextLook,
    },
    /// Restrict drawing to `rect` until the matching [`PaintCommand::PopClip`].
    /// The rectangle is already intersected with its parents' clips.
    PushClip(Rect),
    PopClip,
    /// Everything until the matching [`PaintCommand::PopTransform`] is
    /// painted where the matrix puts it, and then where the transforms around
    /// it do. Clips are not: their rectangles are on the screen already.
    PushTransform(PaintMatrix),
    PopTransform,
    /// Everything until the matching [`PaintCommand::PopMask`] shows through
    /// a picture over `rect`: its alpha scales theirs, and nothing shows
    /// outside. In a mask within a mask only the inner one counts.
    PushMask {
        image: u64,
        rect: Rect,
        source: Option<Rect>,
    },
    PopMask,
    /// How everything until the matching [`PaintCommand::PopBlend`] combines
    /// with what is under it. The innermost one counts, and without any it is
    /// [`Blend::Alpha`].
    PushBlend(Blend),
    PopBlend,
    /// A [`crate::Widget::Custom`] node: the game draws its content here.
    Custom {
        id: NodeId,
        kind: u64,
        rect: Rect,
        state: WidgetState,
        focused: bool,
        enabled: bool,
    },
    /// One visible row of a [`crate::Widget::VirtualList`] for the game to fill.
    ListRow {
        id: NodeId,
        index: usize,
        rect: Rect,
        selected: bool,
        hovered: bool,
    },
    /// Where a text field's text and caret are, for a game drawing its
    /// own text: sent after the field's built-in text, selection and caret, inside the
    /// field's clip. Renderers that draw the built-in commands can ignore
    /// it.
    TextField {
        id: NodeId,
        /// The text area (the field minus its padding).
        inner: Rect,
        /// Horizontal scroll: the text starts at `inner.x - scroll`.
        scroll: f32,
        /// Where the text's first glyph is drawn.
        text_origin: Vec2,
        /// Cursor and selection anchor, in characters.
        cursor: usize,
        anchor: usize,
        /// The caret rectangle (x already scrolled), whether the field is
        /// focused or not.
        caret: Rect,
        /// The field is focused and the caret is in the visible half of
        /// its blink (always, without [`crate::Ui::set_caret_blink`]).
        caret_visible: bool,
        /// Seconds since the last edit or caret move, to drive a blink of
        /// the game's own.
        caret_age: f64,
    },
    /// The dragged payload under the pointer, drawn last.
    DragPreview {
        payload: DragPayload,
        rect: Rect,
    },
}

impl PaintCommand {
    /// `slice` over `rect`: a nine-slice, or one sprite when it shows a
    /// whole texture of unknown size.
    pub(crate) fn slice(rect: Rect, slice: SpriteSlice, scale: f32) -> Self {
        match slice.source {
            Some(_) => Self::NineSlice { rect, slice, scale },
            None => Self::Sprite {
                image: slice.image,
                rect,
                source: None,
                tint: slice.tint,
            },
        }
    }
}

/// Something that consumes paint commands one at a time.
pub trait PaintSink {
    fn command(&mut self, command: PaintCommand);
}

impl PaintSink for Vec<PaintCommand> {
    fn command(&mut self, command: PaintCommand) {
        self.push(command);
    }
}

impl Ui {
    /// Appends the paint list for the current layout to `out`.
    ///
    /// Each laid-out node is wrapped in a clip push and pop (its own
    /// rectangle within its parent's clip, or only the parent's clip with
    /// [`Ui::set_paint_overflow`]); overlays (the
    /// active tooltip and the drag preview) come last, unclipped.
    pub fn paint(&self, measure: &dyn TextMeasure, out: &mut Vec<PaintCommand>) {
        let grid = self.on_grid(measure);
        let measure: &dyn TextMeasure = match &grid {
            Some(grid) => grid,
            None => measure,
        };
        let bars = self.scroll_bars();
        let mut scopes = PaintScopes::default();
        for (index, entry) in self.layout.iter().enumerate() {
            for (_, bar) in bars.iter().filter(|(last, _)| last + 1 == index) {
                scopes.paint_bar(self, bar, out);
            }
            let Some(node) = self.nodes.get(&entry.id).filter(|node| node.visible) else {
                continue;
            };
            let place = scopes.enter(self, node, entry, &mut |command| out.push(command));
            if !place.shows() {
                continue;
            }
            let entry = &place.entry(entry);
            let blend = node.blend();
            out.push(PaintCommand::PushClip(place.clip()));
            if let Some(blend) = blend {
                out.push(PaintCommand::PushBlend(blend));
            }
            let first = out.len();
            self.paint_style_background(node, entry, out);
            self.paint_widget(node, entry, measure, out);
            self.paint_style_border(node, entry, out);
            place.place_clips(&mut out[first..]);
            if blend.is_some() {
                out.push(PaintCommand::PopBlend);
            }
            out.push(PaintCommand::PopClip);
        }
        for (_, bar) in bars
            .iter()
            .filter(|(last, _)| last + 1 == self.layout.len())
        {
            scopes.paint_bar(self, bar, out);
        }
        scopes.close_all(&mut |command| out.push(command));
        self.paint_overlays(measure, out);
    }

    /// The part of some selected text.
    pub(crate) fn paint_selection(&self, rect: Rect, out: &mut Vec<PaintCommand>) {
        let (color, blend) = self.theme.selection_look();
        blended_rect(out, rect, color, blend);
    }

    pub(crate) fn paint_caret(&self, rect: Rect, out: &mut Vec<PaintCommand>) {
        let (color, blend) = self.theme.caret_look();
        blended_rect(out, rect, color, blend);
    }

    /// The paint list as a new vector.
    pub fn paint_list(&self, measure: &dyn TextMeasure) -> Vec<PaintCommand> {
        let mut out = Vec::new();
        self.paint(measure, &mut out);
        out
    }

    /// Sends the paint list, in order, to a game-side consumer such as its
    /// own GUI renderer.
    pub fn paint_into(&self, measure: &dyn TextMeasure, sink: &mut dyn PaintSink) {
        for command in self.paint_list(measure) {
            sink.command(command);
        }
    }

    /// The node's [`crate::NodeStyle`] background, beneath the widget.
    pub(crate) fn paint_style_background(
        &self,
        node: &UiNode,
        entry: &LayoutEntry,
        out: &mut Vec<PaintCommand>,
    ) {
        let Some(style) = &node.style else {
            return;
        };
        let radius = style.radius * self.scale;
        if let Some(color) = style.background {
            fill_rounded(out, entry.rect, color, radius);
        }
        let gradient = style.gradient.filter(|g| !g.is_transparent());
        if let Some(gradient) = gradient {
            if radius <= 0.0 {
                out.push(PaintCommand::Gradient {
                    rect: entry.rect,
                    gradient,
                });
                return;
            }
            for rect in crate::rounded_rect_spans(entry.rect, radius) {
                let gradient = gradient.part(entry.rect, rect);
                out.push(PaintCommand::Gradient { rect, gradient });
            }
        }
    }

    /// The node's [`crate::NodeStyle`] border, over the widget.
    pub(crate) fn paint_style_border(
        &self,
        node: &UiNode,
        entry: &LayoutEntry,
        out: &mut Vec<PaintCommand>,
    ) {
        if let Some(style) = &node.style
            && let Some(border) = style.border
            && border.color.a > 0
        {
            for span in crate::rounded_border_spans(
                entry.rect,
                style.radius * self.scale,
                border.width * self.scale,
            ) {
                out.push(PaintCommand::Rect {
                    rect: span,
                    color: border.color,
                });
            }
        }
    }

    /// The sprite for a node: its own style, else the theme's for the
    /// widget kind.
    pub(crate) fn sprite_for(
        &self,
        node: &UiNode,
        theme_style: &SpriteStyle,
    ) -> Option<SpriteSlice> {
        let style = node.sprites.as_ref().unwrap_or(theme_style);
        style.for_state(
            node.enabled,
            node.state.pressed,
            node.state.hovered,
            node.state.focus_t > 0.5,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn text(
        &self,
        out: &mut Vec<PaintCommand>,
        x: f32,
        y: f32,
        text: &str,
        size: f32,
        style: TextStyle,
        color: Color,
    ) {
        self.text_look(out, x, y, text, size, style, color, TextLook::PLAIN);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn text_look(
        &self,
        out: &mut Vec<PaintCommand>,
        x: f32,
        y: f32,
        text: &str,
        size: f32,
        style: TextStyle,
        color: Color,
        look: TextLook,
    ) {
        if text.is_empty() || size <= 0.0 {
            return;
        }
        let position = match self.pixel_grid {
            Some(grid) => Vec2::new(
                crate::interact::snap(x, self.viewport.x, grid as f32),
                crate::interact::snap(y, self.viewport.y, grid as f32),
            ),
            None => Vec2::new(x, y),
        };
        out.push(PaintCommand::Text {
            text: text.to_owned(),
            position,
            size,
            style,
            color,
            look,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn centered_text(
        &self,
        out: &mut Vec<PaintCommand>,
        measure: &dyn TextMeasure,
        rect: Rect,
        text: &str,
        size: f32,
        style: TextStyle,
        color: Color,
    ) {
        let width = measure.measure_style(text, style, size).x;
        self.text(
            out,
            rect.x + (rect.width - width).max(0.0) * 0.5,
            line_top(measure, rect, style, size),
            text,
            size,
            style,
            color,
        );
    }

    pub(crate) fn fitted(
        &self,
        out: &mut Vec<PaintCommand>,
        entry: &LayoutEntry,
        fitted: &Fitted<'_>,
        y: f32,
        (style, size): (TextStyle, f32),
        color: Color,
    ) {
        if let Some(clip) = fitted.clip {
            out.push(PaintCommand::PushClip(clip.intersection(entry.clip)));
        }
        self.text(out, fitted.x, y, &fitted.text, size, style, color);
        if fitted.clip.is_some() {
            out.push(PaintCommand::PopClip);
        }
    }

    /// The filled part of a progress bar. Without a total (`max` 0) it is a
    /// quarter of the bar, going to and fro every two seconds.
    pub(crate) fn progress_fill(&self, rect: Rect, value: f32, max: f32) -> Rect {
        if max > 0.0 {
            let width = rect.width * (value / max).clamp(0.0, 1.0);
            return Rect::new(rect.x, rect.y, width, rect.height);
        }
        let there = 1.0 - (self.time % 2.0 - 1.0).abs() as f32;
        let width = rect.width * 0.25;
        let x = rect.x + (rect.width - width) * there;
        Rect::new(x, rect.y, width, rect.height)
    }

    pub(crate) fn select_sprite(&self, node: &UiNode) -> Option<SpriteSlice> {
        let sprites = &self.theme.sprites;
        let style = if sprites.select.is_empty() {
            &sprites.button
        } else {
            &sprites.select
        };
        self.sprite_for(node, style)
    }

    /// A button's background, also behind a select and a binding.
    pub(crate) fn paint_button_box(
        &self,
        out: &mut Vec<PaintCommand>,
        node: &UiNode,
        rect: Rect,
        paint: &Paint,
        sprite: Option<SpriteSlice>,
    ) {
        if let Some(slice) = sprite {
            out.push(PaintCommand::slice(rect, slice, self.scale));
            return;
        }
        let fill = if node.state.pressed {
            paint.button_active
        } else if node.state.hovered || node.state.focus_t > 0.5 {
            paint.button_hover
        } else {
            paint.button
        };
        fill_rounded(out, rect, fill, paint.radius * self.scale);
    }

    /// The tooltip and the drag preview.
    pub(crate) fn paint_overlays(&self, measure: &dyn TextMeasure, out: &mut Vec<PaintCommand>) {
        self.paint_tooltip(measure, out);
        self.paint_select_dropdown(measure, out);
    }

    fn paint_tooltip(&self, measure: &dyn TextMeasure, out: &mut Vec<PaintCommand>) {
        if self.select_open.is_some() {
            return;
        }
        if let Some(tooltip) = self.active_tooltip.as_ref().filter(|t| !t.is_own) {
            let scale = self.scale;
            let theme = &self.theme;
            match theme.sprites.tooltip.for_state(true, false, false, false) {
                Some(slice) => out.push(PaintCommand::slice(tooltip.rect, slice, scale)),
                None => {
                    let (background, border) = crate::pointer::tooltip_colors(theme);
                    out.push(PaintCommand::Rect {
                        rect: tooltip.rect,
                        color: background,
                    });
                    out.push(PaintCommand::Border {
                        rect: tooltip.rect,
                        width: theme.border_width * scale,
                        color: border,
                    });
                }
            }
            let size = theme.size(TextStyle::Body) * scale;
            let layout = crate::widget::layout_rich(
                &tooltip.content,
                |text| self.resolve_text(text).to_owned(),
                |run, look| measure.measure_look(run, TextStyle::Body, look, size).x,
                &crate::widget::RichRoom::new(measure, TextStyle::Body, size, scale, tooltip.wrap),
            );
            let padding = theme.padding * scale;
            let paint = Paint::new(theme, None, None, true);
            for item in &layout.items {
                let (x, y) = (
                    tooltip.rect.x + padding + item.x,
                    tooltip.rect.y + padding + item.y,
                );
                match &item.kind {
                    RichKind::Text(run, color, look) => {
                        let color = color.unwrap_or(theme.text);
                        self.text_look(out, x, y, run, size, TextStyle::Body, color, *look);
                    }
                    RichKind::Key(label) => {
                        let cap = Rect::new(x, y, item.width, item.height);
                        key_cap(out, cap, &paint, scale);
                        self.centered_text(
                            out,
                            measure,
                            cap,
                            label,
                            size,
                            TextStyle::Body,
                            theme.text,
                        );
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
        if let Some(drag) = &self.drag {
            let size = self
                .layout
                .iter()
                .find(|entry| entry.id == drag.source)
                .map_or(Vec2::new(16.0, 16.0) * self.scale, |entry| {
                    Vec2::new(entry.rect.width, entry.rect.height)
                });
            out.push(PaintCommand::DragPreview {
                payload: drag.payload,
                rect: Rect::new(
                    drag.pointer.x - size.x * 0.5,
                    drag.pointer.y - size.y * 0.5,
                    size.x,
                    size.y,
                ),
            });
        }
    }
}

fn blended_rect(out: &mut Vec<PaintCommand>, rect: Rect, color: Color, blend: Blend) {
    if blend == Blend::Alpha {
        out.push(PaintCommand::Rect { rect, color });
        return;
    }
    out.push(PaintCommand::PushBlend(blend));
    out.push(PaintCommand::Rect { rect, color });
    out.push(PaintCommand::PopBlend);
}

impl UiNode {
    /// How its own painting blends, when not the usual way.
    pub(crate) fn blend(&self) -> Option<Blend> {
        let blend = self.style.as_ref()?.blend;
        (blend != Blend::Alpha).then_some(blend)
    }
}

/// Where a line of text begins to stand in the middle of `rect`'s height.
pub(crate) fn line_top(measure: &dyn TextMeasure, rect: Rect, style: TextStyle, size: f32) -> f32 {
    let line = measure.measure_style("M", style, size).y;
    rect.y + (rect.height - line).max(0.0) * 0.5
}

/// Fills `rect` with rounded corners of `radius` (square at 0).
pub(crate) fn fill_rounded(out: &mut Vec<PaintCommand>, rect: Rect, color: Color, radius: f32) {
    if color.a == 0 {
        return;
    }
    if radius <= 0.0 {
        out.push(PaintCommand::Rect { rect, color });
        return;
    }
    for span in crate::rounded_rect_spans(rect, radius) {
        out.push(PaintCommand::Rect { rect: span, color });
    }
}

/// A key-cap box: track fill with a thin outline in the text colour.
pub(crate) fn key_cap(out: &mut Vec<PaintCommand>, cap: Rect, paint: &Paint, scale: f32) {
    let radius = (3.0 * scale).min(cap.height * 0.5);
    fill_rounded(out, cap, paint.track, radius);
    let outline = paint.dim_text.with_alpha(paint.dim_text.a.min(200));
    for span in crate::rounded_border_spans(cap, radius, scale.max(1.0)) {
        out.push(PaintCommand::Rect {
            rect: span,
            color: outline,
        });
    }
}

/// Slider values are shown with enough precision for their step so small
/// values (for example mouse sensitivity) do not collapse to `0.00`.
pub(crate) fn format_slider_value(value: f32, step: f32) -> String {
    let step = step.abs();
    let decimals = if !step.is_finite() || step <= 0.0 {
        2
    } else if step >= 1.0 {
        0
    } else {
        let mut decimals = 0;
        let mut scaled = step;
        while decimals < 6 && (scaled - scaled.round()).abs() > 1e-5 * scaled.abs().max(1.0) {
            scaled *= 10.0;
            decimals += 1;
        }
        decimals
    };
    format!("{value:.decimals$}")
}
