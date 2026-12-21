//! The block world: column streaming, block and sky light, threaded
//! meshing, connectivity culling, the player and block edits.
use crate::content::Content;
use crate::showcase::{self, FALLING, SOURCE};
use crate::terrain::{Shape, ShowcaseTerrain, Terrain};
use quasar_jobs::{JobPool, JobPoolConfig};
use quasar_math::{IVec3, Mat4, Vec3};
use quasar_voxel::{
    AIR, BlockChannels, ChannelId, Cube16, Cursor, EditBatch, EditOptions, Face, FxHashMap,
    GenerationQueue, Orientation, PropagationRules, Propagator, QueueDiscipline, RayHit, Schema,
    Snapshot, StorageKind, TieBreak, Volume, codec,
};
use quasar_voxel_mesh::{
    BevelExtractor, BevelInput, BevelOptions, CatalogFaces, CatalogLayers, CatalogModels,
    CulledInput, CulledModelExtractor, MeshBuffers, RemeshQueue, VertexShade,
};
use quasar_voxel_view::{
    ChunkFrustum, FrustumPolicy, StreamBudget, StreamingPlanner, Viewer, VisibilityGraph,
    chunk_connectivity,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

pub const EDGE: i32 = 16;
const GRAVITY: f32 = -28.0;
const JUMP: f32 = 8.4;
const WALK: f32 = 4.6;
const FLY: f32 = 11.0;
/// Swimming speed up, and the fastest sink, in water.
const SWIM: f32 = 3.5;
const HALF_WIDTH: f32 = 0.3;
const HEIGHT: f32 = 1.8;
pub const EYE: f32 = 1.62;
pub const REACH: f32 = 6.0;
const DT: f32 = 1.0 / 60.0;

/// The world's channels.
#[derive(Clone, Copy, Debug)]
pub struct Channels {
    pub block: ChannelId<u16>,
    pub orientation: ChannelId<u8>,
    pub part: ChannelId<u32>,
    /// White block light, or its red channel with the showcase.
    pub block_light: ChannelId<u8>,
    pub sky_light: ChannelId<u8>,
    /// The showcase's extra channels (`--showcase`).
    pub showcase: Option<ShowcaseChannels>,
}

/// Channels the showcase adds.
#[derive(Clone, Copy, Debug)]
pub struct ShowcaseChannels {
    /// Green and blue block light (`block_light` holds red).
    pub green_light: ChannelId<u8>,
    pub blue_light: ChannelId<u8>,
    /// Fluid level ([`showcase::SOURCE`], [`showcase::FALLING`] or `1..=7`).
    pub level: ChannelId<u8>,
    /// Biome per 4x4x4 cells (a coarse channel).
    pub biome: ChannelId<u8>,
}

impl Channels {
    /// The block light channels: one white channel, or red, green and blue.
    pub fn block_lights(&self) -> Vec<ChannelId<u8>> {
        match self.showcase {
            Some(s) => vec![self.block_light, s.green_light, s.blue_light],
            None => vec![self.block_light],
        }
    }
    pub fn blocks(&self) -> BlockChannels {
        BlockChannels {
            block: self.block,
            orientation: self.orientation,
            part: self.part,
        }
    }
}

/// Block and sky light rules: opaque blocks stop light, leaves dim it, sky
/// light falls straight down without loss.
struct LightRules {
    block: ChannelId<u16>,
    content: Arc<Content>,
    sky: bool,
    /// The top of the world (exclusive).
    top: i32,
    /// Block light colour channel (0 red, 1 green, 2 blue), or `None` for
    /// white light (and sky light).
    colour: Option<usize>,
}

impl LightRules {
    /// Light `block` gives off in this rule's channel.
    fn emission_of(&self, block: u16) -> u8 {
        let b = usize::from(block);
        match self.colour {
            Some(c) => self.content.light_colour.get(b).map_or(0, |l| l[c]),
            None => self.content.emission.get(b).copied().unwrap_or(0),
        }
    }
}

impl PropagationRules<Cube16> for LightRules {
    fn cost(
        &self,
        volume: &Volume<Cube16>,
        cursor: &mut Cursor,
        to: IVec3,
        travel: Face,
    ) -> Option<u8> {
        if to.y < 0 || to.y >= self.top {
            return None;
        }
        let b = volume.get_with(cursor, self.block, to) as usize;
        if self.content.opaque.get(b).copied().unwrap_or(false) {
            return None;
        }
        let base = if self.sky && travel == Face::NegY {
            0
        } else {
            1
        };
        let filter = match self.colour {
            Some(c) => self.content.light_filter.get(b).map_or(0, |f| f[c]),
            None => self.content.filter.get(b).copied().unwrap_or(0),
        };
        Some(base + filter)
    }
    fn emission(&self, volume: &Volume<Cube16>, cursor: &mut Cursor, at: IVec3) -> u8 {
        let b = volume.get_with(cursor, self.block, at);
        if self.sky {
            let open = !self
                .content
                .opaque
                .get(b as usize)
                .copied()
                .unwrap_or(false);
            if at.y == self.top - 1 && open { 15 } else { 0 }
        } else {
            self.emission_of(b)
        }
    }
}

/// One tick of player intent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Input {
    pub forward: f32,
    pub strafe: f32,
    /// Look delta in radians (yaw, pitch).
    pub look: [f32; 2],
    pub jump: bool,
    pub descend: bool,
    pub place: bool,
    pub remove: bool,
    pub slot: Option<usize>,
    pub cycle: i32,
    pub toggle_fly: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Player {
    /// Feet position (centre of the bottom face).
    pub position: Vec3,
    pub velocity: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    pub flying: bool,
}

impl Player {
    pub fn eye(&self) -> Vec3 {
        self.position + Vec3::Y * EYE
    }
    pub fn forward(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        Vec3::new(sy * cp, sp, -cy * cp)
    }
    fn bounds(&self, at: Vec3) -> (Vec3, Vec3) {
        (
            at - Vec3::new(HALF_WIDTH, 0.0, HALF_WIDTH),
            at + Vec3::new(HALF_WIDTH, HEIGHT, HALF_WIDTH),
        )
    }
}

/// Counters for the HUD, logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorldStats {
    pub columns: usize,
    pub chunks: usize,
    pub meshed: usize,
    pub pending_meshes: usize,
    pub meshes_built: u64,
    pub quads: usize,
    pub placed: u64,
    pub removed: u64,
    pub light_changes: u64,
    pub visible: usize,
}

/// Main-thread time spent in each world stage since the world was made
/// (milliseconds). Stress runs print it to show where streaming time goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WorldTimings {
    /// Generating new columns (parallel on the job pool; wall time).
    pub generate_ms: f64,
    /// Seeding and flooding light into new columns and edits.
    pub light_ms: f64,
    /// Connectivity masks and padded snapshots for mesh jobs.
    pub mesh_prepare_ms: f64,
    /// Waiting for mesh jobs (synchronous meshing only).
    pub mesh_wait_ms: f64,
    /// Unloading columns that left the view.
    pub unload_ms: f64,
}

/// Geometry changes for a renderer to apply.
#[derive(Default)]
pub struct MeshUpdates {
    pub upload: Vec<(IVec3, MeshBuffers)>,
    pub remove: Vec<IVec3>,
}

struct MeshJob {
    blocks: Snapshot<u16>,
    block_light: Snapshot<u8>,
    sky_light: Snapshot<u8>,
    showcase: Option<ShowcaseJob>,
}

/// The showcase's extra snapshots for a mesh job.
struct ShowcaseJob {
    green_light: Snapshot<u8>,
    blue_light: Snapshot<u8>,
    level: Snapshot<u8>,
    biome: Snapshot<u8>,
}

pub struct BlockWorld {
    pub volume: Volume<Cube16>,
    pub ch: Channels,
    pub content: Arc<Content>,
    pub terrain: Terrain,
    pub player: Player,
    pub selected: usize,
    pub target: Option<RayHit>,
    pub view_radius: i32,
    pub stats: WorldStats,
    pub timings: WorldTimings,
    /// Wait for every generation and meshing job each tick (deterministic
    /// headless runs).
    pub sync_meshing: bool,
    /// Build chunk meshes (false on a server, which never draws: it skips
    /// the work and keeps no geometry).
    pub meshing: bool,
    sky_rules: LightRules,
    /// Block light channels and their rules (white, or red, green, blue).
    block_lights: Vec<(ChannelId<u8>, LightRules)>,
    propagator: Propagator,
    /// Fluid cells to update at the next flow step (showcase).
    fluid_queue: BTreeSet<(i32, i32, i32)>,
    /// The showcase garden has been built.
    garden: bool,
    planner: StreamingPlanner,
    columns: BTreeSet<(i32, i32)>,
    /// Columns generating in the background, in request order.
    loading: Vec<LoadingColumn>,
    generation: GenerationQueue<Cube16>,
    dirty: BTreeSet<(i32, i32, i32)>,
    visibility: VisibilityGraph,
    connectivity_scratch: Vec<u32>,
    remesh: RemeshQueue<(i32, i32, i32), MeshBuffers>,
    revision: u64,
    meshed: BTreeMap<(i32, i32, i32), usize>,
    pool: JobPool,
    updates: MeshUpdates,
    tick: u64,
}

/// Whether light at `level` entering `to` along `travel` would raise it.
#[allow(clippy::too_many_arguments)]
fn raises(
    volume: &Volume<Cube16>,
    rules: &LightRules,
    cursor: &mut Cursor,
    rules_cursor: &mut Cursor,
    channel: ChannelId<u8>,
    to: IVec3,
    travel: Face,
    level: u8,
) -> bool {
    rules
        .cost_from(volume, rules_cursor, to, travel, level)
        .is_some_and(|cost| level.saturating_sub(cost) > volume.get_with(cursor, channel, to))
}

/// Main-thread time a tick may spend inserting and lighting streamed
/// columns (one column always goes through).
pub const LOAD_BUDGET: std::time::Duration = std::time::Duration::from_millis(3);

/// A column whose chunks are generating in the background.
struct LoadingColumn {
    column: (i32, i32),
    /// Chunks requested (edited chunks kept from an earlier visit are not).
    needed: usize,
    chunks: Vec<(IVec3, quasar_voxel::Chunk<Cube16>)>,
}

fn key(c: IVec3) -> (i32, i32, i32) {
    (c.x, c.y, c.z)
}

impl BlockWorld {
    /// `workers` meshing/generation threads (0 = available parallelism).
    pub fn new(seed: u64, view_radius: i32, workers: usize) -> Self {
        Self::with_content(Content::new(), seed, view_radius, workers)
    }

    /// A world meshed with `content` (for example [`Content::sculpted`]).
    pub fn with_content(content: Content, seed: u64, view_radius: i32, workers: usize) -> Self {
        Self::with_shape(content, Shape::classic(), seed, view_radius, workers)
    }

    /// A world of `shape` (for example [`Shape::tall`], the MattMC-sized
    /// world) meshed with `content`.
    pub fn with_shape(
        content: Content,
        shape: Shape,
        seed: u64,
        view_radius: i32,
        workers: usize,
    ) -> Self {
        let content = Arc::new(content);
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, AIR);
        let orientation = schema.channel("orientation", StorageKind::Paletted, 0u8);
        let part = schema.channel("part", StorageKind::Sparse, 0u32);
        let block_light = schema.derived_channel("block_light", StorageKind::Nibble, 0u8);
        let sky_light = schema.derived_channel("sky_light", StorageKind::Nibble, 0u8);
        let showcase_channels = content.showcase.then(|| ShowcaseChannels {
            green_light: schema.derived_channel("green_light", StorageKind::Nibble, 0u8),
            blue_light: schema.derived_channel("blue_light", StorageKind::Nibble, 0u8),
            level: schema.channel("level", StorageKind::Nibble, 0u8),
            biome: schema.coarse_channel("biome", StorageKind::Paletted, 0u8, 2),
        });
        let ch = Channels {
            block,
            orientation,
            part,
            block_light,
            sky_light,
            showcase: showcase_channels,
        };
        let terrain = Terrain {
            seed,
            block,
            blocks: content.blocks,
            shape,
            showcase: showcase_channels.map(|s| ShowcaseTerrain {
                level: s.level,
                biome: s.biome,
            }),
        };
        let volume = Volume::new(schema).with_source(Arc::new(terrain.clone()));
        let spawn_height = terrain.height(8, 8) + 1;
        let pool = if workers == 0 {
            JobPool::new(JobPoolConfig::default())
        } else {
            JobPool::new(JobPoolConfig::new(workers, 4096))
        }
        .expect("job pool");
        Self {
            volume,
            ch,
            sky_rules: LightRules {
                block,
                content: content.clone(),
                sky: true,
                top: shape.top(),
                colour: None,
            },
            block_lights: ch
                .block_lights()
                .into_iter()
                .enumerate()
                .map(|(i, channel)| {
                    let rules = LightRules {
                        block,
                        content: content.clone(),
                        sky: false,
                        top: shape.top(),
                        colour: ch.showcase.map(|_| i),
                    };
                    (channel, rules)
                })
                .collect(),
            fluid_queue: BTreeSet::new(),
            garden: false,
            content,
            terrain,
            player: Player {
                position: Vec3::new(8.5, spawn_height as f32, 8.5),
                velocity: Vec3::ZERO,
                yaw: 0.6,
                pitch: -0.25,
                on_ground: false,
                flying: false,
            },
            selected: 0,
            target: None,
            view_radius,
            stats: WorldStats::default(),
            timings: WorldTimings::default(),
            sync_meshing: false,
            meshing: true,
            propagator: Propagator::new(QueueDiscipline::BucketFifo),
            planner: StreamingPlanner::new(StreamBudget {
                max_loads: 4,
                max_unloads: 32,
            }),
            columns: BTreeSet::new(),
            loading: Vec::new(),
            generation: GenerationQueue::new(),
            dirty: BTreeSet::new(),
            visibility: VisibilityGraph::new(),
            connectivity_scratch: Vec::new(),
            remesh: RemeshQueue::new(),
            revision: 0,
            meshed: BTreeMap::new(),
            pool,
            updates: MeshUpdates::default(),
            tick: 0,
        }
    }

    /// World height in chunks.
    pub fn height_chunks(&self) -> i32 {
        self.terrain.shape.height_chunks
    }

    /// The top of the world (exclusive).
    pub fn top(&self) -> i32 {
        self.terrain.shape.top()
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }
    pub fn selected_block(&self) -> u16 {
        self.content.hotbar[self.selected]
    }

    /// Advances one fixed step.
    pub fn update(&mut self, input: Input) {
        self.tick += 1;
        if let Some(slot) = input.slot
            && slot < self.content.hotbar.len()
        {
            self.selected = slot;
        }
        if input.cycle != 0 {
            let n = self.content.hotbar.len() as i32;
            self.selected = (self.selected as i32 + input.cycle).rem_euclid(n) as usize;
        }
        if input.toggle_fly {
            self.player.flying = !self.player.flying;
            self.player.velocity = Vec3::ZERO;
        }
        self.move_player(input);
        self.target = self.raycast();
        if input.remove {
            self.remove_target();
        } else if input.place {
            self.place_target();
        }
        self.stream();
        if self.ch.showcase.is_some() {
            self.update_showcase();
        }
        self.schedule_meshing();
        self.collect_meshes();
    }

    /// Builds the showcase garden once its ground is loaded, and lets water
    /// flow every [`showcase::FLOW_INTERVAL`] ticks.
    fn update_showcase(&mut self) {
        if !self.garden {
            let p = self.player.position.floor().as_ivec3();
            let (cx, cz) = (p.x.div_euclid(EDGE), p.z.div_euclid(EDGE));
            let loaded = (-2..=2).all(|dz| (-2..=2).all(|dx| self.has_column(cx + dx, cz + dz)));
            if loaded {
                self.garden = true;
                showcase::build_garden(self);
            }
        }
        if self.tick.is_multiple_of(showcase::FLOW_INTERVAL) {
            self.flow_fluids();
        }
    }

    /// Whether water can flow into a cell holding `block`.
    fn floodable(&self, block: u16) -> bool {
        block == AIR || self.content.plant[usize::from(block)]
    }

    /// The fluid level a cell should hold: sources stay, water above makes a
    /// falling column, and otherwise the best neighbour that rests on solid
    /// ground (or on a source) spreads one level lower.
    fn fluid_target(&self, cell: IVec3, level: ChannelId<u8>) -> u8 {
        let water = self.content.blocks.water;
        let block = self.volume.get(self.ch.block, cell);
        if block == water && self.volume.get(level, cell) == SOURCE {
            return SOURCE;
        }
        if block != water && !self.floodable(block) {
            return 0;
        }
        if self.volume.get(self.ch.block, cell + IVec3::Y) == water {
            return FALLING;
        }
        let mut best = 0;
        for d in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z] {
            let n = cell + d;
            if self.volume.get(self.ch.block, n) != water {
                continue;
            }
            let below = n - IVec3::Y;
            let under = self.volume.get(self.ch.block, below);
            let rests = if under == water {
                self.volume.get(level, below) == SOURCE
            } else {
                !self.floodable(under)
            };
            if rests {
                let l = self.volume.get(level, n);
                best = best.max(if l >= FALLING { 7 } else { l.saturating_sub(1) });
            }
        }
        best
    }

    /// One flow step over the queued fluid cells (at most 512).
    fn flow_fluids(&mut self) {
        let Some(level) = self.ch.showcase.map(|s| s.level) else {
            return;
        };
        let water = self.content.blocks.water;
        let mut batch = EditBatch::new();
        let mut changed = 0;
        for _ in 0..512 {
            let Some(c) = self.fluid_queue.pop_first() else {
                break;
            };
            let cell = IVec3::new(c.0, c.1, c.2);
            let loaded = (0..self.top()).contains(&cell.y)
                && self.has_column(cell.x.div_euclid(EDGE), cell.z.div_euclid(EDGE));
            if !loaded {
                continue;
            }
            let target = self.fluid_target(cell, level);
            let block = self.volume.get(self.ch.block, cell);
            let current = if block == water {
                self.volume.get(level, cell)
            } else {
                0
            };
            if target == current {
                continue;
            }
            changed += 1;
            batch.set(self.ch.block, cell, if target == 0 { AIR } else { water });
            batch.set(self.ch.orientation, cell, 0u8);
            batch.set(self.ch.part, cell, 0u32);
            batch.set(level, cell, target);
        }
        if changed > 0 {
            self.apply(&batch);
        }
    }

    /// Queues `cell` and its neighbours for the next flow step.
    fn wake_fluids(&mut self, cell: IVec3) {
        for d in [
            IVec3::ZERO,
            IVec3::X,
            IVec3::NEG_X,
            IVec3::Y,
            IVec3::NEG_Y,
            IVec3::Z,
            IVec3::NEG_Z,
        ] {
            self.fluid_queue.insert(key(cell + d));
        }
    }

    fn solid_height(&self, cell: IVec3) -> f32 {
        let b = self.volume.get(self.ch.block, cell) as usize;
        self.content.collision.get(b).copied().unwrap_or(0.0)
    }

    fn collides(&self, min: Vec3, max: Vec3) -> bool {
        let lo = min.floor().as_ivec3();
        let hi = (max - Vec3::splat(1e-4)).floor().as_ivec3();
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let cell = IVec3::new(x, y, z);
                    // Unloaded columns are solid so the player never falls out.
                    if !self
                        .columns
                        .contains(&(x.div_euclid(EDGE), z.div_euclid(EDGE)))
                        && (0..self.top()).contains(&y)
                    {
                        return true;
                    }
                    let h = self.solid_height(cell);
                    if h > 0.0 && min.y < y as f32 + h && max.y > y as f32 {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn move_player(&mut self, input: Input) {
        // Water slows falls, and jumping swims up.
        let waist = (self.player.position + Vec3::Y * 0.4).floor().as_ivec3();
        let wet = (0..self.top()).contains(&waist.y)
            && self.content.fluid[usize::from(self.volume.get(self.ch.block, waist))];
        let p = &mut self.player;
        p.yaw += input.look[0];
        p.pitch = (p.pitch + input.look[1]).clamp(-1.55, 1.55);
        let (sy, cy) = p.yaw.sin_cos();
        let forward = Vec3::new(sy, 0.0, -cy);
        let right = Vec3::new(cy, 0.0, sy);
        let wish = (forward * input.forward + right * input.strafe).clamp_length_max(1.0);
        if p.flying {
            let vertical = f32::from(input.jump) - f32::from(input.descend);
            p.velocity = wish * FLY + Vec3::Y * vertical * FLY;
        } else {
            p.velocity.x = wish.x * WALK;
            p.velocity.z = wish.z * WALK;
            p.velocity.y = (p.velocity.y + GRAVITY * DT).max(-50.0);
            if input.jump && p.on_ground {
                p.velocity.y = JUMP;
            }
            if wet {
                p.velocity.y = if input.jump {
                    SWIM
                } else {
                    p.velocity.y.max(-SWIM)
                };
            }
        }
        let mut position = self.player.position;
        let mut velocity = self.player.velocity;
        let mut on_ground = false;
        for axis in [1usize, 0, 2] {
            let mut next = position;
            next[axis] += velocity[axis] * DT;
            let (min, max) = self.player.bounds(next);
            if self.collides(min, max) {
                // Step up onto half blocks while walking.
                if axis != 1 && self.player.on_ground && !self.player.flying {
                    let stepped = next + Vec3::Y * 0.51;
                    let (smin, smax) = self.player.bounds(stepped);
                    if !self.collides(smin, smax) {
                        position = stepped;
                        continue;
                    }
                }
                if axis == 1 && velocity.y < 0.0 {
                    on_ground = true;
                }
                velocity[axis] = 0.0;
            } else {
                position = next;
            }
        }
        let p = &mut self.player;
        p.position = position;
        p.velocity = velocity;
        p.on_ground = on_ground;
    }

    fn raycast(&self) -> Option<RayHit> {
        let p = &self.player;
        self.volume.raycast(
            self.ch.block,
            p.eye(),
            p.forward(),
            REACH,
            TieBreak::default(),
            |_, b| b != AIR && !self.content.fluid[usize::from(b)],
        )
    }

    fn place_target(&mut self) {
        let Some(hit) = self.target else {
            return;
        };
        let cell = hit.adjacent();
        if !(0..self.top()).contains(&cell.y) {
            return;
        }
        let id = self.selected_block();
        let (min, max) = self.player.bounds(self.player.position);
        let h = self.content.collision[id as usize];
        let c = cell.as_vec3();
        let overlaps_player = h > 0.0
            && min.x < c.x + 1.0
            && max.x > c.x
            && min.z < c.z + 1.0
            && max.z > c.z
            && min.y < c.y + h
            && max.y > c.y;
        if overlaps_player {
            return;
        }
        let mut batch = EditBatch::new();
        if self
            .content
            .catalog
            .place(
                &mut batch,
                &self.volume,
                self.ch.blocks(),
                id,
                Orientation::IDENTITY,
                cell,
            )
            .is_ok()
        {
            if let Some(showcase) = self.ch.showcase {
                // A placed fluid is a source; anything else holds none.
                let level = if self.content.fluid[usize::from(id)] {
                    SOURCE
                } else {
                    0
                };
                batch.set(showcase.level, cell, level);
            }
            self.apply(&batch);
            self.stats.placed += 1;
        }
    }

    fn remove_target(&mut self) {
        let Some(hit) = self.target else {
            return;
        };
        let mut batch = EditBatch::new();
        if self
            .content
            .catalog
            .remove(&mut batch, &self.volume, self.ch.blocks(), hit.voxel)
            .is_some()
        {
            self.apply(&batch);
            self.stats.removed += 1;
        }
    }

    /// Stamps a structure (for example one made with the editor's voxel
    /// tools) with its origin at `origin`, replacing what is there. Block
    /// names resolve through the loaded content; returns the cells set.
    pub fn stamp(
        &mut self,
        structure: &quasar_voxel_world::structure::Structure,
        origin: IVec3,
    ) -> Result<usize, String> {
        let mut batch = EditBatch::new();
        for (cell, name) in structure.cells() {
            let id = self
                .content
                .catalog
                .find(name)
                .filter(|&id| id != 0)
                .ok_or_else(|| format!("structure '{}': unknown block '{name}'", structure.name))?;
            let at = origin + IVec3::from(cell);
            batch.set(self.ch.block, at, id);
            batch.set(self.ch.orientation, at, 0u8);
            batch.set(self.ch.part, at, 0u32);
        }
        self.apply(&batch);
        Ok(structure.len())
    }

    /// Applies an edit and relights the changed cells.
    pub fn apply(&mut self, batch: &EditBatch) {
        let result = self.volume.apply(batch, EditOptions::default());
        let mut cells: Vec<IVec3> = result
            .changes
            .iter()
            .filter(|c| c.channel as usize == self.ch.block.index())
            .map(|c| c.voxel)
            .collect();
        cells.dedup();
        let sky =
            self.propagator
                .update(&mut self.volume, self.ch.sky_light, &cells, &self.sky_rules);
        self.stats.light_changes += sky.changed as u64;
        let mut dirty = sky.dirty;
        for (channel, rules) in &self.block_lights {
            let block = self
                .propagator
                .update(&mut self.volume, *channel, &cells, rules);
            self.stats.light_changes += block.changed as u64;
            dirty.extend(block.dirty);
        }
        for c in result.dirty.iter().chain(&dirty) {
            self.dirty.insert(key(*c));
        }
        if let Some(showcase) = self.ch.showcase {
            // Block and fluid level changes wake the water around them.
            let woken: Vec<IVec3> = result
                .changes
                .iter()
                .filter(|c| c.channel as usize == showcase.level.index())
                .map(|c| c.voxel)
                .chain(cells)
                .collect();
            for cell in woken {
                self.wake_fluids(cell);
            }
        }
    }

    fn stream(&mut self) {
        let blocking = self.sync_meshing;
        self.stream_with(blocking);
    }

    /// Plans column loads and unloads. Blocking streaming generates the
    /// planned columns and lights them before returning (deterministic
    /// runs, settling). Otherwise generation runs in the background and
    /// finished columns are lit within [`LOAD_BUDGET`] per tick, so a fast
    /// player in a tall world never stalls a frame on terrain.
    fn stream_with(&mut self, blocking: bool) {
        if blocking && !self.loading.is_empty() {
            // Finish background work first (a settle after async ticks).
            self.integrate_columns(true);
        }
        let viewer = Viewer {
            position: self.player.position,
            forward: Some(self.player.forward()),
            radius: self.view_radius,
            vertical: Some((0, 0)),
            keep_margin: 1,
        };
        let loaded: Vec<IVec3> = self
            .columns
            .iter()
            .chain(self.loading.iter().map(|l| &l.column))
            .map(|&(x, z)| IVec3::new(x, 0, z))
            .collect();
        let plan = self.planner.plan(EDGE as usize, &[viewer], &loaded);
        if !plan.unload.is_empty() {
            let started = Instant::now();
            for column in &plan.unload {
                let col = (column.x, column.z);
                if let Some(at) = self.loading.iter().position(|l| l.column == col) {
                    self.loading.remove(at);
                    for y in 0..self.height_chunks() {
                        self.generation.cancel(IVec3::new(col.0, y, col.1));
                    }
                    continue;
                }
                self.columns.remove(&col);
                for y in 0..self.height_chunks() {
                    let c = IVec3::new(column.x, y, column.z);
                    self.visibility.remove(c);
                    self.remesh.forget(key(c));
                    self.dirty.remove(&key(c));
                    if self.meshed.remove(&key(c)).is_some() {
                        self.updates.remove.push(c);
                    }
                }
            }
            // Edited chunks stay resident (the example keeps edits in memory).
            let height = self.height_chunks();
            self.volume.evict_generated_at(
                plan.unload
                    .iter()
                    .flat_map(|c| (0..height).map(move |y| IVec3::new(c.x, y, c.z))),
            );
            self.timings.unload_ms += started.elapsed().as_secs_f64() * 1e3;
        }
        if blocking {
            if plan.load.is_empty() {
                return;
            }
            let coords: Vec<IVec3> = plan
                .load
                .iter()
                .flat_map(|c| (0..self.height_chunks()).map(move |y| IVec3::new(c.x, y, c.z)))
                .collect();
            let started = Instant::now();
            self.volume
                .ensure_chunks_parallel(&self.pool, &coords)
                .expect("chunk generation");
            let generated = Instant::now();
            self.timings.generate_ms += (generated - started).as_secs_f64() * 1e3;
            for column in &plan.load {
                self.load_column(column.x, column.z);
            }
            self.timings.light_ms += generated.elapsed().as_secs_f64() * 1e3;
            return;
        }
        let started = Instant::now();
        let queued = self.loading.len() as i32;
        let height = self.height_chunks() as usize;
        for (n, column) in plan.load.iter().enumerate() {
            // A full job queue (a slow machine, a fast flight) leaves the
            // rest of the plan for a later tick: it isn't loading yet.
            let jobs = self.pool.metrics();
            if jobs.outstanding + height > jobs.max_outstanding {
                break;
            }
            let mut needed = 0;
            for y in 0..self.height_chunks() {
                // Planner order is nearest (and ahead) first.
                let priority = -(queued + n as i32);
                needed += usize::from(
                    self.generation
                        .request(
                            &self.pool,
                            &self.volume,
                            IVec3::new(column.x, y, column.z),
                            priority,
                        )
                        .expect("chunk generation"),
                );
            }
            self.loading.push(LoadingColumn {
                column: (column.x, column.z),
                needed,
                chunks: Vec::with_capacity(needed),
            });
        }
        for (c, chunk) in self.generation.poll() {
            if let Some(l) = self.loading.iter_mut().find(|l| l.column == (c.x, c.z)) {
                l.chunks.push((c, chunk));
            }
        }
        self.timings.generate_ms += started.elapsed().as_secs_f64() * 1e3;
        self.integrate_columns(false);
    }

    /// Inserts and lights generated columns in request order: all of them
    /// when `wait`, otherwise the finished ones within [`LOAD_BUDGET`] (at
    /// least one per call).
    fn integrate_columns(&mut self, wait: bool) {
        if wait {
            let started = Instant::now();
            for (c, chunk) in self.generation.wait_all().expect("chunk generation") {
                if let Some(l) = self.loading.iter_mut().find(|l| l.column == (c.x, c.z)) {
                    l.chunks.push((c, chunk));
                }
            }
            self.timings.generate_ms += started.elapsed().as_secs_f64() * 1e3;
        }
        let started = Instant::now();
        while let Some(front) = self.loading.first() {
            if front.chunks.len() < front.needed
                || (!wait && started.elapsed() >= LOAD_BUDGET && front.needed > 0)
            {
                break;
            }
            let column = self.loading.remove(0);
            for (c, chunk) in column.chunks {
                self.volume.insert_chunk(c, chunk);
            }
            self.load_column(column.column.0, column.column.1);
        }
        self.timings.light_ms += started.elapsed().as_secs_f64() * 1e3;
    }

    fn load_column(&mut self, cx: i32, cz: i32) {
        self.columns.insert((cx, cz));
        let (x0, z0) = (cx * EDGE, cz * EDGE);
        let top = self.top();
        let mut cursor = Cursor::default();
        let mut rules_cursor = Cursor::default();
        let mut sky_seeds = Vec::with_capacity(2048);
        let mut block_seeds: Vec<Vec<(IVec3, u8)>> = vec![Vec::new(); self.block_lights.len()];
        // Fast path: all-air chunks at the top of the column are fully sky
        // lit, so fill them uniformly instead of flooding cell by cell, and
        // seed only their bottom face and the side cells that can light a
        // loaded neighbour (the same final light).
        let mut open_from = self.height_chunks();
        for y in (0..self.height_chunks()).rev() {
            let c = IVec3::new(cx, y, cz);
            let block = self.ch.block;
            let Some(chunk) = self.volume.chunk_mut(c) else {
                break;
            };
            if chunk.storage(block).uniform() != Some(AIR) {
                break;
            }
            chunk.fill(self.ch.sky_light, 15);
            open_from = y;
        }
        if open_from == self.height_chunks() {
            for z in z0..z0 + EDGE {
                for x in x0..x0 + EDGE {
                    sky_seeds.push((IVec3::new(x, top - 1, z), 15));
                }
            }
        } else {
            let bottom = open_from * EDGE;
            for z in z0..z0 + EDGE {
                for x in x0..x0 + EDGE {
                    sky_seeds.push((IVec3::new(x, bottom, z), 15));
                }
            }
            // A side seed matters only where the cell across the face is
            // loaded and would be raised. Most of the open sky borders open
            // sky that is already 15, so this skips nearly all of them in
            // tall worlds.
            for (face, dx, dz) in [
                (Face::NegX, -1, 0),
                (Face::PosX, 1, 0),
                (Face::NegZ, 0, -1),
                (Face::PosZ, 0, 1),
            ] {
                if !self.columns.contains(&(cx + dx, cz + dz)) {
                    continue;
                }
                for y in bottom..top {
                    for i in 0..EDGE {
                        let p = match face {
                            Face::NegX => IVec3::new(x0, y, z0 + i),
                            Face::PosX => IVec3::new(x0 + EDGE - 1, y, z0 + i),
                            Face::NegZ => IVec3::new(x0 + i, y, z0),
                            _ => IVec3::new(x0 + i, y, z0 + EDGE - 1),
                        };
                        let q = p + face.normal();
                        if raises(
                            &self.volume,
                            &self.sky_rules,
                            &mut cursor,
                            &mut rules_cursor,
                            self.ch.sky_light,
                            q,
                            face,
                            15,
                        ) {
                            sky_seeds.push((p, 15));
                        }
                    }
                }
            }
        }
        // Edited chunks kept from an earlier visit re-seed their emitters.
        for y in 0..self.height_chunks() {
            let c = IVec3::new(cx, y, cz);
            if self.volume.chunk(c).is_some_and(|chunk| chunk.is_edited()) {
                for i in 0..4096 {
                    let p = c * EDGE + <Cube16 as quasar_voxel::ChunkLayout>::local(i).as_ivec3();
                    let b = self.volume.get_with(&mut cursor, self.ch.block, p);
                    for ((_, rules), seeds) in self.block_lights.iter().zip(&mut block_seeds) {
                        let e = rules.emission_of(b);
                        if e > 0 {
                            seeds.push((p, e));
                        }
                    }
                }
            }
        }
        let mut changed = 0;
        let mut dirty = Vec::new();
        // `light`: `None` for sky light, else an index into `block_lights`.
        let mut add = |world: &mut Self, light: Option<usize>, seeds: &[(IVec3, u8)]| {
            if seeds.is_empty() {
                return;
            }
            let (channel, rules) = match light {
                None => (world.ch.sky_light, &world.sky_rules),
                Some(i) => (world.block_lights[i].0, &world.block_lights[i].1),
            };
            let stats = world
                .propagator
                .add(&mut world.volume, channel, seeds, rules);
            changed += stats.changed;
            dirty.extend(stats.dirty);
        };
        add(self, None, &sky_seeds);
        for (i, seeds) in block_seeds.iter().enumerate() {
            add(self, Some(i), seeds);
        }
        // Existing light in loaded neighbours floods into the new column,
        // after the column's own light so only border cells that can still
        // raise a cell across the face are seeded.
        sky_seeds.clear();
        block_seeds.iter_mut().for_each(Vec::clear);
        for (face, dx, dz) in [
            (Face::PosX, -1, 0),
            (Face::NegX, 1, 0),
            (Face::PosZ, 0, -1),
            (Face::NegZ, 0, 1),
        ] {
            if !self.columns.contains(&(cx + dx, cz + dz)) {
                continue;
            }
            for y in 0..top {
                for i in 0..EDGE {
                    // `q` is in the new column, `p` across the face from it.
                    let q = match face {
                        Face::PosX => IVec3::new(x0, y, z0 + i),
                        Face::NegX => IVec3::new(x0 + EDGE - 1, y, z0 + i),
                        Face::PosZ => IVec3::new(x0 + i, y, z0),
                        _ => IVec3::new(x0 + i, y, z0 + EDGE - 1),
                    };
                    let p = q - face.normal();
                    let block_channels = self
                        .block_lights
                        .iter()
                        .zip(&mut block_seeds)
                        .map(|((channel, rules), seeds)| (*channel, rules, seeds));
                    for (channel, rules, seeds) in
                        std::iter::once((self.ch.sky_light, &self.sky_rules, &mut sky_seeds))
                            .chain(block_channels)
                    {
                        let level = self.volume.get_with(&mut cursor, channel, p);
                        if level > 1
                            && raises(
                                &self.volume,
                                rules,
                                &mut cursor,
                                &mut rules_cursor,
                                channel,
                                q,
                                face,
                                level,
                            )
                        {
                            seeds.push((p, level));
                        }
                    }
                }
            }
            for y in 0..self.height_chunks() {
                self.dirty.insert((cx + dx, y, cz + dz));
            }
        }
        add(self, None, &sky_seeds);
        for (i, seeds) in block_seeds.iter().enumerate() {
            add(self, Some(i), seeds);
        }
        self.stats.light_changes += changed as u64;
        for c in dirty {
            self.dirty.insert(key(c));
        }
        for y in 0..self.height_chunks() {
            self.dirty.insert((cx, y, cz));
        }
    }

    /// A chunk can be meshed once its four horizontal neighbours are loaded
    /// (so border faces and light are final).
    fn meshable(&self, c: (i32, i32, i32)) -> bool {
        (0..self.height_chunks()).contains(&c.1)
            && [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)]
                .iter()
                .all(|(dx, dz)| self.columns.contains(&(c.0 + dx, c.2 + dz)))
    }

    fn schedule_meshing(&mut self) {
        if !self.meshing {
            self.dirty.clear();
            return;
        }
        let eye = self.player.eye();
        // Many dirty chunks wait at the edge of the view for a neighbour;
        // check each column once instead of five set lookups per chunk.
        let mut drawable: FxHashMap<(i32, i32), bool> = FxHashMap::default();
        let height = self.height_chunks();
        let mut ready: Vec<(i64, (i32, i32, i32))> = self
            .dirty
            .iter()
            .copied()
            .filter(|c| {
                (0..height).contains(&c.1)
                    && *drawable
                        .entry((c.0, c.2))
                        .or_insert_with(|| self.draws_column(c.0, c.2))
            })
            .map(|c| {
                let centre = (IVec3::new(c.0, c.1, c.2).as_vec3() + 0.5) * EDGE as f32;
                ((centre - eye).length_squared() as i64, c)
            })
            .collect();
        ready.sort();
        let started = Instant::now();
        for (distance, c) in ready.into_iter().take(96) {
            self.dirty.remove(&c);
            let coord = IVec3::new(c.0, c.1, c.2);
            let opaque = &self.content.opaque;
            let connectivity = chunk_connectivity(
                &self.volume,
                self.ch.block,
                coord,
                &|b: u16| opaque.get(b as usize).copied().unwrap_or(false),
                &mut self.connectivity_scratch,
            );
            self.visibility.set(coord, connectivity);
            let empty = self
                .volume
                .chunk(coord)
                .is_none_or(|chunk| chunk.storage(self.ch.block).uniform() == Some(AIR));
            if empty {
                self.remesh.forget(c);
                if self.meshed.remove(&c).is_some() {
                    self.updates.remove.push(coord);
                }
                continue;
            }
            let mut job = MeshJob {
                blocks: Snapshot::new(),
                block_light: Snapshot::new(),
                sky_light: Snapshot::new(),
                showcase: None,
            };
            self.volume
                .snapshot(self.ch.block, coord, 1, &mut job.blocks);
            self.volume
                .snapshot(self.ch.block_light, coord, 1, &mut job.block_light);
            self.volume
                .snapshot(self.ch.sky_light, coord, 1, &mut job.sky_light);
            if let Some(ch) = self.ch.showcase {
                let mut extra = ShowcaseJob {
                    green_light: Snapshot::new(),
                    blue_light: Snapshot::new(),
                    level: Snapshot::new(),
                    biome: Snapshot::new(),
                };
                let v = &self.volume;
                v.snapshot(ch.green_light, coord, 1, &mut extra.green_light);
                v.snapshot(ch.blue_light, coord, 1, &mut extra.blue_light);
                v.snapshot(ch.level, coord, 1, &mut extra.level);
                v.snapshot(ch.biome, coord, 1, &mut extra.biome);
                job.showcase = Some(extra);
            }
            let content = self.content.clone();
            self.revision += 1;
            let priority = -(distance.min(i32::MAX as i64) as i32);
            self.remesh
                .request(&self.pool, c, self.revision, priority, move || {
                    mesh_chunk(&content, &job)
                })
                .expect("mesh job");
        }
        self.timings.mesh_prepare_ms += started.elapsed().as_secs_f64() * 1e3;
        if self.sync_meshing {
            let started = Instant::now();
            let done = self.remesh.wait_all();
            self.timings.mesh_wait_ms += started.elapsed().as_secs_f64() * 1e3;
            self.finish(done);
        }
    }

    fn collect_meshes(&mut self) {
        let done = self.remesh.poll();
        self.finish(done);
        self.stats.columns = self.columns.len();
        self.stats.chunks = self.volume.chunk_count();
        self.stats.meshed = self.meshed.len();
        self.stats.pending_meshes = self.remesh.pending();
        self.stats.quads = self.meshed.values().sum();
    }

    fn finish(&mut self, done: Vec<((i32, i32, i32), u64, MeshBuffers)>) {
        for (c, _, mesh) in done {
            self.stats.meshes_built += 1;
            let coord = IVec3::new(c.0, c.1, c.2);
            if mesh.is_empty() {
                if self.meshed.remove(&c).is_some() {
                    self.updates.remove.push(coord);
                }
            } else {
                self.meshed.insert(c, mesh.quad_count());
                self.updates.upload.push((coord, mesh));
            }
        }
    }

    /// Forgets uploaded geometry and remeshes every loaded chunk (after the
    /// renderer was recreated).
    pub fn request_full_remesh(&mut self) {
        self.meshed.clear();
        self.updates = MeshUpdates::default();
        for &(x, z) in &self.columns {
            for y in 0..self.height_chunks() {
                self.dirty.insert((x, y, z));
            }
        }
    }

    /// Takes the geometry changes since the last call.
    pub fn take_mesh_updates(&mut self) -> MeshUpdates {
        std::mem::take(&mut self.updates)
    }

    /// Blocks until every chunk around the player is generated, lit and
    /// meshed (initial load, screenshots, benchmarks).
    ///
    /// Finished meshes pile up in [`take_mesh_updates`](Self::take_mesh_updates)
    /// until something takes them. For a large view use
    /// [`settle_with`](Self::settle_with) and upload (or drop) them as they
    /// come: a 32-chunk MattMC-sized view holds about 4 GB of CPU-side quads
    /// otherwise.
    pub fn settle(&mut self) {
        self.settle_with(|_| {});
    }

    /// [`settle`](Self::settle), calling `each` after every round of
    /// meshing (for example to upload or drop the finished meshes).
    pub fn settle_with(&mut self, mut each: impl FnMut(&mut Self)) {
        for _ in 0..10_000 {
            self.stream_with(true);
            self.schedule_meshing();
            let started = Instant::now();
            let done = self.remesh.wait_all();
            self.timings.mesh_wait_ms += started.elapsed().as_secs_f64() * 1e3;
            self.finish(done);
            self.collect_meshes();
            each(self);
            let remaining = self.dirty.iter().any(|c| self.meshable(*c));
            let missing = self.planner.plan(
                EDGE as usize,
                &[Viewer {
                    position: self.player.position,
                    forward: None,
                    radius: self.view_radius,
                    vertical: Some((0, 0)),
                    keep_margin: 1,
                }],
                &self
                    .columns
                    .iter()
                    .map(|&(x, z)| IVec3::new(x, 0, z))
                    .collect::<Vec<_>>(),
            );
            if !remaining && missing.load.is_empty() && self.remesh.pending() == 0 {
                break;
            }
        }
    }

    /// Chunks visible from the camera through the connectivity graph, or
    /// `None` when the camera is outside the graph (draw everything).
    pub fn visible_chunks(
        &mut self,
        view_projection: Mat4,
        max_distance: f32,
    ) -> Option<Vec<IVec3>> {
        let eye = self.player.eye();
        let start = eye.floor().as_ivec3().div_euclid(IVec3::splat(EDGE));
        self.visibility.get(start)?;
        let frustum = ChunkFrustum::new(view_projection, EDGE as usize, eye, max_distance);
        let visible = self.visibility.traverse(
            start,
            &FrustumPolicy {
                frustum: &frustum,
                connectivity: true,
            },
        );
        self.stats.visible = visible.len();
        Some(visible)
    }

    /// Sky and block light recomputed from scratch over every loaded column
    /// (a reference for tests of incremental lighting: column loads, edits).
    #[doc(hidden)]
    pub fn reference_light(&self) -> Volume<Cube16> {
        let mut volume = self.volume.clone();
        for c in volume.chunk_coords() {
            if let Some(chunk) = volume.chunk_mut(c) {
                chunk.fill(self.ch.sky_light, 0);
                for (channel, _) in &self.block_lights {
                    chunk.fill(*channel, 0);
                }
            }
        }
        let mut sky_seeds = Vec::new();
        let mut block_seeds: Vec<Vec<(IVec3, u8)>> = vec![Vec::new(); self.block_lights.len()];
        let mut cursor = Cursor::default();
        for &(cx, cz) in &self.columns {
            for z in cz * EDGE..(cz + 1) * EDGE {
                for x in cx * EDGE..(cx + 1) * EDGE {
                    sky_seeds.push((IVec3::new(x, self.top() - 1, z), 15));
                    for y in 0..self.top() {
                        let p = IVec3::new(x, y, z);
                        let block = volume.get_with(&mut cursor, self.ch.block, p);
                        for ((_, rules), seeds) in self.block_lights.iter().zip(&mut block_seeds) {
                            let emitted = rules.emission_of(block);
                            if emitted > 0 {
                                seeds.push((p, emitted));
                            }
                        }
                    }
                }
            }
        }
        let mut propagator = Propagator::new(QueueDiscipline::BucketFifo);
        propagator.add(&mut volume, self.ch.sky_light, &sky_seeds, &self.sky_rules);
        for ((channel, rules), seeds) in self.block_lights.iter().zip(&block_seeds) {
            propagator.add(&mut volume, *channel, seeds, rules);
        }
        volume
    }

    /// Whether `cell` blocks movement (unloaded columns count as solid so
    /// nothing falls out of the world).
    pub fn is_solid(&self, cell: IVec3) -> bool {
        if !(0..self.top()).contains(&cell.y) {
            return cell.y < 0;
        }
        if !self
            .columns
            .contains(&(cell.x.div_euclid(EDGE), cell.z.div_euclid(EDGE)))
        {
            return true;
        }
        self.solid_height(cell) > 0.0
    }

    /// Loaded column coordinates.
    /// Whether chunk column `(x, z)` is loaded.
    pub fn has_column(&self, x: i32, z: i32) -> bool {
        self.columns.contains(&(x, z))
    }

    /// Whether chunk column `(x, z)` draws as chunks: it and its four
    /// horizontal neighbours are loaded, so it can be meshed.
    pub fn draws_column(&self, x: i32, z: i32) -> bool {
        [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
            .iter()
            .all(|(dx, dz)| self.columns.contains(&(x + dx, z + dz)))
    }

    pub fn columns(&self) -> Vec<(i32, i32)> {
        self.columns.iter().copied().collect()
    }

    /// Deterministic hash of the edited world, its light and the player.
    pub fn state_hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for b in bytes {
                h = (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
            }
        };
        for c in self.volume.edited_chunks() {
            eat(&c.x.to_le_bytes());
            eat(&c.y.to_le_bytes());
            eat(&c.z.to_le_bytes());
            if let Some(chunk) = self.volume.chunk(c) {
                eat(&codec::encode_chunk(self.volume.schema(), chunk, true));
            }
        }
        for v in self.player.position.to_array() {
            eat(&v.to_bits().to_le_bytes());
        }
        eat(&(self.selected as u32).to_le_bytes());
        h
    }
}

fn mesh_chunk(content: &Content, job: &MeshJob) -> MeshBuffers {
    let mut out = MeshBuffers::new();
    let bevel = |b: u16| {
        if content.sculpted {
            content.bevel.get(b as usize).copied().flatten()
        } else {
            None
        }
    };
    if content.sculpted {
        // Stone and ore: chamfered, chipped edges that follow the
        // neighbourhood; everything else keeps its classic model below.
        BevelExtractor::new(BevelOptions {
            radius: 0.1,
            seed: 0xb10c,
            ..BevelOptions::default()
        })
        .extract(
            BevelInput {
                block_light: Some(&job.block_light),
                sky_light: Some(&job.sky_light),
                ..BevelInput::new(&job.blocks, &content.opaque)
            },
            &content.catalog,
            bevel,
            &mut out,
        );
    }
    let input = |colour_light| CulledInput {
        blocks: &job.blocks,
        orientation: None,
        block_light: Some(&job.block_light),
        sky_light: Some(&job.sky_light),
        colour_light,
        opaque: &content.opaque,
    };
    let Some(extra) = &job.showcase else {
        CulledModelExtractor::default().extract(
            input(None),
            &CatalogModels {
                catalog: &content.catalog,
                library: &content.library,
            },
            &CatalogFaces(&content.catalog),
            &VertexShade::default(),
            &CatalogLayers(&content.catalog),
            |b| bevel(b).is_none(),
            &mut out,
        );
        return out;
    };
    // The showcase: coloured fine shading, plant variants, biome tints and
    // water surfaces.
    let colour = [&job.block_light, &extra.green_light, &extra.blue_light];
    CulledModelExtractor::default().extract(
        input(Some(colour)),
        &showcase::ShowcaseModels::new(content, &extra.biome),
        &CatalogFaces(&content.catalog),
        &VertexShade {
            fine: true,
            ..VertexShade::default()
        },
        &CatalogLayers(&content.catalog),
        |b| bevel(b).is_none() && !content.fluid[usize::from(b)],
        &mut out,
    );
    showcase::mesh_fluids(
        content,
        showcase::FluidSnapshots {
            blocks: &job.blocks,
            level: &extra.level,
            colour,
            sky: &job.sky_light,
        },
        &mut out,
    );
    out
}

/// Scripted input for headless runs: walks a loop, digs, builds a small
/// glass-and-lamp hut and flies.
pub fn autoplay_input(world: &BlockWorld) -> Input {
    let t = world.tick();
    let phase = t % 600;
    let mut input = Input {
        forward: 1.0,
        look: [0.004, 0.0],
        ..Input::default()
    };
    if phase < 20 {
        input.look[1] = -0.03; // look down
    }
    if (120..200).contains(&phase) {
        input.forward = 0.0;
        input.remove = phase.is_multiple_of(10);
    }
    if (200..320).contains(&phase) {
        input.forward = 0.0;
        input.look = [0.05, 0.0];
        let slot = [3, 5, 7, 4][((phase / 30) % 4) as usize];
        input.slot = Some(slot);
        input.place = phase.is_multiple_of(15);
    }
    if (320..330).contains(&phase) {
        input.look[1] = 0.03;
    }
    input.jump = phase % 90 == 45;
    if phase == 400 || phase == 500 {
        input.toggle_fly = true;
    }
    if (400..450).contains(&phase) {
        input.jump = true;
    }
    input
}

/// Stress input (`--travel`): fly straight ahead at flying speed, staying
/// 20-40 blocks above the ground, so new columns stream in every tick.
pub fn travel_input(world: &BlockWorld) -> Input {
    let p = world.player.position;
    let ground = world.terrain.height(p.x.floor() as i32, p.z.floor() as i32) as f32;
    Input {
        forward: 1.0,
        toggle_fly: !world.player.flying,
        jump: p.y < ground + 20.0,
        descend: p.y > ground + 40.0,
        look: [0.0, -world.player.pitch * 0.1],
        ..Input::default()
    }
}
