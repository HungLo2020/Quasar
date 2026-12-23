//! The windowed editor (feature `gui`): the [`Workbench`] drawn with
//! `quasar-render-2d` and shaped text, its viewport (grid, markers,
//! gizmos, and whatever the game's [`ViewportPainter`] draws), remote
//! control while the window is open, and offscreen screenshots.
//!
//! [`EditorView`] and [`screenshot`] draw the older, embeddable
//! [`EditorShell`] with a top-down schematic of the scene.
use crate::{EditSession, EditorShell, ShellPart};
use quasar_app::{
    AppConfig, AppContext, Application, DesktopApplication, Flow, RenderPolicy, TimingConfig,
};
use quasar_frame::{CompletionPolicy, FrameSurface, Gpu, GraphicsResult, RenderTarget};
use quasar_input::{Binding, Bindings, Key};
use quasar_math::{Mat4, Vec3};
use quasar_render_2d::{Canvas, Color, DisplayOptions, LoadOp, Rect, RenderState2D, Textures};
use quasar_scene::Scene;
use quasar_ui::{BitmapTextMeasure, PaintCommand, UiBindings, UiRenderer, from_frame_input};
use quasar_window::{DesktopConfig, WindowConfig};
use serde_json::Value;

use std::time::Duration;
use vulkanic_gal::CommandBuffer;

const BACKGROUND: Color = Color([24, 26, 32, 255]);
const VIEWPORT: Color = Color([14, 16, 22, 255]);
const GRID: Color = Color([36, 40, 50, 255]);
const MARKER: Color = Color([120, 200, 255, 255]);
const SELECTED: Color = Color([255, 200, 80, 255]);
const LABEL: Color = Color([210, 220, 235, 255]);
/// Size of the code editor's and terminal's font.
const MONO_SIZE: f32 = crate::code::fonts::SIZE;
/// How often the window writes the session.
const SESSION_EVERY: Duration = Duration::from_secs(5);

/// World positions (x, z) of nodes with a `Transform.translation`,
/// including their parents' translations.
pub fn positions(scene: &Scene) -> Vec<(String, [f32; 2])> {
    let local = |id: &str| -> Option<[f32; 3]> {
        let t = scene.get(&format!("{id}:Transform.translation"))?;
        let a = t.as_array()?;
        let f = |i: usize| a.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        Some([f(0), f(1), f(2)])
    };
    let mut out = Vec::new();
    for node in &scene.nodes {
        let Some(own) = local(&node.id) else {
            continue;
        };
        let mut p = own;
        let mut parent = node.parent.clone();
        let mut guard = 0;
        while let Some(id) = parent
            && guard < 256
        {
            if let Some(t) = local(&id) {
                p = [p[0] + t[0], p[1] + t[1], p[2] + t[2]];
            }
            parent = scene.node(&id).and_then(|n| n.parent.clone());
            guard += 1;
        }
        out.push((node.id.clone(), [p[0], p[2]]));
    }
    out
}

/// Where each positioned node appears in `viewport` (fitted with a margin,
/// at least 32 world units across).
pub fn layout_markers(scene: &Scene, viewport: Rect) -> Vec<(String, [f32; 2])> {
    let points = positions(scene);
    let (mut min, mut max) = ([-16.0f32, -16.0], [16.0f32, 16.0]);
    for (_, p) in &points {
        min = [min[0].min(p[0]), min[1].min(p[1])];
        max = [max[0].max(p[0]), max[1].max(p[1])];
    }
    let span = (max[0] - min[0]).max(max[1] - min[1]) * 1.2;
    let centre = [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0];
    let scale = viewport.width.min(viewport.height) / span.max(1.0);
    points
        .into_iter()
        .map(|(id, p)| {
            (
                id,
                [
                    viewport.x + viewport.width / 2.0 + (p[0] - centre[0]) * scale,
                    viewport.y + viewport.height / 2.0 + (p[1] - centre[1]) * scale,
                ],
            )
        })
        .collect()
}

/// The node whose marker is within 12 pixels of `point` (screen space).
pub fn pick(scene: &Scene, viewport: Rect, point: [f32; 2]) -> Option<String> {
    layout_markers(scene, viewport)
        .into_iter()
        .map(|(id, p)| (id, (p[0] - point[0]).hypot(p[1] - point[1])))
        .filter(|(_, d)| *d <= 12.0)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}

/// Draws the shell and the schematic viewport.
pub struct EditorView {
    state: RenderState2D,
    textures: Textures,
    ui: UiRenderer,
}

impl EditorView {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        Ok(Self {
            state: RenderState2D::new(gpu)?,
            textures: Textures::default(),
            ui: UiRenderer::new(),
        })
    }

    /// Records a frame of the editor into `target`.
    pub fn commands(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        shell: &EditorShell,
        session: &EditSession,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        let mut canvas = Canvas::new(target.width, target.height)
            .map_err(|e| quasar_frame::error(e.to_string()))?;
        canvas.clear = BACKGROUND;
        // The bitmap font has capitals only.
        let mut paint = shell.ui().paint_list(&BitmapTextMeasure);
        for command in &mut paint {
            if let PaintCommand::Text { text, .. } = command {
                *text = text.to_uppercase();
            }
        }
        self.ui.draw_commands(&mut canvas, &paint, |_, _| {});
        if let Some(v) = shell.rect(&ShellPart::Viewport) {
            let viewport = Rect::new(v.x, v.y, v.width, v.height);
            canvas.rect(viewport, VIEWPORT);
            let step = (viewport.width.min(viewport.height) / 8.0).max(8.0);
            let mut x = viewport.x;
            while x < viewport.x + viewport.width {
                canvas.line(
                    [x, viewport.y],
                    [x, viewport.y + viewport.height],
                    1.0,
                    GRID,
                );
                x += step;
            }
            let mut y = viewport.y;
            while y < viewport.y + viewport.height {
                canvas.line([viewport.x, y], [viewport.x + viewport.width, y], 1.0, GRID);
                y += step;
            }
            for (id, p) in layout_markers(session.scene(), viewport) {
                let color = if shell.selected() == Some(id.as_str()) {
                    SELECTED
                } else {
                    MARKER
                };
                canvas.rect(Rect::new(p[0] - 5.0, p[1] - 5.0, 10.0, 10.0), color);
                canvas.text([p[0] + 9.0, p[1] - 6.0], &id.to_uppercase(), 1.0, LABEL);
            }
        }
        let prepared = self.state.prepare(
            gpu,
            &canvas,
            &self.textures,
            target,
            DisplayOptions::default(),
            LoadOp::Clear,
        )?;
        Ok(vec![prepared.commands])
    }

    pub fn release_targets(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.state.release_targets(gpu)
    }
}

/// Renders the editor offscreen to a PNG (for agents and docs).
pub fn screenshot(
    shell: &mut EditorShell,
    session: &mut EditSession,
    size: (u32, u32),
    path: &std::path::Path,
) -> Result<(), String> {
    let gpu = Gpu::headless().map_err(|e| e.to_string())?;
    let target =
        quasar_frame::OffscreenTarget::new(&gpu, size.0, size.1).map_err(|e| e.to_string())?;
    let rect = quasar_ui::Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    shell.update(
        session,
        &Default::default(),
        rect,
        1.0,
        &BitmapTextMeasure,
        0.0,
    );
    let mut view = EditorView::new(&gpu).map_err(|e| e.to_string())?;
    let report = target
        .render(&gpu, |gpu, t| view.commands(gpu, t, shell, session))
        .map_err(|e| e.to_string())?;
    let image = quasar_frame::Image::new(size.0, size.1, report.rgba).map_err(|e| e.to_string())?;
    image.write_png(path).map_err(|e| e.to_string())?;
    drop(view);
    target.release(&gpu).map_err(|e| e.to_string())?;
    gpu.wait().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------
// The workbench window.

use crate::Editor;
use crate::remote::EditorHandle;
use crate::view::{ViewCamera, ViewPaint};
use crate::workbench::{VIEWPORT_KIND, Workbench};
use crate::xform::Xform;
use quasar_ui::{ShapedTextMeasure, TextMeasure, TextRenderer};
use std::collections::BTreeMap;

const FONT: &[u8] = include_bytes!("../assets/fonts/DejaVuSans.ttf");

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

/// Draws game content into the editor's viewport: called each frame after
/// the grid and before markers and gizmos, with the canvas clipped to the
/// viewport. `world` holds the shown nodes' world transforms (with a gizmo
/// drag's preview applied).
pub trait ViewportPainter {
    fn paint(
        &mut self,
        canvas: &mut Canvas,
        view: &ViewCamera,
        editor: &Editor,
        world: &BTreeMap<String, Xform>,
    );
}

/// Makes a viewport painter (from a project's editor, for its game).
pub type PainterFactory = std::sync::Arc<dyn Fn() -> Box<dyn ViewportPainter> + Send + Sync>;

/// What the viewport shows besides the editor's own overlay: the game's
/// renderer drawing the scene on the GPU (see [`crate::scene_view`]) and
/// a 2D painter on top of it.
#[derive(Clone, Default)]
pub struct ViewportContent {
    pub renderer: Option<crate::scene_view::RendererFactory>,
    pub painter: Option<PainterFactory>,
}

impl ViewportContent {
    /// A renderer only.
    pub fn renderer(renderer: crate::scene_view::RendererFactory) -> Self {
        Self {
            renderer: Some(renderer),
            painter: None,
        }
    }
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

/// Side of the [`SolidPass`] face texture.
const EDGE: u32 = 16;

/// A white face with a darker rim, so neighbouring boxes of one colour
/// still read as separate blocks.
fn edged() -> Vec<u8> {
    (0..EDGE * EDGE)
        .flat_map(|i| {
            let (x, y) = (i % EDGE, i / EDGE);
            let rim = x == 0 || y == 0 || x == EDGE - 1 || y == EDGE - 1;
            let v = if rim { 150 } else { 255 };
            [v, v, v, 255]
        })
        .collect()
}

/// Draws [`ViewPaint::Solid`] boxes: one shared cube mesh, tinted per
/// box, depth-tested against what the game's renderer drew. Opaque boxes
/// are instanced, [`SOLIDS_PER_PASS`] to a pass, with as many passes as the
/// tools paint (a large voxel region shows tens of thousands).
struct SolidPass {
    states: Vec<quasar_render_3d::RenderState3D>,
    cube: quasar_render_3d::Mesh,
    /// The face texture ([`edged`]).
    white: (vulkanic_gal::Texture, vulkanic_gal::TextureView),
}

/// Boxes one 3D pass takes (the render-3d instance budget).
const SOLIDS_PER_PASS: usize = 4096;

impl SolidPass {
    fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let cube = quasar_render_3d::MeshData::cube();
        Ok(Self {
            states: Vec::new(),
            cube: quasar_render_3d::Mesh::upload(gpu, &cube.vertices, &cube.indices)?,
            white: quasar_frame::rgba8_texture(gpu, "viewport solid", EDGE, EDGE, &edged())?,
        })
    }

    fn render(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: &quasar_render_graph::CameraOverride,
        solids: &[ViewPaint],
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        use quasar_render_3d::{Camera3D, Draw3D, Material, PassOptions, SubmissionConfig};
        let draws: Vec<_> = solids
            .iter()
            .filter_map(|p| match p {
                ViewPaint::Solid { min, max, color } => Some((min, max, color)),
                _ => None,
            })
            .map(|(min, max, color)| {
                let c = |i: usize| (min[i] + max[i]) / 2.0;
                // The cube is two units wide.
                let h = |i: usize| (max[i] - min[i]).abs() / 2.0;
                let mut material = Material::textured(&self.white.1);
                material.tint = color.map(|v| f32::from(v) / 255.0);
                material.transparent = color[3] < 255;
                material.depth_write = !material.transparent;
                Draw3D {
                    mesh: &self.cube,
                    model: Mat4::from_translation(Vec3::new(c(0), c(1), c(2)))
                        * Mat4::from_scale(Vec3::new(h(0), h(1), h(2))),
                    material,
                }
            })
            .collect();
        let camera = Camera3D {
            view_projection: camera.view_projection(),
            // Towards the light: above, a little to +X and +Z, so each
            // face of a block shades differently.
            light_direction: [0.5, 1.0, 0.3],
        };
        let options = PassOptions {
            clear_color: None,
            clear_depth: false,
        };
        let passes = draws.len().div_ceil(SOLIDS_PER_PASS);
        while self.states.len() < passes {
            self.states
                .push(quasar_render_3d::RenderState3D::with_submission(
                    gpu,
                    SubmissionConfig {
                        instancing: true,
                        max_instances: SOLIDS_PER_PASS,
                        ..SubmissionConfig::default()
                    },
                )?);
        }
        draws
            .chunks(SOLIDS_PER_PASS)
            .zip(&mut self.states)
            .map(|(draws, state)| Ok(state.prepare(gpu, target, camera, draws, options)?.commands))
            .collect()
    }

    fn release(mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.cube.release(gpu)?;
        for state in &mut self.states {
            state.release(gpu)?;
        }
        Ok(())
    }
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

fn rgba(c: [u8; 4]) -> Color {
    Color(c)
}

/// The size of text in the viewport, in pixels.
const VIEW_TEXT: f32 = 12.0;
/// The size of the text that says what the game could not draw.
const PROBLEM_TEXT: f32 = 13.0;

/// What [`ViewPaint`]s are drawn with besides the canvas.
struct ViewArt<'a> {
    textures: &'a mut Textures,
    images: &'a mut ImageFiles,
    icons: &'a mut Icons,
    text: Option<&'a mut TextRenderer>,
}

impl ViewArt<'_> {
    /// A line of text with its top left at `at`; lines not in
    /// [`view_lines`] may lack letters for a frame.
    fn text(&mut self, canvas: &mut Canvas, text: &str, size: f32, at: [f32; 2], color: Color) {
        match &mut self.text {
            Some(renderer) => {
                let Color([r, g, b, a]) = color;
                let line = (text, quasar_ui::TextStyle::Small, size);
                renderer.draw_line(canvas, line, at, quasar_ui::Color::rgba(r, g, b, a));
            }
            // The canvas font has capitals only.
            None => canvas.text(at, &text.to_uppercase(), 1.0, color),
        }
    }

    fn draw(&mut self, canvas: &mut Canvas, paint: &[ViewPaint]) {
        for p in paint {
            match p {
                ViewPaint::Line { a, b, width, color } => {
                    canvas.line(*a, *b, *width, rgba(*color));
                }
                ViewPaint::Polyline {
                    points,
                    width,
                    color,
                } => canvas.polyline(points, *width, rgba(*color)),
                ViewPaint::Marker { at, size, color } => canvas.rect(
                    Rect::new(at[0] - size / 2.0, at[1] - size / 2.0, *size, *size),
                    rgba(*color),
                ),
                ViewPaint::Icon {
                    at,
                    name,
                    size,
                    color,
                } => {
                    let Some(texture) = self.icons.get(self.textures, name, *size) else {
                        continue;
                    };
                    // On whole pixels, where its lines are sharp, and over a
                    // shadow that shows it on anything.
                    let corner = at.map(|v| (v - size / 2.0).round());
                    for (by, color) in [(1.0, [0, 0, 0, color[3] / 2 + 60]), (0.0, *color)] {
                        let place = Rect::new(corner[0] + by, corner[1] + by, *size, *size);
                        let mut sprite = quasar_render_2d::Sprite::new(texture, place);
                        sprite.tint = rgba(color);
                        canvas.sprite(sprite);
                    }
                }
                ViewPaint::Text { at, text, color } => {
                    let at = [at[0], at[1] - 3.0];
                    self.text(canvas, text, VIEW_TEXT, at, rgba(*color));
                }
                ViewPaint::Rect { min, max, color } => canvas.rect(
                    Rect::new(min[0], min[1], max[0] - min[0], max[1] - min[1]),
                    rgba(*color),
                ),
                ViewPaint::Image {
                    file,
                    source,
                    min,
                    max,
                    tint,
                    flip,
                } => {
                    if let Some(t) = self.images.get(self.textures, file) {
                        let mut sprite = quasar_render_2d::Sprite::new(
                            t,
                            Rect::new(min[0], min[1], max[0] - min[0], max[1] - min[1]),
                        );
                        sprite.source = Some(Rect::new(source[0], source[1], source[2], source[3]));
                        sprite.tint = rgba(*tint);
                        sprite.filter = Some(quasar_render_2d::Filter::Nearest);
                        canvas.sprite_transformed(
                            sprite,
                            quasar_render_2d::SpriteTransform {
                                transpose: flip.transpose,
                                flip_x: flip.x,
                                flip_y: flip.y,
                            },
                        );
                    }
                }
                // Drawn on the GPU by the viewport's scene pass.
                ViewPaint::Solid { .. } => {}
            }
        }
    }

    /// Says what the game could not draw (a missing file, a value it
    /// refuses) along the bottom of the viewport `r`.
    fn problem(&mut self, canvas: &mut Canvas, r: quasar_ui::Rect, lines: &[String]) {
        let step = PROBLEM_TEXT + 5.0;
        let height = step * lines.len() as f32 + 12.0;
        let top = r.y + r.height - height;
        canvas.rect(
            Rect::new(r.x, top, r.width, height),
            Color([40, 16, 14, 225]),
        );
        for (i, line) in lines.iter().enumerate() {
            let at = [r.x + 12.0, top + 6.0 + step * i as f32];
            self.text(canvas, line, PROBLEM_TEXT, at, Color([255, 165, 145, 255]));
        }
    }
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

/// The icons of [`ViewPaint::Icon`] as textures, by name and size.
#[derive(Default)]
struct Icons {
    set: Option<quasar_icons::IconSet>,
    ready: BTreeMap<(&'static str, u32), Option<quasar_render_2d::TextureId>>,
}

impl Icons {
    fn set(&mut self) -> &mut quasar_icons::IconSet {
        self.set.get_or_insert_with(quasar_icons::IconSet::builtin)
    }

    fn get(
        &mut self,
        textures: &mut Textures,
        name: &'static str,
        size: f32,
    ) -> Option<quasar_render_2d::TextureId> {
        let pixels = size.round().max(1.0) as u32;
        let set = &mut self.set;
        *self.ready.entry((name, pixels)).or_insert_with(|| {
            let set = set.get_or_insert_with(quasar_icons::IconSet::builtin);
            let icon = set.render(name, pixels)?;
            let image = quasar_render_2d::Image::new(icon.size, icon.size, icon.rgba.clone());
            Some(textures.insert(image.ok()?))
        })
    }
}

/// Image files loaded as textures for [`ViewPaint::Image`] and plugin
/// panel pictures (`None` when a file could not be read as a PNG).
#[derive(Default)]
struct ImageFiles {
    loaded: BTreeMap<std::path::PathBuf, Option<quasar_render_2d::TextureId>>,
}

impl ImageFiles {
    fn get(
        &mut self,
        textures: &mut Textures,
        file: &std::path::Path,
    ) -> Option<quasar_render_2d::TextureId> {
        if let Some(t) = self.loaded.get(file) {
            return *t;
        }
        let t = quasar_render_2d::Image::load(file)
            .ok()
            .map(|image| textures.insert(image));
        self.loaded.insert(file.to_path_buf(), t);
        t
    }

    fn forget(&mut self, textures: &mut Textures) {
        for t in std::mem::take(&mut self.loaded).into_values().flatten() {
            textures.remove(t);
        }
    }
}

/// `paint` with every colour's alpha scaled by `alpha`.
fn fade(mut paint: Vec<ViewPaint>, alpha: f32) -> Vec<ViewPaint> {
    for p in &mut paint {
        let color = match p {
            ViewPaint::Line { color, .. }
            | ViewPaint::Polyline { color, .. }
            | ViewPaint::Marker { color, .. }
            | ViewPaint::Icon { color, .. }
            | ViewPaint::Text { color, .. }
            | ViewPaint::Rect { color, .. }
            | ViewPaint::Image { tint: color, .. }
            | ViewPaint::Solid { color, .. } => color,
        };
        color[3] = (f32::from(color[3]) * alpha) as u8;
    }
    paint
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
    /// Monospace glyphs for the code editor and terminal.
    mono: Option<crate::mono::MonoFont>,
    /// Draws the code.
    code: quasar_text_view::TextViewPainter,
    /// Pixels to a unit of the workbench ([`Self::set_zoom`]).
    zoom: f32,
    /// It draws a picture, not a window: nothing may be missing in it.
    still: bool,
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
            images: ImageFiles::default(),
            icons: Icons::default(),
            labels,
            panel_images: Vec::new(),
            pointer: None,
            scene_error: None,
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
    /// other things. One that can't be made is left out.
    fn draw_pictures(
        &mut self,
        gpu: &Gpu,
        bench: &Workbench,
        editor: &Editor,
    ) -> Vec<CommandBuffer> {
        let mut host = crate::asset_pictures::Host {
            gpu,
            state: &mut self.state,
            textures: &mut self.textures,
            ui: &mut self.ui,
            zoom: self.zoom,
            wait: self.still,
        };
        let wanted = bench.drawn_thumbnails();
        (self.pictures.draw(&mut host, editor, &wanted)).unwrap_or_default()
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
        self.pictures.set_factory(content.renderer.clone());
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
        let mut commands = self.draw_pictures(gpu, bench, editor);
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
        // Tools' drawing: solid boxes go to the GPU scene pass, the rest
        // onto the canvas (the viewport is in the main window only).
        let (solids, tool_paint): (Vec<_>, Vec<_>) = bench
            .view(editor)
            .filter(|_| float.is_none() && !game)
            .map(|view| bench.tool_paint(editor, &view))
            .unwrap_or_default()
            .into_iter()
            .partition(|p| matches!(p, ViewPaint::Solid { .. }));
        if float.is_none() {
            commands.extend(self.render_scene(gpu, bench, editor, &solids));
            let loading = |l: &SceneLayer| l.renderer.as_ref().is_some_and(|r| r.is_loading());
            bench.set_loading(
                self.pictures.is_working() || self.scene.as_ref().is_some_and(loading),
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
                (zoom != 1.0).then(|| [target.width as f32 / zoom, target.height as f32 / zoom]),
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
        self.ui.draw_with(&mut canvas, ui, |canvas, command| {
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
        self.release_scene(gpu)
    }
}

/// The rectangle at `at` of `size` pixels, in units of `zoom` pixels.
pub(crate) fn units(at: (f32, f32), size: (u32, u32), zoom: f32) -> quasar_ui::Rect {
    quasar_ui::Rect::new(
        at.0 / zoom,
        at.1 / zoom,
        size.0 as f32 / zoom,
        size.1 as f32 / zoom,
    )
}

/// This frame's input for a window drawn at `zoom`.
pub(crate) fn window_input(input: &quasar_input::FrameInput, zoom: f32) -> quasar_ui::UiInput {
    let mut input = from_frame_input(input, &UiBindings::default());
    input.pointer = input
        .pointer
        .map(|p| quasar_ui::Vec2::new(p.x / zoom, p.y / zoom));
    input
}

/// Renders the workbench for `editor` offscreen to a PNG.
pub fn workbench_screenshot(
    editor: &Editor,
    size: (u32, u32),
    path: &std::path::Path,
    content: &ViewportContent,
) -> Result<(), String> {
    let mut bench = Workbench::default();
    let (measure, _) = editor_text()?;
    let rect = quasar_ui::Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    bench.prepare(editor, rect, 1.0, &measure);
    render_workbench(&mut bench, editor, size, 1.0, path, content)
}

/// Renders a workbench as it stands (menus open, a drag under way) for
/// `editor` offscreen to a PNG. Drive it with [`Workbench::update`] at
/// `size` first (divided by `zoom`, how much larger than usual to draw it).
pub fn render_workbench(
    bench: &mut Workbench,
    editor: &Editor,
    size: (u32, u32),
    zoom: f32,
    path: &std::path::Path,
    content: &ViewportContent,
) -> Result<(), String> {
    let gpu = Gpu::headless().map_err(|e| e.to_string())?;
    let target =
        quasar_frame::OffscreenTarget::new(&gpu, size.0, size.1).map_err(|e| e.to_string())?;
    let (measure, text) = editor_text()?;
    let mut view = WorkbenchView::new(&gpu, Some(text)).map_err(|e| e.to_string())?;
    bench.code_mut().cell = view.set_zoom(zoom)?;
    let rect = units((0.0, 0.0), size, zoom);
    bench.prepare(editor, rect, 1.0, &measure);
    view.still = true;
    view.set_content(&gpu, content).map_err(|e| e.to_string())?;
    let report = target
        .render(&gpu, |gpu, t| view.commands(gpu, t, bench, editor))
        .map_err(|e| e.to_string())?;
    let image = quasar_frame::Image::new(size.0, size.1, report.rgba).map_err(|e| e.to_string())?;
    image.write_png(path).map_err(|e| e.to_string())?;
    view.release(&gpu).map_err(|e| e.to_string())?;
    drop(view);
    target.release(&gpu).map_err(|e| e.to_string())?;
    gpu.wait().map_err(|e| e.to_string())
}

/// A screenshot hook for [`Editor`]: renders the workbench offscreen
/// (headless GPU) as the window would show it.
pub fn offscreen_hook(content: ViewportContent) -> crate::editor::ScreenshotHook {
    Box::new(
        move |editor: &Editor, path: &std::path::Path, size: (u32, u32)| {
            workbench_screenshot(editor, size, path, &content)
        },
    )
}

#[derive(Debug)]
pub struct GuiError(pub String);

impl std::fmt::Display for GuiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GuiError {}

/// How the window runs.
#[derive(Default)]
pub struct WindowOptions {
    /// Close after this many frames (smoke tests).
    pub quit_after: Option<u64>,
    /// Serve remote control on this address while the window is open.
    pub listen: Option<String>,
    /// Draws the game's content in the viewport.
    pub content: ViewportContent,
    /// Start the game as soon as the window is open.
    pub play: bool,
    /// What went wrong on the way here, to tell the person.
    pub problems: Vec<String>,
}

struct WorkbenchApp {
    watcher: Option<quasar_assets::AssetWatcher>,
    /// The folder the asset panel showed last, and whether files changed in
    /// others since it was read.
    asset_folder: String,
    changed_elsewhere: bool,
    handle: EditorHandle,
    bench: Workbench,
    control: quasar_runtime::App,
    measure: ShapedTextMeasure,
    text: Option<TextRenderer>,
    content: ViewportContent,
    gpu: Option<Gpu>,
    surface: Option<FrameSurface>,
    view: Option<WorkbenchView>,
    quit_after: Option<u64>,
    /// Draws only when something changed.
    gate: crate::workbench::RedrawGate,
    /// When this frame's update started (for the Profiler panel).
    frame_start: Option<std::time::Instant>,
    /// The workbench as the platform screen reader sees it.
    access: quasar_ui::access::AccessBridge,
    /// Pixels to a unit of the workbench.
    zoom: f32,
    /// The project's name, and the window's title.
    project: Option<String>,
    title: String,
    /// A file to make when the window shows the project.
    ready: Option<std::ffi::OsString>,
    /// Start the game when the window is up.
    play: bool,
    /// The session as last written, and when.
    session: (Option<crate::session::Session>, std::time::Instant),
    /// Floating panel windows, by float id.
    floats: BTreeMap<u32, FloatWindow>,
    /// This frame's redraw is for floating windows only.
    floats_only: bool,
    /// The running game got this window's input last frame.
    game_input: bool,
    /// The game has the mouse (hidden and locked).
    game_mouse: bool,
}

/// What the person did this frame, for the game running in the viewport at
/// `view` (window pixels): the game's window is the viewport, so the
/// pointer is relative to its corner and clicks elsewhere are left out. The
/// editor keeps F1 and its play keys, F5 to F8.
pub fn play_commands(
    input: &quasar_input::FrameInput,
    view: quasar_ui::Rect,
) -> Vec<quasar_input::InputCommand> {
    use quasar_input::{InputCommand as C, InputEvent as E, KeyState};
    let kept = |key: Key| matches!(key, Key::F1 | Key::F5 | Key::F6 | Key::F7 | Key::F8);
    let inside = |(x, y): (f64, f64)| view.contains(quasar_ui::Vec2::new(x as f32, y as f32));
    let local = |(x, y): (f64, f64)| (x - f64::from(view.x), y - f64::from(view.y));
    let mut out = Vec::new();
    let (mut moved, mut button_down) = (false, false);
    for event in input.events() {
        match event {
            E::Key {
                key, state, text, ..
            } => {
                if key.is_some_and(kept) {
                    continue;
                }
                if let Some(key) = key {
                    out.push(match state {
                        KeyState::Pressed => C::Press(*key),
                        KeyState::Repeat => C::Repeat(*key),
                        KeyState::Released => C::Release(*key),
                    });
                }
                out.extend(text.clone().map(C::Text));
            }
            E::Text(text) => out.push(C::Text(text.clone())),
            E::MouseButton {
                button,
                pressed,
                position,
                ..
            } => {
                let at = position.or(input.cursor_physical());
                if !pressed {
                    out.push(C::MouseUp(*button));
                } else if at.is_some_and(inside) {
                    button_down = true;
                    let (x, y) = local(at.expect("checked"));
                    out.push(C::Cursor(x, y));
                    out.push(C::MouseDown(*button));
                }
            }
            E::Scroll { lines, pixels, .. } if input.cursor_physical().is_some_and(inside) => {
                // About 16 pixels to a line, for touchpads.
                out.push(C::Scroll(
                    lines.0 + pixels.0 / 16.0,
                    lines.1 + pixels.1 / 16.0,
                ));
            }
            E::CursorMoved { .. } | E::CursorLeft => moved = true,
            _ => {}
        }
    }
    // The pointer keeps moving outside while a button is held (a drag).
    let dragging = button_down
        || [
            quasar_input::MouseButton::Left,
            quasar_input::MouseButton::Right,
            quasar_input::MouseButton::Middle,
        ]
        .into_iter()
        .any(|b| input.mouse_held(b));
    match input.cursor_physical() {
        // Left alone, so an agent that plays along can point too.
        _ if !moved => {}
        Some(at) if inside(at) || dragging => {
            let (x, y) = local(at);
            out.push(C::Cursor(x, y));
        }
        _ => out.push(C::CursorLeave),
    }
    let motion = input.relative_motion();
    if motion != (0.0, 0.0) {
        out.push(C::Motion(motion.0, motion.1));
    }
    out
}

/// An OS window showing floating panels.
struct FloatWindow {
    key: quasar_app::WindowKey,
    surface: Option<FrameSurface>,
    view: Option<WorkbenchView>,
    /// The editor asked for it to close (otherwise the person closed it,
    /// and its panels dock back).
    closing: bool,
    /// Frames still to draw, and what was drawn last.
    draw: u8,
    drawn: (String, u64),
    title: String,
}

/// Where a window is on the screen and its size, in units of `zoom` pixels.
fn screen_rect(window: &quasar_window::GameWindow, zoom: f32) -> Option<quasar_ui::Rect> {
    let at = window.native().inner_position().ok()?;
    let size = window.inner_size();
    Some(units(
        (at.x as f32, at.y as f32),
        (size.width, size.height),
        zoom,
    ))
}

/// The keys shortcuts can use, with their chord names: letters, digits,
/// F1 to F12, Delete and Escape.
fn shortcut_keys() -> &'static [(Key, String)] {
    static KEYS: std::sync::OnceLock<Vec<(Key, String)>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        let mut names: Vec<(String, String)> = Vec::new();
        for c in 'A'..='Z' {
            names.push((format!("Key{c}"), c.to_ascii_lowercase().to_string()));
        }
        for d in 0..=9 {
            names.push((format!("Digit{d}"), d.to_string()));
        }
        for f in 1..=12 {
            names.push((format!("F{f}"), format!("f{f}")));
        }
        names.push(("Delete".into(), "delete".into()));
        names.push(("Escape".into(), "escape".into()));
        names.push(("End".into(), "end".into()));
        names.push(("ArrowUp".into(), "up".into()));
        names.push(("ArrowDown".into(), "down".into()));
        for d in 0..=9 {
            names.push((format!("Numpad{d}"), format!("num{d}")));
        }
        names
            .into_iter()
            .filter_map(|(code, name)| Some((Key::from_name(&code)?, name)))
            .collect()
    })
}

/// The keys that fly the viewport's camera: W, A, S and D or the arrows, E
/// and Q for up and down, and Shift to go faster.
fn fly_keys(input: &quasar_input::FrameInput) -> crate::workbench::FlyKeys {
    static KEYS: std::sync::OnceLock<BTreeMap<&str, Key>> = std::sync::OnceLock::new();
    let keys = KEYS.get_or_init(|| {
        [
            "KeyW",
            "KeyA",
            "KeyS",
            "KeyD",
            "KeyE",
            "KeyQ",
            "ArrowUp",
            "ArrowLeft",
            "ArrowDown",
            "ArrowRight",
            "ShiftLeft",
            "ShiftRight",
        ]
        .into_iter()
        .filter_map(|name| Some((name, Key::from_name(name)?)))
        .collect()
    });
    let down = |names: &[&str]| {
        let mut held = names.iter().filter_map(|name| keys.get(name));
        held.any(|key| input.held(*key))
    };
    let between =
        |more: &[&str], less: &[&str]| f32::from(i8::from(down(more)) - i8::from(down(less)));
    crate::workbench::FlyKeys {
        right: between(&["KeyD", "ArrowRight"], &["KeyA", "ArrowLeft"]),
        up: between(&["KeyE"], &["KeyQ"]),
        forward: between(&["KeyW", "ArrowUp"], &["KeyS", "ArrowDown"]),
        fast: down(&["ShiftLeft", "ShiftRight"]),
    }
}

/// Keyboard chords for [`Workbench::shortcut`] pressed this frame, as
/// [`crate::workbench::normalize_chord`] writes them (`ctrl+alt+shift+k`).
fn chords(input: &quasar_input::FrameInput) -> Vec<String> {
    use quasar_input::{InputEvent, KeyState};
    let keys = shortcut_keys();
    // The modifiers each key was pressed with: on a slow frame both may be
    // up again by now.
    input
        .events()
        .iter()
        .filter_map(|event| {
            let InputEvent::Key {
                key: Some(key),
                state: KeyState::Pressed,
                modifiers: m,
                ..
            } = event
            else {
                return None;
            };
            let (_, name) = keys.iter().find(|(k, _)| k == key)?;
            let mut chord = String::new();
            if m.control || m.super_key {
                chord.push_str("ctrl+");
            }
            if m.alt {
                chord.push_str("alt+");
            }
            if m.shift {
                chord.push_str("shift+");
            }
            chord.push_str(name);
            Some(chord)
        })
        .collect()
}

impl WorkbenchApp {
    /// Draws the interface as large as the person or else the screen, at
    /// `scale`, asks for.
    fn fit_zoom(&mut self, scale: f64) -> Result<(), GuiError> {
        let zoom = crate::prefs::of(&self.handle.lock()).zoom(scale);
        if zoom == self.zoom {
            return Ok(());
        }
        self.zoom = zoom;
        if let Some(view) = &mut self.view {
            self.bench.code_mut().cell = view.set_zoom(zoom).map_err(GuiError)?;
        }
        for float in self.floats.values_mut() {
            if let Some(view) = &mut float.view {
                view.set_zoom(zoom).map_err(GuiError)?;
            }
            float.draw = 2;
        }
        self.gate = Default::default();
        Ok(())
    }

    /// Writes where the person is now and then, for the next start (also
    /// after a crash).
    fn keep_session(&mut self, context: &AppContext<'_>, editor: &mut Editor) {
        if self.session.1.elapsed() < SESSION_EVERY {
            return;
        }
        if let Some(window) = context.window {
            let window = window.native();
            let maximized = window.is_maximized();
            let size = window.inner_size();
            let old = crate::session::window(editor).filter(|_| maximized);
            // Maximized, it goes back to the place it had before.
            let place = old.or_else(|| {
                let at = window.outer_position().unwrap_or_default();
                Some(crate::session::WindowPlace {
                    x: at.x,
                    y: at.y,
                    width: size.width,
                    height: size.height,
                    maximized,
                })
            });
            if let Some(place) = place.filter(|p| p.width > 0 && p.height > 0) {
                crate::session::set_window(
                    editor,
                    crate::session::WindowPlace { maximized, ..place },
                );
            }
        }
        self.session.0 = crate::session::keep(editor, self.session.0.take());
        self.session.1 = std::time::Instant::now();
    }

    /// Gives the running game this frame's input when it is the one played,
    /// the viewport's size, and the mouse if it asked for it.
    fn feed_game(&mut self, context: &mut AppContext<'_>) {
        let handle = self.handle.clone();
        let mut editor = handle.lock();
        let play = editor.state().play;
        let takes = context.focused && self.bench.game_takes_input(&editor);
        let mut wants_mouse = false;
        if play.mode != crate::PlayMode::Stopped
            && !play.process
            && let Some(view) = self.bench.viewport_rect()
            && let Some(host) = editor.play_host()
        {
            let zoom = self.zoom;
            let view = quasar_ui::Rect::new(
                view.x * zoom,
                view.y * zoom,
                view.width * zoom,
                view.height * zoom,
            );
            host.set_view((view.width as u32, view.height as u32), zoom.into(), takes);
            let sent = if takes {
                host.input(&play_commands(context.input, view))
            } else if self.game_input {
                host.input(&[quasar_input::InputCommand::ReleaseAll])
            } else {
                Ok(())
            };
            if let Err(e) = sent {
                self.bench.set_status(e);
            }
            wants_mouse = takes && host.wants_mouse();
        }
        self.game_input = takes;
        if wants_mouse != self.game_mouse
            && let Some(window) = context.window
        {
            self.game_mouse = wants_mouse;
            if let Err(e) = window.capture_cursor(wants_mouse) {
                self.bench
                    .set_status(format!("the game cannot have the mouse: {e}"));
            }
        }
    }

    /// Opens a window for each new float, closes windows of floats that
    /// went, and runs each floating window's frame. True to quit.
    fn update_floats(&mut self, context: &mut AppContext<'_>, editor: &mut Editor) -> bool {
        let wanted = self.bench.float_windows();
        for w in &wanted {
            if let Some(f) = self.floats.get_mut(&w.id) {
                if f.title != w.title {
                    f.title = w.title.clone();
                    if let Some(window) = context.secondary_window(f.key) {
                        window.native().set_title(&float_title(&w.title));
                    }
                }
                continue;
            }
            // Window sizes are in the screen's units, which the person may
            // have made the interface larger or smaller than.
            let own = self.zoom / context.scale_factor.max(0.1) as f32;
            let size = w.rect.map_or((480, 600), |r| {
                (
                    (r[2].max(160.0) * own) as u32,
                    (r[3].max(120.0) * own) as u32,
                )
            });
            let config = WindowConfig {
                title: float_title(&w.title),
                application_id: "quasar-editor".into(),
                size,
                minimum_size: (200, 120),
                fullscreen: false,
                resizable: true,
                ..Default::default()
            };
            if let Some(key) = context.open_window(config) {
                self.floats.insert(
                    w.id,
                    FloatWindow {
                        key,
                        surface: None,
                        view: None,
                        closing: false,
                        draw: 2,
                        drawn: (String::new(), 0),
                        title: w.title.clone(),
                    },
                );
            }
        }
        for (id, f) in &mut self.floats {
            if !f.closing && !wanted.iter().any(|w| w.id == *id) {
                f.closing = true;
                context.close_window(f.key);
            }
        }
        let mut quit = false;
        let dt = context.timing.frame_elapsed.as_secs_f32();
        let ids: Vec<u32> = self.floats.keys().copied().collect();
        for id in ids {
            let f = &self.floats[&id];
            if f.closing {
                continue;
            }
            let (Some(window), Some(frame_input)) =
                (context.secondary_window(f.key), context.window_input(f.key))
            else {
                continue;
            };
            let input = window_input(frame_input, self.zoom);
            let size = window.inner_size();
            let rect = units((0.0, 0.0), (size.width, size.height), self.zoom);
            let screen = screen_rect(window, self.zoom);
            if let Some(r) = screen {
                self.bench.set_float_rect(id, [r.x, r.y, r.width, r.height]);
            }
            let measure: &dyn TextMeasure = if f.view.is_some() {
                &self.measure
            } else {
                &BitmapTextMeasure
            };
            let out = self.bench.update_float(
                editor,
                id,
                &input,
                rect,
                1.0,
                measure,
                dt,
                screen.map(|r| quasar_ui::Vec2::new(r.x, r.y)),
            );
            quit |= out.quit;
            // Keys typed in this window: the code editor and terminal, then
            // the workbench's shortcuts.
            let keys = crate::keys::from_frame_input(frame_input);
            let taken = self.bench.keys(editor, &keys);
            for chord in chords(frame_input) {
                if taken && !matches!(chord.as_str(), "f1" | "f5" | "f6" | "f7" | "f8") {
                    continue;
                }
                quit |= self.bench.shortcut(editor, &chord).quit;
            }
            window.set_cursor_shape(cursor_shape(self.bench.float_cursor(id)));
            let zoom = self.zoom;
            let area = self.bench.ime_area(editor, Some(id));
            window.set_ime_area(area.map(|a| a.map(|v| v * zoom)));
            let key = (format!("{input:?}"), self.bench.paint_key(editor));
            let f = self.floats.get_mut(&id).expect("listed above");
            if key != f.drawn {
                f.drawn = key;
                f.draw = 2;
            }
            if f.draw > 0 {
                context.request_redraw();
            }
        }
        quit
    }

    /// Makes the surface of a floating window that just opened, on the
    /// main window's device.
    fn float_opened(&mut self, context: &AppContext<'_>, key: quasar_app::WindowKey) {
        let Some((id, f)) = self.floats.iter_mut().find(|(_, f)| f.key == key) else {
            return;
        };
        let (Some(gpu), Some(window)) = (&self.gpu, context.secondary_window(key)) else {
            return;
        };
        if let Some(rect) = self
            .bench
            .float_windows()
            .into_iter()
            .find(|w| w.id == *id)
            .and_then(|w| w.rect)
        {
            let rect = rect.map(|v| v * self.zoom);
            // Keep it on the screen it opens on.
            let (mut x, mut y) = (rect[0], rect[1]);
            if let Some(monitor) = window.native().current_monitor() {
                let (at, size) = (monitor.position(), monitor.size());
                let right = at.x as f32 + size.width as f32 - rect[2];
                let bottom = at.y as f32 + size.height as f32 - rect[3];
                x = x.min(right).max(at.x as f32);
                y = y.min(bottom).max(at.y as f32);
            }
            window
                .native()
                .set_outer_position(quasar_window::winit::dpi::PhysicalPosition::new(
                    x as i32, y as i32,
                ));
        }
        let size = window.inner_size();
        let made = (|| -> Result<(FrameSurface, WorkbenchView), String> {
            let surface =
                FrameSurface::for_window_on(gpu, window.shared_native(), size.width, size.height)
                    .map_err(|e| e.to_string())?;
            let (_, text) = editor_text()?;
            let mut view = WorkbenchView::new(gpu, Some(text)).map_err(|e| e.to_string())?;
            view.set_zoom(self.zoom)?;
            Ok((surface, view))
        })();
        match made {
            Ok((surface, view)) => {
                f.surface = Some(surface);
                f.view = Some(view);
                f.draw = 2;
            }
            Err(e) => {
                self.bench.set_status(format!("floating window: {e}"));
            }
        }
    }

    /// Draws the floating windows that changed.
    fn render_floats(&mut self) -> Result<(), GuiError> {
        let (Some(gpu), Some(editor)) = (&mut self.gpu, Some(self.handle.lock())) else {
            return Ok(());
        };
        for (id, f) in &mut self.floats {
            if f.draw == 0 || f.closing {
                continue;
            }
            f.draw -= 1;
            if let (Some(surface), Some(view)) = (&mut f.surface, &mut f.view) {
                let bench = &self.bench;
                surface
                    .render(gpu, CompletionPolicy::Poll, |gpu, target| {
                        view.commands_for(gpu, target, bench, &editor, Some(*id))
                    })
                    .map_err(|e| GuiError(e.to_string()))?;
            }
        }
        Ok(())
    }

    fn init(&mut self, context: &mut AppContext<'_>) -> Result<(), GuiError> {
        if self.view.is_some() {
            return Ok(());
        }
        let window = context.window.ok_or_else(|| GuiError("no window".into()))?;
        let size = window.inner_size();
        let (gpu, surface) =
            FrameSurface::for_window(window.shared_native(), size.width, size.height)
                .map_err(|e| GuiError(e.to_string()))?;
        let mut view =
            WorkbenchView::new(&gpu, self.text.take()).map_err(|e| GuiError(e.to_string()))?;
        if let Err(e) = view.set_content(&gpu, &self.content) {
            eprintln!("editor: game renderer: {e}");
        }
        self.bench.code_mut().cell = view.set_zoom(self.zoom).map_err(GuiError)?;
        self.view = Some(view);
        self.gpu = Some(gpu);
        self.surface = Some(surface);
        Ok(())
    }

    fn release(&mut self) -> Result<(), GuiError> {
        if let Some(gpu) = self.gpu.take() {
            gpu.wait().map_err(|e| GuiError(e.to_string()))?;
            if let Some(mut view) = self.view.take() {
                let _ = view.release(&gpu);
            }
            self.surface = None;
        }
        Ok(())
    }
}

impl Application for WorkbenchApp {
    type Error = GuiError;

    fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), GuiError> {
        self.init(context)
    }

    fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, GuiError> {
        let started = std::time::Instant::now();
        // The game's input, remote requests and play mode first, then the
        // person's input for the editor.
        self.feed_game(context);
        let ended = self.handle.lock().play_error().is_some();
        self.control.frame(context.timing.frame_elapsed);
        if !ended && let Some(why) = self.handle.lock().play_error() {
            self.bench.set_status(format!("Play stopped: {why}"));
        }
        if self.control.exit_requested().is_some() {
            return Ok(Flow::Exit);
        }
        self.fit_zoom(context.scale_factor)?;
        let zoom = self.zoom;
        let mut input = window_input(context.input, zoom);
        // A screen reader's requests act like the matching keys and clicks.
        let reader = context.window.map(|w| w.screen_reader());
        if let Some(reader) = reader {
            input.access = self.access.requests(&reader.take_requests());
        }
        // Files changed on disk: rescan the asset panel and its thumbnails.
        if self.watcher.is_none() {
            let root = self.handle.lock().assets_root().to_path_buf();
            self.watcher = quasar_assets::AssetWatcher::new(&root, "").ok();
        }
        // Only changes in the folder the asset panel shows matter (an asset
        // root with busy subfolders must not keep the window redrawing).
        // The others wait until it shows another one.
        let folder = self.handle.lock().state().asset_folder.clone();
        let mut changed =
            folder != self.asset_folder && std::mem::take(&mut self.changed_elsewhere);
        if let Some(batch) = self.watcher.as_ref().map(|w| w.poll()) {
            let parent = |p: &str| p.rsplit_once('/').map_or("", |(parent, _)| parent) == folder;
            let here = batch.paths.iter().any(|p| parent(p.as_str()));
            changed |= here || !batch.errors.is_empty() || batch.dropped > 0;
            self.changed_elsewhere |= !changed && !batch.paths.is_empty();
        }
        self.asset_folder = folder;
        if changed {
            self.bench.refresh_assets();
            if let Some(view) = self.view.as_mut() {
                view.forget_thumbnails();
            }
        }
        if let Some(view) = self.view.as_mut() {
            view.set_pointer(input.pointer.map(|p| [p.x, p.y]));
        }
        let rect = units((0.0, 0.0), context.size, zoom);
        let mut quit = false;
        {
            let handle = self.handle.clone();
            let mut editor = handle.lock();
            // A requested reload builds in the background; once built, the
            // window closes and the new editor opens in its place.
            let reload = crate::reload::poll(&mut editor);
            if let Some(mistake) = reload.mistake {
                self.bench.show_code(&mut editor, mistake);
            }
            if let Some(status) = reload.status {
                self.bench.set_status(status);
            }
            quit |= reload.reopen;
            if reload.play || std::mem::take(&mut self.play) && self.view.is_some() {
                self.bench.play(&mut editor);
            }
            self.keep_session(context, &mut editor);
            self.bench
                .set_screen_rect(context.window.and_then(|w| screen_rect(w, zoom)));
            let measure: &dyn TextMeasure = if self.view.is_some() {
                &self.measure
            } else {
                &BitmapTextMeasure
            };
            self.bench.set_fly_keys(fly_keys(context.input));
            let out = self.bench.update(
                &mut editor,
                &input,
                rect,
                1.0,
                measure,
                context.timing.frame_elapsed.as_secs_f32(),
            );
            quit |= out.quit;
            if let Some(page) = out.page
                && let Err(e) = open_page(&page)
            {
                self.bench.set_status(format!("{page}: {e}"));
            }
            if out.projects
                && let Err(e) = open_projects()
            {
                self.bench.set_status(format!("projects: {e}"));
            }
            // The code editor or terminal takes the keys when it has the
            // keyboard; the workbench's own shortcuts get the rest.
            let keys = crate::keys::from_frame_input(context.input);
            let taken = self.bench.keys(&mut editor, &keys);
            for chord in chords(context.input) {
                if taken && !matches!(chord.as_str(), "f1" | "f5" | "f6" | "f7" | "f8") {
                    continue;
                }
                quit |= self.bench.shortcut(&mut editor, &chord).quit;
            }
            // Draw only when something on screen may have changed: new
            // input, rebuilt panels, a new status line, a drag, or a
            // running game. An idle editor draws nothing.
            if let Some(reader) = reader {
                self.access.set_scale(zoom);
                if reader.is_active() {
                    let full = reader.take_full_tree_request();
                    self.bench.update_access_text(&editor);
                    if let Some(update) = self.access.update(self.bench.ui(), "Quasar Editor", full)
                    {
                        reader.update(|| update);
                    }
                } else {
                    self.access.reset();
                }
            }
            if let Some(window) = context.window {
                let title = window_title(&editor, &self.project);
                if title != self.title {
                    window.native().set_title(&title);
                    self.title = title;
                }
                window.set_cursor_shape(cursor_shape(self.bench.cursor(&editor)));
                let area = self.bench.ime_area(&editor, None);
                window.set_ime_area(area.map(|a| a.map(|v| v * zoom)));
            }
            quit |= self.update_floats(context, &mut editor);
            let draw = self.gate.should_draw(&self.bench, &editor, &input);
            // A redraw asked for only by floating windows leaves the main
            // window as it is.
            self.floats_only = !draw && self.floats.values().any(|f| f.draw > 0);
            if draw {
                context.request_redraw();
                self.frame_start = Some(started);
            } else {
                editor
                    .stats_mut()
                    .record_frame(started.elapsed().as_micros() as u64, false);
            }
        }
        if quit || self.quit_after.is_some_and(|n| context.frame >= n) {
            return Ok(Flow::Exit);
        }
        Ok(Flow::Continue)
    }

    fn render(&mut self, _: &mut AppContext<'_>) -> Result<Flow, GuiError> {
        let started = self.frame_start.take();
        let main = started.is_some() || !std::mem::take(&mut self.floats_only);
        if main
            && let (Some(gpu), Some(surface), Some(view)) =
                (&mut self.gpu, &mut self.surface, &mut self.view)
        {
            let mut editor = self.handle.lock();
            let bench = &self.bench;
            surface
                .render(gpu, CompletionPolicy::Poll, |gpu, target| {
                    view.commands(gpu, target, bench, &editor)
                })
                .map_err(|e| GuiError(e.to_string()))?;
            if let Some(ready) = self.ready.take() {
                // The launcher waits for this window.
                let _ = std::fs::write(ready, "");
            }
            if let Some(started) = started {
                editor
                    .stats_mut()
                    .record_frame(started.elapsed().as_micros() as u64, true);
            }
        }
        self.render_floats()?;
        Ok(Flow::Continue)
    }

    fn suspended(&mut self, _: &mut AppContext<'_>) -> Result<(), GuiError> {
        self.release()
    }

    fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), GuiError> {
        self.release()
    }
}

impl DesktopApplication for WorkbenchApp {
    fn close_requested(&mut self, context: &mut AppContext<'_>) -> Result<bool, GuiError> {
        let handle = self.handle.clone();
        let close = self.bench.request_quit(&mut handle.lock());
        if !close {
            context.request_redraw();
        }
        Ok(close)
    }

    fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), GuiError> {
        self.init(context)
    }

    fn configure_window(&mut self, window: &mut quasar_window::GameWindow) -> Result<(), GuiError> {
        let mut bindings = Bindings::default();
        bindings
            .bind("ui_up", Binding::key(Key::ArrowUp))
            .bind("ui_down", Binding::key(Key::ArrowDown))
            .bind("ui_left", Binding::key(Key::ArrowLeft))
            .bind("ui_right", Binding::key(Key::ArrowRight))
            .bind("ui_next", Binding::key(Key::Tab))
            .bind("ui_activate", Binding::key(Key::Enter))
            .bind("ui_cancel", Binding::key(Key::Escape));
        window
            .input
            .set_bindings(bindings)
            .map_err(|e| GuiError(e.to_string()))?;
        let _ = window.capture_cursor(false);
        if let Some(place) = crate::session::window(&self.handle.lock()) {
            put_window(window.native(), place);
        }
        Ok(())
    }

    fn window_opened(
        &mut self,
        context: &mut AppContext<'_>,
        key: quasar_app::WindowKey,
    ) -> Result<(), GuiError> {
        self.float_opened(context, key);
        Ok(())
    }

    fn window_closing(
        &mut self,
        _context: &mut AppContext<'_>,
        key: quasar_app::WindowKey,
    ) -> Result<(), GuiError> {
        let Some(id) = self
            .floats
            .iter()
            .find(|(_, f)| f.key == key)
            .map(|(id, _)| *id)
        else {
            return Ok(());
        };
        let f = self.floats.remove(&id).expect("found above");
        if let Some(gpu) = &self.gpu {
            let _ = gpu.wait();
            if let Some(mut view) = f.view {
                let _ = view.release(gpu);
            }
        }
        drop(f.surface);
        // The person closed it: its panels go back to the main window.
        if !f.closing {
            let mut editor = self.handle.lock();
            self.bench.dock_float(&mut editor, id);
        }
        Ok(())
    }

    fn secondary_window_event(
        &mut self,
        context: &mut AppContext<'_>,
        key: quasar_app::WindowKey,
        event: &quasar_window::winit::event::WindowEvent,
    ) -> Result<(), GuiError> {
        use quasar_window::winit::event::WindowEvent;
        if !matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            return Ok(());
        }
        let (Some(f), Some(window), Some(gpu)) = (
            self.floats.values_mut().find(|f| f.key == key),
            context.secondary_window(key),
            &self.gpu,
        ) else {
            return Ok(());
        };
        if let (Some(surface), Some(view)) = (&mut f.surface, &mut f.view) {
            let size = window.inner_size();
            let _ = surface.finish(gpu);
            let _ = view.release_targets(gpu);
            surface.resize(size.width, size.height);
            f.draw = 2;
        }
        Ok(())
    }

    fn window_event(
        &mut self,
        context: &mut AppContext<'_>,
        event: &quasar_window::winit::event::WindowEvent,
    ) -> Result<(), GuiError> {
        use quasar_window::winit::event::WindowEvent;
        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) && let (Some(window), Some(surface), Some(view), Some(gpu)) = (
            context.window,
            &mut self.surface,
            &mut self.view,
            &mut self.gpu,
        ) {
            let size = window.inner_size();
            let _ = surface.finish(gpu);
            let _ = view.release_targets(gpu);
            surface.resize(size.width, size.height);
        }
        Ok(())
    }
}

/// Puts the window where it was, if a screen is still there.
fn put_window(window: &quasar_window::winit::window::Window, place: crate::session::WindowPlace) {
    use quasar_window::winit::dpi::{PhysicalPosition, PhysicalSize};
    let _ = window.request_inner_size(PhysicalSize::new(place.width, place.height));
    // Enough of its top edge to take hold of.
    let (x, y) = (i64::from(place.x), i64::from(place.y));
    let seen = window.available_monitors().any(|m| {
        let (at, size) = (m.position(), m.size());
        let (left, top) = (i64::from(at.x), i64::from(at.y));
        x + i64::from(place.width) > left + 100
            && x + 100 < left + i64::from(size.width)
            && y >= top
            && y + 40 < top + i64::from(size.height)
    });
    if seen {
        window.set_outer_position(PhysicalPosition::new(place.x, place.y));
    }
    window.set_maximized(place.maximized);
}

/// The main window's title: the scene, with a star while something is not
/// saved, and the project.
fn window_title(editor: &Editor, project: &Option<String>) -> String {
    let star = if editor.unsaved().is_empty() { "" } else { "*" };
    let scene = crate::workbench::scene_name(editor);
    match project {
        Some(name) => format!("{star}{scene} - {name} - Quasar Editor"),
        None => format!("{star}{scene} - Quasar Editor"),
    }
}

/// Shows a web page in the person's browser.
fn open_page(page: &str) -> Result<(), String> {
    let (program, args): (&str, &[&str]) = if cfg!(windows) {
        ("cmd", &["/c", "start", ""])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    detached(std::process::Command::new(program).args(args).arg(page))
}

/// Opens the launcher, to open or make another project beside this one.
fn open_projects() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    detached(std::process::Command::new(exe).arg("launcher"))
}

/// Starts a program that lives on its own.
fn detached(command: &mut std::process::Command) -> Result<(), String> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    // Someone has to take note of its end.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// A floating panel window's title.
fn float_title(panels: &str) -> String {
    format!("{panels} - Quasar Editor")
}

/// The window's pointer shape for a UI's cursor hint.
pub fn cursor_shape(hint: quasar_ui::CursorHint) -> quasar_window::CursorShape {
    use quasar_ui::CursorHint as H;
    use quasar_window::CursorShape as S;
    match hint {
        H::Default => S::Default,
        H::Pointer => S::Pointer,
        H::Text => S::Text,
        H::ResizeHorizontal => S::ResizeHorizontal,
        H::ResizeVertical => S::ResizeVertical,
        H::Move => S::Move,
        H::Grab => S::Grab,
        H::Grabbing => S::Grabbing,
        H::Crosshair => S::Crosshair,
        H::NotAllowed => S::NotAllowed,
        H::Progress => S::Progress,
    }
}

/// The system clipboard (in process when there is none), shared by the
/// workbench's text fields and the code panels.
pub(crate) fn system_clipboard() -> crate::code_panel::SharedClipboard {
    let system = std::sync::Arc::new(std::sync::Mutex::new(quasar_window::Clipboard::new()));
    let (get, set) = (system.clone(), system);
    std::sync::Arc::new(std::sync::Mutex::new(Box::new(
        quasar_ui::FnClipboard::new(
            move || get.lock().ok()?.get_text(),
            move |text: String| {
                if let Ok(mut c) = set.lock() {
                    c.set_text(text);
                }
            },
        ),
    )))
}

/// Opens the editor window on `editor`. Agents can drive the same editor
/// over remote control while it is open (`options.listen`).
pub fn run(editor: Editor, options: WindowOptions) -> Result<(), String> {
    let handle = EditorHandle::new(editor);
    handle.lock().set_windowed(true);
    let (project, title) = {
        let e = handle.lock();
        let project = e.project_root().map(crate::launcher::project_name);
        let title = window_title(&e, &project);
        (project, title)
    };
    let control = crate::serve::control_app(handle.clone(), options.listen, false);
    let editor = handle.clone();
    let (measure, text) = editor_text()?;
    let mut bench = Workbench::default();
    bench.set_clipboard(system_clipboard());
    if !options.problems.is_empty() {
        bench.tell("Something needs your attention", options.problems);
    }
    let config = AppConfig {
        window: WindowConfig {
            title: title.clone(),
            application_id: "quasar-editor".into(),
            size: (1600, 960),
            minimum_size: (960, 600),
            fullscreen: false,
            resizable: true,
            ..Default::default()
        },
        desktop: DesktopConfig::for_application("quasar-editor"),
        timing: TimingConfig::Variable,
        render: RenderPolicy::Manual,
        max_frame_wait: Duration::from_millis(16),
        frame_interval: None,
        pacing: quasar_app::FramePacing::Wait,
        desktop_errors: Default::default(),
    };
    quasar_app::run(
        WorkbenchApp {
            watcher: None,
            asset_folder: String::new(),
            changed_elsewhere: false,
            handle,
            bench,
            control,
            measure,
            text: Some(text),
            content: options.content,
            gpu: None,
            surface: None,
            view: None,
            quit_after: options.quit_after,
            gate: Default::default(),
            play: options.play,
            project,
            title,
            ready: std::env::var_os(crate::newproject::READY_FILE),
            session: (None, std::time::Instant::now()),
            access: Default::default(),
            frame_start: None,
            zoom: 1.0,
            floats: BTreeMap::new(),
            floats_only: false,
            game_input: false,
            game_mouse: false,
        },
        config,
    )
    .map_err(|e| e.to_string())?;
    let pending = crate::reload::take_pending(&mut editor.lock());
    if pending.is_some() {
        // The new editor may not open the scene, or not start at all.
        if let Err(e) = editor.lock().autosave_scene() {
            eprintln!("autosave: {e}");
        }
    } else {
        editor.lock().drop_scene_copy();
    }
    crate::session::close(&mut editor.lock());
    if let Some((exe, session)) = pending {
        crate::reload::relaunch(&exe, &session)?;
    }
    Ok(())
}
