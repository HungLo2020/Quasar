//! The game's renderer: one `quasar-render-3d` feature in a
//! `quasar-render-graph` composer, fed by an `Extract` system.
//!
//! The plugin inserts a [`RenderSetup`], so the same features draw the
//! game binary's frames (`--screenshot`) and the editor's viewport, where
//! the editor runs [`extract`] over the edited scene and puts its camera in
//! the snapshot as a [`CameraOverride`].
use crate::{Pickup, Spin};
use quasar::frame::{Gpu, GraphicsResult};
use quasar::math::Vec3;
use quasar::prelude::*;
use quasar::render_3d::{
    Camera3D, Draw3D, Mat4, Material, Mesh, MeshData, PassOptions, RenderState3D,
};
use quasar::render_graph::runtime::{Extracted, RenderSetup};
use quasar::render_graph::{
    CameraOverride, Composer, FeatureContext, FeatureOutput, FeatureStats, RenderFeature,
};

/// One box to draw: its world matrix (column-major) and colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub model: [[f32; 4]; 4],
    pub color: [f32; 4],
}

/// Everything the renderer draws this frame (the extracted snapshot).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shapes(pub Vec<Shape>);

/// The colour of spinners.
pub const SPINNER: [f32; 4] = [0.30, 0.55, 1.0, 1.0];
/// The colour of nodes that are only a transform.
pub const PLAIN: [f32; 4] = [0.55, 0.58, 0.65, 1.0];

/// `Extract`: a box per transformed entity, standing on its origin. Pickups are cubes in their
/// colour, spinners tall blue posts, anything else a small grey cube.
pub fn extract(
    mut out: ResMut<Extracted>,
    q: Query<(&GlobalTransform, Option<&Pickup>, Option<&Spin>)>,
) {
    let mut shapes: Vec<Shape> = q
        .iter()
        .map(|(g, pickup, spin)| {
            let (size, color) = match (pickup, spin) {
                (Some(p), _) => (Vec3::splat(0.7), [p.color[0], p.color[1], p.color[2], 1.0]),
                (None, Some(_)) => (Vec3::new(0.35, 1.6, 0.35), SPINNER),
                (None, None) => (Vec3::splat(0.3), PLAIN),
            };
            // Boxes stand on their node's origin.
            let model = quasar::math::Mat4::from(g.0)
                * quasar::math::Mat4::from_translation(Vec3::Y * size.y / 2.0)
                * quasar::math::Mat4::from_scale(size);
            Shape {
                model: model.to_cols_array_2d(),
                color,
            }
        })
        .collect();
    // Query order is archetype order; draw in a stable order.
    shapes.sort_by(|a, b| {
        a.model
            .partial_cmp(&b.model)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.insert(Shapes(shapes));
}

/// Adds the renderer to the game's plugin.
pub fn add_renderer(app: &mut App) {
    app.add_plugins(quasar::render_graph::runtime::RenderGraphPlugin)
        .add_systems(Extract, extract)
        .insert_resource(RenderSetup::new(|gpu| {
            let mut composer = Composer::new();
            composer.add(0, WorldFeature::new(gpu)?);
            Ok(composer)
        }));
}

/// The game's own camera, when no tool overrides it.
pub fn game_camera(aspect: f32) -> Mat4 {
    let projection = Mat4::perspective(0.9, aspect, 0.1, 200.0).unwrap_or(Mat4::IDENTITY);
    let view =
        Mat4::look_at([5.0, 4.5, 7.0], [0.0, 0.3, 0.0], [0.0, 1.0, 0.0]).unwrap_or(Mat4::IDENTITY);
    projection * view
}

/// Draws the floor and the [`Shapes`].
pub struct WorldFeature {
    three_d: RenderState3D,
    cube: Mesh,
    _white: quasar::gal::Texture,
    white: quasar::gal::TextureView,
}

impl WorldFeature {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let MeshData { vertices, indices } = MeshData::cube();
        let (texture, white) = quasar::frame::rgba8_texture(gpu, "white", 1, 1, &[255; 4])?;
        Ok(Self {
            three_d: RenderState3D::new(gpu)?,
            cube: Mesh::upload(gpu, &vertices, &indices)?,
            _white: texture,
            white,
        })
    }

    fn material(&self, color: [f32; 4]) -> Material {
        Material {
            tint: color,
            ..Material::textured(&self.white)
        }
    }
}

impl RenderFeature for WorldFeature {
    fn name(&self) -> &str {
        "world"
    }

    fn prepare(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        let aspect = ctx.target.width as f32 / ctx.target.height.max(1) as f32;
        let view_projection = match CameraOverride::of(ctx.snapshot) {
            Some(camera) => Mat4::from(camera.view_projection()),
            None => game_camera(aspect),
        };
        let shapes = ctx.snapshot.get::<Shapes>().map_or(&[][..], |s| &s.0[..]);
        let mut draws = Vec::with_capacity(shapes.len() + 1);
        draws.push(Draw3D {
            mesh: &self.cube,
            model: Mat4::translation(0.0, -0.06, 0.0) * Mat4::scale(12.0, 0.1, 12.0),
            material: self.material([0.16, 0.20, 0.17, 1.0]),
        });
        for s in shapes {
            draws.push(Draw3D {
                mesh: &self.cube,
                model: Mat4(s.model),
                material: self.material(s.color),
            });
        }
        let prepared = self.three_d.prepare(
            ctx.gpu,
            ctx.target,
            Camera3D {
                view_projection,
                light_direction: [0.4, 0.9, 0.6],
            },
            &draws,
            PassOptions {
                clear_color: Some([0.07, 0.09, 0.12, 1.0]),
                clear_depth: true,
            },
        )?;
        Ok(
            FeatureOutput::new(vec![prepared.commands]).with_stats(FeatureStats {
                draws: prepared.stats.draws as u64,
                upload_bytes: prepared.stats.uniform_upload_bytes as u64,
            }),
        )
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.cube.release(gpu)?;
        self.three_d.release(gpu)
    }
}

/// Renders `app`'s current state with the game's renderer, offscreen, as
/// RGBA pixels (the game binary's `--screenshot`).
pub fn screenshot(app: &mut App, size: (u32, u32)) -> Result<Vec<u8>, String> {
    let gpu = Gpu::headless().map_err(|e| e.to_string())?;
    let setup = app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).map_err(|e| e.to_string())?;
    let target =
        quasar::frame::OffscreenTarget::new(&gpu, size.0, size.1).map_err(|e| e.to_string())?;
    let world = app.world_mut();
    quasar::components::propagate_transforms(world);
    world.resource_mut::<Extracted>().0 = Default::default();
    world.run_schedule(Extract);
    let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
    let report = composer
        .render_offscreen(&gpu, &target, &snapshot.view())
        .map_err(|e| e.to_string())?;
    composer.release(&gpu).map_err(|e| e.to_string())?;
    target.release(&gpu).map_err(|e| e.to_string())?;
    gpu.wait().map_err(|e| e.to_string())?;
    Ok(report.rgba)
}
