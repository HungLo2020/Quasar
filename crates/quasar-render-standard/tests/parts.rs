//! Parts of the standard renderer: a game's own drawing in the same frame.

use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape};
use quasar_components::{ComponentsPlugin, Transform};
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, TargetInfo};
use quasar_math::{Mat4, Quat, Vec3};
use quasar_render_3d::{
    LitMaterial, Material, Mesh as GpuMesh, MeshData, PassOptions, SceneTarget, ShadingModel,
    ShadowCaster, SurfaceDraw3D, SurfaceRenderState3D,
};
use quasar_render_graph::RenderSnapshot;
use quasar_render_standard::{
    SceneView, SeeThrough, StandardPart, StandardParts, StandardRenderPlugin, Step, StepContext,
    screenshot,
};
use quasar_runtime::prelude::*;
use std::sync::{Arc, Mutex};

const SIZE: (u32, u32) = (320, 200);

/// Cubes of one colour, solid or see-through.
struct Cubes {
    mesh: GpuMesh,
    surface: SurfaceRenderState3D,
    white: vulkanic_gal::TextureView,
    at: Vec<Vec3>,
    color: [f32; 4],
    size: f32,
    steps: Arc<Mutex<Vec<Step>>>,
}

fn placed(at: Vec3, size: f32) -> Mat4 {
    Mat4::from_translation(at) * Mat4::from_scale(Vec3::splat(size))
}

impl Cubes {
    fn new(gpu: &Gpu, at: &[Vec3], color: [f32; 4], size: f32) -> GraphicsResult<Self> {
        let cube = MeshData::cuboid([0.5; 3]);
        Ok(Self {
            mesh: GpuMesh::upload(gpu, &cube.vertices, &cube.indices)?,
            surface: SurfaceRenderState3D::new(gpu, 32, 16)?,
            white: quasar_frame::rgba8_texture(gpu, "white", 1, 1, &[255; 4])?.1,
            at: at.to_vec(),
            color,
            size,
            steps: Arc::default(),
        })
    }

    fn cubes(&mut self, items: &[usize], ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let draws: Vec<_> = items
            .iter()
            .map(|&i| {
                let mut lit = LitMaterial::textured(&self.white);
                lit.shading = ShadingModel::Unlit;
                lit.base = Material {
                    tint: self.color,
                    transparent: self.color[3] < 1.0,
                    ..Material::textured(&self.white)
                };
                SurfaceDraw3D {
                    mesh: &self.mesh,
                    model: placed(self.at[i], self.size),
                    material: lit.into(),
                }
            })
            .collect();
        let prepared = self.surface.prepare(
            ctx.gpu,
            ctx.target,
            ctx.view.lit_camera(),
            ctx.lighting(),
            &draws,
            ctx.shadows,
            PassOptions::load(),
        )?;
        ctx.submit(prepared.commands);
        Ok(())
    }
}

impl StandardPart for Cubes {
    fn name(&self) -> &str {
        "cubes"
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        self.steps.lock().unwrap().push(step);
        if step == Step::Solid && self.color[3] == 1.0 {
            let all: Vec<usize> = (0..self.at.len()).collect();
            self.cubes(&all, ctx)?;
        }
        Ok(())
    }

    fn shadow_casters(&self) -> Vec<ShadowCaster<'_>> {
        (0..self.at.len())
            .map(|i| ShadowCaster {
                mesh: &self.mesh,
                model: placed(self.at[i], self.size),
                texture_view: self.white.clone(),
                alpha_cutoff: 0.0,
                opacity: 1.0,
                shader: None,
                revision: 0,
            })
            .collect()
    }

    fn see_through(&self, view: &SceneView) -> Vec<SeeThrough> {
        if self.color[3] == 1.0 {
            return Vec::new();
        }
        let at = |p: &Vec3| SeeThrough {
            layer: 0,
            distance: view.distance(*p),
        };
        self.at.iter().map(at).collect()
    }

    fn draw_see_through(
        &mut self,
        items: &[usize],
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        self.steps.lock().unwrap().push(Step::SeeThrough);
        self.cubes(items, ctx)
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.mesh.release(gpu)?;
        self.surface.release(gpu)
    }
}

/// An app with a black camera at +Z that looks at the origin.
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
    app.world_mut().spawn((
        Transform::from_xyz(0.0, 0.0, 6.0),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Camera::default()
        },
    ));
    app
}

fn cube(app: &mut App, at: Vec3, color: [f32; 4]) {
    app.world_mut().spawn((
        Transform::from_xyz(at.x, at.y, at.z),
        Mesh {
            shape: Shape::Cube,
            color,
            unlit: true,
            ..Mesh::default()
        },
    ));
}

fn middle(rgba: &[u8]) -> [u8; 3] {
    let i = ((SIZE.1 / 2 * SIZE.0 + SIZE.0 / 2) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_games_own_drawing_shares_the_depth_and_runs_every_step() {
    let steps = Arc::new(Mutex::new(Vec::new()));
    let mut app = app();
    cube(&mut app, Vec3::ZERO, [1.0, 0.0, 0.0, 1.0]);
    let parts = StandardParts::of(app.world_mut());
    let seen = steps.clone();
    parts.add(10, "cubes", move |gpu| {
        let mut part = Cubes::new(gpu, &[Vec3::NEG_Z], [0.0, 1.0, 0.0, 1.0], 1.8)?;
        part.steps = seen.clone();
        Ok(Box::new(part))
    });
    let mut names = parts.names();
    if cfg!(feature = "voxel") {
        assert_eq!(names.remove(4), "voxels");
    }
    assert_eq!(
        names,
        [
            "ambient occlusion",
            "sky",
            "terrain",
            "foliage",
            "tile maps",
            "objects",
            "sprites",
            "particles",
            "cubes",
            "weather",
            "water",
            "lights 2d",
            "shader pack",
            "looks"
        ]
    );
    // The game's cube is larger and behind Quasar's: around it.
    let picture = screenshot(&mut app, SIZE).unwrap();
    assert_eq!(middle(&picture), [255, 0, 0]);
    let green = |p: &[u8]| p.chunks(4).filter(|p| p[1] > 200 && p[0] < 20).count();
    assert!(green(&picture) > 500, "{}", green(&picture));
    use Step::*;
    let all = [Prepare, View, Solid, AfterSolid, AfterSeeThrough, Post];
    assert_eq!(*steps.lock().unwrap(), all);
    // Off, it is gone; without Quasar's own part only the game's is left.
    parts.set_enabled("cubes", false);
    assert_eq!(green(&screenshot(&mut app, SIZE).unwrap()), 0);
    parts.set_enabled("cubes", true);
    parts.remove("objects");
    assert_eq!(middle(&screenshot(&mut app, SIZE).unwrap()), [0, 255, 0]);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn see_through_things_of_all_parts_are_drawn_far_to_near() {
    let mut app = app();
    // From far to near: Quasar's red, the game's green, Quasar's blue, the
    // game's green again. Each lets half of what is behind it through.
    cube(&mut app, Vec3::new(0.0, 0.0, -4.0), [1.0, 0.0, 0.0, 0.5]);
    cube(&mut app, Vec3::ZERO, [0.0, 0.0, 1.0, 0.5]);
    let parts = StandardParts::of(app.world_mut());
    parts.add(-10, "cubes", |gpu| {
        let at = [Vec3::new(0.0, 0.0, 2.0), Vec3::new(0.0, 0.0, -2.0)];
        Ok(Box::new(Cubes::new(gpu, &at, [0.0, 1.0, 0.0, 0.5], 1.0)?))
    });
    let [r, g, b] = middle(&screenshot(&mut app, SIZE).unwrap()).map(i32::from);
    // 1/2 of the last green, 1/4 of blue, 1/8 of green, 1/16 of red.
    for (got, want) in [(r, 255.0 / 16.0), (g, 255.0 * 0.625), (b, 255.0 / 4.0)] {
        assert!((got as f32 - want).abs() <= 3.0, "{r} {g} {b}");
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_games_own_drawing_casts_shadows_on_the_scene() {
    let bright = |own: bool| {
        let mut app = app();
        let w = app.world_mut();
        w.spawn((
            Transform::default().with_rotation(Quat::from_rotation_x(-0.5)),
            Light {
                kind: LightKind::Directional,
                ..Light::default()
            },
        ));
        w.spawn((
            Transform::from_xyz(0.0, 0.0, -2.0),
            Mesh {
                shape: Shape::Quad,
                ..Mesh::default()
            },
        ));
        if own {
            StandardParts::of(w).add(1, "cubes", |gpu| {
                let at = [Vec3::new(0.0, 2.2, 2.0)];
                Ok(Box::new(Cubes::new(gpu, &at, [1.0; 4], 1.0)?))
            });
        }
        middle(&screenshot(&mut app, SIZE).unwrap())[0]
    };
    let (lit, shaded) = (bright(false), bright(true));
    assert!(lit > shaded + 40, "{lit} lit, {shaded} in the shadow");
}

/// Swaps red and blue of the finished picture, by way of its own target.
struct Swap {
    scene: Option<SceneTarget>,
    pipeline: Option<vulkanic_gal::RenderPipeline>,
}

const SWAP: &str = "
@group(0) @binding(0) var picture: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) at: vec4f) -> @location(0) vec4f {
    return textureLoad(picture, vec2i(at.xy), 0).bgra;
}";

impl StandardPart for Swap {
    fn name(&self) -> &str {
        "swap"
    }

    fn scene_target(
        &mut self,
        gpu: &Gpu,
        _: &RenderSnapshot<'_>,
        output: &TargetInfo,
    ) -> GraphicsResult<Option<RenderTarget>> {
        let scene = SceneTarget::new(gpu, output.width, output.height)?;
        let target = scene.target().clone();
        self.scene = Some(scene);
        Ok(Some(target))
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        use vulkanic_gal::*;
        if step != Step::Post {
            return Ok(());
        }
        assert_ne!(ctx.target.color, ctx.output.color);
        let device = &ctx.gpu.device;
        let pipeline = self.pipeline.get_or_insert_with(|| {
            let module = device.create_shader_module(ShaderModuleDescriptor {
                label: None,
                source: ShaderSource::Wgsl(SWAP.into()),
            });
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("swap"),
                layout: None,
                vertex: VertexState {
                    module: &module,
                    entry_point: None,
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(FragmentState {
                    module: &module,
                    entry_point: None,
                    compilation_options: Default::default(),
                    targets: &[Some(ctx.output.format.into())],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        });
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&ctx.target.color),
            }],
        });
        let mut encoder = ctx.gpu.encoder("swap");
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &ctx.output.color,
                    resolve_target: None,
                    depth_slice: None,
                    ops: Operations::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        ctx.submit(encoder.finish());
        Ok(())
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_part_can_change_the_finished_picture() {
    let mut app = app();
    cube(&mut app, Vec3::ZERO, [1.0, 0.0, 0.25, 1.0]);
    let parts = StandardParts::of(app.world_mut());
    let swap = |_: &Gpu| -> GraphicsResult<Box<dyn StandardPart>> {
        Ok(Box::new(Swap {
            scene: None,
            pipeline: None,
        }))
    };
    let before = middle(&screenshot(&mut app, SIZE).unwrap());
    parts.add(50, "swap", swap);
    let [r, g, b] = before;
    assert_eq!(middle(&screenshot(&mut app, SIZE).unwrap()), [b, g, r]);
    // Two of them, one drawing into the other's: back to where it was.
    parts.add(60, "swap back", swap);
    assert_eq!(middle(&screenshot(&mut app, SIZE).unwrap()), before);
}
