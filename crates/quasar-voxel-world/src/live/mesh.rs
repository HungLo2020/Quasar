//! From blocks to geometry, and from the world to whoever draws it.
use super::BlockSet;
use quasar_math::IVec3;
use quasar_voxel::{ChannelId, LightBrick, Snapshot};
use quasar_voxel_mesh::{
    CatalogFaces, CatalogLayers, CatalogModels, CulledInput, CulledModelExtractor, MeshBuffers,
    VertexShade,
};
use quasar_voxel_view::Connectivity;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// What a [`VoxelMesher`] sees: a copy of one chunk's cells and those one
/// cell around it.
#[derive(Clone)]
pub struct MeshInput {
    pub chunk: IVec3,
    pub blocks: Snapshot<u16>,
    /// `None` when nothing here is turned.
    pub orientation: Option<Snapshot<u8>>,
    /// White block light, or red, green and blue.
    pub block_light: Vec<Snapshot<u8>>,
    pub sky_light: Option<Snapshot<u8>>,
    /// The channels of [`VoxelMesher::extra_channels`], in that order.
    pub extra: Vec<Snapshot<u8>>,
}

impl MeshInput {
    /// The input of `quasar-voxel-mesh`'s model extractor.
    pub fn culled<'a>(&'a self, blocks: &'a BlockSet) -> CulledInput<'a> {
        CulledInput {
            blocks: &self.blocks,
            orientation: self.orientation.as_ref(),
            block_light: self.block_light.first(),
            sky_light: self.sky_light.as_ref(),
            colour_light: match &self.block_light[..] {
                [r, g, b] => Some([r, g, b]),
                _ => None,
            },
            opaque: blocks.opaque(),
        }
    }
}

/// Makes a chunk's geometry. It runs on other threads, for several chunks
/// at once.
pub trait VoxelMesher: Send + Sync {
    /// Adds the geometry of `input`'s chunk, in cells from its corner.
    fn mesh(&self, blocks: &BlockSet, input: &MeshInput, out: &mut MeshBuffers);

    /// More of the world's channels to give it.
    fn extra_channels(&self) -> Vec<ChannelId<u8>> {
        Vec::new()
    }
}

/// The usual mesher: cubes, boxes and models with soft light and shading in
/// the corners.
#[derive(Clone, Copy, Debug, Default)]
pub struct BlockMesher;

impl VoxelMesher for BlockMesher {
    fn mesh(&self, blocks: &BlockSet, input: &MeshInput, out: &mut MeshBuffers) {
        CulledModelExtractor::default().extract(
            input.culled(blocks),
            &CatalogModels {
                catalog: &blocks.catalog,
                library: &blocks.models,
            },
            &CatalogFaces(&blocks.catalog),
            &VertexShade {
                fine: input.block_light.len() == 3,
                ..VertexShade::default()
            },
            &CatalogLayers(&blocks.catalog),
            |_| true,
            out,
        );
    }
}

/// A change to what is drawn of one chunk.
#[derive(Clone, Debug)]
pub enum MeshUpdate {
    /// It looks like this now.
    Show {
        /// Which sides of the chunk can be seen from which others.
        connectivity: Connectivity,
        /// `None` when there is nothing in it to see.
        mesh: Option<Arc<MeshBuffers>>,
    },
    /// It is not loaded any more.
    Remove,
}

type Key = (i32, i32, i32);

#[derive(Default)]
struct Queue {
    /// Nothing was sent to this reader yet.
    fresh: bool,
    updates: BTreeMap<Key, MeshUpdate>,
    lights: BTreeMap<Key, Option<Arc<LightBrick>>>,
    /// Chunks still being meshed.
    pending: usize,
    /// There is more light to come.
    dark: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a world's geometry comes out. Everyone who draws the world, on
/// any thread, subscribes and gets all of it. Clones are the same feed.
#[derive(Clone, Default)]
pub struct MeshFeed(Arc<Mutex<Vec<Weak<Mutex<Queue>>>>>);

impl MeshFeed {
    /// Whether both are the feed of the same world.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A new reader. The world sends it every chunk, then what changes.
    pub fn subscribe(&self) -> MeshReader {
        let queue = Arc::new(Mutex::new(Queue {
            fresh: true,
            ..Queue::default()
        }));
        lock(&self.0).push(Arc::downgrade(&queue));
        MeshReader { queue }
    }

    fn readers(&self) -> Vec<Arc<Mutex<Queue>>> {
        let mut readers = lock(&self.0);
        readers.retain(|r| r.strong_count() > 0);
        readers.iter().filter_map(Weak::upgrade).collect()
    }

    /// Whether anyone reads, and whether someone new does.
    pub(super) fn attend(&self) -> (bool, bool) {
        let readers = self.readers();
        let mut fresh = false;
        for reader in &readers {
            fresh |= std::mem::take(&mut lock(reader).fresh);
        }
        (!readers.is_empty(), fresh)
    }

    pub(super) fn send(&self, chunk: Key, update: &MeshUpdate) {
        for reader in self.readers() {
            lock(&reader).updates.insert(chunk, update.clone());
        }
    }

    pub(super) fn send_light(&self, chunk: Key, light: Option<Arc<LightBrick>>) {
        for reader in self.readers() {
            lock(&reader).lights.insert(chunk, light.clone());
        }
    }

    /// The most updates a reader has not taken yet.
    pub(super) fn backlog(&self) -> usize {
        let backlog = |r: &Arc<Mutex<Queue>>| lock(r).updates.len();
        self.readers().iter().map(backlog).max().unwrap_or(0)
    }

    pub(super) fn set_light_pending(&self, pending: bool) {
        for reader in self.readers() {
            lock(&reader).dark = pending;
        }
    }

    pub(super) fn set_pending(&self, pending: usize) {
        for reader in self.readers() {
            lock(&reader).pending = pending;
        }
    }
}

/// One reader of a [`MeshFeed`].
pub struct MeshReader {
    queue: Arc<Mutex<Queue>>,
}

impl MeshReader {
    /// Takes what changed since the last time, the last update of each
    /// chunk only.
    pub fn take(&self) -> Vec<(IVec3, MeshUpdate)> {
        let updates = std::mem::take(&mut lock(&self.queue).updates);
        let update = |((x, y, z), u)| (IVec3::new(x, y, z), u);
        updates.into_iter().map(update).collect()
    }

    /// Takes the light that is new since the last time, of a ship's chunks
    /// and of a world's where [ships are near](crate::grid_light), also of
    /// chunks without geometry. It counts instead of what is in the
    /// geometry until there is `None` for the chunk or it is removed. Call
    /// it after [`take`](Self::take).
    pub fn take_light(&self) -> Vec<(IVec3, Option<Arc<LightBrick>>)> {
        let lights = std::mem::take(&mut lock(&self.queue).lights);
        let light = |((x, y, z), l)| (IVec3::new(x, y, z), l);
        lights.into_iter().map(light).collect()
    }

    /// Whether loaded chunks or their light are still on their way.
    pub fn is_waiting(&self) -> bool {
        let queue = lock(&self.queue);
        queue.fresh || queue.dark || queue.pending > 0 || !queue.updates.is_empty()
    }
}
