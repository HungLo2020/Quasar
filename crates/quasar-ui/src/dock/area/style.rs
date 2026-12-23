//! The colours and sizes of a dock.
use crate::{Color, Theme};

/// Colours and sizes of a [`DockArea`](super::DockArea). [`DockStyle::from_theme`] derives
/// them from a [`Theme`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockStyle {
    /// Tab bar background.
    pub bar: Color,
    /// The shown tab, and the area behind panels.
    pub tab_active: Color,
    /// A hovered tab.
    pub tab_hover: Color,
    pub text: Color,
    pub dim_text: Color,
    /// The shown tab's top strip, splitters being dragged and drop previews.
    pub accent: Color,
    /// A hovered splitter's line.
    pub splitter_hover: Color,
    /// Drop preview fill.
    pub preview: Color,
    /// A hovered close button.
    pub close_hover: Color,
    /// How close to the dock's outer edge a dragged tab docks to that edge.
    pub edge_zone: f32,
    /// Size of a tab's close button.
    pub close_size: f32,
    /// Extra grab room either side of a splitter.
    pub splitter_grab: f32,
}

// The sizes of a dock without a style.
pub(super) const EDGE_ZONE: f32 = 18.0;
pub(super) const CLOSE_SIZE: f32 = 16.0;
pub(super) const SPLITTER_GRAB: f32 = 3.0;

impl DockStyle {
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            bar: theme.background.lerp(Color::BLACK, 0.18),
            tab_active: theme.panel,
            tab_hover: theme.panel.lerp(theme.background, 0.5),
            text: theme.text,
            dim_text: theme.dim_text,
            accent: theme.accent,
            splitter_hover: theme.accent.with_alpha(200),
            preview: theme.accent.with_alpha(56),
            close_hover: theme.button_hover,
            edge_zone: EDGE_ZONE,
            close_size: CLOSE_SIZE,
            splitter_grab: SPLITTER_GRAB,
        }
    }
}
