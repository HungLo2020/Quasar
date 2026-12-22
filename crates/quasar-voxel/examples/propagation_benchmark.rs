//! `Propagator::run_in` against a hand-written incremental flood fill.
//!
//! ```text
//! cargo run --release -p quasar-voxel --example propagation_benchmark [-- --check]
//! ```
//!
//! A game's own light storage (packed 4-bit layers, some left out) beside
//! its paletted blocks, 12 x 6 x 12 chunks of terrain with caves and lamps.
//! The same random edits (walls, lamps, openings) run through three engines
//! over the same storage: a plain two-queue loop written for this storage,
//! `run_in` with one rules type, and `remove_in` followed by `add_in`. The
//! first two must leave identical levels, written in the same order. A second
//! case adds and removes emitters among scattered solid blocks. Prints
//! JSON; with `--check`, exits non-zero when they differ or `run_in` takes
//! more than 1.4x the hand-written loop (median of 15 runs each, in
//! alternating order; it is about 1.0x on a quiet machine).
use quasar_core::Rng;
use quasar_math::IVec3;
use quasar_voxel::{
    ChannelId, ChunkLayout, Cube16, Cursor, Dependency, DirtyOrder, Face, FaceMask, FieldRules,
    LevelField, Propagator, QueueDiscipline, QueueEntry, Schema, StorageKind, Volume,
};
use std::collections::VecDeque;
use std::time::Instant;

const SIZE: IVec3 = IVec3::new(12, 6, 12);
const WALL: u16 = 1;
const LAMP: u16 = 2;
const RUNS: usize = 15;

/// The game's world: blocks and light in its own arrays.
#[derive(Clone)]
struct Field {
    blocks: Volume<Cube16>,
    block: ChannelId<u16>,
    cursor: Cursor,
    /// One packed layer per chunk; `None` where the game stores no light.
    layers: Vec<Option<Box<[u8; 2048]>>>,
    /// The layer and index of the cell last entered.
    near: (usize, usize),
    /// A hash of every write, in order.
    trace: u64,
    writes: usize,
}

impl Field {
    #[inline(always)]
    fn slot(cell: IVec3) -> Option<(usize, usize)> {
        let c = Cube16::chunk_of(cell);
        let inside = c.x as u32 | c.y as u32 | c.z as u32;
        if (inside as i32) < 0 || c.x >= SIZE.x || c.y >= SIZE.y || c.z >= SIZE.z {
            return None;
        }
        let slot = (c.x + SIZE.x * (c.z + SIZE.z * c.y)) as usize;
        Some((slot, Cube16::index_of(Cube16::local_of(cell))))
    }
    #[inline(always)]
    fn block(&mut self, cell: IVec3) -> u16 {
        self.blocks.get_with(&mut self.cursor, self.block, cell)
    }
}

impl LevelField for Field {
    type Layout = Cube16;
    const CREATES_LAYERS: bool = false;
    #[inline]
    fn loaded(&mut self, chunk: IVec3) -> bool {
        Self::slot(Cube16::origin(chunk)).is_some_and(|(slot, _)| self.layers[slot].is_some())
    }
    #[inline]
    fn get(&mut self, cell: IVec3) -> Option<u8> {
        let (slot, i) = Self::slot(cell)?;
        let layer = self.layers[slot].as_ref()?;
        Some((layer[i / 2] >> ((i & 1) * 4)) & 15)
    }
    #[inline]
    fn enter(&mut self, cell: IVec3) {
        self.near = Self::slot(cell).unwrap_or((usize::MAX, 0));
    }
    #[inline]
    fn get_step(&mut self, cell: IVec3, face: Face) -> Option<u8> {
        // Index offset per face, and the index bits all set or all clear
        // at the edge the step would leave through.
        const STEPS: [(isize, usize, usize); 6] = [
            (-1, 15, 0),
            (1, 15, 15),
            (-256, 15 << 8, 0),
            (256, 15 << 8, 15 << 8),
            (-16, 15 << 4, 0),
            (16, 15 << 4, 15 << 4),
        ];
        let (slot, i) = self.near;
        let (offset, axis, edge) = STEPS[face.index()];
        if i & axis == edge || slot == usize::MAX {
            return self.get(cell + face.normal());
        }
        let i = i.wrapping_add_signed(offset);
        let layer = self.layers[slot].as_ref()?;
        Some((layer[i / 2] >> ((i & 1) * 4)) & 15)
    }
    #[inline]
    fn set(&mut self, cell: IVec3, level: u8) -> Option<u8> {
        let (slot, i) = Self::slot(cell)?;
        let byte = &mut self.layers[slot].as_mut()?[i / 2];
        let shift = (i & 1) * 4;
        let old = (*byte >> shift) & 15;
        *byte = (*byte & !(15 << shift)) | (level << shift);
        self.trace = (self.trace ^ (((slot * 4096 + i) * 16) as u64 | u64::from(level)))
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(23);
        self.writes += 1;
        Some(old)
    }
}

struct Rules;

impl FieldRules<Field> for Rules {
    fn min_cost(&self) -> u8 {
        1
    }
    #[inline]
    fn cost(&self, field: &mut Field, to: IVec3, _: Face) -> Option<u8> {
        (field.block(to) != WALL).then_some(1)
    }
    #[inline]
    fn emission(&self, field: &mut Field, at: IVec3) -> u8 {
        if field.block(at) == LAMP { 14 } else { 0 }
    }
}

/// The hand-written engine: the same steps with nothing generic in them.
#[derive(Default)]
struct HandWritten {
    removal: VecDeque<(IVec3, u8, u8)>,
    spread: VecDeque<(IVec3, u8, u8, bool)>,
}

impl HandWritten {
    fn run(&mut self, field: &mut Field, removals: &[QueueEntry], spreads: &[QueueEntry]) {
        for e in removals {
            self.removal.push_back((e.cell, e.level, 0x3f));
        }
        for e in spreads {
            self.spread.push_back((e.cell, e.level, 0x3f, e.raise));
        }
        while let Some((cell, old, through)) = self.removal.pop_front() {
            field.enter(cell);
            for face in Face::ALL {
                if through & face.bit() == 0 {
                    continue;
                }
                let Some(level) = field.get_step(cell, face).filter(|l| *l > 0) else {
                    continue;
                };
                let to = cell + face.normal();
                let back = face.opposite().bit();
                if level >= old {
                    self.spread.push_back((to, level, back, false));
                    continue;
                }
                let emitted = if field.block(to) == LAMP { 14 } else { 0 };
                field.set(to, 0);
                if emitted < level {
                    self.removal.push_back((to, level, 0x3f & !back));
                }
                if emitted > 0 {
                    self.spread.push_back((to, emitted, 0x3f, true));
                }
            }
        }
        while let Some((cell, level, through, raise)) = self.spread.pop_front() {
            let Some(current) = field.get(cell) else {
                continue;
            };
            if raise && current < level {
                field.set(cell, level);
            } else if current != level {
                continue;
            }
            let next = level - 1;
            field.enter(cell);
            for face in Face::ALL {
                if through & face.bit() == 0 {
                    continue;
                }
                if field
                    .get_step(cell, face)
                    .is_none_or(|current| current >= next)
                {
                    continue;
                }
                let to = cell + face.normal();
                if field.block(to) == WALL {
                    continue;
                }
                field.set(to, next);
                self.spread
                    .push_back((to, next, 0x3f & !face.opposite().bit(), false));
            }
        }
    }
}

/// Terrain with caves, or (`scattered`) solid blocks strewn at random.
fn world(scattered: bool) -> Field {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u16);
    let mut blocks = Volume::<Cube16>::new(schema);
    let mut rng = Rng::seed_from_u64(3);
    let cells = SIZE * 16;
    for z in 0..cells.z {
        for x in 0..cells.x {
            let ground = 48.0 + (x as f32 * 0.07).sin() * 9.0 + (z as f32 * 0.05).cos() * 9.0;
            for y in 0..cells.y {
                let cave = ((x as f32 * 0.13).sin() + (y as f32 * 0.21).sin())
                    * (z as f32 * 0.11).cos()
                    > 0.55;
                let solid = if scattered {
                    rng.range_u32(0..10) < 3
                } else {
                    (y as f32) < ground && !cave
                };
                if solid {
                    blocks.set(block, IVec3::new(x, y, z), WALL);
                }
            }
        }
    }
    let layers = (0..SIZE.x * SIZE.y * SIZE.z)
        .map(|_| (rng.range_u32(0..12) != 0).then(|| Box::new([0; 2048])))
        .collect();
    Field {
        blocks,
        block,
        cursor: Cursor::default(),
        near: (usize::MAX, 0),
        layers,
        trace: 0,
        writes: 0,
    }
}

/// Small batches of edits, as a game applies them in one tick.
fn edits() -> Vec<Vec<(IVec3, u16)>> {
    let mut rng = Rng::seed_from_u64(9);
    let cells = SIZE * 16;
    (0..250)
        .map(|_| {
            let near = IVec3::new(
                rng.range_i32(8..cells.x - 8),
                rng.range_i32(8..cells.y - 8),
                rng.range_i32(8..cells.z - 8),
            );
            (0..rng.range_u32(1..6))
                .map(|_| {
                    let at = near
                        + IVec3::new(
                            rng.range_i32(-5..6),
                            rng.range_i32(-5..6),
                            rng.range_i32(-5..6),
                        );
                    (at, [0, 0, WALL, LAMP][rng.range_u32(0..4) as usize])
                })
                .collect()
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Engine {
    HandWritten,
    RunIn,
    RemoveAdd,
}

/// Runs every batch and returns the milliseconds spent propagating.
fn run(engine: Engine, mut field: Field, edits: &[Vec<(IVec3, u16)>]) -> (f64, Field) {
    let mut hand = HandWritten::default();
    let mut propagator = Propagator::new(QueueDiscipline::Fifo);
    // The hand-written loop does not collect them either.
    propagator.set_dirty_order(DirtyOrder::None);
    let mut time = 0.0;
    let (mut removals, mut spreads) = (Vec::new(), Vec::new());
    for batch in edits {
        for &(cell, kind) in batch {
            field.blocks.set(field.block, cell, kind);
        }
        field.cursor = Cursor::default();
        let start = Instant::now();
        removals.clear();
        spreads.clear();
        for &(cell, _) in batch {
            let old = field.get(cell).unwrap_or(0);
            let emitted = Rules.emission(&mut field, cell);
            if engine != Engine::RemoveAdd && old > 0 {
                field.set(cell, 0);
            }
            // Darkness clears nothing but asks its neighbours to spread in.
            removals.push(QueueEntry::removal(cell, old.max(1)).through(FaceMask::ALL));
            if emitted > 0 {
                spreads.push(QueueEntry::raise(cell, emitted));
            }
        }
        match engine {
            Engine::HandWritten => hand.run(&mut field, &removals, &spreads),
            Engine::RunIn => {
                propagator.run_in(&mut field, &removals, &spreads, &Rules);
            }
            Engine::RemoveAdd => {
                let seeds: Vec<_> = removals.iter().map(|e| (e.cell, e.level)).collect();
                propagator.remove_in(&mut field, &seeds, Dependency::LevelBelow, &Rules);
                let seeds: Vec<_> = spreads.iter().map(|e| (e.cell, e.level)).collect();
                propagator.add_in(&mut field, &seeds, &Rules);
            }
        }
        time += start.elapsed().as_secs_f64() * 1e3;
    }
    (time, field)
}

/// Passes that each add four emitters and remove up to four older ones.
fn emitters() -> Vec<Vec<(IVec3, u16)>> {
    let mut rng = Rng::seed_from_u64(4);
    let cells = SIZE * 16;
    let mut lit: Vec<IVec3> = Vec::new();
    (0..60)
        .map(|_| {
            let mut batch: Vec<_> = (0..lit.len().min(4))
                .map(|_| {
                    let i = rng.range_u32(0..lit.len() as u32) as usize;
                    (lit.swap_remove(i), 0)
                })
                .collect();
            for _ in 0..4 {
                let at = IVec3::new(
                    rng.range_i32(8..cells.x - 8),
                    rng.range_i32(8..cells.y - 8),
                    rng.range_i32(8..cells.z - 8),
                );
                lit.push(at);
                batch.push((at, LAMP));
            }
            batch
        })
        .collect()
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let mut ok = true;
    let mut cases = Vec::new();
    for (name, start, edits) in [
        ("terrain", world(false), edits()),
        ("scattered", world(true), emitters()),
    ] {
        let (_, by_hand) = run(Engine::HandWritten, start.clone(), &edits);
        let (_, by_run) = run(Engine::RunIn, start.clone(), &edits);
        let (_, by_two) = run(Engine::RemoveAdd, start.clone(), &edits);
        let same = by_hand.layers == by_run.layers && by_hand.trace == by_run.trace;
        let engines = [Engine::HandWritten, Engine::RunIn, Engine::RemoveAdd];
        let mut times = [const { Vec::new() }; 3];
        for turn in 0..RUNS {
            for i in 0..3 {
                let i = (i + turn) % 3;
                times[i].push(run(engines[i], start.clone(), &edits).0);
            }
        }
        let [hand, run_in, remove_add] = times.map(median);
        let ratio = run_in / hand;
        ok &= same && ratio <= 1.4;
        cases.push(format!(
            "{{\"case\": \"{name}\", \"hand_written_ms\": {hand:.3}, \"run_in_ms\": {run_in:.3}, \
             \"ratio\": {ratio:.3}, \"remove_add_ms\": {remove_add:.3}, \"writes\": {}, \
             \"remove_add_writes\": {}, \"same\": {same}}}",
            by_run.writes, by_two.writes,
        ));
    }
    println!("[{}]", cases.join(",\n "));
    if check && !ok {
        eprintln!("run_in must match the hand-written engine and stay within 1.4x of it");
        std::process::exit(1);
    }
}
