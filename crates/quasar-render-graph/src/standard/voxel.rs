//! The built-in part `voxels`: block worlds (feature `voxel`).
use super::{SceneView, SeeThrough, StandardPart, Step, StepContext};
use crate::pipeline::read_png;
use crate::runtime::Extracted;
use quasar_components::{DrawnTransforms, GlobalTransform};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{DMat4, IVec3, Mat4};
use quasar_render_voxel::{
    ChunkKey, ChunkPlacement, MaterialDef, MaterialFilter, VoxelCamera, VoxelMaterials,
    VoxelPassOptions, VoxelRenderer, VoxelRendererConfig, VoxelShading, colored_light_format,
};
use quasar_systems::voxel::{BlockSet, MeshFeed, VoxelProblem, VoxelWorld, Voxels};
use quasar_voxel::{GridId, GridTransform};
use quasar_voxel_view::{ChunkFrustum, FrustumPolicy, VisibilityGraph};
use quasar_voxel_world::live::{EDGE, MeshReader, MeshUpdate, Tile, TileImage};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const GRID: GridId = GridId(1);
/// How long a picture that did not load is left alone.
const RETRY: Duration = Duration::from_secs(1);

/// One [`VoxelWorld`] to draw.
#[derive(Clone)]
pub struct VoxelItem {
    pub entity: Entity,
    /// How it should look.
    pub settings: VoxelWorld,
    /// Where it is.
    pub world: [[f32; 4]; 4],
    /// Its blocks and geometry, if it runs.
    pub running: Option<(Arc<BlockSet>, MeshFeed)>,
    /// Why it does not run.
    pub problem: Option<String>,
}

/// The block worlds of a frame (in the extracted snapshot).
#[derive(Clone, Default)]
pub struct VoxelFrame {
    pub worlds: Vec<VoxelItem>,
}

type Found<'a> = (
    Entity,
    &'a VoxelWorld,
    &'a GlobalTransform,
    Option<&'a Voxels>,
    Option<&'a VoxelProblem>,
);

/// `Extract`: lists the [`VoxelWorld`]s in a [`VoxelFrame`].
pub fn extract_voxels(
    mut out: ResMut<Extracted>,
    drawn: Option<Res<DrawnTransforms>>,
    worlds: Query<Found>,
) {
    let mut frame = VoxelFrame::default();
    for (entity, settings, at, voxels, problem) in &worlds {
        let at = drawn.as_ref().map_or(*at, |d| d.get(entity, at));
        frame.worlds.push(VoxelItem {
            entity,
            settings: settings.clone(),
            world: super::cols(&at),
            running: voxels.map(|v| (v.blocks().clone(), v.feed().clone())),
            problem: problem.map(|p| p.0.clone()),
        });
    }
    frame.worlds.sort_by_key(|w| w.entity);
    out.insert(frame);
}

/// What a world looks like on the GPU.
struct Drawn {
    entity: Entity,
    blocks: Arc<BlockSet>,
    feed: MeshFeed,
    reader: MeshReader,
    settings: VoxelWorld,
    world: Mat4,
    voxels: VoxelRenderer,
    graph: VisibilityGraph,
    /// What the camera may see, unless it is outside of the loaded chunks.
    visible: Option<BTreeSet<[i32; 3]>>,
    /// The last commands handed over, not reported to the renderer yet.
    submitted: Option<u64>,
    /// Pictures that did not load, and when that was.
    missing: Vec<String>,
    looked: Instant,
}

/// Draws a [`VoxelFrame`].
pub(super) struct VoxelWorlds {
    root: PathBuf,
    worlds: Vec<Drawn>,
    /// The see-through chunks of this frame: their world and place in it.
    see_through: Vec<(usize, IVec3, f32)>,
    problems: Vec<String>,
}

impl VoxelWorlds {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            worlds: Vec::new(),
            see_through: Vec::new(),
            problems: Vec::new(),
        }
    }

    /// Follows the frame's worlds and takes in their new geometry.
    fn update(&mut self, frame: &VoxelFrame, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let mut old = std::mem::take(&mut self.worlds);
        let mut problems = Vec::new();
        for item in &frame.worlds {
            problems.extend(item.problem.clone());
            let Some((blocks, feed)) = &item.running else {
                continue;
            };
            let same = |d: &Drawn| d.entity == item.entity && d.feed.is_same(feed);
            let mut drawn = match old.iter().position(same) {
                Some(i) => old.swap_remove(i),
                None => Drawn::new(ctx.gpu, &self.root, item, blocks, feed)?,
            };
            drawn.settings = item.settings.clone();
            drawn.update(ctx, &self.root, Mat4::from_cols_array_2d(&item.world))?;
            problems.extend(drawn.missing.iter().cloned());
            self.worlds.push(drawn);
        }
        for problem in &problems {
            if !self.problems.contains(problem) {
                eprintln!("standard renderer: {problem}");
            }
        }
        self.problems = problems;
        self.see_through.clear();
        for (i, drawn) in self.worlds.iter().enumerate() {
            for (key, [min, max]) in drawn.voxels.translucent_chunks() {
                if drawn.shows(key.chunk) {
                    let middle = drawn.world.transform_point3((min + max) / 2.0);
                    let distance = ctx.view.distance(middle);
                    self.see_through.push((i, key.chunk, distance));
                }
            }
        }
        Ok(())
    }
}

/// The pictures of `blocks` in one texture, and what did not load.
fn materials(
    gpu: &Gpu,
    root: &Path,
    blocks: &BlockSet,
) -> GraphicsResult<(VoxelMaterials, Vec<String>)> {
    let mut missing = Vec::new();
    // Each picture once, whatever number of blocks have it.
    let mut images: Vec<&TileImage> = Vec::new();
    let mut layer = |image| {
        let at = images.iter().position(|i| *i == image);
        at.unwrap_or_else(|| {
            images.push(image);
            images.len() - 1
        }) as u32
    };
    let unknown = Tile::new(TileImage::Color([255, 0, 255, 255]));
    let tiles = if blocks.tiles.is_empty() {
        std::slice::from_ref(&unknown)
    } else {
        &blocks.tiles[..]
    };
    let defs: Vec<MaterialDef> = tiles
        .iter()
        .map(|tile| {
            let mut def = MaterialDef::layer(layer(&tile.image)).with_emissive(tile.glow);
            def.alpha_test = tile.cutout;
            def.emissive_layer = tile.glow_mask.as_ref().map(&mut layer);
            def
        })
        .collect();
    let mut pictures: Vec<(u32, Vec<u8>)> = Vec::new();
    for image in images {
        let read = match image {
            TileImage::Color(color) => Ok((1, color.to_vec())),
            TileImage::Pixels(rgba) => {
                let size = (rgba.len() / 4).isqrt();
                if size > 0 && size * size * 4 == rgba.len() {
                    Ok((size as u32, rgba.clone()))
                } else {
                    Err("a block's picture is not square".to_owned())
                }
            }
            TileImage::File(path) => match read_png(&root.join(path)) {
                Ok((w, h, _)) if w != h => Err(format!("{path}: {w} by {h} is not square")),
                Ok((w, _, rgba)) => Ok((w, rgba)),
                Err(e) => Err(e),
            },
        };
        pictures.push(read.unwrap_or_else(|e| {
            missing.push(e);
            (1, vec![255, 0, 255, 255])
        }));
    }
    let size = pictures.iter().map(|(n, _)| *n).max().unwrap_or(1);
    let layers: Vec<Vec<u8>> = pictures
        .into_iter()
        .map(|(n, rgba)| {
            if n == size {
                return rgba;
            }
            // Larger pixels for the smaller pictures.
            let near = |v: u32| (v * n / size) as usize;
            let mut out = Vec::with_capacity((size * size * 4) as usize);
            for y in 0..size {
                for x in 0..size {
                    let i = (near(y) * n as usize + near(x)) * 4;
                    out.extend_from_slice(&rgba[i..i + 4]);
                }
            }
            out
        })
        .collect();
    let materials = VoxelMaterials::new(gpu, size, &layers, &defs, MaterialFilter::Nearest)?;
    Ok((materials, missing))
}

impl Drawn {
    fn new(
        gpu: &Gpu,
        root: &Path,
        item: &VoxelItem,
        blocks: &Arc<BlockSet>,
        feed: &MeshFeed,
    ) -> GraphicsResult<Self> {
        let (materials, missing) = materials(gpu, root, blocks)?;
        let config = VoxelRendererConfig::default();
        let voxels = if blocks.has_colored_light() {
            VoxelRenderer::with_vertex_format(gpu, materials, config, colored_light_format())?
        } else {
            VoxelRenderer::new(gpu, materials, config)?
        };
        Ok(Self {
            entity: item.entity,
            blocks: blocks.clone(),
            reader: feed.subscribe(),
            feed: feed.clone(),
            settings: item.settings.clone(),
            world: Mat4::IDENTITY,
            voxels,
            graph: VisibilityGraph::new(),
            visible: None,
            submitted: None,
            missing,
            looked: Instant::now(),
        })
    }

    fn shows(&self, chunk: IVec3) -> bool {
        let visible = self.visible.as_ref();
        visible.is_none_or(|v| v.contains(&chunk.to_array()))
    }

    fn update(&mut self, ctx: &StepContext<'_>, root: &Path, world: Mat4) -> GraphicsResult<()> {
        let gpu = ctx.gpu;
        if let Some(submission) = self.submitted.take() {
            self.voxels.submitted(gpu, submission);
        }
        self.voxels.retire_completed(gpu);
        if !self.missing.is_empty() && self.looked.elapsed() > RETRY {
            self.looked = Instant::now();
            let (materials, missing) = materials(gpu, root, &self.blocks)?;
            self.missing = missing;
            self.voxels.set_materials(materials);
        }
        for (chunk, update) in self.reader.take() {
            let key = ChunkKey::new(GRID, chunk);
            match update {
                MeshUpdate::Show { connectivity, mesh } => {
                    self.graph.set(chunk, connectivity);
                    match mesh {
                        Some(mesh) => {
                            let place = ChunkPlacement::new(chunk * EDGE);
                            self.voxels.upload(gpu, key, place, &mesh)?;
                        }
                        None => {
                            self.voxels.remove(key);
                        }
                    }
                }
                MeshUpdate::Remove => {
                    self.graph.remove(chunk);
                    self.voxels.remove(key);
                }
            }
        }
        self.world = world;
        let (scale, rotation, position) = world.to_scale_rotation_translation();
        let place = GridTransform::new(position.as_dvec3(), rotation.as_dquat());
        self.voxels.set_grid(GRID, place, f64::from(scale.x));

        // What walls hide is not drawn.
        let eye = world.inverse().transform_point3(ctx.view.eye);
        let start = (eye / EDGE as f32).floor().as_ivec3();
        self.visible = None;
        if eye.is_finite() && self.graph.get(start).is_some() {
            let to_clip = ctx.view.view_projection * world;
            let frustum = ChunkFrustum::new(to_clip, EDGE as usize, eye, f32::INFINITY);
            let policy = FrustumPolicy {
                frustum: &frustum,
                connectivity: true,
            };
            let visible = self.graph.traverse(start, &policy);
            self.voxels.set_visible_chunks(GRID, Some(&visible));
            self.visible = Some(visible.iter().map(|c| c.to_array()).collect());
        } else {
            self.voxels.set_visible_chunks(GRID, None);
        }
        Ok(())
    }

    fn draw(
        &mut self,
        ctx: &mut StepContext<'_>,
        options: &VoxelPassOptions,
    ) -> GraphicsResult<()> {
        if self.voxels.chunk_count() == 0 {
            return Ok(());
        }
        let look = &self.settings;
        let shading = VoxelShading {
            ao_strength: look.corner_shade.clamp(0.0, 1.0),
            voxel_light: true,
            sky_brightness: look.sky_brightness.max(0.0),
            min_light: look.darkness.clamp(0.0, 1.0),
            fog: ctx.fog(),
            ..VoxelShading::default()
        };
        let shadows = ctx.shadows.filter(|_| look.shadows);
        let prepared = self.voxels.prepare(
            ctx.gpu,
            ctx.target,
            &camera(ctx.view),
            ctx.lighting(),
            shadows,
            &shading,
            options,
        )?;
        self.submitted = Some(prepared.submission);
        let stats = prepared.stats;
        let draws = stats.direct_draws + stats.indirect_batches;
        ctx.count(draws as u64, 0);
        ctx.submit(prepared.commands);
        Ok(())
    }
}

fn camera(view: &SceneView) -> VoxelCamera {
    VoxelCamera {
        position: view.eye.as_dvec3(),
        view: DMat4::from_translation(-view.eye.as_dvec3()),
        projection: view.view_projection * Mat4::from_translation(view.eye),
    }
}

impl StandardPart for VoxelWorlds {
    fn name(&self) -> &str {
        "voxels"
    }

    fn problems(&self) -> &[String] {
        &self.problems
    }

    fn is_loading(&self) -> bool {
        self.worlds.iter().any(|w| w.reader.is_waiting())
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        match step {
            Step::Prepare => {
                let empty = VoxelFrame::default();
                self.update(ctx.snapshot.get().unwrap_or(&empty), ctx)
            }
            Step::Shadows => {
                for world in self.worlds.iter_mut().filter(|w| w.settings.shadows) {
                    for map in ctx.shadow_maps {
                        let prepared = world.voxels.prepare_depth(
                            ctx.gpu,
                            &map.depth,
                            map.view_projection.as_dmat4(),
                            ctx.view.eye.as_dvec3(),
                            false,
                        )?;
                        world.submitted = Some(prepared.submission);
                        ctx.submit(prepared.commands);
                    }
                }
                Ok(())
            }
            Step::Solid => {
                let options = VoxelPassOptions {
                    translucent: false,
                    ..VoxelPassOptions::load()
                };
                self.worlds
                    .iter_mut()
                    .try_for_each(|w| w.draw(ctx, &options))
            }
            _ => Ok(()),
        }
    }

    fn casts_shadows(&self) -> bool {
        let casts = |w: &Drawn| w.settings.shadows && w.voxels.chunk_count() > 0;
        self.worlds.iter().any(casts)
    }

    fn see_through(&self, _view: &SceneView) -> Vec<SeeThrough> {
        self.see_through
            .iter()
            .map(|(_, _, distance)| SeeThrough {
                layer: 0,
                distance: *distance,
            })
            .collect()
    }

    fn draw_see_through(
        &mut self,
        items: &[usize],
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        let things: Vec<_> = items.iter().map(|i| self.see_through[*i]).collect();
        for run in things.chunk_by(|a, b| a.0 == b.0) {
            let chunks = run.iter().map(|(_, chunk, _)| ChunkKey::new(GRID, *chunk));
            let options = VoxelPassOptions {
                opaque: false,
                cutout: false,
                translucent_order: Some(chunks.collect()),
                ..VoxelPassOptions::load()
            };
            self.worlds[run[0].0].draw(ctx, &options)?;
        }
        Ok(())
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.worlds.clear();
        self.see_through.clear();
        gpu.wait()
    }
}
