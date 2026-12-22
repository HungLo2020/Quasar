//! A grid's chunks as bytes, with what the game keeps in their cells.
use quasar_math::IVec3;
use quasar_voxel::codec::{decode_chunk, encode_chunk};
use quasar_voxel::{Chunk, ChunkLayout, Schema};
use quasar_world::CellCodec;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::sync::Arc;

const MAGIC: &[u8; 4] = b"QVG1";

/// Named pieces of game data.
pub type Pieces = BTreeMap<String, Vec<u8>>;

/// What a game keeps with a chunk besides the channels of its schema: what
/// is in a chest, a sign's text, what should happen next tick. The bytes
/// are the game's own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkData {
    /// Of the chunk as a whole.
    pub chunk: Pieces,
    /// Of single cells, by where they are in the grid.
    pub cells: BTreeMap<[i32; 3], Pieces>,
}

impl ChunkData {
    pub fn is_empty(&self) -> bool {
        self.chunk.is_empty() && self.cells.is_empty()
    }

    pub fn get(&self, cell: IVec3, name: &str) -> Option<&[u8]> {
        self.cells
            .get(&cell.to_array())?
            .get(name)
            .map(Vec::as_slice)
    }

    /// Sets a piece of a cell's data, or takes it away with `None`.
    pub fn set(&mut self, cell: IVec3, name: &str, bytes: Option<Vec<u8>>) {
        let at = cell.to_array();
        match bytes {
            Some(bytes) => {
                let pieces = self.cells.entry(at).or_default();
                pieces.insert(name.to_owned(), bytes);
            }
            None => {
                if let Some(pieces) = self.cells.get_mut(&at) {
                    pieces.remove(name);
                    if pieces.is_empty() {
                        self.cells.remove(&at);
                    }
                }
            }
        }
    }
}

/// The names of the values in one channel, usually the blocks. With them a
/// saved chunk still has the right blocks after the game added some or
/// sorted them.
pub trait ValueNames: Send + Sync {
    fn name(&self, value: u32) -> Option<Cow<'_, str>>;
    /// The value that has this name now. A game that lost a block can give
    /// another one in its place.
    fn find(&self, name: &str) -> Option<u32>;
}

#[cfg(feature = "live")]
impl ValueNames for crate::live::BlockSet {
    fn name(&self, value: u32) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(self.name(u16::try_from(value).ok()?)))
    }

    fn find(&self, name: &str) -> Option<u32> {
        self.find(name).map(u32::from)
    }
}

/// The values that are used, and their names.
pub(super) type Named = Vec<(u32, String)>;

/// For the values that have another number now: what they were and are.
pub(super) fn renumbered(
    named: &Named,
    names: &dyn ValueNames,
) -> Result<BTreeMap<u32, u32>, String> {
    let mut all = BTreeMap::new();
    for (old, name) in named {
        let now = names.find(name);
        let now = now.ok_or_else(|| format!("there is no \"{name}\" any more"))?;
        if now != *old {
            all.insert(*old, now);
        }
    }
    Ok(all)
}

#[derive(Serialize, Deserialize)]
struct Written {
    chunk: Vec<u8>,
    names: Named,
    data: ChunkData,
}

/// Writes and reads chunks with their [`ChunkData`], for [`GridStore`] and
/// for sending. The blocks are in the same form as in the
/// [`ColumnCodec`](crate::ColumnCodec) of a large world.
///
/// [`GridStore`]: super::GridStore
pub struct GridChunkCodec<L> {
    schema: Arc<Schema>,
    names: Option<(usize, Arc<dyn ValueNames>)>,
    /// Whether derived channels (light) are written too.
    pub include_derived: bool,
    _layout: PhantomData<fn() -> L>,
}

impl<L> Clone for GridChunkCodec<L> {
    fn clone(&self) -> Self {
        Self {
            schema: self.schema.clone(),
            names: self.names.clone(),
            include_derived: self.include_derived,
            _layout: PhantomData,
        }
    }
}

impl<L: ChunkLayout> GridChunkCodec<L> {
    pub fn new(schema: Arc<Schema>) -> Self {
        Self {
            schema,
            names: None,
            include_derived: false,
            _layout: PhantomData,
        }
    }

    /// Writes the values of `channel` with their names.
    pub fn with_names(mut self, channel: usize, names: Arc<dyn ValueNames>) -> Self {
        self.names = Some((channel, names));
        self
    }

    pub fn write(&self, chunk: &Chunk<L>, data: &ChunkData) -> Vec<u8> {
        let mut named = Named::new();
        if let Some((channel, names)) = &self.names {
            let len = self.schema.channels()[*channel].stored_len::<L>();
            let mut used = std::collections::BTreeSet::new();
            let values = chunk.channel_data(*channel);
            values.for_each_u32(len, |_, value| {
                used.insert(value);
            });
            let name = |v: u32| Some((v, names.name(v)?.into_owned()));
            named.extend(used.into_iter().filter_map(name));
        }
        let written = Written {
            chunk: encode_chunk(&self.schema, chunk, self.include_derived),
            names: named,
            data: data.clone(),
        };
        postcard::to_extend(&written, MAGIC.to_vec()).expect("plain data")
    }

    pub fn read(&self, bytes: &[u8]) -> Result<(Chunk<L>, ChunkData), String> {
        let bytes = bytes.strip_prefix(MAGIC).ok_or("not a chunk of a grid")?;
        let (written, rest): (Written, _) =
            postcard::take_from_bytes(bytes).map_err(|e| e.to_string())?;
        if !rest.is_empty() {
            return Err("trailing bytes after a chunk".into());
        }
        let mut chunk =
            decode_chunk::<L>(&self.schema, &written.chunk).map_err(|e| e.to_string())?;
        if let Some((channel, names)) = &self.names {
            let changed = renumbered(&written.names, &**names)?;
            if !changed.is_empty() {
                self.renumber(&mut chunk, *channel, &changed)?;
            }
        }
        Ok((chunk, written.data))
    }

    fn renumber(
        &self,
        chunk: &mut Chunk<L>,
        channel: usize,
        changed: &BTreeMap<u32, u32>,
    ) -> Result<(), String> {
        let def = &self.schema.channels()[channel];
        let mut cells = Vec::new();
        chunk
            .channel_data(channel)
            .for_each_u32(def.stored_len::<L>(), |i, value| {
                if let Some(now) = changed.get(&value) {
                    cells.push((i, *now));
                }
            });
        for (i, value) in cells {
            chunk.set_raw(&self.schema, channel, i, value);
        }
        Ok(())
    }
}

impl<L: ChunkLayout> CellCodec for GridChunkCodec<L> {
    type Data = (Chunk<L>, ChunkData);

    fn encode(&self, data: &Self::Data) -> Vec<u8> {
        self.write(&data.0, &data.1)
    }

    fn decode(&self, bytes: &[u8]) -> Result<Self::Data, String> {
        self.read(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_voxel::{Cube16, StorageKind};

    struct Names(Vec<&'static str>);
    impl ValueNames for Names {
        fn name(&self, value: u32) -> Option<Cow<'_, str>> {
            self.0.get(value as usize).map(|n| Cow::Borrowed(*n))
        }
        fn find(&self, name: &str) -> Option<u32> {
            self.0.iter().position(|n| *n == name).map(|i| i as u32)
        }
    }

    #[test]
    fn chunks_keep_their_data_and_their_blocks_by_name() {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, 0u16);
        let schema = Arc::new(schema);
        let codec = |names: &[&'static str]| {
            GridChunkCodec::<Cube16>::new(schema.clone())
                .with_names(block.index(), Arc::new(Names(names.to_vec())))
        };
        let mut chunk = Chunk::new(&schema);
        for i in 0..200 {
            chunk.set_index(&schema, block, i * 3, (i % 3) as u16);
        }
        let mut data = ChunkData::default();
        let chest = IVec3::new(-5, 2, 1);
        data.set(chest, "items", Some(vec![1, 2, 3]));
        data.set(chest, "locked", Some(vec![1]));
        data.set(chest, "locked", None);
        data.chunk.insert("ticks".into(), vec![9]);
        let old = codec(&["air", "stone", "wood"]);
        let bytes = old.write(&chunk, &data);

        let (same, there) = old.read(&bytes).unwrap();
        assert_eq!(there, data);
        assert_eq!(there.get(chest, "items"), Some(&[1u8, 2, 3][..]));
        assert_eq!(there.get(chest, "locked"), None);
        assert_eq!(same.get_index(block, 3), 1);

        // Wood and stone have changed places, and there is a new one.
        let (now, _) = codec(&["air", "wood", "glass", "stone"])
            .read(&bytes)
            .unwrap();
        for i in 0..Cube16::VOLUME {
            let expected = [0, 3, 1][usize::from(chunk.get_index(block, i))];
            assert_eq!(now.get_index(block, i), expected);
        }
        let lost = codec(&["air", "stone"]).read(&bytes);
        assert!(lost.err().unwrap().contains("wood"));
    }

    #[test]
    fn damaged_bytes_are_refused() {
        let codec = GridChunkCodec::<Cube16>::new(Arc::new(Schema::new()));
        let bytes = codec.write(&Chunk::new(&Schema::new()), &ChunkData::default());
        assert!(codec.read(&bytes).is_ok());
        for cut in 0..bytes.len() {
            assert!(codec.read(&bytes[..cut]).is_err());
        }
        assert!(codec.read(&[&bytes[..], &[0]].concat()).is_err());
    }
}
