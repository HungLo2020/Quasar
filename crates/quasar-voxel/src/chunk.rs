//! Channel schemas and chunks.
//!
//! A [`Schema`] lists a volume's channels: per-voxel attributes, each with
//! its own value type, storage strategy, default and palette policy. Games
//! define the channels they need (block state, light, density, material,
//! orientation, fluid level, ...) and access them through typed
//! [`ChannelId`] handles. Accessors are monomorphised per value type.
use crate::layout::ChunkLayout;
use crate::storage::{FastPalette, PalettePolicy, Paletted, Raw, Storage, StorageKind, Value};
use quasar_math::UVec3;
use std::marker::PhantomData;
use std::sync::Arc;

/// Raw width of a channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RawKind {
    U8,
    U16,
    U32,
}

/// One channel's definition.
#[derive(Clone, Debug)]
pub struct ChannelDef {
    pub name: String,
    pub raw: RawKind,
    pub kind: StorageKind,
    /// Raw default value of absent voxels and new chunks.
    pub default: u32,
    pub policy: Arc<dyn PalettePolicy>,
    /// Derived channels (light, caches) are not part of edit deltas.
    pub derived: bool,
    /// Resolution: one value per `2^shift` voxels along each axis (0 for
    /// one value per voxel). See [`Schema::coarse_channel`].
    pub shift: u8,
}

impl ChannelDef {
    /// Values this channel stores per chunk of layout `L`.
    pub fn stored_len<L: ChunkLayout>(&self) -> usize {
        coarse_len::<L>(self.shift)
    }

    /// What is left of `value` when this channel stores it: the bits that
    /// fit.
    #[inline]
    pub fn stored(&self, value: u32) -> u32 {
        match self.raw {
            RawKind::U8 if self.kind == StorageKind::Nibble => value & 15,
            RawKind::U8 => value & 0xff,
            RawKind::U16 => value & 0xffff,
            RawKind::U32 => value,
        }
    }
}

/// Values per chunk of `L` for a channel of resolution `shift`.
#[inline]
pub(crate) fn coarse_len<L: ChunkLayout>(shift: u8) -> usize {
    if shift == 0 {
        L::VOLUME
    } else {
        let n = (L::EDGE >> shift).max(1);
        n * n * n
    }
}

/// Storage index of chunk-local `local` in a channel of resolution `shift`:
/// the layout's order at full resolution, otherwise `x`, then `z`, then `y`
/// over the coarse cells.
#[inline]
pub(crate) fn coarse_index<L: ChunkLayout>(shift: u8, local: UVec3) -> usize {
    if shift == 0 {
        L::index_of(local)
    } else {
        let n = (L::EDGE >> shift).max(1) as u32;
        let c = local >> u32::from(shift);
        ((c.y * n + c.z) * n + c.x) as usize
    }
}

/// Typed handle to a channel of a [`Schema`].
#[derive(Debug)]
pub struct ChannelId<T> {
    index: u16,
    shift: u8,
    _value: PhantomData<fn() -> T>,
}
impl<T> Clone for ChannelId<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for ChannelId<T> {}
impl<T> PartialEq for ChannelId<T> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}
impl<T> Eq for ChannelId<T> {}
impl<T> std::hash::Hash for ChannelId<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.index.hash(state);
    }
}

impl<T> ChannelId<T> {
    pub fn index(self) -> usize {
        usize::from(self.index)
    }
    /// The channel's resolution (see [`ChannelDef::shift`]).
    pub fn shift(self) -> u8 {
        self.shift
    }
    /// Re-types a raw index of a full-resolution channel. Accessors panic if
    /// the raw width does not match. Use [`Schema::find`] for coarse ones.
    pub fn from_index(index: usize) -> Self {
        Self::with_shift(index, 0)
    }
    fn with_shift(index: usize, shift: u8) -> Self {
        Self {
            index: index as u16,
            shift,
            _value: PhantomData,
        }
    }
}

/// The raw value that a channel of `kind` keeps of `value`.
#[inline]
fn stored<T: Value>(value: T, kind: StorageKind) -> T::Raw {
    let raw = value.to_raw();
    match kind {
        StorageKind::Nibble => <T::Raw as Raw>::from_u32(raw.to_u32() & 15),
        _ => raw,
    }
}

/// Channel list of a volume.
#[derive(Clone, Debug, Default)]
pub struct Schema {
    channels: Vec<ChannelDef>,
}

fn raw_kind<R: Raw>() -> RawKind {
    match R::BITS {
        8 => RawKind::U8,
        16 => RawKind::U16,
        _ => RawKind::U32,
    }
}

impl Schema {
    pub fn new() -> Self {
        Self::default()
    }
    /// Adds a channel with Quasar's fast palette policy.
    pub fn channel<T: Value>(&mut self, name: &str, kind: StorageKind, default: T) -> ChannelId<T> {
        self.channel_with_policy(name, kind, default, Arc::new(FastPalette))
    }
    /// Adds a channel with an explicit palette policy.
    pub fn channel_with_policy<T: Value>(
        &mut self,
        name: &str,
        kind: StorageKind,
        default: T,
        policy: Arc<dyn PalettePolicy>,
    ) -> ChannelId<T> {
        assert!(self.channels.len() < u16::MAX as usize, "too many channels");
        assert!(
            kind != StorageKind::Nibble || <T::Raw as Raw>::BITS == 8,
            "nibble channels must be 8-bit"
        );
        self.channels.push(ChannelDef {
            name: name.to_owned(),
            raw: raw_kind::<T::Raw>(),
            kind,
            default: default.to_raw().to_u32(),
            policy,
            derived: false,
            shift: 0,
        });
        ChannelId::from_index(self.channels.len() - 1)
    }
    /// Adds a lower-resolution channel: one value per `2^shift` voxels along
    /// each axis (`shift` 2 stores one value per 4x4x4 block), for data that
    /// changes slowly across space such as biomes, climate, moisture or
    /// pathing cost. Reads and writes still take voxel coordinates; a write
    /// sets the whole coarse cell. `shift` must be smaller than the chunk
    /// layout's `LOG2` (at most 5).
    pub fn coarse_channel<T: Value>(
        &mut self,
        name: &str,
        kind: StorageKind,
        default: T,
        shift: u8,
    ) -> ChannelId<T> {
        assert!(shift <= 5, "coarse channel shift {shift} is above 5");
        let id = self.channel(name, kind, default);
        self.channels[id.index()].shift = shift;
        ChannelId::with_shift(id.index(), shift)
    }
    /// Adds a derived channel (excluded from edit deltas; e.g. light).
    pub fn derived_channel<T: Value>(
        &mut self,
        name: &str,
        kind: StorageKind,
        default: T,
    ) -> ChannelId<T> {
        let id = self.channel(name, kind, default);
        self.channels[id.index()].derived = true;
        id
    }
    pub fn channels(&self) -> &[ChannelDef] {
        &self.channels
    }
    pub fn len(&self) -> usize {
        self.channels.len()
    }
    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
    }
    /// Channel by name.
    pub fn find<T: Value>(&self, name: &str) -> Option<ChannelId<T>> {
        let index = self.channels.iter().position(|c| c.name == name)?;
        (self.channels[index].raw == raw_kind::<T::Raw>())
            .then(|| ChannelId::with_shift(index, self.channels[index].shift))
    }
    pub fn def<T>(&self, id: ChannelId<T>) -> &ChannelDef {
        &self.channels[id.index()]
    }
    pub(crate) fn empty_data(&self) -> Box<[ChannelData]> {
        self.channels
            .iter()
            .map(|c| match c.raw {
                RawKind::U8 => ChannelData::U8(Storage::Uniform(c.default as u8)),
                RawKind::U16 => ChannelData::U16(Storage::Uniform(c.default as u16)),
                RawKind::U32 => ChannelData::U32(Storage::Uniform(c.default)),
            })
            .collect()
    }
}

/// Type-erased storage of one channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelData {
    U8(Storage<u8>),
    U16(Storage<u16>),
    U32(Storage<u32>),
}

impl ChannelData {
    pub fn get_u32(&self, index: usize) -> u32 {
        match self {
            Self::U8(s) => u32::from(s.get(index)),
            Self::U16(s) => u32::from(s.get(index)),
            Self::U32(s) => s.get(index),
        }
    }
    pub fn uniform_u32(&self) -> Option<u32> {
        match self {
            Self::U8(s) => s.uniform().map(u32::from),
            Self::U16(s) => s.uniform().map(u32::from),
            Self::U32(s) => s.uniform(),
        }
    }
    pub(crate) fn set_u32(
        &mut self,
        len: usize,
        index: usize,
        value: u32,
        def: &ChannelDef,
    ) -> u32 {
        match self {
            Self::U8(s) => u32::from(s.set(len, index, value as u8, def.kind, &*def.policy)),
            Self::U16(s) => u32::from(s.set(len, index, value as u16, def.kind, &*def.policy)),
            Self::U32(s) => s.set(len, index, value, def.kind, &*def.policy),
        }
    }
    pub fn memory_bytes(&self) -> usize {
        match self {
            Self::U8(s) => s.memory_bytes(),
            Self::U16(s) => s.memory_bytes(),
            Self::U32(s) => s.memory_bytes(),
        }
    }
    pub(crate) fn compact(&mut self, len: usize, def: &ChannelDef) {
        match self {
            Self::U8(s) => s.compact(len, def.kind, &*def.policy),
            Self::U16(s) => s.compact(len, def.kind, &*def.policy),
            Self::U32(s) => s.compact(len, def.kind, &*def.policy),
        }
    }
    pub fn for_each_u32(&self, len: usize, mut visit: impl FnMut(usize, u32)) {
        match self {
            Self::U8(s) => s.for_each(len, |i, v| visit(i, u32::from(v))),
            Self::U16(s) => s.for_each(len, |i, v| visit(i, u32::from(v))),
            Self::U32(s) => s.for_each(len, visit),
        }
    }
}

/// One chunk: every channel's storage plus bookkeeping.
#[derive(Clone, Debug)]
pub struct Chunk<L: ChunkLayout> {
    channels: Box<[ChannelData]>,
    revision: u64,
    edited: bool,
    _layout: PhantomData<L>,
}

impl<L: ChunkLayout> Chunk<L> {
    /// A chunk with every channel at its default.
    pub fn new(schema: &Schema) -> Self {
        Self {
            channels: schema.empty_data(),
            revision: 0,
            edited: false,
            _layout: PhantomData,
        }
    }
    /// Increments whenever any voxel changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// Whether non-derived channels were edited since creation or the last
    /// [`Self::clear_edited`] (i.e. the chunk differs from its source).
    pub fn is_edited(&self) -> bool {
        self.edited
    }
    pub fn clear_edited(&mut self) {
        self.edited = false;
    }
    pub(crate) fn mark_edited(&mut self) {
        self.edited = true;
    }
    pub(crate) fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
    pub fn channel_data(&self, index: usize) -> &ChannelData {
        &self.channels[index]
    }
    /// Typed storage of a channel.
    #[inline]
    pub fn storage<T: Value>(&self, id: ChannelId<T>) -> &Storage<T::Raw> {
        <T::Raw as Raw>::data(&self.channels[id.index()]).expect("channel raw width mismatch")
    }
    #[inline]
    pub fn get<T: Value>(&self, id: ChannelId<T>, local: UVec3) -> T {
        T::from_raw(self.storage(id).get(coarse_index::<L>(id.shift, local)))
    }
    /// Reads by storage index (the layout's order; coarse channels use
    /// their own order, see [`Schema::coarse_channel`]).
    #[inline]
    pub fn get_index<T: Value>(&self, id: ChannelId<T>, index: usize) -> T {
        T::from_raw(self.storage(id).get(index))
    }
    /// Sets one voxel; returns the previous value. Does not mark edits;
    /// prefer [`crate::Volume::set`] for tracked changes.
    pub fn set<T: Value>(
        &mut self,
        schema: &Schema,
        id: ChannelId<T>,
        local: UVec3,
        value: T,
    ) -> T {
        self.set_index(schema, id, coarse_index::<L>(id.shift, local), value)
    }
    pub fn set_index<T: Value>(
        &mut self,
        schema: &Schema,
        id: ChannelId<T>,
        index: usize,
        value: T,
    ) -> T {
        let def = &schema.channels()[id.index()];
        let storage = <T::Raw as Raw>::data_mut(&mut self.channels[id.index()])
            .expect("channel raw width mismatch");
        let value = stored(value, def.kind);
        let old = storage.set(def.stored_len::<L>(), index, value, def.kind, &*def.policy);
        if old != value {
            self.bump();
        }
        T::from_raw(old)
    }
    pub(crate) fn set_raw(
        &mut self,
        schema: &Schema,
        channel: usize,
        index: usize,
        value: u32,
    ) -> u32 {
        let def = &schema.channels()[channel];
        let value = def.stored(value);
        let old = self.channels[channel].set_u32(def.stored_len::<L>(), index, value, def);
        if old != value {
            self.bump();
        }
        old
    }
    /// Replaces a channel from a full array in index order, choosing the
    /// most compact storage (uniform when all values match). The fast path
    /// for generators.
    pub fn write_all<T: Value>(&mut self, schema: &Schema, id: ChannelId<T>, values: &[T]) {
        let def = &schema.channels()[id.index()];
        let len = def.stored_len::<L>();
        assert_eq!(
            values.len(),
            len,
            "write_all needs one value per stored cell"
        );
        let first = stored(values[0], def.kind);
        let storage = if values.iter().all(|v| stored(*v, def.kind) == first) {
            Storage::Uniform(first)
        } else {
            let raw: Vec<T::Raw> = values.iter().map(|v| stored(*v, def.kind)).collect();
            match def.kind {
                StorageKind::Dense => Storage::Dense(raw.into_boxed_slice()),
                StorageKind::Paletted => {
                    Storage::Paletted(Box::new(Paletted::of(&raw, &*def.policy)))
                }
                _ => {
                    // A sparse chunk lists what differs from this value.
                    let mut storage = Storage::Uniform(<T::Raw as Raw>::from_u32(def.default));
                    for (i, v) in raw.iter().enumerate() {
                        storage.set(len, i, *v, def.kind, &*def.policy);
                    }
                    storage
                }
            }
        };
        self.channels[id.index()] = <T::Raw as Raw>::wrap(storage);
        self.bump();
    }
    /// Fills a channel with one value, which must be one the channel can
    /// store (0..=15 for nibbles).
    pub fn fill<T: Value>(&mut self, id: ChannelId<T>, value: T) {
        self.channels[id.index()] = <T::Raw as Raw>::wrap(Storage::Uniform(value.to_raw()));
        self.bump();
    }
    /// Re-encodes every channel compactly.
    pub fn compact(&mut self, schema: &Schema) {
        for (data, def) in self.channels.iter_mut().zip(schema.channels()) {
            data.compact(def.stored_len::<L>(), def);
        }
    }
    pub fn memory_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.channels.len() * std::mem::size_of::<ChannelData>()
            + self
                .channels
                .iter()
                .map(ChannelData::memory_bytes)
                .sum::<usize>()
    }
    pub(crate) fn data_mut(&mut self) -> &mut [ChannelData] {
        &mut self.channels
    }
    /// Raw read of a channel at chunk-local `local`.
    pub fn get_raw_local(&self, schema: &Schema, channel: usize, local: UVec3) -> u32 {
        let shift = schema.channels()[channel].shift;
        self.channels[channel].get_u32(coarse_index::<L>(shift, local))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_chunks_stay_small() {
        assert!(std::mem::size_of::<ChannelData>() <= 32);
        let mut schema = Schema::new();
        schema.channel("block", StorageKind::Paletted, 0u16);
        let chunk = Chunk::<crate::layout::Cube16>::new(&schema);
        assert!(chunk.memory_bytes() <= 64, "{}", chunk.memory_bytes());
    }

    #[test]
    fn values_that_do_not_fit_a_nibble_keep_their_low_bits_everywhere() {
        use crate::layout::Cube16;
        let mut schema = Schema::new();
        let light = schema.channel("light", StorageKind::Nibble, 0u8);
        let mut chunk = Chunk::<Cube16>::new(&schema);
        chunk.write_all(&schema, light, &[200u8; 4096]);
        assert_eq!(chunk.get_index(light, 9), 8);
        let revision = chunk.revision();
        assert_eq!(chunk.set_index(&schema, light, 9, 24), 8);
        assert_eq!(chunk.revision(), revision, "nothing changed");
    }

    #[test]
    fn sparse_chunks_only_list_what_is_not_the_default() {
        use crate::layout::Cube16;
        let mut schema = Schema::new();
        let part = schema.channel("part", StorageKind::Sparse, 0u32);
        let mut values = vec![0u32; 4096];
        values[0] = 7;
        let mut chunk = Chunk::<Cube16>::new(&schema);
        chunk.write_all(&schema, part, &values);
        let Storage::Sparse(sparse) = chunk.storage(part) else {
            panic!("not sparse")
        };
        assert_eq!(sparse.entries(), &[(0, 7)]);
    }

    #[test]
    fn coarse_channels_store_one_value_per_block_of_voxels() {
        use crate::layout::Cube16;
        let mut schema = Schema::new();
        let biome = schema.coarse_channel("biome", StorageKind::Paletted, 0u8, 2);
        assert_eq!(schema.def(biome).stored_len::<Cube16>(), 64);
        let mut chunk = Chunk::<Cube16>::new(&schema);
        chunk.set(&schema, biome, UVec3::new(5, 9, 2), 7);
        // The whole 4x4x4 cell (4..8, 8..12, 0..4) reads 7.
        assert_eq!(chunk.get(biome, UVec3::new(4, 8, 0)), 7);
        assert_eq!(chunk.get(biome, UVec3::new(7, 11, 3)), 7);
        assert_eq!(chunk.get(biome, UVec3::new(8, 8, 0)), 0);
        assert_eq!(chunk.get_index(biome, (2 * 4) * 4 + 1), 7);
        let values: Vec<u8> = (0..64).map(|i| (i % 3) as u8).collect();
        chunk.write_all(&schema, biome, &values);
        assert_eq!(chunk.get(biome, UVec3::new(15, 15, 15)), values[63]);
        assert_eq!(schema.find::<u8>("biome"), Some(biome));
        assert_eq!(schema.find::<u8>("biome").unwrap().shift(), 2);
    }

    #[test]
    fn coarse_channels_work_through_volumes_snapshots_and_the_codec() {
        use crate::layout::Cube16;
        use crate::volume::{Snapshot, Volume};
        use quasar_math::IVec3;
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, 0u16);
        let climate = schema.coarse_channel("climate", StorageKind::Dense, 0u8, 3);
        let mut volume = Volume::<Cube16>::new(schema);
        volume.set(block, IVec3::new(1, 1, 1), 5);
        volume.set(climate, IVec3::new(-3, 2, 9), 42);
        // One value per 8x8x8 cell: -8..0, 0..8, 8..16.
        assert_eq!(volume.get(climate, IVec3::new(-8, 0, 8)), 42);
        assert_eq!(volume.get(climate, IVec3::new(-1, 7, 15)), 42);
        assert_eq!(volume.get(climate, IVec3::new(0, 7, 15)), 0);
        assert_eq!(volume.get_raw(climate.index(), IVec3::new(-2, 3, 10)), 42);
        let mut snap = Snapshot::<u8>::default();
        volume.snapshot(climate, IVec3::new(-1, 0, 0), 1, &mut snap);
        assert_eq!(snap.at(8, 7, 9), 42);
        assert_eq!(snap.at(16, 0, 9), 0, "padding reads the next chunk");
        let chunk = volume.chunk(IVec3::new(-1, 0, 0)).unwrap();
        let bytes = crate::codec::encode_chunk(volume.schema(), chunk, true);
        let back = crate::codec::decode_chunk::<Cube16>(volume.schema(), &bytes).unwrap();
        assert_eq!(back.get(climate, UVec3::new(13, 2, 9)), 42);
    }
}
