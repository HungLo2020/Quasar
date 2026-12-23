//! Connected components and grid splitting.
//!
//! After cells are removed from a dynamic grid, [`split_check`] floods from
//! the removed cells' neighbours and reports the separate pieces, so a game
//! can move all but one into new grids with [`Volume::extract_cells`].
//! [`loose_pieces`] does the same for grids of any size: it stops as soon as
//! it knows what came off.
use crate::layout::{ChunkLayout, Face, sort_key};
use crate::volume::FxHashMap;
use crate::volume::Volume;
use quasar_math::IVec3;
use std::collections::{HashSet, VecDeque};

/// Pieces found by a flood fill.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Components {
    /// Cell groups, largest first (ties by smallest cell), each sorted.
    pub groups: Vec<Vec<IVec3>>,
    /// The flood fill hit `max_cells` and stopped early.
    pub truncated: bool,
}

/// Floods from each seed over cells where `solid` holds, moving across a face
/// only when `connected(volume, cell, face)` holds. Seeds that are not solid
/// are ignored; seeds in one component produce one group.
pub fn components<L: ChunkLayout>(
    volume: &Volume<L>,
    seeds: &[IVec3],
    max_cells: usize,
    mut solid: impl FnMut(&Volume<L>, IVec3) -> bool,
    mut connected: impl FnMut(&Volume<L>, IVec3, Face) -> bool,
) -> Components {
    let mut visited: HashSet<IVec3> = HashSet::new();
    let mut result = Components::default();
    let mut total = 0usize;
    let mut sorted_seeds = seeds.to_vec();
    sorted_seeds.sort_by_key(sort_key);
    sorted_seeds.dedup();
    for seed in sorted_seeds {
        if visited.contains(&seed) || !solid(volume, seed) {
            continue;
        }
        let mut group = Vec::new();
        let mut queue = VecDeque::from([seed]);
        visited.insert(seed);
        while let Some(cell) = queue.pop_front() {
            group.push(cell);
            total += 1;
            if total >= max_cells {
                result.truncated = true;
                break;
            }
            for face in Face::ALL {
                let next = cell + face.normal();
                if !visited.contains(&next) && solid(volume, next) && connected(volume, cell, face)
                {
                    visited.insert(next);
                    queue.push_back(next);
                }
            }
        }
        group.sort_by_key(sort_key);
        result.groups.push(group);
        if result.truncated {
            break;
        }
    }
    result.groups.sort_by(|a, b| {
        b.len()
            .cmp(&a.len())
            .then_with(|| sort_key(&a[0]).cmp(&sort_key(&b[0])))
    });
    result
}

/// Splits after removals: floods from the solid face-neighbours of
/// `removed`. Returns `Some` with two or more groups when the structure fell
/// apart, `None` when it is still one piece (or nothing remains).
pub fn split_check<L: ChunkLayout>(
    volume: &Volume<L>,
    removed: &[IVec3],
    max_cells: usize,
    mut solid: impl FnMut(&Volume<L>, IVec3) -> bool,
    connected: impl FnMut(&Volume<L>, IVec3, Face) -> bool,
) -> Option<Components> {
    let mut seeds = Vec::new();
    for cell in removed {
        for face in Face::ALL {
            let next = *cell + face.normal();
            if solid(volume, next) {
                seeds.push(next);
            }
        }
    }
    let found = components(volume, &seeds, max_cells, solid, connected);
    (found.groups.len() > 1 && !found.truncated).then_some(found)
}

/// One search of [`loose_pieces`].
#[derive(Default)]
struct Search {
    /// Cells whose neighbours were looked at, and those still to look at.
    seen: Vec<IVec3>,
    open: VecDeque<IVec3>,
}

impl Search {
    fn len(&self) -> usize {
        self.seen.len() + self.open.len()
    }

    /// Takes over what another one found. The smaller moves to the larger, so
    /// that many searches in one large piece don't copy it again and again.
    fn join(&mut self, mut other: Self) {
        if other.len() > self.len() {
            std::mem::swap(self, &mut other);
        }
        self.seen.append(&mut other.seen);
        self.open.append(&mut other.open);
    }
}

/// Which search a cell belongs to, chunk by chunk.
struct Found<L> {
    pages: FxHashMap<IVec3, usize>,
    /// The number of the search and one more, or 0.
    cells: Vec<Vec<u32>>,
    last: Option<(IVec3, usize)>,
    layout: std::marker::PhantomData<L>,
}

impl<L: ChunkLayout> Found<L> {
    fn new() -> Self {
        Self {
            pages: FxHashMap::default(),
            cells: Vec::new(),
            last: None,
            layout: std::marker::PhantomData,
        }
    }

    fn at(&mut self, cell: IVec3) -> &mut u32 {
        let chunk = L::chunk_of(cell);
        let page = match self.last {
            Some((last, page)) if last == chunk => page,
            _ => *self.pages.entry(chunk).or_insert_with(|| {
                self.cells.push(vec![0; L::VOLUME]);
                self.cells.len() - 1
            }),
        };
        self.last = Some((chunk, page));
        &mut self.cells[page][L::index_of(L::local_of(cell))]
    }
}

/// Puts cells in order, by x, y and z.
fn sort(cells: &mut [IVec3]) {
    // One number is quicker to compare than three.
    let bits = |v: i32| u128::from(v.cast_unsigned() ^ 1 << 31);
    cells.sort_unstable_by_key(|c| bits(c.x) << 64 | bits(c.y) << 32 | bits(c.z));
}

/// The pieces that came off when the cells `changed`: each piece's cells in
/// order, the largest piece first. The largest of all is the one that stays,
/// and is not in the list.
///
/// It searches from all changed cells at once and stops when only one piece
/// is left to search. A hole in the middle of something large takes no longer
/// than one in something small, and a piece that breaks off takes as long as
/// that piece is large.
pub fn loose_pieces<L: ChunkLayout>(
    volume: &Volume<L>,
    changed: &[IVec3],
    mut solid: impl FnMut(&Volume<L>, IVec3) -> bool,
    mut connected: impl FnMut(&Volume<L>, IVec3, Face) -> bool,
) -> Vec<Vec<IVec3>> {
    let mut seeds: Vec<IVec3> = changed
        .iter()
        .flat_map(|c| Face::ALL.map(|f| *c + f.normal()).into_iter().chain([*c]))
        .filter(|c| solid(volume, *c))
        .collect();
    sort(&mut seeds);
    seeds.dedup();
    if seeds.len() < 2 {
        return Vec::new();
    }
    let mut searches: Vec<Option<Search>> = Vec::with_capacity(seeds.len());
    // Which search a cell belongs to. A search that met another one is part
    // of it from then on.
    let mut found = Found::<L>::new();
    let mut joined: Vec<usize> = (0..seeds.len()).collect();
    for (i, seed) in seeds.into_iter().enumerate() {
        *found.at(seed) = i as u32 + 1;
        searches.push(Some(Search {
            seen: Vec::new(),
            open: VecDeque::from([seed]),
        }));
    }
    let root = |joined: &mut Vec<usize>, mut i: usize| {
        while joined[i] != i {
            joined[i] = joined[joined[i]];
            i = joined[i];
        }
        i
    };
    let mut running: Vec<usize> = (0..searches.len()).collect();
    let mut done: Vec<Vec<IVec3>> = Vec::new();
    let mut largest = 0;
    loop {
        running.retain(|&i| {
            let Some(search) = &searches[i] else {
                return false;
            };
            let ends = search.open.is_empty();
            if ends && let Some(search) = searches[i].take() {
                largest = largest.max(search.seen.len());
                done.push(search.seen);
            }
            !ends
        });
        // The last one stays, once it is known to be the largest.
        let last = running.len() == 1
            && searches[running[0]]
                .as_ref()
                .is_some_and(|s| done.is_empty() || s.len() > largest);
        if running.is_empty() || last {
            break;
        }
        for &i in &running {
            let Some(search) = &mut searches[i] else {
                continue;
            };
            let Some(cell) = search.open.pop_front() else {
                continue;
            };
            search.seen.push(cell);
            for face in Face::ALL {
                let next = cell + face.normal();
                if !solid(volume, next) || !connected(volume, cell, face) {
                    continue;
                }
                let of = found.at(next);
                if *of == 0 {
                    *of = i as u32 + 1;
                    if let Some(search) = &mut searches[i] {
                        search.open.push_back(next);
                    }
                    continue;
                }
                let other = root(&mut joined, *of as usize - 1);
                if other == i {
                    continue;
                }
                joined[other] = i;
                if let (Some(met), Some(search)) = (searches[other].take(), &mut searches[i]) {
                    search.join(met);
                }
            }
        }
    }
    if running.is_empty() {
        // They all ended, so the largest of them is the one that stays.
        let first = |p: &Vec<IVec3>| p.iter().map(sort_key).min();
        let by_size = |(_, p): &(usize, &Vec<IVec3>)| (p.len(), std::cmp::Reverse(first(p)));
        if let Some((stays, _)) = done.iter().enumerate().max_by_key(by_size) {
            done.swap_remove(stays);
        }
    }
    for piece in &mut done {
        sort(piece);
    }
    done.sort_by(|a, b| {
        b.len()
            .cmp(&a.len())
            .then(sort_key(&a[0]).cmp(&sort_key(&b[0])))
    });
    done
}

impl<L: ChunkLayout> Volume<L> {
    /// Moves every channel's value at `cells` into a new volume with the
    /// same schema (and no source), resetting the cells here to defaults.
    pub fn extract_cells(&mut self, cells: &[IVec3]) -> Volume<L> {
        let mut out = Volume::with_schema(self.schema().clone());
        let channels = self.schema().len();
        for cell in cells {
            for channel in 0..channels {
                let value = self.get_raw(channel, *cell);
                let default = self.default_raw(channel);
                if value != default {
                    out.set_raw(channel, *cell, value);
                    self.set_raw(channel, *cell, default);
                } else if !out.contains(L::chunk_of(*cell)) {
                    out.ensure_chunk(L::chunk_of(*cell));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{AIR, BlockCatalog, BlockChannels, BlockDef};
    use crate::chunk::ChannelId;
    use crate::chunk::Schema;
    use crate::edit::{EditBatch, EditOptions};
    use crate::layout::Cube16;
    use crate::orient::Orientation;
    use crate::storage::StorageKind;

    #[test]
    fn cutting_a_bar_splits_it_into_two_pieces() {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, AIR);
        let orientation = schema.channel("orientation", StorageKind::Paletted, 0u8);
        let part = schema.channel("part", StorageKind::Sparse, 0u32);
        let ch = BlockChannels {
            block,
            orientation,
            part,
        };
        let mut volume = Volume::<Cube16>::new(schema);
        let mut catalog = BlockCatalog::new();
        let armor = catalog.add(BlockDef::cube("armor", 1));
        let mut batch = EditBatch::new();
        for x in 0..10 {
            catalog
                .place(
                    &mut batch,
                    &volume,
                    ch,
                    armor,
                    Orientation::IDENTITY,
                    IVec3::new(x, 0, 0),
                )
                .unwrap();
        }
        volume.apply(&batch, EditOptions::default());
        let solid = |v: &Volume<Cube16>, p: IVec3| v.get(block, p) != AIR;
        let connected = |v: &Volume<Cube16>, p: IVec3, f: Face| catalog.connected(v, ch, p, f);
        let mut removal = EditBatch::new();
        catalog
            .remove(&mut removal, &volume, ch, IVec3::new(2, 0, 0))
            .unwrap();
        volume.apply(&removal, EditOptions::default());
        let split = split_check(&volume, &[IVec3::new(2, 0, 0)], 10_000, solid, connected).unwrap();
        assert_eq!(split.groups.len(), 2);
        assert_eq!(split.groups[0].len(), 7, "largest first");
        assert_eq!(
            split.groups[1],
            vec![IVec3::new(0, 0, 0), IVec3::new(1, 0, 0)]
        );
        // Removing an end cell leaves one piece.
        let mut tail = EditBatch::new();
        catalog
            .remove(&mut tail, &volume, ch, IVec3::new(9, 0, 0))
            .unwrap();
        volume.apply(&tail, EditOptions::default());
        assert!(split_check(&volume, &[IVec3::new(9, 0, 0)], 10_000, solid, connected).is_none());
        let piece = volume.extract_cells(&split.groups[1]);
        assert_eq!(piece.get(block, IVec3::ZERO), armor);
        assert_eq!(volume.get(block, IVec3::ZERO), AIR);
        let truncated = components(&volume, &[IVec3::new(5, 0, 0)], 3, solid, connected);
        assert!(truncated.truncated);
    }

    /// [`loose_pieces`] and [`split_check`] of every cell removed.
    fn both(
        volume: &Volume<Cube16>,
        block: ChannelId<u16>,
        removed: &[IVec3],
    ) -> [Vec<Vec<IVec3>>; 2] {
        let solid = |v: &Volume<Cube16>, p: IVec3| v.get(block, p) != AIR;
        let all = split_check(volume, removed, usize::MAX, solid, |_, _, _| true);
        let mut all = all.map_or_else(Vec::new, |c| c.groups);
        if !all.is_empty() {
            all.remove(0);
        }
        [loose_pieces(volume, removed, solid, |_, _, _| true), all]
    }

    #[test]
    fn loose_pieces_are_all_but_the_largest() {
        let mut rng = quasar_core::Rng::seed_from_u64(7);
        let mut split = 0;
        for round in 0..300 {
            let mut schema = Schema::new();
            let block = schema.channel("block", StorageKind::Paletted, AIR);
            let mut volume = Volume::<Cube16>::new(schema);
            let size = 3 + round % 5;
            let cell = |i: i32| IVec3::new(i % size, i / size % size, i / size / size) - 2;
            for i in 0..size * size * size {
                volume.set(block, cell(i), u16::from(rng.next_u64() % 5 < 3));
            }
            // What was in pieces before is not of interest.
            let solid = |v: &Volume<Cube16>, p: IVec3| v.get(block, p) != AIR;
            let seeds: Vec<_> = (0..size * size * size).map(cell).collect();
            let whole = components(&volume, &seeds, usize::MAX, solid, |_, _, _| true);
            for other in whole.groups.iter().skip(1).flatten() {
                volume.set(block, *other, AIR);
            }
            let Some(one) = whole.groups.first() else {
                continue;
            };
            let removed: Vec<IVec3> = (0..1 + round as usize % 3)
                .map(|_| one[rng.next_u64() as usize % one.len()])
                .collect();
            for cell in &removed {
                volume.set(block, *cell, AIR);
            }
            let [pieces, all] = both(&volume, block, &removed);
            split += usize::from(!all.is_empty());
            let sizes = |p: &[Vec<IVec3>]| p.iter().map(Vec::len).collect::<Vec<_>>();
            assert_eq!(sizes(&pieces), sizes(&all), "round {round}");
            // Of two as large as each other, either may stay.
            for (a, b) in pieces.iter().zip(&all) {
                let twin = all.iter().filter(|p| p.len() == b.len()).count() > 1;
                let left =
                    one.len() - removed.len().min(one.len()) - sizes(&all).iter().sum::<usize>();
                assert!(a == b || twin || left <= b.len() + 2, "round {round}");
            }
        }
        assert!(split > 50, "{split}");
    }

    #[test]
    fn many_holes_at_once_look_at_each_cell_a_few_times_only() {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, AIR);
        let mut volume = Volume::<Cube16>::new(schema);
        // A hull of rooms, all hollowed out in one go.
        let size = IVec3::new(128, 32, 32);
        let mut removed = Vec::new();
        for i in 0..size.x * size.y * size.z {
            let at = IVec3::new(i / 1024, i / 32 % 32, i % 32);
            if (at % 8).min_element() == 0 {
                volume.set(block, at, 1);
            } else {
                removed.push(at);
            }
        }
        let mut looked = 0;
        let solid = |v: &Volume<Cube16>, p: IVec3| {
            looked += 1;
            v.get(block, p) != AIR
        };
        assert!(loose_pieces(&volume, &removed, solid, |_, _, _| true).is_empty());
        let cells = size.element_product();
        assert!(looked < 12 * cells, "{looked} for {cells} cells");
    }

    #[test]
    fn a_hole_in_something_large_is_found_at_once() {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, AIR);
        let mut volume = Volume::<Cube16>::new(schema);
        for chunk in 0..64 {
            let at = IVec3::new(chunk % 4, chunk / 4 % 4, chunk / 16);
            volume.ensure_chunk(at);
            volume.chunk_mut(at).unwrap().fill(block, 1u16);
        }
        let hole = IVec3::new(30, 30, 30);
        volume.set(block, hole, AIR);
        let mut looked = 0;
        let solid = |v: &Volume<Cube16>, p: IVec3| {
            looked += 1;
            v.get(block, p) != AIR
        };
        let loose = loose_pieces(&volume, &[hole], solid, |_, _, _| true);
        assert!(loose.is_empty());
        assert!(looked < 1000, "{looked} of {} cells", 64 * 4096);
    }
}
