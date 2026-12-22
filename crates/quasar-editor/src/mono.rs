//! Monospace text for the terminal and the code editor's pop-ups (feature
//! `gui`); the code itself is drawn by `quasar-text-view`.
//!
//! Every character is drawn in a fixed cell, so a glyph atlas with one
//! slot per (character, weight) is all that is needed: text is a row of
//! sprites. Glyphs are shaped and rasterized with `quasar-text` from the
//! bundled DejaVu Sans Mono the first time they are drawn, and the atlas
//! texture is uploaded again only when a new glyph was added.
use crate::code::fonts::{self, FAMILY};
use crate::code_panel::CellPaint;
use quasar_render_2d::{Canvas, Color, Image, Rect, Sprite, TextureId, Textures};
use quasar_text::{GlyphRasterizer, TextEngine, TextStyle};
use std::collections::HashMap;

/// Slots per atlas row.
const COLUMNS: u32 = 32;
/// Most slots the atlas holds; later new characters draw as `?`.
const MAX_SLOTS: u32 = COLUMNS * 128;

pub struct MonoFont {
    engine: TextEngine,
    raster: GlyphRasterizer,
    size: f32,
    /// Cell size in the atlas's pixels.
    cell: (u32, u32),
    /// Atlas pixels per unit the cells are drawn at.
    density: f32,
    baseline: f32,
    slots: HashMap<(char, bool), u32>,
    /// RGBA, white with coverage alpha; `COLUMNS` slots wide.
    pixels: Vec<u8>,
    rows: u32,
    dirty: bool,
    texture: Option<TextureId>,
}

impl MonoFont {
    /// The font at `size` units, drawn `density` pixels to a unit (1 where
    /// a unit is a pixel).
    pub fn new(size: f32, density: f32) -> Result<Self, String> {
        let size = size * density;
        let mut engine = fonts::stack()
            .build("en-US")
            .map_err(|e| format!("fonts: {e}"))?;
        let style = Self::style(size, false);
        let layout = engine
            .layout("M", &style, None)
            .map_err(|e| format!("mono font: {e}"))?;
        let advance = layout.glyphs().first().map_or(size * 0.6, |g| g.width);
        let baseline = layout.glyphs().first().map_or(size, |g| g.baseline);
        let line = style.line_height;
        let mut font = Self {
            engine,
            raster: GlyphRasterizer::new(),
            size,
            cell: (advance.round().max(1.0) as u32, line.ceil().max(1.0) as u32),
            density,
            baseline,
            slots: HashMap::new(),
            pixels: Vec::new(),
            rows: 0,
            dirty: true,
            texture: None,
        };
        // The printable ASCII set up front: one upload for most files.
        for bold in [false, true] {
            for c in ' '..='~' {
                font.slot(c, bold);
            }
        }
        Ok(font)
    }

    fn style(size: f32, bold: bool) -> TextStyle {
        let mut style = TextStyle::new(size).with_family(FAMILY);
        style.line_height = (size * 1.3).ceil();
        if bold {
            style.weight = 700;
        }
        style
    }

    /// Cell size in units (the code panels' `cell`).
    pub fn cell(&self) -> (f32, f32) {
        (
            self.cell.0 as f32 / self.density,
            self.cell.1 as f32 / self.density,
        )
    }

    /// The atlas slot of `c`, rasterizing it the first time.
    fn slot(&mut self, c: char, bold: bool) -> Option<u32> {
        if let Some(s) = self.slots.get(&(c, bold)) {
            return Some(*s);
        }
        let index = self.slots.len() as u32;
        if index >= MAX_SLOTS {
            return self.slots.get(&('?', bold)).copied();
        }
        let (cw, ch) = self.cell;
        let row = index / COLUMNS;
        if row >= self.rows {
            // Grow by 8 rows at a time.
            self.rows = row + 8;
            self.pixels
                .resize((COLUMNS * cw * self.rows * ch * 4) as usize, 0);
        }
        self.slots.insert((c, bold), index);
        self.dirty = true;
        if c.is_whitespace() || c.is_control() {
            return Some(index);
        }
        let style = Self::style(self.size, bold);
        let Ok(layout) = self.engine.layout(&c.to_string(), &style, None) else {
            return Some(index);
        };
        let stride = (COLUMNS * cw) as i64;
        let ox = ((index % COLUMNS) * cw) as i64;
        let oy = (row * ch) as i64;
        for glyph in layout.glyphs() {
            let Some(r) = self.raster.rasterize(&mut self.engine, glyph) else {
                continue;
            };
            let gx = glyph.x.round() as i64 + r.left as i64;
            let gy = (self.baseline.round() as i64) - r.top as i64;
            for y in 0..r.height as i64 {
                let py = gy + y;
                if py < 0 || py >= ch as i64 {
                    continue;
                }
                for x in 0..r.width as i64 {
                    let px = gx + x;
                    if px < 0 || px >= cw as i64 {
                        continue;
                    }
                    let alpha = if r.color {
                        r.data[((y * r.width as i64 + x) * 4 + 3) as usize]
                    } else {
                        r.data[(y * r.width as i64 + x) as usize]
                    };
                    let at = (((oy + py) * stride + ox + px) * 4) as usize;
                    let old = self.pixels[at + 3];
                    self.pixels[at..at + 4].copy_from_slice(&[255, 255, 255, old.max(alpha)]);
                }
            }
        }
        Some(index)
    }

    /// Adds the glyphs of `paint` to the atlas and uploads it when it
    /// changed. Call before drawing.
    pub fn prepare(&mut self, textures: &mut Textures, paint: &[CellPaint]) {
        for p in paint {
            if let CellPaint::Text { text, bold, .. } = p {
                for c in text.chars() {
                    self.slot(c, *bold);
                }
            }
        }
        if !self.dirty && self.texture.is_some() {
            return;
        }
        let (cw, ch) = self.cell;
        if let Ok(image) = Image::new(COLUMNS * cw, self.rows.max(1) * ch, self.pixels.clone()) {
            if let Some(old) = self.texture.take() {
                textures.remove(old);
            }
            self.texture = Some(textures.insert(image));
            self.dirty = false;
        }
    }

    /// Frees the texture.
    pub fn release(&mut self, textures: &mut Textures) {
        if let Some(texture) = self.texture.take() {
            textures.remove(texture);
        }
    }

    /// Draws `paint` (made by [`crate::code_panel::CodePanels`]).
    pub fn draw(&self, canvas: &mut Canvas, paint: &[CellPaint]) {
        let (cw, ch) = self.cell();
        for p in paint {
            match p {
                CellPaint::Rect { rect, color } => {
                    canvas.rect(Rect::new(rect[0], rect[1], rect[2], rect[3]), Color(*color));
                }
                CellPaint::Text {
                    at,
                    text,
                    color,
                    bold,
                } => {
                    let Some(texture) = self.texture else {
                        continue;
                    };
                    for (i, c) in text.chars().enumerate() {
                        if c == ' ' {
                            continue;
                        }
                        let Some(slot) = self
                            .slots
                            .get(&(c, *bold))
                            .or_else(|| self.slots.get(&('?', *bold)))
                        else {
                            continue;
                        };
                        let mut sprite =
                            Sprite::new(texture, Rect::new(at[0] + i as f32 * cw, at[1], cw, ch));
                        sprite.source = Some(Rect::new(
                            ((slot % COLUMNS) * self.cell.0) as f32,
                            ((slot / COLUMNS) * self.cell.1) as f32,
                            self.cell.0 as f32,
                            self.cell.1 as f32,
                        ));
                        sprite.tint = Color(*color);
                        canvas.sprite(sprite);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_ascii_into_cells() {
        let mut font = MonoFont::new(13.0, 1.0).unwrap();
        let (cw, ch) = font.cell();
        assert!((6.0..=10.0).contains(&cw), "cell width {cw}");
        assert!((14.0..=20.0).contains(&ch), "cell height {ch}");
        let mut textures = Textures::default();
        let paint = vec![CellPaint::Text {
            at: [0.0, 0.0],
            text: "fn ü→".into(),
            color: [255, 255, 255, 255],
            bold: false,
        }];
        font.prepare(&mut textures, &paint);
        let id = font.texture.unwrap();
        let image = textures.get(id).unwrap();
        // 'M' has ink.
        let slot = font.slots[&('M', false)];
        let (cw, ch) = font.cell;
        let stride = COLUMNS * cw;
        let x0 = (slot % COLUMNS) * cw;
        let y0 = (slot / COLUMNS) * ch;
        let mut ink = 0u32;
        for y in y0..y0 + ch {
            for x in x0..x0 + cw {
                ink += u32::from(image.rgba()[((y * stride + x) * 4 + 3) as usize] > 128);
            }
        }
        assert!(ink > 10, "M has {ink} inked pixels");
        assert!(font.slots.contains_key(&('→', false)));
        // A second prepare with known glyphs does not re-upload.
        font.prepare(&mut textures, &paint);
        assert_eq!(font.texture, Some(id));
    }
}
