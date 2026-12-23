//! Light that goes from one grid to another, such as between a ship and the world.
use super::{Voxels, key};
use crate::grid_light::GridLight;
use crate::light::{LightConfig, LightKind, LightProperties, brick_of};
use crate::live::light::{FULL, LightTable};
use quasar_jobs::JobPool;
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{Cube16, Face, LightBrick};
use std::sync::Arc;

impl Voxels {
    /// The levels for a [`GridLight`] of a ship or another
    /// [whole](super::VoxelsConfig::whole) grid.
    pub fn light_config(&self) -> LightConfig {
        let sky = self.config.sky;
        LightConfig {
            max_level: FULL,
            block_channels: self.channels.block_light.len(),
            sky: LightConfig::default().sky.filter(|_| sky),
            ..LightConfig::default()
        }
    }

    /// Lets `light` look at the blocks: [`GridLight::read`]. `up` is where
    /// the sky is, in the grid's own space.
    pub fn read_light(&self, light: &mut GridLight<Cube16>, up: Vec3) -> bool {
        light.read(&self.volume, self.channels.block, self, up)
    }

    /// Gives the readers of the [`feed`](Self::feed) other light for a chunk
    /// than its geometry has, or that again with `None`.
    pub fn show_light(&mut self, chunk: IVec3, light: Option<LightBrick>) {
        let (chunk, light) = (key(chunk), light.map(Arc::new));
        let had = match &light {
            Some(light) => self.apart.insert(chunk, light.clone()),
            None => self.apart.remove(&chunk),
        };
        if light.is_some() || had.is_some() {
            self.feed.send_light(chunk, light);
        }
    }

    /// Lets all chunks have the light of their geometry again.
    pub fn clear_light(&mut self) {
        for (chunk, _) in std::mem::take(&mut self.apart) {
            self.feed.send_light(chunk, None);
        }
    }

    /// Gives the readers of the [`feed`](Self::feed) the light of the chunks
    /// that ships are near: `boxes` have the first chunk and one past the
    /// last around each. At most `most` chunks are made, the nearest first;
    /// call it every tick. Costs nothing while no ship comes near other
    /// chunks and the light stays as it is.
    pub fn show_near_light(&mut self, boxes: &[(IVec3, IVec3)], most: usize) {
        if !self.drawn || self.near_done && self.near_boxes == boxes {
            return;
        }
        self.near_boxes = boxes.to_vec();
        let mut near = std::mem::take(&mut self.near);
        let (new, gone) = near.update(boxes, most, |c| {
            let here = self.layers.contains(&c.y) && self.has_column(c.x, c.z);
            here.then(|| self.volume.chunk(c).map(|c| c.revision()))?
        });
        self.near = near;
        self.near_done = new.len() < most;
        for chunk in gone {
            self.show_light(chunk, None);
        }
        for chunk in new {
            self.show_light(chunk, self.light_brick(chunk));
        }
        self.set_light_pending(!self.near_done);
    }

    /// Tells the readers of the [`feed`](Self::feed) whether there is more
    /// [light](Self::show_light) to come.
    pub fn set_light_pending(&self, pending: bool) {
        self.feed.set_light_pending(pending);
    }

    /// The light in and around a chunk, for a renderer that lights geometry
    /// without making it again (`VoxelRenderer::set_chunk_light`). `None` if
    /// the chunk isn't loaded.
    pub fn light_brick(&self, chunk: IVec3) -> Option<LightBrick> {
        let stops = |b: u32| self.lights.iter().all(|l| l.rules.dims(b as u16).is_none());
        let sky = self.config.sky.then_some(self.channels.sky_light);
        let lights = (&self.channels.block_light[..], sky);
        brick_of(
            &self.volume,
            self.channels.block,
            lights,
            FULL,
            stops,
            chunk,
        )
    }

    /// Whether anyone reads the [`feed`](Self::feed), as of the last step.
    pub fn is_drawn(&self) -> bool {
        self.drawn
    }

    /// Threads for work that takes longer than a tick.
    pub fn jobs(&self) -> &Arc<JobPool> {
        &self.pool
    }

    /// Those of all kinds of light. The shut sides are the same in each.
    fn light_tables(&self) -> impl Iterator<Item = &LightTable> {
        self.lights.iter().map(|l| &l.rules).chain(&self.whole_sky)
    }

    fn light_table(&self, light: LightKind) -> Option<&LightTable> {
        let sky = light == LightKind::Sky;
        let mut lights = self.lights.iter().filter(|l| l.sky == sky);
        match light {
            LightKind::Sky => lights.next().map(|l| &l.rules).or(self.whole_sky.as_ref()),
            LightKind::Block(channel) => lights.nth(channel).map(|l| &l.rules),
        }
    }
}

/// What the blocks do to light.
impl LightProperties for Voxels {
    fn opacity(&self, block: u32, light: LightKind) -> u8 {
        match self.light_table(light).map(|t| t.dims(block as u16)) {
            None => 0,
            Some(None) => u8::MAX,
            // Every step costs 1 anyway.
            Some(Some(1)) => 0,
            Some(Some(cost)) => cost,
        }
    }
    fn emission(&self, block: u32, channel: usize) -> u8 {
        let table = self.light_table(LightKind::Block(channel));
        table.map_or(0, |t| t.emission_of(block as u16))
    }
    fn blocks_face(&self, block: u32, face: Face) -> bool {
        let mut tables = self.light_tables();
        tables.next().is_some_and(|t| t.is_shut(block as u16, face))
    }
    fn has_face_blocking(&self) -> bool {
        self.light_tables().any(LightTable::has_shut_sides)
    }
}
