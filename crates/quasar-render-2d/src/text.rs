//! GPU upload adapter for `quasar-text` CPU glyph atlases.
//!
//! The text crate owns shaping, rasterization, atlas packing and quads. This
//! module maps its pages onto persistent `DynamicTexture` objects on the
//! caller's `RenderState2D` and draws the quads from them. Unchanged pages are
//! never uploaded again.
use crate::{Canvas, Color, Filter, Rect, Sprite, TextureId, Textures};
use quasar_frame::{Gpu, GraphicsResult};
use quasar_text::{GlyphAtlas, GlyphCache, TextQuad};

/// Upload counters for one or more `sync` calls.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TextUploadStats {
    pub pages_created: u64,
    pub uploads: u64,
    pub upload_bytes: u64,
}

/// Persistent GPU pages for a CPU glyph atlas.
///
/// Pages are created lazily on the caller's `RenderState2D`; their
/// `TextureId` is stable for the life of the page. `sync` uploads only pages
/// whose `GlyphAtlas` version changed since the previous call.
#[derive(Debug, Default)]
pub struct GpuTextAtlas {
    pages: Vec<crate::DynamicTexture>,
    versions: Vec<u64>,
    stats: TextUploadStats,
}

impl GpuTextAtlas {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Stable texture identity for one atlas page, if it has been created.
    pub fn texture_id(&self, page: u32) -> Option<TextureId> {
        self.pages.get(page as usize).map(|page| page.id())
    }

    pub fn stats(&self) -> TextUploadStats {
        self.stats
    }

    pub fn take_stats(&mut self) -> TextUploadStats {
        std::mem::take(&mut self.stats)
    }

    /// Gets glyphs into the textures, before a frame is drawn: `warm` puts
    /// all that shows into `glyphs` ([`GlyphCache::warm`]). When there is no
    /// room left, the atlas is emptied and `warm` called again.
    pub fn prepare(
        &mut self,
        state: &mut crate::RenderState2D,
        gal: &Gpu,
        textures: &mut Textures,
        glyphs: &mut GlyphCache,
        mut warm: impl FnMut(&mut GlyphCache),
    ) -> GraphicsResult<()> {
        warm(glyphs);
        if glyphs.atlas().is_full() {
            glyphs.clear();
            warm(glyphs);
        }
        self.sync(state, gal, textures, glyphs.atlas())
    }

    /// Draws glyphs that are in the textures ([`GlyphCache::frame`],
    /// [`GlyphCache::quad`]).
    pub fn draw(&self, canvas: &mut Canvas, quads: impl IntoIterator<Item = TextQuad>) {
        let rect = |[x, y, width, height]: [f32; 4]| Rect::new(x, y, width, height);
        for quad in quads {
            let Some(texture) = self.texture_id(quad.page) else {
                continue;
            };
            let mut sprite = Sprite::new(texture, rect(quad.destination));
            sprite.source = Some(rect(quad.source));
            sprite.tint = Color(quad.color);
            // On whole pixels it is as sharp as the nearest pixel, and smooth
            // when the canvas is turned or drawn larger.
            sprite.filter = Some(Filter::Linear);
            canvas.sprite(sprite);
        }
    }

    /// Creates missing pages and uploads those that changed.
    pub fn sync(
        &mut self,
        state: &mut crate::RenderState2D,
        gal: &Gpu,
        textures: &mut Textures,
        atlas: &GlyphAtlas,
    ) -> GraphicsResult<()> {
        for (index, page) in atlas.pages().iter().enumerate() {
            if self.pages.len() <= index {
                let created =
                    state.create_dynamic_texture(gal, textures, page.width, page.height)?;
                self.pages.push(created);
                self.versions.push(u64::MAX);
                self.stats.pages_created += 1;
            }
            let version = page.version;
            if self.versions[index] != version {
                let dynamic = self.pages[index];
                let bytes = page.rgba.len() as u64;
                state.update_dynamic_texture(dynamic, &page.rgba)?;
                self.versions[index] = version;
                self.stats.uploads += 1;
                self.stats.upload_bytes += bytes;
            }
        }
        Ok(())
    }

    /// Destroys all page textures. Call before dropping the render state.
    pub fn release(
        &mut self,
        state: &mut crate::RenderState2D,
        gal: &Gpu,
        textures: &mut Textures,
    ) -> GraphicsResult<()> {
        for page in std::mem::take(&mut self.pages) {
            state.destroy_dynamic_texture(gal, textures, page)?;
        }
        self.versions.clear();
        Ok(())
    }
}
