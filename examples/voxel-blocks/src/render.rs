//! Voxel renderer plus a 2D HUD on one GAL frame.
use crate::content::{Content, TILE, tex, texture_layers};
use crate::world::{BlockWorld, EDGE};
use quasar_frame::{Gpu, GraphicsResult, RenderTarget};
use quasar_math::{Mat4, Vec3};
use quasar_profile::RendererStats;
use quasar_render_2d::{Canvas, Color, DisplayOptions, LoadOp, Rect, RenderState2D, Textures};
use quasar_render_3d::{ColorSpace, HeightFog, Light, Lighting, ShadingModel};
use quasar_render_graph::pipeline::DataPipeline;
use quasar_render_voxel::{
    ChunkKey, ChunkPlacement, FarStats, FarTerrain, Fog, GBUFFER_FORMAT, MaterialDef,
    MaterialFilter, OverlayBox, VoxelCamera, VoxelMaterials, VoxelPassOptions, VoxelRenderer,
    VoxelRendererConfig, VoxelShading, VoxelStats,
};
use quasar_voxel::{GridId, GridTransform};
use quasar_voxel_view::FarConfig;
use vulkanic_gal::CommandBuffer;

const GRID: GridId = GridId(0);
/// Grid of the far terrain tiles.
const FAR_GRID: GridId = GridId(1);

/// Geometry uploaded by the last [`Graphics::sync`]. Terrain is retained on
/// the GPU, so frames without world changes upload nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncStats {
    pub uploaded_chunks: usize,
    pub uploaded_bytes: usize,
    pub removed_chunks: usize,
}
/// Linear sky colour.
const SKY: [f32; 3] = [0.45, 0.66, 0.92];

pub struct Graphics {
    voxels: VoxelRenderer,
    state_2d: RenderState2D,
    textures: Textures,
    stats: RendererStats,
    pub voxel_stats: VoxelStats,
    pending_submission: Option<u64>,
    /// CPU time spent preparing the voxel pass last frame.
    pub prepare_micros: f64,
    /// Skip chunks hidden behind terrain (connectivity culling).
    pub occlusion: bool,
    /// Height fog pooling in valleys below the hills, lit by lamps.
    pub mist: bool,
    /// Uploads of the last sync.
    pub sync_stats: SyncStats,
    far: Option<FarTerrain>,
    /// Far terrain meshes layered columns (`--far-layered`).
    pub far_layered: bool,
    far_key: Option<(i32, i32, u64)>,
    /// Far terrain counts of the last update.
    pub far_stats: FarStats,
    /// A data-defined post pipeline (shader pack) the world draws through.
    pipeline: Option<DataPipeline>,
}

fn materials(gal: &Gpu) -> GraphicsResult<VoxelMaterials> {
    let defs: Vec<MaterialDef> = (0..tex::COUNT)
        .map(|layer| match layer {
            tex::LEAVES => MaterialDef::layer(layer).with_alpha_test(0.5),
            tex::LAMP => MaterialDef::layer(layer).with_emissive([0.55, 0.42, 0.2]),
            // Only the crystal flecks glow (emissive mask layer).
            tex::ORE => {
                MaterialDef::layer(layer).with_emissive_mask([0.25, 0.9, 0.75], tex::ORE_GLOW)
            }
            _ => MaterialDef::layer(layer),
        })
        .collect();
    VoxelMaterials::new(gal, TILE, &texture_layers(), &defs, MaterialFilter::Nearest)
}

fn encode_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

impl Graphics {
    pub fn new(gal: &Gpu) -> GraphicsResult<Self> {
        Self::with_config(gal, VoxelRendererConfig::default())
    }

    /// A renderer with explicit limits (for example `CullMode::Cpu`, the
    /// direct-draw fallback).
    pub fn with_config(gal: &Gpu, config: VoxelRendererConfig) -> GraphicsResult<Self> {
        let mut voxels = VoxelRenderer::new(gal, materials(gal)?, config)?;
        voxels.set_grid(GRID, GridTransform::default(), 1.0);
        Ok(Self {
            voxels,
            state_2d: RenderState2D::new(gal)?,
            textures: Textures::default(),
            stats: RendererStats::default(),
            voxel_stats: VoxelStats::default(),
            pending_submission: None,
            prepare_micros: 0.0,
            occlusion: true,
            mist: false,
            sync_stats: SyncStats::default(),
            far: None,
            far_layered: false,
            far_key: None,
            far_stats: FarStats::default(),
            pipeline: None,
        })
    }

    /// Draws the world through a shader-pack pipeline (`None`: directly).
    pub fn set_pipeline(&mut self, pipeline: Option<DataPipeline>) {
        self.pipeline = pipeline;
    }

    /// The shader-pack pipeline, to change its parameters.
    pub fn pipeline_mut(&mut self) -> Option<&mut DataPipeline> {
        self.pipeline.as_mut()
    }

    /// Whether opaque chunks are culled on the GPU (multi-draw indirect).
    pub fn uses_gpu_culling(&self) -> bool {
        self.voxels.uses_gpu_culling()
    }

    /// Shows far terrain with `levels` LOD levels beyond the loaded area
    /// (0 removes it).
    pub fn set_far_levels(&mut self, levels: u32) {
        if let Some(mut far) = self.far.take() {
            far.clear(&mut self.voxels);
        }
        self.far_key = None;
        self.far_stats = FarStats::default();
        if levels > 0 {
            let config = FarConfig {
                tile_cells: EDGE as u32,
                max_level: levels,
                radius: 2,
                split: 1.5,
            };
            self.far = Some(FarTerrain::new(&mut self.voxels, FAR_GRID, config));
        }
    }

    /// Blocks from the camera that far terrain reaches (0 without it).
    pub fn far_reach(&self) -> f32 {
        self.far
            .as_ref()
            .map_or(0.0, |f| f.selector.config.reach() as f32)
    }

    /// Updates far tiles when the camera's chunk or the loaded columns
    /// change. Returns tiles still waiting for the upload budget.
    pub fn update_far(&mut self, gal: &Gpu, world: &BlockWorld) -> GraphicsResult<usize> {
        let Some(far) = &mut self.far else {
            return Ok(0);
        };
        let eye = world.player.eye();
        let chunk = (
            (eye.x / EDGE as f32).floor() as i32,
            (eye.z / EDGE as f32).floor() as i32,
        );
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for (x, z) in world.columns() {
            for v in [x, z] {
                hash = (hash ^ v as u32 as u64).wrapping_mul(0x100_0000_01b3);
            }
        }
        let key = (chunk.0, chunk.1, hash);
        if self.far_key == Some(key) && self.far_stats.pending == 0 {
            return Ok(0);
        }
        self.far_key = Some(key);
        // Tiles move with the camera's chunk, so the selection is stable
        // while the camera stays inside one.
        let camera = [
            f64::from(chunk.0 * EDGE + EDGE / 2),
            f64::from(chunk.1 * EDGE + EDGE / 2),
        ];
        self.far_stats = if self.far_layered {
            far.update_layered(
                gal,
                &mut self.voxels,
                camera,
                |x, z| world.draws_column(x, z),
                &world.terrain,
            )?
        } else {
            far.update(
                gal,
                &mut self.voxels,
                camera,
                |x, z| world.draws_column(x, z),
                &world.terrain,
            )?
        };
        Ok(self.far_stats.pending)
    }

    /// GPU geometry held for the loaded world (bytes) and its arena pages.
    pub fn geometry(&self) -> (u64, usize) {
        (self.voxels.geometry_bytes(), self.voxels.page_count())
    }

    pub fn last_stats(&self) -> RendererStats {
        self.stats
    }

    /// Uploads finished meshes and removes unloaded ones.
    pub fn sync(&mut self, gal: &Gpu, world: &mut BlockWorld) -> GraphicsResult<()> {
        self.voxels.retire_completed(gal);
        let updates = world.take_mesh_updates();
        let mut stats = SyncStats::default();
        for c in updates.remove {
            stats.removed_chunks += usize::from(self.voxels.remove(ChunkKey::new(GRID, c)));
        }
        for (c, mesh) in &updates.upload {
            let uploaded = self.voxels.upload(
                gal,
                ChunkKey::new(GRID, *c),
                ChunkPlacement::new(*c * EDGE),
                mesh,
            )?;
            stats.uploaded_chunks += 1;
            stats.uploaded_bytes += uploaded.bytes;
        }
        self.sync_stats = stats;
        Ok(())
    }

    /// Call after the frame's commands were submitted.
    pub fn submitted(&mut self, gal: &Gpu) {
        if let Some(submission) = self.pending_submission.take() {
            self.voxels.submitted(gal, submission);
        }
    }

    /// Waits for the GPU and frees retired geometry (headless tools).
    pub fn finish(&mut self, gal: &Gpu) -> GraphicsResult<()> {
        self.pending_submission = None;
        self.voxels.wait_and_retire(gal)
    }

    pub fn commands(
        &mut self,
        gal: &Gpu,
        target: &RenderTarget,
        world: &mut BlockWorld,
        hud: bool,
    ) -> GraphicsResult<Vec<CommandBuffer>> {
        self.sync(gal, world)?;
        self.update_far(gal, world)?;
        let started = std::time::Instant::now();
        let aspect = target.width as f32 / target.height.max(1) as f32;
        let far = ((world.view_radius as f32 + 1.0) * EDGE as f32).max(self.far_reach());
        let projection = quasar_math::perspective(75f32.to_radians(), aspect, 0.05, far + 64.0)
            .ok_or_else(|| quasar_frame::error("invalid projection"))?;
        let eye = world.player.eye();
        let forward = world.player.forward();
        let camera = VoxelCamera::looking(eye.as_dvec3(), forward, Vec3::Y, projection)
            .ok_or_else(|| quasar_frame::error("invalid camera"))?;
        let world_vp = camera.relative_view_projection() * Mat4::from_translation(-eye);
        let visible = if self.occlusion {
            world.visible_chunks(world_vp, far)
        } else {
            None
        };
        self.voxels.set_visible_chunks(GRID, visible.as_deref());
        let srgb_output = !target.format.is_srgb();
        let fog_color = SKY;
        let clear = if srgb_output {
            SKY.map(encode_srgb)
        } else {
            SKY
        };
        let shading = VoxelShading {
            ao_strength: 0.5,
            voxel_light: true,
            sky_brightness: 1.0,
            min_light: 0.05,
            model: ShadingModel::Diffuse,
            fog: Some({
                let fog = Fog::distance(fog_color, far * 0.55, far * 0.95);
                if self.mist {
                    // Morning mist settling at sea level, lamps glowing in it.
                    fog.with_height(HeightFog {
                        base: 26.0,
                        density: 0.06,
                        falloff: 0.3,
                    })
                    .with_scattering(1.2)
                } else {
                    fog
                }
            }),
            ..VoxelShading::default()
        };
        let lights = [Light::Directional {
            direction: [-0.35, -0.85, -0.4],
            color: [1.0, 0.97, 0.9],
            intensity: 0.45,
        }];
        let mut overlays = Vec::new();
        if let Some(hit) = world.target {
            let min = hit.voxel.as_vec3() - Vec3::splat(0.002);
            overlays.push(OverlayBox {
                grid: GRID,
                min,
                max: min + Vec3::splat(1.004),
                color: [0.02, 0.02, 0.02, 1.0],
            });
        }
        // With a shader pack the world draws into its scene target, and the
        // pack's passes draw the frame.
        let scene = match &mut self.pipeline {
            Some(pipeline) => {
                pipeline.post_inputs.inverse_view_projection = camera
                    .relative_view_projection()
                    .inverse()
                    .to_cols_array_2d();
                pipeline.post_inputs.camera_position = eye.to_array();
                pipeline.post_inputs.sun_direction = [0.35, 0.85, 0.4];
                pipeline.post_inputs.time = world.tick() as f32 / 60.0;
                Some(pipeline.scene_target(gal, target.width, target.height, target.format)?)
            }
            None => None,
        };
        // Packs with a shadow map get a sun depth pass of the terrain (near
        // and far), and packs with a normal G-buffer get it beside colour.
        let mut commands = Vec::new();
        let mut gbuffer = None;
        if let Some(pipeline) = &mut self.pipeline {
            if let Some(map) = pipeline.shadow_map(gal)? {
                let depth = self.voxels.prepare_depth(
                    gal,
                    &map.view,
                    map.view_projection,
                    eye.as_dvec3(),
                    true,
                )?;
                commands.push(depth.commands);
            }
            gbuffer = pipeline
                .gbuffer("normal")
                .filter(|(_, format)| *format == GBUFFER_FORMAT)
                .map(|(view, _)| view);
        }
        let prepared = self.voxels.prepare(
            gal,
            scene.as_ref().unwrap_or(target),
            &camera,
            Lighting {
                ambient: [0.62; 3],
                lights: &lights,
                output_color_space: if srgb_output {
                    ColorSpace::Srgb
                } else {
                    ColorSpace::Linear
                },
            },
            None,
            &shading,
            &VoxelPassOptions {
                clear_color: Some([clear[0], clear[1], clear[2], 1.0]),
                overlays,
                gbuffer,
                ..VoxelPassOptions::default()
            },
        )?;
        self.prepare_micros = started.elapsed().as_secs_f64() * 1e6;
        self.voxel_stats = prepared.stats;
        self.pending_submission = Some(prepared.submission);
        commands.push(prepared.commands);
        if let Some(pipeline) = &mut self.pipeline {
            commands.push(pipeline.run(gal, target)?);
        }
        let mut quads_2d = 0;
        if hud {
            let mut canvas = Canvas::new(target.width, target.height)
                .map_err(|e| quasar_frame::error(e.to_string()))?;
            draw_hud(&mut canvas, world, &self.voxel_stats, self.prepare_micros);
            let prepared_2d = self.state_2d.prepare(
                gal,
                &canvas,
                &self.textures,
                target,
                DisplayOptions::default(),
                LoadOp::Load,
            )?;
            quads_2d = prepared_2d.stats.quads;
            commands.push(prepared_2d.commands);
        }
        self.stats = RendererStats {
            draws: (self.voxel_stats.indirect_batches + self.voxel_stats.direct_draws + quads_2d)
                as u64,
            geometry_upload_bytes: 0,
            texture_upload_bytes: 0,
            uniform_upload_bytes: 0,
        };
        Ok(commands)
    }

    pub fn release_targets(&mut self, gal: &Gpu) -> GraphicsResult<()> {
        self.state_2d.release_targets(gal)
    }

    pub fn release(&mut self, gal: &Gpu) -> GraphicsResult<()> {
        self.finish(gal)?;
        self.state_2d.release(gal)
    }
}

fn draw_hud(canvas: &mut Canvas, world: &BlockWorld, voxels: &VoxelStats, prepare_micros: f64) {
    let scale = (canvas.width() as f32 / 1150.0)
        .min(canvas.height() as f32 / 520.0)
        .clamp(0.7, 2.5);
    let (w, h) = (canvas.width() as f32, canvas.height() as f32);
    let centre = [w * 0.5, h * 0.5];
    let arm = 8.0 * scale;
    let color = Color([240, 240, 240, 220]);
    canvas.rect(
        Rect::new(centre[0] - arm, centre[1] - 1.0, arm * 2.0, 2.0),
        color,
    );
    canvas.rect(
        Rect::new(centre[0] - 1.0, centre[1] - arm, 2.0, arm * 2.0),
        color,
    );
    canvas.rect(
        Rect::new(6.0, 6.0, w - 12.0, 32.0 * scale),
        Color([8, 10, 14, 150]),
    );
    let content: &Content = &world.content;
    let s = world.stats;
    let p = world.player.position;
    canvas.text(
        [12.0, 12.0],
        "VOXEL BLOCKS  WASD MOVE  SPACE JUMP  F FLY  LMB BREAK  RMB PLACE  1-9/WHEEL SELECT  F11 FULLSCREEN  ESC QUIT",
        scale,
        Color([236, 242, 250, 255]),
    );
    canvas.text(
        [12.0, 12.0 + 10.0 * scale],
        &format!(
            "POS {:.1},{:.1},{:.1}  COLUMNS {}  CHUNKS {}  MESHED {}  PENDING {}  QUADS {}  VISIBLE {}  DRAWS {}  PREPARE {:.0}US",
            p.x, p.y, p.z, s.columns, s.chunks, s.meshed, s.pending_meshes, s.quads, s.visible,
            voxels.indirect_batches + voxels.direct_draws, prepare_micros
        ),
        scale,
        Color([170, 190, 210, 255]),
    );
    let look = world
        .target
        .map(|hit| {
            let b = world.volume.get(world.ch.block, hit.voxel);
            let light = world.volume.get(world.ch.block_light, hit.adjacent());
            let sky = world.volume.get(world.ch.sky_light, hit.adjacent());
            format!(
                "LOOK {} AT {},{},{}  LIGHT {light} SKY {sky}",
                content.name(b).to_uppercase(),
                hit.voxel.x,
                hit.voxel.y,
                hit.voxel.z
            )
        })
        .unwrap_or_else(|| "LOOK NOTHING".into());
    canvas.text(
        [12.0, 12.0 + 20.0 * scale],
        &look,
        scale,
        Color([255, 214, 120, 255]),
    );
    // Hotbar.
    let slots = content.hotbar.len();
    let cell = 46.0 * scale;
    let x0 = centre[0] - cell * slots as f32 * 0.5;
    let y0 = h - cell - 12.0 * scale;
    for (i, id) in content.hotbar.iter().enumerate() {
        let x = x0 + i as f32 * cell;
        let selected = i == world.selected;
        let frame = if selected {
            Color([255, 255, 255, 230])
        } else {
            Color([20, 20, 24, 170])
        };
        canvas.rect(Rect::new(x + 2.0, y0, cell - 4.0, cell - 4.0), frame);
        canvas.rect(
            Rect::new(x + 5.0, y0 + 3.0, cell - 10.0, cell - 10.0),
            Color([36, 38, 44, 220]),
        );
        let name = content.name(*id).to_uppercase();
        let label: String = name.chars().take(6).collect();
        canvas.text(
            [x + 6.0, y0 + cell * 0.4],
            &label,
            scale * 0.8,
            Color([230, 230, 230, 255]),
        );
        canvas.text(
            [x + 6.0, y0 + 6.0],
            &format!("{}", i + 1),
            scale * 0.8,
            Color([150, 150, 150, 255]),
        );
    }
}
