//! Drawing a view on a `quasar-render-2d` canvas (feature `render-2d`).
use crate::{Paint, SharedFonts};
use quasar_frame::{Gpu, GraphicsResult};
use quasar_render_2d::{
    Canvas, Color, Filter, GpuTextAtlas, Rect, RenderState2D, Sprite, Textures,
};
use quasar_text::{AtlasConfig, GlyphCache, TextResult};

/// Draws what [`crate::TextView::paint`] gives. One painter serves every
/// view with the same fonts: [`TextViewPainter::prepare`] it with all they
/// draw in a frame, then [`TextViewPainter::draw`] each.
#[derive(Debug)]
pub struct TextViewPainter {
    fonts: SharedFonts,
    glyphs: GlyphCache,
    pages: GpuTextAtlas,
}

impl TextViewPainter {
    /// `fonts` are the views' ([`crate::TextView::fonts`]).
    pub fn new(fonts: SharedFonts) -> TextResult<Self> {
        Ok(Self {
            fonts,
            glyphs: GlyphCache::new(AtlasConfig::default())?,
            pages: GpuTextAtlas::new(),
        })
    }

    /// Target pixels per unit of the canvas, for a canvas with a projection
    /// (see [`GlyphCache::set_density`]), so that the text stays sharp.
    pub fn set_density(&mut self, density: f32) {
        self.glyphs.set_density(density);
    }

    /// Draws new glyphs into the textures. Call once a frame, before
    /// drawing.
    pub fn prepare(
        &mut self,
        state: &mut RenderState2D,
        gpu: &Gpu,
        textures: &mut Textures,
        paints: &[&[Paint]],
    ) -> GraphicsResult<()> {
        self.warm(paints);
        if self.glyphs.atlas().is_full() {
            // Room for what shows now; the rest comes back when it does.
            self.glyphs.clear();
            self.warm(paints);
        }
        self.pages
            .sync(state, gpu, textures, self.glyphs.atlas_mut())
    }

    fn warm(&mut self, paints: &[&[Paint]]) {
        let mut engine = self.fonts.lock().unwrap_or_else(|e| e.into_inner());
        for paint in paints.iter().copied().flatten() {
            if let Paint::Glyph { glyph, color } = paint {
                self.glyphs.quad(&mut engine, glyph, *color);
            }
        }
    }

    /// Draws one view. Clip the canvas to the view first.
    pub fn draw(&mut self, canvas: &mut Canvas, paint: &[Paint]) {
        let mut engine = self.fonts.lock().unwrap_or_else(|e| e.into_inner());
        let rect = |r: [f32; 4]| Rect::new(r[0], r[1], r[2], r[3]);
        for paint in paint {
            let (glyph, color) = match paint {
                Paint::Fill { rect: r, color } => {
                    canvas.rect(rect(*r), Color(*color));
                    continue;
                }
                Paint::Glyph { glyph, color } => (glyph, *color),
            };
            let Some(quad) = self.glyphs.quad(&mut engine, glyph, color) else {
                continue;
            };
            let Some(texture) = self.pages.texture_id(quad.page) else {
                continue;
            };
            let mut sprite = Sprite::new(texture, rect(quad.destination));
            sprite.source = Some(rect(quad.source));
            sprite.tint = Color(quad.color);
            sprite.filter = Some(Filter::Nearest);
            canvas.sprite(sprite);
        }
    }

    /// Frees the textures. Call before dropping the render state.
    pub fn release(
        &mut self,
        state: &mut RenderState2D,
        gpu: &Gpu,
        textures: &mut Textures,
    ) -> GraphicsResult<()> {
        self.pages.release(state, gpu, textures)
    }
}
