//! Geometry for the chunks that changed, sent to the feed.
use super::config::FarGround;
use super::{Column, EDGE, Key, Voxels, key, ms};
use crate::live::light::FULL;
use crate::live::mesh::{MeshFeed, MeshInput, MeshUpdate};
use quasar_math::{DVec3, IVec3};
use quasar_voxel::{AIR, ChannelId, FxHashMap, Snapshot};
use quasar_voxel_mesh::{MeshBuffers, RemeshQueue, Remeshed};
use quasar_voxel_view::chunk_connectivity;
use std::sync::Arc;
use std::time::Instant;

/// Most chunks sent off to be meshed at once.
const MESH_BATCH: usize = 96;
/// Most chunks being meshed. Each has a copy of its cells, so more of them
/// than the threads keep up with only take memory.
const MESH_PENDING: usize = 2 * MESH_BATCH;
/// Finished geometry nobody took yet, in chunks, before meshing pauses.
const MESH_BACKLOG: usize = 512;

impl Voxels {
    /// Notes that a chunk has to be meshed again.
    pub(super) fn touch(&mut self, chunk: Key) {
        if self.drawn {
            self.dirty.insert(chunk);
        }
        self.near.forget(chunk.into());
        self.near_done = false;
    }

    /// Where the geometry comes out. Without a reader none is made.
    pub fn feed(&self) -> &MeshFeed {
        &self.feed
    }

    /// What the ground looks like beyond what is loaded, if that is known.
    pub fn far(&self) -> Option<&FarGround> {
        self.far.as_ref()
    }

    /// Whether a column of chunks is drawn: the four next to it have to be
    /// loaded, so that its edges are right.
    pub fn draws_column(&self, x: i32, z: i32) -> bool {
        [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)]
            .iter()
            .all(|(dx, dz)| self.has_column(x + dx, z + dz))
    }

    /// One step of making geometry for what changed, the nearest to `eye`
    /// first. Finished geometry goes to the [`feed`](Self::feed).
    pub fn mesh(&mut self, eye: impl Into<DVec3>) {
        self.mesh_step(eye.into(), self.config.wait, true);
    }

    /// [`mesh`](Self::mesh) until everything loaded has its geometry,
    /// waiting for it, or until there is so much of it that the readers
    /// have to take some first.
    pub fn mesh_all(&mut self, eye: impl Into<DVec3>) {
        let eye = eye.into();
        while self.mesh_step(eye, true, true) > 0 && self.feed.backlog() < MESH_BACKLOG {}
    }

    /// Returns how many chunks are left.
    pub(super) fn mesh_step(&mut self, eye: DVec3, wait: bool, limit: bool) -> usize {
        let (drawn, fresh) = self.feed.attend();
        if !drawn {
            if self.drawn {
                self.drawn = false;
                self.dirty.clear();
                self.meshed.clear();
                self.remesh = RemeshQueue::new();
            }
            return 0;
        }
        self.drawn = true;
        if fresh {
            for &(x, z) in &self.columns {
                self.dirty.extend(self.layers.clone().map(|y| (x, y, z)));
            }
            if self.config.whole {
                self.dirty
                    .extend(self.volume.chunk_coords().into_iter().map(key));
            }
            for (chunk, light) in &self.apart {
                self.feed.send_light(*chunk, Some(light.clone()));
            }
        }
        let done = self.remesh.poll();
        self.finish_meshes(done);
        let started = Instant::now();
        // Many chunks wait at the edge for a neighbour: look at each column
        // only once.
        let mut drawable: FxHashMap<Column, bool> = FxHashMap::default();
        let mut ready: Vec<(i64, Key)> = self
            .dirty
            .iter()
            .filter(|c| {
                self.layers.contains(&c.1)
                    && *drawable
                        .entry((c.0, c.2))
                        .or_insert_with(|| self.draws_column(c.0, c.2))
            })
            .map(|&c| {
                let middle = (IVec3::from(c).as_dvec3() + 0.5) * f64::from(EDGE);
                ((middle - eye).length_squared() as i64, c)
            })
            .collect();
        let mut left = ready.len();
        if !limit || self.feed.backlog() < MESH_BACKLOG {
            ready.sort_unstable();
            let room = MESH_PENDING.saturating_sub(self.remesh.pending());
            for (distance, c) in ready.into_iter().take(MESH_BATCH.min(room)) {
                if !self.start_mesh(c, -(distance.min(i64::from(i32::MAX)) as i32)) {
                    break;
                }
                left -= 1;
            }
        }
        self.timings.mesh_prepare_ms += ms(started);
        if wait {
            let started = Instant::now();
            let done = self.remesh.wait_all();
            self.timings.mesh_wait_ms += ms(started);
            self.finish_meshes(done);
        }
        let loading = usize::from(!self.viewers.is_empty() && !self.is_settled());
        self.feed
            .set_pending(left + self.remesh.pending() + loading);
        left
    }

    /// Sends a chunk off to be meshed, unless there is no room for it.
    fn start_mesh(&mut self, c: Key, priority: i32) -> bool {
        let chunk = IVec3::from(c);
        let block = self.channels.block;
        let blocks = self.volume.chunk(chunk).map(|data| data.storage(block));
        if blocks.is_none_or(|b| b.uniform() == Some(AIR)) {
            self.dirty.remove(&c);
            self.remesh.forget(c);
            self.meshed.remove(&c);
            self.show(c, None);
            return true;
        }
        let input = self.mesh_input(chunk);
        let (mesher, blocks) = (self.mesher.clone(), self.blocks.clone());
        self.revision += 1;
        let work = move || {
            let mut out = MeshBuffers::default();
            mesher.mesh(&blocks, &input, &mut out);
            out
        };
        let sent = self
            .remesh
            .request(&self.pool, c, self.revision, priority, work);
        if sent.is_ok() {
            self.dirty.remove(&c);
        }
        sent.is_ok()
    }

    /// A copy of a chunk as its mesher sees it.
    pub fn mesh_input(&self, chunk: IVec3) -> MeshInput {
        let copy = |channel: ChannelId<u8>| {
            let mut out = Snapshot::new();
            self.volume.snapshot(channel, chunk, 1, &mut out);
            out
        };
        let mut blocks = Snapshot::new();
        self.volume
            .snapshot(self.channels.block, chunk, 1, &mut blocks);
        let turned = self.volume.neighbourhood(chunk).into_iter().flatten();
        let turned = turned
            .map(|c| c.storage(self.channels.orientation).uniform())
            .any(|u| u != Some(0));
        MeshInput {
            chunk,
            blocks,
            orientation: turned.then(|| copy(self.channels.orientation)),
            block_light: self.channels.block_light.iter().map(|c| copy(*c)).collect(),
            sky_light: self.config.sky.then(|| {
                let mut sky = copy(self.channels.sky_light);
                if self.config.whole {
                    // As bright as outdoors all around.
                    let (edge, pad) = (sky.edge(), sky.pad());
                    sky.fill_with(edge, pad, chunk, vec![FULL; edge * edge * edge]);
                }
                sky
            }),
            extra: self.mesher_channels.iter().map(|c| copy(*c)).collect(),
        }
    }

    fn finish_meshes(&mut self, done: Vec<Remeshed<Key, MeshBuffers>>) {
        for (c, _, mesh) in done {
            // Trying again would fail the same way: the chunk has no geometry
            // until it changes.
            let mesh = mesh.unwrap_or_else(|e| {
                eprintln!("the geometry of chunk {c:?} could not be made: {e}");
                MeshBuffers::default()
            });
            self.built += 1;
            if mesh.is_empty() {
                self.meshed.remove(&c);
                self.show(c, None);
            } else {
                self.meshed.insert(c, mesh.quad_count());
                self.show(c, Some(Arc::new(mesh)));
            }
        }
    }

    fn show(&mut self, c: Key, mesh: Option<Arc<MeshBuffers>>) {
        let opaque = self.blocks.opaque();
        let connectivity = chunk_connectivity(
            &self.volume,
            self.channels.block,
            IVec3::from(c),
            &|b: u16| opaque.get(usize::from(b)).copied().unwrap_or(false),
            &mut self.scratch,
        );
        let empty = mesh.is_none();
        self.feed.send(c, &MeshUpdate::Show { connectivity, mesh });
        // Without geometry, a renderer forgets the light too.
        if empty && let Some(light) = self.apart.get(&c) {
            self.feed.send_light(c, Some(light.clone()));
        }
    }
}
