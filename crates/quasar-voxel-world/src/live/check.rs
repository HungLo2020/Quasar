//! Two versions of a part of a world side by side.
use super::{BlockSet, EDGE, Fall, MeshInput, VoxelLight, VoxelMesher, VoxelSetup};
use crate::light::LightKind;
use quasar_math::{IVec3, UVec3};
use quasar_voxel::{ChannelId, Chunk, Cube16, Face, Schema, VoxelSource};
use quasar_voxel_mesh::MeshBuffers;
use std::fmt::{self, Debug};
use std::sync::{Arc, Mutex};

/// Something that a part did in another way than the one it is checked
/// against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mismatch {
    /// Where and what: `block of the cell (3, 17, -2)`.
    pub what: String,
    pub expected: String,
    pub found: String,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            what,
            expected,
            found,
        } = self;
        write!(f, "{what} is {found}, should be {expected}")
    }
}

/// What was different so far, from [`VoxelSetup::check_source`] and the
/// others. Clones share it.
#[derive(Clone, Debug, Default)]
pub struct Mismatches(Arc<Mutex<Vec<Mismatch>>>);

impl Mismatches {
    /// How many are kept. After the first ones the rest says little.
    const MOST: usize = 100;

    pub fn is_empty(&self) -> bool {
        self.0.lock().expect("no panics here").is_empty()
    }

    /// Those so far, up to a hundred.
    pub fn all(&self) -> Vec<Mismatch> {
        self.0.lock().expect("no panics here").clone()
    }

    /// Those so far, which are forgotten.
    pub fn take(&self) -> Vec<Mismatch> {
        std::mem::take(&mut *self.0.lock().expect("no panics here"))
    }

    fn add(&self, what: String, expected: String, found: String) {
        let mut all = self.0.lock().expect("no panics here");
        if all.len() < Self::MOST {
            all.push(Mismatch {
                what,
                expected,
                found,
            });
        }
    }

    fn compare<T: PartialEq + Debug>(&self, what: impl FnOnce() -> String, was: T, is: T) {
        if was != is {
            self.add(what(), format!("{was:?}"), format!("{is:?}"));
        }
    }
}

impl VoxelSetup {
    /// Also makes every chunk with `reference` and notes the first cell of
    /// each channel that differs. The world gets what its own source makes.
    /// Both write the numbers of this setup's [`blocks`](Self::blocks).
    pub fn check_source(
        mut self,
        reference: impl VoxelSource<Cube16> + 'static,
        found: &Mismatches,
    ) -> Self {
        self.source = Some(Arc::new(CheckedSource {
            source: self.source.take(),
            reference,
            blocks: self.blocks.clone(),
            block: self.channels.block.index(),
            found: found.clone(),
        }));
        self
    }

    /// Asks `reference` too for the light rules of each block, and notes
    /// where it says something else.
    pub fn check_light(mut self, reference: impl VoxelLight + 'static, found: &Mismatches) -> Self {
        self.light = Arc::new(CheckedLight {
            light: self.light,
            reference,
            blocks: self.blocks.clone(),
            found: found.clone(),
        });
        self
    }

    /// Also makes the geometry of every chunk with `reference`, and notes
    /// the first corner or face that differs. Both have to make them in the
    /// same order.
    pub fn check_mesher(
        mut self,
        reference: impl VoxelMesher + 'static,
        found: &Mismatches,
    ) -> Self {
        self.mesher = Arc::new(CheckedMesher {
            own: self.mesher.extra_channels().len(),
            mesher: self.mesher,
            reference,
            found: found.clone(),
        });
        self
    }
}

struct CheckedSource<R> {
    source: Option<Arc<dyn VoxelSource<Cube16>>>,
    reference: R,
    blocks: Arc<BlockSet>,
    block: usize,
    found: Mismatches,
}

impl<R: VoxelSource<Cube16>> VoxelSource<Cube16> for CheckedSource<R> {
    fn generate(&self, schema: &Schema, coord: IVec3, lod: u32, chunk: &mut Chunk<Cube16>) {
        let mut expected = chunk.clone();
        self.reference.generate(schema, coord, lod, &mut expected);
        if let Some(source) = &self.source {
            source.generate(schema, coord, lod, chunk);
        }
        for (index, channel) in schema.channels().iter().enumerate() {
            let n = EDGE as u32;
            let cells = (0..n * n * n).map(|i| UVec3::new(i % n, i / (n * n), i / n % n));
            let value = |chunk: &Chunk<Cube16>, at| chunk.get_raw_local(schema, index, at);
            let mut wrong = cells.filter(|at| value(&expected, *at) != value(chunk, *at));
            let Some(at) = wrong.next() else { continue };
            let more = match wrong.count() {
                0 => String::new(),
                n => format!(" (and {n} more in its chunk)"),
            };
            let cell = coord * EDGE + at.as_ivec3();
            let name = |value: u32| match index == self.block {
                true => self.blocks.name(value as u16).to_owned(),
                false => value.to_string(),
            };
            self.found.add(
                format!("{} of the cell {cell}{more}", channel.name),
                name(value(&expected, at)),
                name(value(chunk, at)),
            );
        }
    }
}

struct CheckedLight<R> {
    light: Arc<dyn VoxelLight>,
    reference: R,
    blocks: Arc<BlockSet>,
    found: Mismatches,
}

impl<R: VoxelLight> VoxelLight for CheckedLight<R> {
    fn cost(&self, block: u16, light: LightKind, fall: Fall) -> Option<u8> {
        let cost = self.light.cost(block, light, fall);
        let what = || {
            let way = match (light, fall) {
                (LightKind::Block(_), _) => "block light",
                (LightKind::Sky, Fall::No) => "sky light from the side",
                (LightKind::Sky, Fall::Dimmed) => "dimmed sky light from above",
                (LightKind::Sky, Fall::Full) => "full sky light from above",
            };
            format!("what {way} loses in {}", self.blocks.name(block))
        };
        let expected = self.reference.cost(block, light, fall);
        self.found.compare(what, expected, cost);
        cost
    }

    fn emission(&self, block: u16, channel: usize) -> u8 {
        let level = self.light.emission(block, channel);
        let what = || format!("the light {} gives off", self.blocks.name(block));
        let expected = self.reference.emission(block, channel);
        self.found.compare(what, expected, level);
        level
    }

    fn blocks_face(&self, block: u16, face: Face) -> bool {
        let shut = self.light.blocks_face(block, face);
        let what = || {
            let name = self.blocks.name(block);
            format!("whether the {face:?} side of {name} stops light")
        };
        let expected = self.reference.blocks_face(block, face);
        self.found.compare(what, expected, shut);
        shut
    }
}

struct CheckedMesher<R> {
    mesher: Arc<dyn VoxelMesher>,
    /// How many extra channels it has. Those of the reference follow.
    own: usize,
    reference: R,
    found: Mismatches,
}

impl<R: VoxelMesher> VoxelMesher for CheckedMesher<R> {
    fn mesh(&self, blocks: &BlockSet, input: &MeshInput, out: &mut MeshBuffers) {
        let [own, other] = [&input.extra[..self.own], &input.extra[self.own..]].map(|extra| {
            let extra = extra.to_vec();
            MeshInput {
                extra,
                ..input.clone()
            }
        });
        let mut expected = MeshBuffers::new();
        self.reference.mesh(blocks, &other, &mut expected);
        let mut made = MeshBuffers::new();
        self.mesher.mesh(blocks, &own, &mut made);
        // The order of the layers says nothing.
        let mut layers: Vec<_> = expected.layers.iter().map(|(l, _)| *l).collect();
        layers.extend(made.layers.iter().map(|(l, _)| *l));
        layers.sort_unstable();
        layers.dedup();
        for layer in layers {
            let (was, is) = (expected.layer_mut(layer).clone(), made.layer_mut(layer));
            let of = |what: &str, i: usize| {
                format!(
                    "{what} {i} of the {layer:?} geometry of chunk {}",
                    input.chunk
                )
            };
            if let Some((i, was, is)) = first(&was.quads, &is.quads) {
                self.found.add(of("quad", i), was, is);
            } else if let Some((i, was, is)) = first(&was.vertices, &is.vertices) {
                self.found.add(of("corner", i), was, is);
            } else if let Some((i, was, is)) = first(&was.indices, &is.indices) {
                self.found.add(of("index", i), was, is);
            }
        }
        for (layer, buffers) in made.layers {
            let to = out.layer_mut(layer);
            let before = to.vertices.len() as u32;
            to.quads.extend(buffers.quads);
            to.vertices.extend(buffers.vertices);
            to.indices
                .extend(buffers.indices.iter().map(|i| i + before));
        }
    }

    fn extra_channels(&self) -> Vec<ChannelId<u8>> {
        let mut all = self.mesher.extra_channels();
        all.extend(self.reference.extra_channels());
        all
    }
}

/// Where two lists first differ, and what is there.
fn first<T: PartialEq + Debug>(was: &[T], is: &[T]) -> Option<(usize, String, String)> {
    let i = (0..was.len().max(is.len())).find(|i| was.get(*i) != is.get(*i))?;
    let text = |v: Option<&T>| v.map_or("missing".into(), |v| format!("{v:?}"));
    Some((i, text(was.get(i)), text(is.get(i))))
}
