//! The built-in part `voxels`: block worlds (feature `voxel`).
use super::pictures::read_picture;
use super::{SceneView, SeeThrough, StandardPart, Step, StepContext};
use quasar_assets::{AssetFiles, Seen};
use quasar_components::{DrawnTransforms, GlobalTransform, InLevel, OutOfSight, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Affine3A, DMat4, DVec3, IVec3, Mat4, Vec3};
use quasar_render_3d::{Moved, MovedShape};
use quasar_render_graph::runtime::Extracted;
use quasar_render_voxel::{
    ChunkKey, ChunkPlacement, CullMode, FarStats, FarTerrain, GridLook, LightReach, MaterialDef,
    MaterialFilter, OverlayBox, VoxelCamera, VoxelMaterials, VoxelPassOptions, VoxelRenderer,
    VoxelRendererConfig, VoxelShading, VoxelStats, colored_light_format,
};
use quasar_systems::voxel::{
    BlockSet, CellSpace, FarGround, MeshFeed, VoxelLight, VoxelOutline, VoxelProblem, VoxelWorld,
    Voxels,
};
use quasar_voxel::{GridId, GridTransform};
use quasar_voxel_view::{ChunkFrustum, FarConfig, TraversalPolicy, VisibilityGraph};
use quasar_voxel_world::live::{EDGE, MeshReader, MeshUpdate, Tile, TileImage};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a picture that did not load is left alone.
const RETRY: Duration = Duration::from_secs(1);

/// One [`VoxelWorld`] to draw.
#[derive(Clone)]
pub struct VoxelItem {
    pub entity: Entity,
    /// How it should look.
    pub settings: VoxelWorld,
    /// Where it is.
    pub world: Mat4,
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
    /// The light of a ship, which counts on what is around it.
    pub light: Option<ShipLight>,
}

/// How the light of a ship and that of the world around it reach each other.
#[derive(Clone, Copy, Debug)]
pub struct ShipLight {
    /// The ship's chunks that have light: the first and one past the last.
    pub chunks: (IVec3, IVec3),
    /// The way to the sky, in the ship's own space.
    pub up: Vec3,
    /// The world it is in, and the chunks of that around it.
    pub world: Option<(Entity, (IVec3, IVec3))>,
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
    /// All geometry there, in bytes, and the memory that is held for it.
    pub geometry_bytes: u64,
    pub held_bytes: u64,
    /// Worlds, and what stores their geometry: worlds of the same blocks
    /// share it, and are drawn in one go.
    pub worlds: usize,
    pub renderers: usize,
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
    Option<&'a VoxelLight>,
    Option<&'a VoxelProblem>,
);

/// `Extract`: lists the [`VoxelWorld`]s in a [`VoxelFrame`].
pub fn extract_voxels(
    mut out: ResMut<Extracted>,
    drawn: Option<Res<DrawnTransforms>>,
    viewed: Option<Res<ViewedLevel>>,
    worlds: Query<Found, Without<OutOfSight>>,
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
    for (entity, settings, at, level, voxels, light, problem) in &worlds {
        if !viewed.shows(Some(level)) {
            continue;
        }
        let at = drawn.as_ref().map_or(*at, |d| d.get(entity, at));
        frame.worlds.push(VoxelItem {
            entity,
            settings: settings.clone(),
            world: super::matrix(&at),
            running: voxels.map(|v| RunningVoxels {
                blocks: v.blocks().clone(),
                feed: v.feed().clone(),
                far: v.far().cloned(),
                layers: v.layers().len(),
                light: light.and_then(|light| {
                    Some(ShipLight {
                        chunks: light.grid()?.chunks(),
                        up: light.up(),
                        world: light.world(),
                    })
                }),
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

/// Draws all worlds that are made of the same blocks.
struct Shared {
    /// Its name in [`VoxelWorlds::shared`].
    id: u64,
    blocks: Arc<BlockSet>,
    cpu_culling: bool,
    voxels: VoxelRenderer,
    /// Pictures that did not load, and when that was.
    missing: Vec<String>,
    /// The pictures.
    seen: Seen,
    looked: Instant,
    /// Whether a world is made of these.
    used: bool,
}

/// What a world looks like on the GPU.
struct Drawn {
    /// The [`Shared`] that draws it.
    shared: u64,
    /// Its name there.
    grid: GridId,
    /// That of the ground beyond the loaded chunks.
    far_grid: GridId,
    far: Option<Far>,
    /// How many chunks of each column are here, and how often that changed
    /// from or to all of them.
    columns: BTreeMap<(i32, i32), usize>,
    layers: usize,
    changes: u64,
    outlines: Vec<VoxelOutline>,
    show_hidden: bool,
    feed: MeshFeed,
    reader: MeshReader,
    settings: VoxelWorld,
    world: Mat4,
    /// Where it was in the last frame, if somewhere else.
    before: Option<Mat4>,
    /// How many chunks of each height are here.
    heights: BTreeMap<i32, usize>,
    graph: VisibilityGraph,
    /// What the camera may see, unless it is outside of the loaded chunks.
    visible: Option<BTreeSet<[i32; 3]>>,
}

/// The most steps the ground reaches beyond what is loaded.
const MAX_FAR: u32 = 8;

fn outline(grid: GridId, o: &VoxelOutline) -> OverlayBox {
    let (from, to) = (IVec3::from(o.from), IVec3::from(o.to));
    // A little larger, or it would be in the blocks' faces.
    let out = DVec3::splat(0.002);
    OverlayBox {
        grid,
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
    files: AssetFiles,
    drawing: VoxelDrawing,
    worlds: BTreeMap<Entity, Drawn>,
    shared: BTreeMap<u64, Shared>,
    /// Names given to grids and to `shared` so far.
    names: u64,
    /// The see-through chunks of this frame: what draws them, their name and
    /// distance.
    see_through: Vec<(u64, ChunkKey, f32)>,
    problems: Vec<String>,
    stats: VoxelDrawStats,
}

impl VoxelWorlds {
    pub fn new(files: AssetFiles, drawing: VoxelDrawing) -> Self {
        Self {
            files,
            drawing,
            worlds: BTreeMap::new(),
            shared: BTreeMap::new(),
            names: 0,
            see_through: Vec::new(),
            problems: Vec::new(),
            stats: VoxelDrawStats::default(),
        }
    }

    fn name(&mut self) -> u64 {
        self.names += 1;
        self.names
    }

    /// What draws worlds made of `blocks`.
    fn shared_for(
        &mut self,
        gpu: &Gpu,
        blocks: &Arc<BlockSet>,
        cpu_culling: bool,
    ) -> GraphicsResult<u64> {
        let fits = |s: &&Shared| Arc::ptr_eq(&s.blocks, blocks) && s.cpu_culling == cpu_culling;
        if let Some(shared) = self.shared.values().find(fits) {
            return Ok(shared.id);
        }
        let id = self.name();
        let shared = Shared::new(gpu, &self.files, id, blocks, cpu_culling)?;
        self.shared.insert(id, shared);
        Ok(id)
    }

    /// Follows the frame's worlds and takes in their new geometry.
    fn update(&mut self, frame: &VoxelFrame, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let DrawSettings {
            cpu_culling,
            show_hidden,
        } = self.drawing.lock().settings;
        self.stats = VoxelDrawStats::default();
        let mut old = std::mem::take(&mut self.worlds);
        let mut problems = Vec::new();
        for shared in self.shared.values_mut() {
            shared.update(ctx.gpu, &self.files)?;
        }
        for item in &frame.worlds {
            problems.extend(item.problem.clone());
            let Some(running) = &item.running else {
                continue;
            };
            let id = self.shared_for(ctx.gpu, &running.blocks, cpu_culling)?;
            let before = old.remove(&item.entity);
            let same = |d: &Drawn| d.feed.is_same(&running.feed) && d.shared == id;
            let mut drawn = match before {
                Some(drawn) if same(&drawn) => drawn,
                before => {
                    if let Some(before) = before {
                        old.insert(item.entity, before);
                    }
                    let names = [self.name(), self.name()].map(GridId);
                    Drawn::new(id, names, item, running)
                }
            };
            drawn.settings.clone_from(&item.settings);
            drawn.outlines.clone_from(&item.outlines);
            drawn.show_hidden = show_hidden;
            let shared = self.shared.get_mut(&id).expect("just found or made");
            shared.used = true;
            let world = item.world;
            drawn.update(ctx, &mut shared.voxels, &mut self.stats, world)?;
            drawn.update_far(ctx, &mut shared.voxels, &mut self.stats, running)?;
            self.worlds.insert(item.entity, drawn);
        }
        self.reach(frame);
        for gone in old.into_values() {
            if let Some(shared) = self.shared.get_mut(&gone.shared) {
                shared.voxels.remove_grid(gone.grid);
                shared.voxels.remove_grid(gone.far_grid);
            }
        }
        self.shared.retain(|_, s| s.used);
        self.stats.worlds = self.worlds.len();
        self.stats.renderers = self.shared.len();
        for shared in self.shared.values() {
            problems.extend(shared.missing.iter().cloned());
        }
        for problem in &problems {
            if !self.problems.contains(problem) {
                eprintln!("standard renderer: {problem}");
            }
        }
        self.problems = problems;
        Ok(())
    }

    /// Gets the worlds ready for a camera.
    fn look(&mut self, ctx: &StepContext<'_>) {
        self.stats.visible_chunks = 0;
        for drawn in self.worlds.values_mut() {
            if let Some(shared) = self.shared.get_mut(&drawn.shared) {
                drawn.see(ctx, &mut shared.voxels, &mut self.stats);
            }
        }
        self.see_through.clear();
        let grids: HashMap<GridId, &Drawn> = self
            .worlds
            .values()
            .flat_map(|w| [(w.grid, w), (w.far_grid, w)])
            .collect();
        for (id, shared) in &self.shared {
            for (key, [min, max]) in shared.voxels.translucent_chunks() {
                let Some(drawn) = grids.get(&key.grid) else {
                    continue;
                };
                if key.grid == drawn.far_grid || drawn.shows(key.chunk) {
                    let world = drawn.world.as_dmat4();
                    let middle = world.transform_point3((min + max) / 2.0).as_vec3();
                    let distance = ctx.view.distance(middle);
                    self.see_through.push((*id, key, distance));
                }
            }
        }
    }

    /// Lets the light of ships and that around them count on each other,
    /// among those with the same blocks.
    fn reach(&mut self, frame: &VoxelFrame) {
        let mut reaches: BTreeMap<u64, Vec<LightReach>> = BTreeMap::new();
        for item in &frame.worlds {
            let light = item.running.as_ref().and_then(|r| r.light);
            let (Some(light), Some(drawn)) = (light, self.worlds.get(&item.entity)) else {
                continue;
            };
            let list = reaches.entry(drawn.shared).or_default();
            list.push(LightReach {
                of: drawn.grid,
                on: None,
                chunks: light.chunks,
                sky: Some(light.up),
            });
            if let Some((world, chunks)) = light.world
                && let Some(world) = self.worlds.get(&world)
                && world.shared == drawn.shared
            {
                list.push(LightReach {
                    of: world.grid,
                    on: Some(drawn.grid),
                    chunks,
                    sky: None,
                });
            }
        }
        for shared in self.shared.values_mut() {
            let reaches = reaches.remove(&shared.id).unwrap_or_default();
            shared.voxels.set_light_reaches(reaches);
        }
    }

    /// Draws what one [`Shared`] has.
    fn draw_shared(
        &mut self,
        id: u64,
        ctx: &mut StepContext<'_>,
        options: &VoxelPassOptions,
    ) -> GraphicsResult<()> {
        let Some(shared) = self.shared.get_mut(&id) else {
            return Ok(());
        };
        if shared.voxels.chunk_count() == 0 {
            return Ok(());
        }
        // The rest is up to each grid (`GridLook`).
        let shading = VoxelShading {
            voxel_light: true,
            fog: ctx.fog(),
            ..VoxelShading::default()
        };
        let started = Instant::now();
        let prepared = shared.voxels.prepare(
            ctx.gpu,
            ctx.target,
            &camera(ctx.view),
            ctx.lighting(),
            ctx.shadows,
            &shading,
            options,
        )?;
        self.stats.prepare_micros += started.elapsed().as_secs_f64() * 1e6;
        let stats = prepared.stats;
        add(&mut self.stats.pass, stats);
        let draws = stats.direct_draws + stats.indirect_batches;
        ctx.count(draws as u64, 0);
        ctx.submit(prepared.commands);
        Ok(())
    }
}

/// The pictures of `blocks` in one texture, and what did not load.
fn materials(
    gpu: &Gpu,
    files: &AssetFiles,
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
            TileImage::File(path) => match read_picture(files, path) {
                Ok((w, h, _)) if w != h => Err(format!("{path}: {w} by {h} is not square")),
                Ok((w, _, rgba)) => Ok((w, rgba)),
                Err(e) => Err(format!("{path}: {e}")),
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

impl Shared {
    fn new(
        gpu: &Gpu,
        files: &AssetFiles,
        id: u64,
        blocks: &Arc<BlockSet>,
        cpu_culling: bool,
    ) -> GraphicsResult<Self> {
        let (read, seen) = files.watch(|files| materials(gpu, files, blocks));
        let (materials, missing) = read?;
        let config = VoxelRendererConfig {
            cull: if cpu_culling {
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
            id,
            blocks: blocks.clone(),
            cpu_culling,
            voxels,
            missing,
            seen,
            looked: Instant::now(),
            used: true,
        })
    }

    /// Once a frame, before its worlds.
    fn update(&mut self, gpu: &Gpu, files: &AssetFiles) -> GraphicsResult<()> {
        self.used = false;
        self.voxels.retire_completed();
        if self.looked.elapsed() <= RETRY {
            return Ok(());
        }
        self.looked = Instant::now();
        if !self.seen.is_current(files) {
            let (read, seen) = files.watch(|files| materials(gpu, files, &self.blocks));
            let (materials, missing) = read?;
            (self.missing, self.seen) = (missing, seen);
            self.voxels.set_materials(materials);
        }
        Ok(())
    }
}

impl Drawn {
    fn new(
        shared: u64,
        [grid, far_grid]: [GridId; 2],
        item: &VoxelItem,
        running: &RunningVoxels,
    ) -> Self {
        Self {
            shared,
            grid,
            far_grid,
            far: None,
            columns: BTreeMap::new(),
            layers: running.layers,
            changes: 0,
            outlines: Vec::new(),
            show_hidden: false,
            reader: running.feed.subscribe(),
            feed: running.feed.clone(),
            settings: item.settings.clone(),
            world: item.world,
            before: None,
            heights: BTreeMap::new(),
            graph: VisibilityGraph::new(),
            visible: None,
        }
    }

    fn look(&self) -> GridLook {
        let look = &self.settings;
        GridLook {
            ao_strength: look.corner_shade.clamp(0.0, 1.0),
            sky_brightness: look.sky_brightness.max(0.0),
            min_light: look.darkness.clamp(0.0, 1.0),
            casts_shadows: look.shadows,
            receives_shadows: look.shadows,
        }
    }

    /// Puts one of its grids where the world is.
    fn put(&self, voxels: &mut VoxelRenderer, grid: GridId) {
        let (scale, rotation, position) = self.world.to_scale_rotation_translation();
        let place = GridTransform::new(position.as_dvec3(), rotation.as_dquat());
        voxels.set_grid(grid, place, f64::from(scale.x));
        voxels.set_grid_look(grid, Some(self.look()));
    }

    fn shows(&self, chunk: IVec3) -> bool {
        let visible = self.visible.as_ref();
        visible.is_none_or(|v| v.contains(&chunk.to_array()))
    }

    fn update(
        &mut self,
        ctx: &StepContext<'_>,
        voxels: &mut VoxelRenderer,
        stats: &mut VoxelDrawStats,
        world: Mat4,
    ) -> GraphicsResult<()> {
        self.before = Some(self.world).filter(|before| *before != world);
        self.world = world;
        self.put(voxels, self.grid);
        for (chunk, update) in self.reader.take() {
            let key = ChunkKey::new(self.grid, chunk);
            match update {
                MeshUpdate::Show { connectivity, mesh } => {
                    if self.graph.get(chunk).is_none() {
                        let here = self.columns.entry((chunk.x, chunk.z)).or_default();
                        *here += 1;
                        *self.heights.entry(chunk.y).or_default() += 1;
                        self.changes += u64::from(*here == self.layers);
                    }
                    self.graph.set(chunk, connectivity);
                    match mesh {
                        Some(mesh) => {
                            let place = ChunkPlacement::new(chunk * EDGE);
                            let uploaded = voxels.upload(ctx.gpu, key, place, &mesh)?;
                            stats.uploaded_chunks += 1;
                            stats.uploaded_bytes += uploaded.bytes;
                        }
                        None => {
                            voxels.remove(key);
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
                        if let Some(here) = self.heights.get_mut(&chunk.y) {
                            *here -= 1;
                            if *here == 0 {
                                self.heights.remove(&chunk.y);
                            }
                        }
                    }
                    self.graph.remove(chunk);
                    voxels.remove(key);
                }
            }
        }
        for (chunk, light) in self.reader.take_light() {
            let key = ChunkKey::new(self.grid, chunk);
            match light {
                Some(light) => voxels.set_chunk_light(ctx.gpu, key, &light)?,
                None => {
                    voxels.clear_chunk_light(key);
                }
            }
        }

        Ok(())
    }

    /// Finds out what a camera can see of it.
    fn see(
        &mut self,
        ctx: &StepContext<'_>,
        voxels: &mut VoxelRenderer,
        stats: &mut VoxelDrawStats,
    ) {
        // What walls hide is not drawn. A world that is all there is seen
        // from outside, where there are no chunks to look through.
        let cells = CellSpace::of(&GlobalTransform(Affine3A::from_mat4(self.world)));
        let eye = cells.inside.transform_point3(ctx.view.eye);
        let base = cells.base / EDGE;
        let start = base + (eye / EDGE as f32).floor().as_ivec3();
        self.visible = None;
        let hides = !self.show_hidden && !self.settings.whole;
        if hides && eye.is_finite() && self.graph.get(start).is_some() {
            let to_clip = ctx.view.view_projection * Mat4::from(cells.place);
            let policy = InView {
                frustum: ChunkFrustum::new(to_clip, EDGE as usize, eye, f32::INFINITY),
                base,
            };
            let visible = self.graph.traverse(start, &policy);
            voxels.set_visible_chunks(self.grid, Some(&visible));
            self.visible = Some(visible.iter().map(|c| c.to_array()).collect());
        } else {
            voxels.set_visible_chunks(self.grid, None);
        }
        let visible = self.visible.as_ref();
        stats.visible_chunks += visible.map_or(self.graph.len(), BTreeSet::len);
    }

    /// All that moved with it since the last frame.
    fn moved(&self) -> Option<Moved<'_>> {
        let before = self.before?;
        let low = |all: &mut dyn Iterator<Item = i32>| all.reduce(i32::min);
        let high = |all: &mut dyn Iterator<Item = i32>| all.reduce(i32::max);
        let (xs, zs) = (
            || self.columns.keys().map(|c| c.0),
            || self.columns.keys().map(|c| c.1),
        );
        let ys = || self.heights.keys().copied();
        let min = IVec3::new(low(&mut xs())?, low(&mut ys())?, low(&mut zs())?);
        let max = IVec3::new(high(&mut xs())?, high(&mut ys())?, high(&mut zs())?) + 1;
        Some(Moved {
            shape: MovedShape::Box {
                min: (min * EDGE).as_vec3().into(),
                max: (max * EDGE).as_vec3().into(),
            },
            model: self.world,
            before,
        })
    }

    /// Follows the ground beyond the loaded chunks.
    fn update_far(
        &mut self,
        ctx: &StepContext<'_>,
        voxels: &mut VoxelRenderer,
        stats: &mut VoxelDrawStats,
        running: &RunningVoxels,
    ) -> GraphicsResult<()> {
        let ground = running.far.as_ref();
        let levels = self.settings.far.min(MAX_FAR);
        let fits = |f: &Far| f.levels == levels && ground.is_some_and(|g| g.is_same(&f.ground));
        if !self.far.as_ref().is_some_and(fits) {
            if let Some(mut far) = self.far.take() {
                far.terrain.clear(voxels);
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
                    terrain: FarTerrain::new(voxels, self.far_grid, config),
                    seen: None,
                    stats: FarStats::default(),
                }
            });
        }
        if self.far.is_some() {
            self.put(voxels, self.far_grid);
        }
        let Some(far) = &mut self.far else {
            return Ok(());
        };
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
            let still = FarStats {
                uploaded: 0,
                removed: 0,
                quads: 0,
                ..far.stats
            };
            add_far(&mut stats.far, still);
            return Ok(());
        }
        far.seen = seen;
        let middle = |c: i32| f64::from(c * EDGE + EDGE / 2);
        let camera = [middle(chunk.x), middle(chunk.z)];
        let loaded = |x: i32, z: i32| self.columns.get(&(x, z)) == Some(&self.layers);
        let terrain = &mut far.terrain;
        far.stats = match &far.ground {
            FarGround::Heights(g) => terrain.update(ctx.gpu, voxels, camera, loaded, &**g),
            FarGround::Layers(g) => terrain.update_layered(ctx.gpu, voxels, camera, loaded, &**g),
        }?;
        add_far(&mut stats.far, far.stats);
        Ok(())
    }
}

fn add_far(sum: &mut FarStats, far: FarStats) {
    sum.uploaded += far.uploaded;
    sum.removed += far.removed;
    sum.pending += far.pending;
    sum.tiles += far.tiles;
    sum.quads += far.quads;
}

/// Adds up what several passes did.
fn add(sum: &mut VoxelStats, pass: VoxelStats) {
    sum.records += pass.records;
    sum.cpu_culled += pass.cpu_culled;
    sum.triangles += pass.triangles;
    sum.indirect_batches += pass.indirect_batches;
    sum.direct_draws += pass.direct_draws;
    sum.batched_draws += pass.batched_draws;
    sum.joined_draws += pass.joined_draws;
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

    fn moved(&self) -> Vec<Moved<'_>> {
        self.worlds.values().filter_map(Drawn::moved).collect()
    }

    fn is_loading(&self) -> bool {
        let far = |w: &Drawn| w.far.as_ref().is_some_and(|f| f.stats.pending > 0);
        self.worlds
            .values()
            .any(|w| w.reader.is_waiting() || far(w))
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        match step {
            Step::Prepare => {
                let empty = VoxelFrame::default();
                self.update(ctx.snapshot.get().unwrap_or(&empty), ctx)
            }
            Step::View => {
                self.look(ctx);
                Ok(())
            }
            Step::Shadows => {
                for shared in self.shared.values_mut() {
                    let casts = |w: &Drawn| w.shared == shared.id && w.settings.shadows;
                    if !self.worlds.values().any(casts) {
                        continue;
                    }
                    for map in ctx.shadow_maps {
                        let prepared = shared.voxels.prepare_depth(
                            ctx.gpu,
                            &map.depth,
                            map.view_projection.as_dmat4(),
                            ctx.view.eye.as_dvec3(),
                            false,
                        )?;
                        ctx.submit(prepared.commands);
                    }
                }
                Ok(())
            }
            Step::Solid | Step::Reflections => {
                let ids: Vec<u64> = self.shared.keys().copied().collect();
                for id in ids {
                    let worlds = self.worlds.values().filter(|w| w.shared == id);
                    let lines = |w: &Drawn| w.outlines.iter().map(|o| outline(w.grid, o)).collect();
                    let options = VoxelPassOptions {
                        translucent: false,
                        gbuffer: ctx.normals.cloned(),
                        overlays: worlds.flat_map::<Vec<_>, _>(lines).collect(),
                        ..VoxelPassOptions::load()
                    };
                    self.draw_shared(id, ctx, &options)?;
                }
                Ok(())
            }
            Step::Post => {
                let memory = self.shared.values().map(|s| s.voxels.geometry_memory());
                (self.stats.geometry_bytes, self.stats.held_bytes) =
                    memory.fold((0, 0), |(used, held), m| (used + m.used, held + m.held));
                self.drawing.lock().stats = self.stats;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn shadow_stamp(&self, view_projection: Mat4, _view: &SceneView) -> Option<u64> {
        let casts = |id| (self.worlds.values()).any(|w| w.shared == id && w.settings.shadows);
        let shared = self.shared.values().filter(|s| casts(s.id));
        let stamps = shared.map(|s| s.voxels.depth_stamp(view_projection.as_dmat4()));
        Some(stamps.fold(0, u64::wrapping_add))
    }

    fn casts_shadows(&self) -> bool {
        let there = self.shared.values().any(|s| s.voxels.chunk_count() > 0);
        there && self.worlds.values().any(|w| w.settings.shadows)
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
                // They stay in the order that is right for the frame.
                sort_translucent: !ctx.is_picture(),
                ..VoxelPassOptions::load()
            };
            self.draw_shared(run[0].0, ctx, &options)?;
        }
        Ok(())
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.worlds.clear();
        self.shared.clear();
        self.see_through.clear();
        gpu.wait()
    }
}
