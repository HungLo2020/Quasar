//! `VisibilityGraph::traverse_each` with a game policy against a
//! hand-written, slot-linked section traversal.
//!
//! ```text
//! cargo run --release -p quasar-voxel-view --example traversal_benchmark [-- --check]
//! ```
//!
//! 65 x 65 and 33 x 33 column worlds, 24 sections high, camera inside it, 600-block
//! perspective frustum, and a camera-relative policy of the kind voxel
//! renderers use: its own face order, `admit` = distance + frustum box,
//! `exits` = faces connected to an entry face and pointing away from the
//! camera, entries accumulated. The policy reads the game's own per-section
//! data through the payload stored with each mask. The reference does the
//! same with everything about a section in one record, neighbour links
//! included, and no hashing at all. The "cheap policy" cases replace the
//! frustum by a few integer sums, so that the walk itself is what's measured.
//! The "no lookup" cases take each section's coordinates from the graph
//! instead of the game's data. "one visit" is the fixed cost of a traversal.
//! Both must visit the same sections in the same order. Prints JSON; with
//! `--check`, exits non-zero when the visits differ, one visit takes over 2 us
//! or the graph is more than 1.3x slower (medians, run in
//! alternating order; it is 1.0x to 1.15x on a quiet machine). The full checks
//! also run it with `CARGO_PROFILE_RELEASE_LTO=off`, the build in which hooks
//! that are not inlined show most.
use quasar_core::Rng;
use quasar_math::{IVec3, Vec3, look_at, perspective};
use quasar_voxel::Face;
use quasar_voxel_view::{ChunkFrustum, Connectivity, TraversalPolicy, VisibilityGraph};
use std::time::Instant;

const HEIGHT: i32 = 24;
const ROUNDS: usize = 101;
/// Traversals per measurement.
const REPEAT: u32 = 4;
const EDGE: usize = 16;
const ORDER: [Face; 6] = [
    Face::NegY,
    Face::PosY,
    Face::NegZ,
    Face::PosZ,
    Face::NegX,
    Face::PosX,
];
const ALL: u8 = 0x3f;
const NONE: u32 = u32::MAX;

/// The game's sections, in one array.
struct World {
    /// Sections from the centre to the edge, east and north.
    half: i32,
    coords: Vec<IVec3>,
    masks: Vec<Connectivity>,
    /// Neighbour slot per face (`Face::index` order), or `NONE`.
    links: Vec<[u32; 6]>,
}

#[derive(Clone, Copy, PartialEq)]
enum Ground {
    /// Few sections under the ground are open.
    Solid,
    /// Most are open or partly open.
    Caves,
    /// None: every step down is refused.
    Sealed,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Frustum and distance, on coordinates read through the payload.
    Lookup,
    /// The same, on the coordinates the graph passes.
    Plain,
    /// Integer sums, on coordinates read through the payload.
    Cheap,
}

fn slot_of(half: i32, c: IVec3) -> Option<u32> {
    let side = 2 * half + 1;
    let inside = c.x.abs() <= half && c.z.abs() <= half && (0..HEIGHT).contains(&c.y);
    inside.then(|| (((c.x + half) * side + (c.z + half)) * HEIGHT + c.y) as u32)
}

fn world(half: i32, ground: Ground) -> World {
    let caves = ground == Ground::Caves;
    let mut rng = Rng::seed_from_u64(if caves { 2 } else { 1 });
    let n = ((2 * half + 1).pow(2) * HEIGHT) as usize;
    let mut coords = vec![IVec3::ZERO; n];
    let mut masks = vec![Connectivity::NONE; n];
    for x in -half..=half {
        for z in -half..=half {
            // Rolling ground: solid below, open above, mixed at the surface.
            let surface =
                8 + ((x as f32 * 0.21).sin() * 2.0 + (z as f32 * 0.17).cos() * 2.0) as i32;
            for y in 0..HEIGHT {
                let c = IVec3::new(x, y, z);
                let i = slot_of(half, c).unwrap() as usize;
                coords[i] = c;
                // Caves: most underground sections are open or partly
                // open; otherwise few are.
                let roll = rng.range_u32(0..10);
                masks[i] = if ground == Ground::Sealed {
                    if y >= HEIGHT / 2 {
                        Connectivity::ALL
                    } else {
                        Connectivity::NONE
                    }
                } else if y > surface || (caves && y < surface && roll < 4) {
                    Connectivity::ALL
                } else if y == surface || roll < if caves { 8 } else { 3 } {
                    Connectivity(rng.range_u32(0..0x8000) as u16)
                } else {
                    Connectivity::NONE
                };
            }
        }
    }
    let links = coords
        .iter()
        .map(|&c| Face::ALL.map(|f| slot_of(half, c + f.normal()).unwrap_or(NONE)))
        .collect();
    World {
        half,
        coords,
        masks,
        links,
    }
}

fn outward(chunk: IVec3, camera: IVec3) -> u8 {
    let mut faces = 0;
    for (axis, (neg, pos)) in [
        (Face::NegX, Face::PosX),
        (Face::NegY, Face::PosY),
        (Face::NegZ, Face::PosZ),
    ]
    .into_iter()
    .enumerate()
    {
        if chunk[axis] <= camera[axis] {
            faces |= neg.bit();
        }
        if chunk[axis] >= camera[axis] {
            faces |= pos.bit();
        }
    }
    faces
}

fn exits(entered: u8, mask: Connectivity, chunk: IVec3, camera: IVec3) -> u8 {
    let open = if entered == 0 {
        ALL
    } else {
        mask.exits_any(entered)
    };
    open & outward(chunk, camera)
}

/// The game policy over the graph: payload = section slot. With `LOOKUP`, a
/// section's coordinates come from the game's data, else from the graph.
struct Policy<'a, S, const LOOKUP: bool> {
    world: &'a World,
    sees: S,
    camera: IVec3,
}

impl<S, const LOOKUP: bool> Policy<'_, S, LOOKUP> {
    #[inline]
    fn at(&self, chunk: IVec3, payload: u32) -> IVec3 {
        if LOOKUP {
            self.world.coords[payload as usize]
        } else {
            chunk
        }
    }
}

impl<S: Fn(IVec3) -> bool, const LOOKUP: bool> TraversalPolicy for Policy<'_, S, LOOKUP> {
    fn face_order(&self) -> [Face; 6] {
        ORDER
    }
    #[inline]
    fn admit_with(&self, chunk: IVec3, payload: u32) -> bool {
        (self.sees)(self.at(chunk, payload))
    }
    fn admit_seed_with(&self, _: IVec3, _: u32) -> bool {
        true
    }
    #[inline]
    fn exits_with(&self, chunk: IVec3, payload: u32, entered: u8, _: u8, mask: Connectivity) -> u8 {
        exits(entered, mask, self.at(chunk, payload), self.camera)
    }
    fn accumulate_entries(&self) -> bool {
        true
    }
}

/// A section of the hand-written traversal: all it needs in one record.
#[derive(Clone)]
struct Section {
    at: IVec3,
    links: [u32; 6],
    mask: Connectivity,
    entered: u8,
    mark: u32,
    queued: u32,
}

/// The hand-written traversal.
struct Reference {
    sections: Vec<Section>,
    epoch: u32,
    queue: Vec<u32>,
}

impl Reference {
    fn new(world: &World) -> Self {
        let sections = (0..world.coords.len()).map(|i| Section {
            at: world.coords[i],
            links: world.links[i],
            mask: world.masks[i],
            entered: 0,
            mark: 0,
            queued: 0,
        });
        Self {
            sections: sections.collect(),
            epoch: 0,
            queue: Vec::new(),
        }
    }

    fn run(&mut self, sees: impl Fn(IVec3) -> bool, start: u32, camera: IVec3) {
        self.epoch += 2;
        let (visited, rejected) = (self.epoch, self.epoch + 1);
        self.queue.clear();
        let first = &mut self.sections[start as usize];
        (first.mark, first.queued, first.entered) = (visited, 0, 0);
        self.queue.push(start);
        let mut head = 0;
        while head < self.queue.len() {
            let here = &self.sections[self.queue[head] as usize];
            head += 1;
            let out = exits(here.entered, here.mask, here.at, camera);
            if out == 0 {
                continue;
            }
            let links = here.links;
            for face in ORDER {
                if out & face.bit() == 0 {
                    continue;
                }
                let next = links[face.index()];
                if next == NONE {
                    continue;
                }
                let section = &mut self.sections[next as usize];
                if section.mark == visited {
                    if section.queued as usize >= head {
                        section.entered |= face.opposite().bit();
                    }
                    continue;
                }
                if section.mark == rejected {
                    continue;
                }
                if !sees(section.at) {
                    section.mark = rejected;
                    continue;
                }
                section.mark = visited;
                section.queued = self.queue.len() as u32;
                section.entered = face.opposite().bit();
                self.queue.push(next);
            }
        }
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// One world, view and pair of traversals, measured in turns.
struct Case {
    visits: usize,
    same_visits: bool,
    graph_ms: f64,
    reference_ms: f64,
}

fn measure<const LOOKUP: bool>(
    world: &World,
    camera: IVec3,
    sees: impl Fn(IVec3) -> bool + Copy,
) -> Case {
    let mut graph = VisibilityGraph::new();
    for (i, (&c, &mask)) in world.coords.iter().zip(&world.masks).enumerate() {
        graph.set_with(c, mask, i as u32);
    }
    let policy = Policy::<_, LOOKUP> {
        world,
        sees,
        camera,
    };
    let mut reference = Reference::new(world);
    let start = slot_of(world.half, camera).unwrap();
    let mut visits: Vec<u32> = Vec::new();
    let (mut graph_ms, mut reference_ms) = (Vec::new(), Vec::new());
    // Alternate which runs first, so neither gets the other's warm
    // caches every time.
    for round in 0..ROUNDS {
        for graph_turn in [round % 2 == 0, round % 2 == 1] {
            let t = Instant::now();
            for _ in 0..REPEAT {
                if graph_turn {
                    visits.clear();
                    graph.traverse_each(&[(camera, 0)], &policy, |v| visits.push(v.payload));
                } else {
                    reference.run(sees, start, camera);
                }
            }
            let ms = t.elapsed().as_secs_f64() * 1e3 / f64::from(REPEAT);
            if graph_turn {
                graph_ms.push(ms);
            } else {
                reference_ms.push(ms);
            }
        }
    }
    Case {
        visits: visits.len(),
        same_visits: visits == reference.queue,
        graph_ms: median(graph_ms),
        reference_ms: median(reference_ms),
    }
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let mut ok = true;
    let mut cases = Vec::new();
    for (name, half, ground, kind) in [
        ("open", 32, Ground::Solid, Kind::Lookup),
        ("caves", 32, Ground::Caves, Kind::Lookup),
        ("sealed", 32, Ground::Sealed, Kind::Lookup),
        ("small", 16, Ground::Solid, Kind::Lookup),
        ("open, no lookup", 32, Ground::Solid, Kind::Plain),
        ("small, no lookup", 16, Ground::Solid, Kind::Plain),
        ("open, cheap policy", 32, Ground::Solid, Kind::Cheap),
        ("sealed, cheap policy", 32, Ground::Sealed, Kind::Cheap),
        ("small, cheap policy", 16, Ground::Solid, Kind::Cheap),
    ] {
        let world = world(half, ground);
        // Camera: above the ground in the open case, inside it for caves.
        let height = if ground == Ground::Caves { 4.5 } else { 12.5 };
        let eye = Vec3::new(8.0, height * EDGE as f32, 8.0);
        let camera = (eye / EDGE as f32).floor().as_ivec3();
        let case = if kind == Kind::Cheap {
            // Half the horizon, in whole sections.
            measure::<true>(&world, camera, |c: IVec3| {
                let d = c - camera;
                d.x * d.x + d.z * d.z <= 32 * 32 && 2 * d.x + d.z >= -2
            })
        } else {
            let view = look_at(eye, eye + Vec3::new(1.0, -0.25, 0.35), Vec3::Y).unwrap();
            let projection = perspective(70f32.to_radians(), 16.0 / 9.0, 0.05, 600.0).unwrap();
            let frustum = ChunkFrustum::new(projection * view, EDGE, eye, 600.0);
            let sees = |c| frustum.contains(c);
            if kind == Kind::Lookup {
                measure::<true>(&world, camera, sees)
            } else {
                measure::<false>(&world, camera, sees)
            }
        };
        let ratio = case.graph_ms / case.reference_ms;
        ok &= case.same_visits && ratio <= 1.3;
        cases.push(format!(
            "{{\"case\":\"{name}\",\"visits\":{},\"same_visits\":{},\"graph_ms\":{:.3},\
             \"reference_ms\":{:.3},\"ratio\":{ratio:.2}}}",
            case.visits, case.same_visits, case.graph_ms, case.reference_ms
        ));
    }
    // What a traversal costs before its first visit: only the camera's
    // section is seen, in a small world.
    let world = world(16, Ground::Solid);
    let camera = IVec3::new(0, 12, 0);
    let one = measure::<true>(&world, camera, |c| c == camera);
    ok &= one.same_visits && one.visits == 1 && one.graph_ms <= 0.002;
    cases.push(format!(
        "{{\"case\":\"one visit\",\"visits\":{},\"same_visits\":{},\"graph_ns\":{:.0},\
         \"reference_ns\":{:.0}}}",
        one.visits,
        one.same_visits,
        one.graph_ms * 1e6,
        one.reference_ms * 1e6
    ));
    println!("[{}]", cases.join(",\n "));
    if check && !ok {
        eprintln!(
            "traversal benchmark: visits differ, the graph is over 1.3x the reference, or one visit takes over 2 us"
        );
        std::process::exit(1);
    }
}
