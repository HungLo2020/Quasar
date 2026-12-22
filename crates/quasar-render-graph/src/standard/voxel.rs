//! The built-in part `voxels`: block worlds (feature `voxel`).
use super::{SceneView, SeeThrough, StandardPart, Step, StepContext};
use crate::pipeline::read_picture;
use crate::runtime::Extracted;
use quasar_components::{DrawnTransforms, GlobalTransform, InLevel, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Affine3A, DMat4, DVec3, IVec3, Mat4};
use quasar_render_voxel::{
    ChunkKey, ChunkPlacement, CullMode, FarStats, FarTerrain, MaterialDef, MaterialFilter,
    OverlayBox, VoxelCamera, VoxelMaterials, VoxelPassOptions, VoxelRenderer, VoxelRendererConfig,
    VoxelShading, VoxelStats, colored_light_format,
};
use quasar_systems::voxel::{
    BlockSet, CellSpace, FarGround, MeshFeed, VoxelOutline, VoxelProblem, VoxelWorld, Voxels,
};
use quasar_voxel::{GridId, GridTransform};
use quasar_voxel_view::{ChunkFrustum, FarConfig, TraversalPolicy, VisibilityGraph};
use quasar_voxel_world::live::{EDGE, MeshReader, MeshUpdate, Tile, TileImage};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const GRID: GridId = GridId(1);
/// The ground beyond the loaded chunks.
const FAR: GridId = GridId(2);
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
    pub running: Option<RunningVoxels>,
    /// Lines to draw around blocks.
    pub outlines: Vec<VoxelOutline>,
    /// Why it does not run.
    pub problem: Option<String>,
}

/// The parts of a running world ([`Voxels`]) that its picture is made from.
#[derive(Clone)]
pub struct RunningVoxels {
    pub blocks: Arc<BlockSet>,
    pub feed: MeshFeed,
    pub far: Option<FarGround>,
    /// Chunks from bottom to top.
    pub layers: usize,
}

/// How the standard renderer draws block worlds, and what that took (a
/// resource). The defaults are right for games; tools and tests change
/// them to compare.
#[derive(Resource, Clone, Default)]
pub struct VoxelDrawing(Arc<Mutex<Drawing>>);

#[derive(Default)]
struct Drawing {
    settings: DrawSettings,
    stats: VoxelDrawStats,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct DrawSettings {
    cpu_culling: bool,
    show_hidden: bool,
}

/// What it took to draw the block worlds of the last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VoxelDrawStats {
    /// Chunks whose geometry went to the GPU, and its bytes.
    pub uploaded_chunks: usize,
    pub uploaded_bytes: usize,
    /// Everything there, in bytes.
    pub geometry_bytes: u64,
    /// Chunks that no wall hides from the camera.
    pub visible_chunks: usize,
    /// Of the passes that draw the picture, not shadows.
    pub pass: VoxelStats,
    /// Time spent on getting those ready, in microseconds.
    pub prepare_micros: f64,
    /// The ground beyond the loaded chunks.
    pub far: FarStats,
}

impl VoxelDrawing {
    /// The world's, made if this is the first use. Clones are the same one.
    pub fn of(world: &mut World) -> Self {
        world.get_resource_or_init::<Self>().clone()
    }

    fn lock(&self) -> MutexGuard<'_, Drawing> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn stats(&self) -> VoxelDrawStats {
        self.lock().stats
    }

    /// Leaves it to the CPU to find out what is in view, as on GPUs that
    /// can't.
    pub fn set_cpu_culling(&self, on: bool) {
        self.lock().settings.cpu_culling = on;
    }

    /// Draws chunks also when walls hide them.
    pub fn set_show_hidden(&self, on: bool) {
        self.lock().settings.show_hidden = on;
    }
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
    &'a InLevel,
    Option<&'a Voxels>,
    Option<&'a VoxelProblem>,
);

/// `Extract`: lists the [`VoxelWorld`]s in a [`VoxelFrame`].
pub fn extract_voxels(
    mut out: ResMut<Extracted>,
    drawn: Option<Res<DrawnTransforms>>,
    viewed: Option<Res<ViewedLevel>>,
    worlds: Query<Found>,
    outlines: Query<(Entity, &VoxelOutline, Option<&ChildOf>, Option<&InLevel>)>,
) {
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    let mut frame = VoxelFrame::default();
    let mut marks: Vec<(Option<Entity>, VoxelOutline)> = outlines
        .iter()
        .filter(|(_, outline, _, level)| outline.color[3] > 0.0 && viewed.shows(*level))
        .map(|(entity, outline, parent, _)| {
            let near = [Some(entity), parent.map(|p| p.parent())];
            let of = near.into_iter().flatten().find(|e| worlds.contains(*e));
            (of, *outline)
        })
        .collect();
    marks.sort_by_key(|(of, outline)| (*of, outline.from, outline.to));
    for (entity, settings, at, level, voxels, problem) in &worlds {
        if !viewed.shows(Some(level)) {
            continue;
        }
        let at = drawn.as_ref().map_or(*at, |d| d.get(entity, at));
        frame.worlds.push(VoxelItem {
            entity,
            settings: settings.clone(),
            world: super::cols(&at),
            running: voxels.map(|v| RunningVoxels {
                blocks: v.blocks().clone(),
                feed: v.feed().clone(),
                far: v.far().cloned(),
                layers: v.layers().len(),
            }),
            outlines: marks
                .iter()
                .filter(|(of, _)| of.is_none_or(|of| of == entity))
                .map(|(_, outline)| *outline)
                .collect(),
            problem: problem.map(|p| p.0.clone()),
        });
    }
    frame.worlds.sort_by_key(|w| w.entity);
    out.insert(frame);
}

/// The ground beyond the loaded chunks.
struct Far {
    ground: FarGround,
    levels: u32,
    terrain: FarTerrain,
    /// The camera's chunk and which columns were loaded at the last update.
    seen: Option<((i32, i32), u64)>,
    /// What the last update did.
    stats: FarStats,
}

/// What a world looks like on the GPU.
struct Drawn {
    entity: Entity,
    far: Option<Far>,
    /// How many chunks of each column are here, and how often that changed
    /// from or to all of them.
    columns: BTreeMap<(i32, i32), usize>,
    layers: usize,
    changes: u64,
    outlines: Vec<VoxelOutline>,
    drawing: DrawSettings,
    stats: VoxelDrawStats,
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

/// The most steps the ground reaches beyond what is loaded.
const MAX_FAR: u32 = 8;

fn outline(o: &VoxelOutline) -> OverlayBox {
    let (from, to) = (IVec3::from(o.from), IVec3::from(o.to));
    // A little larger, or it would be in the blocks' faces.
    let out = DVec3::splat(0.002);
    OverlayBox {
        grid: GRID,
        min: from.min(to).as_dvec3() - out,
        max: (from.max(to) + 1).as_dvec3() + out,
        color: o.color,
    }
}

/// Visits the chunks in view.
struct InView {
    /// In cells counted from the corner of chunk `base`.
    frustum: ChunkFrustum,
    base: IVec3,
}

impl TraversalPolicy for InView {
    #[inline]
    fn admit(&self, chunk: IVec3) -> bool {
        self.frustum.contains(chunk - self.base)
    }
}

/// Draws a [`VoxelFrame`].
pub(super) struct VoxelWorlds {
    root: PathBuf,
    drawing: VoxelDrawing,
    worlds: Vec<Drawn>,
    /// The see-through chunks of this frame: their world, name and distance.
    see_through: Vec<(usize, ChunkKey, f32)>,
    problems: Vec<String>,
}

impl VoxelWorlds {
    pub fn new(root: PathBuf, drawing: VoxelDrawing) -> Self {
        Self {
            root,
            drawing,
            worlds: Vec::new(),
            see_through: Vec::new(),
            problems: Vec::new(),
        }
    }

    /// Follows the frame's worlds and takes in their new geometry.
    fn update(&mut self, frame: &VoxelFrame, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let drawing = self.drawing.lock().settings;
        let mut old = std::mem::take(&mut self.worlds);
        let mut problems = Vec::new();
        for item in &frame.worlds {
            problems.extend(item.problem.clone());
            let Some(running) = &item.running else {
                continue;
            };
            let same = |d: &Drawn| {
                d.entity == item.entity
                    && d.feed.is_same(&running.feed)
                    && d.drawing.cpu_culling == drawing.cpu_culling
            };
            let mut drawn = match old.iter().position(same) {
                Some(i) => old.swap_remove(i),
                None => Drawn::new(ctx.gpu, &self.root, item, running, drawing)?,
            };
            drawn.settings = item.settings.clone();
            drawn.outlines.clone_from(&item.outlines);
            drawn.drawing = drawing;
            drawn.update(ctx, &self.root, Mat4::from_cols_array_2d(&item.world))?;
            drawn.update_far(ctx, running.far.as_ref())?;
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
                if key.grid == FAR || drawn.shows(key.chunk) {
                    let world = drawn.world.as_dmat4();
                    let middle = world.transform_point3((min + max) / 2.0).as_vec3();
                    let distance = ctx.view.distance(middle);
                    self.see_through.push((i, key, distance));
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
            TileImage::File(path) => match read_picture(&root.join(path)) {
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
    let materials = VoxelMaterials::undecoded(gpu, size, &layers, &defs, MaterialFilter::Nearest)?;
    Ok((materials, missing))
}

impl Drawn {
    fn new(
        gpu: &Gpu,
        root: &Path,
        item: &VoxelItem,
        running: &RunningVoxels,
        drawing: DrawSettings,
    ) -> GraphicsResult<Self> {
        let RunningVoxels { blocks, feed, .. } = running;
        let (materials, missing) = materials(gpu, root, blocks)?;
        let config = VoxelRendererConfig {
            cull: if drawing.cpu_culling {
                CullMode::Cpu
            } else {
                CullMode::Auto
            },
            ..VoxelRendererConfig::default()
        };
        let voxels = if blocks.has_colored_light() {
            VoxelRenderer::with_vertex_format(gpu, materials, config, colored_light_format())?
        } else {
            VoxelRenderer::new(gpu, materials, config)?
        };
        Ok(Self {
            entity: item.entity,
            far: None,
            columns: BTreeMap::new(),
            layers: running.layers,
            changes: 0,
            outlines: Vec::new(),
            drawing,
            stats: VoxelDrawStats::default(),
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
        self.stats = VoxelDrawStats::default();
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
                    if self.graph.get(chunk).is_none() {
                        let here = self.columns.entry((chunk.x, chunk.z)).or_default();
                        *here += 1;
                        self.changes += u64::from(*here == self.layers);
                    }
                    self.graph.set(chunk, connectivity);
                    match mesh {
                        Some(mesh) => {
                            let place = ChunkPlacement::new(chunk * EDGE);
                            let uploaded = self.voxels.upload(gpu, key, place, &mesh)?;
                            self.stats.uploaded_chunks += 1;
                            self.stats.uploaded_bytes += uploaded.bytes;
                        }
                        None => {
                            self.voxels.remove(key);
                        }
                    }
                }
                MeshUpdate::Remove => {
                    let column = (chunk.x, chunk.z);
                    if self.graph.get(chunk).is_some()
                        && let Some(here) = self.columns.get_mut(&column)
                    {
                        self.changes += u64::from(*here == self.layers);
                        *here -= 1;
                        if *here == 0 {
                            self.columns.remove(&column);
                        }
                    }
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
        let cells = CellSpace::of(&GlobalTransform(Affine3A::from_mat4(world)));
        let eye = cells.inside.transform_point3(ctx.view.eye);
        let base = cells.base / EDGE;
        let start = base + (eye / EDGE as f32).floor().as_ivec3();
        self.visible = None;
        if !self.drawing.show_hidden && eye.is_finite() && self.graph.get(start).is_some() {
            let to_clip = ctx.view.view_projection * Mat4::from(cells.place);
            let policy = InView {
                frustum: ChunkFrustum::new(to_clip, EDGE as usize, eye, f32::INFINITY),
                base,
            };
            let visible = self.graph.traverse(start, &policy);
            self.voxels.set_visible_chunks(GRID, Some(&visible));
            self.visible = Some(visible.iter().map(|c| c.to_array()).collect());
        } else {
            self.voxels.set_visible_chunks(GRID, None);
        }
        let visible = self.visible.as_ref();
        self.stats.visible_chunks = visible.map_or(self.graph.len(), BTreeSet::len);
        Ok(())
    }

    /// Follows the ground beyond the loaded chunks.
    fn update_far(
        &mut self,
        ctx: &StepContext<'_>,
        ground: Option<&FarGround>,
    ) -> GraphicsResult<()> {
        let levels = self.settings.far.min(MAX_FAR);
        let fits = |f: &Far| f.levels == levels && ground.is_some_and(|g| g.is_same(&f.ground));
        if !self.far.as_ref().is_some_and(fits) {
            if let Some(mut far) = self.far.take() {
                far.terrain.clear(&mut self.voxels);
            }
            self.far = ground.filter(|_| levels > 0).map(|ground| {
                let config = FarConfig {
                    tile_cells: EDGE as u32,
                    max_level: levels,
                    radius: 2,
                    split: 1.5,
                    ..FarConfig::default()
                };
                Far {
                    ground: ground.clone(),
                    levels,
                    terrain: FarTerrain::new(&mut self.voxels, FAR, config),
                    seen: None,
                    stats: FarStats::default(),
                }
            });
        }
        let Some(far) = &mut self.far else {
            return Ok(());
        };
        let (scale, rotation, position) = self.world.to_scale_rotation_translation();
        let place = GridTransform::new(position.as_dvec3(), rotation.as_dquat());
        self.voxels.set_grid(FAR, place, f64::from(scale.x));
        let cells = CellSpace::of(&GlobalTransform(Affine3A::from_mat4(self.world)));
        let eye = cells.exact(ctx.view.eye);
        if !eye.is_finite() {
            return Ok(());
        }
        // Tiles move with the camera's chunk, so that they stay the same
        // while it is in one.
        let chunk = (eye / f64::from(EDGE)).floor().as_ivec3();
        let seen = Some(((chunk.x, chunk.z), self.changes));
        if far.seen == seen && far.stats.pending == 0 {
            self.stats.far = FarStats {
                uploaded: 0,
                removed: 0,
                quads: 0,
                ..far.stats
            };
            return Ok(());
        }
        far.seen = seen;
        let middle = |c: i32| f64::from(c * EDGE + EDGE / 2);
        let camera = [middle(chunk.x), middle(chunk.z)];
        let loaded = |x: i32, z: i32| self.columns.get(&(x, z)) == Some(&self.layers);
        let (terrain, voxels) = (&mut far.terrain, &mut self.voxels);
        far.stats = match &far.ground {
            FarGround::Heights(g) => terrain.update(ctx.gpu, voxels, camera, loaded, &**g),
            FarGround::Layers(g) => terrain.update_layered(ctx.gpu, voxels, camera, loaded, &**g),
        }?;
        self.stats.far = far.stats;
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
        let started = Instant::now();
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
        self.stats.prepare_micros += started.elapsed().as_secs_f64() * 1e6;
        let stats = prepared.stats;
        add(&mut self.stats.pass, stats);
        let draws = stats.direct_draws + stats.indirect_batches;
        ctx.count(draws as u64, 0);
        ctx.submit(prepared.commands);
        Ok(())
    }
}

/// Adds up what several passes did.
fn add(sum: &mut VoxelStats, pass: VoxelStats) {
    sum.records += pass.records;
    sum.cpu_culled += pass.cpu_culled;
    sum.gpu_culled_records += pass.gpu_culled_records;
    sum.triangles += pass.triangles;
    sum.indirect_batches += pass.indirect_batches;
    sum.direct_draws += pass.direct_draws;
    sum.batched_draws += pass.batched_draws;
    sum.resorted_chunks += pass.resorted_chunks;
    sum.occlusion_culled += pass.occlusion_culled;
    sum.facing_culled += pass.facing_culled;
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
        let far = |w: &Drawn| w.far.as_ref().is_some_and(|f| f.stats.pending > 0);
        self.worlds.iter().any(|w| w.reader.is_waiting() || far(w))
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
            Step::Solid | Step::Reflections => {
                for world in &mut self.worlds {
                    let options = VoxelPassOptions {
                        translucent: false,
                        gbuffer: ctx.normals.cloned(),
                        overlays: world.outlines.iter().map(outline).collect(),
                        ..VoxelPassOptions::load()
                    };
                    world.draw(ctx, &options)?;
                }
                Ok(())
            }
            Step::Post => {
                let mut stats = VoxelDrawStats::default();
                for world in &self.worlds {
                    let s = world.stats;
                    stats.uploaded_chunks += s.uploaded_chunks;
                    stats.uploaded_bytes += s.uploaded_bytes;
                    stats.geometry_bytes += world.voxels.geometry_bytes();
                    stats.visible_chunks += s.visible_chunks;
                    stats.prepare_micros += s.prepare_micros;
                    add(&mut stats.pass, s.pass);
                    let far = &mut stats.far;
                    far.uploaded += s.far.uploaded;
                    far.removed += s.far.removed;
                    far.pending += s.far.pending;
                    far.tiles += s.far.tiles;
                    far.quads += s.far.quads;
                }
                self.drawing.lock().stats = stats;
                Ok(())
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
            let chunks = run.iter().map(|(_, chunk, _)| *chunk);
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
