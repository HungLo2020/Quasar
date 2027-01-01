use crate::layout::{FontId, Glyph, TextLayout};
use crate::{TextEngine, TextError, TextResult};
use cosmic_text::{CacheKey, CacheKeyFlags, SubpixelBin, SwashCache, SwashContent, Weight};
use quasar_pictures::Packer;
use std::collections::{HashMap, HashSet};

/// Stable key for a rasterized glyph at a specific size, weight and subpixel
/// position. Equivalent key values reuse one atlas entry and one swash bitmap.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct GlyphKey {
    pub font: FontId,
    pub glyph_id: u16,
    pub size_bits: u32,
    pub weight: u16,
    pub flags: u32,
    pub x_bin: u8,
    pub y_bin: u8,
}

impl Glyph {
    /// The pixel its picture ([`GlyphRasterizer::rasterize`]) belongs at: the
    /// part of a pixel in `x` is in the picture, and the baseline is rounded.
    pub fn pixel(&self) -> [i32; 2] {
        GlyphKey::from_glyph(self).2
    }
}

impl GlyphKey {
    fn from_glyph(glyph: &Glyph) -> (Self, CacheKey, [i32; 2]) {
        let (cache_key, x, y) = CacheKey::new(
            glyph.font.0,
            glyph.glyph_id,
            glyph.font_size,
            // Hinted glyphs are sharp only with their baseline on a pixel.
            (glyph.x, glyph.baseline.round()),
            Weight(glyph.font_weight),
            CacheKeyFlags::from_bits_truncate(glyph.raster_flags),
        );
        (
            Self {
                font: glyph.font,
                glyph_id: glyph.glyph_id,
                size_bits: glyph.font_size.to_bits(),
                weight: glyph.font_weight,
                flags: glyph.raster_flags,
                x_bin: bin(cache_key.x_bin),
                y_bin: bin(cache_key.y_bin),
            },
            cache_key,
            [x, y],
        )
    }
}

fn bin(bin: SubpixelBin) -> u8 {
    match bin {
        SubpixelBin::Zero => 0,
        SubpixelBin::One => 1,
        SubpixelBin::Two => 2,
        SubpixelBin::Three => 3,
    }
}

/// Raw glyph bitmap, top row first. Mask glyphs are grayscale coverage, 1 byte
/// a pixel; color glyphs are RGBA, 4 bytes a pixel.
#[derive(Clone, Debug, PartialEq)]
pub struct RasterGlyph {
    pub key: GlyphKey,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub color: bool,
    pub data: Vec<u8>,
}

/// Rasterizes glyphs through swash. It keeps no pictures; [`GlyphCache`] does.
#[derive(Debug)]
pub struct GlyphRasterizer {
    swash: SwashCache,
    rasterized: u64,
}

impl Default for GlyphRasterizer {
    fn default() -> Self {
        Self {
            swash: SwashCache::new(),
            rasterized: 0,
        }
    }
}

impl GlyphRasterizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// How many glyphs it was asked for.
    pub fn stats(&self) -> u64 {
        self.rasterized
    }

    pub fn rasterize(&mut self, engine: &mut TextEngine, glyph: &Glyph) -> Option<RasterGlyph> {
        let (key, cache_key, _) = GlyphKey::from_glyph(glyph);
        self.rasterized += 1;
        let image = (self.swash).get_image_uncached(engine.font_system_mut(), cache_key)?;
        let (width, height) = (image.placement.width, image.placement.height);
        if width == 0 || height == 0 {
            return None;
        }
        if image.content == SwashContent::SubpixelMask {
            return None;
        }
        Some(RasterGlyph {
            key,
            left: image.placement.left,
            top: image.placement.top,
            width,
            height,
            color: image.content == SwashContent::Color,
            data: image.data,
        })
    }
}

/// Configuration for a CPU glyph atlas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AtlasConfig {
    pub size: u32,
    pub padding: u32,
    pub max_pages: usize,
}

impl Default for AtlasConfig {
    fn default() -> Self {
        Self {
            size: 1024,
            padding: 1,
            max_pages: 8,
        }
    }
}

impl AtlasConfig {
    fn validate(self) -> TextResult<Self> {
        if self.size < 64 || self.size > 8192 || !self.size.is_power_of_two() {
            return Err(TextError::InvalidStyle(
                "atlas size must be a power of two in 64..=8192".into(),
            ));
        }
        if self.padding > 8 {
            return Err(TextError::InvalidStyle(
                "atlas padding must be at most 8 pixels".into(),
            ));
        }
        if self.max_pages == 0 {
            return Err(TextError::InvalidStyle(
                "atlas must allow at least one page".into(),
            ));
        }
        Ok(self)
    }
}

/// One atlas page. Its version changes with its pixels, and no page has had it
/// before: upload a page again when it differs from the one last uploaded.
#[derive(Clone, Debug)]
pub struct AtlasPage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub version: u64,
    room: Packer,
}

impl RasterGlyph {
    fn validate(&self) -> TextResult<()> {
        let (width, height) = (self.width, self.height);
        let bytes = if self.color { 4 } else { 1 };
        let needed = u128::from(width) * u128::from(height) * bytes;
        let found = self.data.len();
        if found as u128 != needed {
            return Err(TextError::InvalidGlyph(format!(
                "{width} by {height} pixels are {needed} bytes, not {found}"
            )));
        }
        Ok(())
    }
}

impl AtlasPage {
    fn new(config: AtlasConfig) -> Self {
        Self {
            width: config.size,
            height: config.size,
            rgba: vec![0; (config.size * config.size * 4) as usize],
            version: 0,
            room: Packer::new(config.size, config.size),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AtlasEntry {
    pub page: u32,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub color: bool,
}

/// CPU-only glyph atlas. It owns no GPU object; callers can upload changed
/// pages once per frame or use the optional `quasar-render-2d` GPU adapter.
#[derive(Clone, Debug)]
pub struct GlyphAtlas {
    config: AtlasConfig,
    pages: Vec<AtlasPage>,
    entries: HashMap<GlyphKey, AtlasEntry>,
    rasterized: u64,
    cache_hits: u64,
    /// Counts page changes, also over `clear`, so versions never repeat.
    changes: u64,
    full: bool,
}

impl GlyphAtlas {
    pub fn new(config: AtlasConfig) -> TextResult<Self> {
        let config = config.validate()?;
        Ok(Self {
            config,
            pages: Vec::new(),
            entries: HashMap::new(),
            rasterized: 0,
            cache_hits: 0,
            changes: 0,
            full: false,
        })
    }

    pub fn config(&self) -> AtlasConfig {
        self.config
    }

    pub fn pages(&self) -> &[AtlasPage] {
        &self.pages
    }

    pub fn entries(&self) -> usize {
        self.entries.len()
    }

    pub fn rasterized(&self) -> u64 {
        self.rasterized
    }

    pub fn cache_hits(&self) -> u64 {
        self.cache_hits
    }

    /// Returns the pixels of one atlas page, or `None` when out of range.
    pub fn page_rgba(&self, page: u32) -> Option<&[u8]> {
        self.pages
            .get(page as usize)
            .map(|page| page.rgba.as_slice())
    }

    pub fn bytes(&self) -> usize {
        self.pages.iter().map(|page| page.rgba.len()).sum()
    }

    pub fn clear(&mut self) {
        self.pages.clear();
        self.entries.clear();
        self.full = false;
    }

    /// Whether a glyph found no room since the last [`Self::clear`]: clear
    /// the atlas and warm it with what shows now.
    pub fn is_full(&self) -> bool {
        self.full
    }

    /// Inserts a rasterized glyph, or returns the entry that its key already
    /// has, without looking at the rest of it. One without width or height
    /// gets an entry that shows nothing.
    ///
    /// [`TextError::InvalidGlyph`] if its data doesn't fit its size, and
    /// [`TextError::AtlasFull`] if there is no room or it is larger than a
    /// page. Neither changes a page or an entry.
    pub fn insert(&mut self, glyph: RasterGlyph) -> TextResult<AtlasEntry> {
        if let Some(entry) = self.entries.get(&glyph.key) {
            self.cache_hits += 1;
            return Ok(*entry);
        }
        glyph.validate()?;
        let entry = self.allocate(&glyph)?;
        self.entries.insert(glyph.key, entry);
        self.rasterized += 1;
        Ok(entry)
    }

    fn allocate(&mut self, glyph: &RasterGlyph) -> TextResult<AtlasEntry> {
        let padding = self.config.padding;
        let width = glyph.width.saturating_add(padding * 2);
        let height = glyph.height.saturating_add(padding * 2);
        if width > self.config.size || height > self.config.size {
            return Err(TextError::AtlasFull);
        }
        loop {
            if let Some(page_index) = self.pages.len().checked_sub(1) {
                let page = &mut self.pages[page_index];
                if let Some((x, y)) = page.room.insert(width, height) {
                    self.changes += 1;
                    page.version = self.changes;
                    write_glyph(page, glyph, x + padding, y + padding);
                    return Ok(AtlasEntry {
                        page: page_index as u32,
                        x: x + padding,
                        y: y + padding,
                        width: glyph.width,
                        height: glyph.height,
                        left: glyph.left,
                        top: glyph.top,
                        color: glyph.color,
                    });
                }
            }
            if self.pages.len() >= self.config.max_pages {
                self.full = true;
                return Err(TextError::AtlasFull);
            }
            self.pages.push(AtlasPage::new(self.config));
        }
    }
}

fn write_glyph(page: &mut AtlasPage, glyph: &RasterGlyph, x: u32, y: u32) {
    let page_width = page.width as usize;
    if glyph.color {
        for row in 0..glyph.height as usize {
            let source = row * glyph.width as usize * 4;
            let destination = ((y as usize + row) * page_width + x as usize) * 4;
            page.rgba[destination..destination + glyph.width as usize * 4]
                .copy_from_slice(&glyph.data[source..source + glyph.width as usize * 4]);
        }
    } else {
        for row in 0..glyph.height as usize {
            let source = row * glyph.width as usize;
            for column in 0..glyph.width as usize {
                let destination = ((y as usize + row) * page_width + x as usize + column) * 4;
                let alpha = glyph.data[source + column];
                page.rgba[destination] = 255;
                page.rgba[destination + 1] = 255;
                page.rgba[destination + 2] = 255;
                page.rgba[destination + 3] = alpha;
            }
        }
    }
}

/// One tinted atlas quad. `source` is in atlas pixels, `destination` in the
/// layout's units (pixels, unless [`GlyphCache::set_density`] says otherwise).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextQuad {
    pub page: u32,
    pub source: [f32; 4],
    pub destination: [f32; 4],
    pub color: [u8; 4],
}

/// Glyph cache plus CPU atlas. Reuses rasterized glyphs across frames.
#[derive(Debug)]
pub struct GlyphCache {
    rasterizer: GlyphRasterizer,
    atlas: GlyphAtlas,
    /// Glyphs that never get into the atlas: those without ink, such as
    /// spaces, and those larger than a page.
    without: HashSet<GlyphKey>,
    cache_hits: u64,
    density: f32,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GlyphFrameStats {
    pub glyphs: usize,
    pub quads: usize,
    pub rasterized: u64,
    pub cache_hits: u64,
}

#[derive(Clone, Debug, Default)]
pub struct TextFrame {
    pub quads: Vec<TextQuad>,
    pub stats: GlyphFrameStats,
}

impl GlyphCache {
    pub fn new(config: AtlasConfig) -> TextResult<Self> {
        Ok(Self {
            rasterizer: GlyphRasterizer::new(),
            atlas: GlyphAtlas::new(config)?,
            without: HashSet::new(),
            cache_hits: 0,
            density: 1.0,
        })
    }

    /// Pixels per layout unit, 1 to start with. For text laid out in units
    /// that are drawn larger (an interface at 200%): glyphs are then drawn
    /// that much finer, so they stay sharp, and their quads stay in layout
    /// units. Changing it empties the atlas; a value that is not above 0 is
    /// ignored.
    pub fn set_density(&mut self, density: f32) {
        if density.is_finite() && density > 0.0 && density != self.density {
            self.density = density;
            self.clear();
        }
    }

    pub fn density(&self) -> f32 {
        self.density
    }

    /// `glyph` in pixels.
    fn in_pixels(&self, glyph: &Glyph) -> Glyph {
        let mut glyph = glyph.clone();
        if self.density != 1.0 {
            glyph.font_size *= self.density;
            glyph.x *= self.density;
            glyph.baseline *= self.density;
        }
        glyph
    }

    pub fn atlas(&self) -> &GlyphAtlas {
        &self.atlas
    }

    pub fn atlas_mut(&mut self) -> &mut GlyphAtlas {
        &mut self.atlas
    }

    pub fn clear(&mut self) {
        self.atlas.clear();
        self.without.clear();
    }

    /// Warms the cache for a layout without producing quads. UI renderers call
    /// this before uploading atlas pages, then use [`Self::frame`] while drawing.
    pub fn warm(&mut self, engine: &mut TextEngine, layout: &TextLayout) -> GlyphFrameStats {
        let mut stats = GlyphFrameStats::default();
        for glyph in layout.glyphs() {
            let glyph = self.in_pixels(glyph);
            if self.ensure(engine, &glyph).is_some() {
                stats.glyphs += 1;
            }
        }
        stats.rasterized = self.atlas.rasterized();
        stats.cache_hits = self.cache_hits.saturating_add(self.atlas.cache_hits());
        stats
    }

    /// Builds tinted quads for one layout with its top left corner at
    /// `origin`, in layout units. Like those of [`Self::quad`], they are on
    /// whole pixels. Missing glyphs are rasterized on demand, so call
    /// [`Self::warm`] before a GPU upload phase.
    pub fn frame(
        &mut self,
        engine: &mut TextEngine,
        layout: &TextLayout,
        origin: [f32; 2],
        color: [u8; 4],
    ) -> TextFrame {
        let mut frame = TextFrame::default();
        let [left, top] = origin.map(|v| v * self.density);
        for glyph in layout.glyphs() {
            let mut glyph = self.in_pixels(glyph);
            glyph.baseline += top;
            let quad = self.pixel_quad(engine, &glyph, left.round(), color);
            frame.quads.extend(quad);
        }
        frame.stats = GlyphFrameStats {
            glyphs: layout.glyphs().len(),
            quads: frame.quads.len(),
            rasterized: self.atlas.rasterized(),
            cache_hits: self.cache_hits.saturating_add(self.atlas.cache_hits()),
        };
        frame
    }

    /// The quad of one glyph, for text in several colours; `None` for a
    /// glyph without ink. It is on whole pixels, with the part of a pixel in
    /// `glyph.x` in the picture itself. A glyph with colours of its own keeps
    /// them.
    pub fn quad(
        &mut self,
        engine: &mut TextEngine,
        glyph: &Glyph,
        color: [u8; 4],
    ) -> Option<TextQuad> {
        let glyph = self.in_pixels(glyph);
        self.pixel_quad(engine, &glyph, 0.0, color)
    }

    /// The quad of a glyph in pixels, `right` whole pixels further right.
    fn pixel_quad(
        &mut self,
        engine: &mut TextEngine,
        glyph: &Glyph,
        right: f32,
        color: [u8; 4],
    ) -> Option<TextQuad> {
        let entry = self.ensure(engine, glyph)?;
        let [x, baseline] = glyph.pixel().map(|v| v as f32);
        let at = [right + x, baseline];
        Some(entry_quad(&entry, at, self.density, color))
    }

    fn ensure(&mut self, engine: &mut TextEngine, glyph: &Glyph) -> Option<AtlasEntry> {
        let (key, ..) = GlyphKey::from_glyph(glyph);
        if let Some(entry) = self.atlas.entries.get(&key) {
            self.cache_hits += 1;
            return Some(*entry);
        }
        // In a full atlas, trying again for every frame would only cost time.
        if self.without.contains(&key) || self.atlas.is_full() {
            return None;
        }
        let raster = self.rasterizer.rasterize(engine, glyph);
        let entry = raster.and_then(|raster| self.atlas.insert(raster).ok());
        if entry.is_none() && !self.atlas.is_full() {
            self.without.insert(key);
        }
        entry
    }
}

/// The quad of `entry` at `x`, `baseline` in pixels, in units of `density`
/// pixels.
fn entry_quad(
    entry: &AtlasEntry,
    [x, baseline]: [f32; 2],
    density: f32,
    color: [u8; 4],
) -> TextQuad {
    let size = [entry.width as f32, entry.height as f32];
    TextQuad {
        page: entry.page,
        source: [entry.x as f32, entry.y as f32, size[0], size[1]],
        destination: [
            x + entry.left as f32,
            baseline - entry.top as f32,
            size[0],
            size[1],
        ]
        .map(|v| v / density),
        // An emoji has its own colors but fades with the text.
        color: match entry.color {
            true => [255, 255, 255, color[3]],
            false => color,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FontStack, TextStyle};

    #[test]
    fn emoji_keep_their_colors_and_fade_with_the_text() {
        let quad = |color| {
            let entry = AtlasEntry {
                page: 0,
                x: 0,
                y: 0,
                width: 8,
                height: 8,
                left: 0,
                top: 0,
                color,
            };
            entry_quad(&entry, [0.0; 2], 1.0, [10, 20, 30, 40]).color
        };
        assert_eq!(quad(true), [255, 255, 255, 40]);
        assert_eq!(quad(false), [10, 20, 30, 40]);
    }

    #[test]
    fn glyphs_that_never_get_into_the_atlas_are_tried_once() {
        let mut fonts = FontStack::new();
        let font = include_bytes!("../tests/fonts/DejaVuSans.ttf").as_slice();
        fonts.add_bytes("DejaVuSans.ttf", font);
        let mut engine = fonts.build("en-US").unwrap();
        let config = AtlasConfig {
            size: 64,
            ..AtlasConfig::default()
        };
        let mut cache = GlyphCache::new(config).unwrap();
        // The space has no ink, and the W is larger than a page.
        let layout = engine.layout(" W.", &TextStyle::new(100.0), None).unwrap();
        for _ in 0..3 {
            let frame = cache.frame(&mut engine, &layout, [0.0; 2], [255; 4]);
            assert_eq!(frame.quads.len(), 1);
        }
        assert_eq!(cache.rasterizer.stats(), 3);
        assert!(!cache.atlas().is_full());
    }
}
