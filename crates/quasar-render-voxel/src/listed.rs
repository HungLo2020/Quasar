//! What passes in the game's order drew, kept for the next pass of the same
//! name. While chunks stream in, most of it stays the same.
use crate::batch::{Patch, Runs};
use crate::cull::Culls;
use crate::facing::{Looking, Looks};
use crate::in_order::InOrder;
use crate::pass::{LAYERS, Programs};
use crate::upload::{ChunkData, Class, class_code};
use crate::{ChunkKey, DrawStep, VariantSet, VoxelGeometryPass, VoxelRenderer, VoxelStats};
use quasar_frame::{Gpu, StagingBatch};
use quasar_math::Vec3;
use quasar_voxel::{Face as VoxelFace, FxHashMap, FxHasher, Layer};
use quasar_voxel_view::DrawRecord;
use std::collections::HashSet;
use std::hash::BuildHasherDefault;
use std::sync::Arc;

type FxHashSet<T> = HashSet<T, BuildHasherDefault<FxHasher>>;

/// What a pass in the game's order drew, for the next one with its label.
#[derive(Default)]
pub(crate) struct Listed {
    label: String,
    /// The frame that used it last.
    used: u64,
    /// What the draws were made from.
    from: ListedFrom,
    /// What they leave out for the camera.
    looks: Looks,
    pub(crate) runs: Arc<Runs<usize>>,
}

/// Everything the draws of a pass in the game's order follow from.
#[derive(Default)]
struct ListedFrom {
    /// How many [`Changes`] there were.
    changes: u64,
    order: Option<Arc<[ChunkKey]>>,
    sequence: Option<Arc<[DrawStep]>>,
    /// The steps that one of the two stands for.
    steps: Arc<[DrawStep]>,
    /// `None`: nothing was drawn yet.
    face_order: Option<[VoxelFace; 6]>,
    same: Vec<usize>,
    layers: FxHashMap<Layer, usize>,
    variants: FxHashMap<(Layer, u8), Option<usize>>,
    skips_facing: Vec<bool>,
    culls: Option<Culls>,
    turns_away: Vec<bool>,
    only_facing: Vec<bool>,
    any_order: Vec<bool>,
}

impl ListedFrom {
    /// Copies it all into the memory of the last time.
    fn set(&mut self, pass: &VoxelGeometryPass, programs: &Programs<'_>) {
        self.face_order = Some(pass.face_order);
        self.same.clone_from(&programs.same);
        self.layers.clone_from(&programs.layers);
        self.variants.clone_from(&programs.variants);
        self.skips_facing.clone_from(&programs.skips_facing);
        self.culls = programs.culls;
        self.turns_away.clone_from(&programs.turns_away);
        self.only_facing.clone_from(&programs.only_facing);
        self.any_order.clone_from(&programs.any_order);
    }

    /// The list that the draws are of now.
    fn set_list(&mut self, pass: &VoxelGeometryPass, steps: Arc<[DrawStep]>, changes: u64) {
        self.changes = changes;
        self.order.clone_from(&pass.order);
        self.sequence.clone_from(&pass.sequence);
        self.steps = steps;
    }

    /// Whether the same list gives the same draws.
    fn suits(&self, pass: &VoxelGeometryPass, programs: &Programs<'_>) -> bool {
        self.face_order == Some(pass.face_order)
            && self.same == programs.same
            && self.skips_facing == programs.skips_facing
            && self.culls == programs.culls
            && self.turns_away == programs.turns_away
            && self.only_facing == programs.only_facing
            && self.any_order == programs.any_order
            && self.layers == programs.layers
            && self.variants == programs.variants
    }
}

/// The steps of a pass. An order stands for one of each chunk in each layer.
fn steps(pass: &VoxelGeometryPass, programs: &Programs<'_>) -> Arc<[DrawStep]> {
    let Some(order) = &pass.order else {
        return pass.sequence.clone().unwrap_or_default();
    };
    // Once per chunk, however often it is listed.
    let mut seen = FxHashSet::with_capacity_and_hasher(order.len(), Default::default());
    let chunks = order.iter().filter(|key| seen.insert(**key));
    let chunks: Vec<ChunkKey> = chunks.copied().collect();
    let layers = LAYERS.into_iter().filter(|layer| programs.draws(*layer));
    let steps = layers.flat_map(|layer| {
        chunks.iter().map(move |&chunk| DrawStep {
            chunk,
            layer,
            variants: VariantSet::ALL,
        })
    });
    steps.collect()
}

/// Whether an order or a sequence has one of these chunks.
fn lists(pass: &VoxelGeometryPass, chunks: &FxHashSet<ChunkKey>) -> bool {
    let order = pass.order.iter().flat_map(|o| o.iter());
    let sequence = pass.sequence.iter().flat_map(|s| s.iter());
    let mut listed = order.chain(sequence.map(|step| &step.chunk));
    !chunks.is_empty() && listed.any(|chunk| chunks.contains(chunk))
}

/// How many passes in the game's order are remembered: more than a frame
/// has, and few enough that labels which never come back cost little.
const MOST_LISTED: usize = 32;

/// The chunks whose draws changed, in order. Lists remember how far they have
/// read.
#[derive(Default)]
pub(crate) struct Changes {
    /// How many were forgotten.
    before: u64,
    chunks: Vec<ChunkKey>,
}

impl Changes {
    /// More than this between two passes is as good as everything.
    const MOST: usize = 4096;

    pub fn push(&mut self, chunk: ChunkKey) {
        if self.chunks.len() == Self::MOST * 2 {
            self.chunks.drain(..Self::MOST);
            self.before += Self::MOST as u64;
        }
        self.chunks.push(chunk);
    }

    fn now(&self) -> u64 {
        self.before + self.chunks.len() as u64
    }

    /// What changed since `then`; `None` when that is forgotten.
    fn since(&self, then: u64) -> Option<FxHashSet<ChunkKey>> {
        let from = then.checked_sub(self.before)? as usize;
        Some(self.chunks.get(from..)?.iter().copied().collect())
    }
}

/// How far to look for the next equal step where two sequences differ.
const LOOK_AHEAD: usize = 16;

/// How two sequences differ from one place to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Differs {
    /// This many steps of the old one are not in the new one.
    Out(usize),
    /// This many steps of the new one were not in the old one.
    In(usize),
    /// Both, one each.
    Swapped,
}

/// Compares two sequences that start with different steps.
fn differs(old: &[DrawStep], new: &[DrawStep]) -> Differs {
    let (Some(was), Some(is)) = (old.first(), new.first()) else {
        return if new.is_empty() {
            Differs::Out(old.len())
        } else {
            Differs::In(new.len())
        };
    };
    for by in 1..=LOOK_AHEAD {
        if old.get(by) == Some(is) {
            return Differs::Out(by);
        }
        if new.get(by) == Some(was) {
            return Differs::In(by);
        }
    }
    Differs::Swapped
}

/// The layers of a sequence, in their order. `None` when it comes back to one.
fn layers(sequence: &[DrawStep]) -> Option<Vec<Layer>> {
    let mut layers = Vec::new();
    for steps in sequence.chunk_by(|a, b| a.layer == b.layer) {
        if layers.contains(&steps[0].layer) {
            return None;
        }
        layers.push(steps[0].layer);
    }
    Some(layers)
}

/// The classes that `chunk` has of a layer's `variants`.
fn classes(chunk: &ChunkData, layer: Layer, variants: VariantSet) -> impl Iterator<Item = &Class> {
    let (from, to) = (class_code(layer, 0), class_code(layer, u8::MAX));
    let classes = chunk.classes.iter().skip_while(move |c| c.code < from);
    let classes = classes.take_while(move |c| c.code <= to);
    classes.filter(move |c| variants.contains((c.code - from) as u8))
}

/// The program of each class so far, with the class that its loose draws are
/// put in, and which one was asked for last. Most draws are of the same class
/// or, chunk after chunk, of the next.
#[derive(Default)]
struct Known {
    classes: Vec<(u32, Option<(usize, u32)>)>,
    last: usize,
}

impl Known {
    fn last_layer(&self) -> Option<u32> {
        self.classes.get(self.last).map(|(code, _)| code >> 8)
    }

    #[inline]
    fn of(&mut self, programs: &Programs<'_>, layer: Layer, code: u32) -> Option<(usize, u32)> {
        let is = |at: usize| self.classes.get(at).is_some_and(|k| k.0 == code);
        if !is(self.last) {
            let next = [self.last + 1, 0].into_iter().find(|at| is(*at));
            let next = next.or_else(|| self.classes.iter().position(|k| k.0 == code));
            self.last = next.unwrap_or_else(|| {
                self.classes.push((code, programs.place(layer, code as u8)));
                self.classes.len() - 1
            });
        }
        self.classes[self.last].1
    }
}

/// Puts a chunk's records in the order of the faces that a pass asks for.
struct Faces {
    /// `None`: they are in that order.
    rank: Option<[u8; 6]>,
    sorted: Vec<DrawRecord>,
}

impl Faces {
    fn new(order: [VoxelFace; 6]) -> Self {
        let mut rank = [6u8; 6];
        for (at, face) in (0u8..).zip(order) {
            rank[face.index()] = at;
        }
        Self {
            rank: (order != VoxelFace::ALL).then_some(rank),
            sorted: Vec::new(),
        }
    }

    fn sort<'a>(&'a mut self, records: &'a [DrawRecord]) -> &'a [DrawRecord] {
        let Some(rank) = self.rank.filter(|_| records.len() > 1) else {
            return records;
        };
        self.sorted.clear();
        self.sorted.extend_from_slice(records);
        self.sorted.sort_unstable_by_key(|r| {
            let face = r.key.facing.map_or(7, |face| rank[face.index()]);
            (r.key.stream, face)
        });
        &self.sorted
    }
}

impl VoxelRenderer {
    /// What the last pass called `label` drew, or an empty one.
    pub(crate) fn take_listed(&mut self, label: &str) -> Listed {
        match self.listed.iter().position(|l| l.label == label) {
            Some(at) => self.listed.swap_remove(at),
            None => Listed {
                label: label.to_string(),
                ..Listed::default()
            },
        }
    }

    pub(crate) fn keep_listed(&mut self, mut listed: Listed) {
        if self.listed.len() == MOST_LISTED {
            let oldest = (0..MOST_LISTED).min_by_key(|i| self.listed[*i].used);
            self.listed.swap_remove(oldest.unwrap_or_default());
        }
        listed.used = self.frame;
        self.listed.push(listed);
    }

    /// Brings `listed` up to date with a pass in the game's order. Its runs
    /// have indices into `programs`.
    pub(crate) fn list(
        &self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        pass: &VoxelGeometryPass,
        programs: &Programs<'_>,
        listed: &mut Listed,
        stats: &mut VoxelStats,
    ) {
        let now = self.changes.now();
        // What faces away depends on the camera.
        let eyes = programs
            .skips_facing
            .contains(&true)
            .then(|| self.eyes(&pass.camera));
        let eyes = eyes.as_deref();
        if listed.from.suits(pass, programs)
            && let Some(changed) = self.changes.since(listed.from.changes)
        {
            let is_same = listed.from.order == pass.order && listed.from.sequence == pass.sequence;
            let steps = match is_same {
                true => listed.from.steps.clone(),
                false => steps(pass, programs),
            };
            let looks_same = eyes.is_none_or(|eyes| listed.looks.hold(eyes));
            let added = if is_same && looks_same && !lists(pass, &changed) {
                Some(0)
            } else {
                self.patch(pass, &steps, programs, &changed, eyes, listed)
            };
            if let Some(added) = added {
                listed.from.set_list(pass, steps, now);
                stats.facing_culled = listed.looks.hidden();
                stats.records = listed.runs.records() + stats.facing_culled;
                stats.reused_draws = listed.runs.draw_count() - added;
                if let Some(runs) = Arc::get_mut(&mut listed.runs) {
                    self.keep_args(gpu, uploads, runs);
                }
                return;
            }
        }
        // Draws that wait keep those they have.
        if Arc::get_mut(&mut listed.runs).is_none() {
            listed.runs = Arc::default();
        }
        let runs = Arc::get_mut(&mut listed.runs).expect("nothing else has it");
        runs.clear();
        runs.culls = programs.culls;
        let steps = steps(pass, programs);
        if !programs.any_order.contains(&true) {
            runs.keep_order();
        } else if !programs.any_order.contains(&false) && layers(&steps).is_some() {
            // Then a draw of a class can be anywhere among the others of the class.
            runs.leave_room();
        }
        let looks = std::mem::take(&mut listed.looks);
        let looking = Looking::new(eyes, looks);
        listed.looks = self.ordered_draws(pass, &steps, programs, looking, runs, stats);
        stats.facing_culled = listed.looks.hidden();
        listed.from.set(pass, programs);
        listed.from.set_list(pass, steps, now);
    }

    /// Changes only the draws of steps that are new or gone and of chunks that
    /// `changed`. Returns how many draws are new, or `None` when all have to be
    /// worked out again.
    fn patch(
        &self,
        pass: &VoxelGeometryPass,
        new: &[DrawStep],
        programs: &Programs<'_>,
        changed: &FxHashSet<ChunkKey>,
        eyes: Option<&[Vec3]>,
        listed: &mut Listed,
    ) -> Option<usize> {
        let old: &[DrawStep] = &listed.from.steps;
        let runs = Arc::get_mut(&mut listed.runs)?;
        let faces = Faces::new(pass.face_order);
        let was = &listed.looks;
        let mut looking = Looking::new(eyes, Looks::default());
        let look = (was, &mut looking);
        let added = if runs.steps.is_some() {
            self.patch_steps(
                (old, new),
                faces,
                programs,
                changed,
                look,
                InOrder::new(runs)?,
            )?
        } else {
            if !std::ptr::eq(old, new) && layers(old) != layers(new) {
                return None;
            }
            self.patch_steps((old, new), faces, programs, changed, look, runs.patch()?)?
        };
        listed.looks = looking.finish();
        Some(added)
    }

    fn patch_steps(
        &self,
        (old, new): (&[DrawStep], &[DrawStep]),
        mut faces: Faces,
        programs: &Programs<'_>,
        changed: &FxHashSet<ChunkKey>,
        (was, looking): (&Looks, &mut Looking<'_>),
        mut patch: impl Patch<usize>,
    ) -> Option<usize> {
        let is_same = std::ptr::eq(old, new);
        // From here on, starting over is cheaper.
        let mut left = new.len() / 8 + LOOK_AHEAD;
        let (mut at_old, mut at_new) = (0, 0);
        let mut known = Known::default();
        while at_old < old.len() || at_new < new.len() {
            // As far as nothing changes.
            let rest = old[at_old..].iter().zip(&new[at_new..]);
            let same = (at_old..)
                .zip(rest)
                .take_while(|(at, (old, new))| {
                    (is_same || old == new)
                        && (changed.is_empty() || !changed.contains(&new.chunk))
                        && looking.keeps(was, *at)
                })
                .count();
            patch.keep(at_old..at_old + same)?;
            looking.keep(was, at_old..at_old + same);
            (at_old, at_new) = (at_old + same, at_new + same);
            let (old, new) = (&old[at_old..], &new[at_new..]);
            if old.is_empty() && new.is_empty() {
                break;
            }
            let (gone, come) = match differs(old, new) {
                _ if old.first() == new.first() => (1, 1),
                Differs::Out(count) => (count, 0),
                Differs::In(count) => (0, count),
                Differs::Swapped => (1, 1),
            };
            left = left.checked_sub(gone + come)?;
            for step in at_old..at_old + gone {
                patch.free(step)?;
            }
            for step in &new[..come] {
                patch.start_step();
                if let Some(chunk) = self.chunks.get(&step.chunk) {
                    for class in classes(chunk, step.layer, step.variants) {
                        let program = known.of(programs, step.layer, class.code);
                        let Some((program, place)) = program else {
                            continue;
                        };
                        for r in faces.sort(class.records(chunk)) {
                            if programs.skips_facing[program] && !looking.sees(self, r) {
                                continue;
                            }
                            if programs.only_facing[program] {
                                patch.put(place, program, &chunk.facing(r))?;
                            } else {
                                patch.put(place, program, r)?;
                            }
                        }
                    }
                }
                patch.end_step();
                looking.end_step();
            }
            (at_old, at_new) = (at_old + gone, at_new + come);
        }
        Some(patch.finish())
    }

    /// Fills `runs` with what a pass in the game's own order draws. Returns
    /// what it leaves out.
    fn ordered_draws(
        &self,
        pass: &VoxelGeometryPass,
        steps: &[DrawStep],
        programs: &Programs<'_>,
        mut looking: Looking<'_>,
        runs: &mut Runs<usize>,
        stats: &mut VoxelStats,
    ) -> Looks {
        let mut faces = Faces::new(pass.face_order);
        let mut known = Known::default();
        for step in steps {
            let Some(chunk) = self.chunks.get(&step.chunk) else {
                runs.end_step();
                looking.end_step();
                continue;
            };
            for class in classes(chunk, step.layer, step.variants) {
                let records = class.records(chunk);
                let before = known.last_layer();
                let program = known.of(programs, step.layer, class.code);
                // Layers stay in the game's order.
                if before.is_some_and(|before| before != class.code >> 8) {
                    runs.settle();
                }
                let Some((program, place)) = program else {
                    continue;
                };
                stats.records += records.len();
                for r in faces.sort(records) {
                    if programs.skips_facing[program] && !looking.sees(self, r) {
                        continue;
                    }
                    let facing;
                    let r = if programs.only_facing[program] {
                        facing = chunk.facing(r);
                        &facing
                    } else {
                        r
                    };
                    if programs.any_order[program] {
                        runs.push_loose(place, program, r);
                    } else {
                        runs.push(program, r);
                    }
                }
            }
            runs.end_step();
            looking.end_step();
        }
        runs.settle();
        runs.finish();
        looking.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_math::IVec3;
    use quasar_voxel::GridId;

    fn chunk(x: i32) -> ChunkKey {
        ChunkKey::new(GridId(1), IVec3::new(x, 0, 0))
    }

    fn steps(layer: Layer, chunks: &[i32]) -> Vec<DrawStep> {
        let step = |x: &i32| DrawStep {
            chunk: chunk(*x),
            layer,
            variants: VariantSet::ALL,
        };
        chunks.iter().map(step).collect()
    }

    #[test]
    fn sequences_differ_by_the_shortest_way_to_an_equal_step() {
        let compare = |old: &[i32], new: &[i32]| {
            differs(&steps(Layer::Opaque, old), &steps(Layer::Opaque, new))
        };
        assert_eq!(compare(&[1, 2, 3], &[2, 3]), Differs::Out(1));
        assert_eq!(compare(&[1, 2, 3], &[8, 9, 1, 2, 3]), Differs::In(2));
        assert_eq!(compare(&[1, 2, 3], &[9, 2, 3]), Differs::Swapped);
        assert_eq!(compare(&[1, 2], &[]), Differs::Out(2));
        assert_eq!(compare(&[], &[1, 2, 3]), Differs::In(3));
    }

    #[test]
    fn layers_come_in_blocks() {
        let [a, b] = [Layer::Opaque, Layer::Cutout].map(|layer| steps(layer, &[1, 2]));
        let blocks = [b.clone(), a.clone()].concat();
        assert_eq!(layers(&blocks), Some(vec![Layer::Cutout, Layer::Opaque]));
        assert_eq!(layers(&[a.clone(), b, a].concat()), None);
    }

    #[test]
    fn old_changes_are_forgotten() {
        let mut changes = Changes::default();
        let start = changes.now();
        changes.push(chunk(1));
        changes.push(chunk(1));
        assert_eq!(changes.since(start).map(|c| c.len()), Some(1));
        for x in 0..Changes::MOST as i32 * 3 {
            changes.push(chunk(x));
        }
        assert!(changes.chunks.len() <= Changes::MOST * 2);
        assert!(changes.since(start).is_none());
        let then = changes.now();
        assert_eq!(changes.since(then).map(|c| c.len()), Some(0));
        changes.push(chunk(-1));
        assert!(changes.since(then).unwrap().contains(&chunk(-1)));
    }
}
