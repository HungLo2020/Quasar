use quasar_math::{IVec3, Vec3};
use quasar_voxel::{Cube16, Face, GridId, Layer, Schema, Snapshot, StorageKind, Volume};
use quasar_voxel_view::*;
use std::collections::BTreeSet;

fn blocks() -> (Volume<Cube16>, quasar_voxel::ChannelId<u16>) {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u16);
    (Volume::new(schema), block)
}

#[test]
fn connectivity_follows_open_space_inside_a_chunk() {
    let (mut volume, block) = blocks();
    let opaque = |v: u16| v != 0;
    let mut scratch = Vec::new();
    assert_eq!(
        chunk_connectivity(&volume, block, IVec3::ZERO, &opaque, &mut scratch),
        Connectivity::ALL
    );
    for y in 0..16 {
        for z in 0..16 {
            volume.set(block, IVec3::new(8, y, z), 1);
        }
    }
    let wall = chunk_connectivity(&volume, block, IVec3::ZERO, &opaque, &mut scratch);
    assert!(!wall.connects(Face::NegX, Face::PosX));
    assert!(wall.connects(Face::NegY, Face::PosY));
    assert!(wall.connects(Face::NegX, Face::PosZ));
    assert!(wall.connects(Face::PosX, Face::NegZ));
    for x in 0..16 {
        for y in 0..16 {
            for z in 0..16 {
                volume.set(block, IVec3::new(x, y, z), 1);
            }
        }
    }
    let mut chunk = volume.chunk(IVec3::ZERO).unwrap().clone();
    chunk.compact(volume.schema());
    volume.insert_chunk(IVec3::ZERO, chunk);
    assert_eq!(
        chunk_connectivity(&volume, block, IVec3::ZERO, &opaque, &mut scratch),
        Connectivity::NONE
    );
}

struct Admit(Box<dyn Fn(IVec3) -> bool>, [Face; 6], bool);
impl TraversalPolicy for Admit {
    fn admit(&self, chunk: IVec3) -> bool {
        (self.0)(chunk)
    }
    fn face_order(&self) -> [Face; 6] {
        self.1
    }
    fn use_connectivity(&self) -> bool {
        self.2
    }
}

#[test]
fn traversal_respects_connectivity_direction_and_policy_order() {
    let mut graph = VisibilityGraph::new();
    for x in -3..=3 {
        for y in -1..=1 {
            for z in -1..=1 {
                graph.set(IVec3::new(x, y, z), Connectivity::ALL);
            }
        }
    }
    // A sealed chunk at x = 2 blocks everything beyond it along +X.
    graph.set(IVec3::new(2, 0, 0), Connectivity::NONE);
    let only_line = Admit(Box::new(|c: IVec3| c.y == 0 && c.z == 0), Face::ALL, true);
    let visited = graph.traverse(IVec3::ZERO, &only_line);
    assert!(
        visited.contains(&IVec3::new(2, 0, 0)),
        "the sealed chunk itself is visible"
    );
    assert!(
        !visited.contains(&IVec3::new(3, 0, 0)),
        "but not entered through"
    );
    assert!(visited.contains(&IVec3::new(-3, 0, 0)));
    let plain = Admit(Box::new(|c: IVec3| c.y == 0 && c.z == 0), Face::ALL, false);
    assert!(
        graph
            .traverse(IVec3::ZERO, &plain)
            .contains(&IVec3::new(3, 0, 0))
    );
    // Face order decides the visit order of neighbours.
    let reversed = {
        let mut f = Face::ALL;
        f.reverse();
        f
    };
    let forward = graph.traverse(IVec3::ZERO, &Admit(Box::new(|_| true), Face::ALL, true));
    let backward = graph.traverse(IVec3::ZERO, &Admit(Box::new(|_| true), reversed, true));
    assert_eq!(forward[1], IVec3::new(-1, 0, 0));
    assert_eq!(backward[1], IVec3::new(0, 0, 1));
    assert_eq!(
        forward
            .iter()
            .copied()
            .map(|c| (c.x, c.y, c.z))
            .collect::<BTreeSet<_>>(),
        backward
            .iter()
            .copied()
            .map(|c| (c.x, c.y, c.z))
            .collect::<BTreeSet<_>>(),
        "same set, different order"
    );
    // A U-turn needs the reverse direction, which traversal never takes.
    let mut corridor = VisibilityGraph::new();
    for x in 0..3 {
        corridor.set(IVec3::new(x, 0, 0), Connectivity::ALL);
    }
    corridor.set(IVec3::new(2, 1, 0), Connectivity::ALL);
    corridor.set(IVec3::new(1, 1, 0), Connectivity::ALL);
    let seen = corridor.traverse(IVec3::ZERO, &Admit(Box::new(|_| true), Face::ALL, true));
    assert!(seen.contains(&IVec3::new(2, 1, 0)));
    assert!(
        seen.contains(&IVec3::new(1, 1, 0)),
        "reachable via +Y from (1,0,0)"
    );
}

/// The traversal in its simplest form (hash maps, a mask check per neighbour):
/// the graph must give exactly its visit order.
fn reference_traverse(
    masks: &std::collections::HashMap<IVec3, Connectivity>,
    start: IVec3,
    policy: &impl TraversalPolicy,
) -> Vec<IVec3> {
    let mut out = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut queue = std::collections::VecDeque::new();
    let Some(&start_mask) = masks.get(&start) else {
        return out;
    };
    if !policy.admit(start) {
        return out;
    }
    queue.push_back((start, start_mask, 0u8, None::<Face>));
    visited.insert(start);
    while let Some((chunk, mask, travelled, entered)) = queue.pop_front() {
        out.push(chunk);
        for face in policy.face_order() {
            if travelled & face.opposite().bit() != 0 {
                continue;
            }
            if policy.use_connectivity()
                && let Some(entry) = entered
                && !mask.connects(entry, face)
            {
                continue;
            }
            let next = chunk + face.normal();
            let Some(&next_mask) = masks.get(&next) else {
                continue;
            };
            if visited.contains(&next) || !policy.admit(next) {
                continue;
            }
            visited.insert(next);
            queue.push_back((
                next,
                next_mask,
                travelled | face.bit(),
                Some(face.opposite()),
            ));
        }
    }
    out
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> i32 {
        (self.next() % n) as i32
    }
}

#[test]
fn graph_traversal_matches_the_reference() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut graph = VisibilityGraph::new();
    let mut masks = std::collections::HashMap::new();
    let set = |graph: &mut VisibilityGraph, masks: &mut std::collections::HashMap<_, _>, c, m| {
        graph.set(c, m);
        masks.insert(c, m);
    };
    let mut centre = IVec3::ZERO;
    for round in 0..40 {
        // The loaded region moves (streaming), sometimes far (a teleport),
        // and there are stray chunks far away.
        centre += if round % 13 == 12 {
            IVec3::new(5000, -300, 70_000)
        } else {
            IVec3::new(rng.below(3) - 1, 0, rng.below(3) - 1)
        };
        for _ in 0..1500 {
            let c = centre + IVec3::new(rng.below(21) - 10, rng.below(9) - 4, rng.below(21) - 10);
            let mask = match rng.below(4) {
                0 => Connectivity::ALL,
                1 => Connectivity::NONE,
                _ => Connectivity(rng.below(0x8000) as u16),
            };
            set(&mut graph, &mut masks, c, mask);
        }
        for _ in 0..20 {
            let far = IVec3::new(rng.below(1 << 20), rng.below(512), -rng.below(1 << 20));
            set(&mut graph, &mut masks, far, Connectivity::ALL);
        }
        let keys: Vec<IVec3> = masks.keys().copied().collect();
        for c in keys {
            if (c - centre).abs().max_element() > 12 || rng.below(50) == 0 {
                graph.remove(c);
                masks.remove(&c);
            }
        }
        assert_eq!(graph.len(), masks.len());
        for (c, m) in &masks {
            assert_eq!(graph.get(*c), Some(*m));
        }
        let mut order = Face::ALL;
        for i in (1..6).rev() {
            order.swap(i, rng.below(i as u64 + 1) as usize);
        }
        let salt = rng.next();
        let admit = move |c: IVec3| {
            let h = (c.x as u64).wrapping_mul(0x9e37_79b9)
                ^ (c.y as u64).wrapping_mul(0x85eb_ca6b)
                ^ (c.z as u64).wrapping_mul(0xc2b2_ae35)
                ^ salt;
            !h.is_multiple_of(7)
        };
        for connectivity in [true, false] {
            let policy = Admit(Box::new(admit), order, connectivity);
            for _ in 0..4 {
                let start =
                    centre + IVec3::new(rng.below(5) - 2, rng.below(3) - 1, rng.below(5) - 2);
                assert_eq!(
                    graph.traverse(start, &policy),
                    reference_traverse(&masks, start, &policy),
                    "round {round}, start {start}, connectivity {connectivity}"
                );
            }
        }
    }
}

#[test]
fn frustum_rejects_chunks_behind_and_beyond_range() {
    let view = quasar_math::look_to(Vec3::new(8.0, 8.0, 8.0), -Vec3::Z, Vec3::Y).unwrap();
    let proj = quasar_math::perspective(1.2, 1.0, 0.1, 500.0).unwrap();
    let frustum = ChunkFrustum::new(proj * view, 16, Vec3::splat(8.0), 160.0);
    assert!(frustum.contains(IVec3::ZERO));
    assert!(frustum.contains(IVec3::new(0, 0, -3)));
    assert!(!frustum.contains(IVec3::new(0, 0, 4)), "behind the camera");
    assert!(!frustum.contains(IVec3::new(0, 0, -20)), "beyond range");
    let mut graph = VisibilityGraph::new();
    for z in -12..=12 {
        graph.set(IVec3::new(0, 0, z), Connectivity::ALL);
    }
    let visible = graph.traverse(
        IVec3::ZERO,
        &FrustumPolicy {
            frustum: &frustum,
            connectivity: true,
        },
    );
    assert!(visible.iter().all(|c| c.z <= 1));
    assert!(visible.contains(&IVec3::new(0, 0, -9)));
}

#[test]
fn streaming_plans_nearest_first_with_budgets_and_hysteresis() {
    let planner = StreamingPlanner::new(StreamBudget {
        max_loads: 10,
        max_unloads: 100,
    });
    let mut viewer = Viewer::new(Vec3::new(8.0, 8.0, 8.0), 2);
    viewer.vertical = Some((0, 0));
    let plan = planner.plan(16, &[viewer], &[]);
    assert_eq!(plan.load.len(), 10);
    assert_eq!(plan.load[0], IVec3::ZERO);
    assert_eq!(plan.remaining, 21 - 10, "a radius-2 disc has 21 chunks");
    // Forward bias: chunks ahead load before equally distant ones behind.
    viewer.forward = Some(Vec3::X);
    let biased = planner.plan(16, &[viewer], &[IVec3::ZERO]);
    let ahead = biased
        .load
        .iter()
        .position(|c| *c == IVec3::new(1, 0, 0))
        .unwrap();
    let behind = biased
        .load
        .iter()
        .position(|c| *c == IVec3::new(-1, 0, 0))
        .unwrap_or(usize::MAX);
    assert!(ahead < behind);
    let loaded = [
        IVec3::new(0, 0, 3),
        IVec3::new(0, 0, 4),
        IVec3::new(0, 1, 0),
    ];
    let plan = planner.plan(16, &[viewer], &loaded);
    assert_eq!(
        plan.unload,
        vec![IVec3::new(0, 0, 4)],
        "the keep margin holds z = 3 and y = 1"
    );
}

#[test]
fn lod_selection_covers_space_once_and_flags_seams() {
    let config = LodConfig {
        cells: 8,
        max_level: 3,
        split: 1.5,
        hysteresis: 0.2,
    };
    let mut selector = LodSelector::new(config);
    let roots = [IVec3::ZERO, IVec3::new(1, 0, 0)];
    let camera = Vec3::new(2.0, 2.0, 2.0);
    let selected = selector.select(&roots, camera);
    // Coverage: every voxel of both roots belongs to exactly one leaf.
    let root_size = 8 << 3;
    let mut covered = 0i64;
    for s in &selected {
        covered += i64::from(s.node.size(8)).pow(3);
        assert!(s.node.origin(8).x >= 0 && s.node.origin(8).x + s.node.size(8) <= 2 * root_size);
    }
    assert_eq!(covered, 2 * i64::from(root_size).pow(3));
    let near = selected
        .iter()
        .find(|s| s.node.contains_voxel(8, camera.as_ivec3()))
        .unwrap();
    assert_eq!(near.node.level, 0, "finest at the camera");
    let far = selected
        .iter()
        .find(|s| s.node.contains_voxel(8, IVec3::new(120, 60, 60)))
        .unwrap();
    assert!(far.node.level >= 2, "coarse far away");
    assert!(selected.iter().any(|s| s.seam_faces != 0));
    let flat: Vec<_> = selected
        .iter()
        .filter(|s| s.node.level == 0 && s.seam_faces == 0)
        .collect();
    assert!(!flat.is_empty(), "interior fine nodes have no seams");
    // Hysteresis: a tiny move keeps the same selection.
    let again = selector.select(&roots, camera + Vec3::splat(0.3));
    assert_eq!(again, selected);
    assert_eq!(
        LodNode {
            level: 1,
            coord: IVec3::new(-1, 0, 3)
        }
        .parent(),
        LodNode {
            level: 2,
            coord: IVec3::new(-1, 0, 1)
        }
    );
}

#[test]
fn lod_sampling_and_majority_downsampling() {
    let mut schema = Schema::new();
    let density = schema.channel("density", StorageKind::Dense, -127i8);
    let block = schema.channel("block", StorageKind::Paletted, 0u16);
    let mut volume = Volume::<Cube16>::new(schema);
    for x in 0..32 {
        for z in 0..32 {
            for y in 0..10 {
                volume.set(density, IVec3::new(x, y, z), 50);
                volume.set(block, IVec3::new(x, y, z), if x < 16 { 3 } else { 4 });
            }
        }
    }
    let mut d = Snapshot::new();
    let mut m: Snapshot<u16> = Snapshot::new();
    sample_lod(
        &volume,
        density,
        Some(block),
        LodNode {
            level: 1,
            coord: IVec3::ZERO,
        },
        8,
        1,
        &mut d,
        Some(&mut m),
    );
    assert_eq!(d.edge(), 10);
    assert_eq!(d.at(0, 4, 0) as i8, 50, "y = 8 voxels");
    assert_eq!(d.at(0, 5, 0) as i8, -127, "y = 10 voxels");
    assert_eq!(m.at(8, 0, 0), 4, "x = 16 voxels (the +X padding cell)");
    assert_eq!(m.at(7, 0, 0), 3, "x = 14 voxels");
}

#[test]
fn range_allocator_never_overlaps_and_coalesces() {
    let mut alloc = RangeAllocator::new(1 << 20);
    let mut rng = quasar_core::Rng::seed_from_u64(4);
    let mut live: Vec<Allocation> = Vec::new();
    for step in 0..5000 {
        if !live.is_empty() && (rng.chance(0.45) || step > 4000) {
            let i = rng.range_usize(0..live.len());
            let a = live.swap_remove(i);
            if rng.chance(0.5) {
                alloc.free(a);
            } else {
                alloc.free_after(a, step);
            }
            alloc.retire(step.saturating_sub(3));
        } else if let Some(a) =
            alloc.allocate(rng.range_u64(1..4096), [1, 4, 256][rng.range_usize(0..3)])
        {
            live.push(a);
        }
        let mut sorted = live.clone();
        sorted.sort();
        for pair in sorted.windows(2) {
            assert!(
                pair[0].offset + pair[0].size <= pair[1].offset,
                "overlap at step {step}"
            );
        }
    }
    for a in live.drain(..) {
        alloc.free(a);
    }
    alloc.retire(u64::MAX);
    assert_eq!(alloc.used(), 0);
    assert_eq!(alloc.largest_free(), 1 << 20, "fully coalesced");
    let aligned = alloc.allocate(10, 256).unwrap();
    assert_eq!(aligned.offset % 256, 0);
    assert!(alloc.allocate(2 << 20, 1).is_none());
    alloc.grow(4 << 20);
    assert!(alloc.allocate(2 << 20, 1).is_some());
    let mut arena = PagedArena::new(1024);
    let (a, new_page) = arena.allocate(800, 4).unwrap();
    assert!(new_page);
    let (b, second) = arena.allocate(800, 4).unwrap();
    assert!(second && b.page == 1);
    arena.free_after(a, 7);
    assert_eq!(arena.retire(6), 0);
    assert_eq!(arena.retire(7), 1);
    let (c, reused) = arena.allocate(800, 4).unwrap();
    assert!(!reused && c.page == 0);
    assert!(arena.allocate(2000, 1).is_none());
}

#[test]
fn empty_pages_go_and_their_numbers_come_back() {
    let mut arena = PagedArena::new(1000);
    let full: Vec<_> = (0..4).map(|_| arena.allocate(900, 4).unwrap()).collect();
    assert!(full.iter().all(|(_, new)| *new));
    let pages = [0, 1, 2, 3].map(|i: usize| full[i].0);
    assert_eq!(pages.map(|a| a.page), [0, 1, 2, 3]);
    assert!(arena.release_empty(0).is_empty());

    // A submission still reads the second one.
    arena.free_after(pages[1], 5);
    arena.free(pages[2]);
    assert_eq!((arena.used(), arena.pending_bytes()), (2700, 900));
    assert!(arena.release_empty(1).is_empty(), "one stays");
    assert_eq!(arena.release_empty(0), [2]);
    arena.retire(4);
    assert!(arena.release_empty(0).is_empty());
    arena.retire(5);
    assert_eq!(arena.release_empty(0), [1]);
    assert_eq!((arena.page_count(), arena.used()), (2, 1800));

    // The others stay where they are, and new ones fill the gap.
    let (again, new) = arena.allocate(500, 4).unwrap();
    assert!(new && again.page == 1);
    arena.free(pages[0]);
    arena.free(pages[3]);
    // Into the fullest page that has room.
    let (small, new) = arena.allocate(400, 4).unwrap();
    assert!(!new && small.page == 1);
    let (large, _) = arena.allocate(200, 4).unwrap();
    assert_eq!(large.page, 0);
    assert_eq!(arena.release_empty(0), [3]);
    arena.free(large);
    assert_eq!(arena.release_empty(0), [0]);
    assert_eq!(arena.first_page(), Some(1));
}

#[test]
fn draw_lists_forget_every_record_of_a_chunk() {
    let mut list = DrawList::new();
    let key = |x: i32, layer: Layer, stream: u8| DrawKey {
        grid: GridId(1),
        chunk: IVec3::new(x, 0, 0),
        level: 0,
        layer,
        variant: 0,
        stream,
        facing: None,
    };
    let record = |k: DrawKey, page: u32, first: u32, count: u32| DrawRecord {
        key: k,
        page,
        first,
        count,
        base_vertex: 0,
        min: Vec3::ZERO,
        max: Vec3::splat(16.0),
        instance: k.chunk.x as u32,
        first_cluster: 0,
        clusters: 1,
    };
    list.insert(record(key(0, Layer::Opaque, 0), 0, 0, 10));
    list.insert(record(key(1, Layer::Opaque, 0), 0, 10, 5));
    list.insert(record(key(2, Layer::Opaque, 0), 1, 0, 3));
    list.insert(record(key(0, Layer::Translucent, 0), 0, 15, 2));
    assert_eq!(list.remove_chunk(GridId(1), IVec3::ZERO).len(), 2);
    assert_eq!(list.len(), 2);
}

/// Camera chunk at the origin; the policy refuses it so seeds must bypass
/// `admit`, accumulates entries when asked, and can restrict exits to
/// faces pointing away from the camera.
struct Culler {
    accumulate: bool,
    outward: bool,
}
impl TraversalPolicy for Culler {
    fn admit(&self, chunk: IVec3) -> bool {
        chunk != IVec3::ZERO
    }
    fn admit_seed(&self, _: IVec3) -> bool {
        true
    }
    fn accumulate_entries(&self) -> bool {
        self.accumulate
    }
    fn exits(&self, chunk: IVec3, entered: u8, travelled: u8, connectivity: Connectivity) -> u8 {
        let standard = standard_exits(entered, travelled, connectivity, true);
        if !self.outward {
            return standard;
        }
        let mut mask = 0;
        for face in Face::ALL {
            let n = face.normal();
            if (chunk * n).element_sum() >= 0 {
                mask |= face.bit();
            }
        }
        standard & mask
    }
}

#[test]
fn traversal_policies_accumulate_entries_pick_exits_and_take_seeds() {
    let mut graph = VisibilityGraph::new();
    for chunk in [
        IVec3::new(0, 0, 0),
        IVec3::new(1, 0, 0),
        IVec3::new(0, 0, 1),
        IVec3::new(2, 0, 1),
    ] {
        graph.set(chunk, Connectivity::ALL);
    }
    // Only its west and east faces connect: entered from the north alone
    // it leads nowhere.
    let mut corner = Connectivity::NONE;
    corner.set(Face::NegX, Face::PosX);
    graph.set(IVec3::new(1, 0, 1), corner);
    let first = Culler {
        accumulate: false,
        outward: false,
    };
    let seen = graph.traverse(IVec3::ZERO, &first);
    assert_eq!(seen[0], IVec3::ZERO, "the seed skips admit");
    assert!(seen.contains(&IVec3::new(1, 0, 1)));
    assert!(!seen.contains(&IVec3::new(2, 0, 1)));
    // Entered from the west too in the same wave: the east exit opens.
    let accumulate = Culler {
        accumulate: true,
        outward: false,
    };
    let seen = graph.traverse(IVec3::ZERO, &accumulate);
    assert_eq!(seen.last(), Some(&IVec3::new(2, 0, 1)));
    // Seeds in the given order, each with its entry faces; a repeat keeps
    // its first place. Seeded at the corner by its north face only, the
    // east exit stays shut; by both faces, it opens.
    let seeds = [
        (IVec3::new(1, 0, 1), Face::NegZ.bit()),
        (IVec3::new(0, 0, 1), 0),
        (IVec3::new(1, 0, 1), Face::NegX.bit()),
    ];
    let shut = graph.traverse_from(&seeds, &first);
    assert_eq!(shut[..2], [IVec3::new(1, 0, 1), IVec3::new(0, 0, 1)]);
    assert!(!shut.contains(&IVec3::new(2, 0, 1)));
    let open = graph.traverse_from(&seeds, &accumulate);
    assert!(open.contains(&IVec3::new(2, 0, 1)));
    // Outward exits only: from (1, 0, 0) the traversal never turns back
    // towards x = 0.
    let outward = Culler {
        accumulate: true,
        outward: true,
    };
    let seen = graph.traverse_from(&[(IVec3::new(1, 0, 0), 0)], &outward);
    assert!(!seen.contains(&IVec3::ZERO));
    assert!(!seen.contains(&IVec3::new(0, 0, 1)));
}

/// Admits by payload only (payloads 1 mod 5 are refused).
struct ByPayload {
    seen: std::cell::RefCell<Vec<(IVec3, u32)>>,
}
impl TraversalPolicy for ByPayload {
    fn admit(&self, _: IVec3) -> bool {
        unreachable!("the payload form is used")
    }
    fn admit_with(&self, chunk: IVec3, payload: u32) -> bool {
        self.seen.borrow_mut().push((chunk, payload));
        payload % 5 != 1
    }
    fn admit_seed_with(&self, _: IVec3, _: u32) -> bool {
        true
    }
    fn exits_with(
        &self,
        chunk: IVec3,
        payload: u32,
        entered: u8,
        travelled: u8,
        connectivity: Connectivity,
    ) -> u8 {
        assert_eq!(payload, Self::payload(chunk));
        standard_exits(entered, travelled, connectivity, true)
    }
    fn accumulate_entries(&self) -> bool {
        true
    }
}
impl ByPayload {
    fn payload(c: IVec3) -> u32 {
        ((c.x + 8) * 17 * 17 + (c.y + 8) * 17 + (c.z + 8)) as u32
    }
}

#[test]
fn payloads_reach_the_hooks_and_the_visits_and_reach_marks_survive() {
    let mut graph = VisibilityGraph::new();
    let mut chunks = Vec::new();
    for x in -8..=8 {
        for y in -8..=8 {
            for z in -8..=8 {
                let c = IVec3::new(x, y, z);
                graph.set_with(c, Connectivity::ALL, ByPayload::payload(c));
                chunks.push(c);
            }
        }
    }
    // Far chunks keep theirs too.
    for i in 0..200 {
        let c = IVec3::new(1000 + i, 0, 0);
        graph.set_with(c, Connectivity::ALL, 7);
        assert_eq!(graph.payload(c), Some(7));
    }
    // `set` keeps a payload.
    graph.set(IVec3::ZERO, Connectivity::ALL);
    assert_eq!(
        graph.payload(IVec3::ZERO),
        Some(ByPayload::payload(IVec3::ZERO))
    );
    assert_eq!(graph.reach(IVec3::ZERO), Reach::No, "no traversal yet");
    let policy = ByPayload {
        seen: Default::default(),
    };
    let mut visits = Vec::new();
    graph.traverse_into(&[(IVec3::ZERO, 0)], &policy, &mut visits);
    let plain = graph.traverse_from(&[(IVec3::ZERO, 0)], &policy);
    assert_eq!(
        visits.iter().map(|v| v.chunk).collect::<Vec<_>>(),
        plain,
        "same visits either way"
    );
    let mut each = Vec::new();
    graph.traverse_each(&[(IVec3::ZERO, 0)], &policy, |visit| each.push(visit));
    assert_eq!(each, visits);
    assert!(visits.len() > 100);
    for v in &visits {
        assert_eq!(v.payload, ByPayload::payload(v.chunk));
        assert_eq!(graph.reach(v.chunk), Reach::Visited);
    }
    for &(chunk, payload) in policy.seen.borrow().iter() {
        assert_eq!(payload, ByPayload::payload(chunk));
        if payload % 5 == 1 {
            assert_eq!(graph.reach(chunk), Reach::Rejected);
        }
    }
    assert_eq!(graph.reach(IVec3::new(1000, 0, 0)), Reach::No);
    assert_eq!(graph.reach(IVec3::new(5000, 0, 0)), Reach::No);
}

#[test]
fn a_chunk_that_comes_back_starts_afresh() {
    let mut graph = VisibilityGraph::new();
    let row = |x: i32| IVec3::new(x, -1, -1);
    // Across the origin and brick borders.
    for x in -6..=6 {
        graph.set_with(row(x), Connectivity::ALL, 100);
    }
    let all = Everything;
    assert_eq!(graph.traverse(row(-6), &all).len(), 13);
    // Out goes a whole brick; the row ends before it.
    for x in 0..4 {
        graph.remove(row(x));
        graph.remove(row(x));
    }
    assert_eq!(graph.len(), 9);
    assert_eq!((graph.get(row(0)), graph.payload(row(0))), (None, None));
    assert_eq!(graph.reach(row(0)), Reach::No);
    assert_eq!(
        graph.reach(row(-1)),
        Reach::Visited,
        "others keep their marks"
    );
    // Its storage goes to chunks elsewhere, which know nothing of it.
    let far = IVec3::new(1000, 7, 1000);
    graph.set(far, Connectivity::ALL);
    assert_eq!((graph.payload(far), graph.reach(far)), (Some(0), Reach::No));
    assert_eq!(graph.traverse(far, &all), [far]);
    assert_eq!(graph.traverse(row(-6), &all).len(), 6);
    // Back again, it joins both halves.
    for x in 0..4 {
        graph.set(row(x), Connectivity::ALL);
    }
    assert_eq!(graph.payload(row(0)), Some(0));
    assert_eq!(graph.reach(row(0)), Reach::No);
    assert_eq!(graph.traverse(row(-6), &all).len(), 13);
    assert_eq!(graph.len(), 14);
}

struct Everything;
impl TraversalPolicy for Everything {}

#[test]
fn face_groups_face_the_camera_only_from_their_side() {
    let record = |facing| DrawRecord {
        key: DrawKey {
            grid: GridId(1),
            chunk: IVec3::ZERO,
            level: 0,
            layer: Layer::Opaque,
            variant: 0,
            stream: 0,
            facing,
        },
        page: 0,
        first: 0,
        count: 1,
        base_vertex: 0,
        min: Vec3::new(0.0, 4.0, 0.0),
        max: Vec3::new(16.0, 9.0, 16.0),
        instance: 0,
        first_cluster: 0,
        clusters: 1,
    };
    let up = record(Some(quasar_voxel::Face::PosY));
    let down = record(Some(quasar_voxel::Face::NegY));
    let any = record(None);
    // Above the group: its up faces can face the camera, its down faces
    // only while the camera is below their highest plane.
    assert!(up.faces_camera(Vec3::new(8.0, 20.0, 8.0)));
    assert!(!down.faces_camera(Vec3::new(8.0, 20.0, 8.0)));
    assert!(down.faces_camera(Vec3::new(8.0, 8.0, 8.0)));
    assert!(up.faces_camera(Vec3::new(8.0, 8.0, 8.0)));
    assert!(!up.faces_camera(Vec3::new(8.0, 4.0, 8.0)), "edge-on");
    assert!(any.faces_camera(Vec3::new(8.0, -100.0, 8.0)));
}

#[test]
fn the_frustum_agrees_with_testing_each_plane() {
    use quasar_spatial::{Aabb, ClipDepth, Frustum};
    let eye = Vec3::new(8.0, 200.5, -3.0);
    let projection = quasar_math::perspective(1.2, 1.6, 0.05, 600.0).unwrap();
    let (mut seen, mut hidden) = (0, 0);
    for look in [
        Vec3::new(1.0, -0.25, 0.35),
        Vec3::NEG_X,
        Vec3::new(-0.3, 0.9, -0.6),
        Vec3::Z,
    ] {
        let view = quasar_math::look_at(eye, eye + look, Vec3::Y).unwrap();
        let matrix = projection * view;
        // No range limit: only the planes decide.
        let chunks = ChunkFrustum::new(matrix, 16, eye, f32::INFINITY);
        let planes = Frustum::from_view_projection(
            matrix.as_dmat4().to_cols_array_2d(),
            ClipDepth::ZeroToOne,
        )
        .unwrap();
        for i in 0..40 * 24 * 40 {
            let chunk = IVec3::new(i % 40 - 20, i / 1600, i / 40 % 40 - 20);
            let min = chunk.as_dvec3() * 16.0;
            let aabb = Aabb::new(min.to_array(), (min + 16.0).to_array()).unwrap();
            let expected = planes.intersects_aabb(&aabb);
            assert_eq!(chunks.contains(chunk), expected, "{chunk}, looking {look}");
            *(if expected { &mut seen } else { &mut hidden }) += 1;
        }
    }
    assert!(seen > 1000 && hidden > 1000, "{seen} seen, {hidden} hidden");
}

#[test]
fn every_viewer_gets_its_nearest_chunks_first() {
    let planner = StreamingPlanner::new(StreamBudget {
        max_loads: 10,
        max_unloads: 0,
    });
    // Two viewers 10 chunks apart that both want the chunks between them.
    let viewers = [8.0, 168.0].map(|x| {
        let mut viewer = Viewer::new(Vec3::new(x, 8.0, 8.0), 12);
        viewer.vertical = Some((0, 0));
        viewer
    });
    let plan = planner.plan(16, &viewers, &[]);
    assert_eq!(plan.load[..2], [IVec3::ZERO, IVec3::new(10, 0, 0)]);
}

/// A view that keeps its chunks while more of the world arrives: away from
/// `camera` only, and every way into a chunk counts.
struct Keeps {
    camera: IVec3,
}
impl TraversalPolicy for Keeps {
    fn admit(&self, chunk: IVec3) -> bool {
        // A few that are out of sight.
        chunk.x.rem_euclid(5) != 3 || chunk.y.rem_euclid(3) != 1
    }
    fn accumulate_entries(&self) -> bool {
        true
    }
    fn exits(&self, chunk: IVec3, entered: u8, _: u8, connectivity: Connectivity) -> u8 {
        let away = |face: &Face| ((chunk - self.camera) * face.normal()).element_sum() >= 0;
        let away = Face::ALL.into_iter().filter(away);
        standard_exits(entered, 0, connectivity, true) & away.fold(0, |all, face| all | face.bit())
    }
}

#[test]
fn an_extended_traversal_visits_what_a_new_one_would() {
    let mut rng = quasar_core::Rng::seed_from_u64(348);
    let camera = IVec3::new(4, 4, 4);
    let policy = Keeps { camera };
    let (mut late, mut most) = (0, 0);
    for _ in 0..40 {
        let mut graph = VisibilityGraph::new();
        let mut masks = std::collections::HashMap::new();
        graph.set(camera, Connectivity::ALL);
        let mut seen: Vec<_> = graph.traverse(camera, &policy);
        for _ in 0..60 {
            // Chunks arrive, some shut at first, and open up bit by bit.
            let mut grown = Vec::new();
            for _ in 0..rng.range_u32(1..100) {
                let chunk = IVec3::from_array([0; 3].map(|_| rng.range_u32(0..9) as i32));
                if chunk == camera {
                    continue;
                }
                let mask: &mut Connectivity = masks.entry(chunk).or_default();
                mask.0 |= (rng.next_u32() & rng.next_u32()) as u16 & 0x7fff;
                graph.set(chunk, *mask);
                grown.push(chunk);
            }
            let before = seen.len();
            assert!(graph.extend_each(&grown, &policy, |visit| seen.push(visit.chunk)));
            late += seen.len() - before;
            assert!(seen.iter().all(|&c| graph.reach(c) == Reach::Visited));
            let mut new = VisibilityGraph::new();
            new.set(camera, Connectivity::ALL);
            masks.iter().for_each(|(&c, &m)| new.set(c, m));
            let sorted = |chunks: &[IVec3]| {
                let mut chunks: Vec<_> = chunks.iter().map(|c| c.to_array()).collect();
                chunks.sort_unstable();
                chunks
            };
            assert_eq!(sorted(&seen), sorted(&new.traverse(camera, &policy)));
        }
        most = most.max(seen.len());
    }
    assert!(late > 5000 && most > 300, "{late} {most}");
}

#[test]
fn a_traversal_is_not_extended_when_it_can_no_longer_be_right() {
    let row = |x| IVec3::new(x, 0, 0);
    let policy = Keeps { camera: row(0) };
    let none = |_: Visit| panic!("nothing to visit");
    let mut graph = VisibilityGraph::new();
    assert!(!graph.extend_each(&[], &policy, none));
    for x in [0, 1, 2, 7] {
        graph.set(row(x), Connectivity::ALL);
    }
    graph.traverse(row(0), &policy);
    assert!(graph.extend_each(&[row(1), row(50)], &policy, none));
    // Not visited: it may shrink or go.
    graph.set(row(7), Connectivity::NONE);
    graph.remove(row(7));
    assert!(graph.extend_each(&[], &policy, none));
    // A visited one may not.
    graph.set(row(2), Connectivity::NONE);
    assert!(!graph.extend_each(&[row(2)], &policy, none));
    graph.traverse(row(0), &policy);
    graph.remove(row(2));
    graph.set(row(2), Connectivity::ALL);
    assert!(!graph.extend_each(&[row(2)], &policy, none));
    // Where the camera is arrives last.
    graph.remove(row(0));
    assert!(graph.traverse(row(0), &policy).is_empty());
    graph.set(row(0), Connectivity::ALL);
    assert!(!graph.extend_each(&[row(0)], &policy, none));
}
