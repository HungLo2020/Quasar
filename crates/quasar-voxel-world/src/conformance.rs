//! Conformance kit: checks that a section policy and light engine behave
//! like Minecraft's.
//!
//! [`sections`] checks storage: bits per entry at every palette threshold,
//! words per section, first-use palette order, non-spanning packing, the
//! `y`, `z`, `x` cell index and nibble light layout. [`light`] builds a
//! three-by-three-column world, lights it in two batches, applies a script
//! of edits, and after every step compares the engine with an independent
//! reference implementation of Minecraft's light rules over every loaded
//! cell, plus spot values a player can observe in the game (a torch's
//! falloff, sky under an overhang, sky under a leaf canopy).
//!
//! The kit returns a [`Report`]; ports call it from their own tests with
//! their block ids so the check runs against their registry.

use crate::light::{Height, LightEngine, LightProperties};
use crate::policy::{SectionChannels, SectionPolicy};
use quasar_math::IVec3;
use quasar_voxel::{Chunk, ChunkLayout, Cube16, Storage, Volume};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;

/// One check's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

/// A suite's results.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub suite: String,
    pub checks: Vec<Check>,
}

impl Report {
    fn new(suite: &str) -> Self {
        Self {
            suite: suite.to_owned(),
            checks: Vec::new(),
        }
    }

    fn check(&mut self, name: impl Into<String>, passed: bool, detail: impl Into<String>) {
        self.checks.push(Check {
            name: name.into(),
            passed,
            detail: detail.into(),
        });
    }

    fn expect<T: PartialEq + fmt::Debug>(&mut self, name: impl Into<String>, got: T, want: T) {
        let passed = got == want;
        self.check(name, passed, format!("got {got:?}, want {want:?}"));
    }

    pub fn passed(&self) -> bool {
        self.checks.iter().all(|c| c.passed)
    }

    pub fn failures(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|c| !c.passed)
    }

    /// Panics with every failure if any check failed.
    pub fn assert_passed(&self) {
        assert!(self.passed(), "{self}");
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let failed = self.failures().count();
        writeln!(
            f,
            "{}: {} checks, {} failed",
            self.suite,
            self.checks.len(),
            failed
        )?;
        for c in self.failures() {
            writeln!(f, "  FAIL {}: {}", c.name, c.detail)?;
        }
        Ok(())
    }
}

/// Section storage conformance for `policy`, whose global ids are
/// `registry_states` wide.
pub fn sections(policy: &SectionPolicy, registry_states: u32) -> Report {
    let mut report = Report::new("sections");
    let (schema, ch) = policy.schema();
    let global = (u32::BITS - registry_states.max(2).saturating_sub(1).leading_zeros()) as u8;

    let cases: [(usize, u8); 14] = [
        (1, 0),
        (2, 4),
        (16, 4),
        (17, 5),
        (32, 5),
        (33, 6),
        (64, 6),
        (65, 7),
        (128, 7),
        (129, 8),
        (256, 8),
        (257, global),
        (1000, global),
        (4096, global),
    ];
    for (distinct, bits) in cases {
        if distinct as u32 > registry_states {
            continue;
        }
        // Ids spread over the registry, used in reverse so first-use order
        // differs from id order.
        let ids: Vec<u32> = (0..distinct as u32)
            .map(|i| (i * 7919) % registry_states)
            .collect();
        let values: Vec<u32> = (0..4096)
            .map(|i| ids[distinct - 1 - (i % distinct)])
            .collect();
        let mut first_use = Vec::new();
        for v in &values {
            if !first_use.contains(v) {
                first_use.push(*v);
            }
        }
        for (how, compact) in [("grown", false), ("compacted", true)] {
            let mut chunk = Chunk::<Cube16>::new(&schema);
            chunk.write_all(&schema, ch.block, &values);
            if compact {
                chunk.compact(&schema);
            }
            let name = |what: &str| format!("{distinct} states {how}: {what}");
            report.expect(name("bits per entry"), policy.bits_for(distinct), bits);
            match chunk.storage(ch.block) {
                Storage::Uniform(v) => {
                    report.expect(name("single value"), (distinct, *v), (1, values[0]));
                }
                Storage::Paletted(p) => {
                    let packed = p.packed();
                    report.expect(name("stored bits"), packed.bits(), bits);
                    report.expect(
                        name("words per section"),
                        packed.words().len(),
                        policy.words_for(bits),
                    );
                    report.expect(
                        name("direct ids"),
                        p.is_direct(),
                        policy.is_direct(distinct),
                    );
                    if !p.is_direct() {
                        report.expect(name("first-use palette order"), p.palette(), &first_use[..]);
                    }
                    // Non-spanning: entry i lives in word i / per at
                    // (i % per) * bits; unused high bits are zero.
                    let per = 64 / bits as usize;
                    let mask = (1u64 << bits) - 1;
                    let mut packing_ok = true;
                    for (i, v) in values.iter().enumerate() {
                        let raw = (packed.words()[i / per] >> ((i % per) * bits as usize)) & mask;
                        let want = if p.is_direct() {
                            u64::from(*v)
                        } else {
                            first_use.iter().position(|f| f == v).unwrap() as u64
                        };
                        packing_ok &= raw == want;
                    }
                    let used = per * bits as usize;
                    if used < 64 {
                        packing_ok &= packed.words().iter().all(|w| w >> used == 0);
                    }
                    report.check(name("non-spanning packing"), packing_ok, "entry bits");
                }
                other => report.check(name("storage"), false, format!("{other:?}")),
            }
        }
    }

    // Cell index: y, then z, then x (index = y << 8 | z << 4 | x).
    let mut chunk = Chunk::<Cube16>::new(&schema);
    chunk.set(&schema, ch.block, quasar_math::UVec3::new(1, 2, 3), 5u32);
    report.expect(
        "cell index order",
        chunk.get_index(ch.block, (2 << 8) | (3 << 4) | 1),
        5,
    );

    // Light: nibble arrays of 2,048 bytes, even index in the low nibble.
    if policy.nibble_light {
        chunk.set_index(&schema, ch.block_light, 0, 3u8);
        chunk.set_index(&schema, ch.block_light, 1, 12u8);
        match chunk.storage(ch.block_light) {
            Storage::Nibble(bytes) => {
                report.expect("light bytes", bytes.len(), 2048);
                report.expect("light nibble order", bytes[0], 0xc3);
            }
            other => report.check("light storage", false, format!("{other:?}")),
        }
    }
    report
}

/// Block ids from the port's registry for the light suite, with the
/// Minecraft properties they must have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightBlocks {
    /// Light block 0, no emission.
    pub air: u32,
    /// Light block 15.
    pub stone: u32,
    /// Light block 0, a solid block that lets light through.
    pub glass: u32,
    /// Light block 1 (leaves, water).
    pub leaves: u32,
    /// Light block 0, emission 14.
    pub torch: u32,
    /// Light block 15, emission 15.
    pub glowstone: u32,
}

const MIN: i32 = -16;
const MAX: i32 = 32; // exclusive, for x and z
const HEIGHT: Height = Height {
    min_y: 0,
    max_y: 32,
};

fn index(p: IVec3) -> usize {
    let w = (MAX - MIN) as usize;
    ((p.y as usize) * w + (p.z - MIN) as usize) * w + (p.x - MIN) as usize
}

fn region() -> impl Iterator<Item = IVec3> {
    (HEIGHT.min_y..HEIGHT.max_y)
        .flat_map(|y| (MIN..MAX).flat_map(move |z| (MIN..MAX).map(move |x| IVec3::new(x, y, z))))
}

fn inside(p: IVec3) -> bool {
    (MIN..MAX).contains(&p.x) && (MIN..MAX).contains(&p.z) && HEIGHT.contains(p.y)
}

const DIRS: [IVec3; 6] = [
    IVec3::new(-1, 0, 0),
    IVec3::new(1, 0, 0),
    IVec3::new(0, -1, 0),
    IVec3::new(0, 1, 0),
    IVec3::new(0, 0, -1),
    IVec3::new(0, 0, 1),
];

/// Independent reference: Dijkstra from every source over the region with
/// Minecraft's costs.
fn reference<P: LightProperties>(blocks: &[u32], props: &P, sky: bool) -> Vec<u8> {
    let mut level = vec![0u8; blocks.len()];
    let mut heap = BinaryHeap::new();
    let cost = |at: IVec3, down: bool, from: u8| -> Option<u8> {
        let lb = props.light_block(blocks[index(at)]);
        if lb >= 15 {
            None
        } else if sky && down && from == 15 && lb == 0 {
            Some(0)
        } else {
            Some(lb.max(1))
        }
    };
    for p in region() {
        let source = if sky {
            if p.y == HEIGHT.max_y - 1 {
                // Entering from above the world at full sky.
                cost(p, true, 15).map_or(0, |c| 15 - c)
            } else {
                0
            }
        } else {
            props.emission(blocks[index(p)]).min(15)
        };
        if source > 0 {
            level[index(p)] = source;
            heap.push((source, Reverse(index(p)), p.to_array()));
        }
    }
    while let Some((l, _, p)) = heap.pop() {
        let p = IVec3::from_array(p);
        if level[index(p)] != l {
            continue;
        }
        for d in DIRS {
            let n = p + d;
            if !inside(n) {
                continue;
            }
            let Some(c) = cost(n, d.y < 0, l) else {
                continue;
            };
            let next = l.saturating_sub(c);
            if next > level[index(n)] {
                level[index(n)] = next;
                heap.push((next, Reverse(index(n)), n.to_array()));
            }
        }
    }
    level
}

struct LightWorld<'a, P> {
    volume: Volume<Cube16>,
    ch: SectionChannels,
    engine: LightEngine,
    props: &'a P,
}

impl<P: LightProperties> LightWorld<'_, P> {
    fn blocks(&self) -> Vec<u32> {
        region()
            .map(|p| self.volume.get(self.ch.block, p))
            .collect()
    }

    fn compare(&self, report: &mut Report, step: &str) {
        let blocks = self.blocks();
        for (sky, channel) in [(false, self.ch.block_light), (true, self.ch.sky_light)] {
            let want = reference(&blocks, self.props, sky);
            let mut first = None;
            let mut wrong = 0;
            for p in region() {
                let got = self.volume.get(channel, p);
                if got != want[index(p)] {
                    wrong += 1;
                    first.get_or_insert((p, got, want[index(p)]));
                }
            }
            let kind = if sky { "sky" } else { "block" };
            report.check(
                format!("{step}: {kind} light matches the reference"),
                wrong == 0,
                format!("{wrong} cells differ; first {first:?} (cell, got, want)"),
            );
        }
    }

    fn sky(&self, x: i32, y: i32, z: i32) -> u8 {
        self.volume.get(self.ch.sky_light, IVec3::new(x, y, z))
    }

    fn block(&self, x: i32, y: i32, z: i32) -> u8 {
        self.volume.get(self.ch.block_light, IVec3::new(x, y, z))
    }

    fn edit(&mut self, at: IVec3, block: u32) {
        self.volume.set(self.ch.block, at, block);
        self.engine
            .on_edit(&mut self.volume, &self.ch, self.props, &[at]);
    }
}

/// Light conformance for the port's light properties and block ids.
pub fn light<P: LightProperties>(policy: &SectionPolicy, props: &P, ids: LightBlocks) -> Report {
    let mut report = Report::new("light");
    for (name, id, lb, emit) in [
        ("air", ids.air, 0, 0),
        ("stone", ids.stone, 15, 0),
        ("glass", ids.glass, 0, 0),
        ("leaves", ids.leaves, 1, 0),
        ("torch", ids.torch, 0, 14),
        ("glowstone", ids.glowstone, 15, 15),
    ] {
        report.expect(
            format!("{name} properties (light block, emission)"),
            (props.light_block(id), props.emission(id)),
            (lb, emit),
        );
    }

    let (schema, ch) = policy.schema();
    let mut world = LightWorld {
        volume: Volume::<Cube16>::new(schema),
        ch,
        engine: LightEngine::new(HEIGHT, true),
        props,
    };
    let chunks: Vec<IVec3> = (-1..=1)
        .flat_map(|x| (-1..=1).flat_map(move |z| (0..=1).map(move |y| IVec3::new(x, y, z))))
        .collect();
    for &c in &chunks {
        world
            .volume
            .insert_chunk(c, Chunk::new(world.volume.schema()));
    }
    // Terrain: a stone floor, a stone roof over x 0..=7, a leaf canopy over
    // x 16..=31, a glass pillar, a torch and a glowstone block.
    for p in region() {
        let block = if p.y < 4 || (p.y == 10 && (0..=7).contains(&p.x)) {
            ids.stone
        } else if p.y == 20 && p.x >= 16 {
            ids.leaves
        } else if p.x == -12 && p.z == 12 && (4..12).contains(&p.y) {
            ids.glass
        } else {
            ids.air
        };
        if block != ids.air {
            world.volume.set(ch.block, p, block);
        }
    }
    world.volume.set(ch.block, IVec3::new(-8, 4, -8), ids.torch);
    world
        .volume
        .set(ch.block, IVec3::new(-12, 12, 20), ids.glowstone);
    // Light the west half first, then the rest: light must flow across.
    let (west, east): (Vec<IVec3>, Vec<IVec3>) = chunks.iter().partition(|c| c.x < 0);
    world
        .engine
        .light_chunks(&mut world.volume, &ch, props, &west);
    world
        .engine
        .light_chunks(&mut world.volume, &ch, props, &east);
    world.compare(&mut report, "initial");
    report.expect("open sky", world.sky(-8, 15, 0), 15);
    report.expect("sky down a glass pillar", world.sky(-12, 5, 12), 15);
    report.expect("sky under an overhang edge", world.sky(0, 6, 0), 14);
    report.expect("sky under an overhang middle", world.sky(3, 6, 0), 11);
    report.expect("sky in a leaf", world.sky(24, 20, 0), 14);
    report.expect("sky under a canopy", world.sky(24, 19, 0), 13);
    report.expect("sky deep under a canopy", world.sky(24, 15, 0), 9);
    report.expect("torch", world.block(-8, 4, -8), 14);
    report.expect("torch at 5 blocks", world.block(-8, 4, -3), 9);
    report.expect("torch diagonal", world.block(-5, 6, -8), 9);
    report.expect("glowstone", world.block(-12, 12, 20), 15);
    report.expect("next to glowstone", world.block(-12, 13, 20), 14);

    let roof = IVec3::new(-8, 25, 0);
    world.edit(roof, ids.stone);
    world.compare(&mut report, "block placed in the sky");
    report.expect("sky under a placed block", world.sky(-8, 24, 0), 14);
    world.edit(roof, ids.air);
    world.compare(&mut report, "block removed from the sky");
    report.expect("sky restored", world.sky(-8, 24, 0), 15);

    let torch = IVec3::new(-8, 4, -8);
    world.edit(torch, ids.air);
    world.compare(&mut report, "torch removed");
    report.expect("dark after the torch goes", world.block(-8, 4, -3), 0);
    world.edit(torch, ids.torch);
    world.edit(IVec3::new(-8, 4, -7), ids.stone);
    world.compare(&mut report, "torch behind a wall");
    report.expect("light around a wall", world.block(-8, 4, -6), 10);

    // Opening the roof floods the space under it.
    for x in 0..=7 {
        world.edit(IVec3::new(x, 10, 0), ids.air);
    }
    world.compare(&mut report, "roof opened");
    report.expect("sky through the opening", world.sky(3, 6, 0), 15);
    report
}

/// Every loaded cell's light, for hashing in reproducibility tests.
pub fn light_bytes<L: ChunkLayout>(volume: &Volume<L>, ch: &SectionChannels) -> Vec<u8> {
    let mut out = Vec::new();
    let mut coords = volume.chunk_coords();
    coords.sort_by_key(|c| (c.x, c.y, c.z));
    for c in coords {
        let origin = L::origin(c);
        for i in 0..L::VOLUME {
            let p = origin + L::local(i).as_ivec3();
            out.push(volume.get(ch.block_light, p) | (volume.get(ch.sky_light, p) << 4));
        }
    }
    out
}
