//! What light bounces off, on the graphics card: the shapes, sorted so that
//! rays find what they hit, and where they are.
use super::*;
use crate::bounce_mesh::{Around, Node, sorted};
use quasar_math::Vec3;

/// Most things that rays are aimed at because they glow.
pub(crate) const MAX_GLOWING: usize = 64;
/// How much larger the boxes may get, all together, while things move, before
/// they are sorted again.
const LOOSE: f32 = 1.5;

pub(crate) fn storage(gpu: &Gpu, label: &str, size: u64) -> Buffer {
    gpu.device.create_buffer(&BufferDescriptor {
        label: Some(label),
        size: size.max(256),
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// The shapes on the graphics card, one after the other.
struct Shapes {
    nodes: Buffer,
    triangles: Buffer,
    /// How many are used.
    used: [u64; 2],
    /// Where each begins, and the mesh.
    places: HashMap<u64, ([u32; 2], BounceMesh)>,
}

const NODE_BYTES: u64 = 32;
const TRIANGLE_BYTES: u64 = 48;
const THING_BYTES: usize = 80;

impl Shapes {
    fn new(gpu: &Gpu, nodes: u64, triangles: u64) -> Self {
        Self {
            nodes: storage(gpu, "bounce boxes", nodes * NODE_BYTES),
            triangles: storage(gpu, "bounce triangles", triangles * TRIANGLE_BYTES),
            used: [0; 2],
            places: HashMap::new(),
        }
    }

    fn size(mesh: &BounceMesh) -> [u64; 2] {
        [mesh.nodes().len() as u64, mesh.triangles() as u64]
    }

    fn fits(&self, mesh: &BounceMesh) -> bool {
        let [nodes, triangles] = Self::size(mesh);
        (self.used[0] + nodes) * NODE_BYTES <= self.nodes.size()
            && (self.used[1] + triangles) * TRIANGLE_BYTES <= self.triangles.size()
    }

    fn put(&mut self, gpu: &Gpu, mesh: &BounceMesh) {
        let at = self.used.map(|v| v as u32);
        let mut data = Vec::with_capacity(mesh.nodes().len() * NODE_BYTES as usize);
        for node in mesh.nodes() {
            node.write(at[usize::from(node.count > 0)], &mut data);
        }
        let start = self.used[0] * NODE_BYTES;
        gpu.queue.write_buffer(&self.nodes, start, &data);
        let corners = mesh.corners().iter().flat_map(|t| {
            let [a, b, c] = t.map(Vec3::from);
            [a, b - a, c - a].map(|v| v.extend(0.0).to_array())
        });
        let data = bytes(corners.flatten());
        let start = self.used[1] * TRIANGLE_BYTES;
        gpu.queue.write_buffer(&self.triangles, start, &data);
        let [nodes, triangles] = Self::size(mesh);
        self.used[0] += nodes;
        self.used[1] += triangles;
        self.places.insert(mesh.id(), (at, mesh.clone()));
    }
}

/// The ball around a thing.
pub fn ball(thing: &BounceThing) -> (Vec3, f32) {
    let around = thing.mesh.around(&thing.place);
    let middle = (around.min + around.max) * 0.5;
    (middle, (around.max - around.min).length() * 0.5)
}

/// Something on the graphics card, as the shader has it.
struct Known<'a> {
    thing: &'a BounceThing,
    /// The first box of its shape.
    root: u32,
    mirrored: bool,
}

impl Known<'_> {
    /// `glowing` is its place among the [`BounceThings::glowing`], from 1.
    fn line(&self, glowing: usize) -> Vec<u8> {
        let thing = self.thing;
        let inside = thing.place.inverse();
        let m = inside.matrix3.transpose();
        let rows = [m.x_axis, m.y_axis, m.z_axis];
        let mut line = Vec::with_capacity(THING_BYTES / 4);
        for (row, shift) in rows.iter().zip(inside.translation.to_array()) {
            line.extend(row.to_array());
            line.push(shift);
        }
        let flags = u8::from(thing.double_sided)
            + 2 * u8::from(thing.shadows)
            + 4 * u8::from(self.mirrored);
        // Something that gives everything back would get brighter for ever.
        line.extend(thing.color.map(|c| c.clamp(0.0, 0.95)));
        line.push(f32::from(flags) + 8.0 * glowing as f32);
        line.extend(thing.glow.map(|c| c.max(0.0)));
        line.push(f32::from_bits(self.root));
        bytes(line)
    }
}

fn glows(thing: &BounceThing) -> bool {
    thing.glow.iter().any(|g| *g > 0.0)
}

/// The things that light bounces off.
pub(crate) struct BounceThings {
    shapes: Shapes,
    pub list: Vec<BounceThing>,
    /// Which line each has, or none ([`u32::MAX`]).
    lines: Vec<u32>,
    /// The boxes around those with a line, and the boxes around these.
    around: Vec<Around>,
    pub boxes: Vec<Node>,
    /// How large those were together once they were sorted.
    size: f32,
    /// The balls around those that glow, and their lines.
    pub glowing: Vec<([f32; 4], u32)>,
    /// The boxes and the lines, once there are any.
    pub buffers: Option<[Buffer; 2]>,
}

impl BounceThings {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            shapes: Shapes::new(gpu, 1024, 1024),
            list: Vec::new(),
            lines: Vec::new(),
            around: Vec::new(),
            boxes: Vec::new(),
            size: 0.0,
            glowing: Vec::new(),
            buffers: None,
        }
    }

    /// The boxes and the triangles of the shapes.
    pub fn shapes(&self) -> [&Buffer; 2] {
        [&self.shapes.nodes, &self.shapes.triangles]
    }

    pub fn count(&self) -> usize {
        self.around.len()
    }

    /// Puts the shapes of `things` on the graphics card, as far as there is
    /// room.
    fn load(&mut self, gpu: &Gpu, things: &[BounceThing]) {
        let mut new: HashMap<u64, &BounceMesh> = HashMap::new();
        for thing in things {
            if !self.shapes.places.contains_key(&thing.mesh.id()) {
                new.insert(thing.mesh.id(), &thing.mesh);
            }
        }
        if new.is_empty() {
            return;
        }
        let needed = |m: &BounceMesh, a: [u64; 2]| {
            let [n, t] = Shapes::size(m);
            [a[0] + n, a[1] + t]
        };
        let mut new: Vec<&BounceMesh> = new.into_values().collect();
        new.sort_by_key(|m| m.id());
        let total = new.iter().fold(self.shapes.used, |a, m| needed(m, a));
        if total[0] * NODE_BYTES > self.shapes.nodes.size()
            || total[1] * TRIANGLE_BYTES > self.shapes.triangles.size()
        {
            // Only what is there now, with room for more.
            let mut live: HashMap<u64, BounceMesh> = HashMap::new();
            for thing in things {
                live.insert(thing.mesh.id(), thing.mesh.clone());
            }
            let all = live.values().fold([0; 2], |a, m| needed(m, a));
            let limits = gpu.device.limits();
            let most = limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size);
            let [nodes, triangles] = all.map(|v| v + v / 2 + 256);
            self.shapes = Shapes::new(
                gpu,
                nodes.min(most / NODE_BYTES),
                triangles.min(most / TRIANGLE_BYTES),
            );
            // The small ones first, if there isn't room for all.
            let mut live: Vec<BounceMesh> = live.into_values().collect();
            live.sort_by_key(|m| (m.triangles(), m.id()));
            for mesh in live {
                if self.shapes.fits(&mesh) {
                    self.shapes.put(gpu, &mesh);
                }
            }
            return;
        }
        for mesh in new {
            self.shapes.put(gpu, mesh);
        }
    }

    fn known<'a>(&self, thing: &'a BounceThing) -> Option<Known<'a>> {
        let ([root, _], _) = self.shapes.places.get(&thing.mesh.id())?;
        let turned = thing.place.matrix3.determinant();
        let sound = thing.place.is_finite() && turned.abs() > 1e-12;
        (sound && thing.mesh.triangles() > 0).then_some(Known {
            thing,
            root: *root,
            mirrored: turned < 0.0,
        })
    }

    /// Puts `things` there, seen from `middle`. Says where the ones that
    /// changed were and are, unless that may be everywhere.
    pub fn set(&mut self, gpu: &Gpu, things: &[BounceThing], middle: Vec3) -> Option<Vec<Around>> {
        let moved = self.move_some(gpu, things);
        if moved.is_none() {
            self.load(gpu, things);
            self.list = things.to_vec();
            self.arrange(gpu, middle);
        }
        moved
    }

    /// Changes only the lines of the few that moved, if that is all.
    fn move_some(&mut self, gpu: &Gpu, things: &[BounceThing]) -> Option<Vec<Around>> {
        let [boxes, lines] = self.buffers.as_ref()?;
        if things.len() != self.list.len() {
            return None;
        }
        let pairs = self.list.iter().zip(things).enumerate();
        let changed: Vec<usize> = pairs
            .filter(|(_, (a, b))| a != b)
            .map(|(i, _)| i)
            .take(things.len() / 8 + 2)
            .collect();
        let simple = |&i: &usize| {
            let (old, new) = (&self.list[i], &things[i]);
            let same = old.mesh == new.mesh && self.lines[i] != u32::MAX;
            same && !glows(old) && !glows(new) && self.known(new).is_some()
        };
        if changed.len() > things.len() / 8 + 1 || !changed.iter().all(simple) {
            return None;
        }
        let mut moved = Vec::with_capacity(changed.len() * 2);
        for i in changed {
            let line = self.lines[i] as usize;
            let new = things[i].mesh.around(&things[i].place);
            moved.extend([self.around[line], new]);
            self.around[line] = new;
            let start = (line * THING_BYTES) as u64;
            let data = self.known(&things[i])?.line(0);
            gpu.queue.write_buffer(lines, start, &data);
            self.list[i] = things[i].clone();
        }
        // What is in a box comes after it.
        for i in (0..self.boxes.len()).rev() {
            let Node { first, count, .. } = self.boxes[i];
            let first = first as usize;
            let around = if count > 0 {
                let inside = &self.around[first..first + count as usize];
                inside.iter().copied().fold(Around::NOTHING, Around::with)
            } else {
                self.boxes[first]
                    .around()
                    .with(self.boxes[first + 1].around())
            };
            self.boxes[i].min = around.min.to_array();
            self.boxes[i].max = around.max.to_array();
        }
        if size(&self.boxes) > self.size * LOOSE {
            return None;
        }
        gpu.queue.write_buffer(boxes, 0, &written(&self.boxes));
        Some(moved)
    }

    /// Sorts all of them.
    fn arrange(&mut self, gpu: &Gpu, middle: Vec3) {
        let known: Vec<_> = (self.list.iter().enumerate())
            .filter_map(|(i, thing)| Some((i, self.known(thing)?)))
            .collect();
        let around: Vec<Around> = known
            .iter()
            .map(|(_, k)| k.thing.mesh.around(&k.thing.place))
            .collect();
        let (nodes, order) = sorted(&around);
        // Those that look brightest from the middle get rays of their own.
        let mut glowing: Vec<(f32, [f32; 4], u32)> = Vec::new();
        for (line, i) in order.iter().enumerate() {
            let thing = known[*i as usize].1.thing;
            if glows(thing) {
                let glow = thing.glow.iter().fold(0.0f32, |a, b| a.max(*b));
                let (at, size) = ball(thing);
                let far = at.distance_squared(middle).max(size * size);
                let much = glow * size * size / far.max(1e-12);
                glowing.push((much, at.extend(size).to_array(), line as u32));
            }
        }
        glowing.sort_by(|a, b| b.0.total_cmp(&a.0));
        glowing.truncate(MAX_GLOWING);
        let mut lines = Vec::with_capacity(known.len() * THING_BYTES);
        let mut line_of = vec![u32::MAX; self.list.len()];
        for (line, i) in order.iter().enumerate() {
            let (thing, known) = &known[*i as usize];
            line_of[*thing] = line as u32;
            let place = glowing.iter().position(|g| g.2 as usize == line);
            lines.extend(known.line(place.map_or(0, |i| i + 1)));
        }
        let old = self.buffers.take();
        let put = |i: usize, label, data: &[u8]| {
            let size = data.len() as u64;
            let old = old.as_ref().map(|b| b[i].clone());
            let buffer = old
                .filter(|b| b.size() >= size)
                .unwrap_or_else(|| storage(gpu, label, size + size / 2));
            gpu.queue.write_buffer(&buffer, 0, data);
            buffer
        };
        self.buffers = Some([
            put(0, "bounce scene", &written(&nodes)),
            put(1, "bounce things", &lines),
        ]);
        self.around = order.iter().map(|i| around[*i as usize]).collect();
        self.lines = line_of;
        self.size = size(&nodes);
        self.boxes = nodes;
        self.glowing = glowing.into_iter().map(|(_, b, at)| (b, at)).collect();
    }
}

fn written(boxes: &[Node]) -> Vec<u8> {
    let mut data = Vec::with_capacity(boxes.len() * NODE_BYTES as usize);
    boxes.iter().for_each(|n| n.write(0, &mut data));
    data
}

fn size(boxes: &[Node]) -> f32 {
    boxes.iter().map(|b| b.around().area()).sum()
}
