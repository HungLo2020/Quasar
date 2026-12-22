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
//! same with neighbour links between section slots and no hashing at all.
//! Both must visit the same sections in the same order. Prints JSON; with
//! `--check`, exits non-zero when the visits differ or the graph is more
//! than 1.3x slower (median of 201 traversals each, run in alternating
//! order; it is about 1.1x on a quiet machine).
use quasar_core::Rng;
use quasar_math::{IVec3, Vec3, look_at, perspective};
use quasar_voxel::Face;
use quasar_voxel_view::{ChunkFrustum, Connectivity, TraversalPolicy, VisibilityGraph};
use std::time::Instant;

const HEIGHT: i32 = 24;
const ROUNDS: usize = 201;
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

/// The game policy over the graph: payload = section slot.
struct Policy<'a> {
    world: &'a World,
    frustum: &'a ChunkFrustum,
    camera: IVec3,
}

impl TraversalPolicy for Policy<'_> {
    fn face_order(&self) -> [Face; 6] {
        ORDER
    }
    #[inline]
    fn admit_with(&self, _: IVec3, payload: u32) -> bool {
        self.frustum.contains(self.world.coords[payload as usize])
    }
    fn admit_seed_with(&self, _: IVec3, _: u32) -> bool {
        true
    }
    #[inline]
    fn exits_with(&self, _: IVec3, payload: u32, entered: u8, _: u8, mask: Connectivity) -> u8 {
        exits(
            entered,
            mask,
            self.world.coords[payload as usize],
            self.camera,
        )
    }
    fn accumulate_entries(&self) -> bool {
        true
    }
}

/// The hand-written traversal's per-traversal state.
struct Reference {
    marks: Vec<u32>,
    queued: Vec<u32>,
    entered: Vec<u8>,
    epoch: u32,
    queue: Vec<u32>,
}

impl Reference {
    fn run(&mut self, world: &World, frustum: &ChunkFrustum, start: u32, camera: IVec3) {
        self.epoch += 2;
        let (visited, rejected) = (self.epoch, self.epoch + 1);
        self.queue.clear();
        self.marks[start as usize] = visited;
        self.queued[start as usize] = 0;
        self.entered[start as usize] = 0;
        self.queue.push(start);
        let mut head = 0;
        while head < self.queue.len() {
            let here = self.queue[head] as usize;
            head += 1;
            let out = exits(
                self.entered[here],
                world.masks[here],
                world.coords[here],
                camera,
            );
            if out == 0 {
                continue;
            }
            for face in ORDER {
                if out & face.bit() == 0 {
                    continue;
                }
                let next = world.links[here][face.index()];
                if next == NONE {
                    continue;
                }
                let n = next as usize;
                let mark = self.marks[n];
                if mark == visited {
                    if self.queued[n] as usize >= head {
                        self.entered[n] |= face.opposite().bit();
                    }
                    continue;
                }
                if mark == rejected {
                    continue;
                }
                if !frustum.contains(world.coords[n]) {
                    self.marks[n] = rejected;
                    continue;
                }
                self.marks[n] = visited;
                self.queued[n] = self.queue.len() as u32;
                self.entered[n] = face.opposite().bit();
                self.queue.push(next);
            }
        }
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let mut ok = true;
    let mut cases = Vec::new();
    for (name, half, ground) in [
        ("open", 32, Ground::Solid),
        ("caves", 32, Ground::Caves),
        ("sealed", 32, Ground::Sealed),
        ("small", 16, Ground::Solid),
    ] {
        let caves = ground == Ground::Caves;
        let world = world(half, ground);
        // Camera: above the ground in the open case, inside it for caves.
        let eye = if caves {
            Vec3::new(8.0, 4.5 * EDGE as f32, 8.0)
        } else {
            Vec3::new(8.0, 12.5 * EDGE as f32, 8.0)
        };
        let camera = (eye / EDGE as f32).floor().as_ivec3();
        let view = look_at(eye, eye + Vec3::new(1.0, -0.25, 0.35), Vec3::Y).unwrap();
        let projection = perspective(70f32.to_radians(), 16.0 / 9.0, 0.05, 600.0).unwrap();
        let frustum = ChunkFrustum::new(projection * view, EDGE, eye, 600.0);
        let mut graph = VisibilityGraph::new();
        for (i, (&c, &mask)) in world.coords.iter().zip(&world.masks).enumerate() {
            graph.set_with(c, mask, i as u32);
        }
        let policy = Policy {
            world: &world,
            frustum: &frustum,
            camera,
        };
        let n = world.coords.len();
        let mut reference = Reference {
            marks: vec![0; n],
            queued: vec![0; n],
            entered: vec![0; n],
            epoch: 0,
            queue: Vec::new(),
        };
        let start = slot_of(world.half, camera).unwrap();
        let mut visits: Vec<u32> = Vec::new();
        let (mut graph_ms, mut reference_ms) = (Vec::new(), Vec::new());
        // Alternate which runs first, so neither gets the other's warm
        // caches every time.
        for round in 0..ROUNDS {
            for graph_turn in [round % 2 == 0, round % 2 == 1] {
                let t = Instant::now();
                if graph_turn {
                    visits.clear();
                    graph.traverse_each(&[(camera, 0)], &policy, |v| visits.push(v.payload));
                    graph_ms.push(t.elapsed().as_secs_f64() * 1e3);
                } else {
                    reference.run(&world, &frustum, start, camera);
                    reference_ms.push(t.elapsed().as_secs_f64() * 1e3);
                }
            }
        }
        let same = visits == reference.queue;
        let (g, r) = (median(graph_ms), median(reference_ms));
        let ratio = g / r;
        ok &= same && ratio <= 1.3;
        cases.push(format!(
            "{{\"case\":\"{name}\",\"visits\":{},\"same_visits\":{same},\"graph_ms\":{g:.3},\
             \"reference_ms\":{r:.3},\"ratio\":{ratio:.2}}}",
            visits.len()
        ));
    }
    println!("[{}]", cases.join(",\n "));
    if check && !ok {
        eprintln!("traversal benchmark: visits differ or the graph is over 1.3x the reference");
        std::process::exit(1);
    }
}
