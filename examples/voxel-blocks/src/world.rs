//! The game's own rules on top of the engine's block worlds: what the
//! blocks are and look like, the player, digging and building, and water.
//!
//! The engine's [`Voxels`] loads, lights and meshes the blocks. Its entity
//! gets a [`Rules`] and a [`Water`] from this game, and [`Site`] is all
//! three of them for the systems in [`crate::game`].
use crate::content::Content;
use crate::showcase::{self, FALLING, SOURCE};
use crate::terrain::{Shape, ShowcaseTerrain, Terrain};
use quasar_components::Transform;
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Quat, Vec3};
use quasar_voxel::{
    AIR, BlockChannels, ChannelId, EditBatch, Orientation, RayHit, StorageKind, codec,
};
use quasar_voxel_mesh::{
    BevelExtractor, BevelInput, BevelOptions, CatalogFaces, CatalogLayers, CatalogModels,
    CulledInput, CulledModelExtractor, MeshBuffers, VertexShade,
};
use quasar_voxel_world::light::LightKind;
use quasar_voxel_world::live::{
    BlockSet, Fall, FarGround, MeshInput, VoxelLight, VoxelMesher, VoxelSetup, Voxels,
};
use quasar_voxel_world::structure::Structure;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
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

/// What a player does in a tick (a component). Every computer makes it out
/// of the [`Input`] of its own player, and the host gets it.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Steering {
    pub forward: f32,
    pub strafe: f32,
    pub jump: bool,
    pub descend: bool,
    pub place: bool,
    pub remove: bool,
    /// Day becomes night, and night day.
    pub switch_night: bool,
    /// Where they look and what they hold. It says how it is, not what
    /// changed, so that nothing is off when a word gets lost. `None` is as
    /// before.
    pub stance: Option<Stance>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stance {
    pub yaw: f32,
    pub pitch: f32,
    pub selected: usize,
    pub flying: bool,
}

impl Input {
    /// What `player` does with this input, with so many `slots` in the
    /// hotbar.
    pub fn steer(self, player: &Player, slots: usize) -> Steering {
        let chosen = self.slot.filter(|s| *s < slots);
        let chosen = chosen.unwrap_or(player.selected) as i32 + self.cycle;
        Steering {
            forward: self.forward,
            strafe: self.strafe,
            jump: self.jump,
            descend: self.descend,
            place: self.place && !self.remove,
            remove: self.remove,
            switch_night: false,
            stance: Some(Stance {
                yaw: player.yaw + self.look[0],
                pitch: (player.pitch + self.look[1]).clamp(-1.55, 1.55),
                selected: chosen.rem_euclid(slots.max(1) as i32) as usize,
                flying: player.flying != self.toggle_fly,
            }),
        }
    }
}

/// Who plays: its feet are at the entity's place, and its eyes are the
/// camera below it in the scene.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Player {
    pub velocity: Vec3,
    /// Radians to the right of north, and up.
    pub yaw: f32,
    pub pitch: f32,
    pub flying: bool,
    pub on_ground: bool,
    /// It has a place in the world. A new player is put on the ground.
    pub landed: bool,
    /// The slot of the hotbar in use.
    pub selected: usize,
    /// Blocks placed and dug so far.
    pub placed: u64,
    pub removed: u64,
    /// The block it looks at and the empty cell in front of it.
    #[serde(skip)]
    pub target: Option<RayHit>,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            velocity: Vec3::ZERO,
            yaw: 0.6,
            pitch: -0.25,
            flying: false,
            on_ground: false,
            landed: false,
            selected: 0,
            placed: 0,
            removed: 0,
            target: None,
        }
    }
}

impl Player {
    pub fn forward(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        Vec3::new(sy * cp, sp, -cy * cp)
    }

    /// The turn of its entity, and that of its eyes.
    pub fn turns(&self) -> [Quat; 2] {
        [
            Quat::from_rotation_y(-self.yaw),
            Quat::from_rotation_x(self.pitch),
        ]
    }
}

fn bounds(at: Vec3) -> (Vec3, Vec3) {
    (
        at - Vec3::new(HALF_WIDTH, 0.0, HALF_WIDTH),
        at + Vec3::new(HALF_WIDTH, HEIGHT, HALF_WIDTH),
    )
}

/// This game's look: bevelled stone, water, plants and biome colours on top
/// of the usual models.
struct Mesher {
    content: Arc<Content>,
    showcase: Option<ShowcaseChannels>,
}

/// What this game knows about a block world (on its entity).
#[derive(Component, Clone)]
pub struct Rules {
    pub ch: Channels,
    pub content: Arc<Content>,
    pub terrain: Terrain,
}

/// The water of the showcase (on the block world's entity).
#[derive(Component, Default)]
pub struct Water {
    /// Cells to update at the next flow step.
    queue: BTreeSet<(i32, i32, i32)>,
    /// The garden has been built.
    pub garden: bool,
}

/// A block world with this game's rules.
pub struct Site<'a> {
    pub voxels: &'a mut Voxels,
    pub rules: &'a Rules,
    pub water: &'a mut Water,
    /// The cell that places are counted from.
    pub base: IVec3,
}

fn key(c: IVec3) -> (i32, i32, i32) {
    (c.x, c.y, c.z)
}

/// Whether water can flow into a cell holding `block`.
fn floodable(content: &Content, block: u16) -> bool {
    block == AIR || content.plant[usize::from(block)]
}

impl Rules {
    /// How high the solid part of `cell` is, 0 for none.
    fn solid_height(&self, voxels: &Voxels, cell: IVec3) -> f32 {
        let b = voxels.volume().get(self.ch.block, cell) as usize;
        self.content.collision.get(b).copied().unwrap_or(0.0)
    }

    /// Whether `cell` blocks movement (unloaded columns count as solid so
    /// nothing falls out of the world).
    pub fn is_solid(&self, voxels: &Voxels, cell: IVec3) -> bool {
        if !(0..self.top()).contains(&cell.y) {
            return cell.y < 0;
        }
        !voxels.is_loaded(cell) || self.solid_height(voxels, cell) > 0.0
    }

    /// The top of the world (exclusive).
    pub fn top(&self) -> i32 {
        self.terrain.shape.top()
    }

    /// Whether a box touches something solid. It is counted from the cell
    /// `base`.
    pub fn collides(&self, voxels: &Voxels, base: IVec3, (min, max): (Vec3, Vec3)) -> bool {
        let lo = min.floor().as_ivec3();
        let hi = (max - Vec3::splat(1e-4)).floor().as_ivec3();
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let cell = base + IVec3::new(x, y, z);
                    // Unloaded columns are solid so the player never falls out.
                    if !voxels.is_loaded(cell) {
                        return true;
                    }
                    let h = self.solid_height(voxels, cell);
                    if h > 0.0 && min.y < y as f32 + h && max.y > y as f32 {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Deterministic hash of the edited world, its light and the player.
    pub fn state_hash(&self, voxels: &Voxels, at: Vec3, player: &Player) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for b in bytes {
                h = (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3);
            }
        };
        let volume = voxels.volume();
        for c in volume.edited_chunks() {
            eat(&c.x.to_le_bytes());
            eat(&c.y.to_le_bytes());
            eat(&c.z.to_le_bytes());
            if let Some(chunk) = volume.chunk(c) {
                eat(&codec::encode_chunk(volume.schema(), chunk, true));
            }
        }
        for v in at.to_array() {
            eat(&v.to_bits().to_le_bytes());
        }
        eat(&(player.selected as u32).to_le_bytes());
        h
    }
}

impl Site<'_> {
    /// One tick of the player at `at`: looking and moving.
    pub fn play(&self, player: &mut Player, at: &mut Vec3, steering: &Steering) {
        if let Some(stance) = steering.stance {
            // Another player's computer may say anything.
            let last = self.rules.content.hotbar.len().saturating_sub(1);
            player.selected = stance.selected.min(last);
            player.yaw = stance.yaw;
            player.pitch = stance.pitch.clamp(-1.55, 1.55);
            if player.flying != stance.flying {
                player.flying = stance.flying;
                player.velocity = Vec3::ZERO;
            }
        }
        self.walk(player, at, steering);
        player.target = self.look(player, *at);
    }

    /// Digs and builds what the player looks at.
    pub fn work(&mut self, player: &mut Player, at: Vec3, steering: &Steering) {
        if steering.remove {
            self.dig(player);
        } else if steering.place {
            self.build(player, at);
        }
    }

    fn walk(&self, p: &mut Player, at: &mut Vec3, input: &Steering) {
        let (voxels, rules) = (&*self.voxels, self.rules);
        // Water slows falls, and jumping swims up.
        let waist = self.base + (*at + Vec3::Y * 0.4).floor().as_ivec3();
        let wet = (0..rules.top()).contains(&waist.y)
            && rules.content.fluid[usize::from(voxels.volume().get(rules.ch.block, waist))];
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
        if rules.collides(voxels, self.base, bounds(*at)) {
            // Someone else's computer put it a little into the ground.
            for lift in [at.y.floor() + 0.5, at.y.floor() + 1.0] {
                let out = Vec3::new(at.x, lift, at.z);
                if (0.0..=0.51).contains(&(lift - at.y))
                    && !rules.collides(voxels, self.base, bounds(out))
                {
                    *at = out;
                    break;
                }
            }
        }
        let mut on_ground = false;
        for axis in [1usize, 0, 2] {
            let mut next = *at;
            next[axis] += p.velocity[axis] * DT;
            if rules.collides(voxels, self.base, bounds(next)) {
                // Step up onto half blocks while walking.
                if axis != 1 && p.on_ground && !p.flying {
                    let stepped = next + Vec3::Y * 0.51;
                    if !rules.collides(voxels, self.base, bounds(stepped)) {
                        *at = stepped;
                        continue;
                    }
                }
                if axis == 1 && p.velocity.y < 0.0 {
                    on_ground = true;
                }
                p.velocity[axis] = 0.0;
            } else {
                *at = next;
            }
        }
        p.on_ground = on_ground;
    }

    fn look(&self, player: &Player, at: Vec3) -> Option<RayHit> {
        let fluid = &self.rules.content.fluid;
        let eye = at + Vec3::Y * EYE;
        self.voxels
            .raycast_from(self.base, eye, player.forward(), REACH, |b| {
                b != AIR && !fluid[usize::from(b)]
            })
    }

    fn build(&mut self, player: &mut Player, at: Vec3) {
        let Some(hit) = player.target else {
            return;
        };
        let (ch, content) = (self.rules.ch, &self.rules.content);
        let cell = hit.adjacent();
        if !(0..self.rules.top()).contains(&cell.y) {
            return;
        }
        let id = content.hotbar[player.selected];
        let (min, max) = bounds(at);
        let h = content.collision[id as usize];
        let c = (cell - self.base).as_vec3();
        let in_the_way =
            h > 0.0 && min.cmplt(c + Vec3::new(1.0, h, 1.0)).all() && max.cmpgt(c).all();
        if in_the_way {
            return;
        }
        let mut batch = EditBatch::new();
        let (volume, turn) = (self.voxels.volume(), Orientation::IDENTITY);
        let placed = content
            .catalog
            .place(&mut batch, volume, ch.blocks(), id, turn, cell);
        if placed.is_err() {
            return;
        }
        if let Some(showcase) = ch.showcase {
            // A placed fluid is a source; anything else holds none.
            let fluid = content.fluid[usize::from(id)];
            batch.set(showcase.level, cell, if fluid { SOURCE } else { 0 });
        }
        self.apply(&batch);
        player.placed += 1;
    }

    fn dig(&mut self, player: &mut Player) {
        let Some(hit) = player.target else {
            return;
        };
        let (blocks, catalog) = (self.rules.ch.blocks(), &self.rules.content.catalog);
        let mut batch = EditBatch::new();
        let dug = catalog.remove(&mut batch, self.voxels.volume(), blocks, hit.voxel);
        if dug.is_some() {
            self.apply(&batch);
            player.removed += 1;
        }
    }

    /// Applies an edit and wakes the water around it.
    pub fn apply(&mut self, batch: &EditBatch) {
        let result = self.voxels.edit(batch);
        let Some(showcase) = self.rules.ch.showcase else {
            return;
        };
        for change in &result.changes {
            let channel = usize::from(change.channel);
            if channel == self.rules.ch.block.index() || channel == showcase.level.index() {
                self.wake(change.voxel);
            }
        }
    }

    /// Stamps a structure (for example one made with the editor's voxel
    /// tools) with its origin at `origin`, replacing what is there. Returns
    /// the cells set.
    pub fn stamp(&mut self, structure: &Structure, origin: IVec3) -> Result<usize, String> {
        self.voxels.stamp(structure, origin)
    }

    /// Queues `cell` and its neighbours for the next flow step.
    fn wake(&mut self, cell: IVec3) {
        for d in [
            IVec3::ZERO,
            IVec3::X,
            IVec3::NEG_X,
            IVec3::Y,
            IVec3::NEG_Y,
            IVec3::Z,
            IVec3::NEG_Z,
        ] {
            self.water.queue.insert(key(cell + d));
        }
    }

    /// Builds the showcase garden once its ground is loaded.
    pub fn grow_garden(&mut self, player: &mut Player, at: &mut Vec3) {
        if self.water.garden || self.rules.ch.showcase.is_none() {
            return;
        }
        let p = self.base + at.floor().as_ivec3();
        let (cx, cz) = (p.x.div_euclid(EDGE), p.z.div_euclid(EDGE));
        let loaded = |x: i32, z: i32| self.voxels.has_column(cx + x, cz + z);
        if (-2..=2).all(|z| (-2..=2).all(|x| loaded(x, z))) {
            self.water.garden = true;
            showcase::build_garden(self, player, at);
        }
    }

    /// The fluid level a cell should hold: sources stay, water above makes a
    /// falling column, and otherwise the best neighbour that rests on solid
    /// ground (or on a source) spreads one level lower.
    fn fluid_target(&self, cell: IVec3, level: ChannelId<u8>) -> u8 {
        let (content, volume) = (&*self.rules.content, self.voxels.volume());
        let water = content.blocks.water;
        let block_at = |cell: IVec3| volume.get(self.rules.ch.block, cell);
        let block = block_at(cell);
        if block == water && volume.get(level, cell) == SOURCE {
            return SOURCE;
        }
        if block != water && !floodable(content, block) {
            return 0;
        }
        if block_at(cell + IVec3::Y) == water {
            return FALLING;
        }
        let mut best = 0;
        for d in [IVec3::X, IVec3::NEG_X, IVec3::Z, IVec3::NEG_Z] {
            let n = cell + d;
            if block_at(n) != water {
                continue;
            }
            let below = n - IVec3::Y;
            let under = block_at(below);
            let rests = if under == water {
                volume.get(level, below) == SOURCE
            } else {
                !floodable(content, under)
            };
            if rests {
                let l = volume.get(level, n);
                best = best.max(if l >= FALLING { 7 } else { l.saturating_sub(1) });
            }
        }
        best
    }

    /// One flow step over the queued fluid cells (at most 512).
    pub fn flow(&mut self) {
        let ch = self.rules.ch;
        let Some(level) = ch.showcase.map(|s| s.level) else {
            return;
        };
        let water = self.rules.content.blocks.water;
        let mut batch = EditBatch::new();
        for _ in 0..512 {
            let Some(c) = self.water.queue.pop_first() else {
                break;
            };
            let cell = IVec3::from(c);
            let inside = (0..self.rules.top()).contains(&cell.y);
            if !inside || !self.voxels.is_loaded(cell) {
                continue;
            }
            let target = self.fluid_target(cell, level);
            let volume = self.voxels.volume();
            let current = if volume.get(ch.block, cell) == water {
                volume.get(level, cell)
            } else {
                0
            };
            if target == current {
                continue;
            }
            batch.set(ch.block, cell, if target == 0 { AIR } else { water });
            batch.set(ch.orientation, cell, 0u8);
            batch.set(ch.part, cell, 0u32);
            batch.set(level, cell, target);
        }
        if !batch.ops.is_empty() {
            self.apply(&batch);
        }
    }
}

/// What this game's world is made of: its blocks, terrain, light and look.
/// `layered` gives far ground tree crowns.
pub fn setup(
    content: &Arc<Content>,
    shape: Shape,
    seed: u64,
    layered: bool,
) -> (VoxelSetup, Rules) {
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
        faces: content.faces,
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
    let ground = Arc::new(terrain.clone());
    let far = if layered {
        FarGround::Layers(ground)
    } else {
        FarGround::Heights(ground)
    };
    let setup = setup
        .with_source(terrain.clone())
        .with_far(far)
        .with_mesher(mesher);
    let rules = Rules {
        ch,
        content: content.clone(),
        terrain,
    };
    (setup, rules)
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
                    orientation: input.orientation.as_ref(),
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
/// glass-and-lamp hut and flies. `t` is how many ticks were played.
pub fn autoplay_input(t: u64) -> Input {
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
pub fn travel_input(rules: &Rules, player: &Player, at: Vec3) -> Input {
    let ground = rules
        .terrain
        .height(at.x.floor() as i32, at.z.floor() as i32) as f32;
    Input {
        forward: 1.0,
        toggle_fly: !player.flying,
        jump: at.y < ground + 20.0,
        descend: at.y > ground + 40.0,
        look: [0.0, -player.pitch * 0.1],
        ..Input::default()
    }
}
