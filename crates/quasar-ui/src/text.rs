//! Shaped text integration and optional GPU text rendering for widgets.
use crate::{TextLook, TextMeasure, TextStyle, Vec2};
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
        format.wrap = quasar_text::TextWrap::Word;
        self.engine
            .borrow_mut()
            .layout(text, &format, Some(max_width))
            .ok()
    }
}

#[cfg(feature = "text-render2d")]
mod gpu {
    use super::{ShapedTextMeasure, UiTextStyles};
    use crate::paint::format_slider_value;
    use crate::paint_scope::PaintPlace;
    use crate::render2d::blended_rect;
    use crate::{Color, LayoutEntry, Rect, TextLook, TextStyle, Ui, UiNode, Widget};
    use quasar_render_2d::{
        Canvas, Color as RenderColor, Filter, Gpu, GpuTextAtlas, GraphicsResult,
        Rect as RenderRect, RenderState2D, Sprite, Textures,
    };
    use quasar_text::{AtlasConfig, GlyphCache, SharedLayout, TextLayout, TextResult};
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

    /// Shaped UI text renderer. `prepare` warms text layouts and uploads changed
    /// atlas pages; `draw_widget` appends glyph quads and editing decorations
    /// through the caller's existing `Canvas`.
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

        pub fn prepare(
            &mut self,
            state: &mut RenderState2D,
            gal: &Gpu,
            textures: &mut Textures,
            ui: &Ui,
        ) -> GraphicsResult<()> {
            let scale = ui.scale();
            for painted in ui.painted_nodes() {
                let (entry, node) = (painted.entry, painted.node);
                for (text, style, size) in self.texts(ui, node, entry, scale) {
                    let format = self.measure.styles().format(style, size);
                    let mut engine = self.engine.borrow_mut();
                    if let Ok(layout) = engine.layout(&text, &format, None) {
                        self.glyphs.warm(&mut engine, &layout);
                    }
                }
                // Wrapped labels place glyphs at different positions than the
                // single-line layout, so warm the exact layout `draw_widget`
                // will use; otherwise new lines only appear a frame later.
                if let Widget::Label {
                    text,
                    style,
                    wrap: crate::LabelWrap::Word,
                    ..
                } = &node.widget
                {
                    let size = ui.text_size(node, *style) * scale;
                    if let Some(layout) = self.measure.wrapped_layout(
                        ui.resolve_text(text),
                        *style,
                        size,
                        entry.rect.width + 0.5,
                    ) {
                        let mut engine = self.engine.borrow_mut();
                        self.glyphs.warm(&mut engine, &layout);
                    }
                }
                // Rich text draws one run per row segment; warm those runs.
                if let Widget::RichText { style, wrap, .. } = &node.widget {
                    let size = ui.text_size(node, *style) * scale;
                    let limit = match wrap {
                        crate::LabelWrap::None => f32::INFINITY,
                        crate::LabelWrap::Word | crate::LabelWrap::Shorten { .. } => {
                            entry.rect.width
                        }
                    };
                    let rich = ui.rich_layout(node, &self.measure, limit, scale);
                    for item in &rich.items {
                        let (run, look) = match &item.kind {
                            crate::widget::RichKind::Text(run, _, look) => (run, *look),
                            crate::widget::RichKind::Key(run) => (run, TextLook::PLAIN),
                            crate::widget::RichKind::Image { .. } => continue,
                        };
                        if let Some(layout) = self.measure.layout_look(run, *style, look, size) {
                            let mut engine = self.engine.borrow_mut();
                            self.glyphs.warm(&mut engine, &layout);
                        }
                    }
                }
            }
            self.gpu.sync(state, gal, textures, self.glyphs.atlas_mut())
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
            for (text, style, size) in lines {
                self.warm(text, style, TextLook::PLAIN, size);
            }
            self.gpu.sync(state, gal, textures, self.glyphs.atlas_mut())
        }

        /// Makes the glyphs of a run, for the next upload.
        pub(crate) fn warm(&mut self, text: &str, style: TextStyle, look: TextLook, size: f32) {
            if let Some(layout) = self.measure.layout_look(text, style, look, size) {
                let mut engine = self.engine.borrow_mut();
                self.glyphs.warm(&mut engine, &layout);
            }
        }

        /// Uploads what was made since the last time.
        pub(crate) fn upload(
            &mut self,
            state: &mut RenderState2D,
            gal: &Gpu,
            textures: &mut Textures,
        ) -> GraphicsResult<()> {
            self.gpu.sync(state, gal, textures, self.glyphs.atlas_mut())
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

        /// Draws all text belonging to one widget. Returns false for widgets
        /// without text so the caller can use its bitmap path.
        /// Appends one widget's glyphs and decorations; `false` when the
        /// renderer has no atlas yet (the caller falls back to the bitmap
        /// font). Uses the node's [`crate::WidgetColors`].
        pub fn draw_widget(
            &mut self,
            canvas: &mut Canvas,
            ui: &Ui,
            node: &UiNode,
            entry: &LayoutEntry,
        ) -> bool {
            let paint =
                crate::widget::Paint::new(ui.theme(), node.colors.as_ref(), node.style.as_ref());
            let place = PaintPlace::flat(entry);
            self.draw_widget_with(canvas, ui, node, entry, &place, &paint)
        }

        pub(crate) fn draw_widget_with(
            &mut self,
            canvas: &mut Canvas,
            ui: &Ui,
            node: &UiNode,
            entry: &LayoutEntry,
            place: &PaintPlace,
            paint: &crate::widget::Paint,
        ) -> bool {
            if self.gpu.page_count() == 0 {
                return false;
            }
            let theme = ui.theme();
            let scale = ui.scale();
            let rect = to_rect(entry.rect);
            let padding = theme.padding * scale;
            let font = ui.text_size(node, TextStyle::Body) * scale;
            let small = ui.text_size(node, TextStyle::Small) * scale;
            match &node.widget {
                Widget::Label {
                    text, style, wrap, ..
                } => {
                    let size = ui.text_size(node, *style) * scale;
                    let layout = match wrap {
                        // Drawn line by line, like the other cut text.
                        crate::LabelWrap::Shorten { .. } => return false,
                        crate::LabelWrap::None => self.layout(ui.resolve_text(text), *style, size),
                        crate::LabelWrap::Word => self.measure.wrapped_layout(
                            ui.resolve_text(text),
                            *style,
                            size,
                            rect.width + 0.5,
                        ),
                    };
                    let Some(layout) = layout else {
                        return true;
                    };
                    let y = rect.y + (rect.height - layout.height()).max(0.0) * 0.5;
                    self.draw_layout(canvas, &layout, rect.x, y, paint.color(*style));
                    true
                }
                Widget::Button { text, .. } => {
                    let fill = if node.state.pressed {
                        paint.button_active
                    } else if node.state.hovered || node.state.focus_t > 0.5 {
                        paint.button_hover
                    } else {
                        paint.button
                    };
                    crate::render2d::fill_rounded(canvas, entry.rect, fill, paint.radius * scale);
                    let look = (TextStyle::Body, font);
                    let text = ui.resolve_text(text);
                    let fitted = ui.fit_centered(node, &self.measure, text, look, entry.rect);
                    let color = if node.enabled || paint.text.a == 0 {
                        paint.text
                    } else {
                        theme.disabled
                    };
                    self.draw_fitted(canvas, place, &fitted, look, entry.rect, color);
                    if node.state.focus_t > 0.01 {
                        focus_border(canvas, rect, theme.focus, theme.focus_width * scale);
                    }
                    true
                }
                Widget::Slider {
                    label,
                    value,
                    min,
                    max,
                    step,
                    ..
                } => {
                    let inner = to_rect(
                        entry
                            .rect
                            .inset(crate::Edges::all(theme.control_inset * scale)),
                    );
                    let track = RenderRect::new(
                        inner.x,
                        inner.y + inner.height - 5.0 * scale,
                        inner.width,
                        4.0 * scale,
                    );
                    canvas.rect(track, render_color(paint.track));
                    let fraction = if *max > *min {
                        ((*value - *min) / (*max - *min)).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    canvas.rect(
                        RenderRect::new(track.x, track.y, track.width * fraction, track.height),
                        render_color(paint.fill),
                    );
                    let knob = 6.0 * scale;
                    canvas.rect(
                        RenderRect::new(
                            track.x + track.width * fraction - knob * 0.5,
                            track.y - knob * 0.5,
                            knob,
                            knob,
                        ),
                        render_color(if node.state.focus_t > 0.5 {
                            theme.focus
                        } else {
                            paint.accent
                        }),
                    );
                    let label = ui.resolve_text(label);
                    if node.slider.centered {
                        let look = (TextStyle::Body, font);
                        let fitted = ui.fit_centered(node, &self.measure, label, look, entry.rect);
                        let color = if node.enabled || paint.text.a == 0 {
                            paint.text
                        } else {
                            theme.disabled
                        };
                        self.draw_fitted(canvas, place, &fitted, look, entry.rect, color);
                    } else {
                        let look = (TextStyle::Small, small);
                        let value_text = format_slider_value(*value, *step);
                        let inner: Rect = inner.into();
                        let room = ui.slider_label_room(&self.measure, inner, &value_text, small);
                        let fitted =
                            ui.fit_text(node, &self.measure, label, look, inner.x, room, false);
                        // Without height it stays at the top.
                        let top = Rect::new(inner.x, inner.y, inner.width, 0.0);
                        self.draw_fitted(canvas, place, &fitted, look, top, paint.dim_text);
                        if let Some(layout) = self.layout(&value_text, look.0, small) {
                            let x = inner.right() - layout.width();
                            self.draw_layout(canvas, &layout, x, inner.y, paint.text);
                        }
                    }
                    let _ = (min, max);
                    if node.state.focus_t > 0.01 {
                        focus_border(canvas, rect, theme.focus, theme.focus_width * scale);
                    }
                    true
                }
                Widget::Checkbox { label, checked, .. } => {
                    let box_size = (rect.height - 4.0 * scale).max(8.0);
                    let box_rect =
                        RenderRect::new(rect.x, rect.y + 2.0 * scale, box_size, box_size);
                    canvas.rect(box_rect, render_color(paint.track));
                    if *checked {
                        canvas.rect(
                            RenderRect::new(
                                box_rect.x + 3.0 * scale,
                                box_rect.y + 3.0 * scale,
                                (box_size - 6.0 * scale).max(1.0),
                                (box_size - 6.0 * scale).max(1.0),
                            ),
                            render_color(paint.fill),
                        );
                    }
                    let look = (TextStyle::Body, font);
                    let x = rect.x + box_size + 6.0 * scale;
                    let width = (entry.rect.right() - x).max(0.0);
                    let room = Rect::new(x, rect.y, width, rect.height);
                    let label = ui.resolve_text(label);
                    let fitted = ui.fit_text(node, &self.measure, label, look, x, room, false);
                    self.draw_fitted(canvas, place, &fitted, look, entry.rect, paint.text);
                    if node.state.focus_t > 0.01 {
                        focus_border(canvas, rect, theme.focus, theme.focus_width * scale);
                    }
                    true
                }
                Widget::Select {
                    label,
                    options,
                    selected,
                    ..
                } => {
                    crate::render2d::fill_rounded(
                        canvas,
                        entry.rect,
                        paint.button,
                        paint.radius * scale,
                    );
                    if let Some(layout) = self.layout(ui.resolve_text(label), TextStyle::Body, font)
                    {
                        self.draw_layout(
                            canvas,
                            &layout,
                            rect.x + padding,
                            rect.y + padding,
                            paint.text,
                        );
                    }
                    // A down-pointing chevron says the options open in a list.
                    let chevron = 14.0 * scale;
                    for step in 0..4 {
                        let half = (4.0 - step as f32) * scale;
                        canvas.rect(
                            RenderRect::new(
                                rect.x + rect.width - padding - 4.0 * scale - half,
                                rect.y + rect.height * 0.5 - 2.0 * scale
                                    + step as f32 * 1.5 * scale,
                                half * 2.0,
                                1.5 * scale,
                            ),
                            render_color(paint.dim_text),
                        );
                    }
                    if let Some(option) = options.get(*selected)
                        && let Some(layout) =
                            self.layout(ui.resolve_text(option), TextStyle::Body, font)
                    {
                        self.draw_layout(
                            canvas,
                            &layout,
                            rect.x + rect.width - layout.width() - padding - chevron,
                            rect.y + padding,
                            paint.accent,
                        );
                    }
                    if node.state.focus_t > 0.01 {
                        focus_border(canvas, rect, theme.focus, theme.focus_width * scale);
                    }
                    true
                }
                Widget::Tabs { tabs, selected, .. } => {
                    let width = rect.width / tabs.len().max(1) as f32;
                    for (index, tab) in tabs.iter().enumerate() {
                        let tab_rect = RenderRect::new(
                            rect.x + index as f32 * width,
                            rect.y,
                            width,
                            rect.height,
                        );
                        if index == *selected {
                            canvas.rect(tab_rect, render_color(theme.selection));
                        }
                        let look = (TextStyle::Body, font);
                        let (text, tab_rect) = (ui.resolve_text(tab), tab_rect.into());
                        let fitted = ui.fit_centered(node, &self.measure, text, look, tab_rect);
                        let color = if index == *selected {
                            paint.accent
                        } else {
                            paint.dim_text
                        };
                        self.draw_fitted(canvas, place, &fitted, look, tab_rect, color);
                    }
                    if node.state.focus_t > 0.01 {
                        focus_border(canvas, rect, theme.focus, theme.focus_width * scale);
                    }
                    true
                }
                Widget::TextInput {
                    text,
                    placeholder,
                    cursor,
                    anchor,
                    password,
                    ..
                } => {
                    canvas.rect(rect, render_color(paint.track));
                    let empty = text.is_empty();
                    let value = if empty {
                        ui.resolve_text(placeholder).to_owned()
                    } else if *password {
                        "*".repeat(text.chars().count())
                    } else {
                        text.clone()
                    };
                    let Some(layout) = self.layout(&value, TextStyle::Body, font) else {
                        return true;
                    };
                    let inner = RenderRect::new(
                        rect.x + padding,
                        rect.y + padding * 0.5,
                        (rect.width - padding * 2.0).max(1.0),
                        (rect.height - padding).max(1.0),
                    );
                    canvas.set_clip(Some(place.clip_to(inner.into()).into()));
                    let scroll = node.text_scroll;
                    let origin_x = inner.x - scroll;
                    let origin_y = rect.y + (rect.height - layout.height()).max(0.0) * 0.5;
                    let color = if empty {
                        paint.dim_text.lerp(paint.track, 0.45)
                    } else {
                        paint.text
                    };
                    let selected = (!empty && node.state.focus_t > 0.01)
                        .then(|| layout.selection_rects(*anchor, *cursor));
                    let select = |canvas: &mut Canvas| {
                        for part in selected.iter().flatten() {
                            let x = origin_x + part.x;
                            let y = origin_y + part.y;
                            let rect = RenderRect::new(x, y, part.width, part.height);
                            blended_rect(canvas, rect, theme.selection_look());
                        }
                    };
                    let over = theme.text_selection.over_text;
                    if !over {
                        select(canvas);
                    }
                    self.draw_layout(canvas, &layout, origin_x, origin_y, color);
                    if over {
                        select(canvas);
                    }
                    if node.state.focus_t > 0.5 && ui.caret_visible(node.id) {
                        let caret = layout.caret(*cursor);
                        let rect = RenderRect::new(
                            origin_x + caret.x,
                            origin_y + caret.top,
                            1.0,
                            caret.height.max(1.0),
                        );
                        blended_rect(canvas, rect, theme.caret_look());
                        if !node.preedit.is_empty()
                            && let Some(preedit) = self.layout(&node.preedit, TextStyle::Body, font)
                        {
                            let x = origin_x + caret.x;
                            self.draw_layout(canvas, &preedit, x, origin_y, paint.accent);
                            canvas.rect(
                                RenderRect::new(
                                    x,
                                    origin_y + caret.top + preedit.height() - 1.0,
                                    preedit.width(),
                                    1.0,
                                ),
                                RenderColor([paint.accent.r, paint.accent.g, paint.accent.b, 220]),
                            );
                        }
                    }
                    canvas.set_clip(Some(place.clip().into()));
                    if node.state.focus_t > 0.01 {
                        focus_border(canvas, rect, theme.focus, theme.focus_width * scale);
                    }
                    true
                }
                Widget::Progress { label, value, max } => {
                    canvas.rect(rect, render_color(paint.track));
                    let fill = ui.progress_fill(entry.rect, *value, *max);
                    canvas.rect(to_rect(fill), render_color(paint.fill));
                    if let Some(layout) =
                        self.layout(ui.resolve_text(label), TextStyle::Small, small)
                    {
                        self.draw_layout(
                            canvas,
                            &layout,
                            rect.x + padding,
                            rect.y + padding,
                            paint.text,
                        );
                    }
                    true
                }
                Widget::List {
                    items,
                    selected,
                    scroll,
                    ..
                } => {
                    canvas.rect(rect, render_color(theme.panel));
                    let row = theme.row_height * scale;
                    let visible = crate::ui::list_visible_rows(rect.height, row);
                    for (index, item) in items.iter().enumerate().skip(*scroll).take(visible) {
                        let row_rect = RenderRect::new(
                            rect.x,
                            rect.y + (index - *scroll) as f32 * row,
                            rect.width,
                            row,
                        );
                        if index == *selected {
                            canvas.rect(row_rect, render_color(theme.selection));
                        }
                        let shown = crate::shorten_text(
                            &self.measure,
                            ui.resolve_text(item),
                            TextStyle::Body,
                            font,
                            rect.width - padding * 2.0,
                        );
                        if let Some(layout) = self.layout(&shown, TextStyle::Body, font) {
                            let y = rect.y
                                + (index - *scroll) as f32 * row
                                + (row - layout.height()).max(0.0) * 0.5;
                            self.draw_layout(canvas, &layout, rect.x + padding, y, paint.text);
                        }
                    }
                    if node.state.focus_t > 0.01 {
                        focus_border(canvas, rect, theme.focus, theme.focus_width * scale);
                    }
                    true
                }
                Widget::Binding { label, value, .. } => {
                    crate::render2d::fill_rounded(
                        canvas,
                        entry.rect,
                        paint.button,
                        paint.radius * scale,
                    );
                    if let Some(layout) = self.layout(ui.resolve_text(label), TextStyle::Body, font)
                    {
                        self.draw_layout(
                            canvas,
                            &layout,
                            rect.x + padding,
                            rect.y + padding,
                            paint.text,
                        );
                    }
                    if let Some(layout) = self.layout(value, TextStyle::Body, font) {
                        self.draw_layout(
                            canvas,
                            &layout,
                            rect.x + rect.width - layout.width() - padding,
                            rect.y + padding,
                            paint.accent,
                        );
                    }
                    if node.state.focus_t > 0.01 {
                        focus_border(canvas, rect, theme.focus, theme.focus_width * scale);
                    }
                    true
                }
                _ => false,
            }
        }

        /// Exactly the runs that will be painted.
        fn painted_texts(
            &self,
            ui: &Ui,
            node: &UiNode,
            entry: &LayoutEntry,
        ) -> Vec<(String, TextStyle, f32)> {
            let mut commands = Vec::new();
            ui.paint_widget(node, entry, &self.measure, &mut commands);
            commands
                .into_iter()
                .filter_map(|command| match command {
                    crate::PaintCommand::Text {
                        text, size, style, ..
                    } => Some((text, style, size)),
                    _ => None,
                })
                .collect()
        }

        fn texts(
            &self,
            ui: &Ui,
            node: &UiNode,
            entry: &LayoutEntry,
            scale: f32,
        ) -> Vec<(String, TextStyle, f32)> {
            let font = ui.text_size(node, TextStyle::Body) * scale;
            let small = ui.text_size(node, TextStyle::Small) * scale;
            if node.slider.centered
                || matches!(node.text_overflow, crate::TextOverflow::Shorten { .. })
            {
                return self.painted_texts(ui, node, entry);
            }
            match &node.widget {
                Widget::Label { .. } | Widget::Button { .. } if node.icon.is_some() => {
                    self.painted_texts(ui, node, entry)
                }
                Widget::Label {
                    wrap: crate::LabelWrap::Shorten { .. },
                    ..
                }
                | Widget::NumberInput { .. }
                | Widget::TextArea { .. }
                | Widget::Section { .. } => self.painted_texts(ui, node, entry),
                Widget::Label { text, style, .. } => vec![(
                    ui.resolve_text(text).to_owned(),
                    *style,
                    ui.text_size(node, *style) * scale,
                )],
                Widget::Button { text, .. } => {
                    vec![(ui.resolve_text(text).to_owned(), TextStyle::Body, font)]
                }
                Widget::Slider {
                    label, value, step, ..
                } => vec![
                    (ui.resolve_text(label).to_owned(), TextStyle::Small, small),
                    (format_slider_value(*value, *step), TextStyle::Small, small),
                ],
                Widget::Checkbox { label, .. } => {
                    vec![(ui.resolve_text(label).to_owned(), TextStyle::Body, font)]
                }
                Widget::Select {
                    label,
                    options,
                    selected,
                    ..
                } => {
                    let mut texts =
                        vec![(ui.resolve_text(label).to_owned(), TextStyle::Body, font)];
                    if let Some(option) = options.get(*selected) {
                        texts.push((ui.resolve_text(option).to_owned(), TextStyle::Body, font));
                    }
                    texts
                }
                Widget::Tabs { tabs, .. } => tabs
                    .iter()
                    .map(|tab| (ui.resolve_text(tab).to_owned(), TextStyle::Body, font))
                    .collect(),
                Widget::TextInput {
                    text,
                    placeholder,
                    password,
                    ..
                } => {
                    let mut texts = Vec::new();
                    if text.is_empty() {
                        texts.push((
                            ui.resolve_text(placeholder).to_owned(),
                            TextStyle::Body,
                            font,
                        ));
                    } else {
                        texts.push((
                            if *password {
                                "*".repeat(text.chars().count())
                            } else {
                                text.clone()
                            },
                            TextStyle::Body,
                            font,
                        ));
                    }
                    if !node.preedit.is_empty() {
                        texts.push((node.preedit.clone(), TextStyle::Body, font));
                    }
                    texts
                }
                Widget::Progress { label, .. } => {
                    vec![(ui.resolve_text(label).to_owned(), TextStyle::Small, small)]
                }
                Widget::List { .. } if node.rows.is_some() => self.painted_texts(ui, node, entry),
                Widget::List { items, scroll, .. } => {
                    let row = ui.theme().row_height * scale;
                    let visible = crate::ui::list_visible_rows(entry.rect.height, row);
                    let room = entry.rect.width - ui.theme().padding * scale * 2.0;
                    let shown = |item| {
                        let text = ui.resolve_text(item);
                        crate::shorten_text(&self.measure, text, TextStyle::Body, font, room)
                    };
                    items
                        .iter()
                        .skip(*scroll)
                        .take(visible)
                        .map(|item| (shown(item), TextStyle::Body, font))
                        .collect()
                }
                Widget::Binding { label, value, .. } => vec![
                    (ui.resolve_text(label).to_owned(), TextStyle::Body, font),
                    (value.clone(), TextStyle::Body, font),
                ],
                _ => Vec::new(),
            }
        }

        fn layout(&self, text: &str, style: TextStyle, size: f32) -> Option<SharedLayout> {
            let format = self.measure.styles().format(style, size);
            self.engine.borrow_mut().layout(text, &format, None).ok()
        }

        /// A text that fits, or is cut or slides, in the middle of `rect`'s
        /// height.
        fn draw_fitted(
            &mut self,
            canvas: &mut Canvas,
            place: &PaintPlace,
            fitted: &crate::overflow::Fitted<'_>,
            (style, size): (TextStyle, f32),
            rect: Rect,
            color: Color,
        ) {
            let Some(layout) = self.layout(&fitted.text, style, size) else {
                return;
            };
            if let Some(clip) = fitted.clip {
                canvas.set_clip(Some(place.clip_to(clip).into()));
            }
            let y = rect.y + (rect.height - layout.height()).max(0.0) * 0.5;
            self.draw_layout(canvas, &layout, fitted.x, y, color);
            if fitted.clip.is_some() {
                canvas.set_clip(Some(place.clip().into()));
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

    fn to_rect(rect: Rect) -> RenderRect {
        RenderRect::new(rect.x, rect.y, rect.width, rect.height)
    }

    fn render_color(color: Color) -> RenderColor {
        RenderColor([color.r, color.g, color.b, color.a])
    }

    fn focus_border(canvas: &mut Canvas, rect: RenderRect, color: Color, width: f32) {
        let color = render_color(color);
        canvas.rect(RenderRect::new(rect.x, rect.y, rect.width, width), color);
        canvas.rect(
            RenderRect::new(rect.x, rect.y + rect.height - width, rect.width, width),
            color,
        );
        canvas.rect(RenderRect::new(rect.x, rect.y, width, rect.height), color);
        canvas.rect(
            RenderRect::new(rect.x + rect.width - width, rect.y, width, rect.height),
            color,
        );
    }
}
#[cfg(feature = "text-render2d")]
pub(crate) use gpu::RunTop;
#[cfg(feature = "text-render2d")]
pub use gpu::{TextRenderer, TextRendererOptions};
