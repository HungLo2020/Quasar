//! Loading and unloading columns of chunks around the viewers, or by hand.
use super::{Column, EDGE, Voxels, box_cells, ms};
use crate::live::mesh::MeshUpdate;
use quasar_jobs::JobErrorKind;
use quasar_math::{DVec3, IVec3};
use quasar_voxel::{Chunk, Cube16, Face};
use quasar_voxel_view::{StreamPlan, Viewer};
use std::time::Instant;

pub(super) struct Loading {
    pub(super) column: Column,
    /// Chunks asked for (kept ones from an earlier visit are not).
    needed: usize,
    chunks: Vec<(IVec3, Chunk<Cube16>)>,
}

impl Voxels {
    /// Who the world has to be loaded around. The nearest chunks, and those
    /// ahead of [`Viewer::forward`], load first. Viewers see the whole
    /// height of the world.
    pub fn set_viewers(&mut self, viewers: &[Viewer]) {
        self.viewers.clear();
        self.viewers.extend(viewers.iter().map(|v| Viewer {
            vertical: Some((0, 0)),
            ..*v
        }));
    }

    pub fn viewers(&self) -> &[Viewer] {
        &self.viewers
    }

    /// One step of loading what the viewers need and unloading what nobody
    /// does. Chunks that were changed stay in memory.
    pub fn load(&mut self) {
        self.load_step(self.config.wait);
    }

    /// Whether everything around the viewers is loaded.
    pub fn is_settled(&self) -> bool {
        if self.config.whole || self.config.by_hand {
            return true;
        }
        self.loading.is_empty() && self.settled.as_ref() == Some(&self.viewer_cells())
    }

    /// The viewers' cells and how far they see.
    fn viewer_cells(&self) -> Vec<(IVec3, i32)> {
        let cell = |v: &Viewer| v.position.floor().as_ivec3().with_y(0);
        self.viewers.iter().map(|v| (cell(v), v.radius)).collect()
    }

    fn plan(&mut self) -> StreamPlan {
        let at = self.viewer_cells();
        if self.settled.as_ref() == Some(&at) {
            return StreamPlan::default();
        }
        let loaded: Vec<IVec3> = self
            .columns
            .iter()
            .chain(self.loading.iter().map(|l| &l.column))
            .map(|&(x, z)| IVec3::new(x, 0, z))
            .collect();
        let plan = self.planner.plan(EDGE as usize, &self.viewers, &loaded);
        self.settled = (plan.load.is_empty() && plan.unload.is_empty()).then_some(at);
        plan
    }

    /// [`load`](Self::load) until everything around the viewers is there,
    /// waiting for it.
    pub fn load_all(&mut self) {
        while !self.is_settled() {
            self.load_step(true);
        }
    }

    /// Makes the terrain in a box known, so that it can be read, wherever
    /// the viewers are. Its light and geometry are left for when a viewer
    /// comes near. See [`forget_strays`](Self::forget_strays).
    pub fn load_box(&mut self, a: IVec3, b: IVec3) {
        if self.config.whole || self.config.by_hand {
            return;
        }
        let chunk = IVec3::splat(EDGE);
        let (min, max) = (a.min(b).div_euclid(chunk), a.max(b).div_euclid(chunk));
        let (low, high) = (self.layers.start, self.layers.end - 1);
        let missing: Vec<IVec3> =
            box_cells(min.with_y(min.y.max(low)), max.with_y(max.y.min(high)))
                .filter(|c| !self.volume.contains(*c))
                .collect();
        match &missing[..] {
            [] => {}
            [one] => {
                self.volume.ensure_chunk(*one);
            }
            _ => {
                self.volume
                    .ensure_chunks_parallel(&self.pool, &missing)
                    .expect("chunk generation");
            }
        }
    }

    /// Lets go of what [`load_box`](Self::load_box) loaded far from all
    /// viewers, except for what was changed.
    pub fn forget_strays(&mut self) {
        if self.config.whole || self.config.by_hand {
            return;
        }
        let mut kept = self.columns.clone();
        kept.extend(self.loading.iter().map(|l| l.column));
        self.volume
            .evict_generated(|chunk| kept.contains(&(chunk.x, chunk.z)));
    }

    fn load_step(&mut self, wait: bool) {
        if self.config.whole || self.config.by_hand {
            return;
        }
        if wait && !self.loading.is_empty() {
            self.finish_columns(true);
        }
        let plan = self.plan();
        self.unload(&plan.unload);
        if wait {
            self.load_now(&plan.load);
        } else {
            self.start_loading(&plan.load);
            self.finish_columns(false);
        }
    }

    fn unload(&mut self, columns: &[IVec3]) {
        if columns.is_empty() {
            return;
        }
        let started = Instant::now();
        for column in columns {
            let at = (column.x, column.z);
            if let Some(i) = self.loading.iter().position(|l| l.column == at) {
                self.loading.remove(i);
                for y in self.layers.clone() {
                    self.generation.cancel(IVec3::new(at.0, y, at.1));
                }
                continue;
            }
            self.drop_column(at);
        }
        let layers = self.layers.clone();
        let chunks = columns
            .iter()
            .flat_map(|c| layers.clone().map(move |y| c.with_y(y)));
        self.volume.evict_generated_at(chunks);
        self.timings.unload_ms += ms(started);
    }

    /// Forgets all that was made for a column, but not its chunks.
    fn drop_column(&mut self, at: Column) {
        self.columns.remove(&at);
        self.drop_tops(at);
        self.near_done = false;
        for y in self.layers.clone() {
            let c = (at.0, y, at.1);
            self.versions.note(c, self.volume.chunk_count());
            self.remesh.forget(c);
            self.dirty.remove(&c);
            self.meshed.remove(&c);
            if self.drawn {
                self.feed.send(c, &MeshUpdate::Remove);
            }
            self.apart.remove(&c);
        }
    }

    /// Puts in a column of chunks that the game has, in a world loaded
    /// [by hand](super::VoxelsConfig::by_hand), in place of the one that may be
    /// there. Each chunk comes with its layer (its height, in chunks). Layers
    /// that are left out are empty.
    ///
    /// Make chunks with [`Chunk::new`] and the schema of the
    /// [`volume`](Self::volume), on any thread, and write them with
    /// [`Chunk::write_all`]. They count as not edited.
    ///
    /// ```
    /// # use quasar_math::IVec3;
    /// # use quasar_voxel::Chunk;
    /// # use quasar_voxel_world::live::{BlockSet, VoxelSetup, Voxels, VoxelsConfig};
    /// # let blocks = BlockSet::from_toml("[[block]]\nname = \"stone\"\ncolor = \"#888888\"").unwrap();
    /// let by_hand = VoxelsConfig { by_hand: true, ..VoxelsConfig::default() };
    /// let mut world = Voxels::new(VoxelSetup::new(blocks), by_hand);
    /// let schema = world.volume().schema().clone();
    /// let mut chunk = Chunk::new(&schema);
    /// chunk.write_all(&schema, world.channels().block, &[1; 4096]);
    /// world.insert_column(3, -2, [(0, chunk)]).unwrap();
    /// assert_eq!(world.name(IVec3::new(48, 15, -32)), "stone");
    ///
    /// let chunks = world.remove_column(3, -2);
    /// assert!(!world.has_column(3, -2) && !chunks[0].1.is_edited());
    /// ```
    pub fn insert_column(
        &mut self,
        x: i32,
        z: i32,
        chunks: impl IntoIterator<Item = (i32, Chunk<Cube16>)>,
    ) -> Result<(), String> {
        if self.config.whole || !self.config.by_hand {
            return Err("this world isn't loaded by hand".into());
        }
        let chunks: Vec<_> = chunks.into_iter().collect();
        if let Some((y, _)) = chunks.iter().find(|(y, _)| !self.layers.contains(y)) {
            return Err(format!("layer {y} is above or below the world"));
        }
        self.remove_column(x, z);
        let started = Instant::now();
        for (y, mut chunk) in chunks {
            if !self.config.own_light {
                for light in &self.lights {
                    chunk.fill(light.channel, 0);
                }
            }
            chunk.clear_edited();
            self.volume.insert_chunk(IVec3::new(x, y, z), chunk);
        }
        for y in self.layers.clone() {
            self.volume.ensure_chunk(IVec3::new(x, y, z));
        }
        self.add_column(x, z);
        self.timings.light_ms += ms(started);
        Ok(())
    }

    /// Takes out a column of a world loaded [by hand](super::VoxelsConfig::by_hand)
    /// and returns its chunks, from the lowest up, each with its layer.
    /// [`Chunk::is_edited`] tells which were changed since they were put in.
    /// Empty if there is no such column.
    pub fn remove_column(&mut self, x: i32, z: i32) -> Vec<(i32, Chunk<Cube16>)> {
        if self.config.whole || !self.config.by_hand || !self.columns.contains(&(x, z)) {
            return Vec::new();
        }
        self.drop_column((x, z));
        if !self.config.own_light {
            // Its light stays next to it, until something else is put there.
            if !self.neighbours(x, z).is_empty() {
                self.left.insert((x, z));
            }
            for face in [Face::NegX, Face::PosX, Face::NegZ, Face::PosZ] {
                let next = (x + face.normal().x, z + face.normal().z);
                if self.left.contains(&next) && self.neighbours(next.0, next.1).is_empty() {
                    self.left.remove(&next);
                }
            }
        }
        let layers = self.layers.clone();
        let chunks = layers.filter_map(|y| {
            self.edited.remove(&(x, y, z));
            Some((y, self.volume.remove_chunk(IVec3::new(x, y, z))?))
        });
        chunks.collect()
    }

    fn load_now(&mut self, columns: &[IVec3]) {
        if columns.is_empty() {
            return;
        }
        let started = Instant::now();
        let layers = self.layers.clone();
        let chunks: Vec<IVec3> = columns
            .iter()
            .flat_map(|c| layers.clone().map(move |y| c.with_y(y)))
            .collect();
        self.volume
            .ensure_chunks_parallel(&self.pool, &chunks)
            .expect("chunk generation");
        self.timings.generate_ms += ms(started);
        let started = Instant::now();
        for column in columns {
            self.add_column(column.x, column.z);
        }
        self.timings.light_ms += ms(started);
    }

    fn start_loading(&mut self, columns: &[IVec3]) {
        let started = Instant::now();
        let queued = self.loading.len() as i32;
        for (n, column) in columns.iter().enumerate() {
            // Whatever a full queue has no room for waits for a later step.
            let jobs = self.pool.metrics();
            if jobs.outstanding > 0 && jobs.outstanding + self.layers.len() > jobs.max_outstanding {
                self.settled = None;
                break;
            }
            let (mut needed, mut made, mut is_full) = (0, Vec::new(), false);
            for y in self.layers.clone() {
                let at = column.with_y(y);
                let priority = -(queued + n as i32);
                let asked = self
                    .generation
                    .request(&self.pool, &self.volume, at, priority);
                match asked {
                    Ok(asked) => needed += usize::from(asked),
                    // The threads may be shared with others who are faster.
                    // With nothing else to wait for, it is made right here.
                    Err(e) if e.kind() == JobErrorKind::QueueFull && self.loading.is_empty() => {
                        made.push((at, self.volume.generate(at, 0)));
                        needed += 1;
                    }
                    Err(e) if e.kind() == JobErrorKind::QueueFull => {
                        is_full = true;
                        break;
                    }
                    Err(e) => panic!("chunk generation: {e}"),
                }
            }
            if is_full {
                for y in self.layers.clone() {
                    self.generation.cancel(column.with_y(y));
                }
                self.settled = None;
                break;
            }
            self.loading.push(Loading {
                column: (column.x, column.z),
                needed,
                chunks: made,
            });
        }
        let done = self.generation.poll();
        self.collect(done);
        self.timings.generate_ms += ms(started);
    }

    fn collect(&mut self, done: Vec<(IVec3, Chunk<Cube16>)>) {
        for (c, chunk) in done {
            if let Some(l) = self.loading.iter_mut().find(|l| l.column == (c.x, c.z)) {
                l.chunks.push((c, chunk));
            }
        }
    }

    /// Adds columns whose terrain is ready in the order they were asked
    /// for: all of them to `wait`, else as many as the budget allows.
    fn finish_columns(&mut self, wait: bool) {
        if wait {
            let started = Instant::now();
            let done = self.generation.wait_all().expect("chunk generation");
            self.collect(done);
            self.timings.generate_ms += ms(started);
        }
        let started = Instant::now();
        let mut any = false;
        while let Some(front) = self.loading.first() {
            let late = !wait && started.elapsed() >= self.config.load_budget;
            if front.chunks.len() < front.needed {
                let (x, z) = front.column;
                let running = |y| self.generation.is_pending(IVec3::new(x, y, z));
                assert!(
                    self.layers.clone().any(running),
                    "the terrain source failed in the column of chunks {x}, {z}"
                );
                break;
            }
            if late && any {
                break;
            }
            any = true;
            let ready = self.loading.remove(0);
            for (c, chunk) in ready.chunks {
                // An edit may have made it in the meantime.
                if !self.volume.contains(c) {
                    self.volume.insert_chunk(c, chunk);
                }
            }
            self.add_column(ready.column.0, ready.column.1);
        }
        self.timings.light_ms += ms(started);
    }

    /// Waits until everything around the viewers is loaded and lit, and
    /// meshed if there is a reader: before the first picture, in tests.
    pub fn settle(&mut self) {
        self.settle_with(|_| {});
    }

    /// [`settle`](Self::settle), calling `each` after every round, so that
    /// a reader can take the geometry before there is too much of it.
    pub fn settle_with(&mut self, mut each: impl FnMut(&mut Self)) {
        loop {
            let done = self.settle_step();
            each(self);
            if done {
                break;
            }
        }
    }

    /// One round of [`settle`](Self::settle). Returns whether it was the
    /// last one.
    pub fn settle_step(&mut self) -> bool {
        let eye = self.viewers.first().map_or(DVec3::ZERO, |v| v.position);
        self.load_step(true);
        self.mesh_step(eye, true, false) == 0 && self.is_settled()
    }
}
