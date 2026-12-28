//! What the editor paints over the viewport: lines, icons, pictures and
//! gizmos.
use super::*;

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
/// tools paint (a large voxel region shows tens of thousands). Also draws
/// [`ViewPaint::Surface`]s.
pub(super) struct SolidPass {
    states: Vec<quasar_render_3d::RenderState3D>,
    cube: quasar_render_3d::Mesh,
    /// Those of the last frame.
    surfaces: Vec<(Arc<Surface>, quasar_render_3d::Mesh)>,
    /// The face texture ([`edged`]).
    white: (vulkanic_gal::Texture, vulkanic_gal::TextureView),
}

/// Where the light on them comes from.
const LIGHT: [f32; 3] = [0.5, 1.0, 0.3];

/// Boxes one 3D pass takes (the render-3d instance budget).
const SOLIDS_PER_PASS: usize = 4096;

impl SolidPass {
    pub(super) fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let cube = quasar_render_3d::MeshData::cube();
        Ok(Self {
            states: Vec::new(),
            surfaces: Vec::new(),
            cube: quasar_render_3d::Mesh::upload(gpu, &cube.vertices, &cube.indices)?,
            white: quasar_frame::rgba8_texture(gpu, "viewport solid", EDGE, EDGE, &edged())?,
        })
    }

    pub(super) fn render(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: &quasar_render_graph::CameraOverride,
        solids: &[ViewPaint],
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        use quasar_render_3d::{Camera3D, Draw3D, Material, PassOptions, SubmissionConfig};
        let camera = Camera3D {
            view_projection: camera.view_projection(),
            // Towards the light: above, a little to +X and +Z, so each
            // face of a block shades differently.
            light_direction: LIGHT,
        };
        self.keep_surfaces(gpu, solids)?;
        let surfaces = self.surfaces.iter().map(|(_, mesh)| {
            let mut material = Material::textured(&self.white.1);
            (material.transparent, material.depth_write) = (true, false);
            Draw3D {
                mesh,
                model: Mat4::IDENTITY,
                material,
            }
        });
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
            .chain(surfaces)
            .collect();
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

    /// Uploads new surfaces, and lets go of those that are not painted any
    /// more.
    fn keep_surfaces(&mut self, gpu: &Gpu, paint: &[ViewPaint]) -> GraphicsResult<()> {
        let mut known = std::mem::take(&mut self.surfaces);
        for paint in paint {
            let ViewPaint::Surface(surface) = paint else {
                continue;
            };
            if surface.corners.is_empty() {
                continue;
            }
            let old = known.iter().position(|(s, _)| Arc::ptr_eq(s, surface));
            let mesh = match old {
                Some(i) => known.swap_remove(i).1,
                None => upload(gpu, surface)?,
            };
            self.surfaces.push((surface.clone(), mesh));
        }
        for (_, mut mesh) in known {
            mesh.release(gpu)?;
        }
        Ok(())
    }

    pub(super) fn release(mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.cube.release(gpu)?;
        for (_, mesh) in &mut self.surfaces {
            mesh.release(gpu)?;
        }
        for state in &mut self.states {
            state.release(gpu)?;
        }
        Ok(())
    }
}

fn upload(gpu: &Gpu, surface: &Surface) -> GraphicsResult<quasar_render_3d::Mesh> {
    let normal = Vec3::from(LIGHT).normalize().to_array();
    let corner = |(position, _): &([f32; 3], _)| quasar_render_3d::Vertex {
        position: *position,
        // As bright as can be, from every side.
        normal,
        // The middle of the face texture is white.
        uv: [0.5; 2],
    };
    let vertices: Vec<_> = surface.corners.iter().map(corner).collect();
    let colors = surface
        .corners
        .iter()
        .map(|(_, c)| c.map(|v| f32::from(v) / 255.0));
    let colors: Vec<_> = colors.collect();
    let indices: Vec<u32> = (0..vertices.len() as u32).collect();
    quasar_render_3d::Mesh::upload_colored(gpu, &vertices, &colors, &indices)
}

pub(super) fn rgba(c: [u8; 4]) -> Color {
    Color(c)
}

/// The size of text in the viewport, in pixels.
pub(super) const VIEW_TEXT: f32 = 12.0;
/// The size of the text that says what the game could not draw.
pub(super) const PROBLEM_TEXT: f32 = 13.0;

/// What [`ViewPaint`]s are drawn with besides the canvas.
pub(super) struct ViewArt<'a> {
    pub(super) textures: &'a mut Textures,
    pub(super) images: &'a mut ImageFiles,
    pub(super) icons: &'a mut Icons,
    pub(super) text: Option<&'a mut TextRenderer>,
}

impl ViewArt<'_> {
    /// A line of text with its top left at `at`; lines not in
    /// [`view_lines`] may lack letters for a frame.
    pub(super) fn text(
        &mut self,
        canvas: &mut Canvas,
        text: &str,
        size: f32,
        at: [f32; 2],
        color: Color,
    ) {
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

    pub(super) fn draw(&mut self, canvas: &mut Canvas, paint: &[ViewPaint]) {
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
                ViewPaint::Solid { .. } | ViewPaint::Surface(_) => {}
            }
        }
    }

    /// Says what the game could not draw (a missing file, a value it
    /// refuses) along the bottom of the viewport `r`.
    pub(super) fn problem(&mut self, canvas: &mut Canvas, r: quasar_ui::Rect, lines: &[String]) {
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

/// The icons of [`ViewPaint::Icon`] as textures, by name and size.
#[derive(Default)]
pub(super) struct Icons {
    set: Option<quasar_icons::IconSet>,
    ready: BTreeMap<(&'static str, u32), Option<quasar_render_2d::TextureId>>,
}

impl Icons {
    pub(super) fn set(&mut self) -> &mut quasar_icons::IconSet {
        self.set.get_or_insert_with(quasar_icons::IconSet::builtin)
    }

    pub(super) fn get(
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
pub(super) struct ImageFiles {
    loaded: BTreeMap<std::path::PathBuf, Option<quasar_render_2d::TextureId>>,
}

impl ImageFiles {
    pub(super) fn get(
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

    pub(super) fn forget(&mut self, textures: &mut Textures) {
        for t in std::mem::take(&mut self.loaded).into_values().flatten() {
            textures.remove(t);
        }
    }
}

/// `paint` with every colour's alpha scaled by `alpha`.
pub(super) fn fade(mut paint: Vec<ViewPaint>, alpha: f32) -> Vec<ViewPaint> {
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
            ViewPaint::Surface(_) => continue,
        };
        color[3] = (f32::from(color[3]) * alpha) as u8;
    }
    paint
}
