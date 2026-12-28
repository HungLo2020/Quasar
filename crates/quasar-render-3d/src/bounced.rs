//! Light that bounces off a scene: a grid of points that know how much light
//! comes from each side, found with rays on the graphics card.
use super::*;
use crate::bounce_mesh::{Around, DEEPEST, Node};
use crate::bounce_scene::{BounceThings, MAX_GLOWING, ball, storage};
use crate::indirect::{BounceLevel, FORMAT, MAX_BOUNCE_LEVELS, views};
use quasar_math::{Affine3A, IVec3, Mat3, Mat4, Quat, Vec3};

/// What the shader finds for each point each time, 16 bytes each.
const FOUND: u64 = 72;
/// How much further apart the points of each level are than those of the one
/// before ([`BounceGrid::wider`]).
pub const BOUNCE_STEP: u32 = 3;
/// How often a point looks after the first looks are over ([`EARLY`]) before
/// it rests, while nothing changes.
const LATE: u32 = 22;
/// How often until it is good to look at.
const GOOD: u32 = 16;
/// What a point still trusts when something keeps changing: much, or the light
/// would flicker.
const DOUBT: u32 = 10;
/// The same after a change that comes after a while of nothing: little, to
/// get used to it fast.
const SURPRISE: u32 = 1;
/// And once nothing changes any more after a while of changes: what was found
/// meanwhile lags behind.
const CALM: u32 = 5;
/// How much each look counts at least, in these cases.
const STEADY: f32 = 0.1;
const FAST: f32 = 0.3;
const CALMING: f32 = 0.2;
/// How many frames such a while is.
const WHILE: u32 = 20;
/// Until then the first looks, which lack light that bounces often, are
/// forgotten.
const EARLY: u32 = 30;
/// How many steps from anything a point is of no use to it. Those look after
/// the others, and not as often.
const USELESS: f32 = 2.5;
/// Where points that are far from a change go on from: those near it look
/// first, and these get used to it bit by bit.
const AFAR: u32 = EARLY;
/// How many times its own size away something still makes a visible difference.
const REACH: f32 = 16.0;
/// More changes than this at once are one everywhere.
const MAX_CHANGES: usize = 64;
/// Most lights that count.
const MAX_LIGHTS: usize = 256;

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
    /// How many wider levels of as many points lie around these, 0 to 3. The
    /// points of each are [`BOUNCE_STEP`] times as far apart as those of the
    /// one before, and cover as much more.
    pub wider: u32,
}

impl BounceGrid {
    /// How far apart the points of a level are; 0 is the closest one.
    fn spacing_of(&self, level: u32) -> f32 {
        self.spacing * BOUNCE_STEP.pow(level) as f32
    }

    /// Half of what a level covers.
    fn half(&self, level: u32) -> Vec3 {
        Vec3::from_array(self.dims.map(|d| d as f32)) * self.spacing_of(level) * 0.5
    }

    /// Whether `thing` makes a difference to these points: what is far outside
    /// neither lights nor shades them, and among points that are far apart
    /// small things don't show. Leave out the others, so that a large scene
    /// costs no more than what is near.
    pub fn minds(&self, thing: &BounceThing) -> bool {
        let (min, max) = thing.mesh.bounds();
        let (min, max) = (Vec3::from(min), Vec3::from(max));
        let away = (thing.place.transform_point3((min + max) * 0.5) - self.middle).abs();
        let m = thing.place.matrix3;
        let own = (max - min) * 0.5;
        let reach = Vec3::from(m.x_axis.abs()) * own.x
            + Vec3::from(m.y_axis.abs()) * own.y
            + Vec3::from(m.z_axis.abs()) * own.z;
        let glows = thing.glow.iter().any(|g| *g > 0.0);
        (0..=self.wider.min(MAX_BOUNCE_LEVELS as u32 - 1)).any(|level| {
            let near = (away - reach).cmple(self.half(level) * 3.0).all();
            near && (level == 0
                || glows
                || reach.max_element() * 2.0 >= self.spacing_of(level) * 0.25)
        })
    }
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
    /// Whether there is something close to it.
    useful: bool,
}

impl Point {
    /// Whether it still has to look.
    fn is_done(&self) -> bool {
        self.samples >= if self.useful { EARLY + LATE } else { GOOD }
    }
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

/// The points and their pictures.
struct Field {
    dims: [u32; 3],
    levels: Vec<Level>,
    /// Those of one level after the other.
    points: Vec<Point>,
    /// Where the next look begins, among the points of the first level and
    /// among all others.
    next: [usize; 2],
    /// How much each look counts at least.
    least: f32,
    light: TextureView,
    distance: TextureView,
    kept_light: Buffer,
    kept_distance: Buffer,
}

struct Level {
    spacing: f32,
    /// The first cell.
    base: IVec3,
}

impl Field {
    fn new(gpu: &Gpu, grid: &BounceGrid) -> Self {
        let [x, y, z] = grid.dims;
        let levels = grid.wider + 1;
        let count = u64::from(x * y * z * levels);
        let picture = |label, size: u32| {
            let texture = gpu.device.create_texture(&TextureDescriptor {
                label: Some(label),
                size: Extent3d {
                    width: x * y * size,
                    height: z * levels * size,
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
            dims: grid.dims,
            levels: (0..levels)
                .map(|level| Level {
                    spacing: grid.spacing_of(level),
                    base: IVec3::ZERO,
                })
                .collect(),
            points: vec![
                Point {
                    cell: IVec3::MAX,
                    samples: 0,
                    blank: true,
                    useful: false,
                };
                count as usize
            ],
            next: [0; 2],
            least: FAST,
            light: picture("bounced light", 8),
            distance: picture("bounced light distance", 16),
            kept_light: storage(gpu, "bounced light", count * 64 * 8),
            kept_distance: storage(gpu, "bounced light distance", count * 256 * 4),
        }
    }

    fn size(&self) -> IVec3 {
        IVec3::from_array(self.dims.map(|d| d as i32))
    }

    /// How many points a level has.
    fn each(&self) -> usize {
        self.dims.iter().product::<u32>() as usize
    }

    /// Which slot of its level a point has.
    fn slot(&self, i: usize) -> IVec3 {
        let (i, size) = ((i % self.each()) as i32, self.size());
        IVec3::new(i % size.x, i / size.x % size.y, i / (size.x * size.y))
    }

    /// Goes along with the middle of the grid. `boxes` are around the things.
    fn follow(&mut self, middle: Vec3, boxes: &[Node]) {
        let (size, each) = (self.size(), self.each());
        let half = (size - IVec3::ONE).as_vec3() * 0.5;
        for i in 0..self.levels.len() {
            let level = &mut self.levels[i];
            let first = |v: Vec3| (v / level.spacing - half).round().as_ivec3();
            let wanted = first(middle);
            let new = self.points[i * each].cell == IVec3::MAX;
            // Not back and forth with every little step.
            let slack = Vec3::splat(level.spacing * 0.25);
            let near =
                first(middle - slack).cmple(level.base) & level.base.cmple(first(middle + slack));
            if !new && near.all() {
                continue;
            }
            level.base = wanted;
            let spacing = level.spacing;
            for i in i * each..(i + 1) * each {
                // The cell in the grid that shares this slot.
                let cell = wanted + (self.slot(i) - wanted).rem_euclid(size);
                let point = &mut self.points[i];
                if point.cell != cell {
                    point.cell = cell;
                    point.samples = 0;
                    point.useful = is_useful(cell, spacing, boxes);
                }
            }
        }
    }

    /// Finds out which points have something close to them, after things have
    /// moved: only `moved` ones, or any.
    fn sort_out(&mut self, boxes: &[Node], moved: Option<&[Around]>) {
        let (each, size) = (self.each(), self.size());
        for (points, level) in self.points.chunks_mut(each).zip(&self.levels) {
            let Some(moved) = moved else {
                for point in points {
                    point.useful = is_useful(point.cell, level.spacing, boxes);
                }
                continue;
            };
            for around in moved {
                let first = (around.min / level.spacing - USELESS).ceil().as_ivec3();
                let last = (around.max / level.spacing + USELESS).floor().as_ivec3();
                let first = first.max(level.base);
                let last = last.min(level.base + size - IVec3::ONE);
                for z in first.z..=last.z {
                    for y in first.y..=last.y {
                        for x in first.x..=last.x {
                            let cell = IVec3::new(x, y, z);
                            let slot = cell.rem_euclid(size);
                            let i = slot.x + size.x * (slot.y + size.y * slot.z);
                            points[i as usize].useful = is_useful(cell, level.spacing, boxes);
                        }
                    }
                }
            }
        }
    }

    /// Something has changed: points near it trust what they know as little as
    /// `trust` samples, others somewhat more.
    fn doubt(&mut self, change: &Change, trust: u32) {
        let each = self.each();
        for (points, level) in self.points.chunks_mut(each).zip(&self.levels) {
            for point in points {
                let near = match change {
                    Change::Everywhere => true,
                    Change::Around(places) => {
                        let at = point.cell.as_vec3() * level.spacing;
                        places
                            .iter()
                            .any(|(middle, reach)| at.distance_squared(*middle) <= reach * reach)
                    }
                };
                point.samples = point.samples.min(if near { trust } else { AFAR });
            }
        }
    }

    /// `most` of the points in `among` that need it most: useful ones, those
    /// that know the least first, and a few of the others, so that none waits
    /// for ever.
    fn needy(&mut self, among: std::ops::Range<usize>, most: usize, group: usize) -> Vec<usize> {
        let count = among.len();
        let turn = |p: &Point| {
            let later = if p.useful { 0 } else { EARLY + LATE };
            (!p.is_done()).then_some((p.samples + later) as usize)
        };
        let mut known = [0usize; (EARLY + LATE + GOOD) as usize];
        for turn in self.points[among.clone()].iter().filter_map(turn) {
            known[turn] += 1;
        }
        let most = most.min(known.iter().sum());
        if most == 0 {
            return Vec::new();
        }
        let turns = if known[0] > 0 { 0 } else { most / 4 };
        let mut space = most - turns;
        // All that know less than this look, and some that know as much.
        let mut limit = 0;
        while space > known[limit] {
            space -= known[limit];
            limit += 1;
        }
        let start = self.next[group] % count;
        let ring = (0..count).map(|i| among.start + (start + i) % count);
        let (mut picked, mut last) = (Vec::with_capacity(most), start);
        let mut others = Vec::with_capacity(turns);
        for i in ring {
            let Some(turn) = turn(&self.points[i]) else {
                continue;
            };
            if turn < limit {
                picked.push(i);
            } else if turn == limit && space > 0 {
                space -= 1;
                picked.push(i);
                last = i - among.start;
            } else if others.len() < turns {
                others.push(i);
                last = i - among.start;
            }
        }
        picked.extend(others);
        self.next[group] = last + 1;
        picked
    }

    /// The points that look around now, how much that counts, and after them
    /// those that only forget.
    fn pick(&mut self, most: usize) -> (Vec<[f32; 4]>, usize) {
        let (count, close) = (self.points.len(), self.each());
        // The points close by get most of it, unless they need less.
        let needing = |points: &[Point]| points.iter().filter(|p| !p.is_done()).count();
        let far = needing(&self.points[close..]).min(most / 3);
        let mut picked = self.needy(0..close, most - far, 0);
        picked.extend(self.needy(close..count, most - picked.len(), 1));
        let size = self.size();
        let line = |field: &Self, i: usize, weight: f32| {
            let level = (i / field.each()) as i32;
            let slot = field.slot(i) + IVec3::Z * level * size.z;
            slot.as_vec3().extend(weight).to_array()
        };
        let mut lines = Vec::with_capacity(picked.len());
        for i in picked {
            lines.push(line(self, i, share(self.points[i].samples, self.least)));
            let point = &mut self.points[i];
            point.samples += 1;
            point.blank = false;
        }
        let looking = lines.len();
        for i in 0..count {
            let point = &mut self.points[i];
            if point.samples == 0 && !point.blank {
                point.blank = true;
                lines.push(line(self, i, -1.0));
            }
        }
        (lines, looking)
    }

    fn binding(&self, strength: f32) -> BouncedLightBinding {
        let size = self.size();
        let level = |level: &Level| BounceLevel {
            origin: level.base.as_vec3() * level.spacing,
            spacing: level.spacing,
            turn: level.base.rem_euclid(size).to_array().map(|v| v as u32),
        };
        BouncedLightBinding {
            light: self.light.clone(),
            distance: self.distance.clone(),
            dims: self.dims,
            levels: self.levels.iter().map(level).collect(),
            strength,
        }
    }
}

/// Whether any of `boxes`, that are in each other, is close to a point.
fn is_useful(cell: IVec3, spacing: f32, boxes: &[Node]) -> bool {
    let at = cell.as_vec3() * spacing;
    let near = |node: &Node| {
        let (min, max) = (Vec3::from(node.min), Vec3::from(node.max));
        let away = (min - at).max(at - max).max_element();
        away <= spacing * USELESS
    };
    let mut todo = vec![0];
    while let Some(node) = todo.pop().and_then(|i: usize| boxes.get(i)) {
        if near(node) {
            if node.count > 0 {
                return true;
            }
            // Without anything there is one box with nothing in it.
            if node.first > 0 {
                todo.extend([node.first as usize, node.first as usize + 1]);
            }
        }
    }
    false
}

/// Where the light may be another than before.
#[derive(Debug, PartialEq)]
enum Change {
    Everywhere,
    /// Balls: their middles and how far they reach.
    Around(Vec<(Vec3, f32)>),
}

/// What of two lists is only in one of them, as far as their order tells.
fn differing<'a, T: PartialEq>(old: &'a [T], new: &'a [T]) -> Vec<&'a T> {
    let same = |(a, b): &(&T, &T)| a == b;
    let start = old.iter().zip(new).take_while(same).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = (old.iter().rev().zip(new.iter().rev()))
        .take_while(same)
        .count();
    let (old, new) = (&old[..old.len() - end], &new[..new.len() - end]);
    if old.len() == new.len() {
        let pairs = old.iter().zip(new).filter(|p| !same(p));
        return pairs.flat_map(|(a, b)| [a, b]).collect();
    }
    old.iter().chain(new).collect()
}

/// Finds the light that bounces around a scene. It works a little each frame,
/// rests while nothing changes, and catches up when something does.
pub struct BouncedLightRenderer {
    layouts: [BindGroupLayout; 2],
    look: ComputePipeline,
    mix: [ComputePipeline; 2],
    field: Option<Field>,
    /// What the light was found with.
    things: BounceThings,
    lights: Vec<Light>,
    ambient: [f32; 3],
    strength: f32,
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
            "{FULL_LIGHTING_WGSL}\nconst DEEPEST: i32 = {DEEPEST};\nconst MAX_GLOWING: u32 = {MAX_GLOWING}u;\n{}",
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
            field: None,
            things: BounceThings::new(gpu),
            lights: Vec::new(),
            ambient: [0.0; 3],
            strength: 0.0,
            quiet: WHILE + 1,
            frame: 0,
        })
    }

    /// Where what has changed since the last time makes a difference, and
    /// whether it comes as a surprise: things that come and go further away
    /// than the closest points don't, that happens all the time while the
    /// camera moves.
    fn change(
        &self,
        grid: &BounceGrid,
        scene: &BounceScene<'_>,
        lights: &[Light],
        sky: f32,
    ) -> Option<(Change, bool)> {
        if scene.around_changed
            || self.ambient != scene.lighting.ambient
            || self.strength != sky
            || self.things.buffers.is_none()
        {
            return Some((Change::Everywhere, true));
        }
        let things = differing(&self.things.list, scene.things);
        let lamps = differing(&self.lights, lights);
        if things.is_empty() && lamps.is_empty() {
            return None;
        }
        let (min, max) = (grid.middle - grid.half(0), grid.middle + grid.half(0));
        let surprise = !lamps.is_empty()
            || things.iter().any(|t| {
                let around = t.mesh.around(&t.place);
                (around.min.cmple(max) & around.max.cmpge(min)).all()
            });
        if things.len() + lamps.len() > MAX_CHANGES {
            return Some((Change::Everywhere, surprise));
        }
        let mut places = Vec::with_capacity(things.len() + lamps.len());
        for lamp in lamps {
            match lamp {
                Light::Directional { .. } => return Some((Change::Everywhere, true)),
                Light::Point {
                    position, range, ..
                }
                | Light::Spot {
                    position, range, ..
                } => places.push((Vec3::from(*position), *range)),
            }
        }
        for thing in things {
            let (middle, size) = ball(thing);
            let glow = thing.glow.iter().fold(1.0f32, |a, b| a.max(*b));
            places.push((middle, size * REACH * glow.sqrt()));
        }
        Some((Change::Around(places), surprise))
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
            || grid.wider as usize >= MAX_BOUNCE_LEVELS
        {
            return Err(error(
                "bounced light needs a sound grid of 2 to 64 points, and up to 3 wider ones",
            ));
        }
        let [x, y, z] = grid.dims;
        let limits = gpu.device.limits();
        let widest = limits.max_texture_dimension_2d;
        if x * y * 16 > widest || z * (grid.wider + 1) * 16 > widest {
            return Err(error("too many points for bounced light"));
        }
        let Some(indirect) = scene.lighting.indirect else {
            return Err(error("bounced light needs light from the surroundings"));
        };
        let fits = |f: &Field| {
            let as_many = f.levels.len() == grid.wider as usize + 1;
            f.dims == grid.dims && f.levels[0].spacing == grid.spacing && as_many
        };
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
        let change = self.change(grid, scene, &lights, indirect.sky);
        let new = self.things.buffers.is_none();
        let moved = if new || (change.is_some() && self.things.list != scene.things) {
            self.things.set(gpu, scene.things, grid.middle)
        } else {
            Some(Vec::new())
        };
        self.lights = lights;
        self.ambient = scene.lighting.ambient;
        self.strength = indirect.sky;
        let (Some(field), Some([tops, things])) = (&mut self.field, &self.things.buffers) else {
            return Ok(None);
        };
        field.follow(grid.middle, &self.things.boxes);
        field.sort_out(&self.things.boxes, moved.as_deref());
        if let Some((change, surprise)) = change {
            let (trust, least) = if self.quiet > WHILE && surprise {
                (SURPRISE, FAST)
            } else {
                (DOUBT, STEADY)
            };
            field.least = least;
            self.quiet = 0;
            field.doubt(&change, trust);
        } else if self.quiet == WHILE && field.least == STEADY {
            field.least = CALMING;
            field.doubt(&Change::Everywhere, CALM);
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
        let mut values: Vec<f32> = Vec::with_capacity(16 + MAX_GLOWING * 5);
        for row in turn.transpose().to_cols_array_2d() {
            values.extend(row);
            values.push(0.0);
        }
        let glowing = self.things.glowing.len();
        values.extend([
            self.things.count() as f32,
            glowing as f32,
            (self.frame % 4096) as f32,
            0.0,
        ]);
        values.extend(self.things.glowing.iter().flat_map(|(ball, _)| *ball));
        values.resize(16 + MAX_GLOWING * 4, 0.0);
        values.extend(
            self.things
                .glowing
                .iter()
                .map(|(_, at)| f32::from_bits(*at)),
        );
        values.resize(16 + MAX_GLOWING * 5, 0.0);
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
        let found = storage(gpu, "bounce light found", looking as u64 * FOUND * 16);
        let around = views(&own);
        let [nodes, triangles] = self.things.shapes();
        checked(gpu, || {
            let [a, b, c, d, e] = around.bindings();
            let entries = [
                (0, looks.as_entire_binding()),
                (1, nodes.as_entire_binding()),
                (2, triangles.as_entire_binding()),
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
            f.points
                .iter()
                .all(|p| p.samples >= enough || (!p.useful && !p.blank))
        };
        self.field.as_ref().is_some_and(good)
    }

    /// Whether it has nothing to do until something changes.
    pub fn is_resting(&self) -> bool {
        let done = |f: &Field| f.points.iter().all(|p| p.is_done());
        self.field.as_ref().is_some_and(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(x: f32, size: f32) -> BounceThing {
        BounceThing {
            mesh: BounceMesh::from_data(&MeshData::cuboid([0.5; 3])),
            place: Affine3A::from_translation(Vec3::X * x)
                * Affine3A::from_scale(Vec3::splat(size)),
            color: [1.0; 3],
            glow: [0.0; 3],
            double_sided: false,
            shadows: true,
        }
    }

    #[test]
    fn only_what_shows_counts() {
        let close = BounceGrid {
            middle: Vec3::ZERO,
            spacing: 1.0,
            dims: [8; 3],
            wider: 0,
        };
        let wide = BounceGrid { wider: 1, ..close };
        assert!(close.minds(&cube(12.4, 1.0)) && !close.minds(&cube(12.6, 1.0)));
        assert!(close.minds(&cube(100.0, 190.0)));
        // Further away only what is large enough for points so far apart, or
        // glows.
        assert!(wide.minds(&cube(30.0, 1.0)) && !wide.minds(&cube(30.0, 0.5)));
        assert!(wide.minds(&cube(12.0, 0.1)) && !wide.minds(&cube(40.0, 1.0)));
        let mut lamp = cube(30.0, 0.5);
        lamp.glow = [1.0; 3];
        assert!(wide.minds(&lamp));
    }

    #[test]
    fn finds_what_is_only_in_one_list() {
        let find = |a: &[i32], b: &[i32]| differing(a, b).into_iter().copied().collect::<Vec<_>>();
        assert_eq!(find(&[1, 2, 3], &[1, 2, 3]), [0; 0]);
        assert_eq!(find(&[1, 2, 3], &[1, 5, 3]), [2, 5]);
        assert_eq!(find(&[1, 2, 3, 4], &[1, 9, 3, 8]), [2, 9, 4, 8]);
        assert_eq!(find(&[1, 2, 3], &[1, 3]), [2]);
        assert_eq!(find(&[1, 3], &[1, 7, 8, 3]), [7, 8]);
        assert_eq!(find(&[], &[4]), [4]);
        assert_eq!(find(&[1, 1], &[1]), [1]);
    }
}
