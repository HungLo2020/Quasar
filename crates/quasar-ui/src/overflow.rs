//! Text of a widget that is too long for it: [`TextOverflow`].
use crate::{NodeId, Rect, TextMeasure, TextStyle, Ui, UiNode, UiResult, Widget};
use std::borrow::Cow;

/// How far a sliding text has moved to the left, from the seconds since the
/// UI started and how much of the text doesn't fit. Both lengths are in
/// logical units.
pub type SlideOffset = fn(seconds: f64, overflow: f32) -> f32;

/// What happens to the text of a button, tab, checkbox or slider that is too
/// long for its widget ([`Ui::set_text_overflow`]). `margin` is the room kept
/// free beside the text, in logical units. Text that fits stays as it is.
#[derive(Clone, Copy, Debug, Default)]
pub enum TextOverflow {
    /// It goes on over the edge.
    #[default]
    Keep,
    /// It is cut and ends in "…".
    Shorten { margin: f32 },
    /// It slides inside the widget, so that all of it can be read.
    Slide { margin: f32, offset: SlideOffset },
}

impl TextOverflow {
    /// Slides with [`slide_back_and_forth`].
    pub const fn slide(margin: f32) -> Self {
        let offset = slide_back_and_forth;
        Self::Slide { margin, offset }
    }

    fn margin(self) -> f32 {
        match self {
            Self::Keep => 0.0,
            Self::Shorten { margin } | Self::Slide { margin, .. } => margin,
        }
    }
}

/// From the start of the text to its end and back, slower at both. It takes
/// at least three seconds, and longer the more text there is.
pub fn slide_back_and_forth(seconds: f64, overflow: f32) -> f32 {
    let period = (f64::from(overflow) * 0.1).max(3.0);
    let turn = (seconds / period).fract() * std::f64::consts::TAU;
    overflow * (0.5 - 0.5 * turn.cos()) as f32
}

/// A text as it is painted.
pub(crate) struct Fitted<'a> {
    pub text: Cow<'a, str>,
    pub x: f32,
    /// What it must be cut off at.
    pub clip: Option<Rect>,
}

impl<'a> Fitted<'a> {
    pub fn plain(text: &'a str, x: f32) -> Self {
        let text = Cow::Borrowed(text);
        Self {
            text,
            x,
            clip: None,
        }
    }
}

impl Ui {
    /// What a button, tab, checkbox or slider does with text that is too
    /// long for it. Other widgets ignore it.
    pub fn set_text_overflow(&mut self, id: NodeId, overflow: TextOverflow) -> UiResult<()> {
        self.node_mut(id)?.text_overflow = overflow;
        Ok(())
    }

    /// Where a text of a widget goes: at `x`, or as [`TextOverflow`] says
    /// when it is wider than `room` without the margin. The margin counts on
    /// both sides if the text is `centered`, else only at the end.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fit_text<'a>(
        &self,
        node: &UiNode,
        measure: &dyn TextMeasure,
        text: &'a str,
        (style, size): (TextStyle, f32),
        x: f32,
        room: Rect,
        centered: bool,
    ) -> Fitted<'a> {
        let plain = Fitted::plain(text, x);
        if matches!(node.text_overflow, TextOverflow::Keep) {
            return plain;
        }
        let margin = node.text_overflow.margin().max(0.0) * self.scale;
        let before = if centered { margin } else { 0.0 };
        let room = Rect::new(
            room.x + before,
            room.y,
            (room.width - before - margin).max(0.0),
            room.height,
        );
        let width = measure.measure_style(text, style, size).x;
        // Half a unit of slack, as for shortened labels.
        if width <= room.width + 0.5 {
            return plain;
        }
        match node.text_overflow {
            TextOverflow::Keep => plain,
            TextOverflow::Shorten { .. } => {
                let text = crate::shorten_text(measure, text, style, size, room.width);
                let left = room.width - measure.measure_style(&text, style, size).x;
                let x = room.x + if centered { left.max(0.0) * 0.5 } else { 0.0 };
                Fitted {
                    text: Cow::Owned(text),
                    x,
                    clip: None,
                }
            }
            TextOverflow::Slide { offset, .. } => {
                let moved = offset(self.time, (width - room.width) / self.scale);
                let moved = if moved.is_finite() { moved } else { 0.0 };
                Fitted {
                    text: Cow::Borrowed(text),
                    x: room.x - moved * self.scale,
                    clip: Some(room),
                }
            }
        }
    }

    /// [`Self::fit_text`] for a text in the middle of `rect`.
    pub(crate) fn fit_centered<'a>(
        &self,
        node: &UiNode,
        measure: &dyn TextMeasure,
        text: &'a str,
        (style, size): (TextStyle, f32),
        rect: Rect,
    ) -> Fitted<'a> {
        let width = measure.measure_style(text, style, size).x;
        let x = rect.x + (rect.width - width).max(0.0) * 0.5;
        self.fit_text(node, measure, text, (style, size), x, rect, true)
    }

    /// Whether a text slides now, for [`Ui::next_change`].
    pub(crate) fn text_slides(&self, measure: &dyn TextMeasure) -> bool {
        self.painted_nodes().any(|painted| {
            let node = painted.node;
            matches!(node.text_overflow, TextOverflow::Slide { .. })
                && matches!(
                    node.widget,
                    Widget::Button { .. }
                        | Widget::Tabs { .. }
                        | Widget::Checkbox { .. }
                        | Widget::Slider { .. }
                )
                && {
                    let mut commands = Vec::new();
                    self.paint_widget(node, painted.entry, measure, &mut commands);
                    let clip =
                        |c: &crate::PaintCommand| matches!(c, crate::PaintCommand::PushClip(_));
                    commands.iter().any(clip)
                }
        })
    }
}
