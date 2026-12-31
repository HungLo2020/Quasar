//! The font of the UI, and measuring text with it.
use quasar_components::ui::UiAlign;
use quasar_render_2d::PictureFont;
use quasar_text::{FontData, FontStack, SharedLayout, TextAlign, TextEngine, TextWrap};
use quasar_ui::{TextMeasure, TextStyle, Vec2, WrapRules};
use std::sync::{Arc, Mutex, PoisonError};

/// DejaVu Sans, which Quasar draws text in unless a game brings its own font
/// (Bitstream Vera licence, see `assets/fonts/DejaVu-LICENSE.txt`).
pub const DEFAULT_FONT: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");

/// From one line to the next, for letters of size 1.
pub const LINE_HEIGHT: f32 = 1.25;

/// What the UI writes with.
#[derive(Clone, Default)]
pub enum UiFont {
    /// DejaVu Sans.
    #[default]
    Own,
    /// The bytes of a `.ttf` or `.otf`.
    File(Arc<[u8]>),
    Pictures(Arc<UiPictureFont>),
}

/// A font whose letters are parts of pictures, from a `.fnt`. Text with
/// letters it lacks is written in Quasar's own font.
#[derive(Debug)]
pub struct UiPictureFont {
    /// Its pages have no textures yet: those are a renderer's.
    pub font: PictureFont,
    /// The picture of each page, in the asset folder.
    pub pages: Vec<String>,
}

impl UiPictureFont {
    /// Reads the text of a `.fnt` that is at `path` in the asset folder. Its
    /// pictures are beside it.
    pub fn read(text: &str, path: &str) -> Result<Self, String> {
        let (font, pages) = PictureFont::from_fnt(text).map_err(|e| e.to_string())?;
        let folder = path.rsplit_once('/').map(|(folder, _)| folder);
        let beside = |name: String| match folder {
            Some(folder) => format!("{folder}/{name}"),
            None => name,
        };
        Ok(Self {
            font,
            pages: pages.into_iter().map(beside).collect(),
        })
    }

    /// The lines of a text, which go on in the next one at `width`.
    pub fn lines(&self, text: &str, size: f32, width: Option<f32>) -> Vec<String> {
        let measure = |line: &str| self.font.measure(line, size, false)[0];
        match width {
            Some(width) => quasar_ui::wrap_greedy(text, width, measure),
            None => vec![text.to_owned()],
        }
    }
}

impl PartialEq for UiFont {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Own, Self::Own) => true,
            (Self::File(a), Self::File(b)) => Arc::ptr_eq(a, b),
            (Self::Pictures(a), Self::Pictures(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl std::fmt::Debug for UiFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Own => "Own",
            Self::File(_) => "File",
            Self::Pictures(_) => "Pictures",
        })
    }
}

impl UiFont {
    /// Text shaping with this font. Letters it lacks come from Quasar's, and
    /// so do all if it is made of pictures.
    pub fn engine(&self) -> Result<TextEngine, String> {
        let mut stack = FontStack::new();
        let mut family = "DejaVu Sans".to_owned();
        if let Self::File(bytes) = self {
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

    /// The picture font, if it has all letters of `text`.
    pub fn pictures(&self, text: &str) -> Option<&UiPictureFont> {
        match self {
            Self::Pictures(pictures) if pictures.font.covers(text) => Some(pictures),
            _ => None,
        }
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
    font: UiFont,
    engine: Mutex<TextEngine>,
}

impl Measure {
    pub fn new(font: UiFont, engine: TextEngine) -> Self {
        Self {
            font,
            engine: Mutex::new(engine),
        }
    }

    fn layout(&self, text: &str, size: f32, width: Option<f32>) -> Option<SharedLayout> {
        let mut engine = self.engine.lock().unwrap_or_else(PoisonError::into_inner);
        layout(&mut engine, text, size, UiAlign::Start, width)
    }

    /// How large a unit of a picture font is in `text`, if it is written in
    /// one.
    pub fn unit(&self, text: &str, size: f32) -> Option<f32> {
        let own = self.font.pictures(text)?;
        Some(size / own.font.size)
    }

    pub fn caret(&self, text: &str, size: f32, index: usize) -> f32 {
        if let Some(own) = self.font.pictures(text) {
            return own.font.caret_x(text, size, false, index);
        }
        self.layout(text, size, None)
            .map_or(0.0, |l| l.caret(index).x)
    }
}

impl TextMeasure for Measure {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        if let Some(own) = self.font.pictures(text) {
            let [width, height] = own.font.measure(text, size, false);
            return Vec2::new(width, height);
        }
        match self.layout(text, size, None) {
            Some(l) => Vec2::new(l.width(), l.height()),
            None => Vec2::ZERO,
        }
    }

    fn measure_wrapped(&self, text: &str, _: TextStyle, size: f32, max_width: f32) -> Vec2 {
        if !max_width.is_finite() || max_width <= 0.0 {
            return self.measure(text, size);
        }
        if let Some(own) = self.font.pictures(text) {
            let lines = own.lines(text, size, Some(max_width)).join("\n");
            let size = self.measure(&lines, size);
            return Vec2::new((size.x + 0.5).ceil().min(max_width), size.y);
        }
        match self.layout(text, size, Some(max_width)) {
            // Rounded up, so that it fits in what it measures.
            Some(l) => Vec2::new((l.width() + 0.5).ceil().min(max_width), l.height()),
            None => Vec2::ZERO,
        }
    }

    fn caret_index(&self, text: &str, _: TextStyle, size: f32, x: f32) -> Option<usize> {
        if let Some(own) = self.font.pictures(text) {
            return Some(own.font.caret_index(text, size, false, x));
        }
        let layout = self.layout(text, size, None)?;
        Some(layout.caret_near(x))
    }

    fn caret_x(&self, text: &str, _: TextStyle, size: f32, index: usize) -> Option<f32> {
        Some(self.caret(text, size, index))
    }

    fn wrap_rules(&self) -> WrapRules {
        WrapRules::Unicode
    }

    fn selection_spans(
        &self,
        text: &str,
        _: TextStyle,
        size: f32,
        start: usize,
        end: usize,
    ) -> Vec<(f32, f32)> {
        if self.font.pictures(text).is_some() {
            let (from, to) = (self.caret(text, size, start), self.caret(text, size, end));
            return vec![(from, to - from)];
        }
        self.layout(text, size, None)
            .map_or_else(Vec::new, |layout| layout.selection_spans(start, end))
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
