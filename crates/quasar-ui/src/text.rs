//! Shaped text integration and optional GPU text rendering for widgets.
use crate::{LabelWrap, TextLook, TextMeasure, TextStyle, Vec2};
use quasar_text::{SharedLayout, TextEngine, TextStyle as TextFormat};
use std::cell::RefCell;
use std::rc::Rc;

/// Font attributes for one semantic UI text style.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFaceStyle {
    pub family: Option<String>,
    pub weight: u16,
    pub italic: bool,
    /// Multiplier applied to the physical font size for line spacing.
    pub line_height: f32,
}

impl FontFaceStyle {
    pub fn new() -> Self {
        Self {
            family: None,
            weight: 400,
            italic: false,
            line_height: 1.25,
        }
    }

    pub fn family(mut self, family: impl Into<String>) -> Self {
        self.family = Some(family.into());
        self
    }

    pub fn weight(mut self, weight: u16) -> Self {
        self.weight = weight;
        self
    }

    pub fn italic(mut self, italic: bool) -> Self {
        self.italic = italic;
        self
    }

    pub fn line_height(mut self, line_height: f32) -> Self {
        self.line_height = line_height;
        self
    }
}

impl Default for FontFaceStyle {
    fn default() -> Self {
        Self::new()
    }
}

/// Semantic mapping from [`crate::TextStyle`] to shaped font attributes.
#[derive(Clone, Debug, PartialEq)]
pub struct UiTextStyles {
    pub body: FontFaceStyle,
    pub heading: FontFaceStyle,
    pub small: FontFaceStyle,
    pub dim: FontFaceStyle,
}

impl UiTextStyles {
    pub fn new(family: impl Into<String>) -> Self {
        let family = family.into();
        let base = FontFaceStyle::new().family(family);
        Self {
            body: base.clone(),
            heading: base.clone().weight(700),
            small: base.clone(),
            dim: base,
        }
    }

    pub fn plain() -> Self {
        Self {
            body: FontFaceStyle::new(),
            heading: FontFaceStyle::new().weight(700),
            small: FontFaceStyle::new(),
            dim: FontFaceStyle::new(),
        }
    }

    pub fn for_style(&self, style: TextStyle) -> &FontFaceStyle {
        match style {
            TextStyle::Body => &self.body,
            TextStyle::Heading => &self.heading,
            TextStyle::Small => &self.small,
            TextStyle::Dim => &self.dim,
        }
    }

    pub fn format(&self, style: TextStyle, size: f32) -> TextFormat {
        let face = self.for_style(style);
        TextFormat {
            family: face.family.clone(),
            size,
            line_height: (size * face.line_height).max(size),
            weight: face.weight,
            italic: face.italic,
            align: quasar_text::TextAlign::Start,
            wrap: quasar_text::TextWrap::None,
            ..TextFormat::default()
        }
    }

    /// [`Self::format`] for a run with a look of its own. Bold is weight 700,
    /// or more if the style is that heavy already. The lines of underlined and
    /// struck text are not part of the shaped text.
    pub fn format_look(&self, style: TextStyle, look: TextLook, size: f32) -> TextFormat {
        let mut format = self.format(style, size);
        if look.bold {
            format.weight = format.weight.max(700);
        }
        format.italic |= look.italic;
        format
    }
}

/// `TextMeasure` backed by a shared [`TextEngine`] and UI style map.
///
/// The same handle can be cloned for the renderer, so layout measurement,
/// hit-testing, caret placement and glyph rasterization use one font database
/// and one shaping cache.
#[derive(Clone)]
pub struct ShapedTextMeasure {
    engine: Rc<RefCell<TextEngine>>,
    styles: UiTextStyles,
}

impl ShapedTextMeasure {
    pub fn new(engine: Rc<RefCell<TextEngine>>, styles: UiTextStyles) -> Self {
        Self { engine, styles }
    }

    pub fn engine(&self) -> Rc<RefCell<TextEngine>> {
        self.engine.clone()
    }

    pub fn styles(&self) -> &UiTextStyles {
        &self.styles
    }

    pub fn layout(
        &self,
        text: &str,
        style: TextStyle,
        size: f32,
        width: Option<f32>,
    ) -> Option<SharedLayout> {
        let format = self.styles.format(style, size);
        self.engine.borrow_mut().layout(text, &format, width).ok()
    }

    /// One line of a run with a look of its own.
    pub(crate) fn layout_look(
        &self,
        text: &str,
        style: TextStyle,
        look: TextLook,
        size: f32,
    ) -> Option<SharedLayout> {
        let format = self.styles.format_look(style, look, size);
        self.engine.borrow_mut().layout(text, &format, None).ok()
    }

    fn layout_or_empty(&self, text: &str, style: TextStyle, size: f32) -> Option<SharedLayout> {
        self.layout(text, style, size, None)
    }
}

impl TextMeasure for ShapedTextMeasure {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        self.measure_style(text, TextStyle::Body, size)
    }

    fn measure_style(&self, text: &str, style: TextStyle, size: f32) -> Vec2 {
        self.measure_look(text, style, TextLook::PLAIN, size)
    }

    fn measure_look(&self, text: &str, style: TextStyle, look: TextLook, size: f32) -> Vec2 {
        if let Some(layout) = self.layout_look(text, style, look, size) {
            Vec2::new(layout.width(), layout.height())
        } else {
            Vec2::new(text.chars().count() as f32 * size * 0.6, size)
        }
    }

    fn caret_index(&self, text: &str, style: TextStyle, size: f32, x: f32) -> Option<usize> {
        let layout = self.layout_or_empty(text, style, size)?;
        Some(layout.hit(x, 1.0).min(layout.char_count()))
    }

    fn caret_x(&self, text: &str, style: TextStyle, size: f32, index: usize) -> Option<f32> {
        let layout = self.layout_or_empty(text, style, size)?;
        Some(layout.caret(index).x)
    }

    fn previous_boundary(&self, text: &str, index: usize) -> usize {
        self.layout_or_empty(text, TextStyle::Body, 16.0)
            .map_or_else(
                || index.min(text.chars().count()).saturating_sub(1),
                |layout| layout.previous_boundary(index),
            )
    }

    fn next_boundary(&self, text: &str, index: usize) -> usize {
        self.layout_or_empty(text, TextStyle::Body, 16.0)
            .map_or_else(
                || (index + 1).min(text.chars().count()),
                |layout| layout.next_boundary(index),
            )
    }

    fn wrap_lines(&self, text: &str, style: TextStyle, size: f32, max_width: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for paragraph in text.split('\n') {
            let layout = (max_width.is_finite() && max_width > 0.0)
                .then(|| self.wrapped_layout(paragraph, style, size, max_width))
                .flatten();
            let Some(layout) = layout else {
                lines.push(paragraph.to_owned());
                continue;
            };
            for line in layout.lines() {
                let chars = paragraph.chars().skip(line.char_range.start);
                let line: String = chars.take(line.char_range.len()).collect();
                lines.push(line.trim_end().to_owned());
            }
        }
        lines
    }

    fn measure_wrapped(&self, text: &str, style: TextStyle, size: f32, max_width: f32) -> Vec2 {
        if !max_width.is_finite() || max_width <= 0.0 {
            return self.measure_style(text, style, size);
        }
        match self.wrapped_layout(text, style, size, max_width) {
            Some(layout) => Vec2::new(layout.width(), layout.height()),
            None => self.measure_style(text, style, size),
        }
    }
}

impl ShapedTextMeasure {
    /// Shaped layout with word wrapping at `max_width` physical units.
    pub fn wrapped_layout(
        &self,
        text: &str,
        style: TextStyle,
        size: f32,
        max_width: f32,
    ) -> Option<SharedLayout> {
        let mut format = self.styles.format(style, size);
        format.wrap = LabelWrap::Word.into();
        self.engine
            .borrow_mut()
            .layout(text, &format, Some(max_width))
            .ok()
    }
}

#[cfg(feature = "text-render2d")]
mod gpu {
    use super::{ShapedTextMeasure, UiTextStyles};
    use crate::{Color, PaintCommand, TextLook, TextStyle, Ui};
    use quasar_render_2d::{
        Canvas, Color as RenderColor, Filter, Gpu, GpuTextAtlas, GraphicsResult,
        Rect as RenderRect, RenderState2D, Sprite, Textures,
    };
    use quasar_text::{AtlasConfig, GlyphCache, TextLayout, TextResult};
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
    pub struct TextRendererOptions {
        pub atlas: AtlasConfig,
    }

    /// What the `y` a run is drawn at stands for.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(crate) enum RunTop {
        /// The top of its first line.
        Line,
        /// The line its letters stand on.
        Base,
    }

    /// A text with its style, look and size in pixels.
    pub(crate) type Run<'a> = (&'a str, TextStyle, TextLook, f32);

    /// Draws text in shaped fonts, for [`crate::UiRenderer::enable_text`] and
    /// for text that belongs to no widget ([`Self::draw_line`]). The glyphs
    /// have to be in its textures by then: [`Self::prepare`] and
    /// [`Self::prepare_lines`] see to that.
    pub struct TextRenderer {
        measure: ShapedTextMeasure,
        engine: Rc<RefCell<quasar_text::TextEngine>>,
        glyphs: GlyphCache,
        gpu: GpuTextAtlas,
    }

    impl TextRenderer {
        pub fn new(
            engine: Rc<RefCell<quasar_text::TextEngine>>,
            styles: UiTextStyles,
            options: TextRendererOptions,
        ) -> TextResult<Self> {
            engine.borrow_mut().set_layout_cache_capacity(4096);
            Ok(Self {
                measure: ShapedTextMeasure::new(engine.clone(), styles),
                engine,
                glyphs: GlyphCache::new(options.atlas)?,
                gpu: GpuTextAtlas::new(),
            })
        }

        pub fn measure(&self) -> ShapedTextMeasure {
            self.measure.clone()
        }

        pub fn measure_ref(&self) -> &ShapedTextMeasure {
            &self.measure
        }

        pub fn glyphs(&self) -> &GlyphCache {
            &self.glyphs
        }

        /// Target pixels per unit of the canvas, for a canvas with a
        /// projection ([`quasar_text::GlyphCache::set_density`]): text then
        /// stays sharp however much larger the interface is drawn.
        pub fn set_density(&mut self, density: f32) {
            self.glyphs.set_density(density);
        }

        pub fn gpu(&self) -> &GpuTextAtlas {
            &self.gpu
        }

        /// Gets the glyphs of an interface into the textures. Call it once a
        /// frame, after the update and before drawing.
        pub fn prepare(
            &mut self,
            state: &mut RenderState2D,
            gal: &Gpu,
            textures: &mut Textures,
            ui: &Ui,
        ) -> GraphicsResult<()> {
            let commands = ui.paint_list(&self.measure);
            let runs = commands.iter().filter_map(|command| match command {
                PaintCommand::Text {
                    text,
                    size,
                    style,
                    look,
                    ..
                } => Some((text.as_str(), *style, *look, *size)),
                _ => None,
            });
            self.prepare_runs(state, gal, textures, runs)
        }

        /// Gets lines ready for [`Self::draw_line`], each with its style and
        /// size in pixels. For text that belongs to no widget, such as names
        /// in a scene.
        pub fn prepare_lines<'a>(
            &mut self,
            state: &mut RenderState2D,
            gal: &Gpu,
            textures: &mut Textures,
            lines: impl IntoIterator<Item = (&'a str, TextStyle, f32)>,
        ) -> GraphicsResult<()> {
            let plain = |(text, style, size)| (text, style, TextLook::PLAIN, size);
            self.prepare_runs(state, gal, textures, lines.into_iter().map(plain))
        }

        pub(crate) fn prepare_runs<'a>(
            &mut self,
            state: &mut RenderState2D,
            gal: &Gpu,
            textures: &mut Textures,
            runs: impl Iterator<Item = Run<'a>>,
        ) -> GraphicsResult<()> {
            let runs: Vec<_> = runs.collect();
            self.warm(&runs);
            if self.glyphs.atlas().is_full() {
                // Room for what shows now; the rest comes back when it does.
                self.glyphs.clear();
                self.warm(&runs);
            }
            self.gpu.sync(state, gal, textures, self.glyphs.atlas_mut())
        }

        fn warm(&mut self, runs: &[Run]) {
            for &(text, style, look, size) in runs {
                if let Some(layout) = self.measure.layout_look(text, style, look, size) {
                    let mut engine = self.engine.borrow_mut();
                    self.glyphs.warm(&mut engine, &layout);
                }
            }
        }

        /// Draws a line that [`Self::prepare_lines`] got ready, with its top
        /// left corner at `at`.
        pub fn draw_line(
            &mut self,
            canvas: &mut Canvas,
            (text, style, size): (&str, TextStyle, f32),
            at: [f32; 2],
            color: Color,
        ) {
            if self.ready() {
                let look = TextLook::PLAIN;
                self.draw_run(canvas, text, (style, look, size), at, RunTop::Line, color);
            }
        }

        /// Whether shaped glyphs can be drawn (an atlas page exists).
        pub(crate) fn ready(&self) -> bool {
            self.gpu.page_count() > 0
        }

        /// Draws one shaped run from `at` on.
        pub(crate) fn draw_run(
            &mut self,
            canvas: &mut Canvas,
            text: &str,
            (style, look, size): (TextStyle, TextLook, f32),
            [x, y]: [f32; 2],
            top: RunTop,
            color: Color,
        ) {
            let Some(layout) = self.measure.layout_look(text, style, look, size) else {
                return;
            };
            let base = |line: &quasar_text::Line| line.baseline;
            let y = match (top, layout.lines().first().map(base)) {
                (RunTop::Base, Some(base)) => y - base,
                _ => y,
            };
            self.draw_layout(canvas, &layout, x, y, color);
            if !look.underline && !look.strike {
                return;
            }
            let thick = (size / 14.0).round().max(1.0);
            let lines = [(look.underline, size * 0.12), (look.strike, size * -0.3)];
            for line in layout.lines() {
                for (_, down) in lines.iter().filter(|(drawn, _)| *drawn) {
                    let top = (y + line.baseline + down).round();
                    let rect = RenderRect::new(x, top, line.width, thick);
                    canvas.rect(rect, render_color(color));
                }
            }
        }

        fn draw_layout(
            &mut self,
            canvas: &mut Canvas,
            layout: &TextLayout,
            x: f32,
            y: f32,
            color: Color,
        ) {
            let tint = [color.r, color.g, color.b, color.a];
            let mut engine = self.engine.borrow_mut();
            let frame = self.glyphs.frame(&mut engine, layout, tint);
            drop(engine);
            for quad in frame.quads {
                let Some(texture) = self.gpu.texture_id(quad.page) else {
                    continue;
                };
                let mut sprite = Sprite::new(
                    texture,
                    RenderRect::new(
                        x + quad.destination[0],
                        y + quad.destination[1],
                        quad.destination[2],
                        quad.destination[3],
                    ),
                );
                sprite.source = Some(RenderRect::new(
                    quad.source[0],
                    quad.source[1],
                    quad.source[2],
                    quad.source[3],
                ));
                sprite.tint = RenderColor(quad.color);
                sprite.filter = Some(Filter::Linear);
                canvas.sprite(sprite);
            }
        }
    }

    fn render_color(color: Color) -> RenderColor {
        RenderColor([color.r, color.g, color.b, color.a])
    }
}
#[cfg(feature = "text-render2d")]
pub(crate) use gpu::RunTop;
#[cfg(feature = "text-render2d")]
pub use gpu::{TextRenderer, TextRendererOptions};
