//! Embedded viewports: a [`Widget::Custom`] cell that a renderer fills
//! (with a render target drawn as an image, or GPU work of its own) and
//! whose pointer input goes to a camera or a tool instead of widgets.
//!
//! [`viewport_events`] picks one cell's events out of a frame, in the
//! cell's own coordinates, as [`ViewportEvent`]s.
use crate::math::Vec2;
use crate::pointer::{Modifiers, PointerButton};
use crate::widget::*;

/// Pointer input inside a viewport, in cell-local logical units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewportEvent {
    Pressed {
        button: PointerButton,
        position: Vec2,
        modifiers: Modifiers,
        clicks: u32,
    },
    /// Movement with a button held (started inside the cell).
    Dragged {
        button: PointerButton,
        position: Vec2,
        delta: Vec2,
        modifiers: Modifiers,
    },
    Released {
        button: PointerButton,
        position: Vec2,
        modifiers: Modifiers,
    },
    /// Wheel or touchpad scrolling over the cell, in lines and parts of them.
    Scrolled {
        delta: Vec2,
        position: Vec2,
        modifiers: Modifiers,
    },
}

/// A viewport cell of `size` logical units, tagged `kind`, that takes
/// keyboard focus so tools can use keys while it is focused.
pub fn viewport_widget(kind: u64, size: Vec2) -> Widget {
    Widget::Custom {
        kind,
        size,
        focusable: true,
    }
}

/// The events of `frame_events` that belong to the viewport `node`.
pub fn viewport_events(frame_events: &[UiEvent], node: NodeId) -> Vec<ViewportEvent> {
    frame_events
        .iter()
        .filter_map(|e| match *e {
            UiEvent::PointerPressed {
                id,
                button,
                position,
                modifiers,
                clicks,
            } if id == node => Some(ViewportEvent::Pressed {
                button,
                position,
                modifiers,
                clicks,
            }),
            UiEvent::Dragged {
                id,
                button,
                position,
                delta,
                modifiers,
            } if id == node => Some(ViewportEvent::Dragged {
                button,
                position,
                delta,
                modifiers,
            }),
            UiEvent::PointerReleased {
                id,
                button,
                position,
                modifiers,
                ..
            } if id == node => Some(ViewportEvent::Released {
                button,
                position,
                modifiers,
            }),
            UiEvent::Scrolled {
                id,
                delta,
                position,
                modifiers,
            } if id == node => Some(ViewportEvent::Scrolled {
                delta,
                position,
                modifiers,
            }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{Edges, Rect};
    use crate::{Layer, MonospaceMeasure, Theme, Ui, UiInput};

    #[test]
    fn a_drag_inside_the_cell_reaches_it_in_local_units() {
        let mut ui = Ui::new(Theme::modern());
        let root = ui.add_root(
            Widget::Panel {
                layout: PanelLayout::Absolute,
                padding: Edges::ZERO,
                clip: true,
                scrollable: false,
            },
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        let mut item = LayoutItem::size(Length::Fixed(200.0), Length::Fixed(100.0));
        item.offset = Vec2::new(50.0, 50.0);
        let cell = ui
            .add_child(root, viewport_widget(7, Vec2::new(200.0, 100.0)), item)
            .unwrap();
        let r = Rect::new(0.0, 0.0, 400.0, 300.0);
        let m = MonospaceMeasure;
        let mut events = Vec::new();
        for (p, down, pressed, released) in [
            ((60.0, 60.0), false, false, false),
            ((60.0, 60.0), true, true, false),
            ((90.0, 70.0), true, false, false),
            ((90.0, 70.0), false, false, true),
        ] {
            let input = UiInput {
                pointer: Some(Vec2::new(p.0, p.1)),
                primary_down: down,
                primary_pressed: pressed,
                primary_released: released,
                ..Default::default()
            };
            events.extend(ui.update(&input, r, 1.0, Edges::ZERO, &m, 0.016).events);
        }
        let got = viewport_events(&events, cell);
        assert!(
            matches!(got.first(), Some(ViewportEvent::Pressed { position, .. }) if *position == Vec2::new(10.0, 10.0)),
            "{got:?}"
        );
        assert!(got.iter().any(|e| matches!(e, ViewportEvent::Dragged { position, .. } if *position == Vec2::new(40.0, 20.0))), "{got:?}");
        assert!(matches!(got.last(), Some(ViewportEvent::Released { .. })));
    }
}
