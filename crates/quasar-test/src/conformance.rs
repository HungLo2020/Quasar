//! Conformance kit: checks that a section policy stores what it says and
//! that the light engine follows the game's own light rules.
//!
//! [`sections`] checks storage against the policy: bits per entry at every
//! palette threshold, words per chunk, first-use palette order, the word
//! packing, and the nibble light layout. [`light`] builds a small world of
//! three by three by two chunks, lights it in two batches, applies a script
//! of edits, and after every step compares the engine with an independent,
//! slow reference implementation of the same [`LightConfig`] and
//! [`LightProperties`] over every loaded cell, plus spot values derived from
//! the config (an emitter's falloff, sky under an overhang and under a
//! filtering canopy).
//!
//! The kit returns a [`Report`]; games call it from their own tests with
//! their own block ids and properties.

use quasar_math::IVec3;
use quasar_voxel::{BitPacking, Chunk, ChunkLayout, Cube16, Face, Storage, Volume};
use quasar_voxel_world::light::{
    LightChannels, LightConfig, LightEngine, LightKind, LightProperties,
};
use quasar_voxel_world::policy::SectionPolicy;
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

/// Section storage conformance for `policy` in chunks of layout `L`.
pub fn sections<L: ChunkLayout>(policy: &SectionPolicy) -> Report {
    let mut report = Report::new("sections");
    let (schema, ch) = policy.schema();
    let cells = L::VOLUME;
    let registry = 1usize << policy.palette.direct_bits.min(24);
    let mut cases = vec![1usize, 2, 3];
    for k in 1..=12 {
        cases.extend([1 << k, (1 << k) + 1]);
    }
    cases.sort_unstable();
    cases.dedup();
    for distinct in cases {
        if distinct > cells || distinct > registry {
            continue;
        }
        let bits = policy.bits_for(distinct);
        // Values spread over the id range, used in reverse so first-use
        // order differs from id order.
        let ids: Vec<u32> = (0..distinct as u64)
            .map(|i| ((i * 7919) % registry as u64) as u32)
            .collect();
        let values: Vec<u32> = (0..cells)
            .map(|i| ids[distinct - 1 - (i % distinct)])
            .collect();
        let mut first_use = Vec::new();
        for v in &values {
            if !first_use.contains(v) {
                first_use.push(*v);
            }
        }
        for (how, compact) in [("grown", false), ("compacted", true)] {
            let mut chunk = Chunk::<L>::new(&schema);
            chunk.write_all(&schema, ch.block, &values);
            if compact {
                chunk.compact(&schema);
            }
            let name = |what: &str| format!("{distinct} values {how}: {what}");
            match chunk.storage(ch.block) {
                Storage::Uniform(v) => {
                    report.expect(name("single value"), (distinct, *v), (1, values[0]));
                }
                Storage::Paletted(p) => {
                    let packed = p.packed();
                    report.expect(name("stored bits"), packed.bits(), bits);
                    report.expect(
                        name("words per chunk"),
                        packed.words().len(),
                        policy.words_for(cells, bits),
                    );
                    report.expect(
                        name("direct ids"),
                        p.is_direct(),
                        policy.is_direct(distinct),
                    );
                    if !p.is_direct() {
                        report.expect(name("first-use palette order"), p.palette(), &first_use[..]);
                    }
                    let mask = (1u64 << bits) - 1;
                    let words = packed.words();
                    let read = |i: usize| -> u64 {
                        match policy.palette.packing {
                            BitPacking::NonSpanning => {
                                let per = 64 / bits as usize;
                                (words[i / per] >> ((i % per) * bits as usize)) & mask
                            }
                            BitPacking::Spanning => {
                                let bit = i * bits as usize;
                                let (w, o) = (bit / 64, bit % 64);
                                let mut v = words[w] >> o;
                                if o + bits as usize > 64 {
                                    v |= words[w + 1] << (64 - o);
                                }
                                v & mask
                            }
                        }
                    };
                    let packing_ok = values.iter().enumerate().all(|(i, v)| {
                        let want = if p.is_direct() {
                            u64::from(*v)
                        } else {
                            first_use.iter().position(|f| f == v).unwrap() as u64
                        };
                        read(i) == want
                    });
                    report.check(
                        name("packing"),
                        packing_ok,
                        format!("{:?}", policy.palette.packing),
                    );
                }
                other => report.check(name("storage"), false, format!("{other:?}")),
            }
        }
    }

    // Light: nibbles hold two cells per byte, the even index in the low
    // nibble.
    if policy.nibble_light
        && let Some(&light) = ch.light.block_light.first()
    {
        let mut chunk = Chunk::<L>::new(&schema);
        chunk.set_index(&schema, light, 0, 3u8);
        chunk.set_index(&schema, light, 1, 12u8);
        match chunk.storage(light) {
            Storage::Nibble(bytes) => {
                report.expect("light bytes", bytes.len(), cells / 2);
                report.expect("light nibble order", bytes[0], 0xc3);
            }
            other => report.check("light storage", false, format!("{other:?}")),
        }
    }
    report
}

/// Block ids from the game's registry for the light suite, by role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightBlocks {
    /// Empty space: opacity 0, no emission.
    pub air: u32,
    /// Stops all light.
    pub opaque: u32,
    /// A solid block light passes through unchanged (glass): opacity 0.
    pub clear: u32,
    /// Dims light passing through: opacity between 1 and `max_level - 1`
    /// (leaves, water).
    pub filter: u32,
    /// Emits light and lets it through (a torch).
    pub emitter: u32,
    /// Emits light and stops it (a glowing solid block).
    pub opaque_emitter: u32,
}

const MIN: i32 = -16;
const MAX: i32 = 32; // exclusive, for x and z
const TOP: i32 = 32; // exclusive, y from 0

fn index(p: IVec3) -> usize {
    let w = (MAX - MIN) as usize;
    ((p.y as usize) * w + (p.z - MIN) as usize) * w + (p.x - MIN) as usize
}

fn region() -> impl Iterator<Item = IVec3> {
    (0..TOP)
        .flat_map(|y| (MIN..MAX).flat_map(move |z| (MIN..MAX).map(move |x| IVec3::new(x, y, z))))
}

fn in_region(p: IVec3) -> bool {
    (MIN..MAX).contains(&p.x) && (MIN..MAX).contains(&p.z) && (0..TOP).contains(&p.y)
}

/// Independent reference: Dijkstra from every source over the region with
/// the config's costs.
fn reference<P: LightProperties>(
    blocks: &[u32],
    config: &LightConfig,
    props: &P,
    kind: LightKind,
) -> Vec<u8> {
    let max = config.max_level;
    let inside = |p: IVec3| in_region(p) && config.bounds.is_none_or(|b| b.contains(p));
    let block = |p: IVec3| blocks[index(p)];
    let opacity = |p: IVec3| props.opacity(block(p), kind);
    let face_blocked = |from: Option<IVec3>, to: IVec3, travel: Face| {
        props.has_face_blocking()
            && (from.is_some_and(|f| props.blocks_face(block(f), travel))
                || props.blocks_face(block(to), travel.opposite()))
    };
    let step_cost = |o: u8| (o < max).then(|| o.max(config.step.max(1)));
    let cost = |from: Option<IVec3>, to: IVec3, travel: Face, level: u8| -> Option<u8> {
        if face_blocked(from, to, travel) {
            return None;
        }
        let o = opacity(to);
        if let (LightKind::Sky, Some(sky)) = (kind, config.sky)
            && sky.keeps_full_strength
            && travel == sky.travel(to)
            && level == max
            && o == 0
        {
            return Some(0);
        }
        step_cost(o)
    };
    let mut level = vec![0u8; blocks.len()];
    let mut heap = BinaryHeap::new();
    for p in region() {
        if !inside(p) {
            continue;
        }
        let source = match kind {
            LightKind::Block(c) => props.emission(block(p), c).min(max),
            LightKind::Sky => match config.sky {
                Some(sky) if !inside(p + sky.up.at(p).normal()) => {
                    // Entering from outside at full sky.
                    cost(None, p, sky.travel(p), max).map_or(0, |c| max.saturating_sub(c))
                }
                _ => 0,
            },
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
        for face in Face::ALL {
            let n = p + face.normal();
            if !inside(n) {
                continue;
            }
            let Some(c) = cost(Some(p), n, face, l) else {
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
    ch: LightChannels,
    engine: LightEngine,
    props: &'a P,
}

impl<P: LightProperties> LightWorld<'_, P> {
    fn blocks(&self) -> Vec<u32> {
        region()
            .map(|p| self.volume.get(self.ch.block, p))
            .collect()
    }

    fn kinds(&self) -> Vec<(LightKind, quasar_voxel::ChannelId<u8>)> {
        let mut kinds: Vec<_> = self
            .ch
            .block_light
            .iter()
            .enumerate()
            .map(|(i, &c)| (LightKind::Block(i), c))
            .collect();
        if let Some(sky) = self.ch.sky_light {
            kinds.push((LightKind::Sky, sky));
        }
        kinds
    }

    fn compare(&self, report: &mut Report, step: &str) {
        let blocks = self.blocks();
        for (kind, channel) in self.kinds() {
            let want = reference(&blocks, &self.engine.config, self.props, kind);
            let mut first = None;
            let mut wrong = 0;
            for p in region() {
                let got = self.volume.get(channel, p);
                if got != want[index(p)] {
                    wrong += 1;
                    first.get_or_insert((p, got, want[index(p)]));
                }
            }
            report.check(
                format!("{step}: {kind:?} light matches the reference"),
                wrong == 0,
                format!("{wrong} cells differ; first {first:?} (cell, got, want)"),
            );
        }
    }

    fn sky(&self, x: i32, y: i32, z: i32) -> u8 {
        self.ch
            .sky_light
            .map_or(0, |c| self.volume.get(c, IVec3::new(x, y, z)))
    }

    fn block(&self, x: i32, y: i32, z: i32) -> u8 {
        self.volume.get(self.ch.block_light[0], IVec3::new(x, y, z))
    }

    fn edit(&mut self, at: IVec3, block: u32) {
        self.volume.set(self.ch.block, at, block);
        self.engine
            .on_edit(&mut self.volume, &self.ch, self.props, &[at]);
    }
}

/// Light conformance for the game's light config (from `policy`),
/// properties and block ids.
pub fn light<P: LightProperties>(policy: &SectionPolicy, props: &P, ids: LightBlocks) -> Report {
    let mut report = Report::new("light");
    let config = policy.light;
    let max = config.max_level;
    let step = config.step.max(1);
    let kind = LightKind::Block(0);
    let o = |b: u32| props.opacity(b, kind);
    let e = |b: u32| props.emission(b, 0);
    report.check(
        "air properties",
        o(ids.air) == 0 && e(ids.air) == 0,
        format!("opacity {}, emission {}", o(ids.air), e(ids.air)),
    );
    report.check(
        "opaque properties",
        o(ids.opaque) >= max,
        format!("opacity {}", o(ids.opaque)),
    );
    report.check(
        "clear properties",
        o(ids.clear) == 0,
        format!("opacity {}", o(ids.clear)),
    );
    report.check(
        "filter properties",
        (1..max).contains(&o(ids.filter)),
        format!("opacity {}", o(ids.filter)),
    );
    report.check(
        "emitter properties",
        e(ids.emitter) > 0 && o(ids.emitter) < max,
        format!("opacity {}, emission {}", o(ids.emitter), e(ids.emitter)),
    );
    report.check(
        "opaque emitter properties",
        e(ids.opaque_emitter) > 0 && o(ids.opaque_emitter) >= max,
        format!(
            "opacity {}, emission {}",
            o(ids.opaque_emitter),
            e(ids.opaque_emitter)
        ),
    );

    let (schema, ch) = policy.schema();
    let mut world = LightWorld {
        volume: Volume::<Cube16>::new(schema),
        ch: ch.light.clone(),
        engine: LightEngine::new(config),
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
    // Terrain: an opaque floor, an opaque roof over x 0..=7, a filtering
    // canopy over x 16..=31, a clear pillar, an emitter and an opaque
    // emitter.
    for p in region() {
        let block = if p.y < 4 || (p.y == 10 && (0..=7).contains(&p.x)) {
            ids.opaque
        } else if p.y == 20 && p.x >= 16 {
            ids.filter
        } else if p.x == -12 && p.z == 12 && (4..12).contains(&p.y) {
            ids.clear
        } else {
            ids.air
        };
        if block != ids.air {
            world.volume.set(ch.block, p, block);
        }
    }
    let emitter = IVec3::new(-8, 4, -8);
    world.volume.set(ch.block, emitter, ids.emitter);
    world
        .volume
        .set(ch.block, IVec3::new(-12, 12, 20), ids.opaque_emitter);
    // Light the west half first, then the rest: light must flow across.
    let (west, east): (Vec<IVec3>, Vec<IVec3>) = chunks.iter().partition(|c| c.x < 0);
    let lc = ch.light.clone();
    world
        .engine
        .light_chunks(&mut world.volume, &lc, props, &west);
    world
        .engine
        .light_chunks(&mut world.volume, &lc, props, &east);
    world.compare(&mut report, "initial");

    // Spot values need the cells they read inside the bounds.
    let top = config.bounds.map_or(TOP, |b| b.max.y.min(TOP));
    let spots_inside = config.bounds.is_none_or(|b| {
        b.contains(IVec3::new(MIN, 0, MIN)) && b.contains(IVec3::new(MAX - 1, 0, MAX - 1))
    });
    let less = |level: u8, steps: u8| level.saturating_sub(step.saturating_mul(steps));
    let lit = e(ids.emitter).min(max);
    let glow = e(ids.opaque_emitter).min(max);
    if spots_inside && top >= 14 {
        report.expect("emitter", world.block(-8, 4, -8), lit);
        report.expect("emitter at 5 cells", world.block(-8, 4, -3), less(lit, 5));
        report.expect("emitter diagonal", world.block(-5, 6, -8), less(lit, 5));
        report.expect("opaque emitter", world.block(-12, 12, 20), glow);
        report.expect(
            "next to an opaque emitter",
            world.block(-12, 13, 20),
            less(glow, 1),
        );
    }
    // Sky spot values assume a sky above whose shafts keep full strength.
    let sky_above = spots_inside
        && config
            .sky
            .is_some_and(|s| s.up == quasar_voxel::Up::Y && s.keeps_full_strength)
        && world.ch.sky_light.is_some()
        && top >= 22;
    if sky_above {
        let filter = o(ids.filter).max(step);
        let canopy = max.saturating_sub(filter);
        report.expect("open sky", world.sky(-8, 15, 0), max);
        report.expect("sky down a clear pillar", world.sky(-12, 5, 12), max);
        report.expect(
            "sky under an overhang edge",
            world.sky(0, 6, 0),
            less(max, 1),
        );
        report.expect(
            "sky under an overhang middle",
            world.sky(3, 6, 0),
            less(max, 4),
        );
        report.expect("sky in a filter block", world.sky(24, 20, 0), canopy);
        report.expect("sky under a canopy", world.sky(24, 19, 0), less(canopy, 1));
        report.expect(
            "sky deep under a canopy",
            world.sky(24, 15, 0),
            less(canopy, 5),
        );
    }

    let roof = IVec3::new(-8, top - 7, 0);
    world.edit(roof, ids.opaque);
    world.compare(&mut report, "opaque block placed in the open");
    if sky_above {
        report.expect(
            "sky under a placed block",
            world.sky(-8, top - 8, 0),
            less(max, 1),
        );
    }
    world.edit(roof, ids.air);
    world.compare(&mut report, "opaque block removed");
    if sky_above {
        report.expect("sky restored", world.sky(-8, top - 8, 0), max);
    }

    world.edit(emitter, ids.air);
    world.compare(&mut report, "emitter removed");
    if spots_inside {
        report.expect("dark after the emitter goes", world.block(-8, 4, -3), 0);
    }
    world.edit(emitter, ids.emitter);
    world.edit(IVec3::new(-8, 4, -7), ids.opaque);
    world.compare(&mut report, "emitter behind a wall");
    if spots_inside {
        report.expect("light around a wall", world.block(-8, 4, -6), less(lit, 4));
    }

    // Opening the roof floods the space under it.
    for x in 0..=7 {
        world.edit(IVec3::new(x, 10, 0), ids.air);
    }
    world.compare(&mut report, "roof opened");
    if sky_above {
        report.expect("sky through the opening", world.sky(3, 6, 0), max);
    }
    report
}

/// Every loaded cell's light, channel by channel, for hashing in
/// reproducibility tests.
pub fn light_bytes<L: ChunkLayout>(volume: &Volume<L>, ch: &LightChannels) -> Vec<u8> {
    let mut out = Vec::new();
    let mut coords = volume.chunk_coords();
    coords.sort_by_key(|c| (c.x, c.y, c.z));
    let channels: Vec<_> = ch
        .block_light
        .iter()
        .chain(&ch.sky_light)
        .copied()
        .collect();
    for c in coords {
        let origin = L::origin(c);
        for i in 0..L::VOLUME {
            let p = origin + L::local(i).as_ivec3();
            out.extend(channels.iter().map(|&channel| volume.get(channel, p)));
        }
    }
    out
}
