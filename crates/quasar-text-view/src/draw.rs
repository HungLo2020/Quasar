//! Drawing a view on a `quasar-render-2d` canvas (feature `render-2d`).
use crate::{Paint, SharedFonts};
use quasar_frame::{Gpu, GraphicsResult};
use quasar_render_2d::{Canvas, Color, GpuTextAtlas, Rect, RenderState2D, Textures};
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
        let mut engine = self.fonts.lock().unwrap_or_else(|e| e.into_inner());
        (self.pages).prepare(state, gpu, textures, &mut self.glyphs, |glyphs| {
            for paint in paints.iter().copied().flatten() {
                if let Paint::Glyph { glyph, color } = paint {
                    glyphs.quad(&mut engine, glyph, *color);
                }
            }
        })
    }

    /// Draws one view. Clip the canvas to the view first.
    pub fn draw(&mut self, canvas: &mut Canvas, paint: &[Paint]) {
        let mut engine = self.fonts.lock().unwrap_or_else(|e| e.into_inner());
        for paint in paint {
            match paint {
                Paint::Fill { rect, color } => {
                    let [x, y, width, height] = *rect;
                    canvas.rect(Rect::new(x, y, width, height), Color(*color));
                }
                Paint::Glyph { glyph, color } => {
                    let quad = self.glyphs.quad(&mut engine, glyph, *color);
                    self.pages.draw(canvas, quad);
                }
            }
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
