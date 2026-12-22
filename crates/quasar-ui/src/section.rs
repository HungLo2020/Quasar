//! [`Widget::Section`]: a heading that opens and closes the panel under it.
use crate::Widget;
use crate::{LayoutItem, Length, NodeId, Ui, UiError, UiEvent, UiFrame, UiResult, UiText, UiValue};

impl Ui {
    /// Adds a heading under `parent` and `body` (any widget, usually a
    /// [`Widget::Panel`]) right after it; the heading shows and hides the
    /// body. Returns the heading and the body.
    pub fn add_section(
        &mut self,
        parent: NodeId,
        title: UiText,
        open: bool,
        body: Widget,
        item: LayoutItem,
    ) -> UiResult<(NodeId, NodeId)> {
        let heading = self.add_child(
            parent,
            Widget::Section {
                title,
                open,
                body: None,
                action: None,
            },
            LayoutItem::size(Length::Fill, Length::Auto),
        )?;
        let content = self.add_child(parent, body, item)?;
        self.set_visible(content, open)?;
        if let Some(node) = self.nodes.get_mut(&heading)
            && let Widget::Section { body, .. } = &mut node.widget
        {
            *body = Some(content);
        }
        Ok((heading, content))
    }

    /// Opens or closes a [`Widget::Section`] and shows or hides its body.
    /// Focus inside a body that closes moves to the heading.
    pub fn set_section_open(&mut self, id: NodeId, open: bool) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        let Widget::Section {
            open: current,
            body,
            ..
        } = &mut node.widget
        else {
            return Err(UiError::InvalidValue);
        };
        *current = open;
        let Some(body) = body.filter(|body| self.nodes.contains_key(body)) else {
            return Ok(());
        };
        if !open
            && self
                .focus
                .is_some_and(|focus| self.is_descendant_or_self(focus, body))
        {
            self.focus = Some(id);
        }
        self.set_visible(body, open)
    }

    /// Whether a [`Widget::Section`] is open.
    pub fn section_open(&self, id: NodeId) -> Option<bool> {
        match &self.nodes.get(&id)?.widget {
            Widget::Section { open, .. } => Some(*open),
            _ => None,
        }
    }

    /// The person opened or closed it.
    pub(crate) fn change_section(&mut self, id: NodeId, open: bool, frame: &mut UiFrame) {
        let Some(Widget::Section {
            open: current,
            action,
            ..
        }) = self.nodes.get(&id).map(|node| &node.widget)
        else {
            return;
        };
        if *current == open {
            return;
        }
        let action = *action;
        let _ = self.set_section_open(id, open);
        frame.events.push(UiEvent::Changed {
            id,
            value: UiValue::Bool(open),
        });
        if let Some(action) = action {
            frame.events.push(UiEvent::Pressed(action));
        }
    }
}
