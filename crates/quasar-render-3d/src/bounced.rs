//! Light that bounces off a scene: a grid of points that know how much light
//! comes from each side, found with rays on the graphics card.
use super::*;
use crate::bounce_mesh::{Around, DEEPEST, Node, sorted};
use crate::indirect::{FORMAT, views};
use quasar_math::{Affine3A, IVec3, Mat3, Mat4, Quat, Vec3};

/// Rays from each point each time; the shader has the same number.
const RAYS: u64 = 64;
/// How often a point looks before it rests, while nothing changes.
const ENOUGH: u32 = 52;
/// How often until it is good to look at.
const GOOD: u32 = 16;
/// What a point still trusts when something keeps changing: much, or the light
/// would flicker.
const DOUBT: u32 = 10;
/// The same after a change that comes after a while of nothing: little, to
/// get used to it fast.
const SURPRISE: u32 = 1;
/// How much each look counts at least, in both cases.
const STEADY: f32 = 0.1;
const FAST: f32 = 0.3;
/// How many frames such a while is.
const WHILE: u32 = 20;
/// Until then the first looks, which lack light that bounces often, are
/// forgotten.
const EARLY: u32 = 30;
/// Most lights that count.
const MAX_LIGHTS: usize = 64;

/// A solid thing that light bounces off.
#[derive(Clone, Debug, PartialEq)]
pub struct BounceThing {
    pub mesh: BounceMesh,
    pub place: Affine3A,
    /// How much of the light it gives back, in linear light: the average of
    /// its picture.
    pub color: [f32; 3],
    /// Light it gives off itself.
    pub glow: [f32; 3],
    /// Whether it is lit from both sides. Points on the wrong side of other
    /// things count as inside of something.
    pub double_sided: bool,
    /// Whether it keeps light away from what is behind it.
    pub shadows: bool,
}

/// Where the points are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BounceGrid {
    pub middle: Vec3,
    /// How far apart they are.
    pub spacing: f32,
    /// How many along each axis, 2 to 64.
    pub dims: [u32; 3],
}

/// What [`BouncedLightRenderer::update`] works with.
#[derive(Clone, Copy, Debug)]
pub struct BounceScene<'a> {
    pub things: &'a [BounceThing],
    /// The lights, and with [`Lighting::indirect`] what is around the scene.
    pub lighting: Lighting<'a>,
    /// Whether what is around has changed.
    pub around_changed: bool,
    /// How many points look around each frame: more react faster and take
    /// longer.
    pub points: u32,
}

#[derive(Clone, Copy)]
struct Point {
    cell: IVec3,
    /// How many samples it has taken since it moved here.
    samples: u32,
    /// Whether the pictures have nothing for it.
    blank: bool,
}

/// How much the next sample counts, after `samples` of them. Early ones count at
/// least `least`.
fn share(samples: u32, least: f32) -> f32 {
    if samples < EARLY {
        (1.0 / (samples + 1) as f32).max(least)
    } else {
        1.0 / ((samples - EARLY + 1) as f32 + 1.0 / least)
    }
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

fn storage(gpu: &Gpu, label: &str, size: u64) -> Buffer {
    gpu.device.create_buffer(&BufferDescriptor {
        label: Some(label),
        size: size.max(256),
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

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

/// The points and their pictures.
struct Field {
    spacing: f32,
    dims: [u32; 3],
    /// The first cell.
    base: IVec3,
    points: Vec<Point>,
    /// Where the next look begins.
    next: usize,
    /// How much each look counts at least.
    least: f32,
    light: TextureView,
    distance: TextureView,
    kept_light: Buffer,
    kept_distance: Buffer,
}

impl Field {
    fn new(gpu: &Gpu, grid: &BounceGrid) -> Self {
        let [x, y, z] = grid.dims;
        let count = u64::from(x * y * z);
        let picture = |label, size: u32| {
            let texture = gpu.device.create_texture(&TextureDescriptor {
                label: Some(label),
                size: Extent3d {
                    width: x * y * size,
                    height: z * size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: FORMAT,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });
            texture.create_view(&Default::default())
        };
        Self {
            spacing: grid.spacing,
            dims: grid.dims,
            base: IVec3::ZERO,
            points: vec![
                Point {
                    cell: IVec3::MAX,
                    samples: 0,
                    blank: true,
                };
                count as usize
            ],
            next: 0,
            least: FAST,
            light: picture("bounced light", 8),
            distance: picture("bounced light distance", 16),
            kept_light: storage(gpu, "bounced light", count * 64 * 16),
            kept_distance: storage(gpu, "bounced light distance", count * 256 * 8),
        }
    }

    fn size(&self) -> IVec3 {
        IVec3::from_array(self.dims.map(|d| d as i32))
    }

    /// Goes along with the middle of the grid.
    fn follow(&mut self, middle: Vec3) {
        let half = (self.size() - IVec3::ONE).as_vec3() * 0.5;
        let first = |v: Vec3| (v / self.spacing - half).round().as_ivec3();
        let wanted = first(middle);
        let new = self.points[0].cell == IVec3::MAX;
        // Not back and forth with every little step.
        let slack = Vec3::splat(self.spacing * 0.25);
        let near = first(middle - slack).cmple(self.base) & self.base.cmple(first(middle + slack));
        if !new && near.all() {
            return;
        }
        self.base = wanted;
        let size = self.size();
        for (i, point) in self.points.iter_mut().enumerate() {
            let i = i as i32;
            let slot = IVec3::new(i % size.x, i / size.x % size.y, i / (size.x * size.y));
            // The cell in the grid that shares this slot.
            let cell = wanted + (slot - wanted).rem_euclid(size);
            if point.cell != cell {
                point.cell = cell;
                point.samples = 0;
            }
        }
    }

    /// The points that look around now, how much that counts, and after them
    /// those that only forget.
    fn pick(&mut self, most: usize) -> (Vec<[f32; 4]>, usize) {
        let count = self.points.len();
        let most = most.min(count);
        let ring = |start: usize| (0..count).map(move |i| (start + i) % count);
        let mut picked: Vec<usize> = Vec::with_capacity(most);
        picked.extend(
            ring(self.next)
                .filter(|&i| self.points[i].samples == 0)
                .take(most),
        );
        let space = most - picked.len();
        let unsettled = |i: &usize| (1..ENOUGH).contains(&self.points[*i].samples);
        let before = picked.len();
        picked.extend(ring(self.next).filter(unsettled).take(space));
        if let (true, Some(last)) = (picked.len() > before, picked.last()) {
            self.next = (last + 1) % count;
        }
        let size = self.size();
        let line = |i: usize, weight: f32| {
            let i = i as i32;
            let slot = [i % size.x, i / size.x % size.y, i / (size.x * size.y)];
            let [x, y, z] = slot.map(|v| v as f32);
            [x, y, z, weight]
        };
        let mut lines = Vec::with_capacity(picked.len());
        for i in picked {
            let point = &mut self.points[i];
            lines.push(line(i, share(point.samples, self.least)));
            point.samples += 1;
            point.blank = false;
        }
        let looking = lines.len();
        for (i, point) in self.points.iter_mut().enumerate() {
            if point.samples == 0 && !point.blank {
                point.blank = true;
                lines.push(line(i, -1.0));
            }
        }
        (lines, looking)
    }

    fn binding(&self, strength: f32) -> BouncedLightBinding {
        BouncedLightBinding {
            light: self.light.clone(),
            distance: self.distance.clone(),
            origin: self.base.as_vec3() * self.spacing,
            spacing: self.spacing,
            dims: self.dims,
            turn: self
                .base
                .rem_euclid(self.size())
                .to_array()
                .map(|v| v as u32),
            strength,
        }
    }
}

/// Finds the light that bounces around a scene. It works a little each frame,
/// rests while nothing changes, and catches up when something does.
pub struct BouncedLightRenderer {
    layouts: [BindGroupLayout; 2],
    look: ComputePipeline,
    mix: [ComputePipeline; 2],
    shapes: Shapes,
    field: Option<Field>,
    /// What the light was found with.
    things: Vec<BounceThing>,
    lights: Vec<Light>,
    ambient: [f32; 3],
    strength: f32,
    /// The boxes around the things, and the things.
    scene: Option<[Buffer; 2]>,
    count: usize,
    /// Frames since something changed.
    quiet: u32,
    frame: u32,
}

impl BouncedLightRenderer {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let buffer = |binding, ty| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let read = |b| buffer(b, BufferBindingType::Storage { read_only: true });
        let write = |b| buffer(b, BufferBindingType::Storage { read_only: false });
        let uniform = buffer(0, BufferBindingType::Uniform);
        let picture = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::StorageTexture {
                access: StorageTextureAccess::WriteOnly,
                format: FORMAT,
                view_dimension: TextureViewDimension::D2,
            },
            count: None,
        };
        let mut looks = vec![uniform];
        looks.extend([1, 2, 3, 4, 7, 8].map(read));
        looks.push(write(9));
        looks.extend(crate::indirect::layout().map(|entry| BindGroupLayoutEntry {
            visibility: ShaderStages::COMPUTE,
            ..entry
        }));
        let mixes = [
            uniform,
            read(3),
            read(8),
            write(9),
            write(10),
            write(11),
            picture(12),
            picture(13),
        ];
        let layouts = [&looks[..], &mixes].map(|entries| {
            d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("bounced light"),
                entries,
            })
        });
        let source = format!(
            "{FULL_LIGHTING_WGSL}\nconst DEEPEST: i32 = {DEEPEST};\n{}",
            include_str!("bounced.wgsl")
        );
        let [look, light, distance] = checked(gpu, || {
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: Some("bounced light"),
                source: ShaderSource::Wgsl(source.into()),
            });
            let steps = [("look", 0), ("mix_light", 1), ("mix_distance", 1)];
            steps.map(|(entry, layout): (_, usize)| {
                let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some("bounced light"),
                    bind_group_layouts: &[Some(&layouts[layout])],
                    immediate_size: 0,
                });
                gpu.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&layout),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
        })?;
        Ok(Self {
            layouts,
            look,
            mix: [light, distance],
            shapes: Shapes::new(gpu, 1024, 1024),
            field: None,
            things: Vec::new(),
            lights: Vec::new(),
            ambient: [0.0; 3],
            strength: 0.0,
            scene: None,
            count: 0,
            quiet: WHILE + 1,
            frame: 0,
        })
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

    /// The boxes around `things`, and what the shader knows of them.
    fn arrange(&self, things: &[BounceThing]) -> (usize, Vec<u8>, Vec<u8>) {
        let known: Vec<_> = things
            .iter()
            .filter_map(|t| {
                let ([root, _], _) = self.shapes.places.get(&t.mesh.id())?;
                let turned = t.place.matrix3.determinant();
                let sound = t.place.is_finite() && turned.abs() > 1e-12;
                (sound && t.mesh.triangles() > 0).then_some((t, *root, turned < 0.0))
            })
            .collect();
        let around: Vec<Around> = known
            .iter()
            .map(|(t, ..)| t.mesh.around(&t.place))
            .collect();
        let (nodes, order) = sorted(&around);
        let mut boxes = Vec::with_capacity(nodes.len() * NODE_BYTES as usize);
        nodes.iter().for_each(|n: &Node| n.write(0, &mut boxes));
        let mut lines = Vec::with_capacity(known.len() * THING_BYTES);
        for i in order {
            let (thing, root, mirrored) = known[i as usize];
            let inside = thing.place.inverse();
            let m = inside.matrix3.transpose();
            let rows = [m.x_axis, m.y_axis, m.z_axis];
            let mut line = Vec::with_capacity(THING_BYTES / 4);
            for (row, shift) in rows.iter().zip(inside.translation.to_array()) {
                line.extend(row.to_array());
                line.push(shift);
            }
            let flags =
                u8::from(thing.double_sided) + 2 * u8::from(thing.shadows) + 4 * u8::from(mirrored);
            // Something that gives everything back would get brighter for ever.
            line.extend(thing.color.map(|c| c.clamp(0.0, 0.95)));
            line.push(f32::from(flags));
            line.extend(thing.glow.map(|c| c.max(0.0)));
            line.push(f32::from_bits(root));
            lines.extend(bytes(line));
        }
        (known.len(), boxes, lines)
    }

    /// Finds more of the light around the points of `grid`. There is nothing to
    /// do while nothing changes.
    pub fn update(
        &mut self,
        gpu: &Gpu,
        grid: &BounceGrid,
        scene: &BounceScene<'_>,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        if !(grid.middle.is_finite() && grid.spacing.is_finite() && grid.spacing > 0.0)
            || !grid.dims.iter().all(|d| (2..=64).contains(d))
        {
            return Err(error("bounced light needs a sound grid of 2 to 64 points"));
        }
        let [x, y, z] = grid.dims;
        let limits = gpu.device.limits();
        let widest = limits.max_texture_dimension_2d;
        if x * y * 16 > widest || z * 16 > widest {
            return Err(error("too many points for bounced light"));
        }
        let Some(indirect) = scene.lighting.indirect else {
            return Err(error("bounced light needs light from the surroundings"));
        };
        let fits = |f: &Field| f.dims == grid.dims && f.spacing == grid.spacing;
        if !self.field.as_ref().is_some_and(fits) {
            self.field = Some(Field::new(gpu, grid));
        }
        let mut lights = scene.lighting.lights.to_vec();
        if lights.len() > MAX_LIGHTS {
            let far = |l: &Light| match l {
                Light::Directional { .. } => -1.0,
                Light::Point {
                    position, range, ..
                }
                | Light::Spot {
                    position, range, ..
                } => (Vec3::from(*position).distance(grid.middle) - range).max(0.0),
            };
            lights.sort_by(|a, b| far(a).total_cmp(&far(b)));
            lights.truncate(MAX_LIGHTS);
        }
        let moved = self.things != scene.things;
        let changed = moved
            || scene.around_changed
            || self.lights != lights
            || self.ambient != scene.lighting.ambient
            || self.strength != indirect.sky;
        // Things that come and go further away are no surprise: that happens all
        // the time while the camera moves.
        let half = Vec3::from_array(grid.dims.map(|d| d as f32)) * grid.spacing * 0.5;
        let inside = |t: &&BounceThing| {
            let around = t.mesh.around(&t.place);
            let (min, max) = (grid.middle - half, grid.middle + half);
            (around.min.cmple(max) & around.max.cmpge(min)).all()
        };
        let far_only = moved
            && (self.things.iter().filter(inside)).eq(scene.things.iter().filter(inside))
            && self.lights == lights;
        if moved || self.scene.is_none() {
            self.load(gpu, scene.things);
            self.things = scene.things.to_vec();
            let (count, boxes, lines) = self.arrange(scene.things);
            let old = self.scene.take();
            let put = |i: usize, label, data: &[u8]| {
                let size = data.len() as u64;
                let old = old.as_ref().map(|b| b[i].clone());
                let buffer = old
                    .filter(|b| b.size() >= size)
                    .unwrap_or_else(|| storage(gpu, label, size + size / 2));
                gpu.queue.write_buffer(&buffer, 0, data);
                buffer
            };
            self.scene = Some([
                put(0, "bounce scene", &boxes),
                put(1, "bounce things", &lines),
            ]);
            self.count = count;
        }
        self.lights = lights;
        self.ambient = scene.lighting.ambient;
        self.strength = indirect.sky;
        let (Some(field), Some([tops, things])) = (&mut self.field, &self.scene) else {
            return Ok(None);
        };
        field.follow(grid.middle);
        if changed {
            let (trust, least) = if self.quiet > WHILE && !far_only {
                (SURPRISE, FAST)
            } else {
                (DOUBT, STEADY)
            };
            field.least = least;
            self.quiet = 0;
            for point in &mut field.points {
                point.samples = point.samples.min(trust);
            }
        }
        self.quiet = self.quiet.saturating_add(1);
        let (listed, looking) = field.pick(scene.points.max(1) as usize);
        if listed.is_empty() {
            return Ok(None);
        }
        let own = IndirectLight {
            bounced: Some(field.binding(1.0)),
            rooms: Vec::new(),
            screen: None,
            ..indirect.clone()
        };
        let lighting = Lighting {
            lights: &self.lights,
            indirect: Some(&own),
            ..scene.lighting
        };
        let camera = LitCamera3D {
            view_projection: Mat4::IDENTITY,
            position: grid.middle.to_array(),
        };
        let options = LightingOptions {
            clusters: LightClusters {
                min_lights: usize::MAX,
                ..Default::default()
            },
            ..Default::default()
        };
        let lights = encode_lighting_with(camera, lighting, MAX_LIGHTS, &options)?;
        self.frame = self.frame.wrapping_add(1);
        // Irrational steps, so that no two frames turn the rays the same way.
        let turn = |k: f32| (self.frame as f32 * k).fract() * std::f32::consts::TAU;
        let turn = Mat3::from_quat(
            Quat::from_rotation_y(turn(0.618_034))
                * Quat::from_rotation_x(turn(0.754_877_7))
                * Quat::from_rotation_z(turn(0.569_840_3)),
        );
        let mut values: Vec<f32> = Vec::with_capacity(16);
        for row in turn.transpose().to_cols_array_2d() {
            values.extend(row);
            values.push(0.0);
        }
        values.extend([field.spacing * 2.0, self.count as f32, 0.0, 0.0]);
        let filled = |label, data: &[u8], usage| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents: data,
                usage,
            })
        };
        let looks = filled("bounce rays", &bytes(values), BufferUsages::UNIFORM);
        let lights = filled("bounce lights", &lights, BufferUsages::STORAGE);
        let lines = bytes(listed.iter().flatten().copied());
        let lines = filled("bounce points", &lines, BufferUsages::STORAGE);
        let found = storage(gpu, "bounce light found", looking as u64 * RAYS * 16);
        let around = views(&own);
        checked(gpu, || {
            let [a, b, c, d, e] = around.bindings();
            let entries = [
                (0, looks.as_entire_binding()),
                (1, self.shapes.nodes.as_entire_binding()),
                (2, self.shapes.triangles.as_entire_binding()),
                (3, lights.as_entire_binding()),
                (4, things.as_entire_binding()),
                (7, tops.as_entire_binding()),
                (8, lines.as_entire_binding()),
                (9, found.as_entire_binding()),
                a,
                b,
                c,
                d,
                e,
            ];
            let group = |layout: usize, entries: &[BindGroupEntry<'_>]| {
                gpu.device.create_bind_group(&BindGroupDescriptor {
                    label: Some("bounced light"),
                    layout: &self.layouts[layout],
                    entries,
                })
            };
            let look = group(0, &bind_entries(entries));
            let mix = group(
                1,
                &bind_entries([
                    (0, looks.as_entire_binding()),
                    (3, lights.as_entire_binding()),
                    (8, lines.as_entire_binding()),
                    (9, found.as_entire_binding()),
                    (10, field.kept_light.as_entire_binding()),
                    (11, field.kept_distance.as_entire_binding()),
                    (12, BindingResource::TextureView(&field.light)),
                    (13, BindingResource::TextureView(&field.distance)),
                ]),
            );
            let mut encoder = gpu.encoder("bounced light");
            let mut pass = encoder.begin_compute_pass(&Default::default());
            if looking > 0 {
                pass.set_pipeline(&self.look);
                pass.set_bind_group(0, &look, &[]);
                pass.dispatch_workgroups(looking as u32, 1, 1);
            }
            pass.set_bind_group(0, &mix, &[]);
            for pipeline in &self.mix {
                pass.set_pipeline(pipeline);
                pass.dispatch_workgroups(listed.len() as u32, 1, 1);
            }
            drop(pass);
            Some(encoder.finish())
        })
    }

    /// The light found so far, for [`IndirectLight::bounced`].
    pub fn binding(&self, strength: f32) -> Option<BouncedLightBinding> {
        self.field.as_ref().map(|f| f.binding(strength))
    }

    /// Whether every point has enough samples for a good picture.
    pub fn is_ready(&self) -> bool {
        let good = |f: &Field| {
            // While things keep changing they never get further than this.
            let enough = if f.least == STEADY { DOUBT } else { GOOD };
            f.points.iter().all(|p| p.samples >= enough)
        };
        self.field.as_ref().is_some_and(good)
    }

    /// Whether it has nothing to do until something changes.
    pub fn is_resting(&self) -> bool {
        let done = |f: &Field| f.points.iter().all(|p| p.samples >= ENOUGH);
        self.field.as_ref().is_some_and(done)
    }
}
