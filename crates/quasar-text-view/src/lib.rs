#![doc = include_str!("../README.md")]
#[cfg(feature = "ui")]
mod access;
mod cache;
#[cfg(feature = "render-2d")]
mod draw;
mod line;
mod moving;
mod paint;
#[cfg(test)]
mod tests;
mod view;

#[cfg(feature = "render-2d")]
pub use draw::TextViewPainter;
pub use paint::{Color, Decorations, LineColors, Paint, ViewColors};
pub use view::{Area, Hit, LONG_LINE, SharedFonts, TextView, ViewOptions};
