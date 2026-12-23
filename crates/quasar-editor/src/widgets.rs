//! The widgets that the editor's windows and panels are made of.
use quasar_ui::{
    ActionId, Color, Edges, LayoutItem, Length, NodeId, NodeStyle, PanelLayout, StackDirection,
    TextStyle, Ui, UiText, Widget, WidgetColors,
};

/// A button that shows only its text until hovered.
pub(crate) fn flat_button(ui: &mut Ui, node: NodeId) {
    let _ = ui.set_style(node, Some(NodeStyle::transparent().with_radius(4.0)));
    let _ = ui.set_colors(
        node,
        Some(WidgetColors {
            background: Some(Color::TRANSPARENT),
            ..WidgetColors::default()
        }),
    );
}

/// The panel's main button, in the accent colour.
pub(crate) fn accent_button(ui: &mut Ui, node: NodeId) {
    let theme = ui.theme().clone();
    let _ = ui.set_style(node, Some(NodeStyle::transparent().with_radius(4.0)));
    let _ = ui.set_colors(
        node,
        Some(WidgetColors {
            background: Some(theme.button_active),
            hover: Some(theme.button_active.lerp(Color::WHITE, 0.12)),
            active: Some(theme.accent),
            text: Some(Color::WHITE),
            ..WidgetColors::default()
        }),
    );
}

/// Adds to a node that was just made, so it can't fail.
pub(crate) fn add(ui: &mut Ui, parent: NodeId, widget: Widget, item: LayoutItem) -> NodeId {
    ui.add_child(parent, widget, item)
        .expect("the parent was just made")
}

pub(crate) fn fixed(w: f32, h: f32) -> LayoutItem {
    LayoutItem::size(Length::Fixed(w), Length::Fixed(h))
}

/// Its children lie on top of each other.
pub(crate) fn layers() -> Widget {
    Widget::Panel {
        layout: PanelLayout::Absolute,
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    }
}

pub(crate) fn hstack(gap: f32, padding: Edges) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Horizontal,
            gap,
        },
        padding,
        clip: true,
        scrollable: false,
    }
}

pub(crate) fn vstack(gap: f32, padding: Edges) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap,
        },
        padding,
        clip: true,
        scrollable: false,
    }
}

/// One line of text.
pub(crate) fn label(text: &str, style: TextStyle) -> Widget {
    Widget::Label {
        text: UiText::literal(text),
        style,
        wrap: quasar_ui::LabelWrap::None,
        max_width: None,
    }
}

pub(crate) fn button(text: &str, action: ActionId) -> Widget {
    Widget::Button {
        text: UiText::literal(text),
        action: Some(action),
    }
}

/// A field with the caret at its end.
pub(crate) fn text_input(text: &str, placeholder: &str) -> Widget {
    Widget::TextInput {
        text: text.to_owned(),
        placeholder: UiText::literal(placeholder),
        cursor: text.chars().count(),
        anchor: text.chars().count(),
        max_len: 4096,
        password: false,
        action: None,
    }
}
