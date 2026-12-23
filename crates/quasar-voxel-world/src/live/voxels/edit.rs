//! Changes to the blocks: placing, filling, sculpting, and splitting off pieces.
use super::config::{VoxelSetup, VoxelsConfig};
use super::{EDGE, Key, Voxels, box_cells, key, ms};
use crate::live::VoxelChanges;
use crate::sculpt::{Brush, Mode};
use crate::structure::{MAX_FILL, Structure, cells_in};
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{
    AIR, Change, Chunk, Cube16, Cursor, EditBatch, EditOp, EditOptions, EditResult, Orientation,
    PlaceError, Volume, loose_pieces,
};
use std::collections::BTreeSet;
use std::time::Instant;

impl Voxels {
    /// The number of the block called `name`.
    fn number(&self, name: &str) -> Result<u16, String> {
        let known = self.blocks.find(name);
        known.ok_or_else(|| format!("there is no block called \"{name}\""))
    }

    /// Replaces what is in `cell`, all of it if it is part of a larger
    /// block. `"air"` clears it. Returns whether anything changed.
    pub fn set(&mut self, cell: IVec3, name: &str) -> Result<bool, String> {
        Ok(self.replace(cell, self.number(name)?)?.1)
    }

    /// [`set`](Self::set) with the block's number. Returns the number of the
    /// block that was there, or `None` in a chunk that is not loaded in a
    /// world loaded [by hand](VoxelsConfig::by_hand): nothing happens there.
    pub fn set_block(&mut self, cell: IVec3, block: u16) -> Result<Option<u16>, String> {
        let old = self.replace(cell, block)?.0;
        let known = !self.config.by_hand || self.config.whole || self.is_loaded(cell);
        Ok(known.then_some(old))
    }

    /// What was in a cell, and whether it is another block now.
    fn replace(&mut self, cell: IVec3, block: u16) -> Result<(u16, bool), String> {
        if usize::from(block) >= self.blocks.len() {
            return Err(format!("there is no block number {block}"));
        }
        self.load_box(cell, cell);
        if !self.height().contains(&cell.y) {
            return Err(format!("{cell} is outside the world"));
        }
        self.load_block(cell);
        let channels = self.channels.blocks();
        let old = self.block(cell);
        if old == block
            && self.volume.get(channels.orientation, cell) == 0
            && self.volume.get(channels.part, cell) == 0
        {
            return Ok((old, false));
        }
        let mut batch = EditBatch::new();
        self.clear_into(&mut batch, cell);
        if block != AIR {
            batch.set(self.channels.block, cell, block);
        }
        Ok((old, self.edit(&batch).changed > 0))
    }

    fn clear_into(&self, batch: &mut EditBatch, cell: IVec3) {
        let channels = self.channels.blocks();
        let known = self
            .blocks
            .catalog
            .remove(batch, &self.volume, channels, cell);
        if known.is_none() {
            batch.set(channels.orientation, cell, 0);
            batch.set(channels.part, cell, 0);
        }
    }

    /// Puts a block into empty cells, turned by `orientation`.
    pub fn place(
        &mut self,
        cell: IVec3,
        block: u16,
        orientation: Orientation,
    ) -> Result<(), PlaceError> {
        let channels = self.channels.blocks();
        let blocks = self.blocks.clone();
        let catalog = &blocks.catalog;
        if orientation.is_valid() {
            for cell in catalog.footprint(block, orientation, cell) {
                self.load_box(cell, cell);
            }
        }
        let cells = catalog.check_place(&self.volume, channels, block, orientation, cell)?;
        let height = self.height();
        let is_out =
            |c: &IVec3| !height.contains(&c.y) || self.config.by_hand && !self.is_loaded(*c);
        if let Some(out) = cells.into_iter().find(is_out) {
            return Err(PlaceError::Occupied(out));
        }
        let mut batch = EditBatch::new();
        catalog.place(&mut batch, &self.volume, channels, block, orientation, cell)?;
        self.edit(&batch);
        Ok(())
    }

    /// Takes out the whole block at `cell` and returns its number.
    pub fn remove(&mut self, cell: IVec3) -> Option<u16> {
        self.load_block(cell);
        let channels = self.channels.blocks();
        let mut batch = EditBatch::new();
        let catalog = &self.blocks.catalog;
        let anchor = catalog.remove(&mut batch, &self.volume, channels, cell)?;
        let block = self.block(anchor);
        self.edit(&batch);
        Some(block)
    }

    /// Fills the box from `a` to `b`, both included, with one block.
    /// Returns how many cells changed.
    pub fn fill(&mut self, a: IVec3, b: IVec3, name: &str) -> Result<usize, String> {
        let block = self.number(name)?;
        let (min, max) = (a.min(b), a.max(b));
        self.load_box(min, max);
        let mut batch = EditBatch::new();
        self.clear_larger(&mut batch, box_cells(min, max));
        batch.fill(self.channels.block, min, max, block);
        batch.fill(self.channels.orientation, min, max, 0u8);
        batch.fill(self.channels.part, min, max, 0u32);
        let result = self.edit(&batch);
        Ok(self.changed_blocks(&result))
    }

    /// How many cells got another block.
    fn changed_blocks(&self, result: &EditResult) -> usize {
        let block = self.channels.block.index();
        let of_block = result
            .changes
            .iter()
            .filter(|c| usize::from(c.channel) == block);
        if !self.has_larger() {
            return of_block.count();
        }
        // Part of a larger block goes first and is then replaced.
        let mut cells: Vec<Key> = of_block.map(|c| key(c.voxel)).collect();
        cells.sort_unstable();
        cells.dedup();
        cells.len()
    }

    /// Whether any block takes up more than one cell.
    fn has_larger(&self) -> bool {
        let defs = self.blocks.catalog.defs();
        defs.iter().any(|d| d.footprint.len() > 1)
    }

    /// Makes the terrain at a cell known, with the anchor of a larger block
    /// that reaches into it from another chunk.
    fn load_block(&mut self, cell: IVec3) {
        self.load_box(cell, cell);
        let channels = self.channels.blocks();
        let anchor = self.blocks.catalog.anchor_of(&self.volume, channels, cell);
        if let Some(anchor) = anchor {
            self.load_box(anchor, anchor);
        }
    }

    /// Puts a structure into the world with its origin at `origin`, over
    /// what is there. Returns how many cells it has.
    pub fn stamp(&mut self, structure: &Structure, origin: IVec3) -> Result<usize, String> {
        let mut blocks = Vec::with_capacity(structure.len());
        let mut cells = Vec::with_capacity(structure.len());
        for (cell, name) in structure.cells() {
            let block = self
                .number(name)
                .map_err(|e| format!("structure \"{}\": {e}", structure.name))?;
            let (at, turn) = (origin + IVec3::from(cell), structure.orientation(cell));
            cells.extend(self.blocks.catalog.footprint(block, turn, at));
            blocks.push((at, block, turn));
        }
        if let Some((min, max)) = structure.bounds() {
            self.load_box(origin + IVec3::from(min), origin + IVec3::from(max));
        }
        let mut batch = EditBatch::new();
        self.clear_larger(&mut batch, cells);
        let channels = self.channels.blocks();
        for (at, block, turn) in blocks {
            self.blocks
                .catalog
                .put(&mut batch, channels, block, turn, at);
        }
        self.edit(&batch);
        Ok(structure.len())
    }

    /// The blocks in the box from `a` to `b`, both included, as a structure
    /// with its origin at the lowest corner. See
    /// [`load_box`](Self::load_box) for a box that may not be loaded.
    pub fn copy(&self, name: &str, a: IVec3, b: IVec3) -> Result<Structure, String> {
        let (min, max) = (a.min(b), a.max(b));
        if cells_in(min.to_array(), max.to_array()) > MAX_FILL {
            return Err(format!("{min} to {max} is too large for one structure"));
        }
        let mut structure = Structure::new(name);
        for cell in box_cells(min, max) {
            // A larger block is in it once, at its anchor.
            if self.block(cell) != AIR && self.volume.get(self.channels.part, cell) == 0 {
                let at = (cell - min).to_array();
                structure.set(at, Some(self.name(cell)))?;
                structure.turn(at, self.orientation(cell));
            }
        }
        Ok(structure)
    }

    /// Works on blocks with a brush, once around each of `centers`. `block`
    /// is what it adds or paints with. Returns how many cells changed. The
    /// terrain there is loaded first.
    pub fn sculpt(
        &mut self,
        brush: &Brush,
        centers: &[Vec3],
        block: Option<&str>,
    ) -> Result<usize, String> {
        let block = block.map(|b| self.number(b)).transpose()?;
        if block.is_none() && matches!(brush.mode, Mode::Add | Mode::Paint) {
            return Err("this brush needs a block".into());
        }
        for center in centers {
            let (lo, hi) = brush.reach(*center);
            // Smoothing looks at what is next to them.
            self.load_box(lo - 1, hi + 1);
        }
        let height = self.height();
        let get = |cell| Some(self.block(cell)).filter(|b| *b != AIR);
        let mut cells = crate::sculpt::sculpt(brush, centers, block.filter(|b| *b != AIR), get);
        cells.retain(|c| height.contains(&c.0.y));
        let mut batch = EditBatch::new();
        self.clear_larger(&mut batch, cells.iter().map(|c| c.0));
        for (cell, block) in &cells {
            batch.set(self.channels.block, *cell, block.unwrap_or(AIR));
            batch.set(self.channels.orientation, *cell, 0u8);
            batch.set(self.channels.part, *cell, 0u32);
        }
        let result = self.edit(&batch);
        Ok(self.changed_blocks(&result))
    }

    /// Puts back the terrain in the box from `a` to `b`, both included, as
    /// if nobody had ever built there. A block of more than one cell that
    /// reaches out of the box goes, or comes back, as a whole. Returns how
    /// many cells changed.
    pub fn restore(&mut self, a: IVec3, b: IVec3) -> usize {
        let height = self.height();
        let (mut min, mut max) = (a.min(b), a.max(b));
        min.y = min.y.max(height.start);
        max.y = max.y.min(height.end - 1);
        let mut terrain = Volume::with_schema(self.volume.schema().clone());
        terrain.set_source(self.volume.source().cloned());
        let mut batch = EditBatch::new();
        let mut changed = 0;
        let edge = IVec3::splat(EDGE);
        let larger = self.has_larger();
        // Cells of larger blocks that lie outside the box.
        let mut outside = BTreeSet::new();
        for chunk in box_cells(min.div_euclid(edge), max.div_euclid(edge)) {
            if !self.volume.chunk(chunk).is_some_and(Chunk::is_edited) {
                continue;
            }
            terrain.ensure_chunk(chunk);
            let corner = chunk * EDGE;
            for cell in box_cells(min.max(corner), max.min(corner + EDGE - 1)) {
                changed += usize::from(self.restore_cell(&mut batch, &terrain, cell));
                if larger {
                    outside.extend(self.rest_of(&mut terrain, cell).into_iter().map(key));
                }
            }
        }
        let within = |c: IVec3| c.cmpge(min).all() && c.cmple(max).all();
        let mut done = BTreeSet::new();
        while let Some(at) = outside.pop_first() {
            let cell = IVec3::from(at);
            let chunk = cell.div_euclid(edge);
            if within(cell)
                || !self.volume.chunk(chunk).is_some_and(Chunk::is_edited)
                || !done.insert(at)
            {
                continue;
            }
            terrain.ensure_chunk(chunk);
            changed += usize::from(self.restore_cell(&mut batch, &terrain, cell));
            outside.extend(self.rest_of(&mut terrain, cell).into_iter().map(key));
        }
        self.edit(&batch);
        changed
    }

    /// Adds what makes `cell` as it is in `terrain`. Returns whether it is
    /// different now.
    fn restore_cell(&self, batch: &mut EditBatch, terrain: &Volume<Cube16>, cell: IVec3) -> bool {
        let before = batch.len();
        for (channel, def) in terrain.schema().channels().iter().enumerate() {
            let value = terrain.get_raw(channel, cell);
            if !def.derived && self.volume.get_raw(channel, cell) != value {
                batch.ops.push(EditOp::Set {
                    channel: channel as u16,
                    voxel: cell,
                    value,
                });
            }
        }
        batch.len() > before
    }

    /// The cells of the larger blocks that are in `cell` now and in the
    /// terrain.
    fn rest_of(&self, terrain: &mut Volume<Cube16>, cell: IVec3) -> Vec<IVec3> {
        let channels = self.channels.blocks();
        let catalog = &self.blocks.catalog;
        let is_larger = |v: &Volume<Cube16>| {
            let def = catalog.get(v.get(channels.block, cell));
            def.is_some_and(|d| d.footprint.len() > 1)
        };
        let cells = |v: &Volume<Cube16>, anchor| {
            let turn = Orientation(v.get(channels.orientation, anchor));
            catalog.footprint(v.get(channels.block, anchor), turn, anchor)
        };
        let mut all = Vec::new();
        if is_larger(&self.volume)
            && let Some(anchor) = catalog.anchor_of(&self.volume, channels, cell)
        {
            all.extend(cells(&self.volume, anchor));
        }
        if is_larger(terrain)
            && let Some(anchor) = catalog.anchor_of(terrain, channels, cell)
        {
            terrain.ensure_chunk(anchor.div_euclid(IVec3::splat(EDGE)));
            all.extend(cells(terrain, anchor));
        }
        all
    }

    /// Takes out the blocks of more than one cell that reach into `cells`,
    /// so that no half of one stays behind.
    fn clear_larger(&mut self, batch: &mut EditBatch, cells: impl IntoIterator<Item = IVec3>) {
        if !self.has_larger() {
            return;
        }
        let blocks = self.blocks.clone();
        let catalog = &blocks.catalog;
        let channels = self.channels.blocks();
        let larger = |cell: &IVec3| {
            let def = catalog.get(self.volume.get(channels.block, *cell));
            def.is_some_and(|d| d.footprint.len() > 1)
        };
        let mut anchors: Vec<_> = cells
            .into_iter()
            .filter(larger)
            .filter_map(|c| catalog.anchor_of(&self.volume, channels, c))
            .map(key)
            .collect();
        anchors.sort_unstable();
        anchors.dedup();
        for anchor in anchors {
            // It may be in a chunk that isn't loaded.
            self.load_box(anchor.into(), anchor.into());
            catalog.remove(batch, &self.volume, channels, anchor.into());
        }
    }

    /// Does something to the world and returns how to undo it: what
    /// [`apply_changes`](Self::apply_changes) takes to put everything `work`
    /// changed back.
    ///
    /// ```
    /// # use quasar_math::IVec3;
    /// # use quasar_voxel_world::live::{BlockSet, VoxelSetup, Voxels, VoxelsConfig};
    /// # let blocks = BlockSet::from_toml("[[block]]\nname = \"stone\"\ncolor = \"#888888\"").unwrap();
    /// # let mut voxels = Voxels::new(VoxelSetup::new(blocks), VoxelsConfig::default());
    /// let (filled, undo) = voxels.record(|v| v.fill(IVec3::ZERO, IVec3::ONE, "stone"));
    /// assert_eq!(filled, Ok(8));
    /// voxels.apply_changes(&undo).unwrap();
    /// assert_eq!(voxels.name(IVec3::ZERO), "air");
    /// ```
    pub fn record<R>(&mut self, work: impl FnOnce(&mut Self) -> R) -> (R, VoxelChanges) {
        let outer = self.record.replace(Vec::new());
        let result = work(self);
        let seen = self.record.take().unwrap_or_default();
        let undo = self.undo_of(&seen);
        self.record = outer.map(|mut outer| {
            outer.extend(seen);
            outer
        });
        (result, undo)
    }

    /// Makes any change to the world's cells in one go, then updates light
    /// and geometry around it. Cells above or below the world are left out,
    /// and those not loaded in a world loaded [by hand](VoxelsConfig::by_hand).
    pub fn edit(&mut self, batch: &EditBatch) -> EditResult {
        let batch = self.within(batch);
        let by_hand = self.config.by_hand && !self.config.whole;
        let brushes_out = !by_hand && self.load_brushes(&batch);
        let options = EditOptions {
            loaded_only: by_hand || brushes_out,
            ..EditOptions::default()
        };
        let result = self.volume.apply(&batch, options);
        self.change_tops(&result.changes);
        // Light that a game writes is no change to the blocks.
        let schema = self.volume.schema().clone();
        let lasts = |c: &&Change| !schema.channels()[usize::from(c.channel)].derived;
        if let Some(record) = &mut self.record {
            record.extend(result.changes.iter().filter(lasts));
        }
        let block = self.channels.block.index();
        let mut cells: Vec<IVec3> = result
            .changes
            .iter()
            .filter(|c| usize::from(c.channel) == block)
            .map(|c| c.voxel)
            // Light elsewhere is worked out when it loads.
            .filter(|c| self.has_column(c.x.div_euclid(EDGE), c.z.div_euclid(EDGE)))
            .collect();
        cells.dedup();
        if self.config.whole {
            // What is put somewhere loosens nothing.
            let taken = |c: &&Change| usize::from(c.channel) == block && c.old != u32::from(AIR);
            let taken = result.changes.iter().filter(taken);
            self.cut.extend(taken.map(|c| c.voxel));
            if !self.config.own_light && self.lights.iter().any(|l| l.rules.has_emission()) {
                self.surround(&cells);
            }
        }
        let mut changed: Vec<Key> = result
            .changes
            .iter()
            .filter(lasts)
            .map(|c| key(c.voxel.div_euclid(IVec3::splat(EDGE))))
            .collect();
        changed.sort_unstable();
        changed.dedup();
        for chunk in changed {
            self.versions.note(chunk, self.volume.chunk_count());
            self.edited.insert(chunk);
        }
        let started = Instant::now();
        let mut dirty = result.dirty.clone();
        let lights = &self.lights[..if self.config.own_light {
            0
        } else {
            self.lights.len()
        }];
        for light in lights {
            let stats =
                self.propagator
                    .update(&mut self.volume, light.channel, &cells, &light.rules);
            self.light_changes += stats.changed as u64;
            dirty.extend(stats.dirty);
        }
        self.timings.light_ms += ms(started);
        for chunk in dirty {
            self.touch(key(chunk));
        }
        result
    }

    /// Makes the chunks around those of `cells`, so that light gets out of
    /// them and back onto the faces at their edges.
    fn surround(&mut self, cells: &[IVec3]) {
        let mut chunks: Vec<IVec3> = Vec::new();
        for cell in cells {
            let chunk = cell.div_euclid(IVec3::splat(EDGE));
            if chunks.last() != Some(&chunk) {
                chunks.push(chunk);
            }
        }
        chunks.sort_unstable_by_key(|c| key(*c));
        chunks.dedup();
        for chunk in chunks {
            for near in box_cells(chunk - 1, chunk + 1) {
                self.volume.ensure_chunk(near);
            }
        }
    }

    /// In a [whole](VoxelsConfig::whole) grid, takes out what no longer
    /// holds on to the rest since the last call, and returns each piece as a
    /// grid of its own, the largest first. The largest part stays here. Cells
    /// keep their coordinates: a piece placed like this grid is where it was.
    ///
    /// Two blocks hold on to each other where both have a
    /// [mount](quasar_voxel::BlockDef::mounts) on the face between them.
    ///
    /// ```
    /// # use quasar_math::IVec3;
    /// # use quasar_voxel_world::live::{BlockSet, VoxelSetup, Voxels, VoxelsConfig};
    /// # let blocks = BlockSet::from_toml("[[block]]\nname = \"steel\"\ncolor = \"#888888\"").unwrap();
    /// let whole = VoxelsConfig { whole: true, ..VoxelsConfig::default() };
    /// let mut ship = Voxels::new(VoxelSetup::new(blocks), whole);
    /// ship.fill(IVec3::ZERO, IVec3::new(9, 0, 0), "steel").unwrap();
    /// ship.set(IVec3::new(3, 0, 0), "air").unwrap();
    /// let pieces = ship.split();
    /// assert_eq!(pieces.len(), 1);
    /// assert_eq!(pieces[0].name(IVec3::new(2, 0, 0)), "steel");
    /// assert_eq!(ship.name(IVec3::new(2, 0, 0)), "air");
    /// ```
    pub fn split(&mut self) -> Vec<Voxels> {
        let cut = std::mem::take(&mut self.cut);
        if cut.is_empty() {
            return Vec::new();
        }
        let channels = self.channels.blocks();
        let mut cursor = Cursor::default();
        let solid = |v: &Volume<Cube16>, at| v.get_with(&mut cursor, channels.block, at) != AIR;
        let catalog = &self.blocks.catalog;
        let holds = |v: &Volume<Cube16>, at, face| catalog.connected(v, channels, at, face);
        let pieces = loose_pieces(&self.volume, &cut, solid, holds);
        let pieces = pieces.iter().map(|cells| self.split_off(cells)).collect();
        // Each piece holds together, and so does what stays.
        self.cut.clear();
        pieces
    }

    /// Whether blocks were taken out that [`split`](Self::split) did not look
    /// at yet.
    pub fn is_cut(&self) -> bool {
        !self.cut.is_empty()
    }

    /// Forgets what was taken out so far, so that [`split`](Self::split)
    /// leaves what is loose now where it is.
    pub fn keep_together(&mut self) {
        self.cut.clear();
    }

    /// Moves cells, with all they hold, into a [whole](VoxelsConfig::whole)
    /// grid of their own. They keep their coordinates. What holds on to the
    /// rest only through them comes off with the next
    /// [`split`](Self::split).
    pub fn split_off(&mut self, cells: &[IVec3]) -> Voxels {
        let setup = VoxelSetup {
            blocks: self.blocks.clone(),
            schema: self.parts.schema.clone(),
            channels: self.channels.clone(),
            source: None,
            light: self.parts.light.clone(),
            mesher: self.mesher.clone(),
            far: None,
            pool: Some(self.pool.clone()),
        };
        let config = VoxelsConfig {
            whole: true,
            ..self.config.clone()
        };
        let mut piece = Voxels::new(setup, config);
        let schema = self.volume.schema().clone();
        let (mut out, mut put) = (EditBatch::new(), EditBatch::new());
        for (channel, def) in schema.channels().iter().enumerate() {
            // Light is worked out on both sides.
            if def.derived && !self.config.own_light {
                continue;
            }
            let empty = self.volume.default_raw(channel);
            let set = |batch: &mut EditBatch, voxel, value| {
                let channel = channel as u16;
                batch.ops.push(EditOp::Set {
                    channel,
                    voxel,
                    value,
                });
            };
            for cell in cells {
                let value = self.volume.get_raw(channel, *cell);
                if value != empty {
                    set(&mut put, *cell, value);
                    set(&mut out, *cell, empty);
                }
            }
        }
        self.edit(&out);
        piece.edit(&put);
        piece
    }

    /// The chunks that were edited since this was last called, for a save
    /// that only writes what is new.
    pub fn take_edited(&mut self) -> Vec<IVec3> {
        let edited = std::mem::take(&mut self.edited);
        edited.into_iter().map(IVec3::from).collect()
    }

    /// The cells an edit may change.
    fn reach_of(op: &EditOp) -> (IVec3, IVec3) {
        match op {
            EditOp::Set { voxel, .. } => (*voxel, *voxel),
            EditOp::Fill { min, max, .. } => (*min, *max),
            EditOp::Brush(brush) => brush.shape.bounds(2.0),
        }
    }

    /// Whether a brush reaches above or below the world. Then all that
    /// `batch` changes inside the world is loaded, so that the edit can
    /// leave out what isn't.
    fn load_brushes(&mut self, batch: &EditBatch) -> bool {
        let height = self.height();
        let is_out = |op: &EditOp| {
            let (min, max) = Self::reach_of(op);
            matches!(op, EditOp::Brush(_)) && !(height.contains(&min.y) && height.contains(&max.y))
        };
        if !batch.ops.iter().any(is_out) {
            return false;
        }
        for op in &batch.ops {
            let (min, max) = Self::reach_of(op);
            self.load_box(min, max);
        }
        true
    }

    /// `batch` without the cells and boxes above or below the world.
    fn within<'a>(&self, batch: &'a EditBatch) -> std::borrow::Cow<'a, EditBatch> {
        let height = self.height();
        let fits = |op: &EditOp| match op {
            EditOp::Set { voxel, .. } => height.contains(&voxel.y),
            EditOp::Fill { min, max, .. } => height.contains(&min.y) && height.contains(&max.y),
            EditOp::Brush(_) => true,
        };
        if batch.ops.iter().all(fits) {
            return std::borrow::Cow::Borrowed(batch);
        }
        let mut inside = EditBatch::new();
        for op in &batch.ops {
            let mut op = op.clone();
            if let EditOp::Fill { min, max, .. } = &mut op {
                min.y = min.y.max(height.start);
                max.y = max.y.min(height.end - 1);
                if min.y > max.y {
                    continue;
                }
            }
            if fits(&op) {
                inside.ops.push(op);
            }
        }
        std::borrow::Cow::Owned(inside)
    }
}
