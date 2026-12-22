//! Light between grids: ships, vehicles and falling pieces get the light
//! around them in each of their cells, wherever they are and however they
//! are turned, and give light and shade in return.
//!
//! One grid is the *host*: the streamed world, usually. The others, moving
//! or not, are in it. [`light_grids`] brings the light of them all up to
//! date; call it once a tick, after things moved:
//!
//! 1. What a grid puts in the way of light, and its lamps, count as if they
//!    were in the host's cells where they are now ([`LightOverlay`]). The
//!    host relights only the cells where that changed, by its own rules.
//!    So a ship casts its shadow on the ground, and lights a cave.
//! 2. Each open cell of a grid takes the light the host has at the middle
//!    of the cell. From there, and from the grid's own lamps, light spreads
//!    on through the grid's own cells ([`GridLight`]), so that a room in a
//!    ship is lit the same whichever way the ship is turned.
//!
//! Light never goes round in circles between grids, because the host only
//! ever sees the others' blocks and not their light.
//!
//! A grid that rests in steady light costs a look at a few numbers. One
//! that moves is worked out again when it has moved by more than
//! [`GridLight::slack`], and light then spreads only where it changed.
//!
//! What the blocks do to light is up to the game, as everywhere:
//! [`LightProperties`] for each grid and [`LightConfig`] for the levels. A
//! game whose world keeps its light in its own way implements
//! [`LightHost`]; [`VolumeHost`] is the one for a [`LightEngine`].
//!
//! ```
//! use quasar_math::{DQuat, DVec3, IVec3};
//! use quasar_voxel::{Cube16, GridId, GridTransform, Schema, StorageKind, Volume};
//! use quasar_voxel_world::grid_light::VolumeHost;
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
//! let channels = LightChannels {
//!     block,
//!     block_light: vec![schema.derived_channel("lamps", StorageKind::Nibble, 0u8)],
//!     sky_light: Some(schema.derived_channel("sky", StorageKind::Nibble, 0u8)),
//! };
//! // A world of air, and a ship: a lamp on a plank.
//! let mut world = Volume::<Cube16>::new(schema.clone());
//! world.ensure_chunk(IVec3::ZERO);
//! let mut engine = LightEngine::new(LightConfig::default());
//! engine.light_chunks(&mut world, &channels, &Blocks, &[IVec3::ZERO]);
//! let mut ship = Volume::<Cube16>::new(schema);
//! ship.set(block, IVec3::new(0, 0, 0), 1);
//! ship.set(block, IVec3::new(0, 1, 0), 2);
//!
//! let place = GridTransform::new(DVec3::new(8.0, 8.0, 8.0), DQuat::from_rotation_y(0.7));
//! let mut light = GridLight::new(LightConfig::default());
//! let mut host = VolumeHost::new(&mut world, &mut engine, &channels, &Blocks);
//! light_grids(
//!     &mut host,
//!     GridPlace::default(),
//!     &mut [LitGrid {
//!         id: GridId(7),
//!         light: &mut light,
//!         volume: &ship,
//!         block,
//!         props: &Blocks,
//!         place: GridPlace::new(place, 1.0),
//!     }],
//! );
//! // The lamp shines on the world around it, the plank shades it.
//! assert!(world.get(channels.block_light[0], IVec3::new(8, 9, 11)) > 9);
//! assert!(world.get(channels.sky_light.unwrap(), IVec3::new(8, 7, 8)) < 15);
//! // And the plank is lit from below by the world's sky light.
//! assert!(light.level(IVec3::new(0, -1, 0)).unwrap()[3] > 12);
//! ```
use crate::covered::{CoveredCell, LightOverlay, slot, sort};
use crate::light::{LightChannels, LightConfig, LightEngine, LightKind, LightProperties};
use quasar_math::{DMat3, DVec3, IVec3, UVec3};
use quasar_voxel::{
    ChannelId, ChunkLayout, Cube16, Cursor, Face, FieldRules, FxHashMap, GridId, GridTransform,
    LevelField, LightBrick, Propagator, Raw, Value, Volume,
};
use std::collections::BTreeSet;
use std::marker::PhantomData;

/// Where a grid is, and how large its cells are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridPlace {
    pub transform: GridTransform,
    /// World metres per cell.
    pub cell_size: f64,
}

impl Default for GridPlace {
    fn default() -> Self {
        Self::new(GridTransform::default(), 1.0)
    }
}

impl GridPlace {
    pub fn new(transform: GridTransform, cell_size: f64) -> Self {
        Self {
            transform,
            cell_size,
        }
    }

    /// The cell a point of the world is in.
    pub fn cell_at(&self, point: DVec3) -> IVec3 {
        let turned = self.transform.rotation.inverse() * (point - self.transform.position);
        (turned / self.cell_size).floor().as_ivec3()
    }
}

/// The grid that others are in, as [`light_grids`] sees it.
///
/// Light is red, green, blue and sky light, up to the
/// [`max_level`](LightConfig::max_level) of the grids; white light is the
/// same in all three colors.
pub trait LightHost {
    type Layout: ChunkLayout;
    /// What the other grids cover. The host's light rules have to count it
    /// in: the opacity as well as the emission.
    fn covered(&mut self) -> &mut LightOverlay;
    /// Updates the light around `cells`: what covers them changed.
    fn relight(&mut self, cells: &[IVec3]);
    /// A number that is another one after the light in `chunk` changed, or
    /// `None` when it isn't loaded.
    fn revision(&self, chunk: IVec3) -> Option<u64>;
    /// The light in `cell`; `None` when it isn't loaded.
    fn light(&mut self, cell: IVec3) -> Option<[u8; 4]>;
    /// Which kinds of light can't get into `cell`, because of its block or
    /// what covers it.
    fn stops_light(&mut self, cell: IVec3) -> [bool; 4];
    /// The light where nothing is loaded: full sky light by default.
    fn outside(&self) -> [u8; 4] {
        [0, 0, 0, u8::MAX]
    }
}

/// Space with no blocks but those of the grids in it, as [`LightHost`]:
/// the light is the same everywhere. Ships don't shade or light each other
/// there. For that, use a [`VolumeHost`] with chunks around them.
#[derive(Clone, Debug)]
pub struct OpenSpace {
    /// Red, green, blue and sky light.
    pub light: [u8; 4],
    covered: LightOverlay,
}

impl OpenSpace {
    pub fn new(light: [u8; 4]) -> Self {
        Self {
            light,
            covered: LightOverlay::new(),
        }
    }
}

impl Default for OpenSpace {
    /// In full sky light.
    fn default() -> Self {
        Self::new([0, 0, 0, u8::MAX])
    }
}

impl LightHost for OpenSpace {
    type Layout = Cube16;
    fn covered(&mut self) -> &mut LightOverlay {
        &mut self.covered
    }
    fn relight(&mut self, _: &[IVec3]) {}
    fn revision(&self, _: IVec3) -> Option<u64> {
        None
    }
    fn light(&mut self, _: IVec3) -> Option<[u8; 4]> {
        None
    }
    fn stops_light(&mut self, _: IVec3) -> [bool; 4] {
        [false; 4]
    }
    fn outside(&self) -> [u8; 4] {
        self.light
    }
}

/// A volume lit by a [`LightEngine`], as [`LightHost`].
pub struct VolumeHost<'a, L: ChunkLayout, P> {
    pub volume: &'a mut Volume<L>,
    pub engine: &'a mut LightEngine,
    pub channels: &'a LightChannels,
    pub props: &'a P,
    /// The light where nothing is loaded: full sky light if there is a sky.
    pub outside: [u8; 4],
    /// Chunks whose light changed (or that of a cell next to them), as
    /// [`LightStats::dirty`](crate::LightStats::dirty).
    pub dirty: Vec<IVec3>,
    cursor: Cursor,
}

impl<'a, L: ChunkLayout, P: LightProperties> VolumeHost<'a, L, P> {
    pub fn new(
        volume: &'a mut Volume<L>,
        engine: &'a mut LightEngine,
        channels: &'a LightChannels,
        props: &'a P,
    ) -> Self {
        let sky = if engine.config.sky.is_some() {
            engine.config.max_level
        } else {
            0
        };
        Self {
            volume,
            engine,
            channels,
            props,
            outside: [0, 0, 0, sky],
            dirty: Vec::new(),
            cursor: Cursor::default(),
        }
    }
}

impl<L: ChunkLayout, P: LightProperties> LightHost for VolumeHost<'_, L, P> {
    type Layout = L;
    fn covered(&mut self) -> &mut LightOverlay {
        &mut self.engine.covered
    }
    fn relight(&mut self, cells: &[IVec3]) {
        let stats = self
            .engine
            .on_edit(self.volume, self.channels, self.props, cells);
        self.dirty.extend(stats.dirty());
        sort(&mut self.dirty);
    }
    fn revision(&self, chunk: IVec3) -> Option<u64> {
        self.volume.chunk(chunk).map(|c| c.revision())
    }
    fn light(&mut self, cell: IVec3) -> Option<[u8; 4]> {
        let mut read =
            |channel: ChannelId<u8>| self.volume.get_loaded_with(&mut self.cursor, channel, cell);
        let blocks = &self.channels.block_light[..];
        let first = match blocks.first() {
            Some(first) => read(*first)?,
            None => 0,
        };
        let mut out = [first, first, first, 0];
        for (out, channel) in out[..3].iter_mut().zip(blocks).skip(1) {
            *out = read(*channel)?;
        }
        if let Some(sky) = self.channels.sky_light {
            out[3] = read(sky)?;
        } else if blocks.is_empty() && !self.volume.contains(L::chunk_of(cell)) {
            return None;
        }
        Some(out)
    }
    fn stops_light(&mut self, cell: IVec3) -> [bool; 4] {
        let config = &self.engine.config;
        let block = self
            .volume
            .get_with(&mut self.cursor, self.channels.block, cell);
        let covered = self.engine.covered.get(cell).unwrap_or_default();
        std::array::from_fn(|i| {
            let light = if i == 3 {
                LightKind::Sky
            } else {
                LightKind::Block(i.min(config.block_channels.saturating_sub(1)))
            };
            self.props.opacity(block, light).max(covered.opacity[i]) >= config.max_level
        })
    }
    fn outside(&self) -> [u8; 4] {
        self.outside
    }
}

/// One of the grids in [`light_grids`]. `T` is how it stores its blocks.
pub struct LitGrid<'a, L: ChunkLayout, T> {
    /// Another one for each grid in a host.
    pub id: GridId,
    pub light: &'a mut GridLight<L>,
    pub volume: &'a Volume<L>,
    pub block: ChannelId<T>,
    /// Asked once for each kind of block.
    pub props: &'a dyn LightProperties,
    pub place: GridPlace,
}

/// What one [`light_grids`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridLightStats {
    /// Cells of the host that other grids cover, or don't cover any more.
    pub covered: usize,
    /// Grids that looked for new light around them.
    pub grids: usize,
    /// Cells of those that got other light.
    pub changed: usize,
}

/// Brings the light of `host` and of the `grids` in it up to date: see
/// [the module](self). Take grids that are gone out with
/// [`GridLight::remove`].
pub fn light_grids<H: LightHost, L: ChunkLayout, T: Value>(
    host: &mut H,
    host_place: GridPlace,
    grids: &mut [LitGrid<'_, L, T>],
) -> GridLightStats {
    let mut stats = GridLightStats::default();
    let mut cells = Vec::new();
    for grid in grids.iter_mut() {
        grid.light.read(grid.volume, grid.block, grid.props);
        if grid.light.follow(host_place, grid.place) {
            let covers = grid.light.covers();
            cells.extend(host.covered().cover(grid.id, covers));
        }
    }
    sort(&mut cells);
    if !cells.is_empty() {
        host.relight(&cells);
        stats.covered = cells.len();
    }
    for grid in grids {
        if let Some(changed) = grid.light.receive(host) {
            stats.grids += 1;
            stats.changed += changed;
        }
    }
    stats
}

/// What a kind of block does to light.
#[derive(Clone, Copy, Debug, Default)]
struct Kind {
    cell: CoveredCell,
    /// Bit for each side that light doesn't cross.
    sides: u8,
    /// The volume's default block, which has no faces to light.
    air: bool,
    /// No light gets in.
    blocked: bool,
}

/// The kind of the cells that hold no light: those of chunks that are not
/// there, except next to blocks.
const OUT: u16 = u16::MAX;

/// Light in a chunk of cells.
struct Brick {
    at: IVec3,
    /// The number of each cell's [`Kind`], or [`OUT`].
    kinds: Vec<u16>,
    levels: Vec<[u8; 4]>,
    /// The light from the host.
    received: Vec<[u8; 4]>,
    /// The volume's chunk when it was read; `None` if it has none here.
    revision: Option<u64>,
    /// The box around all that isn't air.
    solid: Option<(IVec3, IVec3)>,
    /// The host's chunks that light came from.
    seen: Vec<(IVec3, Option<u64>)>,
    /// Its cells changed since it last looked for light.
    stale: bool,
}

/// From a grid's cells to the host's, and back.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Relative {
    offset: DVec3,
    turn: DMat3,
    back: DMat3,
    /// The size of a cell in cells of the host.
    scale: f64,
}

impl Relative {
    fn new(host: &GridPlace, grid: &GridPlace) -> Self {
        let turned = host.transform.rotation.inverse();
        let scale = grid.cell_size / host.cell_size;
        let rotation = DMat3::from_quat((turned * grid.transform.rotation).normalize());
        Self {
            offset: turned * (grid.transform.position - host.transform.position) / host.cell_size,
            turn: rotation * scale,
            back: rotation.transpose() * scale.recip(),
            scale,
        }
    }
    fn in_host(&self, p: DVec3) -> DVec3 {
        self.offset + self.turn * p
    }
    fn in_grid(&self, p: DVec3) -> DVec3 {
        self.back * (p - self.offset)
    }
    /// The host's cells around a box of cells, both ends included.
    fn host_box(&self, min: IVec3, max: IVec3) -> (IVec3, IVec3) {
        let (min, max) = (min.as_dvec3(), (max + 1).as_dvec3());
        let middle = self.in_host((min + max) / 2.0);
        let half = (max - min) / 2.0;
        let reach = self.turn.x_axis.abs() * half.x
            + self.turn.y_axis.abs() * half.y
            + self.turn.z_axis.abs() * half.z;
        let cell = |p: DVec3| p.floor().as_ivec3();
        (cell(middle - reach), cell(middle + reach))
    }
}

fn middle(cell: IVec3) -> DVec3 {
    cell.as_dvec3() + 0.5
}

/// The light in the cells of one grid among others: see [`light_grids`].
///
/// It has the light of every cell in the volume's chunks and of the cells
/// next to blocks at their edges, in the grid's own cells, apart from the
/// volume. [`brick`](Self::brick) is what a renderer takes.
pub struct GridLight<L: ChunkLayout> {
    config: LightConfig,
    /// How far a cell may move, in cells of the host, before the light is
    /// worked out again (0.25 at first). A grid that comes to rest always
    /// gets the light of the place where it is.
    pub slack: f64,
    kinds: Vec<Kind>,
    numbers: FxHashMap<u32, u16>,
    bricks: Vec<Brick>,
    index: FxHashMap<IVec3, u32>,
    /// Cells whose block changed.
    edited: Vec<IVec3>,
    /// All light has to be worked out from nothing.
    fresh: bool,
    propagator: Propagator,
    changed: BTreeSet<[i32; 3]>,
    /// Where the grid was at the last call, and where it was lit.
    last: Option<(GridPlace, GridPlace)>,
    lit: Option<Relative>,
    place: GridPlace,
    moved: bool,
    layout: PhantomData<L>,
}

impl<L: ChunkLayout> std::fmt::Debug for GridLight<L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GridLight")
            .field("chunks", &self.bricks.len())
            .field("place", &self.place)
            .finish_non_exhaustive()
    }
}

impl<L: ChunkLayout> GridLight<L> {
    /// Light with the levels, the step, the colors and the order of
    /// `config`: the host's, usually. Of its sky only whether there is one
    /// matters: sky light comes from the host.
    pub fn new(config: LightConfig) -> Self {
        Self {
            config,
            slack: 0.25,
            kinds: Vec::new(),
            numbers: FxHashMap::default(),
            bricks: Vec::new(),
            index: FxHashMap::default(),
            edited: Vec::new(),
            fresh: true,
            propagator: Propagator::new(config.order),
            changed: BTreeSet::new(),
            last: None,
            lit: None,
            place: GridPlace::default(),
            moved: false,
            layout: PhantomData,
        }
    }

    pub fn config(&self) -> &LightConfig {
        &self.config
    }

    /// Red, green, blue and sky light of a cell, or `None` where there is
    /// none kept. White light is in all three colors.
    pub fn level(&self, cell: IVec3) -> Option<[u8; 4]> {
        let (brick, i) = self.find(cell)?;
        (brick.kinds[i] != OUT).then(|| self.colors(brick.levels[i]))
    }

    /// The light at a point of the world, for something that is in the grid
    /// but no block of it: a character on deck. `None` where the grid has
    /// no open cell; the host's light is right there.
    pub fn light_at(&self, point: DVec3) -> Option<[u8; 4]> {
        let cell = self.place.cell_at(point);
        let (brick, i) = self.find(cell)?;
        let open = brick.kinds[i] != OUT && !self.is_blocked(brick.kinds[i]);
        open.then(|| self.colors(brick.levels[i]))
    }

    /// The chunks of the volume whose [`brick`](Self::brick) is another one
    /// than when this was last called, sorted. Chunks that are gone are in
    /// it too.
    pub fn take_changed(&mut self) -> Vec<IVec3> {
        let changed = std::mem::take(&mut self.changed);
        changed.into_iter().map(IVec3::from).collect()
    }

    /// The light in and around a chunk, for a renderer; `None` if the
    /// volume had no such chunk.
    pub fn brick(&self, chunk: IVec3) -> Option<LightBrick> {
        self.bricks[*self.index.get(&chunk)? as usize].revision?;
        let around: [Option<&Brick>; 27] = std::array::from_fn(|i| {
            let i = i as i32;
            let at = chunk + IVec3::new(i % 3, i / 3 % 3, i / 9) - 1;
            self.index.get(&at).map(|n| &self.bricks[*n as usize])
        });
        let edge = L::EDGE as i32;
        Some(LightBrick::from_fn(L::EDGE as u32, |cell| {
            let side = |v: i32| (v >= 0) as i32 + (v >= edge) as i32;
            let n = side(cell.x) + side(cell.y) * 3 + side(cell.z) * 9;
            let i = L::index_of(cell.rem_euclid(IVec3::splat(edge)).as_uvec3());
            match around[n as usize] {
                Some(b) if b.kinds[i] != OUT => LightBrick::pack(
                    self.colors(b.levels[i]),
                    self.config.max_level,
                    self.is_blocked(b.kinds[i]),
                ),
                _ => LightBrick::BLOCKED,
            }
        }))
    }

    /// Takes the grid out of `host`, with its shadows and lamps. Do this
    /// before it is forgotten, or moved to another host.
    pub fn remove<H: LightHost>(&mut self, id: GridId, host: &mut H) {
        let cells = host.covered().uncover(id);
        if !cells.is_empty() {
            host.relight(&cells);
        }
        (self.last, self.lit) = (None, None);
        for brick in &mut self.bricks {
            brick.seen.clear();
        }
    }

    fn find(&self, cell: IVec3) -> Option<(&Brick, usize)> {
        let slot = *self.index.get(&L::chunk_of(cell))?;
        let brick = &self.bricks[slot as usize];
        Some((brick, L::index_of(L::local_of(cell))))
    }

    fn colors(&self, l: [u8; 4]) -> [u8; 4] {
        if self.config.block_channels < 2 {
            [l[0], l[0], l[0], l[3]]
        } else {
            l
        }
    }

    /// The kinds of light there are.
    fn lights(&self) -> impl Iterator<Item = LightKind> + use<L> {
        let sky = self.config.sky.map(|_| LightKind::Sky);
        let blocks = self.config.block_channels.min(3);
        (0..blocks).map(LightKind::Block).chain(sky)
    }

    /// Whether no light gets into a cell of this kind.
    fn is_blocked(&self, kind: u16) -> bool {
        self.kinds[usize::from(kind)].blocked
    }

    fn number(&mut self, id: u32, props: &dyn LightProperties) -> u16 {
        if let Some(n) = self.numbers.get(&id) {
            return *n;
        }
        let sides = Face::ALL.into_iter().filter(|_| props.has_face_blocking());
        let sides = sides.filter(|f| props.blocks_face(id, *f));
        let block = |i: usize| i.min(self.config.block_channels.saturating_sub(1));
        let cell = CoveredCell {
            opacity: std::array::from_fn(|i| {
                let light = if i == 3 {
                    LightKind::Sky
                } else {
                    LightKind::Block(block(i))
                };
                props.opacity(id, light)
            }),
            emission: std::array::from_fn(|i| {
                props.emission(id, block(i)).min(self.config.max_level)
            }),
        };
        let max = self.config.max_level;
        let kind = Kind {
            blocked: self.lights().all(|l| cell.opacity(l) >= max),
            cell,
            sides: sides.fold(0, |bits, f| bits | 1 << f.index()),
            // The first one asked for is the default block.
            air: self.kinds.is_empty(),
        };
        let n = self.kinds.len().min(usize::from(OUT) - 1) as u16;
        self.kinds.push(kind);
        self.numbers.insert(id, n);
        n
    }

    // ── The grid's blocks ──────────────────────────────────────────────

    /// Takes in what changed in the volume.
    fn read<T: Value>(
        &mut self,
        volume: &Volume<L>,
        block: ChannelId<T>,
        props: &dyn LightProperties,
    ) {
        if self.kinds.is_empty() {
            self.number(volume.default_raw(block.index()), props);
        }
        let known = |s: &Self, at: IVec3| {
            let n = *s.index.get(&at)?;
            s.bricks[n as usize].revision
        };
        let coords = volume.chunk_coords();
        let had = self.bricks.iter().filter(|b| b.revision.is_some()).count();
        let mut other_chunks = had != coords.len();
        let mut other_edges = false;
        for at in &coords {
            let chunk = volume.chunk(*at).expect("listed");
            let revision = Some(chunk.revision());
            let before = known(self, *at);
            if before == revision {
                continue;
            }
            other_chunks |= before.is_none();
            let kinds: Vec<u16> = match chunk.storage(block).uniform() {
                Some(id) => vec![self.number(id.to_u32(), props); L::VOLUME],
                None => (0..L::VOLUME)
                    .map(|i| self.number(chunk.get_index(block, i).to_raw().to_u32(), props))
                    .collect(),
            };
            let slot = self.slot(*at);
            let brick = &self.bricks[slot];
            if before.is_some() && brick.kinds == kinds {
                self.bricks[slot].revision = revision;
                continue;
            }
            let last = L::EDGE as u32 - 1;
            let origin = L::origin(*at);
            let mut solid: Option<(IVec3, IVec3)> = None;
            for (i, (new, old)) in kinds.iter().zip(&brick.kinds).enumerate() {
                let is_air = self.kinds[usize::from(*new)].air;
                if is_air && new == old {
                    continue;
                }
                let local = L::local(i);
                let cell = origin + local.as_ivec3();
                if !is_air {
                    let (lo, hi) = solid.unwrap_or((cell, cell));
                    solid = Some((lo.min(cell), hi.max(cell)));
                }
                if new != old {
                    self.edited.push(cell);
                    let edge = |v: UVec3| v.min_element() == 0 || v.max_element() == last;
                    other_edges |= edge(local);
                }
            }
            let brick = &mut self.bricks[slot];
            brick.kinds = kinds;
            brick.solid = solid;
            brick.revision = revision;
            brick.stale = true;
        }
        if other_chunks {
            // Those that are gone, and the cells around the rest.
            let gone = self.bricks.iter().filter(|b| b.revision.is_some());
            let gone = gone.map(|b| b.at).filter(|at| !volume.contains(*at));
            self.changed.extend(gone.map(|at| at.to_array()));
            self.bricks
                .retain(|b| b.revision.is_none() || volume.contains(b.at));
            self.reindex();
        }
        if other_chunks || other_edges {
            self.read_edges(volume);
        }
    }

    fn slot(&mut self, at: IVec3) -> usize {
        if let Some(slot) = self.index.get(&at) {
            return *slot as usize;
        }
        self.bricks.push(Brick {
            at,
            kinds: vec![OUT; L::VOLUME],
            levels: vec![[0; 4]; L::VOLUME],
            received: vec![[0; 4]; L::VOLUME],
            revision: None,
            solid: None,
            seen: Vec::new(),
            stale: true,
        });
        // Its cells were not lit before.
        self.fresh = true;
        self.index.insert(at, self.bricks.len() as u32 - 1);
        self.bricks.len() - 1
    }

    fn reindex(&mut self) {
        let at = self.bricks.iter().enumerate();
        self.index = at.map(|(i, b)| (b.at, i as u32)).collect();
        self.fresh = true;
    }

    /// Finds the cells next to blocks that are in no chunk: faces there
    /// need light too.
    fn read_edges(&mut self, volume: &Volume<L>) {
        let last = L::EDGE as i32 - 1;
        let mut cells: FxHashMap<IVec3, BTreeSet<u16>> = FxHashMap::default();
        for brick in self.bricks.iter().filter(|b| b.solid.is_some()) {
            let around = (0..27).map(|i| IVec3::new(i % 3, i / 3 % 3, i / 9) - 1);
            let missing: Vec<IVec3> = around.filter(|d| !volume.contains(brick.at + *d)).collect();
            if missing.is_empty() {
                continue;
            }
            let origin = L::origin(brick.at);
            let border = |v: i32| v == 0 || v == last;
            for (i, kind) in brick.kinds.iter().enumerate() {
                let l = L::local(i).as_ivec3();
                if !(border(l.x) || border(l.y) || border(l.z))
                    || self.kinds[usize::from(*kind)].air
                {
                    continue;
                }
                for d in &missing {
                    // The cells around this one that are in that chunk.
                    let near = |v: i32, d: i32| match d {
                        -1 => (v == 0).then_some(-1..=-1),
                        1 => (v == last).then_some(1..=1),
                        _ => Some((if v == 0 { 0 } else { -1 })..=(if v == last { 0 } else { 1 })),
                    };
                    let (Some(x), Some(y), Some(z)) =
                        (near(l.x, d.x), near(l.y, d.y), near(l.z, d.z))
                    else {
                        continue;
                    };
                    let list = cells.entry(brick.at + *d).or_default();
                    for dz in z {
                        for dy in y.clone() {
                            for dx in x.clone() {
                                let to = origin + l + IVec3::new(dx, dy, dz);
                                list.insert(L::index_of(L::local_of(to)) as u16);
                            }
                        }
                    }
                }
            }
        }
        let kinds = |list: &BTreeSet<u16>| {
            let mut kinds = vec![OUT; L::VOLUME];
            for i in list {
                kinds[usize::from(*i)] = 0;
            }
            kinds
        };
        let edges = self.bricks.iter().filter(|b| b.revision.is_none());
        let same = edges.clone().count() == cells.len()
            && edges
                .into_iter()
                .all(|b| cells.get(&b.at).is_some_and(|list| b.kinds == kinds(list)));
        if same {
            return;
        }
        self.bricks.retain(|b| b.revision.is_some());
        self.reindex();
        let mut chunks: Vec<IVec3> = cells.keys().copied().collect();
        sort(&mut chunks);
        for at in chunks {
            let slot = self.slot(at);
            self.bricks[slot].kinds = kinds(&cells[&at]);
        }
    }

    // ── What it does to the host ───────────────────────────────────────

    /// Notes where the grid is. Returns whether what it covers may be
    /// something else now.
    fn follow(&mut self, host: GridPlace, place: GridPlace) -> bool {
        let rests = self.last == Some((host, place));
        self.last = Some((host, place));
        self.place = place;
        let now = Relative::new(&host, &place);
        self.moved = match &self.lit {
            Some(lit) if *lit == now => false,
            Some(lit) => rests || lit.scale != now.scale || self.strays(lit, &now),
            None => true,
        };
        if self.moved {
            self.lit = Some(now);
        }
        self.moved || self.fresh || self.bricks.iter().any(|b| b.stale)
    }

    /// Whether any corner is further than the slack from where it was.
    fn strays(&self, from: &Relative, to: &Relative) -> bool {
        let corners = self.bricks.iter().map(|b| L::origin(b.at));
        let Some((min, max)) = corners
            .map(|lo| (lo, lo + L::EDGE as i32))
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        else {
            return true;
        };
        (0..8).any(|i| {
            let side = |bit: i32, lo: i32, hi: i32| if i & bit == 0 { lo } else { hi };
            let corner = IVec3::new(
                side(1, min.x, max.x),
                side(2, min.y, max.y),
                side(4, min.z, max.z),
            );
            let corner = corner.as_dvec3();
            from.in_host(corner).distance(to.in_host(corner)) > self.slack
        })
    }

    /// The host's cells that the grid's blocks are in.
    fn covers(&self) -> FxHashMap<IVec3, CoveredCell> {
        let mut covers: FxHashMap<IVec3, CoveredCell> = FxHashMap::default();
        let Some(at) = &self.lit else {
            return covers;
        };
        // Small cells: look at several points in each of the host's. A
        // wall one cell thick goes through one layer of them.
        let points = (at.scale.recip() - 1e-6).ceil().clamp(1.0, 4.0) as i32;
        let share = points * points;
        for brick in &self.bricks {
            let Some((min, max)) = brick.solid else {
                continue;
            };
            let (from, to) = at.host_box(min, max);
            for z in from.z..=to.z {
                for y in from.y..=to.y {
                    for x in from.x..=to.x {
                        let cell = IVec3::new(x, y, z);
                        let found = if points == 1 {
                            let own = at.in_grid(middle(cell)).floor().as_ivec3();
                            if L::chunk_of(own) != brick.at {
                                continue;
                            }
                            let kind = brick.kinds[L::index_of(L::local_of(own))];
                            self.kinds[usize::from(kind)].cell
                        } else if covers.contains_key(&cell) {
                            continue;
                        } else {
                            self.around(at, cell, points, share)
                        };
                        if found != CoveredCell::default() {
                            covers.insert(cell, found);
                        }
                    }
                }
            }
        }
        self.add_lamps(at, &mut covers);
        covers
    }

    /// What is at `points`³ points in a cell of the host. It counts where
    /// it is at `share` of them.
    fn around(&self, at: &Relative, cell: IVec3, points: i32, share: i32) -> CoveredCell {
        let mut found = CoveredCell::default();
        let mut count = 0;
        for i in 0..points.pow(3) {
            let p = IVec3::new(i % points, i / points % points, i / points.pow(2));
            let p = cell.as_dvec3() + (p.as_dvec3() + 0.5) / f64::from(points);
            let own = at.in_grid(p).floor().as_ivec3();
            let Some((brick, i)) = self.find(own) else {
                continue;
            };
            if brick.kinds[i] == OUT {
                continue;
            }
            let kind = &self.kinds[usize::from(brick.kinds[i])];
            if kind.cell.opacity != [0; 4] {
                count += 1;
                found = found.and(CoveredCell {
                    emission: [0; 3],
                    ..kind.cell
                });
            }
        }
        if count >= share {
            found
        } else {
            CoveredCell::default()
        }
    }

    /// Each lamp shines from the cell of the host that its middle is in,
    /// or, if there is a wall in the middle of that, from one beside it on
    /// the lamp's side.
    fn add_lamps(&self, at: &Relative, covers: &mut FxHashMap<IVec3, CoveredCell>) {
        for brick in self.bricks.iter().filter(|b| b.solid.is_some()) {
            let lit = |k: &u16| *k != OUT && self.kinds[usize::from(*k)].cell.emission != [0; 3];
            for (i, kind) in brick.kinds.iter().enumerate().filter(|(_, k)| lit(k)) {
                let cell = L::origin(brick.at) + L::local(i).as_ivec3();
                let home = at.in_host(middle(cell)).floor().as_ivec3();
                let to = if self.is_beside(&self.bricks, at, home, cell) {
                    home
                } else {
                    let beside = Face::ALL.map(|f| home + f.normal());
                    let beside = beside
                        .into_iter()
                        .filter(|c| self.is_beside(&self.bricks, at, *c, cell));
                    let lamp = at.in_host(middle(cell));
                    beside
                        .min_by(|a, b| {
                            let far = |c: &IVec3| middle(*c).distance_squared(lamp);
                            far(a).total_cmp(&far(b))
                        })
                        .unwrap_or(home)
                };
                let entry = covers.entry(to).or_default();
                *entry = entry.and(CoveredCell {
                    emission: self.kinds[usize::from(*kind)].cell.emission,
                    ..CoveredCell::default()
                });
            }
        }
    }

    // ── What the host does to it ───────────────────────────────────────

    /// Takes in the light around it. Returns how many cells got other
    /// light, or `None` when there was nothing to look for.
    fn receive<H: LightHost>(&mut self, host: &mut H) -> Option<usize> {
        let at = self.lit?;
        let outside = self.taken(host.outside());
        let mut news: [Vec<IVec3>; 4] = Default::default();
        let mut looked = false;
        let mut bricks = std::mem::take(&mut self.bricks);
        for n in 0..bricks.len() {
            let brick = &bricks[n];
            let up_to_date = !self.moved
                && !brick.stale
                && !brick.seen.is_empty()
                && brick.seen.iter().all(|(c, r)| host.revision(*c) == *r);
            if up_to_date {
                continue;
            }
            looked = true;
            // One further, for the light beside walls.
            let min = L::origin(brick.at);
            let (from, to) = at.host_box(min, min + L::EDGE as i32 - 1);
            let from = H::Layout::chunk_of(from - 1);
            let to = H::Layout::chunk_of(to + 1);
            let mut seen = std::mem::take(&mut bricks[n].seen);
            seen.clear();
            for z in from.z..=to.z {
                for y in from.y..=to.y {
                    for x in from.x..=to.x {
                        let chunk = IVec3::new(x, y, z);
                        seen.push((chunk, host.revision(chunk)));
                    }
                }
            }
            let nothing_there = seen.iter().all(|(_, r)| r.is_none());
            let mut received = std::mem::take(&mut bricks[n].received);
            for (i, old) in received.iter_mut().enumerate() {
                let kind = bricks[n].kinds[i];
                let new = if kind == OUT || self.is_blocked(kind) {
                    [0; 4]
                } else if nothing_there {
                    outside
                } else {
                    let cell = min + L::local(i).as_ivec3();
                    self.look(&bricks, host, &at, cell, outside)
                };
                if new != *old {
                    let cell = min + L::local(i).as_ivec3();
                    for light in self.lights().map(slot) {
                        if new[light] != old[light] {
                            news[light].push(cell);
                        }
                    }
                    *old = new;
                }
            }
            let brick = &mut bricks[n];
            (brick.received, brick.seen, brick.stale) = (received, seen, false);
        }
        self.bricks = bricks;
        self.moved = false;
        let edited = std::mem::take(&mut self.edited);
        let fresh = std::mem::take(&mut self.fresh);
        if !looked && !fresh && edited.is_empty() {
            return None;
        }
        Some(self.spread(news, &edited, fresh))
    }

    /// The host's light, as this grid has it: white light from colored is as
    /// bright as its brightest color.
    #[inline]
    fn taken(&self, light: [u8; 4]) -> [u8; 4] {
        let [r, g, b, sky] = light.map(|l| l.min(self.config.max_level));
        if self.config.block_channels < 2 {
            [r.max(g).max(b), g, b, sky]
        } else {
            [r, g, b, sky]
        }
    }

    /// The host's light at the middle of `cell`.
    #[inline]
    fn look<H: LightHost>(
        &self,
        bricks: &[Brick],
        host: &mut H,
        at: &Relative,
        cell: IVec3,
        outside: [u8; 4],
    ) -> [u8; 4] {
        let home = at.in_host(middle(cell)).floor().as_ivec3();
        let Some(light) = host.light(home) else {
            return outside;
        };
        let mut light = self.taken(light);
        // Is a wall in the middle of the host's cell? The light is that of
        // a cell beside it on this side of the wall, then.
        let dark = self.lights().any(|l| light[slot(l)] == 0);
        if dark && at.in_grid(middle(home)).floor().as_ivec3() != cell {
            let stops = host.stops_light(home);
            if stops == [false; 4] {
                return light;
            }
            for face in Face::ALL {
                let there = home + face.normal();
                if !self.is_beside(bricks, at, there, cell) {
                    continue;
                }
                let more = host.light(there).map_or(outside, |l| self.taken(l));
                for i in (0..4).filter(|i| stops[*i]) {
                    light[i] = light[i].max(more[i]);
                }
            }
        }
        light
    }

    /// Whether the middle of the host's cell `there` is in `cell`, or in
    /// an open cell right beside it: no wall is between the two.
    fn is_beside(&self, bricks: &[Brick], at: &Relative, there: IVec3, cell: IVec3) -> bool {
        let own = at.in_grid(middle(there)).floor().as_ivec3();
        if own == cell {
            return true;
        }
        let reach = at.scale.recip().ceil().max(1.0) as i32;
        if (own - cell).abs().element_sum() > reach {
            return false;
        }
        let Some(slot) = self.index.get(&L::chunk_of(own)) else {
            return true;
        };
        let kind = bricks[*slot as usize].kinds[L::index_of(L::local_of(own))];
        kind == OUT || !self.is_blocked(kind)
    }

    /// Spreads light from the cells in `news` (for each kind of light) and
    /// around `edited` ones, or everywhere.
    fn spread(&mut self, mut news: [Vec<IVec3>; 4], edited: &[IVec3], fresh: bool) -> usize {
        let mut changed = 0;
        let mut dirty = Vec::new();
        if fresh {
            for brick in &mut self.bricks {
                brick.levels.fill([0; 4]);
                dirty.push(brick.at);
            }
        }
        for light in self.lights() {
            let slot = slot(light);
            let mut cells = std::mem::take(&mut news[slot]);
            let rules = GridRules {
                config: &self.config,
                light,
            };
            let mut field = GridField::<L> {
                bricks: &mut self.bricks,
                index: &self.index,
                kinds: &self.kinds,
                slot,
                near: None,
                layout: PhantomData,
            };
            let stats = if fresh {
                let seeds = field.sources(&self.config);
                self.propagator.add_in(&mut field, &seeds, &rules)
            } else {
                cells.extend(edited);
                if cells.is_empty() {
                    continue;
                }
                sort(&mut cells);
                self.propagator.update_in(&mut field, &cells, &rules)
            };
            changed += stats.changed;
            dirty.extend(stats.dirty);
        }
        // A cell that light can't get into is drawn differently too.
        dirty.extend(edited.iter().flat_map(|c| {
            let near = Face::ALL.map(|f| L::chunk_of(*c + f.normal()));
            near.into_iter().chain([L::chunk_of(*c)])
        }));
        for at in dirty {
            let brick = self.index.get(&at).map(|n| &self.bricks[*n as usize]);
            if brick.is_some_and(|b| b.revision.is_some()) {
                self.changed.insert(at.to_array());
            }
        }
        changed
    }
}

/// One kind of light in the cells of a [`GridLight`].
struct GridField<'a, L> {
    bricks: &'a mut [Brick],
    index: &'a FxHashMap<IVec3, u32>,
    kinds: &'a [Kind],
    slot: usize,
    /// The brick looked at last.
    near: Option<(IVec3, u32)>,
    layout: PhantomData<L>,
}

impl<L: ChunkLayout> GridField<'_, L> {
    #[inline]
    fn find(&mut self, cell: IVec3) -> Option<(&mut Brick, usize)> {
        let at = L::chunk_of(cell);
        let slot = match self.near {
            Some((near, slot)) if near == at => slot,
            _ => {
                let slot = *self.index.get(&at)?;
                self.near = Some((at, slot));
                slot
            }
        };
        let i = L::index_of(L::local_of(cell));
        Some((&mut self.bricks[slot as usize], i))
    }

    #[inline]
    fn kind(&mut self, cell: IVec3) -> Option<Kind> {
        let (brick, i) = self.find(cell)?;
        let kind = brick.kinds[i];
        (kind != OUT).then(|| self.kinds[usize::from(kind)])
    }

    /// All cells that light starts from.
    fn sources(&self, config: &LightConfig) -> Vec<(IVec3, u8)> {
        let mut sources = Vec::new();
        for brick in self.bricks.iter() {
            for (i, kind) in brick.kinds.iter().enumerate().filter(|(_, k)| **k != OUT) {
                let own = &self.kinds[usize::from(*kind)].cell.emission;
                let own = own.get(self.slot).copied().unwrap_or(0);
                let level = own.max(brick.received[i][self.slot]).min(config.max_level);
                if level > 0 {
                    sources.push((L::origin(brick.at) + L::local(i).as_ivec3(), level));
                }
            }
        }
        sources
    }
}

impl<L: ChunkLayout> LevelField for GridField<'_, L> {
    type Layout = L;
    const CREATES_LAYERS: bool = false;
    #[inline]
    fn loaded(&mut self, chunk: IVec3) -> bool {
        self.index.contains_key(&chunk)
    }
    #[inline]
    fn get(&mut self, cell: IVec3) -> Option<u8> {
        let slot = self.slot;
        let (brick, i) = self.find(cell)?;
        (brick.kinds[i] != OUT).then(|| brick.levels[i][slot])
    }
    #[inline]
    fn set(&mut self, cell: IVec3, level: u8) -> Option<u8> {
        let slot = self.slot;
        let (brick, i) = self.find(cell)?;
        if brick.kinds[i] == OUT {
            return None;
        }
        Some(std::mem::replace(&mut brick.levels[i][slot], level))
    }
}

struct GridRules<'a> {
    config: &'a LightConfig,
    light: LightKind,
}

impl<L: ChunkLayout> FieldRules<GridField<'_, L>> for GridRules<'_> {
    fn max_level(&self) -> u8 {
        self.config.max_level
    }
    fn min_cost(&self) -> u8 {
        self.config.step.max(1)
    }
    #[inline]
    fn cost(&self, field: &mut GridField<'_, L>, to: IVec3, travel: Face) -> Option<u8> {
        let kind = field.kind(to)?;
        let opacity = kind.cell.opacity[field.slot];
        if opacity >= self.config.max_level || kind.sides & (1 << travel.opposite().index()) != 0 {
            return None;
        }
        let from = field.kind(to - travel.normal())?;
        (from.sides & (1 << travel.index()) == 0).then(|| opacity.max(self.config.step.max(1)))
    }
    fn emission(&self, field: &mut GridField<'_, L>, at: IVec3) -> u8 {
        let slot = field.slot;
        let Some(kind) = field.kind(at) else {
            return 0;
        };
        let own = kind.cell.emission(self.light);
        let received = field.find(at).map_or(0, |(b, i)| b.received[i][slot]);
        own.max(received).min(self.config.max_level)
    }
}
