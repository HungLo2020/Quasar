//! Light between grids: ships, vehicles and falling pieces are lit by what
//! is around them, wherever they are and however they are turned, and light
//! and shade it in return.
//!
//! Each grid keeps light for its own cells only, as if nothing else was
//! there ([`GridLight`]): its lamps, the light of the sky above it, and how
//! much light gets in from outside. That changes when its blocks change and
//! not when it moves. Whoever looks at a spot puts the light of the grids
//! there together: the voxel renderer in its shader
//! (`VoxelRenderer::set_light_reaches`), a game with [`LightAt`]. So a grid
//! that moves costs next to nothing, however large it is.
//!
//! A streamed world keeps its light in its own way, and too much of it to
//! hand all of it to the renderer. [`NearLight`] picks the chunks that other
//! grids are near.
//!
//! What the blocks do to light is up to the game, as everywhere:
//! [`LightProperties`] and [`LightConfig`].
//!
//! Lamps shine through the walls of *other* grids, as far as they reach: a
//! grid doesn't know what the others are made of. Sky light doesn't.
//!
//! ```
//! use quasar_math::{IVec3, Vec3};
//! use quasar_voxel::{Cube16, Schema, StorageKind, Volume};
//! use quasar_voxel_world::*;
//!
//! /// Block 1 is stone, 2 is a lamp.
//! struct Blocks;
//! impl LightProperties for Blocks {
//!     fn opacity(&self, block: u32, _: LightKind) -> u8 {
//!         if block == 1 { 15 } else { 0 }
//!     }
//!     fn emission(&self, block: u32, _: usize) -> u8 {
//!         if block == 2 { 14 } else { 0 }
//!     }
//! }
//!
//! let mut schema = Schema::new();
//! let block = schema.channel("block", StorageKind::Paletted, 0u32);
//! // A lamp on a plank.
//! let mut ship = Volume::<Cube16>::new(schema);
//! ship.set(block, IVec3::new(0, 0, 0), 1);
//! ship.set(block, IVec3::new(0, 1, 0), 2);
//!
//! let mut light = GridLight::new(LightConfig::default());
//! // After its blocks changed. The sky is above it: +Y of its own cells.
//! light.update(&ship, block, &Blocks, Vec3::Y);
//! // The ground four cells below, in the light of day.
//! let ground = LightAt::baked([0, 0, 0, 15]);
//! let lit = ground.with(&light.at(Vec3::new(1.5, -3.5, 0.5)), 15);
//! assert_eq!(lit.light, [8, 8, 8, 15]);
//! // Right below the plank it is a little darker.
//! assert_eq!(light.level(IVec3::new(0, -1, 0)).unwrap()[3], 14);
//! ```
use crate::light::{LightConfig, LightKind, LightProperties};
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{
    ChannelId, ChunkLayout, Face, FieldRules, FxHashMap, LevelField, LightBrick, Propagator, Raw,
    Value, Volume,
};
use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;

/// The kinds of light in a cell: three colors, the sky, and how much light
/// gets in from outside.
const KINDS: usize = 5;
const SKY: usize = 3;
const OPEN: usize = 4;

/// The light in one place, as one grid has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightAt {
    /// Red, green, blue and sky light. White light is in all three colors.
    pub light: [u8; 4],
    /// How much light from outside gets there: the highest level outdoors,
    /// 0 deep inside.
    pub open: u8,
}

impl LightAt {
    /// That of a grid whose light is known in its cells and that is open to
    /// all other light: the world.
    pub fn baked(light: [u8; 4]) -> Self {
        Self {
            light,
            open: u8::MAX,
        }
    }

    /// Together with the light of another grid in the same place. `max` is
    /// the highest level. What each takes away from sky light adds up; the
    /// other's lamps count as far as light gets in here.
    pub fn with(self, other: &Self, max: u8) -> Self {
        let mut light = self.light;
        let walls = max.saturating_sub(self.open);
        for (own, more) in light[..SKY].iter_mut().zip(other.light) {
            *own = (*own).max(more.saturating_sub(walls));
        }
        light[SKY] = light[SKY].saturating_sub(max.saturating_sub(other.light[SKY]));
        Self { light, ..self }
    }
}

/// What a kind of block does to light.
#[derive(Clone, Copy, Debug, Default)]
struct Kind {
    /// For each kind of light; that from outside as the first color.
    opacity: [u8; KINDS],
    emission: [u8; 3],
    /// Bit for each side that light doesn't cross.
    sides: u8,
    /// The volume's default block, which has no faces to light.
    air: bool,
    /// No light gets in.
    blocked: bool,
}

/// Light in a chunk of cells.
struct Brick {
    /// The number of each cell's [`Kind`].
    kinds: Vec<u16>,
    levels: Vec<[u8; KINDS]>,
    /// A bit for each direction in which nothing is between the cell and
    /// the outside.
    rays: Vec<u8>,
    /// The volume's chunk when it was read; `None` if it has none here.
    revision: Option<u64>,
}

impl Brick {
    fn new<L: ChunkLayout>(sky: u8) -> Self {
        Self {
            kinds: vec![0; L::VOLUME],
            levels: vec![[0, 0, 0, sky, 0]; L::VOLUME],
            rays: vec![0; L::VOLUME],
            revision: None,
        }
    }
}

/// A box of chunks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Chunks {
    min: IVec3,
    /// One past the last.
    max: IVec3,
}

impl Chunks {
    fn size(&self) -> IVec3 {
        self.max - self.min
    }
    #[inline]
    fn index(&self, at: IVec3) -> Option<usize> {
        let (at, size) = (at - self.min, self.size());
        let inside = at.cmpge(IVec3::ZERO).all() && at.cmplt(size).all();
        inside.then(|| (at.x + (at.y + at.z * size.y) * size.x) as usize)
    }
    fn iter(self) -> impl Iterator<Item = IVec3> {
        let (a, b) = (self.min, self.max);
        (a.z..b.z).flat_map(move |z| {
            (a.y..b.y).flat_map(move |y| (a.x..b.x).map(move |x| IVec3::new(x, y, z)))
        })
    }
}

/// The light of one grid by itself: see [the module](self).
///
/// It is kept in the grid's own cells, apart from the volume, for the box
/// around its chunks with blocks and one more chunk or so on each side, which
/// its lamps reach and its shade falls into. The empty chunks in that box
/// count too: a grid whose box has more than [`MAX_CHUNKS`](Self::MAX_CHUNKS)
/// has no light of its own, see [`is_too_large`](Self::is_too_large).
pub struct GridLight<L: ChunkLayout> {
    config: LightConfig,
    kinds: Vec<Kind>,
    numbers: FxHashMap<u32, u16>,
    chunks: Chunks,
    bricks: Vec<Brick>,
    /// Where the sky is.
    up: Face,
    /// What [`spread`](Self::spread) has to do: cells whose block changed,
    /// the light of the sky from its new side, everything.
    edited: Vec<IVec3>,
    tipped: bool,
    fresh: bool,
    too_large: bool,
    propagator: Propagator,
    changed: BTreeSet<[i32; 3]>,
    layout: PhantomData<L>,
}

impl<L: ChunkLayout> std::fmt::Debug for GridLight<L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GridLight")
            .field("chunks", &self.chunks)
            .field("up", &self.up)
            .finish_non_exhaustive()
    }
}

/// The face that `up` goes through, `now` unless another one is clearly
/// nearer.
fn nearest_face(up: Vec3, now: Face) -> Face {
    let along = |f: Face| f.normal().as_vec3().dot(up.normalize_or_zero());
    let best = Face::ALL
        .into_iter()
        .max_by(|a, b| along(*a).total_cmp(&along(*b)))
        .unwrap_or(now);
    if along(best) > along(now) + 0.1 {
        best
    } else {
        now
    }
}

/// The two sides that light from `from` goes through.
fn across(from: Face) -> u8 {
    1 << from.index() | 1 << from.opposite().index()
}

impl<L: ChunkLayout> GridLight<L> {
    /// Light with the levels, the step, the colors and the order of
    /// `config`: those of the world, usually. Of its sky only whether there
    /// is one matters. There are at most three colors.
    pub fn new(config: LightConfig) -> Self {
        Self {
            config,
            kinds: Vec::new(),
            numbers: FxHashMap::default(),
            chunks: Chunks::default(),
            bricks: Vec::new(),
            up: Face::PosY,
            edited: Vec::new(),
            tipped: false,
            fresh: false,
            too_large: false,
            propagator: Propagator::new(config.order),
            changed: BTreeSet::new(),
            layout: PhantomData,
        }
    }

    /// The most chunks there can be in the box around a grid. Chunks of 16
    /// cells take 32 KiB each, so this is 512 MiB.
    pub const MAX_CHUNKS: u64 = 1 << 14;

    /// Whether the grid reaches over more than
    /// [`MAX_CHUNKS`](Self::MAX_CHUNKS). It has no light and no shade then,
    /// as if it was not there, until it is smaller again.
    pub fn is_too_large(&self) -> bool {
        self.too_large
    }

    pub fn config(&self) -> &LightConfig {
        &self.config
    }

    /// The chunks that have light, the first one and one past the last.
    /// Around them it is as if the grid was not there, but for its shade.
    pub fn chunks(&self) -> (IVec3, IVec3) {
        (self.chunks.min, self.chunks.max)
    }

    /// Follows the blocks of the grid. `up` is where the sky is, in the
    /// grid's own space: turn the world's by the inverse of the grid's
    /// rotation. Costs a look at each chunk when nothing changed. When the
    /// grid tips over onto another side, the light of its sky is worked out
    /// again.
    ///
    /// Returns how many cells got other light.
    pub fn update<T: Value>(
        &mut self,
        volume: &Volume<L>,
        block: ChannelId<T>,
        props: &dyn LightProperties,
        up: Vec3,
    ) -> usize {
        self.read(volume, block, props, up);
        self.spread()
    }

    /// The first half of [`update`](Self::update): looks at the blocks.
    /// Returns whether [`spread`](Self::spread) has much to do, as for a
    /// ship that is new or tipped over. It doesn't need the volume and can
    /// run on another thread.
    ///
    /// Changed chunks are known by their [revision](quasar_voxel::Chunk::revision).
    /// After a chunk was replaced by another one with
    /// `Volume::insert_chunk`, begin again with a new `GridLight`.
    pub fn read<T: Value>(
        &mut self,
        volume: &Volume<L>,
        block: ChannelId<T>,
        props: &dyn LightProperties,
        up: Vec3,
    ) -> bool {
        if self.kinds.is_empty() {
            // The default block is the first one.
            self.number(volume.default_raw(block.index()), props);
        }
        let up = nearest_face(up, self.up);
        self.tipped |= std::mem::replace(&mut self.up, up) != up;
        self.fresh |= self.fit(volume, block);
        let air = volume.default_raw(block.index());
        for (n, at) in self.chunks.iter().enumerate() {
            let chunk = volume.chunk(at);
            let revision = chunk.map(|c| c.revision());
            if self.bricks[n].revision == revision {
                continue;
            }
            let kinds: Vec<u16> = match chunk {
                None => vec![0; L::VOLUME],
                Some(chunk) => match chunk.storage(block).uniform() {
                    Some(id) => vec![self.number(id.to_u32(), props); L::VOLUME],
                    None => {
                        let mut last = (air, self.number(air, props));
                        let kind = |i| {
                            let id = chunk.get_index(block, i).to_raw().to_u32();
                            if id != last.0 {
                                last = (id, self.number(id, props));
                            }
                            last.1
                        };
                        (0..L::VOLUME).map(kind).collect()
                    }
                },
            };
            let brick = &mut self.bricks[n];
            if !self.fresh {
                let changed = kinds.iter().zip(&brick.kinds).enumerate();
                let changed = changed.filter(|(_, (a, b))| a != b);
                let edited = changed.map(|(i, _)| L::origin(at) + L::local(i).as_ivec3());
                self.edited.extend(edited);
            }
            (brick.kinds, brick.revision) = (kinds, revision);
        }
        // Then it is less work to begin again.
        self.fresh |= self.edited.len() > L::VOLUME;
        self.fresh || self.tipped
    }

    /// The second half of [`update`](Self::update): spreads the light.
    pub fn spread(&mut self) -> usize {
        let edited = std::mem::take(&mut self.edited);
        let tipped = std::mem::take(&mut self.tipped) && self.config.sky.is_some();
        let fresh = std::mem::take(&mut self.fresh);
        if fresh || tipped {
            self.changed
                .extend(self.chunks.iter().map(|c| c.to_array()));
        }
        if fresh {
            return self.lights().map(|light| self.light_kind(light)).sum();
        }
        let mut changed = if tipped { self.light_kind(SKY) } else { 0 };
        if !edited.is_empty() {
            changed += self.relight(&edited);
        }
        changed
    }

    /// Makes room for the chunks with blocks and those around them. Returns
    /// whether that changed anything.
    fn fit<T: Value>(&mut self, volume: &Volume<L>, block: ChannelId<T>) -> bool {
        let air = volume.default_raw(block.index());
        let solid = volume.chunk_coords().into_iter().filter(|at| {
            let blocks = volume.chunk(*at).map(|c| c.storage(block).uniform());
            blocks.is_some_and(|b| b.is_none_or(|b| b.to_u32() != air))
        });
        let chunks = solid.fold(None, |all: Option<Chunks>, at| {
            let (min, max) = all.map_or((at, at + 1), |c| (c.min.min(at), c.max.max(at + 1)));
            Some(Chunks { min, max })
        });
        // Light reaches as far as it has levels.
        let far = self.config.max_level.saturating_sub(1) / self.config.step.max(1);
        let around = usize::from(far).div_ceil(L::EDGE).max(1) as i32;
        let chunks = chunks.map_or_else(Chunks::default, |c| Chunks {
            min: c.min - around,
            max: c.max + around,
        });
        let (min, max) = (chunks.min.to_array(), chunks.max.to_array());
        let size = max.iter().zip(min).map(|(b, a)| u64::from(b.abs_diff(a)));
        let count = size.fold(1, u64::saturating_mul);
        self.too_large = count > Self::MAX_CHUNKS;
        let chunks = if self.too_large {
            Chunks::default()
        } else {
            chunks
        };
        if chunks == self.chunks {
            return false;
        }
        self.changed
            .extend(self.chunks.iter().map(|c| c.to_array()));
        self.chunks = chunks;
        // Without a sky, nothing takes any of it away.
        let sky = match self.config.sky {
            Some(_) => 0,
            None => self.config.max_level,
        };
        self.bricks.clear();
        self.bricks
            .extend(chunks.iter().map(|_| Brick::new::<L>(sky)));
        true
    }

    fn number(&mut self, id: u32, props: &dyn LightProperties) -> u16 {
        if let Some(n) = self.numbers.get(&id) {
            return *n;
        }
        let sides = Face::ALL.into_iter().filter(|_| props.has_face_blocking());
        let sides = sides.filter(|f| props.blocks_face(id, *f));
        let last = self.config.block_channels.saturating_sub(1);
        let max = self.config.max_level;
        let opacity: [u8; KINDS] = std::array::from_fn(|kind| {
            let light = match kind {
                SKY => LightKind::Sky,
                OPEN => LightKind::Block(0),
                color => LightKind::Block(color.min(last)),
            };
            props.opacity(id, light)
        });
        let kind = Kind {
            emission: std::array::from_fn(|i| props.emission(id, i.min(last)).min(max)),
            sides: sides.fold(0, |bits, f| bits | 1 << f.index()),
            // The first one asked for is the default block.
            air: self.kinds.is_empty(),
            blocked: self.lights().all(|l| opacity[l] >= max),
            opacity,
        };
        let n = self.kinds.len().min(usize::from(u16::MAX)) as u16;
        self.kinds.push(kind);
        self.numbers.insert(id, n);
        n
    }

    /// The kinds of light there are.
    fn lights(&self) -> impl Iterator<Item = usize> + use<L> {
        let colors = 0..self.config.block_channels.min(3);
        colors
            .chain(self.config.sky.map(|_| SKY))
            .chain(std::iter::once(OPEN))
    }

    // ── Spreading it ───────────────────────────────────────────────────

    /// Works out one kind of light from nothing.
    fn light_kind(&mut self, light: usize) -> usize {
        for brick in &mut self.bricks {
            brick.levels.iter_mut().for_each(|l| l[light] = 0);
        }
        // Where light comes from outside, whole rows of cells have it all.
        match light {
            SKY => self.fill_rows(self.up, light),
            OPEN => {
                for brick in &mut self.bricks {
                    brick.rays.fill(0);
                }
                for face in Face::ALL {
                    self.fill_rows(face, light);
                }
            }
            _ => {}
        }
        let seeds = self.seeds(light);
        let (mut field, rules, propagator) = self.field(light);
        let stats = propagator.add_in(&mut field, &seeds, &rules);
        stats.changed
    }

    /// Light at its highest level goes straight in through the side `from`
    /// until something is in the way.
    fn fill_rows(&mut self, from: Face, light: usize) {
        let max = self.config.max_level;
        let edge = L::EDGE as i32;
        let into = from.opposite().normal();
        let axis = from.normal().abs();
        let first = |lo: i32, hi: i32| if into.element_sum() > 0 { lo } else { hi - 1 };
        let size = self.chunks.size();
        let deep = (size * axis).element_sum();
        // The rows of a chunk, by the cell each begins with.
        let start = into.cmplt(IVec3::ZERO);
        let start = IVec3::select(start, IVec3::splat(edge - 1), IVec3::ZERO) * axis;
        let (u, v) = match axis {
            IVec3::X => (IVec3::Y, IVec3::Z),
            IVec3::Y => (IVec3::X, IVec3::Z),
            _ => (IVec3::X, IVec3::Y),
        };
        let rows: Vec<usize> = (0..edge * edge * edge)
            .map(|i| {
                let (a, b, d) = (i / edge % edge, i / (edge * edge), i % edge);
                L::index_of((start + into * d + u * a + v * b).as_uvec3())
            })
            .collect();
        let clear: Vec<bool> = self.kinds.iter().map(|k| k.opacity[light] == 0).collect();
        let bit = 1 << from.index();
        let along = IVec3::new(
            first(self.chunks.min.x, self.chunks.max.x),
            first(self.chunks.min.y, self.chunks.max.y),
            first(self.chunks.min.z, self.chunks.max.z),
        ) * axis;
        let columns = Chunks {
            min: self.chunks.min * (IVec3::ONE - axis),
            max: self.chunks.max * (IVec3::ONE - axis) + axis,
        };
        let mut open = vec![true; (edge * edge) as usize];
        for column in columns.iter() {
            open.fill(true);
            for depth in 0..deep {
                let at = column + along + into * depth;
                let Some(n) = self.chunks.index(at) else {
                    continue;
                };
                let brick = &mut self.bricks[n];
                for (open, row) in open.iter_mut().zip(rows.chunks(edge as usize)) {
                    if !*open {
                        continue;
                    }
                    for &i in row {
                        let kind = usize::from(brick.kinds[i]);
                        *open = clear[kind];
                        // Sides that stop light: the spread after this
                        // looks at them.
                        if !*open || self.kinds[kind].sides & across(from) != 0 {
                            *open = false;
                            break;
                        }
                        brick.levels[i][light] = max;
                        if light == OPEN {
                            brick.rays[i] |= bit;
                        }
                    }
                }
            }
        }
    }

    /// The cells that light spreads on from: lamps, and what
    /// [`fill_rows`](Self::fill_rows) lit beside cells that it did not.
    fn seeds(&self, light: usize) -> Vec<(IVec3, u8)> {
        let mut seeds = Vec::new();
        let max = self.config.max_level;
        let edge = L::EDGE as i32;
        if light < SKY {
            for (at, brick) in self.chunks.iter().zip(&self.bricks) {
                for (i, kind) in brick.kinds.iter().enumerate() {
                    let level = self.kinds[usize::from(*kind)].emission[light];
                    if level > 0 {
                        seeds.push((L::origin(at) + L::local(i).as_ivec3(), level));
                    }
                }
            }
            return seeds;
        }
        let step = Face::ALL.map(|f| f.normal());
        for (at, brick) in self.chunks.iter().zip(&self.bricks) {
            if brick.levels.iter().all(|l| l[light] == max) {
                // Cells beside it look here themselves.
                continue;
            }
            for (i, level) in brick.levels.iter().enumerate() {
                if level[light] == max || self.kinds[usize::from(brick.kinds[i])].blocked {
                    continue;
                }
                let local = L::local(i).as_ivec3();
                for step in step {
                    let to = local + step;
                    let inside = to.cmpge(IVec3::ZERO).all() && to.cmplt(IVec3::splat(edge)).all();
                    let bright = if inside {
                        brick.levels[L::index_of(to.as_uvec3())][light] == max
                    } else {
                        let there = self.find(L::origin(at) + to);
                        there.is_some_and(|(b, i)| b.levels[i][light] == max)
                    };
                    if bright {
                        seeds.push((L::origin(at) + to, max));
                    }
                }
            }
        }
        seeds.sort_unstable_by_key(|(c, _)| (c.x, c.y, c.z));
        seeds.dedup();
        seeds
    }

    fn relight(&mut self, edited: &[IVec3]) -> usize {
        let mut changed = 0;
        for light in self.lights() {
            let mut cells = edited.to_vec();
            if light == OPEN {
                cells.extend(self.look_along(edited));
            }
            cells.sort_unstable_by_key(|c| (c.x, c.y, c.z));
            cells.dedup();
            let (mut field, rules, propagator) = self.field(light);
            let stats = propagator.update_in(&mut field, &cells, &rules);
            changed += stats.changed;
            self.changed
                .extend(stats.dirty.iter().map(|c| c.to_array()));
        }
        // A cell that light can't get into is drawn differently too.
        for cell in edited {
            let near = Chunks {
                min: L::chunk_of(*cell - 1),
                max: L::chunk_of(*cell + 1) + 1,
            };
            self.changed.extend(near.iter().map(|c| c.to_array()));
        }
        changed
    }

    /// Looks again which cells in line with `edited` ones see the outside.
    /// Returns those that see it now and did not, or the other way round.
    fn look_along(&mut self, edited: &[IVec3]) -> Vec<IVec3> {
        let mut found = Vec::new();
        let edge = L::EDGE as i32;
        let (min, max) = (self.chunks.min * edge, self.chunks.max * edge - 1);
        for cell in edited {
            for from in Face::ALL {
                let (n, bit) = (from.normal(), 1 << from.index());
                let far = IVec3::select(n.cmpgt(IVec3::ZERO), max, min);
                let mut at = IVec3::select(n.cmpne(IVec3::ZERO), far, *cell);
                let mut open = true;
                while let Some((slot, i)) = self.place_of(at) {
                    let kind = &self.kinds[usize::from(self.bricks[slot].kinds[i])];
                    open &= kind.opacity[OPEN] == 0 && kind.sides & across(from) == 0;
                    let rays = &mut self.bricks[slot].rays[i];
                    let before = *rays;
                    *rays = if open { before | bit } else { before & !bit };
                    if (before == 0) != (*rays == 0) {
                        found.push(at);
                    }
                    at -= n;
                }
            }
        }
        found
    }

    fn field(&mut self, light: usize) -> (GridField<'_, L>, GridRules, &mut Propagator) {
        let field = GridField {
            chunks: self.chunks,
            bricks: &mut self.bricks,
            kinds: &self.kinds,
            light,
            layout: PhantomData,
        };
        let rules = GridRules {
            config: self.config,
            up: self.up,
        };
        (field, rules, &mut self.propagator)
    }

    // ── Reading it ─────────────────────────────────────────────────────

    #[inline]
    fn place_of(&self, cell: IVec3) -> Option<(usize, usize)> {
        let slot = self.chunks.index(L::chunk_of(cell))?;
        Some((slot, L::index_of(L::local_of(cell))))
    }

    #[inline]
    fn find(&self, cell: IVec3) -> Option<(&Brick, usize)> {
        let (slot, i) = self.place_of(cell)?;
        Some((&self.bricks[slot], i))
    }

    fn colors(&self, l: [u8; KINDS]) -> [u8; 4] {
        if self.config.block_channels < 2 {
            [l[0], l[0], l[0], l[SKY]]
        } else {
            [l[0], l[1], l[2], l[SKY]]
        }
    }

    /// Red, green, blue and sky light of a cell with nothing but sky around
    /// the grid, or `None` away from its [`chunks`](Self::chunks). White light
    /// is in all three colors.
    pub fn level(&self, cell: IVec3) -> Option<[u8; 4]> {
        let (brick, i) = self.find(cell)?;
        Some(self.colors(brick.levels[i]))
    }

    /// The light at a point of the grid's own space, in cells, also far
    /// below it, where only its shade reaches.
    pub fn at(&self, point: Vec3) -> LightAt {
        let max = self.config.max_level;
        let cell = point.floor().as_ivec3();
        if let Some((brick, i)) = self.find(cell) {
            return LightAt {
                light: self.colors(brick.levels[i]),
                open: brick.levels[i][OPEN],
            };
        }
        // The first cell above it.
        let edge = L::EDGE as i32;
        let up = self.up.normal();
        let (min, last) = (self.chunks.min * edge, self.chunks.max * edge - 1);
        let above = cell.clamp(min, last.max(min));
        let is_above =
            (above - cell).dot(up) > 0 && (above - cell) * (IVec3::ONE - up.abs()) == IVec3::ZERO;
        let shade = self.find(above).filter(|_| is_above);
        let sky = shade.map_or(max, |(b, i)| b.levels[i][SKY]);
        LightAt {
            light: [0, 0, 0, sky],
            open: max,
        }
    }

    /// The chunks whose [`brick`](Self::brick) may be another one than when
    /// this was last called, sorted, also those that have none any more.
    pub fn take_changed(&mut self) -> Vec<IVec3> {
        let changed = std::mem::take(&mut self.changed);
        changed.into_iter().map(IVec3::from).collect()
    }

    /// The light in and around a chunk, for a renderer. `None` where it is
    /// as if the grid was not there.
    pub fn brick(&self, chunk: IVec3) -> Option<LightBrick> {
        self.chunks.index(chunk)?;
        let around: [Option<&Brick>; 27] = std::array::from_fn(|i| {
            let i = i as i32;
            let at = chunk + IVec3::new(i % 3, i / 3 % 3, i / 9) - 1;
            self.chunks.index(at).map(|n| &self.bricks[n])
        });
        let max = self.config.max_level;
        let mut outside = [0; KINDS];
        (outside[SKY], outside[OPEN]) = (max, max);
        let empty = |b: &Brick| {
            b.levels.iter().all(|l| *l == outside)
                && b.kinds.iter().all(|k| self.kinds[usize::from(*k)].air)
        };
        if around.iter().flatten().all(|b| empty(b)) {
            return None;
        }
        let words = Words::new(max);
        let blocked: Vec<u32> = (self.kinds.iter())
            .map(|k| if k.blocked { LightBrick::BLOCKED } else { 0 })
            .collect();
        let clear = words.of([0, 0, 0, max], max);
        Some(LightBrick::from_chunks::<L>(|n, i| {
            around[n].map_or(clear, |b| {
                let levels = b.levels[i];
                words.of(self.colors(levels), levels[OPEN]) | blocked[usize::from(b.kinds[i])]
            })
        }))
    }
}

/// Levels as they are in a [`LightBrick`].
pub(crate) struct Words {
    share: [u32; 256],
    open: [u32; 256],
}

impl Words {
    pub fn new(max: u8) -> Self {
        Self {
            share: std::array::from_fn(|l| LightBrick::share(l as u8, max)),
            open: std::array::from_fn(|l| LightBrick::with_open(0, l as u8, max)),
        }
    }
    #[inline]
    pub fn of(&self, light: [u8; 4], open: u8) -> u32 {
        let [r, g, b, sky] = light.map(|l| self.share[usize::from(l)]);
        r | g << 7 | b << 14 | sky << 21 | self.open[usize::from(open)]
    }
}

/// One kind of light in the cells of a [`GridLight`].
struct GridField<'a, L> {
    chunks: Chunks,
    bricks: &'a mut [Brick],
    kinds: &'a [Kind],
    light: usize,
    layout: PhantomData<L>,
}

impl<L: ChunkLayout> GridField<'_, L> {
    #[inline]
    fn find(&mut self, cell: IVec3) -> Option<(&mut Brick, usize)> {
        let slot = self.chunks.index(L::chunk_of(cell))?;
        Some((&mut self.bricks[slot], L::index_of(L::local_of(cell))))
    }

    #[inline]
    fn kind(&mut self, cell: IVec3) -> Option<Kind> {
        let (brick, i) = self.find(cell)?;
        let kind = brick.kinds[i];
        Some(self.kinds[usize::from(kind)])
    }
}

impl<L: ChunkLayout> LevelField for GridField<'_, L> {
    type Layout = L;
    const CREATES_LAYERS: bool = false;
    #[inline]
    fn loaded(&mut self, chunk: IVec3) -> bool {
        self.chunks.index(chunk).is_some()
    }
    #[inline]
    fn get(&mut self, cell: IVec3) -> Option<u8> {
        let light = self.light;
        self.find(cell).map(|(brick, i)| brick.levels[i][light])
    }
    #[inline]
    fn set(&mut self, cell: IVec3, level: u8) -> Option<u8> {
        let light = self.light;
        let (brick, i) = self.find(cell)?;
        Some(std::mem::replace(&mut brick.levels[i][light], level))
    }
}

struct GridRules {
    config: LightConfig,
    up: Face,
}

impl<L: ChunkLayout> FieldRules<GridField<'_, L>> for GridRules {
    fn max_level(&self) -> u8 {
        self.config.max_level
    }
    #[inline]
    fn cost(&self, field: &mut GridField<'_, L>, to: IVec3, travel: Face) -> Option<u8> {
        self.cost_from(field, to, travel, 0)
    }
    #[inline]
    fn cost_from(
        &self,
        field: &mut GridField<'_, L>,
        to: IVec3,
        travel: Face,
        level: u8,
    ) -> Option<u8> {
        let max = self.config.max_level;
        let kind = field.kind(to)?;
        let opacity = kind.opacity[field.light];
        if opacity >= max || kind.sides & (1 << travel.opposite().index()) != 0 {
            return None;
        }
        let from = field.kind(to - travel.normal())?;
        if from.sides & (1 << travel.index()) != 0 {
            return None;
        }
        // All of the sky's light goes straight down.
        if field.light == SKY && travel == self.up.opposite() && level == max && opacity == 0 {
            return Some(0);
        }
        Some(opacity.max(self.config.step.max(1)))
    }
    #[inline]
    fn emission(&self, field: &mut GridField<'_, L>, at: IVec3) -> u8 {
        let (light, max) = (field.light, self.config.max_level);
        let lit = match light {
            SKY => field.find(at + self.up.normal()).is_none(),
            OPEN => field.find(at).is_some_and(|(b, i)| b.rays[i] != 0),
            _ => return field.kind(at).map_or(0, |k| k.emission[light]),
        };
        if lit { max } else { 0 }
    }
}

/// Which chunks of a world's light a renderer needs because other grids are
/// near them, and when it changed.
#[derive(Debug, Default)]
pub struct NearLight {
    /// The chunks handed over, and the world's number for their light then;
    /// `None` for those to hand over again.
    has: BTreeMap<[i32; 3], Option<u64>>,
}

impl NearLight {
    /// Hands over a chunk again with the next update, before others.
    pub fn forget(&mut self, chunk: IVec3) {
        if let Some(revision) = self.has.get_mut(&chunk.to_array()) {
            *revision = None;
        }
    }

    /// The chunks of `near` (boxes of chunks, each with the first one and
    /// one past the last) that have other light than when this was last
    /// called: those that had some first, then those nearest to the middle of
    /// their box, at most `most` of them. `revision` is a number that
    /// changes with the light in a chunk, `None` where the world isn't
    /// loaded. The second list has the chunks that no grid is near any more.
    pub fn update(
        &mut self,
        near: &[(IVec3, IVec3)],
        most: usize,
        revision: impl Fn(IVec3) -> Option<u64>,
    ) -> (Vec<IVec3>, Vec<IVec3>) {
        let mut wanted: BTreeMap<[i32; 3], (u64, i32)> = BTreeMap::new();
        for (min, max) in near {
            let twice = *min + *max - 1;
            let chunks = Chunks {
                min: *min,
                max: *max,
            };
            for at in chunks.iter() {
                if let Some(revision) = revision(at) {
                    let far = (at * 2 - twice).length_squared();
                    let entry = wanted.entry(at.to_array()).or_insert((revision, far));
                    entry.1 = entry.1.min(far);
                }
            }
        }
        let gone = self.has.keys().filter(|c| !wanted.contains_key(*c));
        let gone: Vec<IVec3> = gone.copied().map(IVec3::from).collect();
        self.has.retain(|c, _| wanted.contains_key(c));
        let new = wanted
            .iter()
            .filter(|(at, (revision, _))| self.has.get(*at) != Some(&Some(*revision)));
        let mut new: Vec<([i32; 3], u64, i32)> =
            new.map(|(at, (r, far))| (*at, *r, *far)).collect();
        new.sort_unstable_by_key(|(at, _, far)| (!self.has.contains_key(at), *far, *at));
        new.truncate(most);
        self.has
            .extend(new.iter().map(|(at, r, _)| (*at, Some(*r))));
        let new = new.into_iter().map(|(at, ..)| at.into()).collect();
        (new, gone)
    }
}
