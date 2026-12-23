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
use crate::math::{Edges, Rect, Vec2};
use crate::overflow::Fitted;
use crate::paint_scope::{Blend, PaintMatrix, PaintScopes};
use crate::pointer::DragPayload;
use crate::sprite::{SpriteSlice, SpriteStyle};
use crate::theme::{Color, TextStyle};
use crate::widget::{
    Gradient, LayoutEntry, NodeId, Paint, RichKind, TextLook, Widget, WidgetState,
};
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
    /// A [`Widget::Custom`] node: the game draws its content here.
    Custom {
        id: NodeId,
        kind: u64,
        rect: Rect,
        state: WidgetState,
        focused: bool,
        enabled: bool,
    },
    /// One visible row of a [`Widget::VirtualList`] for the game to fill.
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
    fn sprite_for(&self, node: &UiNode, theme_style: &SpriteStyle) -> Option<SpriteSlice> {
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
    fn text_look(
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
    fn centered_text(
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
            rect.y + (rect.height - size).max(0.0) * 0.5,
            text,
            size,
            style,
            color,
        );
    }

    fn fitted(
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

    /// The widget's own visuals (between the style background and border).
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

    pub(crate) fn paint_widget(
        &self,
        node: &UiNode,
        entry: &LayoutEntry,
        measure: &dyn TextMeasure,
        out: &mut Vec<PaintCommand>,
    ) {
        let theme = &self.theme;
        let sprites = &theme.sprites;
        let scale = self.scale;
        let font = self.text_size(node, TextStyle::Body) * scale;
        let small = self.text_size(node, TextStyle::Small) * scale;
        let heading = self.text_size(node, TextStyle::Heading) * scale;
        let padding = theme.padding * scale;
        let paint = Paint::new(theme, node.colors.as_ref(), node.style.as_ref());
        let rect = entry.rect;
        let nine = |out: &mut Vec<PaintCommand>, rect: Rect, slice: SpriteSlice| {
            out.push(PaintCommand::slice(rect, slice, scale));
        };
        let focus = |out: &mut Vec<PaintCommand>, color: Color| {
            out.push(PaintCommand::Border {
                rect,
                width: theme.focus_width * scale,
                color,
            });
        };
        match &node.widget {
            Widget::Panel { .. } => {
                if let Some(slice) = self.sprite_for(node, &sprites.panel)
                    && (node.sprites.is_some() || node.style.is_none())
                {
                    nine(out, rect, slice);
                } else if node.style.is_none() {
                    let color = if node.modal {
                        theme.panel
                    } else {
                        theme.panel_alt
                    };
                    out.push(PaintCommand::Rect { rect, color });
                    if node.modal && theme.modal_outline {
                        focus(out, theme.focus);
                    }
                }
            }
            Widget::Label {
                text, style, wrap, ..
            } => {
                let size = match style {
                    TextStyle::Heading => heading,
                    TextStyle::Body => font,
                    TextStyle::Small | TextStyle::Dim => small,
                };
                let text = self.resolve_text(text);
                let rect = self.paint_label_icon(out, node, rect, text, paint.color(*style));
                let line_height = measure.measure_style("M", *style, size).y;
                // Beside an icon and in cut text the last line is as high as
                // the others; else only its letters count.
                let mut last = match node.icon {
                    Some(_) => line_height,
                    None => size,
                };
                let lines = match wrap {
                    crate::LabelWrap::None => text.split('\n').map(str::to_owned).collect(),
                    crate::LabelWrap::Word => {
                        measure.wrap_lines(text, *style, size, rect.width + 0.5)
                    }
                    crate::LabelWrap::Shorten { lines } => {
                        last = line_height;
                        crate::shorten_lines(measure, text, *style, size, rect.width, *lines)
                    }
                };
                let total = line_height * lines.len().saturating_sub(1) as f32 + last;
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
            Widget::Button { text, .. } => {
                let sprite = self.sprite_for(node, &sprites.button);
                if let Some(slice) = sprite {
                    nine(out, rect, slice);
                } else {
                    let fill = if node.state.pressed {
                        paint.button_active
                    } else if node.state.hovered || node.state.focus_t > 0.5 {
                        paint.button_hover
                    } else {
                        paint.button
                    };
                    fill_rounded(out, rect, fill, paint.radius * scale);
                }
                let text = self.resolve_text(text);
                let color = if node.enabled || paint.text.a == 0 {
                    paint.text
                } else {
                    theme.disabled
                };
                let mut text_rect = rect;
                if node.icon.is_some() {
                    let line = measure.measure_style(text, TextStyle::Body, font);
                    // Text that is cut or slides leaves the icon in the button.
                    let width = match node.text_overflow {
                        crate::TextOverflow::Keep => line.x,
                        _ => line
                            .x
                            .min((rect.width - self.icon_room(node, text).x).max(0.0)),
                    };
                    text_rect = self.paint_button_icon(out, node, rect, text, width, color);
                    // Centre the whole line beside the icon, not only its
                    // font size.
                    text_rect.y -= (line.y - font).max(0.0) * 0.5;
                }
                let look = (TextStyle::Body, font);
                let fitted = self.fit_centered(node, measure, text, look, text_rect);
                let y = text_rect.y + (text_rect.height - font).max(0.0) * 0.5;
                self.fitted(out, entry, &fitted, y, look, color);
                if sprite.is_none() && node.state.focus_t > 0.01 {
                    focus(
                        out,
                        theme.focus.with_alpha((255.0 * node.state.focus_t) as u8),
                    );
                }
            }
            Widget::Slider {
                label,
                value,
                min,
                max,
                step,
                ..
            } => {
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
                    nine(out, rect, slice);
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
                        Some(slice) => nine(out, handle_rect, slice),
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
                    let color = if node.enabled || paint.text.a == 0 {
                        paint.text
                    } else {
                        theme.disabled
                    };
                    let fitted = self.fit_centered(node, measure, label, look, rect);
                    let y = rect.y + (rect.height - font).max(0.0) * 0.5;
                    self.fitted(out, entry, &fitted, y, look, color);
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
                    focus(out, theme.focus);
                }
            }
            Widget::Checkbox { label, checked, .. } => {
                let box_size = (entry.rect.height - 4.0 * scale).max(8.0);
                let box_rect =
                    Rect::new(entry.rect.x, entry.rect.y + 2.0 * scale, box_size, box_size);
                let checked_sprite = if *checked {
                    self.sprite_for(node, &sprites.checkbox_checked)
                        .filter(|_| node.sprites.is_none())
                } else {
                    None
                };
                let sprite = checked_sprite.or_else(|| self.sprite_for(node, &sprites.checkbox));
                if let Some(slice) = sprite {
                    nine(out, box_rect, slice);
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
                    if *checked {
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
                let look = (TextStyle::Body, font);
                let x = box_rect.x + box_rect.width + 6.0 * scale;
                let room = Rect::new(x, rect.y, (rect.right() - x).max(0.0), rect.height);
                let label = self.resolve_text(label);
                self.fitted(
                    out,
                    entry,
                    &self.fit_text(node, measure, label, look, x, room, false),
                    rect.y + (rect.height - font).max(0.0) * 0.5,
                    look,
                    paint.text,
                );
                if sprite.is_none() && node.state.focus_t > 0.01 {
                    focus(out, theme.focus);
                }
            }
            Widget::Select {
                label,
                options,
                selected,
                ..
            } => {
                let sprite = self.select_sprite(node);
                self.paint_button_box(out, node, rect, &paint, sprite);
                self.text(
                    out,
                    rect.x + padding,
                    rect.y + padding,
                    self.resolve_text(label),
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
                    let text = self.resolve_text(option);
                    self.text(
                        out,
                        rect.x + rect.width
                            - measure.measure_style(text, TextStyle::Body, font).x
                            - padding
                            - chevron,
                        rect.y + padding,
                        text,
                        font,
                        TextStyle::Body,
                        paint.accent,
                    );
                }
                if sprite.is_none() && node.state.focus_t > 0.01 {
                    focus(out, theme.focus);
                }
            }
            Widget::Tabs { tabs, selected, .. } => {
                let width = rect.width / tabs.len().max(1) as f32;
                for (index, tab) in tabs.iter().enumerate() {
                    let tab_rect =
                        Rect::new(rect.x + index as f32 * width, rect.y, width, rect.height);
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
                        tab_rect.y + (tab_rect.height - font).max(0.0) * 0.5,
                        look,
                        if index == *selected {
                            paint.accent
                        } else {
                            paint.dim_text
                        },
                    );
                }
                if node.state.focus_t > 0.01 {
                    focus(out, theme.focus);
                }
            }
            Widget::TextInput {
                text,
                placeholder,
                cursor,
                anchor,
                password,
                ..
            } => {
                let sprite = self.sprite_for(node, &sprites.text_input);
                match sprite {
                    Some(slice) => nine(out, rect, slice),
                    None => out.push(PaintCommand::Rect {
                        rect,
                        color: paint.track,
                    }),
                }
                let value = if text.is_empty() {
                    self.resolve_text(placeholder).to_owned()
                } else if *password {
                    "*".repeat(text.chars().count())
                } else {
                    text.clone()
                };
                let color = if text.is_empty() {
                    // Placeholders sit between dim text and the field, so
                    // they never read as a typed value.
                    paint.dim_text.lerp(paint.track, 0.45)
                } else {
                    paint.text
                };
                let scroll = if text.is_empty() {
                    0.0
                } else {
                    node.text_scroll
                };
                let inner = Rect::new(
                    rect.x + padding,
                    rect.y + padding * 0.5,
                    (rect.width - padding * 2.0).max(0.0),
                    (rect.height - padding).max(0.0),
                );
                let origin = Vec2::new(
                    rect.x + padding - scroll,
                    rect.y + (rect.height - font).max(0.0) * 0.5,
                );
                let shown = if text.is_empty() { "" } else { value.as_str() };
                let count = shown.chars().count();
                let x_of = |index: usize| {
                    measure
                        .caret_x(shown, TextStyle::Body, font, index)
                        .unwrap_or_else(|| {
                            let prefix: String = shown.chars().take(index).collect();
                            measure.measure_style(&prefix, TextStyle::Body, font).x
                        })
                };
                let cursor_index = (*cursor).min(count);
                let anchor_index = (*anchor).min(count);
                let selected =
                    (cursor_index != anchor_index && node.state.focus_t > 0.01).then(|| {
                        let from = x_of(cursor_index.min(anchor_index));
                        let to = x_of(cursor_index.max(anchor_index));
                        Rect::new(origin.x + from, inner.y, to - from, inner.height)
                    });
                let over = theme.text_selection.over_text;
                out.push(PaintCommand::PushClip(inner.intersection(entry.clip)));
                if let Some(selected) = selected.filter(|_| !over) {
                    self.paint_selection(selected, out);
                }
                self.text(
                    out,
                    origin.x,
                    origin.y,
                    &value,
                    font,
                    TextStyle::Body,
                    color,
                );
                if let Some(selected) = selected.filter(|_| over) {
                    self.paint_selection(selected, out);
                }
                let caret_offset = x_of(cursor_index);
                let caret = Rect::new(origin.x + caret_offset, inner.y, 1.0, inner.height);
                let caret_visible = node.state.focus_t > 0.5 && self.caret_visible(node.id);
                if caret_visible {
                    self.paint_caret(caret, out);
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
                    focus(out, theme.focus);
                }
            }
            Widget::NumberInput { label, .. } => {
                self.paint_number(node, entry, label, &paint, measure, out)
            }
            Widget::TextArea { .. } => self.paint_area(node, entry, &paint, measure, out),
            Widget::Section { title, open, .. } => {
                let sprite = self.sprite_for(node, &sprites.button);
                match sprite {
                    Some(slice) => nine(out, rect, slice),
                    None if node.state.hovered || node.state.focus_t > 0.5 => {
                        fill_rounded(out, rect, paint.button_hover, paint.radius * scale)
                    }
                    None => {}
                }
                let center = Vec2::new(rect.x + padding + 4.0 * scale, rect.center().y);
                arrow(out, center, *open, scale, paint.dim_text);
                let color = if node.enabled {
                    paint.text
                } else {
                    theme.disabled
                };
                let line = measure.measure_style("M", TextStyle::Body, font).y;
                let x = center.x + 4.0 * scale + padding;
                self.text(
                    out,
                    x,
                    rect.y + (rect.height - line).max(0.0) * 0.5,
                    &crate::shorten_text(
                        measure,
                        self.resolve_text(title),
                        TextStyle::Body,
                        font,
                        rect.right() - x,
                    ),
                    font,
                    TextStyle::Body,
                    color,
                );
                if sprite.is_none() && node.state.focus_t > 0.01 {
                    focus(out, theme.focus);
                }
            }
            Widget::Progress { label, value, max } => {
                let fill_rect = self.progress_fill(rect, *value, *max);
                match self.sprite_for(node, &sprites.progress_track) {
                    Some(slice) => nine(out, rect, slice),
                    None => out.push(PaintCommand::Rect {
                        rect,
                        color: paint.track,
                    }),
                }
                match sprites
                    .progress_fill
                    .for_state(node.enabled, false, false, false)
                {
                    Some(slice) if fill_rect.width > 0.0 => nine(out, fill_rect, slice),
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
            Widget::Image {
                image,
                source,
                tint,
                ..
            } => {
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
            Widget::List {
                items,
                selected,
                scroll,
                ..
            } => {
                match self.sprite_for(node, &sprites.list) {
                    Some(slice) => nine(out, rect, slice),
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
                        row_rect.y + (row - font).max(0.0) * 0.5,
                        &shown,
                        font,
                        TextStyle::Body,
                        paint.text,
                    );
                }
                self.paint_list_drop(out, node, rect, *scroll);
                if node.state.focus_t > 0.01 {
                    focus(out, theme.focus);
                }
            }
            Widget::Binding { label, value, .. } => {
                let sprite = self.select_sprite(node);
                self.paint_button_box(out, node, rect, &paint, sprite);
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
                    rect.x + rect.width
                        - measure.measure_style(value, TextStyle::Body, font).x
                        - padding,
                    rect.y + padding,
                    value,
                    font,
                    TextStyle::Body,
                    paint.accent,
                );
                if sprite.is_none() && node.state.focus_t > 0.01 {
                    focus(out, theme.focus);
                }
            }
            Widget::RichText { style, wrap, .. } => {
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
                            key_cap(out, cap, &paint, scale);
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
            Widget::Spacer => {}
            Widget::Custom { kind, .. } => {
                if let Some(sprites) = &node.sprites
                    && let Some(slice) = sprites.for_state(
                        node.enabled,
                        node.state.pressed,
                        node.state.hovered,
                        node.state.focus_t > 0.5,
                    )
                {
                    nine(out, rect, slice);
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
                    focus(out, theme.focus);
                }
            }
            Widget::VirtualList {
                row_height,
                selected,
                ..
            } => {
                match self.sprite_for(node, &sprites.list) {
                    Some(slice) => nine(out, rect, slice),
                    None => out.push(PaintCommand::Rect {
                        rect,
                        color: theme.panel,
                    }),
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
                    focus(out, theme.focus);
                }
            }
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

    fn paint_number(
        &self,
        node: &UiNode,
        entry: &LayoutEntry,
        label: &crate::UiText,
        paint: &Paint,
        measure: &dyn TextMeasure,
        out: &mut Vec<PaintCommand>,
    ) {
        let Widget::NumberInput {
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
        let y = rect.y + (rect.height - line).max(0.0) * 0.5;
        let label = self.resolve_text(label);
        let parts = self.number_parts(rect, !label.is_empty());
        let color = if node.enabled {
            paint.text
        } else {
            theme.disabled
        };
        let room = parts.field.x - rect.x - padding;
        let label = crate::shorten_text(measure, label, TextStyle::Body, size, room);
        self.text(out, rect.x, y, &label, size, TextStyle::Body, color);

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
        self.text(out, x, y, &shown, size, TextStyle::Body, color);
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
            let color = if usable && node.enabled {
                paint.text
            } else {
                theme.disabled
            };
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

    fn paint_area(
        &self,
        node: &UiNode,
        entry: &LayoutEntry,
        paint: &Paint,
        measure: &dyn TextMeasure,
        out: &mut Vec<PaintCommand>,
    ) {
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
        if text.is_empty() {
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
        let color = if node.enabled {
            paint.text
        } else {
            theme.disabled
        };
        for row in self.area_rows(node, entry.rect) {
            let (start, end) = row.range;
            let mut marked = None;
            if focused && selected.0 <= end && selected.1 > start && selected.0 != selected.1 {
                let x_of = |index: usize| {
                    let at = index.clamp(start, end) - start;
                    crate::line::line_caret_x(measure, row.text, TextStyle::Body, size, at)
                };
                let from = x_of(selected.0);
                let mut to = x_of(selected.1);
                if selected.1 > end {
                    // The line break is selected too.
                    to += size * 0.3;
                }
                let height = node.area.line_height;
                marked = Some(Rect::new(inner.x + from, row.top, to - from, height));
            }
            if let Some(marked) = marked.filter(|_| !over) {
                self.paint_selection(marked, out);
            }
            self.text(
                out,
                inner.x,
                row.top,
                row.text,
                size,
                TextStyle::Body,
                color,
            );
            if let Some(marked) = marked.filter(|_| over) {
                self.paint_selection(marked, out);
            }
        }
        if node.state.focus_t > 0.5
            && let Some(caret) = self.area_caret(node, entry.rect, measure)
        {
            if self.caret_visible(node.id) {
                self.paint_caret(caret, out);
            }
            if !node.preedit.is_empty() {
                // What an input method is composing, over the text after it.
                let width = measure
                    .measure_style(&node.preedit, TextStyle::Body, size)
                    .x;
                let mut place = Rect::new(caret.x, caret.y, width, caret.height);
                out.push(PaintCommand::Rect {
                    rect: place,
                    color: paint.track,
                });
                self.text(
                    out,
                    place.x,
                    place.y,
                    &node.preedit,
                    size,
                    TextStyle::Body,
                    paint.accent,
                );
                place.y = place.bottom() - self.scale;
                place.height = self.scale;
                out.push(PaintCommand::Rect {
                    rect: place,
                    color: paint.accent,
                });
            }
        }
        out.push(PaintCommand::PopClip);
        self.paint_focus(node, entry.rect, out);
    }

    /// Whether the node paints any sprite background (its own or the
    /// theme's for its kind).
    #[cfg(feature = "text-render2d")]
    pub(crate) fn node_uses_sprites(&self, node: &UiNode) -> bool {
        if node.sprites.is_some() {
            return true;
        }
        let sprites = &self.theme.sprites;
        match &node.widget {
            Widget::Panel { .. } => !sprites.panel.is_empty(),
            Widget::Button { .. } => !sprites.button.is_empty(),
            Widget::Select { .. } | Widget::Binding { .. } => {
                !sprites.select.is_empty() || !sprites.button.is_empty()
            }
            Widget::TextInput { .. } | Widget::TextArea { .. } | Widget::NumberInput { .. } => {
                !sprites.text_input.is_empty()
            }
            Widget::Slider { .. } => !sprites.slider_track.is_empty(),
            Widget::Checkbox { .. } => {
                !sprites.checkbox.is_empty() || !sprites.checkbox_checked.is_empty()
            }
            Widget::Progress { .. } => {
                !sprites.progress_track.is_empty() || !sprites.progress_fill.is_empty()
            }
            Widget::List { .. } | Widget::VirtualList { .. } => !sprites.list.is_empty(),
            _ => false,
        }
    }

    fn select_sprite(&self, node: &UiNode) -> Option<SpriteSlice> {
        let sprites = &self.theme.sprites;
        let style = if sprites.select.is_empty() {
            &sprites.button
        } else {
            &sprites.select
        };
        self.sprite_for(node, style)
    }

    fn paint_button_box(
        &self,
        out: &mut Vec<PaintCommand>,
        node: &UiNode,
        rect: Rect,
        paint: &Paint,
        sprite: Option<SpriteSlice>,
    ) {
        let _ = node;
        match sprite {
            Some(slice) => out.push(PaintCommand::slice(rect, slice, self.scale)),
            None => fill_rounded(out, rect, paint.button, paint.radius * self.scale),
        }
    }

    /// The tooltip and the drag preview.
    pub(crate) fn paint_overlays(&self, measure: &dyn TextMeasure, out: &mut Vec<PaintCommand>) {
        self.paint_tooltip(measure, out);
        self.paint_select_dropdown(measure, out);
    }

    /// The open [`Widget::Select`] option list, over everything else.
    fn paint_select_dropdown(&self, measure: &dyn TextMeasure, out: &mut Vec<PaintCommand>) {
        let Some((id, rect, row)) = self.select_dropdown() else {
            return;
        };
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        let Widget::Select {
            options, selected, ..
        } = &node.widget
        else {
            return;
        };
        let theme = &self.theme;
        let scale = self.scale;
        let font = self.text_size(node, TextStyle::Body) * scale;
        let padding = theme.padding * scale;
        let pad = 4.0 * scale;
        out.push(PaintCommand::PushClip(self.viewport));
        // A soft shadow, the list, its border.
        out.push(PaintCommand::Rect {
            rect: Rect::new(
                rect.x + 2.0 * scale,
                rect.y + 3.0 * scale,
                rect.width,
                rect.height,
            ),
            color: Color::rgba(0, 0, 0, 70),
        });
        out.push(PaintCommand::Rect {
            rect,
            color: theme.panel_alt,
        });
        out.push(PaintCommand::Border {
            rect,
            width: theme.border_width.max(1.0) * scale,
            color: theme.button_hover,
        });
        let hover = self.last_pointer.filter(|p| rect.contains(*p));
        let paint = Paint::new(theme, None, None);
        let _ = measure;
        for (index, option) in options.iter().enumerate() {
            let row_rect = Rect::new(
                rect.x + pad,
                rect.y + pad + index as f32 * row,
                rect.width - pad * 2.0,
                row,
            );
            let hovered = hover.is_some_and(|p| p.y >= row_rect.y && p.y < row_rect.y + row);
            if hovered || index == *selected {
                out.push(PaintCommand::Rect {
                    rect: row_rect,
                    color: if hovered {
                        theme.selection
                    } else {
                        theme.button_hover
                    },
                });
            }
            self.text(
                out,
                row_rect.x + padding,
                row_rect.y + (row - font).max(0.0) * 0.5,
                self.resolve_text(option),
                font,
                TextStyle::Body,
                if index == *selected {
                    paint.accent
                } else {
                    paint.text
                },
            );
        }
        out.push(PaintCommand::PopClip);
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
            let paint = Paint::new(theme, None, None);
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

/// A small triangle: pointing down when `open`, right otherwise.
fn arrow(out: &mut Vec<PaintCommand>, center: Vec2, open: bool, scale: f32, color: Color) {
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
