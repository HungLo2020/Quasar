//! Draws the workbench: its widgets, and what is in the viewport.
use super::*;

const BACKGROUND: Color = Color([24, 26, 32, 255]);
/// Size of the code editor's and terminal's font.
const MONO_SIZE: f32 = crate::code::fonts::SIZE;

const FONT: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");

/// The editor's text: DejaVu Sans (embedded) shaped with `quasar-text`.
pub fn editor_text() -> Result<(ShapedTextMeasure, TextRenderer), String> {
    use quasar_text::{FontData, FontStack};
    let mut stack = FontStack::new();
    stack.add_font(
        FontData::new("DejaVuSans.ttf", FONT.to_vec())
            .with_license("Bitstream Vera / public-domain changes"),
    );
    stack.with_default_family("DejaVu Sans");
    let engine = stack.build("en-US").map_err(|e| format!("fonts: {e}"))?;
    let engine = std::rc::Rc::new(std::cell::RefCell::new(engine));
    let renderer = TextRenderer::new(
        engine,
        quasar_ui::UiTextStyles::new("DejaVu Sans"),
        quasar_ui::TextRendererOptions::default(),
    )
    .map_err(|e| format!("text renderer: {e}"))?;
    Ok((renderer.measure(), renderer))
}

/// The scene layer of a [`WorkbenchView`]: the game's renderer (if
/// any), the solid boxes tools draw ([`ViewPaint::Solid`]), their target,
/// and why it is not drawing (shown in the viewport).
struct SceneLayer {
    renderer: Option<Box<dyn crate::scene_view::ViewportRenderer>>,
    solids: Option<SolidPass>,
    target: Option<quasar_ui::viewport_target::ViewportTarget>,
    /// The last frame's error, if it failed.
    error: Option<String>,
    /// Whether the last frame drew into the target.
    drawn: bool,
}

/// Clears a viewport target (color and depth) before the game's renderer
/// draws, so a renderer that draws nothing shows an empty view.
pub(crate) fn clear_target(gpu: &Gpu, target: &RenderTarget, color: [u8; 4]) -> CommandBuffer {
    use vulkanic_gal as gal;
    let mut encoder = gpu
        .device
        .create_command_encoder(&gal::CommandEncoderDescriptor {
            label: Some("viewport clear"),
        });
    {
        let c = |v: u8| f64::from(v) / 255.0;
        let colors = [Some(gal::RenderPassColorAttachment {
            view: &target.color,
            depth_slice: None,
            resolve_target: None,
            ops: gal::Operations {
                load: gal::LoadOp::Clear(gal::Color {
                    r: c(color[0]),
                    g: c(color[1]),
                    b: c(color[2]),
                    a: c(color[3]),
                }),
                store: gal::StoreOp::Store,
            },
        })];
        let _pass = encoder.begin_render_pass(&gal::RenderPassDescriptor {
            label: Some("viewport clear"),
            color_attachments: &colors,
            depth_stencil_attachment: target.depth.as_ref().map(|view| {
                gal::RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: Some(gal::Operations {
                        load: gal::LoadOp::Clear(1.0),
                        store: gal::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }
            }),
            ..Default::default()
        });
    }
    encoder.finish()
}

/// `problem` in lines for a viewport `width` pixels wide, four at most.
fn problem_lines(problem: &str, width: f32) -> Vec<String> {
    // About as wide as the letters are.
    let columns = (((width - 24.0) / (PROBLEM_TEXT * 0.58)) as usize).max(16);
    let mut lines = vec![String::new()];
    for word in problem.split_whitespace() {
        let line = lines.last_mut().expect("never empty");
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > columns {
            lines.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines.truncate(4);
    lines
}

/// The lines of text in `paint`.
fn view_lines(paint: &[ViewPaint]) -> impl Iterator<Item = (&str, quasar_ui::TextStyle, f32)> {
    paint.iter().filter_map(|p| match p {
        ViewPaint::Text { text, .. } => {
            Some((text.as_str(), quasar_ui::TextStyle::Small, VIEW_TEXT))
        }
        _ => None,
    })
}

/// Renders a [`Workbench`] and its viewport.
pub struct WorkbenchView {
    state: RenderState2D,
    textures: Textures,
    ui: UiRenderer,
    painter: Option<Box<dyn ViewportPainter>>,
    scene: Option<SceneLayer>,
    /// Loaded thumbnails: image ID to texture (`None` when the file could
    /// not be read as a PNG).
    thumbs: BTreeMap<u64, Option<quasar_render_2d::TextureId>>,
    /// Pictures of models, prefabs and other things made for the panel.
    pictures: crate::asset_pictures::AssetPictures,
    look: super::look::LookPicture,
    /// Full-size image files (viewport images and panel pictures).
    images: ImageFiles,
    icons: Icons,
    /// Draws the text in the viewport.
    labels: Option<TextRenderer>,
    /// Panel picture IDs given textures, with their files.
    panel_images: Vec<(u64, std::path::PathBuf)>,
    pointer: Option<[f32; 2]>,
    /// Why the game's renderer could not be made.
    scene_error: Option<String>,
    /// The bones that things are on are elsewhere than the picture shows.
    bones_moved: bool,
    /// Monospace glyphs for the code editor and terminal.
    mono: Option<crate::mono::MonoFont>,
    /// Draws the code.
    code: quasar_text_view::TextViewPainter,
    /// Pixels to a unit of the workbench ([`Self::set_zoom`]).
    zoom: f32,
    /// It draws a picture, not a window: nothing may be missing in it.
    pub(super) still: bool,
}

/// Longest side of a thumbnail texture.
const THUMB_SIZE: u32 = 128;

/// A picture scaled down (nearest) so its longest side is at most `max`.
fn thumbnail(path: &std::path::Path, max: u32) -> Option<quasar_render_2d::Image> {
    let image = quasar_render_2d::Image::load(path).ok()?;
    let (w, h) = (image.width(), image.height());
    if w <= max && h <= max {
        return Some(image);
    }
    let scale = max as f32 / w.max(h) as f32;
    let (tw, th) = (
        ((w as f32 * scale) as u32).max(1),
        ((h as f32 * scale) as u32).max(1),
    );
    let src = image.rgba();
    let mut out = Vec::with_capacity((tw * th * 4) as usize);
    for y in 0..th {
        let sy = (y as f32 / scale) as u32;
        for x in 0..tw {
            let sx = (x as f32 / scale) as u32;
            let i = ((sy.min(h - 1) * w + sx.min(w - 1)) * 4) as usize;
            out.extend_from_slice(&src[i..i + 4]);
        }
    }
    quasar_render_2d::Image::new(tw, th, out).ok()
}

impl WorkbenchView {
    pub fn new(gpu: &Gpu, text: Option<TextRenderer>) -> GraphicsResult<Self> {
        let mut ui = UiRenderer::new();
        let labels = match text {
            Some(_) => Some(editor_text().map_err(quasar_frame::error)?.1),
            None => None,
        };
        if let Some(text) = text {
            ui.enable_text(text);
        }
        Ok(Self {
            state: RenderState2D::new(gpu)?,
            textures: Textures::default(),
            ui,
            painter: None,
            scene: None,
            thumbs: BTreeMap::new(),
            pictures: Default::default(),
            look: Default::default(),
            images: ImageFiles::default(),
            icons: Icons::default(),
            labels,
            panel_images: Vec::new(),
            pointer: None,
            scene_error: None,
            bones_moved: false,
            mono: None,
            code: quasar_text_view::TextViewPainter::new(crate::code::fonts::shared())
                .map_err(|e| quasar_frame::error(e.to_string()))?,
            zoom: 1.0,
            still: false,
        })
    }

    /// Draws everything `zoom` times as large as the workbench lays itself
    /// out: it works in units, `zoom` pixels each. Text and the game's
    /// picture keep the target's full detail. Gives the cell size of the
    /// code editor and terminal ([`crate::code_panel::CodePanels::cell`]).
    pub fn set_zoom(&mut self, zoom: f32) -> Result<(f32, f32), String> {
        if let Some(mono) = self.mono.as_ref().filter(|_| self.zoom == zoom) {
            return Ok(mono.cell());
        }
        let mono = crate::mono::MonoFont::new(MONO_SIZE, zoom)?;
        let cell = mono.cell();
        self.zoom = zoom;
        self.code.set_density(zoom);
        if let Some(text) = self.ui.text_mut() {
            text.set_density(zoom);
        }
        if let Some(mut old) = self.mono.replace(mono) {
            old.release(&mut self.textures);
        }
        Ok(cell)
    }

    /// Where the pointer is (for drawing a dragged asset's label).
    pub fn set_pointer(&mut self, pointer: Option<[f32; 2]>) {
        self.pointer = pointer;
    }

    /// Drops thumbnails so they load again (after files changed).
    pub fn forget_thumbnails(&mut self) {
        for (id, texture) in std::mem::take(&mut self.thumbs) {
            self.ui.remove_texture(id);
            if let Some(t) = texture {
                self.textures.remove(t);
            }
        }
        for (id, _) in self.panel_images.drain(..) {
            self.ui.remove_texture(id);
        }
        self.pictures.files_changed();
        self.images.forget(&mut self.textures);
    }

    fn load_thumbnails(&mut self, bench: &Workbench, editor: &Editor) {
        for (id, path) in bench.thumbnails(editor) {
            if self.thumbs.contains_key(&id) {
                continue;
            }
            let texture = thumbnail(&path, THUMB_SIZE).map(|image| self.textures.insert(image));
            if let Some(t) = texture {
                self.ui.set_texture(id, t);
            }
            self.thumbs.insert(id, texture);
        }
        for (id, file) in bench.images() {
            if self
                .panel_images
                .iter()
                .any(|(i, f)| *i == id && *f == file)
            {
                continue;
            }
            if let Some(t) = self.images.get(&mut self.textures, &file) {
                self.ui.set_texture(id, t);
            }
            self.panel_images.push((id, file));
        }
    }

    /// Goes on with the pictures that the asset panel shows of models and
    /// other things. One that can't be made is left out, and only the window
    /// that has the panel makes them.
    fn draw_pictures(
        &mut self,
        gpu: &Gpu,
        bench: &Workbench,
        editor: &Editor,
        float: Option<u32>,
    ) -> Vec<CommandBuffer> {
        let mut host = crate::asset_pictures::Host {
            gpu,
            state: &mut self.state,
            textures: &mut self.textures,
            ui: &mut self.ui,
            zoom: self.zoom,
            wait: self.still,
        };
        let wanted = match bench.shows_assets(float) {
            true => bench.drawn_thumbnails(),
            false => Vec::new(),
        };
        let mut commands = (self.pictures.draw(&mut host, editor, &wanted)).unwrap_or_default();
        commands.extend((self.look.draw(&mut host, editor, bench.look(float))).unwrap_or_default());
        commands
    }

    /// Lets the Assets panel show models and other things, drawn by the
    /// game's renderer: for a floating window, which has no viewport.
    /// [`Self::set_content`] does it too.
    pub fn set_pictures(&mut self, factory: Option<crate::scene_view::RendererFactory>) {
        self.look.set_factory(factory.clone());
        self.pictures.set_factory(factory);
    }

    /// Whether pictures for the Assets panel are still being drawn.
    pub fn draws_pictures(&self) -> bool {
        self.pictures.is_working() || self.look.is_loading()
    }

    pub fn set_painter(&mut self, painter: Option<Box<dyn ViewportPainter>>) {
        self.painter = painter;
    }

    /// Draws the scene with `renderer` (the game's) under the overlay.
    pub fn set_renderer(
        &mut self,
        gpu: &Gpu,
        renderer: Option<Box<dyn crate::scene_view::ViewportRenderer>>,
    ) -> GraphicsResult<()> {
        self.release_scene(gpu)?;
        self.scene = renderer.map(|renderer| SceneLayer {
            renderer: Some(renderer),
            solids: None,
            target: None,
            error: None,
            drawn: false,
        });
        Ok(())
    }

    /// Sets up the painter and renderer of `content` on `gpu`. A renderer
    /// that fails to build is reported in the viewport instead.
    pub fn set_content(&mut self, gpu: &Gpu, content: &ViewportContent) -> GraphicsResult<()> {
        self.set_painter(content.painter.as_ref().map(|f| f()));
        self.set_pictures(content.renderer.clone());
        match content.renderer.as_ref().map(|f| f(gpu)).transpose() {
            Ok(renderer) => self.set_renderer(gpu, renderer),
            Err(e) => {
                self.set_renderer(gpu, None)?;
                self.scene_error = Some(format!("game renderer: {e}"));
                Ok(())
            }
        }
    }

    /// The viewport's scene target size, once the game's renderer drew.
    pub fn scene_target_size(&self) -> Option<(u32, u32)> {
        let layer = self.scene.as_ref()?;
        layer
            .drawn
            .then(|| layer.target.as_ref().map(|t| t.size()))?
    }

    /// Why the game's renderer is not drawing (or not drawing the scene),
    /// if it is not.
    pub fn scene_error(&self) -> Option<&str> {
        self.scene_error.as_deref().or_else(|| {
            let layer = self.scene.as_ref()?;
            layer
                .error
                .as_deref()
                .or_else(|| layer.renderer.as_ref()?.problem())
        })
    }

    fn release_scene(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        if let Some(mut layer) = self.scene.take() {
            if let Some(t) = layer.target.take() {
                t.release(&mut self.state, &mut self.textures)?;
            }
            if let Some(solids) = layer.solids.take() {
                solids.release(gpu)?;
            }
            if let Some(mut renderer) = layer.renderer.take() {
                renderer.release(gpu)?;
            }
        }
        Ok(())
    }

    /// Records the game's renderer and the tools' solid boxes into the
    /// viewport target.
    fn render_scene(
        &mut self,
        gpu: &Gpu,
        bench: &Workbench,
        editor: &Editor,
        solids: &[ViewPaint],
    ) -> Vec<CommandBuffer> {
        if self.scene.is_none() && !solids.is_empty() {
            self.scene = Some(SceneLayer {
                renderer: None,
                solids: None,
                target: None,
                error: None,
                drawn: false,
            });
        }
        let Some(layer) = self.scene.as_mut() else {
            return Vec::new();
        };
        layer.drawn = false;
        if layer.renderer.is_none() && solids.is_empty() {
            return Vec::new();
        }
        let Some(view) = bench.view(editor) else {
            return Vec::new();
        };
        let world = bench.world(editor);
        let result = (|| -> GraphicsResult<Vec<CommandBuffer>> {
            let target = match layer.target.as_mut() {
                Some(t) => {
                    t.fit(
                        gpu,
                        &mut self.state,
                        &mut self.textures,
                        view.rect,
                        self.zoom,
                    )?;
                    t
                }
                None => layer
                    .target
                    .insert(quasar_ui::viewport_target::ViewportTarget::new(
                        gpu,
                        &mut self.state,
                        &mut self.textures,
                        view.rect,
                        self.zoom,
                    )?),
            };
            let frame = crate::scene_view::ViewportFrame {
                editor,
                view: &view,
                camera: crate::scene_view::camera_override(&view, target.size()),
                world: &world,
                ui: bench.ui_preview(),
                size: bench.size_preview(),
                time: None,
                wait: self.still,
            };
            // Without a game renderer the target only holds the solids,
            // drawn over the full grid, so the rest stays transparent.
            let clear = match layer.renderer {
                Some(_) => crate::view::BACKGROUND,
                None => [0; 4],
            };
            let mut commands = vec![clear_target(gpu, target.target(), clear)];
            if let Some(renderer) = layer.renderer.as_mut() {
                commands.extend(renderer.render(gpu, target.target(), &frame)?);
                bench.set_ui_view(renderer.ui());
                bench.set_flat_view(renderer.flat());
                bench.set_limbs(renderer.limbs());
                self.bones_moved = bench.set_bones(editor, renderer.bones());
            }
            if !solids.is_empty() {
                let pass = match layer.solids.as_mut() {
                    Some(p) => p,
                    None => layer.solids.insert(SolidPass::new(gpu)?),
                };
                commands.extend(pass.render(gpu, target.target(), &frame.camera, solids)?);
            }
            Ok(commands)
        })();
        match result {
            Ok(commands) => {
                layer.error = None;
                layer.drawn = true;
                commands
            }
            Err(e) => {
                layer.error = Some(e.to_string());
                Vec::new()
            }
        }
    }

    /// Records a frame of the main window into `target`.
    pub fn commands(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        bench: &Workbench,
        editor: &Editor,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        self.commands_for(gpu, target, bench, editor, None)
    }

    /// Records a frame of the main window (`float` `None`) or of floating
    /// panel window `float` into `target`.
    pub fn commands_for(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        bench: &Workbench,
        editor: &Editor,
        float: Option<u32>,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        self.load_thumbnails(bench, editor);
        let mut commands = self.draw_pictures(gpu, bench, editor, float);
        let (ui, code_node, term_node) = match float {
            Some(id) => {
                let Some(ui) = bench.float_ui(id) else {
                    return Ok(Vec::new());
                };
                let (code, term) = bench.float_code_nodes(id);
                (ui, code, term)
            }
            None => (
                bench.ui(),
                bench.code().code_node(),
                bench.code().term_node(),
            ),
        };
        // Playing, the viewport is the game's screen: no grid, markers or
        // tool drawing over it.
        let game = editor.shows_game();
        if self.still
            && !game
            && let Some(view) = bench.view(editor)
        {
            // What takes longer is left out of the picture.
            let latest = Instant::now() + Duration::from_secs(20);
            let tools = || editor.plugins().tools.iter();
            bench.tool_paint(editor, &view);
            while tools().any(|t| t.busy.as_ref().is_some_and(|busy| busy(editor)))
                && Instant::now() < latest
            {
                std::thread::sleep(Duration::from_millis(5));
                bench.tool_paint(editor, &view);
            }
        }
        // Tools' drawing: solid boxes go to the GPU scene pass, the rest
        // onto the canvas (the viewport is in the main window only).
        let (solids, tool_paint): (Vec<_>, Vec<_>) = bench
            .view(editor)
            .filter(|_| float.is_none() && !game)
            .map(|view| bench.tool_paint(editor, &view))
            .unwrap_or_default()
            .into_iter()
            .partition(|p| matches!(p, ViewPaint::Solid { .. } | ViewPaint::Surface(_)));
        if float.is_none() {
            commands.extend(self.render_scene(gpu, bench, editor, &solids));
            let loading = |l: &SceneLayer| l.renderer.as_ref().is_some_and(|r| r.is_loading());
            bench.set_loading(
                self.draws_pictures()
                    || self.bones_moved
                    || self.scene.as_ref().is_some_and(loading),
            );
        }
        let scene = self
            .scene
            .as_ref()
            .filter(|l| l.drawn)
            .and_then(|l| Some((l.target.as_ref()?.sprite(), l.renderer.is_some())));
        if float.is_none() {
            bench.set_drawn(matches!(scene, Some((_, true))));
        }
        let viewport = bench.view(editor).filter(|_| float.is_none());
        let problem = match (self.scene_error(), &viewport) {
            (Some(problem), Some(view)) => problem_lines(problem, view.rect.width),
            _ => Vec::new(),
        };
        let world = bench.world(editor);
        let mut overlay = match &viewport {
            Some(view) if !game => bench.overlay_paint(editor, view, &world),
            _ => Vec::new(),
        };
        if !game {
            overlay.extend(bench.ui_view().paint(&editor.state().selection));
        }
        // The name of an asset that is dragged goes with the pointer.
        let dragged = match (bench.asset_drag(), float) {
            (Some(path), None) => path.rsplit('/').next().unwrap_or(path).to_owned(),
            _ => String::new(),
        };
        if let Some(labels) = &mut self.labels {
            let small = quasar_ui::TextStyle::Small;
            let own = problem.iter().map(|l| (l.as_str(), small, PROBLEM_TEXT));
            let lines = view_lines(&tool_paint).chain(view_lines(&overlay));
            let lines = lines
                .chain(own)
                .chain([(dragged.as_str(), small, VIEW_TEXT)]);
            labels.prepare_lines(&mut self.state, gpu, &mut self.textures, lines)?;
        }
        self.ui
            .prepare_text(&mut self.state, gpu, &mut self.textures, ui)?;
        let set = self.icons.set();
        self.ui
            .prepare_icons(&mut self.state, gpu, &mut self.textures, ui, set)?;
        // The code editor's and terminal's cells.
        let rect_of = |node: Option<quasar_ui::NodeId>| {
            node.and_then(|n| {
                ui.layout_entries()
                    .iter()
                    .find(|e| e.id == n)
                    .map(|e| e.rect)
            })
        };
        let view_paint = rect_of(code_node)
            .map(|r| bench.code().paint_view(editor, r))
            .unwrap_or_default();
        self.code
            .prepare(&mut self.state, gpu, &mut self.textures, &[&view_paint])?;
        let code_paint = rect_of(code_node)
            .map(|r| bench.code().paint_code(editor, r))
            .unwrap_or_default();
        let term_paint = rect_of(term_node)
            .map(|r| bench.code().paint_term(editor, r))
            .unwrap_or_default();
        if let Some(mono) = self.mono.as_mut() {
            mono.prepare(&mut self.textures, &code_paint);
            mono.prepare(&mut self.textures, &term_paint);
        }
        let mono = self.mono.as_ref();
        let mut canvas = Canvas::new(target.width, target.height)
            .map_err(|e| quasar_frame::error(e.to_string()))?;
        canvas.clear = BACKGROUND;
        let zoom = self.zoom;
        canvas
            .set_projection(
                (zoom != 1.0).then_some([target.width as f32 / zoom, target.height as f32 / zoom]),
            )
            .map_err(|e| quasar_frame::error(e.to_string()))?;
        let painter = &mut self.painter;
        let code = &mut self.code;
        let mut art = ViewArt {
            textures: &mut self.textures,
            images: &mut self.images,
            icons: &mut self.icons,
            text: self.labels.as_mut(),
        };
        let wires = bench.wires(float);
        self.ui.draw_with(&mut canvas, ui, |canvas, command| {
            if let PaintCommand::Custom { kind, .. } = command
                && *kind == crate::workbench::WIRES_KIND
            {
                for (points, color) in &wires {
                    canvas.polyline(points, 2.0, rgba(*color));
                }
                return;
            }
            if let PaintCommand::Custom { kind, .. } = command
                && (*kind == crate::code_panel::CODE_KIND || *kind == crate::code_panel::TERM_KIND)
            {
                let paint = if *kind == crate::code_panel::CODE_KIND {
                    code.draw(canvas, &view_paint);
                    &code_paint
                } else {
                    &term_paint
                };
                if let Some(mono) = mono {
                    mono.draw(canvas, paint);
                }
                return;
            }
            if let PaintCommand::Custom { kind, .. } = command
                && *kind == VIEWPORT_KIND
                && let Some(view) = bench.view(editor)
            {
                let r = view.rect;
                canvas.rect(
                    Rect::new(r.x, r.y, r.width, r.height),
                    rgba(crate::view::BACKGROUND),
                );
                if game && let Some((sprite, true)) = scene {
                    canvas.sprite(sprite);
                    if bench.game_takes_input(editor) {
                        canvas.outline_rect(
                            Rect::new(r.x, r.y, r.width, r.height),
                            2.0,
                            Color([90, 150, 235, 255]),
                        );
                    }
                    if !problem.is_empty() {
                        art.problem(canvas, r, &problem);
                    }
                    return;
                }
                match scene {
                    // The game's frame, with a fainter grid over it.
                    Some((sprite, true)) => {
                        canvas.sprite(sprite);
                        art.draw(canvas, &fade(crate::view::ground_grid(editor, &view), 0.3));
                        // The game's UI is in front of the grid.
                        let area = quasar_ui::Rect::new(r.x, r.y, r.width, r.height);
                        for part in bench.ui_view().parts.iter().filter(|p| p.visible) {
                            let c = part.rect.intersection(part.clip).intersection(area);
                            // Whole pixels, so that the copy lies on the frame.
                            let (x, y) = (((c.x - r.x) * zoom).ceil(), ((c.y - r.y) * zoom).ceil());
                            let width = ((c.x + c.width - r.x) * zoom).floor() - x;
                            let height = ((c.y + c.height - r.y) * zoom).floor() - y;
                            if width > 0.0 && height > 0.0 {
                                let mut part = sprite;
                                part.destination = Rect::new(
                                    r.x + x / zoom,
                                    r.y + y / zoom,
                                    width / zoom,
                                    height / zoom,
                                );
                                part.source = Some(Rect::new(x, y, width, height));
                                canvas.sprite(part);
                            }
                        }
                    }
                    // Tools' solids only: they hide the grid behind them.
                    Some((sprite, false)) => {
                        art.draw(canvas, &crate::view::ground_grid(editor, &view));
                        canvas.sprite(sprite);
                    }
                    None => art.draw(canvas, &crate::view::ground_grid(editor, &view)),
                }
                if let Some(p) = painter.as_mut() {
                    p.paint(canvas, &view, editor, &world);
                }
                art.draw(canvas, &tool_paint);
                art.draw(canvas, &overlay);
                if !problem.is_empty() {
                    art.problem(canvas, r, &problem);
                }
            }
        });
        if let (false, Some(p)) = (dragged.is_empty(), self.pointer) {
            let width = dragged.chars().count() as f32 * 7.0 + 14.0;
            canvas.rect(
                Rect::new(p[0] + 12.0, p[1] + 8.0, width, 20.0),
                Color([62, 91, 132, 230]),
            );
            let at = [p[0] + 19.0, p[1] + 10.0];
            art.text(
                &mut canvas,
                &dragged,
                VIEW_TEXT,
                at,
                Color([240, 244, 250, 255]),
            );
        }
        let prepared = self.state.prepare(
            gpu,
            &canvas,
            &self.textures,
            target,
            DisplayOptions::default(),
            LoadOp::Clear,
        )?;
        commands.push(prepared.commands);
        Ok(commands)
    }

    pub fn release_targets(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.state.release_targets(gpu)
    }

    /// Frees the game renderer's GPU resources (before the device goes).
    pub fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        (self.pictures).release(gpu, &mut self.state, &mut self.textures)?;
        (self.look).release(gpu, &mut self.state, &mut self.textures)?;
        self.release_scene(gpu)
    }
}
