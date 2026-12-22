//! What was changed in a world, as a readable file.
use super::Voxels;
use quasar_math::IVec3;
use quasar_voxel::{ChannelId, ChunkLayout, Cube16, EditBatch, EditOp};
use serde::Deserialize;
use std::collections::BTreeMap;

/// The file format version this module writes.
const FORMAT: u32 = 1;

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
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoxelChanges {
    format: u32,
    palette: Vec<String>,
    channels: BTreeMap<String, Vec<Filled>>,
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

    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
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

impl Voxels {
    /// What was changed since the terrain was made, loaded or not.
    pub fn changes(&self) -> VoxelChanges {
        let mut out = VoxelChanges {
            format: FORMAT,
            ..VoxelChanges::default()
        };
        let mut numbers: BTreeMap<u32, i64> = BTreeMap::new();
        let schema = self.volume().schema().clone();
        for chunk in self.volume().edited_chunks() {
            let Some(now) = self.volume().chunk(chunk) else {
                continue;
            };
            let terrain = self.volume().generate(chunk, 0);
            let corner = chunk * Cube16::EDGE as i32;
            for (index, def) in schema.channels().iter().enumerate() {
                if def.derived {
                    continue;
                }
                let coarse = (1usize << def.shift) - 1;
                let mut cells = vec![None; Cube16::VOLUME];
                for (i, cell) in cells.iter_mut().enumerate() {
                    let n = Cube16::EDGE;
                    let (x, y, z) = (i % n, i / (n * n), i / n % n);
                    // One cell stands for all that share the value.
                    if (x | y | z) & coarse != 0 {
                        continue;
                    }
                    let at = quasar_math::UVec3::new(x as u32, y as u32, z as u32);
                    let value = now.get_raw_local(&schema, index, at);
                    if value != terrain.get_raw_local(&schema, index, at) {
                        *cell = Some(value);
                    }
                }
                let is_block = index == self.channels().block.index();
                let mut list = Vec::new();
                boxes(&mut cells, |a, b, value| {
                    let value = if is_block {
                        *numbers.entry(value).or_insert_with(|| {
                            out.palette
                                .push(self.blocks().name(value as u16).to_owned());
                            out.palette.len() as i64 - 1
                        })
                    } else {
                        i64::from(value)
                    };
                    let a = corner + IVec3::from(a.map(|v| v as i32));
                    let b = corner + IVec3::from(b.map(|v| v as i32));
                    let cell = |v: i32| i64::from(v);
                    list.push([
                        cell(a.x),
                        cell(a.y),
                        cell(a.z),
                        cell(b.x),
                        cell(b.y),
                        cell(b.z),
                        value,
                    ]);
                });
                if !list.is_empty() {
                    out.channels
                        .entry(def.name.clone())
                        .or_default()
                        .extend(list);
                }
            }
        }
        out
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
            for b in list {
                let wrong = || format!("{name}: {b:?} is not a box of cells and a value");
                let mut cells = [0i32; 6];
                for (cell, v) in cells.iter_mut().zip(b) {
                    *cell = i32::try_from(*v).map_err(|_| wrong())?;
                }
                let [x0, y0, z0, x1, y1, z1] = cells;
                let (min, max) = (IVec3::new(x0, y0, z0), IVec3::new(x1, y1, z1));
                if min.cmpgt(max).any() {
                    return Err(wrong());
                }
                let value = if is_block {
                    let number = usize::try_from(b[6]).ok().and_then(|i| palette.get(i));
                    u32::from(*number.ok_or_else(wrong)?)
                } else {
                    u32::try_from(b[6]).map_err(|_| wrong())?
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
