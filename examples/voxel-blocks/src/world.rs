//! The block world: column streaming, block and sky light, threaded
//! meshing, connectivity culling, the player and block edits.
use crate::content::Content;
use crate::showcase::{self, FALLING, SOURCE};
use crate::terrain::{Shape, ShowcaseTerrain, Terrain};
use quasar_math::{IVec3, Mat4, Vec3};
use quasar_voxel::{
    AIR, BlockChannels, ChannelId, EditBatch, Orientation, RayHit, StorageKind, TieBreak, codec,
};
use quasar_voxel_mesh::{
    BevelExtractor, BevelInput, BevelOptions, CatalogFaces, CatalogLayers, CatalogModels,
    CulledInput, CulledModelExtractor, MeshBuffers, VertexShade,
};
use quasar_voxel_view::{ChunkFrustum, FrustumPolicy, Viewer, VisibilityGraph};
use quasar_voxel_world::light::LightKind;
use quasar_voxel_world::live::{
    BlockSet, Fall, MeshInput, MeshReader, MeshUpdate, VoxelLight, VoxelMesher, VoxelSetup, Voxels,
    VoxelsConfig,
};
use std::collections::BTreeSet;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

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

/// The light rules: opaque blocks stop light, leaves dim it, and sky light
/// falls straight down without loss.
struct Lighting(Arc<Content>);

impl VoxelLight for Lighting {
    fn cost(&self, block: u16, light: LightKind, fall: Fall) -> Option<u8> {
        let b = usize::from(block);
        if self.0.opaque.get(b).copied().unwrap_or(false) {
            return None;
        }
        let filter = match light {
            LightKind::Block(c) if self.0.showcase => {
                self.0.light_filter.get(b).map_or(0, |f| f[c])
            }
            _ => self.0.filter.get(b).copied().unwrap_or(0),
        };
        Some(u8::from(fall == Fall::No) + filter)
    }

    fn emission(&self, block: u16, channel: usize) -> u8 {
        let b = usize::from(block);
        if self.0.showcase {
            self.0.light_colour.get(b).map_or(0, |l| l[channel])
        } else {
            self.0.emission.get(b).copied().unwrap_or(0)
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

/// Geometry changes for a renderer to apply.
#[derive(Default)]
pub struct MeshUpdates {
    pub upload: Vec<(IVec3, Arc<MeshBuffers>)>,
    pub remove: Vec<IVec3>,
}

/// This game's look: bevelled stone, water, plants and biome colours on top
/// of the usual models.
struct Mesher {
    content: Arc<Content>,
    showcase: Option<ShowcaseChannels>,
}

/// The game around a block world: the engine's [`Voxels`] load, light and
/// mesh the blocks; the player and the water are the game's own.
pub struct BlockWorld {
    voxels: Voxels,
    pub ch: Channels,
    pub content: Arc<Content>,
    pub terrain: Terrain,
    pub player: Player,
    pub selected: usize,
    pub target: Option<RayHit>,
    pub view_radius: i32,
    pub stats: WorldStats,
    /// Fluid cells to update at the next flow step (showcase).
    fluid_queue: BTreeSet<(i32, i32, i32)>,
    /// The showcase garden has been built.
    garden: bool,
    visibility: VisibilityGraph,
    /// Takes the finished geometry. A server, which never draws, has none.
    reader: Option<MeshReader>,
    updates: MeshUpdates,
    tick: u64,
}

impl Deref for BlockWorld {
    type Target = Voxels;
    fn deref(&self) -> &Voxels {
        &self.voxels
    }
}

impl DerefMut for BlockWorld {
    fn deref_mut(&mut self) -> &mut Voxels {
        &mut self.voxels
    }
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
        let (setup, ch, terrain) = setup(&content, shape, seed);
        let mut voxels = Voxels::new(
            setup,
            VoxelsConfig {
                bottom: 0,
                height: shape.top() as u32,
                workers,
                ..VoxelsConfig::default()
            },
        );
        let reader = Some(voxels.feed().subscribe());
        let spawn_height = terrain.height(8, 8) + 1;
        let player = Player {
            position: Vec3::new(8.5, spawn_height as f32, 8.5),
            velocity: Vec3::ZERO,
            yaw: 0.6,
            pitch: -0.25,
            on_ground: false,
            flying: false,
        };
        voxels.set_viewers(&[viewer(&player, view_radius)]);
        Self {
            voxels,
            ch,
            content,
            terrain,
            player,
            selected: 0,
            target: None,
            view_radius,
            stats: WorldStats::default(),
            fluid_queue: BTreeSet::new(),
            garden: false,
            visibility: VisibilityGraph::new(),
            reader,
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
        self.look_around();
        self.voxels.load();
        if self.ch.showcase.is_some() {
            self.update_showcase();
        }
        let eye = self.player.eye();
        self.voxels.mesh(eye);
        self.count();
    }

    fn look_around(&mut self) {
        let viewer = viewer(&self.player, self.view_radius);
        self.voxels.set_viewers(&[viewer]);
    }

    fn count(&mut self) {
        let now = self.voxels.stats();
        self.stats = WorldStats {
            columns: now.columns,
            chunks: now.chunks,
            meshed: now.meshed,
            pending_meshes: now.pending_meshes,
            meshes_built: now.meshes_built,
            quads: now.quads,
            light_changes: now.light_changes,
            ..self.stats
        };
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
        let block = self.voxels.volume().get(self.ch.block, cell);
        if block == water && self.voxels.volume().get(level, cell) == SOURCE {
            return SOURCE;
        }
        if block != water && !self.floodable(block) {
            return 0;
        }
        if self.voxels.volume().get(self.ch.block, cell + IVec3::Y) == water {
            return FALLING;
        }
        let mut best = 0;
        for d in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z] {
            let n = cell + d;
            if self.voxels.volume().get(self.ch.block, n) != water {
                continue;
            }
            let below = n - IVec3::Y;
            let under = self.voxels.volume().get(self.ch.block, below);
            let rests = if under == water {
                self.voxels.volume().get(level, below) == SOURCE
            } else {
                !self.floodable(under)
            };
            if rests {
                let l = self.voxels.volume().get(level, n);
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
            let block = self.voxels.volume().get(self.ch.block, cell);
            let current = if block == water {
                self.voxels.volume().get(level, cell)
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
        let b = self.voxels.volume().get(self.ch.block, cell) as usize;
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
                    if !self.voxels.is_loaded(cell) {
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
            && self.content.fluid[usize::from(self.voxels.volume().get(self.ch.block, waist))];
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
        self.voxels.volume().raycast(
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
                self.voxels.volume(),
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
            .remove(
                &mut batch,
                self.voxels.volume(),
                self.ch.blocks(),
                hit.voxel,
            )
            .is_some()
        {
            self.apply(&batch);
            self.stats.removed += 1;
        }
    }

    /// Stamps a structure (for example one made with the editor's voxel
    /// tools) with its origin at `origin`, replacing what is there. Returns
    /// the cells set.
    pub fn stamp(
        &mut self,
        structure: &quasar_voxel_world::structure::Structure,
        origin: IVec3,
    ) -> Result<usize, String> {
        self.voxels.stamp(structure, origin)
    }

    /// Applies an edit and wakes the water around it.
    pub fn apply(&mut self, batch: &EditBatch) {
        let result = self.voxels.edit(batch);
        let Some(showcase) = self.ch.showcase else {
            return;
        };
        for change in &result.changes {
            let channel = usize::from(change.channel);
            if channel == self.ch.block.index() || channel == showcase.level.index() {
                self.wake_fluids(change.voxel);
            }
        }
    }

    /// Finish everything in the tick it starts in (deterministic headless
    /// runs), or let loading and meshing run in the background.
    pub fn set_wait(&mut self, wait: bool) {
        self.voxels.set_wait(wait);
    }

    /// Makes no geometry, for a server, which never draws.
    pub fn without_geometry(mut self) -> Self {
        self.reader = None;
        self
    }

    /// Asks for all geometry again (after the renderer was recreated).
    pub fn request_full_remesh(&mut self) {
        self.updates = MeshUpdates::default();
        self.reader = Some(self.voxels.feed().subscribe());
    }

    /// Notes which chunks can be seen through, and keeps the geometry for
    /// [`take_mesh_updates`](Self::take_mesh_updates).
    fn collect(&mut self) {
        let Some(reader) = &self.reader else {
            return;
        };
        for (chunk, update) in reader.take() {
            match update {
                MeshUpdate::Show { connectivity, mesh } => {
                    self.visibility.set(chunk, connectivity);
                    match mesh {
                        Some(mesh) => self.updates.upload.push((chunk, mesh)),
                        None => self.updates.remove.push(chunk),
                    }
                }
                MeshUpdate::Remove => {
                    self.visibility.remove(chunk);
                    self.updates.remove.push(chunk);
                }
            }
        }
    }

    /// Takes the geometry changes since the last call.
    pub fn take_mesh_updates(&mut self) -> MeshUpdates {
        self.collect();
        std::mem::take(&mut self.updates)
    }

    /// Blocks until every chunk around the player is generated, lit and
    /// meshed (initial load, screenshots, benchmarks).
    ///
    /// The geometry waits for [`take_mesh_updates`](Self::take_mesh_updates).
    /// For a large view use [`settle_with`](Self::settle_with) and upload
    /// (or drop) it as it comes: a 32-chunk MattMC-sized view holds about
    /// 4 GB of CPU-side quads otherwise.
    pub fn settle(&mut self) {
        self.settle_with(|_| {});
    }

    /// [`settle`](Self::settle), calling `each` after every round of
    /// meshing (for example to upload or drop the finished meshes).
    pub fn settle_with(&mut self, mut each: impl FnMut(&mut Self)) {
        self.look_around();
        loop {
            let done = self.voxels.settle_step();
            self.count();
            each(self);
            if done {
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
        self.collect();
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

    /// Whether `cell` blocks movement (unloaded columns count as solid so
    /// nothing falls out of the world).
    pub fn is_solid(&self, cell: IVec3) -> bool {
        if !(0..self.top()).contains(&cell.y) {
            return cell.y < 0;
        }
        if !self.voxels.is_loaded(cell) {
            return true;
        }
        self.solid_height(cell) > 0.0
    }

    /// Deterministic hash of the edited world, its light and the player.
    pub fn state_hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for b in bytes {
                h = (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
            }
        };
        for c in self.voxels.volume().edited_chunks() {
            eat(&c.x.to_le_bytes());
            eat(&c.y.to_le_bytes());
            eat(&c.z.to_le_bytes());
            if let Some(chunk) = self.voxels.volume().chunk(c) {
                eat(&codec::encode_chunk(
                    self.voxels.volume().schema(),
                    chunk,
                    true,
                ));
            }
        }
        for v in self.player.position.to_array() {
            eat(&v.to_bits().to_le_bytes());
        }
        eat(&(self.selected as u32).to_le_bytes());
        h
    }
}

/// Who the world loads around: the player.
fn viewer(player: &Player, radius: i32) -> Viewer {
    Viewer {
        position: player.position,
        forward: Some(player.forward()),
        radius,
        vertical: None,
        keep_margin: 1,
    }
}

/// What this game's world is made of: its blocks, terrain, light and look.
pub fn setup(content: &Arc<Content>, shape: Shape, seed: u64) -> (VoxelSetup, Channels, Terrain) {
    let mut setup = VoxelSetup::new(content.block_set()).with_light(Lighting(content.clone()));
    let lights = setup.channels.block_light.clone();
    let showcase = content.showcase.then(|| ShowcaseChannels {
        green_light: lights[1],
        blue_light: lights[2],
        level: setup.schema.channel("level", StorageKind::Nibble, 0u8),
        biome: setup
            .schema
            .coarse_channel("biome", StorageKind::Paletted, 0u8, 2),
    });
    let ch = Channels {
        block: setup.channels.block,
        orientation: setup.channels.orientation,
        part: setup.channels.part,
        block_light: lights[0],
        sky_light: setup.channels.sky_light,
        showcase,
    };
    let terrain = Terrain {
        seed,
        block: ch.block,
        blocks: content.blocks,
        shape,
        showcase: showcase.map(|s| ShowcaseTerrain {
            level: s.level,
            biome: s.biome,
        }),
    };
    let mesher = Mesher {
        content: content.clone(),
        showcase,
    };
    let setup = setup.with_source(terrain.clone()).with_mesher(mesher);
    (setup, ch, terrain)
}

impl VoxelMesher for Mesher {
    fn extra_channels(&self) -> Vec<ChannelId<u8>> {
        self.showcase.map_or(Vec::new(), |s| vec![s.level, s.biome])
    }

    fn mesh(&self, blocks: &BlockSet, input: &MeshInput, out: &mut MeshBuffers) {
        let content = &*self.content;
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
                    block_light: input.block_light.first(),
                    sky_light: input.sky_light.as_ref(),
                    ..BevelInput::new(&input.blocks, &content.opaque)
                },
                &content.catalog,
                bevel,
                out,
            );
        }
        let cells: CulledInput = input.culled(blocks);
        let (faces, layers) = (
            CatalogFaces(&content.catalog),
            CatalogLayers(&content.catalog),
        );
        let ([red, green, blue], [level, biome], Some(sky)) =
            (&input.block_light[..], &input.extra[..], &input.sky_light)
        else {
            let models = CatalogModels {
                catalog: &content.catalog,
                library: &content.library,
            };
            CulledModelExtractor::default().extract(
                cells,
                &models,
                &faces,
                &VertexShade::default(),
                &layers,
                |b| bevel(b).is_none(),
                out,
            );
            return;
        };
        // The showcase: coloured fine shading, plant variants, biome tints
        // and water surfaces.
        CulledModelExtractor::default().extract(
            cells,
            &showcase::ShowcaseModels::new(content, biome),
            &faces,
            &VertexShade {
                fine: true,
                ..VertexShade::default()
            },
            &layers,
            |b| bevel(b).is_none() && !content.fluid[usize::from(b)],
            out,
        );
        showcase::mesh_fluids(
            content,
            showcase::FluidSnapshots {
                blocks: &input.blocks,
                level,
                colour: [red, green, blue],
                sky,
            },
            out,
        );
    }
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
