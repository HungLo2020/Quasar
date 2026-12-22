//! Configurable light: block light in one or more colour channels, and an
//! optional sky.
//!
//! The game describes its rules with a [`LightConfig`] and its blocks with
//! [`LightProperties`]:
//!
//! * Levels run from 0 to [`LightConfig::max_level`] (at most 255; 15 fits
//!   nibble storage). Entering a cell costs `max(step, opacity)`; an opacity
//!   at or above the maximum stops light.
//! * Block light has one channel per colour (one for white light, three for
//!   RGB). Each block emits and filters each channel separately, so tinted
//!   glass can pass red and stop blue.
//! * A block can stop light on some of its sides only
//!   ([`LightProperties::blocks_face`]), such as a half wall or a slab.
//! * The sky ([`Sky`]) shines in from any of the six directions, from all
//!   around a planet ([`Up::Radial`]: each cell's sky is on its own up side),
//!   or there is none (caves, space, underworlds). Light enters at the
//!   world's bounds and wherever the cell above (on the sky's side) is in an
//!   unloaded chunk, so worlds need no fixed height. With
//!   [`Sky::keeps_full_strength`], full sky light travelling down through
//!   fully clear cells loses nothing (sunlit shafts).
//! * [`LightConfig::bounds`] optionally limits light to a box.
//! * [`LightConfig::order`] picks the queue discipline, so the update order is
//!   reproducible and can match a reference.
//! * [`LightEngine::covered`] holds what other grids, such as ships, put in
//!   the way of this one's light, and their lamps. See
//!   [`grid_light`](crate::grid_light).
//!
//! Only loaded chunks are touched. [`LightEngine::light_chunks`] lights new
//! chunks from their emitters, the sky and their loaded neighbors;
//! [`LightEngine::on_edit`] relights after blocks change.

use crate::covered::LightOverlay;
use quasar_math::IVec3;
use quasar_voxel::{
    ChannelId, ChunkLayout, Cursor, Face, LightBrick, PropagationRules, PropagationStats,
    Propagator, QueueDiscipline, Up, Volume,
};

/// Which light a property query is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LightKind {
    /// Block light channel `n` (0 for white light; 0, 1, 2 for RGB).
    Block(usize),
    /// Sky light.
    Sky,
}

/// Per-block light properties, from the game's block registry.
pub trait LightProperties: Send + Sync {
    /// Light lost entering the block, for `light`. 0 is clear; values at or
    /// above [`LightConfig::max_level`] stop light. The step cost
    /// ([`LightConfig::step`]) applies when this is smaller.
    fn opacity(&self, block: u32, light: LightKind) -> u8;
    /// Light the block emits into block light channel `channel`.
    fn emission(&self, block: u32, channel: usize) -> u8;
    /// Whether light cannot cross the block's `face` side (a slab's bottom,
    /// one side of a half wall). Only asked when
    /// [`has_face_blocking`](Self::has_face_blocking) is true.
    fn blocks_face(&self, block: u32, face: Face) -> bool {
        let _ = (block, face);
        false
    }
    /// Whether any block stops light on some sides only. When false (the
    /// default), propagation skips the per-face checks.
    fn has_face_blocking(&self) -> bool {
        false
    }
}

/// A sky shining into the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sky {
    /// Which side the sky is on: [`Up::Y`] for a sky above, a fixed face for
    /// a sun on one side, [`Up::Radial`] for the sky all around a planet.
    /// Sky light travels down, away from it.
    pub up: Up,
    /// Full sky light travelling down into a cell with opacity 0 keeps full
    /// strength, so open shafts stay fully lit all the way down. When false,
    /// sky light fades like block light.
    pub keeps_full_strength: bool,
}

impl Sky {
    /// A sky above the world (light travels down) whose shafts keep full
    /// strength.
    pub const ABOVE: Self = Self {
        up: Up::Y,
        keeps_full_strength: true,
    };

    /// A sky on the `side` face of the world with full-strength shafts.
    pub const fn on(side: Face) -> Self {
        Self {
            up: Up::Fixed(side),
            keeps_full_strength: true,
        }
    }

    /// The direction sky light travels at `cell`.
    pub fn travel(&self, cell: IVec3) -> Face {
        self.up.at(cell).opposite()
    }
}

/// A box of cells light stays in: `min` inclusive, `max` exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub min: IVec3,
    pub max: IVec3,
}

impl Bounds {
    pub const fn new(min: IVec3, max: IVec3) -> Self {
        Self { min, max }
    }
    /// Unbounded except for `min_y..max_y` (a world with a fixed height).
    pub const fn height(min_y: i32, max_y: i32) -> Self {
        Self {
            min: IVec3::new(i32::MIN, min_y, i32::MIN),
            max: IVec3::new(i32::MAX, max_y, i32::MAX),
        }
    }
    pub fn contains(&self, p: IVec3) -> bool {
        p.cmpge(self.min).all() && p.cmplt(self.max).all()
    }
}

/// A game's light rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightConfig {
    /// Brightest level (15 for nibble storage, up to 255).
    pub max_level: u8,
    /// Smallest cost of entering a cell (at least 1).
    pub step: u8,
    /// Block light channels: 1 for white light, 3 for RGB.
    pub block_channels: usize,
    /// The sky, if the world has one.
    pub sky: Option<Sky>,
    /// Cells outside these bounds never hold light. `None` is unbounded.
    pub bounds: Option<Bounds>,
    /// Visit order of the flood fill.
    pub order: QueueDiscipline,
}

impl Default for LightConfig {
    /// 16 levels (0 to 15), white block light, a sky above with full-strength
    /// shafts, no bounds, highest level first.
    fn default() -> Self {
        Self {
            max_level: 15,
            step: 1,
            block_channels: 1,
            sky: Some(Sky::ABOVE),
            bounds: None,
            order: QueueDiscipline::BucketFifo,
        }
    }
}

impl LightConfig {
    fn cost(&self, opacity: u8) -> Option<u8> {
        (opacity < self.max_level).then(|| opacity.max(self.step.max(1)))
    }

    fn inside(&self, p: IVec3) -> bool {
        self.bounds.is_none_or(|b| b.contains(p))
    }
}

/// The channels light is stored in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightChannels {
    /// The block id channel the properties are looked up by.
    pub block: ChannelId<u32>,
    /// One channel per block light colour.
    pub block_light: Vec<ChannelId<u8>>,
    /// Sky light, if the world has a sky.
    pub sky_light: Option<ChannelId<u8>>,
}

/// Propagation rules for one light channel, from a [`LightConfig`] and the
/// game's [`LightProperties`]. [`LightEngine`] uses these; games that drive a
/// [`Propagator`] themselves can too.
pub struct LightRules<'a, P> {
    pub config: &'a LightConfig,
    pub props: &'a P,
    pub block: ChannelId<u32>,
    pub kind: LightKind,
    /// What else is in the cells; `None` for only the blocks.
    pub covered: Option<&'a LightOverlay>,
}

impl<P: LightProperties> LightRules<'_, P> {
    #[inline]
    fn opacity<L: ChunkLayout>(&self, volume: &Volume<L>, cursor: &mut Cursor, at: IVec3) -> u8 {
        let own = self
            .props
            .opacity(volume.get_with(cursor, self.block, at), self.kind);
        self.with_covered(at, own)
    }

    /// `opacity` of the block at `at`, or of what covers it if that is more.
    #[inline]
    fn with_covered(&self, at: IVec3, opacity: u8) -> u8 {
        match self.covered.and_then(|c| c.get(at)) {
            Some(covered) => opacity.max(covered.opacity(self.kind)),
            None => opacity,
        }
    }

    /// Whether a side blocks light crossing from `to - travel` into `to`.
    #[inline]
    fn face_blocked<L: ChunkLayout>(
        &self,
        volume: &Volume<L>,
        cursor: &mut Cursor,
        to: IVec3,
        travel: Face,
    ) -> bool {
        if !self.props.has_face_blocking() {
            return false;
        }
        let from = to - travel.normal();
        self.props
            .blocks_face(volume.get_with(cursor, self.block, from), travel)
            || self
                .props
                .blocks_face(volume.get_with(cursor, self.block, to), travel.opposite())
    }

    /// Whether sky light enters `at` from outside: the next cell against the
    /// sky's direction is outside the bounds or in an unloaded chunk.
    pub fn is_sky_entry<L: ChunkLayout>(&self, volume: &Volume<L>, at: IVec3) -> bool {
        let Some(sky) = self.config.sky else {
            return false;
        };
        let up = at + sky.up.at(at).normal();
        self.config.inside(at) && (!self.config.inside(up) || !volume.contains(L::chunk_of(up)))
    }

    /// Sky light a cell receives from outside, if it is an entry cell.
    fn sky_entry<L: ChunkLayout>(&self, volume: &Volume<L>, cursor: &mut Cursor, at: IVec3) -> u8 {
        let Some(sky) = self.config.sky else {
            return 0;
        };
        if !self.is_sky_entry(volume, at) {
            return 0;
        }
        let block = volume.get_with(cursor, self.block, at);
        if self.props.has_face_blocking() && self.props.blocks_face(block, sky.up.at(at)) {
            return 0;
        }
        let opacity = self.with_covered(at, self.props.opacity(block, LightKind::Sky));
        let max = self.config.max_level;
        if sky.keeps_full_strength && opacity == 0 {
            max
        } else {
            self.config
                .cost(opacity)
                .map_or(0, |c| max.saturating_sub(c))
        }
    }
}

impl<L: ChunkLayout, P: LightProperties> PropagationRules<L> for LightRules<'_, P> {
    fn max_level(&self) -> u8 {
        self.config.max_level
    }

    #[inline]
    fn cost(&self, volume: &Volume<L>, cursor: &mut Cursor, to: IVec3, travel: Face) -> Option<u8> {
        self.cost_from(volume, cursor, to, travel, 0)
    }

    #[inline]
    fn cost_from(
        &self,
        volume: &Volume<L>,
        cursor: &mut Cursor,
        to: IVec3,
        travel: Face,
        level: u8,
    ) -> Option<u8> {
        if !self.config.inside(to) || self.face_blocked(volume, cursor, to, travel) {
            return None;
        }
        let opacity = self.opacity(volume, cursor, to);
        if let (LightKind::Sky, Some(sky)) = (self.kind, self.config.sky)
            && sky.keeps_full_strength
            && travel == sky.travel(to)
            && level == self.config.max_level
            && opacity == 0
        {
            return Some(0);
        }
        self.config.cost(opacity)
    }

    #[inline]
    fn emission(&self, volume: &Volume<L>, cursor: &mut Cursor, at: IVec3) -> u8 {
        match self.kind {
            LightKind::Block(channel) => {
                if !self.config.inside(at) {
                    return 0;
                }
                let covered = self.covered.and_then(|c| c.get(at));
                self.props
                    .emission(volume.get_with(cursor, self.block, at), channel)
                    .max(covered.map_or(0, |c| c.emission(self.kind)))
                    .min(self.config.max_level)
            }
            LightKind::Sky => self.sky_entry(volume, cursor, at),
        }
    }
}

/// Changes from one light operation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LightStats {
    /// All block light channels together.
    pub block: PropagationStats,
    pub sky: PropagationStats,
}

impl LightStats {
    /// Chunks whose light changed, sorted and deduplicated.
    pub fn dirty(&self) -> Vec<IVec3> {
        let mut dirty: Vec<IVec3> = self
            .block
            .dirty
            .iter()
            .chain(&self.sky.dirty)
            .copied()
            .collect();
        dirty.sort_by_key(|c| (c.x, c.y, c.z));
        dirty.dedup();
        dirty
    }
}

fn merge(into: &mut PropagationStats, from: PropagationStats) {
    into.changed += from.changed;
    into.dirty.extend(from.dirty);
    into.dirty.sort_by_key(|c| (c.x, c.y, c.z));
    into.dirty.dedup();
}

/// Block and sky light for one volume.
#[derive(Debug)]
pub struct LightEngine {
    pub config: LightConfig,
    /// What other grids put in this one's cells. After a change, relight
    /// the cells it returns with [`on_edit`](Self::on_edit).
    pub covered: LightOverlay,
    propagator: Propagator,
}

impl LightEngine {
    pub fn new(config: LightConfig) -> Self {
        Self {
            config,
            covered: LightOverlay::new(),
            propagator: Propagator::new(config.order),
        }
    }

    fn rules<'a, P>(
        &'a self,
        channels: &LightChannels,
        props: &'a P,
        kind: LightKind,
    ) -> LightRules<'a, P> {
        LightRules {
            config: &self.config,
            props,
            block: channels.block,
            kind,
            covered: (!self.covered.is_empty()).then_some(&self.covered),
        }
    }

    /// The (kind, channel) pairs to run, block channels first.
    fn kinds(&self, channels: &LightChannels) -> Vec<(LightKind, ChannelId<u8>)> {
        let mut kinds: Vec<_> = channels
            .block_light
            .iter()
            .take(self.config.block_channels)
            .enumerate()
            .map(|(i, &c)| (LightKind::Block(i), c))
            .collect();
        if self.config.sky.is_some()
            && let Some(sky) = channels.sky_light
        {
            kinds.push((LightKind::Sky, sky));
        }
        kinds
    }

    /// Lights newly loaded chunks (in coordinate order): emitters, the sky,
    /// and light flowing in from loaded neighbors. Loading a chunk on the sky
    /// side of a lit chunk also takes back the sky light that chunk had been
    /// receiving through the gap.
    pub fn light_chunks<L: ChunkLayout, P: LightProperties>(
        &mut self,
        volume: &mut Volume<L>,
        channels: &LightChannels,
        props: &P,
        chunks: &[IVec3],
    ) -> LightStats {
        let mut chunks: Vec<IVec3> = chunks
            .iter()
            .copied()
            .filter(|&c| volume.contains(c))
            .collect();
        chunks.sort_by_key(|c| (c.x, c.y, c.z));
        chunks.dedup();
        let mut stats = LightStats::default();
        let mut propagator = std::mem::take(&mut self.propagator);
        for (kind, channel) in self.kinds(channels) {
            let rules = self.rules(channels, props, kind);
            let mut seeds = Vec::new();
            let mut cursor = Cursor::default();
            for &chunk in &chunks {
                match kind {
                    LightKind::Block(_) => {
                        let origin = L::origin(chunk);
                        for i in 0..L::VOLUME {
                            let at = origin + L::local(i).as_ivec3();
                            let e =
                                PropagationRules::<L>::emission(&rules, volume, &mut cursor, at);
                            if e > 0 {
                                seeds.push((at, e));
                            }
                        }
                    }
                    LightKind::Sky => {
                        for at in sky_entries::<L>(&self.config, chunk) {
                            let s =
                                PropagationRules::<L>::emission(&rules, volume, &mut cursor, at);
                            if s > 0 {
                                seeds.push((at, s));
                            }
                        }
                    }
                }
                // Light already in loaded neighbors flows in.
                for face in Face::ALL {
                    let neighbor = chunk + face.normal();
                    if !volume.contains(neighbor)
                        || chunks
                            .binary_search_by_key(&(neighbor.x, neighbor.y, neighbor.z), |c| {
                                (c.x, c.y, c.z)
                            })
                            .is_ok()
                    {
                        continue;
                    }
                    for cell in boundary::<L>(neighbor, face.opposite()) {
                        let level = volume.get_with(&mut cursor, channel, cell);
                        if level > 0 {
                            seeds.push((cell, level));
                        }
                    }
                }
            }
            let added = propagator.add(volume, channel, &seeds, &rules);
            // Sky that entered lit chunks through the gap this load closed.
            let mut closed = Vec::new();
            if let (LightKind::Sky, Some(sky)) = (kind, self.config.sky) {
                // A fixed sky shines through one face; a radial one can
                // reach a chunk's neighbours on any side.
                let below: &[Face] = match sky.up {
                    Up::Fixed(up) => &[up.opposite()][..],
                    Up::Radial { .. } => &Face::ALL[..],
                };
                for &chunk in &chunks {
                    for &down in below {
                        let n = chunk + down.normal();
                        let known = chunks
                            .binary_search_by_key(&(n.x, n.y, n.z), |c| (c.x, c.y, c.z))
                            .is_ok();
                        if volume.contains(n) && !known {
                            closed.extend(boundary::<L>(n, down.opposite()));
                        }
                    }
                }
            }
            let mut result = added;
            if !closed.is_empty() {
                merge(
                    &mut result,
                    propagator.update(volume, channel, &closed, &rules),
                );
            }
            match kind {
                LightKind::Block(_) => merge(&mut stats.block, result),
                LightKind::Sky => merge(&mut stats.sky, result),
            }
        }
        self.propagator = propagator;
        stats
    }

    /// The light in and around a chunk, for a renderer that lights geometry
    /// without making it again (`VoxelRenderer::set_chunk_light`). `None` if
    /// the chunk isn't loaded. Grids in this one have theirs from
    /// [`GridLight::brick`](crate::GridLight::brick).
    pub fn brick<L: ChunkLayout, P: LightProperties>(
        &self,
        volume: &Volume<L>,
        channels: &LightChannels,
        props: &P,
        chunk: IVec3,
    ) -> Option<LightBrick> {
        if !volume.contains(chunk) {
            return None;
        }
        let origin = L::origin(chunk);
        let max = self.config.max_level;
        let kinds = self.kinds(channels);
        let mut cursor = Cursor::default();
        Some(LightBrick::from_fn(L::EDGE as u32, |local| {
            let at = origin + local;
            let Some(block) = volume.get_loaded_with(&mut cursor, channels.block, at) else {
                return LightBrick::BLOCKED;
            };
            let mut level = |c: &ChannelId<u8>| volume.get_with(&mut cursor, *c, at);
            let white = channels.block_light.first().map_or(0, &mut level);
            let color = |i: usize| channels.block_light.get(i);
            let levels = [
                white,
                color(1).map_or(white, &mut level),
                color(2).map_or(white, &mut level),
                channels.sky_light.as_ref().map_or(0, &mut level),
            ];
            let blocked = kinds
                .iter()
                .all(|(kind, _)| props.opacity(block, *kind) >= max);
            LightBrick::pack(levels, max, blocked)
        }))
    }

    /// Relights after the blocks at `cells` changed, or what
    /// [covers](Self::covered) them.
    pub fn on_edit<L: ChunkLayout, P: LightProperties>(
        &mut self,
        volume: &mut Volume<L>,
        channels: &LightChannels,
        props: &P,
        cells: &[IVec3],
    ) -> LightStats {
        let mut stats = LightStats::default();
        let mut propagator = std::mem::take(&mut self.propagator);
        for (kind, channel) in self.kinds(channels) {
            let rules = self.rules(channels, props, kind);
            let result = propagator.update(volume, channel, cells, &rules);
            match kind {
                LightKind::Block(_) => merge(&mut stats.block, result),
                LightKind::Sky => merge(&mut stats.sky, result),
            }
        }
        self.propagator = propagator;
        stats
    }
}

/// The cells of `chunk` where sky light can enter: per line along the sky's
/// direction, the first cell inside the bounds. With a radial sky, every
/// cell whose up neighbour lies in another chunk or outside the bounds.
fn sky_entries<L: ChunkLayout>(config: &LightConfig, chunk: IVec3) -> Vec<IVec3> {
    let Some(sky) = config.sky else {
        return Vec::new();
    };
    let up = match sky.up {
        Up::Fixed(up) => up,
        Up::Radial { .. } => {
            let origin = L::origin(chunk);
            return (0..L::VOLUME)
                .map(|i| origin + L::local(i).as_ivec3())
                .filter(|&at| {
                    let above = at + sky.up.at(at).normal();
                    config.inside(at) && (L::chunk_of(above) != chunk || !config.inside(above))
                })
                .collect();
        }
    };
    let edge = L::EDGE as i32;
    let step = up.opposite().normal();
    let mut out = Vec::new();
    for start in boundary::<L>(chunk, up) {
        let mut at = start;
        for _ in 0..edge {
            if config.inside(at) {
                out.push(at);
                break;
            }
            at += step;
        }
    }
    out
}

/// The cells of `chunk` on its `face` side, in index order.
fn boundary<L: ChunkLayout>(chunk: IVec3, face: Face) -> impl Iterator<Item = IVec3> {
    let edge = L::EDGE as i32;
    let origin = L::origin(chunk);
    let fixed = if face.is_positive() { edge - 1 } else { 0 };
    let axis = face.axis();
    (0..edge).flat_map(move |a| {
        (0..edge).map(move |b| {
            let mut c = [0; 3];
            c[axis] = fixed;
            let (i, j) = match axis {
                0 => (1, 2),
                1 => (0, 2),
                _ => (0, 1),
            };
            c[i] = b;
            c[j] = a;
            origin + IVec3::new(c[0], c[1], c[2])
        })
    })
}
