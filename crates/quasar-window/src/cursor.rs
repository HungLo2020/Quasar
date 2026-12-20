//! Pointer shapes: what the mouse pointer looks like over a window
//! ([`crate::GameWindow::set_cursor_shape`]).

/// A pointer shape. Each maps to the platform's own cursor, so it looks
/// native everywhere.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CursorShape {
    /// The ordinary arrow.
    #[default]
    Default,
    /// A hand: something clickable, like a link.
    Pointer,
    /// An I-beam: text that can be selected or typed into.
    Text,
    /// Left-right arrows: resizing a column or a side-by-side split.
    ResizeHorizontal,
    /// Up-down arrows: resizing a row or a stacked split.
    ResizeVertical,
    /// Four arrows: moving something.
    Move,
    /// An open hand: something that can be dragged.
    Grab,
    /// A closed hand: dragging.
    Grabbing,
    /// A crosshair: picking a point precisely.
    Crosshair,
    /// The action is not allowed here.
    NotAllowed,
    /// Busy, but still usable.
    Progress,
}

impl CursorShape {
    /// The winit cursor icon for this shape.
    pub fn icon(self) -> winit::window::CursorIcon {
        use winit::window::CursorIcon;
        match self {
            Self::Default => CursorIcon::Default,
            Self::Pointer => CursorIcon::Pointer,
            Self::Text => CursorIcon::Text,
            Self::ResizeHorizontal => CursorIcon::ColResize,
            Self::ResizeVertical => CursorIcon::RowResize,
            Self::Move => CursorIcon::Move,
            Self::Grab => CursorIcon::Grab,
            Self::Grabbing => CursorIcon::Grabbing,
            Self::Crosshair => CursorIcon::Crosshair,
            Self::NotAllowed => CursorIcon::NotAllowed,
            Self::Progress => CursorIcon::Progress,
        }
    }
}
