//! Fonts whose letters are parts of pictures.
use crate::{Canvas, Color, Filter, Rect, Result, Sprite, TextureId, Transform2D, invalid};
use std::sync::{Arc, OnceLock};

/// How much a letter's place may be off half a pixel and still round up.
const NOISE: f32 = 1.0 / 1024.0;

/// One letter of a [`PictureFont`]. Lengths are in units of the font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Letter {
    /// `None` for one that only takes room, such as a space.
    pub picture: Option<LetterPicture>,
    /// From the start of this letter to the start of the next one. A negative
    /// one goes back.
    pub advance: f32,
}

/// What a [`Letter`] looks like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LetterPicture {
    /// The number [`PictureFont::add_page`] gave.
    pub page: u16,
    /// Its part of the page, in texels.
    pub source: Rect,
    /// Where it goes, from the start of the letter and the top of the line.
    /// It need not be as large as `source`.
    pub place: Rect,
}

impl Letter {
    pub const fn new(page: u16, source: Rect, place: Rect, advance: f32) -> Self {
        let picture = Some(LetterPicture {
            page,
            source,
            place,
        });
        Self { picture, advance }
    }
    /// A letter that shows nothing.
    pub const fn space(advance: f32) -> Self {
        Self {
            picture: None,
            advance,
        }
    }
}

/// A picture with letters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontPage {
    /// Letters of a page without a texture are not drawn.
    pub texture: Option<TextureId>,
    /// How far shadows and bold letters of this page are moved, compared to
    /// the font's others: 0.5 where a unit of the font is two texels.
    pub step: f32,
    /// `None` is the filter the canvas is drawn with.
    pub filter: Option<Filter>,
}

impl FontPage {
    pub fn new(texture: TextureId) -> Self {
        Self {
            texture: Some(texture),
            ..Self::default()
        }
    }
    pub fn with_step(self, step: f32) -> Self {
        Self { step, ..self }
    }
    pub fn with_filter(self, filter: Option<Filter>) -> Self {
        Self { filter, ..self }
    }
}

impl Default for FontPage {
    /// No texture yet, and pixels that stay sharp.
    fn default() -> Self {
        Self {
            texture: None,
            step: 1.0,
            filter: Some(Filter::Nearest),
        }
    }
}

/// How letters are drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LetterLook {
    pub color: Color,
    /// Drawn twice, a little apart, which also makes the letters wider.
    pub bold: bool,
    /// Leaned to the right.
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub shadow: Option<LetterShadow>,
}

impl LetterLook {
    pub fn new(color: impl Into<Color>) -> Self {
        Self {
            color: color.into(),
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            shadow: None,
        }
    }
}

/// A second copy of the text behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LetterShadow {
    /// How far to the right and down, in units of the font.
    pub offset: [f32; 2],
    pub color: ShadowColor,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShadowColor {
    Fixed(Color),
    /// The letters' own color, with this much of its light left (0 to 1).
    Darker(f32),
}

impl LetterShadow {
    /// One unit to the right and down.
    pub const fn new(color: ShadowColor) -> Self {
        Self {
            offset: [1.0, 1.0],
            color,
        }
    }
    /// The color of the shadow of letters with `color`, as see-through as
    /// they are.
    pub fn color_for(&self, color: Color) -> Color {
        let Color([r, g, b, a]) = color;
        match self.color {
            ShadowColor::Fixed(Color([r, g, b, own])) => {
                let both = (u16::from(own) * u16::from(a) + 127) / 255;
                Color([r, g, b, both as u8])
            }
            ShadowColor::Darker(left) => {
                let dark = |c: u8| (f32::from(c) * left.clamp(0.0, 1.0)) as u8;
                Color([dark(r), dark(g), dark(b), a])
            }
        }
    }
}

const BLOCK: usize = 256;
type Block = [Option<Letter>; BLOCK];

/// A font whose letters are parts of pictures, each with its own width.
///
/// Its lengths are in units of the font; a text of size [`size`](Self::size)
/// is drawn at one unit for each unit of the canvas. A copy shares the letters
/// with the font it came from, so copying one of any size is cheap, and so is
/// adding a letter afterwards.
///
/// ```
/// use quasar_render_2d::{Canvas, FontPage, Letter, LetterLook, PictureFont, Rect, TextureId};
///
/// let mut font = PictureFont::new(8.0);
/// let page = font.add_page(FontPage::new(TextureId::WHITE)); // the game's sheet
/// let (source, place) = (Rect::new(0.0, 0.0, 5.0, 7.0), Rect::new(0.0, 0.0, 5.0, 7.0));
/// font.set('A', Letter::new(page, source, place, 6.0));
/// font.set('i', Letter::new(page, source, Rect::new(0.0, 0.0, 1.0, 7.0), 2.0));
/// font.set(' ', Letter::space(4.0));
///
/// assert_eq!(font.measure("Ai A", 16.0, false), [36.0, 16.0]);
/// assert_eq!(font.caret_x("Ai A", 16.0, false, 2), 16.0);
/// let mut canvas = Canvas::new(64, 32)?;
/// font.draw(&mut canvas, "Ai A", [2.0, 2.0], 16.0, &LetterLook::new([255; 4]));
/// # Ok::<(), quasar_render_2d::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct PictureFont {
    /// The size of text for which the letters have the lengths they were made
    /// with.
    pub size: f32,
    /// From the top of a line to the top of the next one.
    pub line_height: f32,
    /// The line that the letters stand on, from the top of the text's line.
    pub base: f32,
    /// How far apart the two copies of a bold letter are, and how much wider
    /// it is.
    pub bold: f32,
    /// How far italic letters lean for each unit of height.
    pub lean: f32,
    /// The top of the underline and of the line through struck text, from the
    /// top of the text's line.
    pub underline: f32,
    pub strike: f32,
    /// How thick these two are.
    pub line_width: f32,
    /// Letters start on whole pixels, wherever the text does. Turned text and
    /// text in a turned camera is not moved.
    pub whole_pixels: bool,
    pages: Vec<FontPage>,
    /// Letters by `char / BLOCK`.
    blocks: Vec<Option<Arc<Block>>>,
    missing: Option<Letter>,
    fallback: Option<Arc<PictureFont>>,
}

impl PictureFont {
    /// A font without letters, for text of `size`.
    pub fn new(size: f32) -> Self {
        let line = (size / 10.0).round().max(1.0);
        Self {
            size,
            line_height: size,
            base: size - line,
            bold: line,
            lean: 0.25,
            underline: size,
            strike: size / 2.0 - line / 2.0,
            line_width: line,
            whole_pixels: true,
            pages: Vec::new(),
            blocks: Vec::new(),
            missing: None,
            fallback: None,
        }
    }

    /// The letters that Quasar brings, for [`Canvas::text`]: capitals, digits
    /// and `/ : . + ? -`, of 5 by 7 pixels. Small letters look like capitals,
    /// and all else like a question mark.
    pub fn built_in() -> &'static Self {
        static FONT: OnceLock<PictureFont> = OnceLock::new();
        FONT.get_or_init(|| {
            let mut font = Self::new(7.0);
            font.whole_pixels = false;
            let page = font.add_page(FontPage::new(TextureId::FONT).with_filter(None));
            let place = Rect::new(0.0, 0.0, 5.0, 7.0);
            font.set(' ', Letter::space(6.0));
            for char in (0..128u8).map(char::from) {
                let code = char.to_ascii_uppercase() as u8;
                if crate::font::has(char::from(code)) {
                    let cell = Rect::new((code % 16 * 8).into(), (code / 16 * 8).into(), 5.0, 7.0);
                    font.set(char, Letter::new(page, cell, place, 6.0));
                }
            }
            font.missing = font.own('?').copied();
            font
        })
    }

    /// Adds a picture with letters and gives its number.
    pub fn add_page(&mut self, page: FontPage) -> u16 {
        self.pages.push(page);
        (self.pages.len() - 1) as u16
    }
    pub fn pages(&self) -> &[FontPage] {
        &self.pages
    }
    /// For a texture that is loaded later, or replaced.
    pub fn page_mut(&mut self, page: u16) -> Option<&mut FontPage> {
        self.pages.get_mut(usize::from(page))
    }

    /// Adds or replaces a letter.
    pub fn set(&mut self, char: char, letter: Letter) {
        let (block, index) = place_of(char);
        if self.blocks.len() <= block {
            self.blocks.resize(block + 1, None);
        }
        let block = self.blocks[block].get_or_insert_with(|| Arc::new([None; BLOCK]));
        Arc::make_mut(block)[index] = Some(letter);
    }
    /// What is drawn for characters that neither this font nor its
    /// [fallback](Self::set_fallback) has. Without one they take no room.
    pub fn set_missing(&mut self, letter: Option<Letter>) {
        self.missing = letter;
    }
    /// The font to look in for letters this one lacks. They are scaled so that
    /// the sizes of both fonts are the same.
    pub fn set_fallback(&mut self, font: Option<Arc<PictureFont>>) {
        self.fallback = font;
    }

    /// The letter for `char` in this font or its fallbacks, but not the one
    /// for missing letters.
    pub fn letter(&self, char: char) -> Option<&Letter> {
        self.find(char).map(|(_, letter)| letter)
    }
    /// Whether every character of `text` has a letter.
    pub fn covers(&self, text: &str) -> bool {
        text.chars().all(|c| c == '\n' || self.letter(c).is_some())
    }

    fn own(&self, char: char) -> Option<&Letter> {
        let (block, index) = place_of(char);
        self.blocks.get(block)?.as_ref()?[index].as_ref()
    }
    fn find(&self, char: char) -> Option<(&Self, &Letter)> {
        let mut font = self;
        loop {
            if let Some(letter) = font.own(char) {
                return Some((font, letter));
            }
            font = font.fallback.as_deref()?;
        }
    }

    /// Each letter with the font it is from, the scale it has in text of
    /// `size`, and its advance there. A character without any is skipped by
    /// giving `None`.
    fn letters<'a>(
        &'a self,
        text: &'a str,
        size: f32,
        bold: bool,
    ) -> impl Iterator<Item = Option<Placed<'a>>> {
        text.chars().map(move |char| {
            let found = self.find(char);
            let (font, letter) = found.or(self.missing.as_ref().map(|m| (self, m)))?;
            let scale = size / font.size;
            let step = letter.picture.map_or(1.0, |p| font.step(p.page));
            let wider = if bold { font.bold * step } else { 0.0 };
            Some(Placed {
                font,
                letter,
                scale,
                advance: (letter.advance + wider) * scale,
            })
        })
    }
    fn step(&self, page: u16) -> f32 {
        self.pages.get(usize::from(page)).map_or(1.0, |p| p.step)
    }

    /// The width of one line of text.
    fn width(&self, line: &str, size: f32, bold: bool) -> f32 {
        self.letters(line, size, bold)
            .flatten()
            .map(|l| l.advance)
            .sum()
    }

    /// The room that text of `size` takes: the width of its widest line, and
    /// the height of all of them.
    pub fn measure(&self, text: &str, size: f32, bold: bool) -> [f32; 2] {
        let (mut width, mut lines) = (0.0f32, 0);
        for line in text.split('\n') {
            width = width.max(self.width(line, size, bold));
            lines += 1;
        }
        [width, lines as f32 * self.line_height * size / self.size]
    }

    /// Where the caret stands before the character number `index` of a line.
    pub fn caret_x(&self, line: &str, size: f32, bold: bool, index: usize) -> f32 {
        let letters = self.letters(line, size, bold).take(index);
        letters.flatten().map(|l| l.advance).sum()
    }

    /// The number of the character of a line before which the caret is nearest
    /// to `x`.
    pub fn caret_index(&self, line: &str, size: f32, bold: bool, x: f32) -> usize {
        let (mut at, mut best) = (0.0, (x.abs(), 0));
        for (index, letter) in self.letters(line, size, bold).enumerate() {
            at += letter.map_or(0.0, |l| l.advance);
            let away = (x - at).abs();
            if away < best.0 {
                best = (away, index + 1);
            }
        }
        best.1
    }

    /// Draws text with the top left corner of its first line at `at`. The
    /// canvas's transform, clip and blend mode apply.
    pub fn draw(
        &self,
        canvas: &mut Canvas,
        text: &str,
        at: [f32; 2],
        size: f32,
        look: &LetterLook,
    ) {
        if size.is_nan() || size <= 0.0 {
            return;
        }
        if let Some(shadow) = look.shadow {
            let color = shadow.color_for(look.color);
            self.draw_layer(canvas, text, at, size, look, color, shadow.offset);
        }
        self.draw_layer(canvas, text, at, size, look, look.color, [0.0; 2]);
    }

    /// The letters and lines of a text, or those of its shadow.
    #[allow(clippy::too_many_arguments)]
    fn draw_layer(
        &self,
        canvas: &mut Canvas,
        text: &str,
        at: [f32; 2],
        size: f32,
        look: &LetterLook,
        color: Color,
        offset: [f32; 2],
    ) {
        let scale = size / self.size;
        let grid = self.whole_pixels.then(|| canvas.pixels()).flatten();
        let snap = |at| grid.map_or(at, |grid: Grid| grid.snap(at));
        let around = canvas.transform();
        for (number, line) in text.split('\n').enumerate() {
            let top = at[1] + number as f32 * self.line_height * scale;
            if look.italic {
                let lean = Transform2D {
                    y: [-self.lean, 1.0],
                    translation: [self.lean * (top + size / 2.0), 0.0],
                    ..Transform2D::IDENTITY
                };
                canvas.set_transform(lean.then(around));
            }
            let mut x = at[0];
            for letter in self.letters(line, size, look.bold).flatten() {
                let start = x;
                x += letter.advance;
                let Some(picture) = letter.letter.picture else {
                    continue;
                };
                let Some(page) = letter.font.pages.get(usize::from(picture.page)) else {
                    continue;
                };
                let Some(texture) = page.texture else {
                    continue;
                };
                let (scale, step) = (letter.scale, page.step);
                let place = picture.place;
                let left = start + (place.x + offset[0] * step) * scale;
                let own = top + place.y * scale;
                let top = own + offset[1] * step * scale;
                let mut print = |left: f32| {
                    let [mut x, y] = snap([left, top]);
                    if look.italic {
                        // A shadow is its letter moved: further down it would
                        // lean less.
                        x += self.lean * (y - snap([left, own])[1]);
                    }
                    let room = Rect::new(x, y, place.width * scale, place.height * scale);
                    let mut sprite = Sprite::new(texture, room);
                    sprite.source = Some(picture.source);
                    sprite.tint = color;
                    sprite.filter = page.filter;
                    canvas.sprite(sprite);
                };
                print(left);
                if look.bold {
                    print(left + letter.font.bold * step * scale);
                }
            }
            if look.italic {
                canvas.set_transform(around);
            }
            self.draw_lines_layer(canvas, [at[0], top], x - at[0], size, look, color, offset);
        }
    }

    /// Only the lines under and through one line of text that is `width` wide,
    /// for letters that are drawn in another way.
    pub fn draw_lines(
        &self,
        canvas: &mut Canvas,
        at: [f32; 2],
        width: f32,
        size: f32,
        look: &LetterLook,
    ) {
        if let Some(shadow) = look.shadow {
            let color = shadow.color_for(look.color);
            self.draw_lines_layer(canvas, at, width, size, look, color, shadow.offset);
        }
        self.draw_lines_layer(canvas, at, width, size, look, look.color, [0.0; 2]);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_lines_layer(
        &self,
        canvas: &mut Canvas,
        at: [f32; 2],
        width: f32,
        size: f32,
        look: &LetterLook,
        color: Color,
        offset: [f32; 2],
    ) {
        if !look.underline && !look.strike {
            return;
        }
        let scale = size / self.size;
        let grid = self.whole_pixels.then(|| canvas.pixels()).flatten();
        let snap = |at| grid.map_or(at, |grid: Grid| grid.snap(at));
        let from = at[0] + offset[0] * scale;
        let lines = [(look.underline, self.underline), (look.strike, self.strike)];
        for (_, down) in lines.into_iter().filter(|(drawn, _)| *drawn) {
            let [left, top] = snap([from, at[1] + (down + offset[1]) * scale]);
            let [right, _] = snap([from + width, 0.0]);
            if right > left {
                let room = Rect::new(left, top, right - left, self.line_width * scale);
                canvas.rect(room, color);
            }
        }
    }

    /// Reads a font file of BMFont in its text format (`.fnt`), which most
    /// tools for picture fonts write. Gives the font and the names of its
    /// pictures, as they are in the file, in the order of the pages; the
    /// caller loads them and sets [`FontPage::texture`]. The letter -1 is the
    /// one for missing letters. Kerning is left out.
    pub fn from_fnt(text: &str) -> Result<(Self, Vec<String>)> {
        if text.starts_with("BMF") || text.trim_start().starts_with('<') {
            return Err(invalid(
                "only the text format of BMFont is read; export the font as text",
            ));
        }
        let (mut size, mut letters, mut names) = (0.0f32, Vec::new(), Vec::new());
        let (mut line_height, mut base) = (0.0f32, None);
        for (number, line) in text.lines().enumerate() {
            let wrong = |what: &str| invalid(format!("line {}: {what}", number + 1));
            let line = line.trim_start_matches('\u{feff}').trim();
            let (tag, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let value = |key: &str| fnt_value(rest, key);
            let number = |key: &str| -> Result<f32> {
                let text = value(key).ok_or_else(|| wrong(&format!("{tag} has no {key}")))?;
                let number = text.parse::<f32>().ok().filter(|n| n.is_finite());
                number.ok_or_else(|| wrong(&format!("{key} is not a number: {text}")))
            };
            match tag {
                "info" if value("size").is_some() => size = number("size")?.abs(),
                "common" => {
                    line_height = number("lineHeight")?;
                    base = value("base").map(|_| number("base")).transpose()?;
                }
                "page" => {
                    let file = value("file").ok_or_else(|| wrong("page has no file"))?;
                    let id = number("id")?;
                    if id != names.len() as f32 {
                        return Err(wrong("pages must be numbered from 0 on, in order"));
                    }
                    names.push(file.to_owned());
                }
                "char" => {
                    let id = number("id")?;
                    let (width, height) = (number("width")?, number("height")?);
                    let page = value("page").map_or(Ok(0.0), |_| number("page"))?;
                    let source = Rect::new(number("x")?, number("y")?, width, height);
                    let place = Rect::new(number("xoffset")?, number("yoffset")?, width, height);
                    let advance = number("xadvance")?;
                    if !(0.0..65536.0).contains(&page) || !source.valid() {
                        return Err(wrong("a letter lies outside its page"));
                    }
                    let letter = if width > 0.0 && height > 0.0 {
                        Letter::new(page as u16, source, place, advance)
                    } else {
                        Letter::space(advance)
                    };
                    // Codes that are no characters, such as halves of pairs,
                    // can't be in a text.
                    let char = (id >= 0.0).then(|| char::from_u32(id as u32));
                    letters.push((char, letter));
                }
                _ => {}
            }
        }
        if letters.is_empty() {
            return Err(invalid("a BMFont file without letters"));
        }
        if size <= 0.0 {
            size = line_height;
        }
        if size <= 0.0 || line_height <= 0.0 {
            return Err(invalid("a BMFont file needs a size and a lineHeight"));
        }
        let mut font = Self::new(size);
        font.line_height = line_height;
        if let Some(base) = base {
            font.base = base;
            font.underline = base + font.line_width;
            font.strike = base * 0.6;
        }
        for _ in &names {
            font.add_page(FontPage::default());
        }
        for (char, letter) in letters {
            if let Some(picture) = letter.picture
                && usize::from(picture.page) >= names.len()
            {
                let page = picture.page;
                return Err(invalid(format!(
                    "a letter is on page {page}, which is missing"
                )));
            }
            match char {
                Some(Some(char)) => font.set(char, letter),
                Some(None) => {}
                None => font.missing = Some(letter),
            }
        }
        Ok((font, names))
    }
}

struct Placed<'a> {
    font: &'a PictureFont,
    letter: &'a Letter,
    scale: f32,
    advance: f32,
}

fn place_of(char: char) -> (usize, usize) {
    let code = char as usize;
    (code / BLOCK, code % BLOCK)
}

/// The value of `key=value` or `key="value"` in a line of a BMFont file.
fn fnt_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = line.trim_start();
    while let Some((name, after)) = rest.split_once('=') {
        let (value, next) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"')?,
            None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        if name.trim() == key {
            return Some(value);
        }
        rest = next.trim_start();
    }
    None
}

/// Where the pixels of the target are, for a canvas that isn't turned:
/// `at * scale + start` is a place in pixels.
#[derive(Clone, Copy)]
pub(crate) struct Grid {
    pub scale: [f32; 2],
    pub start: [f32; 2],
}

impl Grid {
    fn snap(self, at: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| {
            let pixel = (at[i] * self.scale[i] + self.start[i] + 0.5 + NOISE).floor();
            (pixel - self.start[i]) / self.scale[i]
        })
    }
}
