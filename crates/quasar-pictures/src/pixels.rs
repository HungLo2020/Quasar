//! Pixels, and why there are none.
use std::fmt;

/// Straight-alpha RGBA, 4 bytes a pixel, top row first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Why a picture could not be loaded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PictureError(String);

impl PictureError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}
impl fmt::Display for PictureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for PictureError {}
