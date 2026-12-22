//! Generic flood-fill propagation for light-like values.
//!
//! The engine spreads small integer levels (block light, sky light, fluid
//! levels, heat, oxygen) through a `u8` channel. [`PropagationRules`] decide
//! the cost of entering each cell (blocked, free, or attenuating) and which
//! cells emit; [`QueueDiscipline`] fixes the visit order, so a game can match
//! a reference implementation's observable update order. Results are
//! deterministic for a given discipline.
use crate::chunk::ChannelId;
use crate::layout::{ChunkLayout, Face, FaceMask};
use crate::volume::{Cursor, Volume};
use quasar_math::IVec3;
use std::collections::{HashSet, VecDeque};

/// Order in which queued cells are processed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum QueueDiscipline {
    /// Highest level first; FIFO within a level (Dijkstra order).
    #[default]
    BucketFifo,
    /// Highest level first; LIFO within a level.
    BucketLifo,
    /// One FIFO queue (breadth first, re-queues on improvement).
    Fifo,
}

/// Game rules for one propagated channel.
pub trait PropagationRules<L: ChunkLayout> {
    /// Highest level (15 for 4-bit light).
    fn max_level(&self) -> u8 {
        15
    }
    /// Cost of moving into `to` travelling along `travel`: `None` blocks,
    /// `Some(0)` passes without loss (e.g. sky light falling straight down).
    /// Read the volume through `cursor` (`Volume::get_with`): consecutive
    /// queries are usually in the same chunk.
    fn cost(&self, volume: &Volume<L>, cursor: &mut Cursor, to: IVec3, travel: Face) -> Option<u8>;
    /// Cost of moving into `to` from a cell at `level`. Defaults to
    /// [`cost`](Self::cost); override it when the cost depends on the level
    /// being spread (Minecraft's sky light keeps 15 only while falling from
    /// a full-sky cell).
    fn cost_from(
        &self,
        volume: &Volume<L>,
        cursor: &mut Cursor,
        to: IVec3,
        travel: Face,
        level: u8,
    ) -> Option<u8> {
        let _ = level;
        self.cost(volume, cursor, to, travel)
    }
    /// Cost of moving into `to` from a cell at `level` that was queued with
    /// `tag`: the [`Link::tag`] of the link that wrote the cell, 0 for a seed
    /// or an ordinary spread step. Defaults to [`cost_from`](Self::cost_from);
    /// override it to treat cells a link wrote differently when light leaves
    /// them (a linked cell that should spread as if it were empty, for
    /// example). Also asked by [`Dependency::ExactCost`] removal, with the tag
    /// of the cell being cleared.
    fn cost_tagged(
        &self,
        volume: &Volume<L>,
        cursor: &mut Cursor,
        to: IVec3,
        travel: Face,
        level: u8,
        tag: u8,
    ) -> Option<u8> {
        let _ = tag;
        self.cost_from(volume, cursor, to, travel, level)
    }
    /// The least any cost of these rules can be (default 0). Spreading reads
    /// the neighbour's level first and never asks the cost when even this
    /// one could not raise it, so ordinary light that loses at least one
    /// level per cell should return 1. Rules with a free direction (sky light
    /// falling straight down) must keep 0. A cell that ends up at this level
    /// or below is written but not queued, since nothing it spreads could
    /// raise a neighbour. Asked once per call.
    fn min_cost(&self) -> u8 {
        0
    }
    /// The order every neighbour walk visits faces in (default
    /// [`Face::ALL`]: -X, +X, -Y, +Y, -Z, +Z): spreading, removal, and the
    /// neighbour passes of [`Propagator::update`] and
    /// [`Propagator::pull_in`]. With links the result can depend on which
    /// neighbour reaches a cell first, so a game matching another engine
    /// sets that engine's order here. Asked once per call.
    fn faces(&self) -> [Face; 6] {
        Face::ALL
    }
    /// Level a cell emits by itself (0 for none).
    fn emission(&self, volume: &Volume<L>, cursor: &mut Cursor, at: IVec3) -> u8;
    /// Extra links for cells that are not face neighbours: portals, linked
    /// grids, or light falling through chunks a sparse store leaves out.
    /// Called for every cell a spread writes (`reached`, entered through
    /// `travel`, now at `level`) and every cell a removal clears (`level` is
    /// its old level); not for seed cells. Push what follows into `out`:
    /// [`LinkSink::raise`] and [`LinkSink::set`] act while spreading,
    /// [`LinkSink::clear`] while removing. The default links nothing.
    fn links(
        &self,
        volume: &Volume<L>,
        cursor: &mut Cursor,
        reached: IVec3,
        travel: Face,
        level: u8,
        out: &mut LinkSink,
    ) {
        let _ = (volume, cursor, reached, travel, level, out);
    }
}

/// What a link does ([`PropagationRules::links`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkKind {
    /// Raise the target to the level if it is higher (the normal spread
    /// rule), then spread from it.
    Raise,
    /// Write the level unconditionally, then spread from the target.
    Set,
    /// Clear the target (whose level was the given one) as a removal seed,
    /// judged by the removal's [`Dependency`].
    Clear,
}

/// One queued link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Link {
    pub kind: LinkKind,
    pub cell: IVec3,
    pub level: u8,
    /// A face the target does not spread (or clear) back through, as
    /// incremental engines skip the direction they came from.
    pub skip: Option<Face>,
    /// A game value carried with the target's queue entry and passed to
    /// [`PropagationRules::cost_tagged`] when light leaves the target (0,
    /// the default, is what ordinary entries carry).
    pub tag: u8,
}

/// Collects the links of one call to [`PropagationRules::links`].
#[derive(Debug, Default)]
pub struct LinkSink {
    links: Vec<Link>,
}

impl LinkSink {
    /// Raises `cell` to `level` if higher, then spreads from it.
    pub fn raise(&mut self, cell: IVec3, level: u8) -> &mut Link {
        self.push(LinkKind::Raise, cell, level)
    }
    /// Writes `level` into `cell` unconditionally, then spreads from it.
    pub fn set(&mut self, cell: IVec3, level: u8) -> &mut Link {
        self.push(LinkKind::Set, cell, level)
    }
    /// Clears `cell` (whose level was `old`) and what depended on it.
    pub fn clear(&mut self, cell: IVec3, old: u8) -> &mut Link {
        self.push(LinkKind::Clear, cell, old)
    }
    fn push(&mut self, kind: LinkKind, cell: IVec3, level: u8) -> &mut Link {
        self.links.push(Link {
            kind,
            cell,
            level,
            skip: None,
            tag: 0,
        });
        self.links.last_mut().unwrap()
    }
}

/// When a neighbour of a cell being cleared counts as lit by that cell, and so
/// is cleared too (see [`Propagator::remove`]).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Dependency {
    /// Any lit neighbour whose level is below the cleared level
    /// (`level < old`), whatever the rules say about the face between them.
    /// Removes too much rather than too little; the refill restores every
    /// cell that still has a source. This is the usual rule of incremental
    /// light engines (Minecraft's included).
    #[default]
    LevelBelow,
    /// Any lit neighbour at or below the cleared level (`level <= old`).
    /// Like [`LevelBelow`](Self::LevelBelow), but also clears light that
    /// moved on without loss (sky light falling straight down).
    NotAbove,
    /// Only a neighbour whose level the cleared cell could have produced
    /// through the current rules (`level <= old - cost`). Exact when the
    /// rules' answer for the cleared cell has not changed since the light was
    /// spread; wrong for a cell that was just made to block light.
    ExactCost,
}

/// Changes made by one propagation call.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PropagationStats {
    pub changed: usize,
    /// Chunks whose level data (or halo) changed, each once, in the
    /// propagator's [`DirtyOrder`] (sorted by default).
    pub dirty: Vec<IVec3>,
}

/// Order of [`PropagationStats::dirty`]
/// ([`Propagator::set_dirty_order`]).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DirtyOrder {
    /// By x, then y, then z (the default).
    #[default]
    Sorted,
    /// In the order the call first dirtied them (a save or remesh queue that
    /// follows the writes).
    FirstWrite,
    /// Not collected: [`PropagationStats::dirty`] stays empty. For a
    /// [`LevelField`] that notes its own changed chunks in
    /// [`set`](LevelField::set).
    None,
}

/// One queued step of [`Propagator::run_in`]: a cell and the faces light
/// leaves it (or is cleared) through.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueueEntry {
    pub cell: IVec3,
    /// For a spread, the level the cell holds (or is raised to); for a
    /// removal, the level it had.
    pub level: u8,
    /// Faces it spreads (or clears) through.
    pub faces: FaceMask,
    /// Passed to [`PropagationRules::cost_tagged`] when light leaves the
    /// cell (0: an ordinary cell).
    pub tag: u8,
    /// Raise the cell to `level` when its turn comes (an emitter). Without
    /// it the entry only spreads. Either way it is dropped unless the cell
    /// then holds exactly `level`. Ignored for removals.
    pub raise: bool,
}

impl QueueEntry {
    /// Spreads the `level` that `cell` already holds through every face.
    pub const fn spread(cell: IVec3, level: u8) -> Self {
        Self {
            cell,
            level,
            faces: FaceMask::ALL,
            tag: 0,
            raise: false,
        }
    }
    /// Raises `cell` to `level`, then spreads it through every face.
    pub const fn raise(cell: IVec3, level: u8) -> Self {
        Self {
            raise: true,
            ..Self::spread(cell, level)
        }
    }
    /// Clears what `cell` lit through every face when its level was `old`.
    pub const fn removal(cell: IVec3, old: u8) -> Self {
        Self::spread(cell, old)
    }
    /// The same entry through `faces` only.
    pub const fn through(self, faces: FaceMask) -> Self {
        Self { faces, ..self }
    }
    /// The same entry with `tag`.
    pub const fn tagged(self, tag: u8) -> Self {
        Self { tag, ..self }
    }
}

/// A queued cell: its level, a face it does not spread through and its
/// link tag.
type Entry = (IVec3, u8, Option<Face>, u8);

/// Reusable propagation queues.
#[derive(Debug, Default)]
pub struct Propagator {
    discipline: QueueDiscipline,
    buckets: Vec<VecDeque<Entry>>,
    fifo: VecDeque<Entry>,
    removal: VecDeque<(IVec3, u8, Dependency, Option<Face>, u8)>,
    /// Queues of [`run_in`](Self::run_in).
    run_removal: VecDeque<QueueEntry>,
    run_spread: VecDeque<QueueEntry>,
    dirty_order: DirtyOrder,
    sink: LinkSink,
    dirty: DirtyChunks,
}

/// Chunks written to, with their halo neighbours, in first-write order.
/// Propagation writes long runs in a few chunks, so each chunk's recently
/// marked neighbours are remembered as a bit set and not listed again.
#[derive(Debug, Default)]
struct DirtyChunks {
    chunks: Vec<IVec3>,
    /// Direct-mapped by the low chunk coordinate bits: the chunk and which
    /// of the 27 chunks around it are listed (0: empty).
    recent: [(IVec3, u32); 32],
}

impl DirtyChunks {
    #[inline]
    fn mark<L: ChunkLayout>(&mut self, cell: IVec3) {
        let chunk = L::chunk_of(cell);
        let local = L::local_of(cell);
        let last = L::EDGE as u32 - 1;
        // Offsets -1, 0, 1 as three bits per axis, multiplied out to 27.
        let near = |v: u32| u32::from(v == 0) | 2 | (u32::from(v == last) << 2);
        let (x, y, z) = (near(local.x), near(local.y), near(local.z));
        let plane = x * ((y & 1) | ((y & 2) << 2) | ((y & 4) << 4));
        let around = plane * ((z & 1) | ((z & 2) << 8) | ((z & 4) << 16));
        let slot = (chunk.x & 3) | ((chunk.z & 3) << 2) | ((chunk.y & 1) << 4);
        let recent = &mut self.recent[slot as usize];
        if recent.0 != chunk {
            *recent = (chunk, 0);
        }
        let mut new = around & !recent.1;
        recent.1 |= new;
        while new != 0 {
            let i = new.trailing_zeros() as i32;
            new &= new - 1;
            let offset = IVec3::new(i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1);
            self.chunks.push(chunk + offset);
        }
    }
    fn take(&mut self, order: DirtyOrder) -> Vec<IVec3> {
        self.recent = Default::default();
        let mut chunks = std::mem::take(&mut self.chunks);
        match order {
            DirtyOrder::Sorted => {
                chunks.sort_unstable_by_key(|c| (c.x, c.y, c.z));
                chunks.dedup();
            }
            DirtyOrder::FirstWrite => {
                let mut seen = HashSet::new();
                chunks.retain(|chunk| seen.insert(*chunk));
            }
            DirtyOrder::None => chunks.clear(),
        }
        chunks
    }
}

/// Level storage that [`Propagator`] reads and writes: a `Volume` channel
/// ([`VolumeField`]) or a game's own layers (packed 4-bit arrays, layers
/// that may be absent, several channels sharing one array).
///
/// The field is also the world the rules see: [`FieldRules`] read the
/// game's blocks through it, so a game's field usually holds its block
/// storage beside its level layers. Packed widths are the field's business:
/// the engine only sees levels `0..=max_level`.
pub trait LevelField {
    /// Chunk shape: [`loaded`](Self::loaded) takes its chunk coordinates
    /// and [`PropagationStats::dirty`] lists them.
    type Layout: ChunkLayout;
    /// Whether [`set`](Self::set) may store a level where
    /// [`get`](Self::get) returned `None` (creating a layer the game left
    /// out). A field that never does can say `false`: the engine then takes
    /// `None` from `get` as nothing to visit and does not ask
    /// [`loaded`](Self::loaded) for each neighbour. `get` must then return
    /// `None` for every cell of a chunk that is not loaded.
    const CREATES_LAYERS: bool = true;
    /// Whether propagation may visit the cells of `chunk`. Cells of chunks
    /// that are not loaded are never read, written or spread through.
    fn loaded(&mut self, chunk: IVec3) -> bool;
    /// The level at `cell`, or `None` when none is stored there (a chunk
    /// that is not loaded, or a layer the game leaves out). Propagation
    /// reads `None` as 0.
    fn get(&mut self, cell: IVec3) -> Option<u8>;
    /// The propagator is about to read the neighbours of `cell` with
    /// [`get_step`](Self::get_step). A field can look the cell's chunk up
    /// here, once. Does nothing by default.
    #[inline(always)]
    fn enter(&mut self, cell: IVec3) {
        let _ = cell;
    }
    /// The level of the neighbour of `cell` behind `face`: always what
    /// [`get`](Self::get) says for `cell + face.normal()` (the default).
    /// `cell` is the one last [`enter`](Self::enter)ed, so while the step
    /// stays inside its chunk a field can move by a fixed index offset
    /// instead of finding the chunk again. Other calls, `set` included,
    /// may come between the two.
    #[inline(always)]
    fn get_step(&mut self, cell: IVec3, face: Face) -> Option<u8> {
        self.get(cell + face.normal())
    }
    /// Writes `level` at `cell` and returns the level it replaced (0 for a
    /// layer that was absent), or `None` when the cell cannot be written
    /// (not loaded, or a layer the game will not create here): nothing
    /// changes and nothing spreads from that cell.
    fn set(&mut self, cell: IVec3, level: u8) -> Option<u8>;
}

/// Game rules for a level propagated through any [`LevelField`]: the same
/// contract as [`PropagationRules`] (the rules of a `Volume` channel), with
/// the world read through the field. Method names match, so implement one
/// or the other for a type, not both, or calls become ambiguous.
pub trait FieldRules<F: LevelField + ?Sized> {
    /// Highest level (15 for 4-bit light).
    fn max_level(&self) -> u8 {
        15
    }
    /// See [`PropagationRules::cost`].
    fn cost(&self, field: &mut F, to: IVec3, travel: Face) -> Option<u8>;
    /// See [`PropagationRules::cost_from`].
    fn cost_from(&self, field: &mut F, to: IVec3, travel: Face, level: u8) -> Option<u8> {
        let _ = level;
        self.cost(field, to, travel)
    }
    /// See [`PropagationRules::cost_tagged`].
    fn cost_tagged(
        &self,
        field: &mut F,
        to: IVec3,
        travel: Face,
        level: u8,
        tag: u8,
    ) -> Option<u8> {
        let _ = tag;
        self.cost_from(field, to, travel, level)
    }
    /// See [`PropagationRules::min_cost`].
    fn min_cost(&self) -> u8 {
        0
    }
    /// See [`PropagationRules::faces`].
    fn faces(&self) -> [Face; 6] {
        Face::ALL
    }
    /// See [`PropagationRules::emission`].
    fn emission(&self, field: &mut F, at: IVec3) -> u8;
    /// See [`PropagationRules::links`].
    fn links(&self, field: &mut F, reached: IVec3, travel: Face, level: u8, out: &mut LinkSink) {
        let _ = (field, reached, travel, level, out);
    }
}

/// A `u8` channel of a [`Volume`] as a [`LevelField`]: what
/// [`Propagator::add`] and the other `Volume` calls use.
pub struct VolumeField<'a, L: ChunkLayout> {
    volume: &'a mut Volume<L>,
    channel: ChannelId<u8>,
    cursor: Cursor,
    rules_cursor: Cursor,
}

impl<'a, L: ChunkLayout> VolumeField<'a, L> {
    pub fn new(volume: &'a mut Volume<L>, channel: ChannelId<u8>) -> Self {
        Self {
            volume,
            channel,
            cursor: Cursor::default(),
            rules_cursor: Cursor::default(),
        }
    }
    pub fn volume(&self) -> &Volume<L> {
        self.volume
    }
}

impl<L: ChunkLayout> LevelField for VolumeField<'_, L> {
    type Layout = L;
    const CREATES_LAYERS: bool = false;
    #[inline]
    fn loaded(&mut self, chunk: IVec3) -> bool {
        self.volume.contains_with(&mut self.cursor, chunk)
    }
    #[inline]
    fn get(&mut self, cell: IVec3) -> Option<u8> {
        self.volume
            .get_loaded_with(&mut self.cursor, self.channel, cell)
    }
    #[inline]
    fn set(&mut self, cell: IVec3, level: u8) -> Option<u8> {
        self.volume
            .set_loaded_with(&mut self.cursor, self.channel, cell, level)
    }
}

/// [`PropagationRules`] as the [`FieldRules`] of a [`VolumeField`].
struct VolumeRules<'r, R>(&'r R);

impl<'a, L: ChunkLayout, R: PropagationRules<L>> FieldRules<VolumeField<'a, L>>
    for VolumeRules<'_, R>
{
    fn max_level(&self) -> u8 {
        self.0.max_level()
    }
    #[inline]
    fn cost(&self, field: &mut VolumeField<'a, L>, to: IVec3, travel: Face) -> Option<u8> {
        self.0
            .cost(field.volume, &mut field.rules_cursor, to, travel)
    }
    #[inline]
    fn cost_from(
        &self,
        field: &mut VolumeField<'a, L>,
        to: IVec3,
        travel: Face,
        level: u8,
    ) -> Option<u8> {
        self.0
            .cost_from(field.volume, &mut field.rules_cursor, to, travel, level)
    }
    #[inline]
    fn cost_tagged(
        &self,
        field: &mut VolumeField<'a, L>,
        to: IVec3,
        travel: Face,
        level: u8,
        tag: u8,
    ) -> Option<u8> {
        self.0.cost_tagged(
            field.volume,
            &mut field.rules_cursor,
            to,
            travel,
            level,
            tag,
        )
    }
    fn min_cost(&self) -> u8 {
        self.0.min_cost()
    }
    fn faces(&self) -> [Face; 6] {
        self.0.faces()
    }
    #[inline]
    fn emission(&self, field: &mut VolumeField<'a, L>, at: IVec3) -> u8 {
        self.0.emission(field.volume, &mut field.rules_cursor, at)
    }
    #[inline]
    fn links(
        &self,
        field: &mut VolumeField<'a, L>,
        reached: IVec3,
        travel: Face,
        level: u8,
        out: &mut LinkSink,
    ) {
        self.0.links(
            field.volume,
            &mut field.rules_cursor,
            reached,
            travel,
            level,
            out,
        )
    }
}

impl Propagator {
    pub fn new(discipline: QueueDiscipline) -> Self {
        Self {
            discipline,
            ..Self::default()
        }
    }
    pub fn discipline(&self) -> QueueDiscipline {
        self.discipline
    }
    /// Chooses the order of [`PropagationStats::dirty`] for later calls.
    pub fn set_dirty_order(&mut self, order: DirtyOrder) {
        self.dirty_order = order;
    }
    fn push(&mut self, cell: IVec3, level: u8) {
        self.push_entry((cell, level, None, 0));
    }
    fn push_entry(&mut self, entry: Entry) {
        let level = entry.1;
        match self.discipline {
            QueueDiscipline::Fifo => self.fifo.push_back(entry),
            _ => {
                let bucket = level as usize;
                if self.buckets.len() <= bucket {
                    self.buckets.resize_with(bucket + 1, VecDeque::new);
                }
                self.buckets[bucket].push_back(entry);
            }
        }
    }
    fn pop(&mut self) -> Option<Entry> {
        match self.discipline {
            QueueDiscipline::Fifo => self.fifo.pop_front(),
            QueueDiscipline::BucketFifo => {
                self.buckets.iter_mut().rev().find_map(VecDeque::pop_front)
            }
            QueueDiscipline::BucketLifo => {
                self.buckets.iter_mut().rev().find_map(VecDeque::pop_back)
            }
        }
    }
    #[inline]
    fn write<F: LevelField>(
        &mut self,
        field: &mut F,
        cell: IVec3,
        level: u8,
        stats: &mut PropagationStats,
    ) -> bool {
        match field.set(cell, level) {
            Some(old) if old != level => {
                stats.changed += 1;
                if self.dirty_order != DirtyOrder::None {
                    self.dirty.mark::<F::Layout>(cell);
                }
                true
            }
            Some(_) => true,
            None => false,
        }
    }
    fn spread<F: LevelField, R: FieldRules<F>>(
        &mut self,
        field: &mut F,
        rules: &R,
        stats: &mut PropagationStats,
    ) {
        let max = rules.max_level();
        let min_cost = rules.min_cost();
        let faces = rules.faces();
        while let Some((cell, level, skip, tag)) = self.pop() {
            // Nothing a cell at `min_cost` or below spreads raises a level.
            if level <= min_cost || field.get(cell).unwrap_or(0) != level {
                continue; // nothing to spread, or a stale entry
            }
            field.enter(cell);
            for face in faces {
                if skip == Some(face) {
                    continue;
                }
                let Some((to, next)) = improves(field, rules, cell, face, level, tag, min_cost)
                else {
                    continue;
                };
                if self.write(field, to, next, stats) {
                    if next > min_cost {
                        self.push(to, next);
                    }
                    rules.links(field, to, face, next, &mut self.sink);
                    self.apply_spread_links(field, max, stats);
                }
            }
        }
    }
    /// Raises and sets queued by [`PropagationRules::links`] while spreading.
    fn apply_spread_links<F: LevelField>(
        &mut self,
        field: &mut F,
        max: u8,
        stats: &mut PropagationStats,
    ) {
        if self.sink.links.is_empty() {
            return;
        }
        let links = std::mem::take(&mut self.sink.links);
        for link in &links {
            let level = link.level.min(max);
            let write = match link.kind {
                LinkKind::Raise => level > field.get(link.cell).unwrap_or(0),
                LinkKind::Set => true,
                LinkKind::Clear => false,
            };
            if write && self.write(field, link.cell, level, stats) && level > 0 {
                self.push_entry((link.cell, level, link.skip, link.tag));
            }
        }
        self.sink.links = links;
        self.sink.links.clear();
    }
    fn finish(&mut self, mut stats: PropagationStats) -> PropagationStats {
        stats.dirty = self.dirty.take(self.dirty_order);
        stats
    }

    /// Raises levels at `seeds` (keeping higher existing levels) and spreads
    /// them. Only loaded chunks are touched. A seed equal to the cell's
    /// current level spreads again without a write, which floods newly loaded
    /// neighbours from existing light (seed the border cells facing them).
    pub fn add<L: ChunkLayout, R: PropagationRules<L>>(
        &mut self,
        volume: &mut Volume<L>,
        channel: ChannelId<u8>,
        seeds: &[(IVec3, u8)],
        rules: &R,
    ) -> PropagationStats {
        self.add_in(
            &mut VolumeField::new(volume, channel),
            seeds,
            &VolumeRules(rules),
        )
    }

    /// [`add`](Self::add) over any [`LevelField`].
    pub fn add_in<F: LevelField, R: FieldRules<F>>(
        &mut self,
        field: &mut F,
        seeds: &[(IVec3, u8)],
        rules: &R,
    ) -> PropagationStats {
        let mut stats = PropagationStats::default();
        let max = rules.max_level();
        for &(cell, level) in seeds {
            let level = level.min(max);
            let current = field.get(cell).unwrap_or(0);
            if level > current {
                if self.write(field, cell, level, &mut stats) {
                    self.push(cell, level);
                }
            } else if level == current && level > 0 && field.loaded(F::Layout::chunk_of(cell)) {
                self.push(cell, level);
            }
        }
        self.spread(field, rules, &mut stats);
        self.finish(stats)
    }

    /// Recomputes levels after `cells` changed (opacity or emission edits):
    /// removes light that depended on them, then refills from surviving
    /// neighbours and emitters. Equivalent to a full rebuild of the affected
    /// region.
    ///
    /// The edited cells clear their neighbours with
    /// [`Dependency::NotAbove`], because the rules now describe the cells
    /// after the edit (a new wall blocks the faces its light used to leave
    /// through); everything further out uses [`Dependency::ExactCost`].
    pub fn update<L: ChunkLayout, R: PropagationRules<L>>(
        &mut self,
        volume: &mut Volume<L>,
        channel: ChannelId<u8>,
        cells: &[IVec3],
        rules: &R,
    ) -> PropagationStats {
        self.update_in(
            &mut VolumeField::new(volume, channel),
            cells,
            &VolumeRules(rules),
        )
    }

    /// [`update`](Self::update) over any [`LevelField`].
    pub fn update_in<F: LevelField, R: FieldRules<F>>(
        &mut self,
        field: &mut F,
        cells: &[IVec3],
        rules: &R,
    ) -> PropagationStats {
        let mut stats = PropagationStats::default();
        let mut relight: Vec<IVec3> = Vec::new();
        for &cell in cells {
            let old = field.get(cell).unwrap_or(0);
            if old > 0 && self.write(field, cell, 0, &mut stats) {
                self.removal
                    .push_back((cell, old, Dependency::NotAbove, None, 0));
            }
            relight.push(cell);
        }
        self.drain_removal(
            field,
            rules,
            Dependency::ExactCost,
            &mut relight,
            &mut stats,
        );
        // Neighbours of edited cells re-spread too: an opened cell had no
        // light to remove, so its light comes from them.
        let faces = rules.faces();
        for &cell in cells {
            for face in faces {
                let to = cell + face.normal();
                if field.loaded(F::Layout::chunk_of(to)) {
                    relight.push(to);
                }
            }
        }
        self.refill(field, rules, relight, &mut stats);
        self.finish(stats)
    }

    /// Clears each seed cell (`(cell, old)`: `old` is the level it had, which
    /// may already be overwritten) and every cell that depended on it, judged
    /// by `dependency` at every step, then refills the touched cells from
    /// surviving neighbours and their own emission.
    ///
    /// [`update`](Self::update) is the convenient call that always reaches
    /// the same result as a fresh pass. This is the primitive for a game that
    /// must reproduce another engine's incremental results exactly, including
    /// ones that are path dependent (see also [`pull_in`](Self::pull_in)).
    pub fn remove<L: ChunkLayout, R: PropagationRules<L>>(
        &mut self,
        volume: &mut Volume<L>,
        channel: ChannelId<u8>,
        seeds: &[(IVec3, u8)],
        dependency: Dependency,
        rules: &R,
    ) -> PropagationStats {
        self.remove_in(
            &mut VolumeField::new(volume, channel),
            seeds,
            dependency,
            &VolumeRules(rules),
        )
    }

    /// [`remove`](Self::remove) over any [`LevelField`].
    pub fn remove_in<F: LevelField, R: FieldRules<F>>(
        &mut self,
        field: &mut F,
        seeds: &[(IVec3, u8)],
        dependency: Dependency,
        rules: &R,
    ) -> PropagationStats {
        let mut stats = PropagationStats::default();
        let mut relight: Vec<IVec3> = Vec::new();
        for &(cell, old) in seeds {
            if !field.loaded(F::Layout::chunk_of(cell)) {
                continue;
            }
            self.write(field, cell, 0, &mut stats);
            if old > 0 {
                self.removal.push_back((cell, old, dependency, None, 0));
            }
            relight.push(cell);
        }
        self.drain_removal(field, rules, dependency, &mut relight, &mut stats);
        self.refill(field, rules, relight, &mut stats);
        self.finish(stats)
    }

    /// Re-spreads the current level of every lit neighbour of `cells` (into
    /// them, and onwards wherever that raises a level). Nothing is lowered and
    /// the cells' own emission is not added: call [`add`](Self::add) for that.
    pub fn pull_in<L: ChunkLayout, R: PropagationRules<L>>(
        &mut self,
        volume: &mut Volume<L>,
        channel: ChannelId<u8>,
        cells: &[IVec3],
        rules: &R,
    ) -> PropagationStats {
        self.pull_in_in(
            &mut VolumeField::new(volume, channel),
            cells,
            &VolumeRules(rules),
        )
    }

    /// [`pull_in`](Self::pull_in) over any [`LevelField`].
    pub fn pull_in_in<F: LevelField, R: FieldRules<F>>(
        &mut self,
        field: &mut F,
        cells: &[IVec3],
        rules: &R,
    ) -> PropagationStats {
        let mut stats = PropagationStats::default();
        let faces = rules.faces();
        for &cell in cells {
            for face in faces {
                let from = cell + face.normal();
                if !field.loaded(F::Layout::chunk_of(from)) {
                    continue;
                }
                let level = field.get(from).unwrap_or(0);
                if level > 0 {
                    self.push(from, level);
                }
            }
        }
        self.spread(field, rules, &mut stats);
        self.finish(stats)
    }

    /// One incremental update driven by hand: clears what `removals` lit,
    /// then spreads `spreads` and what the removal left standing, each entry
    /// only through its own faces.
    ///
    /// This is the usual two-queue incremental flood fill of block games,
    /// for an engine that must match one step for step, light the border of a
    /// region without touching what is not lit yet, or clear and dirty as
    /// little as possible. [`update`](Self::update) is the convenient call.
    /// Unlike the other calls it is always first in, first out, whatever the
    /// [`QueueDiscipline`]:
    ///
    /// 1. **Removal**, `removals` first. The entry's own cell is not touched
    ///    (clear it before the call, or keep it on purpose). Through each of
    ///    its faces, a neighbour with a level above 0 and below the entry's
    ///    is cleared. It is queued for removal through every face but the one
    ///    back when its own emission is below the level it had, and queued to
    ///    spread with [`raise`](QueueEntry::raise) when it emits. Any other
    ///    lit neighbour is queued to spread only back through the face it
    ///    was met by. [`LinkKind::Clear`] links are queued for removal even
    ///    when their target already holds 0.
    /// 2. **Spreading**, `spreads` before the entries the removal queued. As
    ///    in [`add`](Self::add), except that a cell written by a spread step
    ///    skips the face it was reached through (the cost is at least 0, so
    ///    going back never raises anything).
    ///
    /// [`PropagationRules::links`] is asked as in the other calls.
    pub fn run<L: ChunkLayout, R: PropagationRules<L>>(
        &mut self,
        volume: &mut Volume<L>,
        channel: ChannelId<u8>,
        removals: &[QueueEntry],
        spreads: &[QueueEntry],
        rules: &R,
    ) -> PropagationStats {
        self.run_in(
            &mut VolumeField::new(volume, channel),
            removals,
            spreads,
            &VolumeRules(rules),
        )
    }

    /// [`run`](Self::run) over any [`LevelField`].
    pub fn run_in<F: LevelField, R: FieldRules<F>>(
        &mut self,
        field: &mut F,
        removals: &[QueueEntry],
        spreads: &[QueueEntry],
        rules: &R,
    ) -> PropagationStats {
        let mut stats = PropagationStats::default();
        let max = rules.max_level();
        let min_cost = rules.min_cost();
        let faces = rules.faces();
        self.run_spread.extend(spreads);
        self.run_removal.extend(removals);
        while let Some(entry) = self.run_removal.pop_front() {
            field.enter(entry.cell);
            for face in faces {
                if !entry.faces.contains(face) {
                    continue;
                }
                let level = field.get_step(entry.cell, face).unwrap_or(0);
                if level == 0 {
                    continue;
                }
                let to = entry.cell + face.normal();
                if F::CREATES_LAYERS && !field.loaded(F::Layout::chunk_of(to)) {
                    continue;
                }
                if level >= entry.level {
                    if level <= min_cost {
                        continue;
                    }
                    self.run_spread.push_back(
                        QueueEntry::spread(to, level).through(FaceMask::only(face.opposite())),
                    );
                    continue;
                }
                let emitted = rules.emission(field, to).min(max);
                self.write(field, to, 0, &mut stats);
                if emitted < level {
                    self.run_removal.push_back(
                        QueueEntry::removal(to, level)
                            .through(FaceMask::ALL.without(face.opposite())),
                    );
                }
                if emitted > 0 {
                    self.run_spread.push_back(QueueEntry::raise(to, emitted));
                }
                rules.links(field, to, face, level, &mut self.sink);
                if !self.sink.links.is_empty() {
                    self.run_clear_links(field, rules, max, &mut stats);
                }
            }
        }
        while let Some(entry) = self.run_spread.pop_front() {
            let QueueEntry {
                cell,
                level,
                faces: through,
                tag,
                raise,
            } = entry;
            let level = level.min(max);
            if level == 0 {
                continue;
            }
            let current = field.get(cell).unwrap_or(0);
            if raise && current < level {
                if !field.loaded(F::Layout::chunk_of(cell))
                    || !self.write(field, cell, level, &mut stats)
                {
                    continue;
                }
            } else if current != level {
                continue; // stale entry
            }
            if level <= min_cost {
                continue;
            }
            field.enter(cell);
            for face in faces {
                if !through.contains(face) {
                    continue;
                }
                let Some((to, next)) = improves(field, rules, cell, face, level, tag, min_cost)
                else {
                    continue;
                };
                if self.write(field, to, next, &mut stats) {
                    if next > min_cost {
                        self.run_spread.push_back(
                            QueueEntry::spread(to, next)
                                .through(FaceMask::ALL.without(face.opposite())),
                        );
                    }
                    rules.links(field, to, face, next, &mut self.sink);
                    if !self.sink.links.is_empty() {
                        self.run_spread_links(field, max, &mut stats);
                    }
                }
            }
        }
        self.finish(stats)
    }

    /// Clears queued by [`PropagationRules::links`] during the removal of
    /// [`run_in`](Self::run_in).
    fn run_clear_links<F: LevelField, R: FieldRules<F>>(
        &mut self,
        field: &mut F,
        rules: &R,
        max: u8,
        stats: &mut PropagationStats,
    ) {
        let mut links = std::mem::take(&mut self.sink.links);
        for link in links.drain(..) {
            if link.kind != LinkKind::Clear || !field.loaded(F::Layout::chunk_of(link.cell)) {
                continue;
            }
            let current = field.get(link.cell).unwrap_or(0);
            if current > 0 {
                self.write(field, link.cell, 0, stats);
            }
            self.run_removal.push_back(QueueEntry {
                cell: link.cell,
                level: link.level.max(current),
                faces: skipping(link.skip),
                tag: link.tag,
                raise: false,
            });
            let emitted = rules.emission(field, link.cell).min(max);
            if emitted > 0 {
                self.run_spread
                    .push_back(QueueEntry::raise(link.cell, emitted));
            }
        }
        self.sink.links = links;
    }

    /// Raises and sets queued by [`PropagationRules::links`] while
    /// [`run_in`](Self::run_in) spreads.
    fn run_spread_links<F: LevelField>(
        &mut self,
        field: &mut F,
        max: u8,
        stats: &mut PropagationStats,
    ) {
        let mut links = std::mem::take(&mut self.sink.links);
        for link in links.drain(..) {
            let level = link.level.min(max);
            let write = match link.kind {
                LinkKind::Raise => level > field.get(link.cell).unwrap_or(0),
                LinkKind::Set => true,
                LinkKind::Clear => false,
            };
            if write && self.write(field, link.cell, level, stats) && level > 0 {
                self.run_spread.push_back(QueueEntry {
                    cell: link.cell,
                    level,
                    faces: skipping(link.skip),
                    tag: link.tag,
                    raise: false,
                });
            }
        }
        self.sink.links = links;
    }

    /// Clears dependants of queued removal entries. Cells cleared here judge
    /// their own neighbours with `cascade`. Every lit neighbour met is added
    /// to `relight`.
    fn drain_removal<F: LevelField, R: FieldRules<F>>(
        &mut self,
        field: &mut F,
        rules: &R,
        cascade: Dependency,
        relight: &mut Vec<IVec3>,
        stats: &mut PropagationStats,
    ) {
        let faces = rules.faces();
        while let Some((cell, old, dependency, skip, tag)) = self.removal.pop_front() {
            field.enter(cell);
            for face in faces {
                if skip == Some(face) {
                    continue;
                }
                let level = field.get_step(cell, face).unwrap_or(0);
                if level == 0 {
                    continue;
                }
                let to = cell + face.normal();
                if F::CREATES_LAYERS && !field.loaded(F::Layout::chunk_of(to)) {
                    continue;
                }
                let dependent = match dependency {
                    Dependency::LevelBelow => level < old,
                    Dependency::NotAbove => level <= old,
                    Dependency::ExactCost => {
                        let cost = rules.cost_tagged(field, to, face, old, tag);
                        cost.is_some_and(|cost| level <= old.saturating_sub(cost))
                    }
                };
                if dependent {
                    self.write(field, to, 0, stats);
                    self.removal.push_back((to, level, cascade, None, 0));
                    rules.links(field, to, face, level, &mut self.sink);
                    for link in std::mem::take(&mut self.sink.links) {
                        if link.kind != LinkKind::Clear
                            || !field.loaded(F::Layout::chunk_of(link.cell))
                        {
                            continue;
                        }
                        let current = field.get(link.cell).unwrap_or(0);
                        if current > 0 {
                            self.write(field, link.cell, 0, stats);
                            self.removal.push_back((
                                link.cell,
                                link.level.max(current),
                                cascade,
                                link.skip,
                                link.tag,
                            ));
                        }
                        relight.push(link.cell);
                    }
                }
                relight.push(to);
            }
        }
    }

    /// Every touched cell re-spreads its surviving level (read now, after all
    /// removals) or its own emission.
    fn refill<F: LevelField, R: FieldRules<F>>(
        &mut self,
        field: &mut F,
        rules: &R,
        relight: Vec<IVec3>,
        stats: &mut PropagationStats,
    ) {
        for cell in relight {
            let emitted = rules.emission(field, cell).min(rules.max_level());
            let current = field.get(cell).unwrap_or(0);
            let seed = emitted.max(current);
            if seed > 0 {
                if seed > current {
                    self.write(field, cell, seed, stats);
                }
                self.push(cell, seed);
            }
        }
        self.spread(field, rules, stats);
    }
}

/// Every face but `skip`.
fn skipping(skip: Option<Face>) -> FaceMask {
    skip.map_or(FaceMask::ALL, |face| FaceMask::ALL.without(face))
}

/// The neighbour of `from` behind `travel` and the level it gets from light at
/// `level` in `from`, when that raises it.
/// Reads the level first: most neighbours are already as bright, and the
/// rules usually read the world to answer.
#[inline(always)]
fn improves<F: LevelField, R: FieldRules<F>>(
    field: &mut F,
    rules: &R,
    from: IVec3,
    travel: Face,
    level: u8,
    tag: u8,
    min_cost: u8,
) -> Option<(IVec3, u8)> {
    let current = match field.get_step(from, travel) {
        Some(current) => current,
        None if F::CREATES_LAYERS => 0,
        None => return None,
    };
    if level.saturating_sub(min_cost) <= current {
        return None;
    }
    let to = from + travel.normal();
    if F::CREATES_LAYERS && !field.loaded(F::Layout::chunk_of(to)) {
        return None;
    }
    let cost = rules.cost_tagged(field, to, travel, level, tag)?;
    let next = level.saturating_sub(cost);
    (next > current).then_some((to, next))
}

/// Sky seeds for columns: walks down from `top_y` in every column of the
/// inclusive `x`/`z` range and yields `(cell, max)` until `opaque` holds.
pub fn sky_seeds<L: ChunkLayout>(
    volume: &Volume<L>,
    x: std::ops::RangeInclusive<i32>,
    z: std::ops::RangeInclusive<i32>,
    top_y: i32,
    bottom_y: i32,
    max: u8,
    mut opaque: impl FnMut(&Volume<L>, IVec3) -> bool,
) -> Vec<(IVec3, u8)> {
    let mut seeds = Vec::new();
    for cz in z {
        for cx in x.clone() {
            let mut y = top_y;
            while y >= bottom_y {
                let cell = IVec3::new(cx, y, cz);
                if opaque(volume, cell) {
                    break;
                }
                seeds.push((cell, max));
                y -= 1;
            }
        }
    }
    seeds
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::Schema;
    use crate::layout::Cube16;
    use crate::storage::StorageKind;

    struct Light {
        block: ChannelId<u16>,
        sky: bool,
    }
    impl PropagationRules<Cube16> for Light {
        fn cost(
            &self,
            volume: &Volume<Cube16>,
            cursor: &mut Cursor,
            to: IVec3,
            travel: Face,
        ) -> Option<u8> {
            let b = volume.get_with(cursor, self.block, to);
            if b == 1 {
                None
            } else if self.sky && travel == Face::NegY {
                Some(0)
            } else {
                Some(1)
            }
        }
        fn emission(&self, volume: &Volume<Cube16>, cursor: &mut Cursor, at: IVec3) -> u8 {
            if volume.get_with(cursor, self.block, at) == 2 {
                14
            } else {
                0
            }
        }
    }

    fn world() -> (Volume<Cube16>, ChannelId<u16>, ChannelId<u8>) {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, 0u16);
        let light = schema.derived_channel("light", StorageKind::Nibble, 0u8);
        let mut volume = Volume::new(schema);
        for x in -1..=1 {
            for y in -1..=1 {
                for z in -1..=1 {
                    volume.ensure_chunk(IVec3::new(x, y, z));
                }
            }
        }
        (volume, block, light)
    }

    /// Reference: Dijkstra over every loaded cell from all emitters.
    fn reference(volume: &Volume<Cube16>, rules: &Light, light: ChannelId<u8>) -> Vec<(IVec3, u8)> {
        let mut copy = volume.clone();
        for coord in copy.chunk_coords() {
            copy.chunk_mut(coord).unwrap().fill(light, 0);
        }
        let mut seeds = Vec::new();
        for y in -16..32 {
            for z in -16..32 {
                for x in -16..32 {
                    let p = IVec3::new(x, y, z);
                    let e = rules.emission(&copy, &mut Cursor::default(), p);
                    if e > 0 {
                        seeds.push((p, e));
                    }
                }
            }
        }
        Propagator::new(QueueDiscipline::BucketFifo).add(&mut copy, light, &seeds, rules);
        let mut out = Vec::new();
        for y in -16..32 {
            for z in -16..32 {
                for x in -16..32 {
                    let p = IVec3::new(x, y, z);
                    out.push((p, copy.get(light, p)));
                }
            }
        }
        out
    }

    #[test]
    fn light_spreads_with_attenuation_and_walls_block_it() {
        let (mut volume, block, light) = world();
        for y in -16..32 {
            for z in -16..32 {
                volume.set(block, IVec3::new(4, y, z), 1);
            }
        }
        volume.set(block, IVec3::ZERO, 2);
        let rules = Light { block, sky: false };
        let mut engine = Propagator::new(QueueDiscipline::BucketFifo);
        let stats = engine.add(&mut volume, light, &[(IVec3::ZERO, 14)], &rules);
        assert_eq!(volume.get(light, IVec3::ZERO), 14);
        assert_eq!(volume.get(light, IVec3::new(3, 0, 0)), 11);
        assert_eq!(volume.get(light, IVec3::new(0, 0, -5)), 9);
        assert_eq!(volume.get(light, IVec3::new(5, 0, 0)), 0, "wall blocks");
        assert!(stats.changed > 100 && stats.dirty.contains(&IVec3::new(-1, 0, 0)));
    }

    #[test]
    fn updates_match_a_full_rebuild_for_every_discipline() {
        for discipline in [
            QueueDiscipline::BucketFifo,
            QueueDiscipline::BucketLifo,
            QueueDiscipline::Fifo,
        ] {
            let (mut volume, block, light) = world();
            let rules = Light { block, sky: false };
            let mut rng = quasar_core::Rng::seed_from_u64(11);
            let mut engine = Propagator::new(discipline);
            let mut edited: Vec<IVec3> = Vec::new();
            for step in 0..120 {
                // Every third edit revisits an earlier cell, so walls and
                // lamps are opened and replaced, not only added.
                let p = if step % 3 == 2 && !edited.is_empty() {
                    edited[rng.range_u32(0..edited.len() as u32) as usize]
                } else {
                    IVec3::new(
                        rng.range_i32(-12..28),
                        rng.range_i32(-12..28),
                        rng.range_i32(-12..28),
                    )
                };
                let kind = if step % 4 == 0 {
                    2
                } else {
                    rng.range_u32(0..2) as u16
                };
                volume.set(block, p, kind);
                engine.update(&mut volume, light, &[p], &rules);
                edited.push(p);
            }
            let expected = reference(&volume, &rules, light);
            for (p, level) in expected {
                assert_eq!(volume.get(light, p), level, "{discipline:?} at {p}");
            }
        }
    }

    #[test]
    fn sky_light_falls_without_loss_and_shadows_under_roofs() {
        let (mut volume, block, light) = world();
        for x in -2..=2 {
            for z in -2..=2 {
                volume.set(block, IVec3::new(x, 10, z), 1);
            }
        }
        let rules = Light { block, sky: true };
        let seeds = sky_seeds(&volume, -16..=31, -16..=31, 31, -16, 15, |v, p| {
            v.get(block, p) == 1
        });
        let mut engine = Propagator::new(QueueDiscipline::BucketFifo);
        engine.add(&mut volume, light, &seeds, &rules);
        assert_eq!(
            volume.get(light, IVec3::new(10, -10, 10)),
            15,
            "open sky reaches down"
        );
        let under = volume.get(light, IVec3::new(0, 5, 0));
        assert!(
            under > 0 && under < 15,
            "roof shades but light leaks around: {under}"
        );
        // Removing the roof restores full sky light below it.
        let roof: Vec<IVec3> = (-2..=2)
            .flat_map(|x| (-2..=2).map(move |z| IVec3::new(x, 10, z)))
            .collect();
        for p in &roof {
            volume.set(block, *p, 0);
        }
        // Only the edited cells: light must flow in from their neighbours.
        engine.update(&mut volume, light, &roof, &rules);
        assert_eq!(volume.get(light, IVec3::new(0, 5, 0)), 15);
    }

    #[test]
    fn opening_a_wall_lets_neighbouring_light_flow_in() {
        for sky in [true, false] {
            let (mut volume, block, light) = world();
            // A sealed floor at y = 0 under open sky (or a lamp above it).
            for x in -16..32 {
                for z in -16..32 {
                    volume.set(block, IVec3::new(x, 0, z), 1);
                }
            }
            let rules = Light { block, sky };
            let mut engine = Propagator::new(QueueDiscipline::BucketFifo);
            let seeds = if rules.sky {
                sky_seeds(&volume, -16..=31, -16..=31, 31, -16, 15, |v, p| {
                    v.get(block, p) == 1
                })
            } else {
                volume.set(block, IVec3::new(4, 3, 4), 2);
                vec![(IVec3::new(4, 3, 4), 14)]
            };
            engine.add(&mut volume, light, &seeds, &rules);
            let hole = IVec3::new(4, 0, 4);
            assert_eq!(volume.get(light, hole), 0, "opaque cells stay dark");
            volume.set(block, hole, 0);
            engine.update(&mut volume, light, &[hole], &rules);
            let expected = reference(&volume, &rules, light);
            if rules.sky {
                assert_eq!(volume.get(light, hole), 15, "sky falls into the hole");
                assert_eq!(volume.get(light, hole - IVec3::Y), 15, "and below it");
            } else {
                for (p, level) in expected {
                    assert_eq!(volume.get(light, p), level, "at {p}");
                }
                assert_eq!(volume.get(light, hole), 11);
            }
            // Closing it again restores the dark below.
            volume.set(block, hole, 1);
            engine.update(&mut volume, light, &[hole], &rules);
            assert_eq!(volume.get(light, hole - IVec3::Y), 0);
        }
    }

    /// Rules where an opaque cell also blocks light leaving it (face
    /// occlusion between the two cells), like Minecraft's block light.
    struct Occluding(Light);
    impl PropagationRules<Cube16> for Occluding {
        fn cost(
            &self,
            volume: &Volume<Cube16>,
            cursor: &mut Cursor,
            to: IVec3,
            travel: Face,
        ) -> Option<u8> {
            let from = to - travel.normal();
            if volume.get_with(cursor, self.0.block, from) == 1 {
                return None;
            }
            self.0.cost(volume, cursor, to, travel)
        }
        fn emission(&self, volume: &Volume<Cube16>, cursor: &mut Cursor, at: IVec3) -> u8 {
            self.0.emission(volume, cursor, at)
        }
    }

    /// An opaque block with a 1-wide air tunnel along +X from x = 0 to 12,
    /// lit by an emitter at its start.
    fn tunnel() -> (Volume<Cube16>, ChannelId<u16>, ChannelId<u8>, Occluding) {
        let (mut volume, block, light) = world();
        for y in -3..=3 {
            for z in -3..=3 {
                for x in -2..=14 {
                    let open = y == 0 && z == 0 && (0..=12).contains(&x);
                    volume.set(block, IVec3::new(x, y, z), if open { 0 } else { 1 });
                }
            }
        }
        volume.set(block, IVec3::ZERO, 2);
        let rules = Occluding(Light { block, sky: false });
        Propagator::new(QueueDiscipline::BucketFifo).add(
            &mut volume,
            light,
            &[(IVec3::ZERO, 14)],
            &rules,
        );
        (volume, block, light, rules)
    }

    #[test]
    fn a_new_wall_darkens_the_light_behind_it() {
        let (mut volume, block, light, rules) = tunnel();
        assert_eq!(volume.get(light, IVec3::new(4, 0, 0)), 10);
        let wall = IVec3::new(2, 0, 0);
        volume.set(block, wall, 1);
        Propagator::new(QueueDiscipline::BucketFifo).update(&mut volume, light, &[wall], &rules);
        assert_eq!(volume.get(light, IVec3::new(1, 0, 0)), 13);
        for x in 2..=12 {
            assert_eq!(volume.get(light, IVec3::new(x, 0, 0)), 0, "x = {x}");
        }
    }

    #[test]
    fn remove_and_pull_in_drive_removal_by_hand() {
        let (mut volume, block, light, rules) = tunnel();
        let mut engine = Propagator::new(QueueDiscipline::BucketFifo);
        // ExactCost judges the wall cell by the rules after the edit: it
        // blocks every face, so nothing past it counts as dependent.
        let wall = IVec3::new(2, 0, 0);
        let old = volume.get(light, wall);
        volume.set(block, wall, 1);
        engine.remove(
            &mut volume,
            light,
            &[(wall, old)],
            Dependency::ExactCost,
            &rules,
        );
        assert_eq!(volume.get(light, wall), 0);
        assert_eq!(
            volume.get(light, IVec3::new(3, 0, 0)),
            11,
            "stale light kept"
        );
        // LevelBelow clears it.
        let stale = volume.get(light, IVec3::new(3, 0, 0));
        engine.remove(
            &mut volume,
            light,
            &[(IVec3::new(3, 0, 0), stale + 1)],
            Dependency::LevelBelow,
            &rules,
        );
        assert_eq!(volume.get(light, IVec3::new(8, 0, 0)), 0);
        // Opening the wall again: pull the neighbours' light into it.
        volume.set(block, wall, 0);
        let stats = engine.pull_in(&mut volume, light, &[wall], &rules);
        assert_eq!(volume.get(light, wall), 12);
        assert_eq!(volume.get(light, IVec3::new(4, 0, 0)), 10);
        assert!(stats.changed >= 11);
    }

    /// `Light` plus a portal: light reaching `from` also lights `to` at the
    /// same level (and clears it on removal), not spreading back towards
    /// `-X`.
    struct Portal {
        light: Light,
        from: IVec3,
        to: IVec3,
    }
    impl PropagationRules<Cube16> for Portal {
        fn cost(
            &self,
            volume: &Volume<Cube16>,
            cursor: &mut Cursor,
            to: IVec3,
            travel: Face,
        ) -> Option<u8> {
            self.light.cost(volume, cursor, to, travel)
        }
        fn emission(&self, volume: &Volume<Cube16>, cursor: &mut Cursor, at: IVec3) -> u8 {
            self.light.emission(volume, cursor, at)
        }
        fn links(
            &self,
            _: &Volume<Cube16>,
            _: &mut Cursor,
            reached: IVec3,
            _: Face,
            level: u8,
            out: &mut LinkSink,
        ) {
            if reached == self.from {
                out.raise(self.to, level).skip = Some(Face::NegX);
                out.clear(self.to, level);
            }
        }
    }

    #[test]
    fn links_carry_light_through_portals_and_clear_it_again() {
        let (mut volume, block, light) = world();
        // Two sealed rooms: x in -12..=-4 and x in 4..=12 (walls at -3..=3).
        for y in -16..32 {
            for z in -16..32 {
                for x in -3..=3 {
                    volume.set(block, IVec3::new(x, y, z), 1);
                }
            }
        }
        let lamp = IVec3::new(-8, 0, 0);
        volume.set(block, lamp, 2);
        let rules = Portal {
            light: Light { block, sky: false },
            from: IVec3::new(-5, 0, 0),
            to: IVec3::new(5, 0, 0),
        };
        let mut engine = Propagator::new(QueueDiscipline::BucketFifo);
        engine.add(&mut volume, light, &[(lamp, 14)], &rules);
        assert_eq!(volume.get(light, IVec3::new(-5, 0, 0)), 11);
        assert_eq!(
            volume.get(light, IVec3::new(5, 0, 0)),
            11,
            "through the portal"
        );
        assert_eq!(volume.get(light, IVec3::new(8, 0, 0)), 8);
        // Not 10 straight back through -X: only 8, around through y = +-1.
        assert_eq!(
            volume.get(light, IVec3::new(4, 0, 0)),
            8,
            "skips back towards -X"
        );
        // Removing the lamp clears both sides.
        volume.set(block, lamp, 0);
        engine.update(&mut volume, light, &[lamp], &rules);
        for x in [-8, -5, 5, 8] {
            assert_eq!(volume.get(light, IVec3::new(x, 0, 0)), 0, "x = {x}");
        }
    }

    /// `Portal` with a game face order and a tag on the portal's target:
    /// light leaves a tagged cell without loss.
    struct Ordered {
        portal: Portal,
        faces: [Face; 6],
        tag: u8,
        reached: std::cell::RefCell<Vec<IVec3>>,
    }
    impl PropagationRules<Cube16> for Ordered {
        fn cost(
            &self,
            volume: &Volume<Cube16>,
            cursor: &mut Cursor,
            to: IVec3,
            travel: Face,
        ) -> Option<u8> {
            self.portal.cost(volume, cursor, to, travel)
        }
        fn cost_tagged(
            &self,
            volume: &Volume<Cube16>,
            cursor: &mut Cursor,
            to: IVec3,
            travel: Face,
            level: u8,
            tag: u8,
        ) -> Option<u8> {
            let cost = self.cost_from(volume, cursor, to, travel, level)?;
            Some(if tag == 7 { 0 } else { cost })
        }
        fn emission(&self, volume: &Volume<Cube16>, cursor: &mut Cursor, at: IVec3) -> u8 {
            self.portal.emission(volume, cursor, at)
        }
        fn faces(&self) -> [Face; 6] {
            self.faces
        }
        fn links(
            &self,
            volume: &Volume<Cube16>,
            cursor: &mut Cursor,
            reached: IVec3,
            travel: Face,
            level: u8,
            out: &mut LinkSink,
        ) {
            let _ = (volume, cursor, travel);
            self.reached.borrow_mut().push(reached);
            if reached == self.portal.from {
                let link = out.raise(self.portal.to, level);
                link.skip = Some(Face::NegX);
                link.tag = self.tag;
                out.clear(self.portal.to, level).tag = self.tag;
            }
        }
    }

    #[test]
    fn games_choose_the_face_order_and_tag_link_targets() {
        let mut reversed = Face::ALL;
        reversed.reverse();
        for (faces, tag) in [(Face::ALL, 0), (reversed, 7)] {
            let (mut volume, block, light) = world();
            for y in -16..32 {
                for z in -16..32 {
                    for x in -3..=3 {
                        volume.set(block, IVec3::new(x, y, z), 1);
                    }
                }
            }
            let lamp = IVec3::new(-8, 0, 0);
            volume.set(block, lamp, 2);
            let rules = Ordered {
                portal: Portal {
                    light: Light { block, sky: false },
                    from: IVec3::new(-5, 0, 0),
                    to: IVec3::new(5, 0, 0),
                },
                faces,
                tag,
                reached: Default::default(),
            };
            let mut engine = Propagator::new(QueueDiscipline::Fifo);
            engine.add(&mut volume, light, &[(lamp, 14)], &rules);
            // The seed's neighbours are written in the game's order.
            let first: Vec<IVec3> = rules.reached.borrow()[..6].to_vec();
            let expected: Vec<IVec3> = faces.iter().map(|f| lamp + f.normal()).collect();
            assert_eq!(first, expected);
            // Light leaves the tagged target without loss.
            assert_eq!(volume.get(light, IVec3::new(5, 0, 0)), 11);
            let next = volume.get(light, IVec3::new(6, 0, 0));
            assert_eq!(next, if tag == 7 { 11 } else { 10 });
            assert_eq!(volume.get(light, IVec3::new(7, 0, 0)), next - 1);
            // Removal walks the same order and clears what the tag lit.
            rules.reached.borrow_mut().clear();
            volume.set(block, lamp, 0);
            engine.update(&mut volume, light, &[lamp], &rules);
            for x in [-8, -5, 5, 6, 8] {
                assert_eq!(volume.get(light, IVec3::new(x, 0, 0)), 0, "x = {x}");
            }
            let cleared: Vec<IVec3> = rules.reached.borrow()[..6].to_vec();
            assert_eq!(cleared, expected);
        }
    }

    #[test]
    fn equal_seeds_flood_newly_loaded_chunks() {
        let (mut volume, block, light) = world();
        let rules = Light { block, sky: false };
        let mut engine = Propagator::new(QueueDiscipline::BucketFifo);
        // Light the loaded region, then load a neighbour chunk that starts dark.
        engine.add(&mut volume, light, &[(IVec3::new(31, 0, 0), 14)], &rules);
        assert_eq!(volume.get(light, IVec3::new(32, 0, 0)), 0, "not loaded yet");
        volume.ensure_chunk(IVec3::new(2, 0, 0));
        let border: Vec<(IVec3, u8)> = (-16..32)
            .flat_map(|y| (-16..32).map(move |z| IVec3::new(31, y, z)))
            .map(|p| (p, volume.get(light, p)))
            .collect();
        let stats = engine.add(&mut volume, light, &border, &rules);
        assert_eq!(volume.get(light, IVec3::new(32, 0, 0)), 13);
        assert_eq!(volume.get(light, IVec3::new(35, 0, 0)), 10);
        assert!(stats.dirty.contains(&IVec3::new(2, 0, 0)));
    }

    /// A game's own light storage: packed 4-bit layers per chunk (`None`:
    /// a layer the game leaves out), blocks in a separate volume.
    struct Packed<'a> {
        blocks: &'a Volume<Cube16>,
        cursor: Cursor,
        layers: std::collections::HashMap<IVec3, Option<Box<[u8; 2048]>>>,
        /// Chunks whose absent layer `set` will not create.
        refuse: Vec<IVec3>,
        /// The cell last entered, with its chunk and index.
        near: Option<(IVec3, IVec3, usize)>,
    }

    impl Packed<'_> {
        fn slot(cell: IVec3) -> (IVec3, usize) {
            let local = Cube16::local_of(cell).as_ivec3();
            (
                Cube16::chunk_of(cell),
                (local.x + 16 * (local.z + 16 * local.y)) as usize,
            )
        }
    }

    impl LevelField for Packed<'_> {
        type Layout = Cube16;
        fn loaded(&mut self, chunk: IVec3) -> bool {
            self.layers.contains_key(&chunk)
        }
        fn get(&mut self, cell: IVec3) -> Option<u8> {
            let (chunk, i) = Self::slot(cell);
            let layer = self.layers.get(&chunk)?.as_ref()?;
            Some((layer[i / 2] >> ((i & 1) * 4)) & 15)
        }
        fn enter(&mut self, cell: IVec3) {
            let (chunk, i) = Self::slot(cell);
            self.near = Some((cell, chunk, i));
        }
        fn get_step(&mut self, cell: IVec3, face: Face) -> Option<u8> {
            let (entered, chunk, i) = self.near.expect("entered first");
            assert_eq!(entered, cell);
            let to = cell + face.normal();
            if Cube16::chunk_of(to) != chunk {
                return self.get(to);
            }
            let offset = [-1, 1, -256, 256, -16, 16][face.index()];
            let i = i.wrapping_add_signed(offset);
            let layer = self.layers.get(&chunk)?.as_ref()?;
            Some((layer[i / 2] >> ((i & 1) * 4)) & 15)
        }
        fn set(&mut self, cell: IVec3, level: u8) -> Option<u8> {
            let (chunk, i) = Self::slot(cell);
            let refuse = self.refuse.contains(&chunk);
            let slot = self.layers.get_mut(&chunk)?;
            if slot.is_none() {
                if level == 0 {
                    return Some(0);
                }
                if refuse {
                    return None;
                }
                *slot = Some(Box::new([0; 2048]));
            }
            let byte = &mut slot.as_mut().unwrap()[i / 2];
            let shift = (i & 1) * 4;
            let old = (*byte >> shift) & 15;
            *byte = (*byte & !(15 << shift)) | (level << shift);
            Some(old)
        }
    }

    /// The same rules, reading blocks through the game's field.
    struct PackedLight(Light);
    impl FieldRules<Packed<'_>> for PackedLight {
        fn cost(&self, field: &mut Packed<'_>, to: IVec3, travel: Face) -> Option<u8> {
            self.0.cost(field.blocks, &mut field.cursor, to, travel)
        }
        fn emission(&self, field: &mut Packed<'_>, at: IVec3) -> u8 {
            self.0.emission(field.blocks, &mut field.cursor, at)
        }
    }

    #[test]
    fn game_fields_with_packed_absent_layers_match_volume_channels() {
        for discipline in [QueueDiscipline::BucketFifo, QueueDiscipline::Fifo] {
            let (mut volume, block, light) = world();
            let mut blocks = volume.clone();
            let rules = Light { block, sky: false };
            let mut rng = quasar_core::Rng::seed_from_u64(5);
            let mut by_volume = Propagator::new(discipline);
            let mut by_field = Propagator::new(discipline);
            // Every layer starts absent: the field creates them as light
            // arrives.
            let mut layers: std::collections::HashMap<IVec3, Option<Box<[u8; 2048]>>> = volume
                .chunk_coords()
                .into_iter()
                .map(|c| (c, None))
                .collect();
            for step in 0..80 {
                let p = IVec3::new(
                    rng.range_i32(-12..28),
                    rng.range_i32(-12..28),
                    rng.range_i32(-12..28),
                );
                let kind = if step % 3 == 0 {
                    2
                } else {
                    rng.range_u32(0..2) as u16
                };
                volume.set(block, p, kind);
                blocks.set(block, p, kind);
                let a = by_volume.update(&mut volume, light, &[p], &rules);
                let mut field = Packed {
                    blocks: &blocks,
                    cursor: Cursor::default(),
                    layers: std::mem::take(&mut layers),
                    refuse: Vec::new(),
                    near: None,
                };
                let b =
                    by_field.update_in(&mut field, &[p], &PackedLight(Light { block, sky: false }));
                layers = field.layers;
                assert_eq!(
                    a, b,
                    "{discipline:?} step {step}: same changes and dirty chunks"
                );
            }
            let mut field = Packed {
                blocks: &blocks,
                cursor: Cursor::default(),
                layers,
                refuse: Vec::new(),
                near: None,
            };
            for y in -16..32 {
                for z in -16..32 {
                    for x in -16..32 {
                        let p = IVec3::new(x, y, z);
                        assert_eq!(
                            field.get(p).unwrap_or(0),
                            volume.get(light, p),
                            "{discipline:?} at {p}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_field_can_refuse_to_store_levels_in_absent_layers() {
        let (volume, block, _) = world();
        let mut blocks = volume.clone();
        blocks.set(block, IVec3::new(14, 5, 5), 2);
        let rules = PackedLight(Light { block, sky: false });
        let mut field = Packed {
            blocks: &blocks,
            cursor: Cursor::default(),
            layers: volume
                .chunk_coords()
                .into_iter()
                .map(|c| (c, None))
                .collect(),
            refuse: vec![IVec3::new(1, 0, 0)],
            near: None,
        };
        let stats = Propagator::default().add_in(&mut field, &[(IVec3::new(14, 5, 5), 14)], &rules);
        assert_eq!(field.get(IVec3::new(15, 5, 5)), Some(13));
        assert_eq!(
            field.get(IVec3::new(16, 5, 5)),
            None,
            "refused layer stays absent"
        );
        assert_eq!(field.get(IVec3::new(17, 5, 5)), None);
        assert!(field.layers[&IVec3::new(1, 0, 0)].is_none());
        assert!(stats.changed > 0 && stats.dirty.contains(&IVec3::ZERO));
    }

    /// `Light` with the least cost stated.
    struct Quick(Light);
    impl PropagationRules<Cube16> for Quick {
        fn min_cost(&self) -> u8 {
            1
        }
        fn cost(
            &self,
            volume: &Volume<Cube16>,
            cursor: &mut Cursor,
            to: IVec3,
            travel: Face,
        ) -> Option<u8> {
            self.0.cost(volume, cursor, to, travel)
        }
        fn emission(&self, volume: &Volume<Cube16>, cursor: &mut Cursor, at: IVec3) -> u8 {
            self.0.emission(volume, cursor, at)
        }
    }

    #[test]
    fn directional_runs_match_a_full_rebuild() {
        let (mut volume, block, light) = world();
        let rules = Quick(Light { block, sky: false });
        let mut rng = quasar_core::Rng::seed_from_u64(21);
        let mut engine = Propagator::new(QueueDiscipline::BucketFifo);
        for step in 0..120 {
            let cell = IVec3::new(
                rng.range_i32(-6..14),
                rng.range_i32(-6..14),
                rng.range_i32(-6..14),
            );
            let kind = if step % 4 == 0 {
                2
            } else {
                rng.range_u32(0..2) as u16
            };
            volume.set(block, cell, kind);
            let old = volume.get(light, cell);
            volume.set(light, cell, 0);
            // Level 1 clears nothing: it asks lit neighbours to spread in.
            let removals = [QueueEntry::removal(cell, old.max(1))];
            let raise = [QueueEntry::raise(cell, 14)];
            let spreads = if kind == 2 { &raise[..] } else { &[] };
            engine.run(&mut volume, light, &removals, spreads, &rules);
        }
        for (p, level) in reference(&volume, &rules.0, light) {
            assert_eq!(volume.get(light, p), level, "at {p}");
        }
    }

    #[test]
    fn runs_only_spread_through_the_faces_asked_for() {
        let (mut volume, block, light) = world();
        let rules = Light { block, sky: false };
        let mut engine = Propagator::default();
        // A lit cell beside a region that was never lit.
        let lit = IVec3::new(0, 0, 0);
        volume.set(light, lit, 5);
        let up = QueueEntry::spread(lit, 5).through(FaceMask::only(Face::PosY));
        let stats = engine.run(&mut volume, light, &[], &[up], &rules);
        assert_eq!(volume.get(light, IVec3::new(0, 1, 0)), 4);
        // Reached from above and around, not from the entry's other faces.
        assert_eq!(volume.get(light, IVec3::new(1, 0, 0)), 2);
        assert!(stats.changed > 0);
        // A removal next to a brighter cell asks it to spread back only
        // towards the cleared cell.
        let (mut volume, block, light) = world();
        let rules = Light { block, sky: false };
        volume.set(light, IVec3::new(1, 0, 0), 9);
        let removal = QueueEntry::removal(lit, 3).through(FaceMask::only(Face::PosX));
        engine.run(&mut volume, light, &[removal], &[], &rules);
        assert_eq!(volume.get(light, lit), 8);
        assert_eq!(
            volume.get(light, IVec3::new(2, 0, 0)),
            4,
            "around, not across"
        );
        // Entries whose cell changed are dropped; a raise writes the cell.
        let (mut volume, block, light) = world();
        let rules = Light { block, sky: false };
        let stale = QueueEntry::spread(lit, 7);
        let stats = engine.run(&mut volume, light, &[], &[stale], &rules);
        assert_eq!(stats, PropagationStats::default());
        engine.run(
            &mut volume,
            light,
            &[],
            &[QueueEntry::raise(lit, 7)],
            &rules,
        );
        assert_eq!(volume.get(light, lit), 7);
        assert_eq!(volume.get(light, IVec3::new(0, -1, 0)), 6);
    }

    #[test]
    fn runs_follow_clear_links_into_dark_cells() {
        let (mut volume, block, light) = world();
        let rules = Portal {
            light: Light { block, sky: false },
            from: IVec3::new(-5, 0, 0),
            to: IVec3::new(5, 0, 0),
        };
        // The portal's target is dark, but what it lit beyond is not.
        volume.set(light, rules.from, 9);
        volume.set(light, IVec3::new(6, 0, 0), 8);
        volume.set(light, IVec3::new(4, 0, 0), 8);
        let removal = QueueEntry::removal(IVec3::new(-6, 0, 0), 10);
        Propagator::default().run(&mut volume, light, &[removal], &[], &rules);
        assert_eq!(volume.get(light, rules.from), 0);
        assert_eq!(volume.get(light, IVec3::new(6, 0, 0)), 0);
        assert_eq!(volume.get(light, IVec3::new(4, 0, 0)), 0);
    }

    #[test]
    fn dirty_chunks_can_keep_their_first_write_order() {
        let (mut volume, block, light) = world();
        let rules = Light { block, sky: false };
        let mut engine = Propagator::new(QueueDiscipline::Fifo);
        let seeds = [(IVec3::new(20, 8, 8), 6), (IVec3::new(8, 8, 8), 14)];
        let sorted = engine.add(&mut volume.clone(), light, &seeds, &rules).dirty;
        engine.set_dirty_order(DirtyOrder::FirstWrite);
        let ordered = engine.add(&mut volume, light, &seeds, &rules).dirty;
        assert_eq!(ordered[0], IVec3::new(1, 0, 0), "written first");
        assert_ne!(ordered, sorted);
        let mut again = ordered;
        again.sort_by_key(|c| (c.x, c.y, c.z));
        assert_eq!(again, sorted, "the same chunks, each once");
    }

    /// Counts the cells links are asked for.
    struct Counted {
        light: Light,
        min_cost: u8,
        asked: std::cell::Cell<usize>,
    }
    impl PropagationRules<Cube16> for Counted {
        fn min_cost(&self) -> u8 {
            self.min_cost
        }
        fn cost(
            &self,
            volume: &Volume<Cube16>,
            cursor: &mut Cursor,
            to: IVec3,
            travel: Face,
        ) -> Option<u8> {
            self.light.cost(volume, cursor, to, travel)
        }
        fn emission(&self, volume: &Volume<Cube16>, cursor: &mut Cursor, at: IVec3) -> u8 {
            self.light.emission(volume, cursor, at)
        }
        fn links(
            &self,
            _: &Volume<Cube16>,
            _: &mut Cursor,
            _: IVec3,
            _: Face,
            _: u8,
            _: &mut LinkSink,
        ) {
            self.asked.set(self.asked.get() + 1);
        }
    }

    #[test]
    fn cells_too_dim_to_spread_are_still_written_and_linked() {
        let at = IVec3::new(3, 4, 5);
        let run = |min_cost: u8, by_run: bool| {
            let (mut volume, block, light) = world();
            let rules = Counted {
                light: Light { block, sky: false },
                min_cost,
                asked: Default::default(),
            };
            let mut engine = Propagator::default();
            let mut stats = if by_run {
                // One emitter too dim to spread, and one that does.
                let dim = QueueEntry::raise(IVec3::new(-9, 0, 0), 1);
                let spreads = [dim, QueueEntry::raise(at, 6)];
                engine.run(&mut volume, light, &[], &spreads, &rules)
            } else {
                engine.add(&mut volume, light, &[(at, 6)], &rules)
            };
            stats.dirty.clear();
            let levels: Vec<u8> = (-16..32)
                .flat_map(|x| (-16..32).map(move |y| IVec3::new(x, y, 5)))
                .chain([IVec3::new(-9, 0, 0)])
                .map(|p| volume.get(light, p))
                .collect();
            (stats, levels, rules.asked.get())
        };
        for by_run in [false, true] {
            assert_eq!(run(0, by_run), run(1, by_run));
            assert_eq!(run(1, by_run).1.last(), Some(&u8::from(by_run)));
        }
    }

    #[test]
    fn dirty_chunks_can_be_left_uncollected() {
        let (mut volume, block, light) = world();
        let rules = Light { block, sky: false };
        let mut engine = Propagator::default();
        engine.set_dirty_order(DirtyOrder::None);
        let seeds = [(IVec3::new(8, 8, 8), 14)];
        let stats = engine.add(&mut volume.clone(), light, &seeds, &rules);
        assert!(stats.changed > 0 && stats.dirty.is_empty());
        engine.set_dirty_order(DirtyOrder::Sorted);
        let stats = engine.add(&mut volume, light, &seeds, &rules);
        assert!(!stats.dirty.is_empty());
    }
}
