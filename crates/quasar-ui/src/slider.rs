//! How a slider looks and takes keys: [`SliderOptions`].
use crate::{NodeId, Rect, TextMeasure, TextStyle, Ui, UiError, UiNode, UiResult, Vec2, Widget};

/// When Left and Right change a focused slider.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SliderKeys {
    /// Whenever it is focused.
    #[default]
    Always,
    /// Only while it is edited. Enter or Space ([`crate::UiInput::activate`])
    /// starts and ends that. Before and after, the arrows move the focus as
    /// for any other widget. Moving the focus away ends it too.
    WhileEditing {
        /// A click or Tab on the slider starts it as well.
        on_focus: bool,
    },
}

/// Options for one [`Widget::Slider`] ([`Ui::set_slider`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SliderOptions {
    /// Shows only the label, in the middle, instead of the label on the left
    /// and the value on the right. The game words it: give it a new text
    /// with [`Ui::set_text`] when the value changes.
    pub centered: bool,
    pub keys: SliderKeys,
    /// How far a key press moves the value. Without it: one `step` of the
    /// slider, which a drag snaps to, or a twentieth of the way.
    pub key_step: Option<f32>,
}

impl Ui {
    /// Changes how a slider shows its text and takes keys.
    pub fn set_slider(&mut self, id: NodeId, options: SliderOptions) -> UiResult<()> {
        let node = self.node_mut(id)?;
        let bad = options.key_step.is_some_and(|s| !s.is_finite() || s <= 0.0);
        if bad || !matches!(node.widget, Widget::Slider { .. }) {
            return Err(UiError::InvalidValue);
        }
        node.slider = options;
        Ok(())
    }

    /// The slider that the arrow keys change now, of those with
    /// [`SliderKeys::WhileEditing`].
    pub fn slider_editing(&self) -> Option<NodeId> {
        self.slider_editing
            .filter(|id| self.focus == Some(*id) && self.waits_for_editing(*id))
    }

    /// Starts or ends editing the focused slider. Without one that has
    /// [`SliderKeys::WhileEditing`] it does nothing.
    pub fn set_slider_editing(&mut self, editing: bool) {
        self.slider_editing = self
            .focus
            .filter(|id| editing && self.waits_for_editing(*id));
    }

    pub(crate) fn waits_for_editing(&self, id: NodeId) -> bool {
        self.nodes.get(&id).is_some_and(|node| {
            matches!(node.widget, Widget::Slider { .. })
                && matches!(node.slider.keys, SliderKeys::WhileEditing { .. })
        })
    }

    /// After a click or Tab has moved the focus to `id`, `fresh` if it was
    /// elsewhere. Returns whether that selected its text.
    pub(crate) fn focused_directly(&mut self, id: NodeId, fresh: bool) -> bool {
        if let Some(node) = self.nodes.get(&id)
            && matches!(node.widget, Widget::Slider { .. })
            && node.slider.keys == (SliderKeys::WhileEditing { on_focus: true })
        {
            self.slider_editing = Some(id);
        }
        let time = self.time;
        if let Some(node) = self
            .nodes
            .get_mut(&id)
            .filter(|n| fresh && n.select_on_focus)
            && let Widget::TextInput {
                text,
                cursor,
                anchor,
                ..
            } = &mut node.widget
        {
            (*anchor, *cursor) = (0, text.chars().count());
            node.caret_epoch = time;
            return true;
        }
        false
    }

    /// The size of the handle of a slider with pictures, in `rect`.
    pub(crate) fn slider_handle(&self, rect: Rect) -> Vec2 {
        let size = self.theme.sprites.slider_handle_size;
        let height = if size.x > 0.0 && size.y > 0.0 {
            size.y * self.scale
        } else {
            rect.height
        };
        let width = if size.x > 0.0 { size.x } else { 8.0 };
        Vec2::new(width * self.scale, height)
    }

    /// How far along the slider a pointer at `x` is, from 0 to 1.
    pub(crate) fn slider_fraction_at(&self, node: &UiNode, rect: Rect, x: f32) -> f32 {
        // A picture's middle is what follows the pointer.
        let pictures = node.sprites.is_some() || !self.theme.sprites.slider_track.is_empty();
        let edge = if pictures {
            self.slider_handle(rect).x * 0.5
        } else {
            0.0
        };
        ((x - rect.x - edge) / (rect.width - edge * 2.0).max(1.0)).clamp(0.0, 1.0)
    }

    /// Room for a slider's label on the left of its value.
    pub(crate) fn slider_label_room(
        &self,
        measure: &dyn TextMeasure,
        inner: Rect,
        value: &str,
        small: f32,
    ) -> Rect {
        let taken = measure.measure_style(value, TextStyle::Small, small).x + small * 0.5;
        Rect::new(
            inner.x,
            inner.y,
            (inner.width - taken).max(0.0),
            inner.height,
        )
    }
}
