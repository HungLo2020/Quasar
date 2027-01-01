//! Scrolling with mouse wheels, which count in lines, and touchpads, which
//! count in pixels.
use crate::{NodeId, Ui, UiInput, Vec2};

/// Whole steps out of scrolling that can come in small parts: rows of a list,
/// lines of a terminal, or the next item in a hotbar.
///
/// What is left over counts for the next time, until it goes the other way.
///
/// ```
/// let mut steps = quasar_ui::WheelSteps::default();
/// assert_eq!(steps.add(2.0), 2); // two notches of a mouse wheel
/// assert_eq!(steps.add(0.4), 0); // a finger on a touchpad
/// assert_eq!(steps.add(0.4), 0);
/// assert_eq!(steps.add(0.4), 1);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelSteps {
    rest: f32,
}
impl WheelSteps {
    /// Adds `lines`, and returns the whole steps that are due, with the sign
    /// of `lines`.
    pub fn add(&mut self, lines: f32) -> i32 {
        if !lines.is_finite() {
            return 0;
        }
        if self.rest * lines < 0.0 {
            self.rest = 0.0;
        }
        self.rest += lines;
        // Ten tenths are one, also after rounding.
        let steps = (self.rest + lines.signum() * 1e-3).trunc();
        self.rest -= steps;
        steps as i32
    }
}

impl Ui {
    /// How far `input` scrolls, in lines as a mouse wheel counts them:
    /// [`UiInput::scroll`] and [`UiInput::scroll_pixels`] together. A line is
    /// as high as a row ([`Theme::row_height`](crate::Theme::row_height)), so
    /// that a panel follows the fingers on a touchpad.
    pub fn scroll_lines(&self, input: &UiInput) -> Vec2 {
        let row = self.row_pixels();
        let lines = Vec2::new(
            input.scroll.x + input.scroll_pixels.x / row,
            input.scroll.y + input.scroll_pixels.y / row,
        );
        if lines.finite() { lines } else { Vec2::ZERO }
    }

    /// The height of a row in physical pixels, never 0.
    pub(crate) fn row_pixels(&self) -> f32 {
        (self.theme.row_height * self.scale).max(1.0)
    }

    /// The rows that the list `id` goes down for `lines`.
    pub(crate) fn wheel_rows(&mut self, id: NodeId, lines: f32) -> i64 {
        if self.wheel.0 != Some(id) {
            self.wheel = (Some(id), WheelSteps::default());
        }
        -i64::from(self.wheel.1.add(lines))
    }
}
