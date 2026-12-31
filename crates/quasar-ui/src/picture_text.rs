//! Text of the UI in fonts whose letters are parts of pictures.
use crate::{TextLook, TextMeasure, TextStyle, Vec2};
use quasar_render_2d::{Canvas, Color as RenderColor, LetterLook, LetterShadow, PictureFont};

/// A [`PictureFont`] and how its text looks everywhere.
#[derive(Clone, Debug)]
pub struct PictureFace {
    pub font: PictureFont,
    pub shadow: Option<LetterShadow>,
}

impl From<PictureFont> for PictureFace {
    /// Without a shadow.
    fn from(font: PictureFont) -> Self {
        Self { font, shadow: None }
    }
}

impl PictureFace {
    pub fn with_shadow(self, shadow: LetterShadow) -> Self {
        Self {
            shadow: Some(shadow),
            ..self
        }
    }

    fn look(&self, look: TextLook, color: impl Into<RenderColor>) -> LetterLook {
        LetterLook {
            bold: look.bold,
            italic: look.italic,
            underline: look.underline,
            strike: look.strike,
            shadow: self.shadow,
            ..LetterLook::new(color)
        }
    }
}

/// The picture fonts of an interface: one for each [`TextStyle`].
///
/// It measures text for [`crate::Ui::update`], and
/// [`crate::UiRenderer::set_picture_text`] draws with it. A copy shares the
/// letters.
#[derive(Clone)]
pub struct PictureText {
    pub body: PictureFace,
    pub heading: PictureFace,
    pub small: PictureFace,
    pub dim: PictureFace,
    #[cfg(feature = "text")]
    shaped: Option<crate::ShapedTextMeasure>,
}

impl PictureText {
    /// One face for all styles.
    pub fn new(face: impl Into<PictureFace>) -> Self {
        let face = face.into();
        Self {
            body: face.clone(),
            heading: face.clone(),
            small: face.clone(),
            dim: face,
            #[cfg(feature = "text")]
            shaped: None,
        }
    }

    pub fn face(&self, style: TextStyle) -> &PictureFace {
        match style {
            TextStyle::Body => &self.body,
            TextStyle::Heading => &self.heading,
            TextStyle::Small => &self.small,
            TextStyle::Dim => &self.dim,
        }
    }

    pub fn with_face(mut self, style: TextStyle, face: impl Into<PictureFace>) -> Self {
        *match style {
            TextStyle::Body => &mut self.body,
            TextStyle::Heading => &mut self.heading,
            TextStyle::Small => &mut self.small,
            TextStyle::Dim => &mut self.dim,
        } = face.into();
        self
    }

    /// Shaped fonts for characters that the picture fonts lack. The renderer
    /// needs the [`TextRenderer`](crate::TextRenderer) this measure is from
    /// ([`crate::UiRenderer::enable_text`]).
    #[cfg(feature = "text")]
    pub fn with_shaped(mut self, measure: crate::ShapedTextMeasure) -> Self {
        self.shaped = Some(measure);
        self
    }

    /// Whether some of `text` is left to the shaped fonts.
    #[cfg(feature = "text")]
    fn is_mixed(&self, text: &str, style: TextStyle) -> bool {
        self.shaped.is_some() && !self.face(style).font.covers(text)
    }

    /// Cuts a line into what the picture font has (`true`) and what it lacks.
    #[cfg(feature = "text")]
    fn split<'a>(
        &'a self,
        line: &'a str,
        style: TextStyle,
    ) -> impl Iterator<Item = (bool, &'a str)> {
        let font = &self.face(style).font;
        let mut rest = line;
        std::iter::from_fn(move || {
            let own = font.letter(rest.chars().next()?).is_some();
            let end = rest.find(|c| font.letter(c).is_some() != own);
            let (text, after) = rest.split_at(end.unwrap_or(rest.len()));
            rest = after;
            Some((own, text))
        })
    }

    /// [`Self::split`] with the width of each part.
    #[cfg(feature = "text")]
    fn parts<'a>(
        &'a self,
        line: &'a str,
        style: TextStyle,
        look: TextLook,
        size: f32,
    ) -> impl Iterator<Item = Part<'a>> {
        self.split(line, style).map(move |(own, text)| {
            let width = match &self.shaped {
                Some(shaped) if !own => shaped.measure_look(text, style, look, size).x,
                _ => self.face(style).font.measure(text, size, look.bold)[0],
            };
            Part { text, own, width }
        })
    }

    /// Draws a run from the top left of its first line. What only shaped fonts
    /// have goes to `shaped`: the text, and where on the base line it starts.
    /// Lines under and through it are drawn here.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw(
        &self,
        canvas: &mut Canvas,
        text: &str,
        (style, look, size): (TextStyle, TextLook, f32),
        [x, y]: [f32; 2],
        color: crate::Color,
        #[cfg(feature = "text")] mut shaped: impl FnMut(&mut Canvas, &str, [f32; 2], crate::Color),
    ) {
        let face = self.face(style);
        let (font, letters) = (&face.font, face.look(look, color));
        #[cfg(feature = "text")]
        if self.is_mixed(text, style) {
            let scale = size / font.size;
            for (number, line) in text.split('\n').enumerate() {
                let top = y + number as f32 * font.line_height * scale;
                let mut x = x;
                for part in self.parts(line, style, look, size) {
                    if part.own {
                        font.draw(canvas, part.text, [x, top], size, &letters);
                    } else {
                        let base = top + font.base * scale;
                        if let Some(shadow) = face.shadow {
                            let [right, down] = shadow.offset.map(|by| by * scale);
                            let dark = shadow.color_for(letters.color).into();
                            shaped(canvas, part.text, [x + right, base + down], dark);
                        }
                        shaped(canvas, part.text, [x, base], color);
                        font.draw_lines(canvas, [x, top], part.width, size, &letters);
                    }
                    x += part.width;
                }
            }
            return;
        }
        font.draw(canvas, text, [x, y], size, &letters);
    }

    /// The parts of a run that shaped fonts draw.
    #[cfg(feature = "text-render2d")]
    pub(crate) fn shaped_parts<'a>(
        &'a self,
        text: &'a str,
        style: TextStyle,
    ) -> impl Iterator<Item = &'a str> {
        let mixed = self.is_mixed(text, style).then_some(text);
        let lines = mixed.into_iter().flat_map(|text| text.split('\n'));
        let parts = lines.flat_map(move |line| self.split(line, style));
        parts.filter(|(own, _)| !own).map(|(_, text)| text)
    }
}

#[cfg(feature = "text")]
struct Part<'a> {
    text: &'a str,
    /// The picture font has it.
    own: bool,
    width: f32,
}

impl TextMeasure for PictureText {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        self.measure_style(text, TextStyle::Body, size)
    }

    fn measure_style(&self, text: &str, style: TextStyle, size: f32) -> Vec2 {
        self.measure_look(text, style, TextLook::PLAIN, size)
    }

    fn measure_look(&self, text: &str, style: TextStyle, look: TextLook, size: f32) -> Vec2 {
        let font = &self.face(style).font;
        let [width, height] = font.measure(text, size, look.bold);
        #[cfg(feature = "text")]
        if self.is_mixed(text, style) {
            let line = |line| {
                let parts = self.parts(line, style, look, size);
                parts.map(|part| part.width).sum::<f32>()
            };
            return Vec2::new(text.split('\n').map(line).fold(0.0, f32::max), height);
        }
        Vec2::new(width, height)
    }

    fn caret_index(&self, text: &str, style: TextStyle, size: f32, x: f32) -> Option<usize> {
        let font = &self.face(style).font;
        #[cfg(feature = "text")]
        if self.is_mixed(text, style) {
            let (mut start, mut index) = (0.0, 0);
            for part in self.parts(text, style, TextLook::PLAIN, size) {
                let count = part.text.chars().count();
                if x < start + part.width || index + count == text.chars().count() {
                    let x = x - start;
                    let within = match &self.shaped {
                        Some(shaped) if !part.own => {
                            shaped.caret_index(part.text, style, size, x)?
                        }
                        _ => font.caret_index(part.text, size, false, x),
                    };
                    return Some(index + within);
                }
                start += part.width;
                index += count;
            }
            return Some(index);
        }
        Some(font.caret_index(text, size, false, x))
    }

    fn caret_x(&self, text: &str, style: TextStyle, size: f32, index: usize) -> Option<f32> {
        let font = &self.face(style).font;
        #[cfg(feature = "text")]
        if self.is_mixed(text, style) {
            let (mut start, mut left) = (0.0, index);
            for part in self.parts(text, style, TextLook::PLAIN, size) {
                let count = part.text.chars().count();
                if left < count {
                    let within = match &self.shaped {
                        Some(shaped) if !part.own => {
                            shaped.caret_x(part.text, style, size, left)?
                        }
                        _ => font.caret_x(part.text, size, false, left),
                    };
                    return Some(start + within);
                }
                start += part.width;
                left -= count;
            }
            return Some(start);
        }
        Some(font.caret_x(text, size, false, index))
    }

    #[cfg(feature = "text")]
    fn wrap_rules(&self) -> crate::WrapRules {
        match &self.shaped {
            Some(shaped) => shaped.wrap_rules(),
            None => crate::WrapRules::Spaces,
        }
    }

    // Characters made of several code points move as one, as shaped fonts say.
    #[cfg(feature = "text")]
    fn previous_boundary(&self, text: &str, index: usize) -> usize {
        match &self.shaped {
            Some(shaped) => shaped.previous_boundary(text, index),
            None => index.min(text.chars().count()).saturating_sub(1),
        }
    }

    #[cfg(feature = "text")]
    fn next_boundary(&self, text: &str, index: usize) -> usize {
        match &self.shaped {
            Some(shaped) => shaped.next_boundary(text, index),
            None => (index + 1).min(text.chars().count()),
        }
    }
}
