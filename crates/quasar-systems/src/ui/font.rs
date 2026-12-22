//! The font of the UI, and measuring text with it.
use quasar_components::ui::UiAlign;
use quasar_text::{FontData, FontStack, SharedLayout, TextAlign, TextEngine, TextWrap};
use quasar_ui::{TextMeasure, TextStyle, Vec2};
use std::sync::{Arc, Mutex, PoisonError};

/// DejaVu Sans, which Quasar draws text in unless a game brings its own font
/// (Bitstream Vera licence, see `assets/fonts/DejaVu-LICENSE.txt`).
pub const DEFAULT_FONT: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");

/// From one line to the next, for letters of size 1.
pub const LINE_HEIGHT: f32 = 1.25;

/// A game's font, or Quasar's own.
#[derive(Clone, Default)]
pub struct UiFont(pub Option<Arc<[u8]>>);

impl PartialEq for UiFont {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl std::fmt::Debug for UiFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let own = self.0.as_ref().map_or("default", |_| "the game's");
        f.debug_tuple("UiFont").field(&own).finish()
    }
}

impl UiFont {
    /// Text shaping with this font. Letters it lacks come from Quasar's.
    pub fn engine(&self) -> Result<TextEngine, String> {
        let mut stack = FontStack::new();
        let mut family = "DejaVu Sans".to_owned();
        if let Some(bytes) = &self.0 {
            let mut own = FontStack::new();
            own.add_bytes("the game's font", bytes.clone());
            let engine = own.build("en-US").map_err(|e| e.to_string())?;
            family.clone_from(&engine.faces().first().ok_or("it holds no font")?.family);
            stack.add_bytes("the game's font", bytes.clone());
        }
        stack.add_font(
            FontData::new("DejaVuSans.ttf", DEFAULT_FONT)
                .with_license("Bitstream Vera / public-domain changes"),
        );
        stack.with_default_family(family);
        let mut engine = stack.build("en-US").map_err(|e| e.to_string())?;
        engine.set_layout_cache_capacity(2048);
        Ok(engine)
    }
}

/// Shapes text of the UI. A `width` makes it go on in the next line.
pub fn layout(
    engine: &mut TextEngine,
    text: &str,
    size: f32,
    align: UiAlign,
    width: Option<f32>,
) -> Option<SharedLayout> {
    let size = size.clamp(1.0, 1024.0);
    let format = quasar_text::TextStyle::new(size)
        .with_line_height(size * LINE_HEIGHT)
        .with_align(match align {
            UiAlign::Start | UiAlign::Stretch => TextAlign::Start,
            UiAlign::Center => TextAlign::Center,
            UiAlign::End => TextAlign::End,
        })
        .with_wrap(match width {
            Some(_) => TextWrap::WordOrGlyph,
            None => TextWrap::None,
        });
    engine.layout(text, &format, width).ok()
}

pub(super) struct Measure {
    engine: Mutex<TextEngine>,
}

impl Measure {
    pub fn new(engine: TextEngine) -> Self {
        Self {
            engine: Mutex::new(engine),
        }
    }

    fn layout(&self, text: &str, size: f32, width: Option<f32>) -> Option<SharedLayout> {
        let mut engine = self.engine.lock().unwrap_or_else(PoisonError::into_inner);
        layout(&mut engine, text, size, UiAlign::Start, width)
    }

    pub fn caret(&self, text: &str, size: f32, index: usize) -> f32 {
        self.layout(text, size, None)
            .map_or(0.0, |l| l.caret(index).x)
    }
}

impl TextMeasure for Measure {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        match self.layout(text, size, None) {
            Some(l) => Vec2::new(l.width(), l.height()),
            None => Vec2::ZERO,
        }
    }

    fn measure_wrapped(&self, text: &str, _: TextStyle, size: f32, max_width: f32) -> Vec2 {
        if !max_width.is_finite() || max_width <= 0.0 {
            return self.measure(text, size);
        }
        match self.layout(text, size, Some(max_width)) {
            // Rounded up, so that it fits in what it measures.
            Some(l) => Vec2::new((l.width() + 0.5).ceil().min(max_width), l.height()),
            None => Vec2::ZERO,
        }
    }

    fn caret_index(&self, text: &str, _: TextStyle, size: f32, x: f32) -> Option<usize> {
        let layout = self.layout(text, size, None)?;
        Some(layout.hit(x, 1.0).min(layout.char_count()))
    }

    fn caret_x(&self, text: &str, _: TextStyle, size: f32, index: usize) -> Option<f32> {
        Some(self.caret(text, size, index))
    }

    fn previous_boundary(&self, text: &str, index: usize) -> usize {
        self.layout(text, 16.0, None)
            .map_or(index.saturating_sub(1), |l| l.previous_boundary(index))
    }

    fn next_boundary(&self, text: &str, index: usize) -> usize {
        self.layout(text, 16.0, None)
            .map_or(index + 1, |l| l.next_boundary(index))
    }
}
