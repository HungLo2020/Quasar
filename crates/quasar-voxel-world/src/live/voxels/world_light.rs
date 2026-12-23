//! The light inside a world, as its columns come and go.
use super::{EDGE, Light, Voxels, box_cells, key};
use crate::live::light::FULL;
use quasar_math::IVec3;
use quasar_voxel::{
    ChannelId, ChunkLayout, Cube16, Cursor, Face, PropagationRules, Propagator, QueueDiscipline,
    Storage, Volume,
};
use std::ops::Range;

/// Whether any cell may hold a block `wanted` says yes to.
fn may_hold(blocks: &Storage<u16>, wanted: impl Fn(u16) -> bool) -> bool {
    if let Some(block) = blocks.uniform() {
        return wanted(block);
    }
    match blocks {
        Storage::Paletted(p) if !p.is_direct() => p.palette().iter().any(|b| wanted(*b)),
        _ => true,
    }
}

/// The `i`th cell at height `y` along one side of a column.
fn border(cx: i32, cz: i32, face: Face, y: i32, i: i32) -> IVec3 {
    let corner = IVec3::new(cx * EDGE, y, cz * EDGE);
    corner
        + match face {
            Face::NegX => IVec3::new(0, 0, i),
            Face::PosX => IVec3::new(EDGE - 1, 0, i),
            Face::NegZ => IVec3::new(i, 0, 0),
            _ => IVec3::new(i, 0, EDGE - 1),
        }
}

impl Voxels {
    /// Lights a column that just got its blocks, and lets light through
    /// between it and its neighbours.
    pub(super) fn add_column(&mut self, cx: i32, cz: i32) {
        self.columns.insert((cx, cz));
        self.add_tops(cx, cz);
        self.near_done = false;
        for y in self.layers.clone() {
            self.versions.note((cx, y, cz), self.volume.chunk_count());
        }
        if self.config.own_light {
            return self.touch_around(cx, cz);
        }
        let left = self.left.remove(&(cx, cz));
        let mut kept: Option<Range<i32>> = left.then(|| self.layers.clone());
        for y in self.layers.clone() {
            // Kept from an earlier visit: its light may be out of date.
            if let Some(chunk) = self.volume.chunk_mut(IVec3::new(cx, y, cz))
                && chunk.is_edited()
            {
                for light in &self.lights {
                    chunk.fill(light.channel, 0);
                }
                kept = Some(kept.map_or(y, |k| k.start)..y + 1);
            }
        }
        if let Some(kept) = kept {
            self.relight_around(cx, cz, kept);
        }
        // Its own light first, so that of its neighbours is only spread
        // where it still makes a difference.
        let lights = std::mem::take(&mut self.lights);
        for light in &lights {
            let mut seeds = Vec::new();
            if light.sky {
                self.seed_sky(light, cx, cz, &mut seeds);
            } else if light.rules.has_emission() {
                self.seed_blocks(light, cx, cz, &mut seeds);
            }
            self.spread(light, &seeds);
        }
        for light in &lights {
            if !light.sky && !light.rules.has_emission() {
                continue;
            }
            let mut seeds = Vec::new();
            self.seed_neighbours(light, cx, cz, &mut seeds);
            self.spread(light, &seeds);
        }
        self.lights = lights;
        self.touch_around(cx, cz);
    }

    /// Notes that a column and those next to it have to be meshed again.
    fn touch_around(&mut self, cx: i32, cz: i32) {
        for (dx, dz) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
            if self.columns.contains(&(cx + dx, cz + dz)) {
                for y in self.layers.clone() {
                    self.touch((cx + dx, y, cz + dz));
                }
            }
        }
    }

    /// Takes away the light that an edited column, not lit yet, had left in
    /// its neighbours when it was unloaded. It may have changed since.
    fn relight_around(&mut self, cx: i32, cz: i32, chunks: Range<i32>) {
        let height = self.height();
        let heights = (chunks.start - 1) * EDGE..(chunks.end + 1) * EDGE;
        let heights = heights.start.max(height.start)..heights.end.min(height.end);
        let mut cells = Vec::new();
        for face in self.neighbours(cx, cz) {
            for y in heights.clone() {
                cells.extend((0..EDGE).map(|i| border(cx, cz, face, y, i) + face.normal()));
            }
        }
        for light in &self.lights {
            let stats =
                self.propagator
                    .update(&mut self.volume, light.channel, &cells, &light.rules);
            self.light_changes += stats.changed as u64;
            if self.drawn {
                self.dirty.extend(stats.dirty.into_iter().map(key));
            }
        }
    }

    fn spread(&mut self, light: &Light, seeds: &[(IVec3, u8)]) {
        if seeds.is_empty() {
            return;
        }
        let stats = self
            .propagator
            .add(&mut self.volume, light.channel, seeds, &light.rules);
        self.light_changes += stats.changed as u64;
        for chunk in stats.dirty {
            self.touch(key(chunk));
        }
    }

    /// Where sky light enters a new column.
    fn seed_sky(&mut self, light: &Light, cx: i32, cz: i32, seeds: &mut Vec<(IVec3, u8)>) {
        // Chunks of nothing at the top are lit all through: filling them
        // is much faster than spreading light cell by cell.
        let mut open = self.layers.end;
        while open > self.layers.start {
            let Some(chunk) = self.volume.chunk_mut(IVec3::new(cx, open - 1, cz)) else {
                break;
            };
            let block = chunk.storage(self.channels.block).uniform();
            if !block.is_some_and(|b| light.rules.is_clear(b)) {
                break;
            }
            chunk.fill(light.channel, FULL);
            open -= 1;
        }
        let corner = IVec3::new(cx, 0, cz) * EDGE;
        let top = self.layers.end * EDGE;
        let layer = |y| (0..EDGE * EDGE).map(move |i| corner + IVec3::new(i % EDGE, y, i / EDGE));
        let mut cursor = Cursor::default();
        if open == self.layers.end {
            for at in layer(top - 1) {
                let level = light.rules.emission(&self.volume, &mut cursor, at);
                if level > 0 {
                    seeds.push((at, level));
                }
            }
            return;
        }
        let bottom = open * EDGE;
        seeds.extend(layer(bottom).map(|at| (at, FULL)));
        // Sideways, most open sky borders open sky that is lit already.
        let mut cursors = [Cursor::default(), Cursor::default()];
        for face in self.neighbours(cx, cz) {
            for y in bottom..top {
                for i in 0..EDGE {
                    let at = border(cx, cz, face, y, i);
                    let to = (at + face.normal(), face);
                    if light
                        .rules
                        .raises(&self.volume, light.channel, &mut cursors, to, FULL)
                    {
                        seeds.push((at, FULL));
                    }
                }
            }
        }
    }

    /// The blocks of a new column that give off light.
    fn seed_blocks(&self, light: &Light, cx: i32, cz: i32, seeds: &mut Vec<(IVec3, u8)>) {
        let block = self.channels.block;
        for y in self.layers.clone() {
            let c = IVec3::new(cx, y, cz);
            let Some(chunk) = self.volume.chunk(c) else {
                continue;
            };
            let blocks = chunk.storage(block);
            if !may_hold(blocks, |b| light.rules.emission_of(b) > 0) {
                continue;
            }
            for i in 0..Cube16::VOLUME {
                let level = light.rules.emission_of(blocks.get(i));
                if level > 0 {
                    seeds.push((c * EDGE + Cube16::local(i).as_ivec3(), level));
                }
            }
        }
    }

    /// The light in the columns next to a new one that shines into it.
    fn seed_neighbours(&self, light: &Light, cx: i32, cz: i32, seeds: &mut Vec<(IVec3, u8)>) {
        let mut cursors = [Cursor::default(), Cursor::default()];
        for face in self.neighbours(cx, cz) {
            for y in self.height() {
                for i in 0..EDGE {
                    let to = border(cx, cz, face, y, i);
                    let from = to + face.normal();
                    let level = self.volume.get_with(&mut cursors[0], light.channel, from);
                    let to = (to, face.opposite());
                    if level > 1
                        && light
                            .rules
                            .raises(&self.volume, light.channel, &mut cursors, to, level)
                    {
                        seeds.push((from, level));
                    }
                }
            }
        }
    }

    /// The loaded columns next to one, and the face towards each.
    pub(super) fn neighbours(&self, cx: i32, cz: i32) -> Vec<Face> {
        [Face::NegX, Face::PosX, Face::NegZ, Face::PosZ]
            .into_iter()
            .filter(|face| {
                let n = face.normal();
                self.columns.contains(&(cx + n.x, cz + n.z))
            })
            .collect()
    }

    /// Writes the light of a whole chunk at once, 4096 levels from 0 to 15 in
    /// the order of [`Cube16`], where the game has
    /// [its own](super::VoxelsConfig::own_light). Returns whether the chunk is
    /// loaded; nothing is written if not.
    pub fn write_light(&mut self, chunk: IVec3, channel: ChannelId<u8>, levels: &[u8]) -> bool {
        let is_light = self.volume.schema().channels()[channel.index()].derived;
        assert!(
            self.config.own_light && is_light,
            "only light of the game's own"
        );
        assert_eq!(levels.len(), Cube16::VOLUME, "a level for each cell");
        let schema = self.volume.schema().clone();
        let Some(written) = self.volume.chunk_mut(chunk) else {
            return false;
        };
        written.write_all(&schema, channel, levels);
        for near in box_cells(chunk - 1, chunk + 1) {
            if self.volume.contains(near) {
                self.touch(key(near));
            }
        }
        true
    }

    /// The light of every loaded column worked out from nothing, to check
    /// that loading and editing led to the same.
    #[doc(hidden)]
    pub fn reference_light(&self) -> Volume<Cube16> {
        let mut volume = self.volume.clone();
        for c in volume.chunk_coords() {
            if let Some(chunk) = volume.chunk_mut(c) {
                for light in &self.lights {
                    chunk.fill(light.channel, 0);
                }
            }
        }
        let mut propagator = Propagator::new(QueueDiscipline::BucketFifo);
        for light in &self.lights {
            let mut seeds = Vec::new();
            let mut cursor = Cursor::default();
            let mut look = |at| {
                let level = light.rules.emission(&volume, &mut cursor, at);
                if level > 0 {
                    seeds.push((at, level));
                }
            };
            if self.config.whole {
                for chunk in volume.chunk_coords() {
                    box_cells(chunk * EDGE, chunk * EDGE + (EDGE - 1)).for_each(&mut look);
                }
            }
            for (cx, cz) in self.columns() {
                for i in 0..EDGE * EDGE {
                    for y in self.height() {
                        look(IVec3::new(cx * EDGE + i % EDGE, y, cz * EDGE + i / EDGE));
                    }
                }
            }
            propagator.add(&mut volume, light.channel, &seeds, &light.rules);
        }
        volume
    }
}
