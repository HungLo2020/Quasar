//! Draws the UI components (`UiPanel`, `UiLabel` and the others) in front of
//! everything else.
use super::cameras::{self, CameraPictures};
use super::pictures::{Problems, read_picture};
use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::AssetRoot;
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult, StagingBatch};
use quasar_render_2d::{
    BlendMode, Canvas, CanvasTarget, Color, CoverageImage, DisplayOptions, Filter, GpuTextAtlas,
    Image, LetterLook, Mask, PictureFont, PreparedCanvas, Rect, RenderState2D, Sprite, TextureId,
    Textures, Transform2D,
};
use quasar_render_graph::runtime::{Extracted, ForPicture};
use quasar_render_graph::{FeatureStats, FrameRecorder, RenderFeature};
use quasar_runtime::WindowSize;
use quasar_systems::ui::{
    UiAlign, UiBlend, UiDrawing, UiEntities, UiFont, UiScreen, UiSettings, UiShape, layout_text,
    screen_size,
};
use quasar_text::{AtlasConfig, GlyphCache, SharedLayout, TextEngine};
use quasar_ui::PaintMatrix;
use std::collections::{HashMap, HashSet};
use vulkanic_gal::TextureView;

/// The order [`UiFeature`] has in the standard renderer's composer: in front
/// of a game's own features, unless they are higher.
pub const UI_ORDER: i32 = 1_000_000;

/// `Extract`: copies what the UI looks like.
pub fn extract_ui(
    mut out: ResMut<Extracted>,
    mut screen: ResMut<UiScreen>,
    entities: UiEntities,
    settings: Res<UiSettings>,
    root: Res<AssetRoot>,
    window: Option<Res<WindowSize>>,
) {
    let size = screen_size(window.as_deref(), &settings);
    let drawing = screen.draw(&entities, &settings, &root, size);
    if !drawing.shapes.is_empty() {
        out.insert(drawing);
    }
}

/// What draws text.
struct Words {
    font: UiFont,
    engine: TextEngine,
    glyphs: GlyphCache,
}

impl Words {
    fn new(font: UiFont) -> Result<Self, String> {
        Ok(Self {
            engine: font.engine()?,
            glyphs: GlyphCache::new(AtlasConfig::default()).map_err(|e| e.to_string())?,
            font,
        })
    }
}

/// Draws a [`UiDrawing`].
pub struct UiFeature {
    files: AssetFiles,
    state: RenderState2D,
    textures: Textures,
    words: Option<Words>,
    atlas: GpuTextAtlas,
    images: AssetCache<(TextureId, f32, f32)>,
    /// The pictures that cameras draw, and those that were shown.
    cameras: CameraPictures,
    shown_cameras: HashMap<String, (TextureView, (TextureId, f32, f32))>,
    /// The top left of a round corner, by radius and width of the line
    /// (0 is filled), in pixels.
    corners: HashMap<(u32, u32), TextureId>,
    /// The game's letters made of pictures, with their textures.
    letters: Option<PictureFont>,
    /// What the last frame showed. It is drawn again while the UI is the same.
    shown: Option<(UiDrawing, PreparedCanvas)>,
    problems: Problems,
}

fn color(c: [f32; 4]) -> Color {
    Color(c.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8))
}

fn transform(matrix: Option<PaintMatrix>) -> Transform2D {
    let pair = |v: quasar_ui::Vec2| [v.x, v.y];
    matrix.map_or(Transform2D::IDENTITY, |m| Transform2D {
        x: pair(m.x),
        y: pair(m.y),
        translation: pair(m.offset),
    })
}

fn whole(r: quasar_ui::Rect) -> Rect {
    Rect::new(r.x, r.y, r.width, r.height)
}

/// All pictures that `drawing` needs: shown, as masks and of letters.
fn images(drawing: &UiDrawing) -> impl Iterator<Item = &str> {
    let shapes = drawing.shapes.iter().flat_map(|item| {
        let shown = match &item.shape {
            UiShape::Picture { image, .. } => Some(&**image),
            _ => None,
        };
        shown.into_iter().chain(item.mask.iter().map(|m| &*m.image))
    });
    let pages = match &drawing.font {
        UiFont::Pictures(own) => &own.pages[..],
        _ => &[],
    };
    shapes.chain(pages.iter().map(|page| &**page))
}

/// On whole pixels, so that edges are sharp.
fn sharp(r: quasar_ui::Rect) -> Rect {
    let (x, y) = (r.x.round(), r.y.round());
    let end = |at: f32, from: f32| (at.round() - from).max(1.0);
    Rect::new(x, y, end(r.right(), x), end(r.bottom(), y))
}

/// How much of each pixel a corner covers.
fn corner(radius: u32, line: u32) -> CoverageImage {
    let r = radius as f32;
    let inside = |edge: f32, x: u32, y: u32| {
        let (x, y) = (r - x as f32 - 0.5, r - y as f32 - 0.5);
        (edge - x.hypot(y) + 0.5).clamp(0.0, 1.0)
    };
    let pixels: Vec<u8> = (0..radius * radius)
        .map(|i| {
            let (x, y) = (i % radius, i / radius);
            let mut cover = inside(r, x, y);
            if line > 0 {
                cover -= inside(r - line as f32, x, y);
            }
            (cover.max(0.0) * 255.0).round() as u8
        })
        .collect();
    CoverageImage::new(radius, radius, pixels).expect("as many pixels as it has")
}

impl UiFeature {
    pub fn new(gpu: &Gpu, files: AssetFiles) -> GraphicsResult<Self> {
        Ok(Self {
            files,
            state: RenderState2D::new(gpu)?,
            textures: Textures::default(),
            words: None,
            atlas: GpuTextAtlas::new(),
            images: AssetCache::lasting(),
            cameras: CameraPictures::default(),
            shown_cameras: HashMap::new(),
            corners: HashMap::new(),
            letters: None,
            shown: None,
            problems: Problems::default(),
        })
    }

    /// Images of the UI can show these.
    pub fn with_camera_pictures(mut self, pictures: CameraPictures) -> Self {
        self.cameras = pictures;
        self
    }

    /// Takes in the picture that a camera draws.
    fn load_camera(&mut self, gpu: &Gpu, path: &str, name: &str) -> GraphicsResult<()> {
        let now = self.cameras.get(name);
        if now.is_none() {
            self.problems.keep(&cameras::missing(path));
        }
        let old = self.shown_cameras.get(path);
        if old.map(|(view, _)| view) == now.as_ref() {
            return Ok(());
        }
        self.shown = None;
        if let Some((_, (old, ..))) = self.shown_cameras.remove(path) {
            self.state.unregister_texture(&mut self.textures, old)?;
        }
        if let Some(view) = now {
            let id = (self.state).register_texture(gpu, &mut self.textures, &view)?;
            let size = (view.texture().width(), view.texture().height());
            let image = (id, size.0 as f32, size.1 as f32);
            self.shown_cameras.insert(path.to_owned(), (view, image));
        }
        Ok(())
    }

    /// Lets go of the pictures of cameras that `drawing` doesn't show.
    fn drop_cameras(&mut self, drawing: Option<&UiDrawing>) -> GraphicsResult<()> {
        if self.shown_cameras.is_empty() {
            return Ok(());
        }
        let used: HashSet<&str> = drawing.into_iter().flat_map(images).collect();
        let mut gone = Vec::new();
        self.shown_cameras.retain(|path, (_, (id, ..))| {
            let is_used = used.contains(&**path);
            if !is_used {
                gone.push(*id);
            }
            is_used
        });
        if !gone.is_empty() {
            // It was drawn with them.
            self.shown = None;
        }
        for id in gone {
            self.state.unregister_texture(&mut self.textures, id)?;
        }
        Ok(())
    }

    fn image(&self, path: &str) -> Option<&(TextureId, f32, f32)> {
        match cameras::name_of(path) {
            Some(_) => self.shown_cameras.get(path).map(|(_, image)| image),
            None => self.images.peek(path),
        }
    }

    fn load_image(&mut self, gpu: &Gpu, path: &str) -> GraphicsResult<()> {
        if let Some(name) = cameras::name_of(path) {
            return self.load_camera(gpu, path, name);
        }
        let old = self.images.peek(path).map(|(id, ..)| *id);
        let found = self.images.get(&self.files, path, |files, path| {
            let (w, h, rgba) = read_picture(files, path)?;
            let image = Image::new(w, h, rgba).map_err(|e| e.to_string())?;
            Ok((self.textures.insert(image), w as f32, h as f32))
        });
        if found.is_new || found.content.is_err() {
            self.problems.note(path, found.content);
        }
        if found.is_new {
            self.shown = None;
            if let Some(old) = old {
                self.textures.remove(old);
            }
        }
        Ok(())
    }

    /// The game's letters with their pictures, which are loaded.
    fn prepare_letters(&mut self, font: &UiFont) {
        let UiFont::Pictures(own) = font else {
            self.letters = None;
            return;
        };
        let mut letters = own.font.clone();
        for (number, page) in (0..).zip(&own.pages) {
            if let Some(page_of) = letters.page_mut(number) {
                page_of.texture = self.images.peek(page).map(|(texture, ..)| *texture);
            }
        }
        self.letters = Some(letters);
    }

    /// Makes the words ready to draw; one layout for each text.
    fn prepare_text(
        &mut self,
        gpu: &Gpu,
        drawing: &UiDrawing,
    ) -> GraphicsResult<Vec<Option<SharedLayout>>> {
        if (self.words.as_ref()).is_none_or(|w| w.font != drawing.font) {
            (self.atlas).release(&mut self.state, gpu, &mut self.textures)?;
            self.problems.retain(|p| !p.starts_with("font: "));
            match Words::new(drawing.font.clone()) {
                Ok(words) => self.words = Some(words),
                Err(e) => {
                    self.problems.add(format!("font: {e}"));
                    self.words = Words::new(UiFont::default()).ok();
                    if let Some(words) = &mut self.words {
                        words.font = drawing.font.clone();
                    }
                }
            }
        }
        let Some(words) = &mut self.words else {
            return Ok(Vec::new());
        };
        let mut layouts = Vec::new();
        for item in &drawing.shapes {
            if let UiShape::Text {
                rect,
                text,
                size,
                align,
                wrap,
                ..
            } = &item.shape
            {
                if drawing.font.pictures(text).is_some() {
                    layouts.push(None);
                    continue;
                }
                let width = wrap.then_some(rect.width + 0.5);
                layouts.push(layout_text(&mut words.engine, text, *size, *align, width));
            }
        }
        let Words { engine, glyphs, .. } = words;
        let (state, textures) = (&mut self.state, &mut self.textures);
        (self.atlas).prepare(state, gpu, textures, glyphs, |glyphs| {
            for layout in layouts.iter().flatten() {
                glyphs.warm(engine, layout);
            }
        })?;
        Ok(layouts)
    }

    fn corner(&mut self, radius: u32, line: u32) -> TextureId {
        let textures = &mut self.textures;
        *self
            .corners
            .entry((radius, line))
            .or_insert_with(|| textures.insert_coverage(corner(radius, line)))
    }

    /// A box with round corners: filled, or its outline.
    fn draw_box(&mut self, canvas: &mut Canvas, r: Rect, tint: Color, radius: f32, line: u32) {
        let half = (r.width.min(r.height) / 2.0).floor();
        let radius = radius.round().clamp(0.0, half);
        let (w, n) = (line as f32, radius);
        if radius >= 1.0 {
            let texture = self.corner(radius as u32, line);
            for (flip_x, flip_y) in [(false, false), (true, false), (false, true), (true, true)] {
                let x = if flip_x { r.x + r.width - n } else { r.x };
                let y = if flip_y { r.y + r.height - n } else { r.y };
                let mut sprite = Sprite::new(texture, Rect::new(x, y, n, n));
                sprite.tint = tint;
                sprite.filter = Some(Filter::Nearest);
                canvas.sprite_flipped(sprite, flip_x, flip_y);
            }
        }
        let mut fill = |x: f32, y: f32, width: f32, height: f32| {
            if width > 0.0 && height > 0.0 {
                canvas.rect(Rect::new(r.x + x, r.y + y, width, height), tint);
            }
        };
        let (inner_w, inner_h) = (r.width - n * 2.0, r.height - n * 2.0);
        if line == 0 {
            fill(n, 0.0, inner_w, r.height);
            fill(0.0, n, n, inner_h);
            fill(r.width - n, n, n, inner_h);
        } else {
            // With square corners, the lines above and below have them.
            let side = n.max(if n < 1.0 { w } else { 0.0 });
            fill(n, 0.0, inner_w, w);
            fill(n, r.height - w, inner_w, w);
            fill(0.0, side, w, r.height - side * 2.0);
            fill(r.width - w, side, w, r.height - side * 2.0);
        }
    }

    fn draw(&mut self, canvas: &mut Canvas, drawing: &UiDrawing, layouts: &[Option<SharedLayout>]) {
        let mut layouts = layouts.iter();
        for item in &drawing.shapes {
            canvas.set_mask(None);
            if let Some(mask) = &item.mask {
                // Without its file nothing is hidden.
                if let Some((texture, ..)) = self.image(&mask.image) {
                    let [x, y, width, height] = mask.area;
                    let part = Rect::new(x, y, width, height);
                    canvas.set_transform(transform(mask.matrix));
                    canvas.set_mask(Some(Mask {
                        texture: *texture,
                        destination: whole(mask.rect),
                        source: (width > 0.0 && height > 0.0).then_some(part),
                    }));
                }
            }
            canvas.set_transform(transform(item.matrix));
            canvas.set_blend(match item.blend {
                UiBlend::Alpha => BlendMode::Alpha,
                UiBlend::Add => BlendMode::Additive,
                UiBlend::Invert => BlendMode::InvertAlpha,
                UiBlend::Multiply => BlendMode::MultiplyAlpha,
            });
            let clip = item.clip;
            canvas.set_clip(Some(whole(clip)));
            match &item.shape {
                UiShape::Box {
                    rect,
                    color: c,
                    radius,
                } => self.draw_box(canvas, sharp(*rect), color(*c), *radius, 0),
                UiShape::Border {
                    rect,
                    color: c,
                    radius,
                    width,
                } => {
                    let line = width.round().max(1.0) as u32;
                    self.draw_box(canvas, sharp(*rect), color(*c), *radius, line);
                }
                UiShape::Picture {
                    rect,
                    image,
                    area,
                    smooth,
                    tint,
                    slice,
                    scale,
                } => {
                    let Some((texture, w, h)) = self.image(image) else {
                        // Something is there, though its file is not.
                        self.draw_box(canvas, sharp(*rect), color([1.0, 0.0, 1.0, 0.5]), 0.0, 0);
                        continue;
                    };
                    let [left, top, w, h] = &match *area {
                        [_, _, 0.0, _] | [_, _, _, 0.0] => [0.0, 0.0, *w, *h],
                        area => area,
                    };
                    let r = sharp(*rect);
                    let cut = slice.clamp(0.0, (w.min(*h) / 2.0).floor());
                    let edge = (cut * scale).min(r.width.min(r.height) / 2.0).round();
                    let to = |size: f32| [0.0, edge, size - edge, size];
                    let from = |size: f32| [0.0, cut, size - cut, size];
                    let (tx, ty, fx, fy) = (to(r.width), to(r.height), from(*w), from(*h));
                    for (i, j) in (0..9).map(|n| (n % 3, n / 3)) {
                        let (width, height) = (tx[i + 1] - tx[i], ty[j + 1] - ty[j]);
                        if width <= 0.0 || height <= 0.0 {
                            continue;
                        }
                        let place = Rect::new(r.x + tx[i], r.y + ty[j], width, height);
                        // Stretched parts start and end in the middle of a
                        // pixel, so that the edges do not run into them.
                        let part = |at: &[f32; 4], i: usize| {
                            let size = at[i + 1] - at[i];
                            let inset = if i == 1 && cut > 0.0 { 0.5 } else { 0.0 };
                            (at[i] + inset, (size - inset * 2.0).max(0.01))
                        };
                        let ((x, w), (y, h)) = (part(&fx, i), part(&fy, j));
                        let mut sprite = Sprite::new(*texture, place);
                        sprite.source = Some(Rect::new(left + x, top + y, w, h));
                        sprite.tint = color(*tint);
                        sprite.filter = Some(if *smooth {
                            Filter::Linear
                        } else {
                            Filter::Nearest
                        });
                        canvas.sprite(sprite);
                    }
                }
                UiShape::Text {
                    rect,
                    color: c,
                    align,
                    wrap,
                    text,
                    size,
                } => {
                    if let (Some(own), Some(font)) = (drawing.font.pictures(text), &self.letters) {
                        layouts.next();
                        let look = LetterLook::new(color(*c));
                        let height = font.line_height * size / font.size;
                        let lines = own.lines(text, *size, wrap.then_some(rect.width + 0.5));
                        let lines = lines.iter().flat_map(|line| line.split('\n'));
                        for (number, line) in lines.enumerate() {
                            let left = rect.width - font.measure(line, *size, false)[0];
                            let x = match align {
                                UiAlign::Center => rect.x + left / 2.0,
                                UiAlign::End => rect.x + left,
                                _ => rect.x,
                            };
                            let y = rect.y + number as f32 * height;
                            font.draw(canvas, line, [x, y], *size, &look);
                        }
                        continue;
                    }
                    let (Some(layout), Some(words)) =
                        (layouts.next().and_then(Option::as_ref), &mut self.words)
                    else {
                        continue;
                    };
                    let left = rect.width - layout.width();
                    let x = match align {
                        _ if *wrap => rect.x,
                        UiAlign::Center => rect.x + left / 2.0,
                        UiAlign::End => rect.x + left,
                        _ => rect.x,
                    };
                    let (at, tint) = ([x, rect.y], color(*c).0);
                    let frame = words.glyphs.frame(&mut words.engine, layout, at, tint);
                    self.atlas.draw(canvas, frame.quads);
                }
            }
        }
    }

    /// Puts `drawing` on the graphics card.
    fn prepare(
        &mut self,
        ctx: &mut FrameRecorder<'_>,
        drawing: &UiDrawing,
        target: CanvasTarget,
    ) -> GraphicsResult<()> {
        // Corners of sizes a changing window went through.
        if self.corners.len() > 256 {
            for (_, id) in self.corners.drain() {
                self.textures.remove(id);
            }
        }
        self.prepare_letters(&drawing.font);
        let layouts = self.prepare_text(ctx.gpu, drawing)?;
        let [width, height] = drawing.size.map(|s| s.clamp(1, 16384));
        let mut canvas = Canvas::new(width, height)
            .map_err(|e| quasar_frame::error(format!("the UI's canvas: {e}")))?;
        self.draw(&mut canvas, drawing, &layouts);
        let mut shown = self.shown.take().filter(|(_, was)| was.target() == target);
        if let Some((was, prepared)) = &mut shown {
            let mut uploads = StagingBatch::new(ctx.gpu);
            (self.state).update_canvas(ctx.gpu, prepared, &canvas, &self.textures, &mut uploads)?;
            uploads.encode(ctx.encoder());
            was.clone_from(drawing);
        } else {
            let options = DisplayOptions::default();
            let prepared =
                (self.state).prepare_canvas(ctx.gpu, &canvas, &self.textures, target, options)?;
            shown = Some((drawing.clone(), prepared));
        }
        self.shown = shown;
        Ok(())
    }
}

impl RenderFeature for UiFeature {
    fn name(&self) -> &str {
        "ui"
    }

    fn problems(&self) -> &[String] {
        &self.problems
    }

    fn record(&mut self, ctx: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
        if ctx.snapshot.contains::<ForPicture>() {
            return Ok(FeatureStats::default());
        }
        self.problems.sweep();
        let drawing = ctx.snapshot.get::<UiDrawing>();
        self.drop_cameras(drawing)?;
        let Some(drawing) = drawing else {
            return Ok(FeatureStats::default());
        };
        for image in images(drawing) {
            self.load_image(ctx.gpu, image)?;
        }
        let Some(target) = ctx.target()? else {
            return Ok(FeatureStats::default());
        };
        let target = CanvasTarget::new(target.format, target.size());
        if self.shown.as_ref().is_none_or(|(shown, canvas)| {
            shown != drawing
                || canvas.target() != target
                || !self.state.is_current(canvas, &self.textures)
        }) {
            self.prepare(ctx, drawing, target)?;
        }
        let mut stats = FeatureStats::default();
        if let Some((_, canvas)) = &self.shown
            && let Some(pass) = ctx.color_pass()?
        {
            canvas.draw(pass);
            stats.draws = canvas.stats().batches as u64;
        }
        Ok(stats)
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.drop_cameras(None)?;
        self.shown = None;
        (self.atlas).release(&mut self.state, gpu, &mut self.textures)?;
        self.words = None;
        self.state.release(gpu)
    }
}
