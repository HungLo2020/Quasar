//! What was changed in a world, as a readable file.
use super::{BlockSet, Voxels};
use crate::structure::{MAX_FILL, cells_in};
use quasar_math::{IVec3, UVec3};
use quasar_voxel::{
    Change, ChannelDef, ChannelId, Chunk, ChunkLayout, Cube16, EditBatch, EditOp, Orientation,
    RawKind, Schema, StorageKind, VoxelSource,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The file format version this module writes.
const FORMAT: u32 = 1;
/// The channel whose values are in the palette.
const BLOCK: &str = "block";

/// From one corner to the other, both included, and the new value.
type Filled = [i64; 7];

/// Everything that differs from what a world's terrain source makes: what
/// players and level designers built. Blocks go by their names, so the
/// block set may change in between.
///
/// As a file it is JSON with one box of cells on each line:
///
/// ```json
/// {
///   "format": 1,
///   "palette": ["air", "stone"],
///   "channels": {
///     "block": [
///       [0, 5, 0, 15, 5, 3, 1],
///       [4, 6, 2, 4, 6, 2, 0]
///     ]
///   }
/// }
/// ```
///
/// Here the box from (0, 5, 0) to (15, 5, 3) became stone and the cell
/// (4, 6, 2) air. The other [channels](super::VoxelSetup::schema) are there
/// when they differ, with plain numbers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelChanges {
    format: u32,
    palette: Vec<String>,
    channels: BTreeMap<String, Vec<Filled>>,
}

impl Default for VoxelChanges {
    fn default() -> Self {
        Self {
            format: FORMAT,
            palette: Vec::new(),
            channels: BTreeMap::new(),
        }
    }
}

impl VoxelChanges {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let changes: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if changes.format != FORMAT {
            return Err(format!("unknown format {}", changes.format));
        }
        Ok(changes)
    }

    /// The file's text.
    pub fn to_json(&self) -> String {
        let text = |s: &String| serde_json::to_string(s).expect("text");
        let palette: Vec<_> = self.palette.iter().map(text).collect();
        let channels: Vec<_> = self
            .channels
            .iter()
            .map(|(name, boxes)| {
                let lines: Vec<_> = boxes.iter().map(|b| format!("      {b:?}")).collect();
                format!("    {}: [\n{}\n    ]", text(name), lines.join(",\n"))
            })
            .collect();
        let channels = if channels.is_empty() {
            "{}".to_owned()
        } else {
            format!("{{\n{}\n  }}", channels.join(",\n"))
        };
        format!(
            "{{\n  \"format\": {FORMAT},\n  \"palette\": [{}],\n  \"channels\": {channels}\n}}\n",
            palette.join(", ")
        )
    }

    /// The same in few bytes, to send over a network: one or two for a
    /// cell that has another block than those around it. The text has about
    /// 30.
    pub fn to_bytes(&self) -> Vec<u8> {
        let channels: Vec<_> = self
            .channels
            .iter()
            .map(|(name, boxes)| (name, pack(boxes)))
            .collect();
        postcard::to_allocvec(&(FORMAT, &self.palette, channels)).expect("plain data")
    }

    /// What [`to_bytes`](Self::to_bytes) wrote.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        type Packed<'a> = (Vec<String>, Vec<(String, &'a [u8])>);
        let wrong = |e: postcard::Error| e.to_string();
        let (format, rest) = postcard::take_from_bytes::<u32>(bytes).map_err(wrong)?;
        if format != FORMAT {
            return Err(format!("unknown format {format}"));
        }
        let (palette, packed) = postcard::from_bytes::<Packed>(rest).map_err(wrong)?;
        let mut channels = BTreeMap::new();
        for (name, boxes) in packed {
            channels.insert(name, unpack(boxes).map_err(wrong)?);
        }
        Ok(Self {
            format,
            palette,
            channels,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
    }

    /// The channels that have changes: `block`, `orientation`...
    pub fn channels(&self) -> impl Iterator<Item = &str> {
        self.channels.keys().map(String::as_str)
    }

    /// The boxes that became another block, from corner to corner with both
    /// included, and its name.
    pub fn blocks(&self) -> impl Iterator<Item = (IVec3, IVec3, &str)> {
        self.values(BLOCK).map(|(a, b, value)| {
            let name = self.palette.get(value as usize);
            (a, b, name.map_or("", String::as_str))
        })
    }

    /// The boxes with a new value in another channel than `block`.
    pub fn values(&self, channel: &str) -> impl Iterator<Item = (IVec3, IVec3, u32)> {
        let boxes = self.channels.get(channel).into_iter().flatten();
        boxes.map(|b| {
            let [x0, y0, z0, x1, y1, z1, value] = *b;
            let corner = |c: [i64; 3]| IVec3::from(c.map(|v| v as i32));
            (corner([x0, y0, z0]), corner([x1, y1, z1]), value as u32)
        })
    }

    /// Adds a box of a block. What is added later counts where two overlap.
    /// A box may have up to [`MAX_FILL`] cells.
    pub fn add_blocks(&mut self, a: IVec3, b: IVec3, name: &str) {
        let number = self.palette.iter().position(|n| n == name);
        let number = number.unwrap_or_else(|| {
            self.palette.push(name.to_owned());
            self.palette.len() - 1
        });
        self.add_values(BLOCK, a, b, number as u32);
    }

    /// Adds a box to another channel than `block`.
    pub fn add_values(&mut self, channel: &str, a: IVec3, b: IVec3, value: u32) {
        let (a, b) = (a.min(b), a.max(b));
        let list = self.channels.entry(channel.to_owned()).or_default();
        let [x0, y0, z0, x1, y1, z1] = [a.x, a.y, a.z, b.x, b.y, b.z].map(i64::from);
        list.push([x0, y0, z0, x1, y1, z1, i64::from(value)]);
    }

    /// Whether both lead to the same, however it is cut into boxes. Not if
    /// one has a box that is [too large](Self::add_blocks).
    pub fn is_same(&self, other: &Self) -> bool {
        let fits = |c: &Self| c.channels.values().flatten().all(|b| corners(b).is_some());
        self == other || fits(self) && fits(other) && self.cells() == other.cells()
    }

    fn cells(&self) -> HashMap<(&str, IVec3), (u32, &str)> {
        let mut all = HashMap::new();
        let mut add = |channel, a: IVec3, b: IVec3, value| {
            for (x, (y, z)) in (a.x..=b.x)
                .flat_map(|x| (a.y..=b.y).flat_map(move |y| (a.z..=b.z).map(move |z| (x, (y, z)))))
            {
                all.insert((channel, IVec3::new(x, y, z)), value);
            }
        };
        for (a, b, name) in self.blocks() {
            add(BLOCK, a, b, (0, name));
        }
        for channel in self.channels().filter(|c| *c != BLOCK) {
            for (a, b, value) in self.values(channel) {
                add(channel, a, b, (value, ""));
            }
        }
        all
    }
}

/// The corners of a box, unless it is none or has more than [`MAX_FILL`]
/// cells.
fn corners(b: &Filled) -> Option<(IVec3, IVec3)> {
    let mut cells = [0i32; 6];
    for (cell, v) in cells.iter_mut().zip(b) {
        *cell = i32::try_from(*v).ok()?;
    }
    let [x0, y0, z0, x1, y1, z1] = cells;
    let (min, max) = ([x0, y0, z0], [x1, y1, z1]);
    let is_box = (0..3).all(|i| min[i] <= max[i]) && cells_in(min, max) <= MAX_FILL;
    is_box.then(|| (min.into(), max.into()))
}

/// Which cells of a chunk the boxes so far have, to know where the next one
/// begins: mostly at the first cell that is still free, as [`boxes`] finds
/// them.
struct Covered {
    chunk: [i64; 3],
    /// A bit for each x, by z and then y.
    rows: [u16; Cube16::EDGE * Cube16::EDGE],
}

impl Covered {
    const N: i64 = Cube16::EDGE as i64;

    fn new() -> Self {
        Self {
            chunk: [0; 3],
            rows: [0; _],
        }
    }

    /// The first free cell, or the first of all if there is none.
    fn next(&self) -> [i64; 3] {
        let row = self.rows.iter().position(|row| *row != u16::MAX);
        let row = row.map_or(0, |i| {
            i as i64 * Self::N + i64::from(self.rows[i].trailing_ones())
        });
        let [x, y, z] = self.chunk.map(|c| c * Self::N);
        [
            x + row % Self::N,
            y + row / (Self::N * Self::N),
            z + row / Self::N % Self::N,
        ]
    }

    /// Notes a box, as far as it is in the chunk that it begins in.
    fn add(&mut self, b: &Filled) {
        let chunk = [b[0], b[1], b[2]].map(|v| v.div_euclid(Self::N));
        if self.chunk != chunk {
            *self = Self {
                chunk,
                ..Self::new()
            };
        }
        let cells = |i: usize| {
            let first = chunk[i] * Self::N;
            b[i] - first..b[i + 3].min(first + Self::N - 1) - first + 1
        };
        let row = cells(0).fold(0, |row, x| row | 1 << x);
        for y in cells(1) {
            for z in cells(2) {
                self.rows[(y * Self::N + z) as usize] |= row;
            }
        }
    }
}

/// A value that doesn't fit into the first byte of a box.
const LONG: u8 = 15;

/// Writes boxes one after the other, each with a first byte and the numbers
/// that it says are still to come:
///
/// - bits 0 and 1: how many say how far it begins from where [`Covered`]
///   has the next one: none, x, z and x, or y, z and x;
/// - bits 2 and 3: how many say how much longer than one cell it is: none,
///   x, x and z, or all;
/// - the other bits: the value, or [`LONG`] if it comes last.
fn pack(boxes: &[Filled]) -> Vec<u8> {
    let mut out = Vec::with_capacity(boxes.len() * 2);
    let mut covered = Covered::new();
    for b in boxes {
        let [x0, y0, z0, x1, y1, z1, value] = *b;
        let [x, y, z] = covered.next();
        // What is too far apart for a number goes around, both ways.
        let steps = [y0.wrapping_sub(y), z0.wrapping_sub(z), x0.wrapping_sub(x)];
        let sizes = [
            x1.wrapping_sub(x0),
            z1.wrapping_sub(z0),
            y1.wrapping_sub(y0),
        ];
        let first = steps.iter().position(|s| *s != 0).unwrap_or(3);
        let last = sizes.iter().rposition(|s| *s != 0).map_or(0, |i| i + 1);
        let short = u8::try_from(value).ok().filter(|v| *v < LONG);
        out.push((3 - first) as u8 | (last as u8) << 2 | short.unwrap_or(LONG) << 4);
        let long = short.is_none().then_some(value);
        for number in steps[first..].iter().chain(&sizes[..last]).chain(&long) {
            out = postcard::to_extend(number, out).expect("a number");
        }
        covered.add(b);
    }
    out
}

/// Reads what [`pack`] wrote.
fn unpack(mut bytes: &[u8]) -> Result<Vec<Filled>, postcard::Error> {
    let mut boxes = Vec::new();
    let mut covered = Covered::new();
    while let Some((head, rest)) = bytes.split_first() {
        bytes = rest;
        let mut next = || {
            let (number, rest) = postcard::take_from_bytes::<i64>(bytes)?;
            bytes = rest;
            Ok::<_, postcard::Error>(number)
        };
        let mut steps = [0; 3];
        for step in &mut steps[3 - usize::from(head & 3)..] {
            *step = next()?;
        }
        let mut sizes = [0; 3];
        for size in &mut sizes[..usize::from(head >> 2 & 3)] {
            *size = next()?;
        }
        let value = match head >> 4 {
            LONG => next()?,
            value => i64::from(value),
        };
        let [x, y, z] = covered.next();
        let (x, y, z) = (
            x.wrapping_add(steps[2]),
            y.wrapping_add(steps[0]),
            z.wrapping_add(steps[1]),
        );
        let [longer, wider, higher] = sizes;
        let end = (
            x.wrapping_add(longer),
            y.wrapping_add(higher),
            z.wrapping_add(wider),
        );
        let filled = [x, y, z, end.0, end.1, end.2, value];
        covered.add(&filled);
        boxes.push(filled);
    }
    Ok(boxes)
}

/// The highest value a channel can hold.
fn highest(def: &ChannelDef) -> u32 {
    match (def.kind, def.raw) {
        (StorageKind::Nibble, _) => 15,
        (_, RawKind::U8) => u8::MAX.into(),
        (_, RawKind::U16) => u16::MAX.into(),
        (_, RawKind::U32) => u32::MAX,
    }
}

/// The boxes of equal values among the cells of a chunk, `None` being no
/// change. Takes them out of `cells`, which goes by x, then z, then y.
fn boxes(cells: &mut [Option<u32>], mut found: impl FnMut([usize; 3], [usize; 3], u32)) {
    const N: usize = Cube16::EDGE;
    let at = |x: usize, y: usize, z: usize| x + z * N + y * N * N;
    for i in 0..cells.len() {
        let Some(value) = cells[i] else { continue };
        let (x0, y0, z0) = (i % N, i / (N * N), i / N % N);
        let same =
            |cells: &[Option<u32>], x: usize, y: usize, z: usize| cells[at(x, y, z)] == Some(value);
        let row = |cells: &[Option<u32>], x1: usize, y: usize, z: usize| {
            (x0..=x1).all(|x| same(cells, x, y, z))
        };
        let mut x1 = x0;
        while x1 + 1 < N && same(cells, x1 + 1, y0, z0) {
            x1 += 1;
        }
        let mut z1 = z0;
        while z1 + 1 < N && row(cells, x1, y0, z1 + 1) {
            z1 += 1;
        }
        let mut y1 = y0;
        while y1 + 1 < N && (z0..=z1).all(|z| row(cells, x1, y1 + 1, z)) {
            y1 += 1;
        }
        for y in y0..=y1 {
            for z in z0..=z1 {
                cells[at(x0, y, z)..=at(x1, y, z)].fill(None);
            }
        }
        found([x0, y0, z0], [x1, y1, z1], value);
    }
}

/// Where the cell `i` of a chunk is: by x, then z, then y.
fn place(i: usize) -> UVec3 {
    let n = Cube16::EDGE;
    let (x, y, z) = (i % n, i / (n * n), i / n % n);
    UVec3::new(x as u32, y as u32, z as u32)
}

/// Collects changes chunk by chunk.
struct Writer<'a> {
    schema: &'a Schema,
    blocks: &'a BlockSet,
    /// The number of the channel with the blocks.
    block: usize,
    changes: VoxelChanges,
    /// The blocks' places in the palette.
    numbers: BTreeMap<u32, i64>,
}

impl<'a> Writer<'a> {
    fn new(schema: &'a Schema, blocks: &'a BlockSet, block: usize) -> Self {
        Self {
            schema,
            blocks,
            block,
            changes: VoxelChanges::default(),
            numbers: BTreeMap::new(),
        }
    }

    /// Adds what is `Some` in `cells` (see [`place`]), which is all taken.
    fn write(&mut self, chunk: IVec3, channel: usize, cells: &mut [Option<u32>]) {
        let Self {
            schema,
            blocks,
            block,
            changes,
            numbers,
        } = self;
        let is_block = channel == *block;
        let corner = chunk * Cube16::EDGE as i32;
        let mut list = Vec::new();
        boxes(cells, |a, b, value| {
            let value = if is_block {
                *numbers.entry(value).or_insert_with(|| {
                    let name = blocks.name(value as u16);
                    changes.palette.push(name.to_owned());
                    changes.palette.len() as i64 - 1
                })
            } else {
                i64::from(value)
            };
            let a = (corner + IVec3::from(a.map(|v| v as i32))).to_array();
            let b = (corner + IVec3::from(b.map(|v| v as i32))).to_array();
            let [x0, y0, z0, x1, y1, z1] = [a[0], a[1], a[2], b[0], b[1], b[2]].map(i64::from);
            list.push([x0, y0, z0, x1, y1, z1, value]);
        });
        if !list.is_empty() {
            let name = &schema.channels()[channel].name;
            let all = changes.channels.entry(name.clone()).or_default();
            all.extend(list);
        }
    }
}

/// Changed chunks of a [`Voxels`] as they were at one moment, to work out
/// their [`changes`](Self::changes) on another thread while the game goes on.
pub struct VoxelSnapshot {
    schema: Arc<Schema>,
    source: Option<Arc<dyn VoxelSource<Cube16>>>,
    blocks: Arc<BlockSet>,
    block: usize,
    chunks: Vec<(IVec3, Chunk<Cube16>)>,
}

impl VoxelSnapshot {
    /// Only the chunks that `wanted` says yes to.
    pub fn part(&self, wanted: impl Fn(IVec3) -> bool) -> Self {
        let chunks = self.chunks.iter().filter(|(at, _)| wanted(*at));
        Self {
            schema: self.schema.clone(),
            source: self.source.clone(),
            blocks: self.blocks.clone(),
            block: self.block,
            chunks: chunks.cloned().collect(),
        }
    }

    /// Which chunks it has.
    pub fn chunks(&self) -> impl Iterator<Item = IVec3> + '_ {
        self.chunks.iter().map(|(at, _)| *at)
    }

    /// How the chunks differ from what the terrain source makes.
    pub fn changes(&self) -> VoxelChanges {
        let schema = &*self.schema;
        let mut out = Writer::new(schema, &self.blocks, self.block);
        for (at, now) in &self.chunks {
            let mut terrain = Chunk::new(schema);
            if let Some(source) = &self.source {
                source.generate(schema, *at, 0, &mut terrain);
            }
            for (index, def) in schema.channels().iter().enumerate() {
                if def.derived {
                    continue;
                }
                let coarse = (1u32 << def.shift) - 1;
                let mut cells = vec![None; Cube16::VOLUME];
                for (i, cell) in cells.iter_mut().enumerate() {
                    let at = place(i);
                    // One cell stands for all that share the value.
                    if (at.x | at.y | at.z) & coarse != 0 {
                        continue;
                    }
                    let value = now.get_raw_local(schema, index, at);
                    if value != terrain.get_raw_local(schema, index, at) {
                        *cell = Some(value);
                    }
                }
                out.write(*at, index, &mut cells);
            }
        }
        out.changes
    }
}

impl Voxels {
    /// What was changed since the terrain was made, loaded or not.
    pub fn changes(&self) -> VoxelChanges {
        self.snapshot(|_| true).changes()
    }

    /// The chunks that were ever changed and that `wanted` says yes to.
    pub fn snapshot(&self, wanted: impl Fn(IVec3) -> bool) -> VoxelSnapshot {
        let volume = self.volume();
        let edited = volume.edited_chunks().into_iter().filter(|c| wanted(*c));
        VoxelSnapshot {
            schema: volume.schema().clone(),
            source: volume.source().cloned(),
            blocks: self.blocks().clone(),
            block: self.channels().block.index(),
            chunks: edited
                .filter_map(|at| Some((at, volume.chunk(at)?.clone())))
                .collect(),
        }
    }

    /// What it takes to make a chunk like it is now out of how it was
    /// `before`; without that, all that is in it. Nothing if it isn't loaded
    /// and nobody ever changed it.
    pub fn difference(&self, chunk: IVec3, before: Option<&Chunk<Cube16>>) -> VoxelChanges {
        let schema = self.volume().schema().clone();
        let mut out = Writer::new(&schema, self.blocks(), self.channels().block.index());
        let Some(now) = self.volume().chunk(chunk) else {
            return out.changes;
        };
        for (index, def) in schema.channels().iter().enumerate() {
            if def.derived {
                continue;
            }
            let coarse = (1u32 << def.shift) - 1;
            let cell = |i| {
                let at = place(i);
                let value = now.get_raw_local(&schema, index, at);
                let was = before.map(|b| b.get_raw_local(&schema, index, at));
                // One cell stands for all that share the value.
                let counts = (at.x | at.y | at.z) & coarse == 0 && was != Some(value);
                counts.then_some(value)
            };
            let mut cells: Vec<_> = (0..Cube16::VOLUME).map(cell).collect();
            out.write(chunk, index, &mut cells);
        }
        out.changes
    }

    /// What puts `seen` back, given what changed in order.
    pub(super) fn undo_of(&self, seen: &[Change]) -> VoxelChanges {
        let schema = self.volume().schema().clone();
        let mut out = Writer::new(&schema, self.blocks(), self.channels().block.index());
        let edge = IVec3::splat(Cube16::EDGE as i32);
        let mut chunks: BTreeMap<([i32; 3], u16), Vec<Option<u32>>> = BTreeMap::new();
        for change in seen {
            let chunk = change.voxel.div_euclid(edge);
            let cells = chunks
                .entry((chunk.to_array(), change.channel))
                .or_insert_with(|| vec![None; Cube16::VOLUME]);
            let coarse = (1i32 << schema.channels()[usize::from(change.channel)].shift) - 1;
            let at = (change.voxel - chunk * edge) & !IVec3::splat(coarse);
            // It was changed more than once: the first is how it was.
            cells[(at.x + (at.z + at.y * edge.x) * edge.x) as usize].get_or_insert(change.old);
        }
        for ((chunk, channel), mut cells) in chunks {
            out.write(IVec3::from(chunk), usize::from(channel), &mut cells);
        }
        out.changes
    }

    /// Makes changes from another run. The rest of the world is left as it
    /// is. Nothing changes if there is a mistake in them.
    pub fn apply_changes(&mut self, changes: &VoxelChanges) -> Result<(), String> {
        let mut palette = Vec::with_capacity(changes.palette.len());
        for name in &changes.palette {
            let number = self.blocks().find(name);
            palette.push(number.ok_or_else(|| format!("there is no block called \"{name}\""))?);
        }
        let mut batch = EditBatch::new();
        let schema = self.volume().schema().clone();
        for (name, list) in &changes.channels {
            let channel = schema
                .channels()
                .iter()
                .position(|c| c.name == *name && !c.derived)
                .ok_or_else(|| format!("the world keeps nothing called \"{name}\""))?;
            let is_block = channel == self.channels().block.index();
            let highest = if channel == self.channels().orientation.index() {
                Orientation::COUNT as u32 - 1
            } else {
                highest(&schema.channels()[channel])
            };
            for b in list {
                let wrong =
                    || format!("{name}: {b:?} is not a box of up to {MAX_FILL} cells and a value");
                let (min, max) = corners(b).ok_or_else(wrong)?;
                let value = if is_block {
                    let number = usize::try_from(b[6]).ok().and_then(|i| palette.get(i));
                    u32::from(*number.ok_or_else(wrong)?)
                } else {
                    let value = u32::try_from(b[6]).ok().filter(|v| *v <= highest);
                    value.ok_or_else(wrong)?
                };
                batch.ops.push(EditOp::Fill {
                    channel: channel as u16,
                    min,
                    max,
                    value,
                });
            }
        }
        self.edit(&batch);
        Ok(())
    }

    /// One of the game's own channels, by its name in the schema.
    pub fn channel<T: quasar_voxel::Value>(&self, name: &str) -> Option<ChannelId<T>> {
        self.volume().schema().find(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_the_same_however_they_are_cut() {
        let at = IVec3::new;
        let mut whole = VoxelChanges::default();
        whole.add_blocks(at(0, -2, 0), at(3, -2, 1), "stone");
        whole.add_values("orientation", at(1, 0, 0), at(1, 0, 0), 4);
        let mut parts = VoxelChanges::default();
        parts.add_blocks(at(0, -2, 0), at(3, -2, 1), "dirt");
        parts.add_blocks(at(2, -2, 0), at(3, -2, 1), "stone");
        assert!(!whole.is_same(&parts));
        parts.add_blocks(at(1, -2, 1), at(0, -2, 0), "stone");
        parts.add_values("orientation", at(1, 0, 0), at(1, 0, 0), 4);
        assert!(whole.is_same(&parts) && whole != parts);
        assert_eq!(VoxelChanges::from_json(&whole.to_json()), Ok(whole.clone()));
        let all: Vec<_> = whole.blocks().collect();
        assert_eq!(all, [(at(0, -2, 0), at(3, -2, 1), "stone")]);
    }

    #[test]
    fn bytes_say_the_same_as_the_text() {
        let mut changes = VoxelChanges::default();
        assert_eq!(
            VoxelChanges::from_bytes(&changes.to_bytes()),
            Ok(changes.clone())
        );
        changes.palette = vec!["stone".into(), "\"wood\"".into()];
        let far = [i64::MIN, 0, i64::MAX, i64::MAX, -1, i64::MIN, -1];
        let boxes = vec![
            [0, 0, 0, 0, 0, 0, 0],
            [1, 0, 0, 1, 0, 0, 14],
            [2, 0, 0, 5, 0, 0, 15],
            [9, 0, 0, 9, 0, 3, 1],
            [-300, 0, 1, -300, 7, 1, 70_000],
            far,
            [0, -64, 15, 15, -49, 15, 3],
        ];
        changes.channels.insert("block".into(), boxes);
        let light = vec![[5, 5, 5, 5, 5, 5, 4]];
        changes.channels.insert("orientation".into(), light);
        let bytes = changes.to_bytes();
        assert_eq!(VoxelChanges::from_bytes(&bytes), Ok(changes));
        for end in 0..bytes.len() {
            assert!(VoxelChanges::from_bytes(&bytes[..end]).is_err(), "{end}");
        }
        assert!(
            VoxelChanges::from_bytes(b"{}")
                .unwrap_err()
                .contains("format")
        );
    }

    /// A chunk full of single blocks of many kinds, the most there can be.
    #[test]
    fn single_blocks_take_two_bytes() {
        let mut changes = VoxelChanges::default();
        for i in 0..4096 {
            let at = place(i).as_ivec3();
            changes.add_blocks(at, at, &format!("block {}", i * 7 % 40));
        }
        let (bytes, text) = (changes.to_bytes().len(), changes.to_json().len());
        assert!(
            bytes < 4096 * 2 + 1500 && bytes * 10 < text,
            "{bytes} {text}"
        );
    }

    #[test]
    fn boxes_cover_each_change_once() {
        let value = |i: usize| match i % 7919 % 37 {
            0..=20 => Some(1),
            21..=30 => Some((i / 256) as u32),
            _ => None,
        };
        let cells: Vec<_> = (0..4096).map(value).collect();
        let mut left = cells.clone();
        let mut back = vec![None; 4096];
        boxes(&mut left, |a, b, v| {
            for y in a[1]..=b[1] {
                for z in a[2]..=b[2] {
                    for x in a[0]..=b[0] {
                        let cell = &mut back[x + z * 16 + y * 256];
                        assert_eq!(*cell, None, "twice");
                        *cell = Some(v);
                    }
                }
            }
        });
        assert_eq!(back, cells);
        let mut whole = vec![Some(3); 4096];
        let mut count = 0;
        boxes(&mut whole, |a, b, _| {
            assert_eq!((a, b), ([0; 3], [15; 3]));
            count += 1;
        });
        assert_eq!(count, 1);
    }
}
