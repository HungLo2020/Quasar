//! Meshes that stay on the graphics card from frame to frame.
//!
//! The CPU touches a thing only when it changes. In every frame a compute pass
//! finds out what the view shows and which version of each mesh, and writes the
//! numbers for one indirect draw per version of a mesh and material.
use super::*;
use crate::{PictureScale, PropCull};
use quasar_frame::{DepthArea, DepthPyramid, staging_buffer};
use quasar_math::{Frustum, Vec3};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// Most simpler versions that a [`SceneMesh`] can have.
pub const MAX_SCENE_LEVELS: usize = 7;
/// Bytes of an `Instance` in surface.vert.wgsl.
const INSTANCE: u64 = 224;
/// Bytes of a `Thing`, a `Kind` and the `Sight` in scene_cull.wgsl.
const THING: u64 = 32;
const KIND: usize = 80;
const SIGHT: u64 = 64 + 96 + 48;
/// Bytes of the arguments of a draw.
const ARGS: u64 = 20;
/// Between the numbers of two batches, as a uniform buffer wants it.
const STRIDE: u64 = 256;
/// How many changes shadow maps are told apart by. More at once count as a
/// change everywhere.
const CHANGES: usize = 256;

// As in scene_cull.wgsl.
const CASTS: u32 = 1;
const CLOSED: u32 = 2;
const ONLY_CASTERS: u32 = 1;
const SEEN_BEFORE: u32 = 2;
const REST: u32 = 4;
const NOT_AROUND: u32 = 8;
const NOTHING: u32 = u32::MAX;

/// A solid thing to put into a [`MeshScene`].
#[derive(Clone)]
pub struct SceneMesh {
    pub mesh: Mesh,
    /// Simpler versions for far away, from the best on, and how far each is off
    /// from `mesh` in its units, as for [`pick_level`](crate::pick_level).
    /// At most [`MAX_SCENE_LEVELS`], in the same place as `mesh`.
    pub levels: Vec<(Mesh, f32)>,
    pub model: Mat4,
    /// Without blending.
    pub material: SurfaceMaterial,
    pub casts_shadows: bool,
    /// Whether nobody can be inside of its bounds and still see something. It
    /// is left out from there with [`ScenePass::around_eye`] off.
    pub closed: bool,
}

/// A thing in a [`MeshScene`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SceneMeshId {
    index: u32,
    generation: u32,
}

/// How to draw a [`MeshScene`].
#[derive(Clone, Copy, Debug)]
pub struct ScenePass {
    pub pass: PassOptions,
    /// How many pixels a simpler version may be off. 0 always draws the whole
    /// mesh.
    pub detail: f32,
    /// Leaves out what is hidden behind other things in the target's depth, or
    /// behind the scene itself. For one view that moves on from frame to
    /// frame. It needs a depth that shaders can read, and costs a little, so it
    /// pays off when many things are hidden.
    pub leave_out_hidden: bool,
    /// Whether to draw what is [`closed`](SceneMesh::closed) around the camera.
    pub around_eye: bool,
}

impl Default for ScenePass {
    fn default() -> Self {
        Self {
            pass: PassOptions::load(),
            detail: 1.0,
            leave_out_hidden: false,
            around_eye: true,
        }
    }
}

/// What a frame showed of a [`MeshScene`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneShown {
    pub things: usize,
    pub triangles: usize,
}

/// Things that are drawn at once if they have the same mesh and pictures.
#[derive(Clone, PartialEq, Eq, Hash)]
struct KindKey {
    vertices: Buffer,
    /// The mesh and its simpler versions: indices, how many, and how far off.
    versions: Vec<(Buffer, u32, u32)>,
    /// The bits of the bounds.
    bounds: [[u32; 3]; 2],
    image: TextureView,
    normal: Option<TextureView>,
    emissive: Option<TextureView>,
    finish: Option<TextureView>,
    cull: bool,
    mirrored: bool,
    /// Whether its material can have holes.
    cutout: bool,
}

struct Kind {
    key: KindKey,
    things: u32,
    /// How many it has room for.
    room: u32,
    first_batch: u32,
    first_shown: u32,
}

#[derive(Clone, Copy)]
struct Thing {
    model: Mat4,
    center: Vec3,
    radius: f32,
    scale: f32,
    kind: u32,
    is: u32,
    generation: u32,
}

/// Buffers that shaders read what is in the scene from.
struct Buffers {
    instances: Buffer,
    things: Buffer,
    seen: Buffer,
    /// How many things there is room for.
    room: u32,
}

/// What follows from the kinds.
struct Layout {
    kinds: Buffer,
    /// The arguments of the draws without any instances.
    empty: Buffer,
    args: Buffer,
    shown: Buffer,
    group: BindGroup,
    batches: u32,
}

struct Culling {
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
    pyramid: Option<DepthPyramid>,
    no_depth: TextureView,
}

/// Counts on their way back from the graphics card.
struct Counting {
    buffer: Buffer,
    /// How many indices each batch has.
    counts: Vec<u32>,
    done: Arc<AtomicU8>,
}

/// Solid meshes that stay on the graphics card. It takes hundreds of thousands,
/// and what doesn't change costs the CPU nothing.
///
/// [`SurfaceRenderState3D::prepare_scene`] draws it with the same light and
/// materials as other meshes, and [`shadows`](Self::shadows) draws it into
/// shadow maps. Things that move in every frame are drawn as fast by
/// [`SurfaceRenderState3D::prepare`].
pub struct MeshScene {
    things: Vec<Thing>,
    free: Vec<u32>,
    kinds: Vec<Option<Kind>>,
    by_key: HashMap<KindKey, u32>,
    /// Where new bytes go in the buffer of instances.
    changed: Vec<(u64, std::ops::Range<usize>)>,
    changed_bytes: Vec<u8>,
    changed_things: Vec<u32>,
    buffers: Option<Buffers>,
    layout: Option<Layout>,
    group_layout: BindGroupLayout,
    sight: Buffer,
    /// `None` where the CPU does it.
    culling: Option<Culling>,
    shadows: Option<ShadowPipelines>,
    shadow_groups: HashMap<u32, BindGroup>,
    /// How many of the things cast shadows.
    casters: usize,
    /// Grows with every change.
    revision: u64,
    /// Where the last changes were, for shadow maps.
    changes: VecDeque<(u64, Mat4, [Vec3; 2])>,
    /// The newest change that isn't in `changes` any more.
    forgotten: u64,
    counting: Option<Counting>,
    shown: SceneShown,
    /// Reused by the CPU's way.
    picked: Vec<Vec<u32>>,
}

struct ShadowPipelines {
    layout: BindGroupLayout,
    solid: RenderPipeline,
    holes: RenderPipeline,
    sampler: Sampler,
}

/// What the shader needs to know about a view.
#[derive(Clone, Copy)]
struct Sight {
    view_projection: Mat4,
    picture: PictureScale,
    detail: f32,
    size: (u32, u32),
    wants: u32,
}

impl Sight {
    /// Below what any version is off by, if there should be none.
    fn detail(&self) -> f32 {
        if self.detail > 0.0 { self.detail } else { -1.0 }
    }

    fn bytes(&self, things: u32) -> Vec<u8> {
        let frustum = Frustum::new(self.view_projection);
        let eye = self.picture.eye;
        let detail = self.detail();
        let mut out = bytes(
            (self.view_projection.to_cols_array().into_iter())
                .chain(frustum.planes().iter().flat_map(|p| p.to_array()))
                .chain([eye.x, eye.y, eye.z])
                .chain([f32::from(self.picture.is_perspective), self.picture.pixels])
                .chain([detail, self.size.0 as f32, self.size.1 as f32]),
        );
        out.extend(
            [things, self.wants, 0, 0]
                .into_iter()
                .flat_map(u32::to_ne_bytes),
        );
        out
    }
}

/// The three buffers for the vertex shader that change with the scene.
fn group_entries() -> [BindGroupLayoutEntry; 3] {
    let uniform = |binding, has_dynamic_offset, size| BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::VERTEX,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Uniform,
            has_dynamic_offset,
            min_binding_size: BufferSize::new(size),
        },
        count: None,
    };
    [
        storage_entry(0, ShaderStages::VERTEX),
        uniform(1, false, 64),
        uniform(2, true, 16),
    ]
}

impl MeshScene {
    /// With [`PropCull::Auto`] the graphics card finds out what to draw, if it
    /// can. The CPU does the same, but finds out nothing about what is hidden.
    pub fn new(gpu: &Gpu, cull: PropCull) -> GraphicsResult<Self> {
        let downlevel = gpu.adapter.get_downlevel_capabilities().flags;
        let can = downlevel
            .contains(DownlevelFlags::INDIRECT_EXECUTION | DownlevelFlags::COMPUTE_SHADERS)
            && gpu.device.limits().max_storage_buffers_per_shader_stage >= 6;
        let culling = match cull {
            PropCull::Auto if can => Some(Culling::new(gpu)?),
            _ => None,
        };
        Ok(Self {
            things: Vec::new(),
            free: Vec::new(),
            kinds: Vec::new(),
            by_key: HashMap::new(),
            changed: Vec::new(),
            changed_bytes: Vec::new(),
            changed_things: Vec::new(),
            buffers: None,
            layout: None,
            group_layout: gpu
                .device
                .create_bind_group_layout(&BindGroupLayoutDescriptor {
                    label: Some("mesh scene"),
                    entries: &group_entries(),
                }),
            sight: gpu.device.create_buffer(&BufferDescriptor {
                label: Some("mesh scene view"),
                size: SIGHT,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            culling,
            shadows: None,
            shadow_groups: HashMap::new(),
            casters: 0,
            revision: 0,
            changes: VecDeque::new(),
            forgotten: 0,
            counting: None,
            shown: SceneShown::default(),
            picked: Vec::new(),
        })
    }

    pub fn len(&self) -> usize {
        self.things.len() - self.free.len()
    }

    /// Whether anything in it casts shadows.
    pub fn casts_shadows(&self) -> bool {
        self.casters > 0
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the graphics card finds out what to draw.
    pub fn is_culled_by_gpu(&self) -> bool {
        self.culling.is_some()
    }

    /// Puts something in. To change more than its place, take it out and put
    /// it in again.
    pub fn insert(&mut self, thing: &SceneMesh) -> GraphicsResult<SceneMeshId> {
        let SceneMesh {
            mesh,
            levels,
            model,
            material,
            ..
        } = thing;
        let has_same_points = |(m, error): &(Mesh, f32)| {
            m.has_same_vertices(mesh) && m.indices.is_some() && *error >= 0.0
        };
        if mesh.vertices.is_none()
            || mesh.indices.is_none()
            || !mesh::invertible_affine(*model)
            || !crate::surface::is_valid(material)
        {
            return Err(error("invalid mesh, material or place"));
        }
        if material.lit.base.transparent || material.blend.is_some() {
            return Err(error("a mesh scene draws only solid things"));
        }
        if material.shader.is_some() {
            return Err(error(
                "a mesh scene has no materials with shaders of their own",
            ));
        }
        if levels.len() > MAX_SCENE_LEVELS || !levels.iter().all(has_same_points) {
            return Err(error("a scene mesh has invalid simpler versions"));
        }
        let kind = self.kind(KindKey::new(thing));
        let index = self.free.pop().unwrap_or_else(|| {
            self.things.push(Thing {
                model: Mat4::IDENTITY,
                center: Vec3::ZERO,
                radius: 0.0,
                scale: 0.0,
                kind: NOTHING,
                is: 0,
                generation: 0,
            });
            self.things.len() as u32 - 1
        });
        let is =
            if thing.casts_shadows { CASTS } else { 0 } | if thing.closed { CLOSED } else { 0 };
        let slot = &mut self.things[index as usize];
        (slot.kind, slot.is) = (kind, is);
        let generation = slot.generation;
        self.casters += usize::from(thing.casts_shadows);
        let input = Input {
            mesh,
            model: *model,
            base: &material.lit.base,
            lit: Some(&material.lit),
            normal: material.normal_map.as_ref(),
            emissive: material.emissive_map.as_ref(),
            finish: material.finish_map.as_ref(),
            receives_shadows: material.receives_shadows,
            shader: None,
            blend: None,
        };
        let values = surface_values(Mat4::IDENTITY, &input, None, false);
        self.write(u64::from(index) * INSTANCE, &bytes(values));
        self.place(index, model);
        Ok(SceneMeshId { index, generation })
    }

    fn find(&self, id: SceneMeshId) -> Option<Thing> {
        let thing = self.things.get(id.index as usize)?;
        (thing.kind != NOTHING && thing.generation == id.generation).then_some(*thing)
    }

    /// Moves something. Returns whether it is there.
    pub fn set_model(&mut self, id: SceneMeshId, model: Mat4) -> bool {
        let Some(thing) = self.find(id) else {
            return false;
        };
        if !mesh::invertible_affine(model) {
            return false;
        }
        self.note(thing);
        let old = self.kinds[thing.kind as usize].as_ref();
        let key = &old.expect("it has things").key;
        if key.cull && key.mirrored != mirrored(model) {
            let mut key = key.clone();
            key.mirrored = !key.mirrored;
            let kind = self.kind(key);
            self.leave(thing.kind);
            self.things[id.index as usize].kind = kind;
        }
        let at = u64::from(id.index) * INSTANCE + 64;
        self.write(at, &bytes(model.to_cols_array()));
        self.place(id.index, &model);
        true
    }

    /// Takes something out. Returns whether it was there.
    pub fn remove(&mut self, id: SceneMeshId) -> bool {
        let Some(thing) = self.find(id) else {
            return false;
        };
        self.note(thing);
        self.casters -= usize::from(thing.is & CASTS != 0);
        self.leave(thing.kind);
        let slot = &mut self.things[id.index as usize];
        slot.kind = NOTHING;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(id.index);
        self.changed_things.push(id.index);
        true
    }

    /// A number that is another one after something changed that can cast a
    /// shadow into `view_projection`, as [`AtlasMap::others`](crate::AtlasMap)
    /// wants it.
    pub fn stamp(&self, view_projection: Mat4) -> u64 {
        let frustum = Frustum::new(view_projection);
        let newest = (self.changes.iter().rev())
            .find(|(_, model, [min, max])| frustum.sees_box_in(model, *min, *max));
        newest.map_or(self.forgotten, |(revision, ..)| *revision)
    }

    /// What one of the last frames showed. It is known a few frames later.
    pub fn shown(&self) -> SceneShown {
        self.shown
    }

    fn write(&mut self, at: u64, data: &[u8]) {
        let start = self.changed_bytes.len();
        self.changed_bytes.extend(data);
        let end = self.changed_bytes.len();
        match self.changed.last_mut() {
            Some((from, range)) if *from + range.len() as u64 == at => range.end = end,
            _ => self.changed.push((at, start..end)),
        }
    }

    /// Works out what follows from the place of a thing.
    fn place(&mut self, index: u32, model: &Mat4) {
        let thing = &mut self.things[index as usize];
        let kind = self.kinds[thing.kind as usize].as_ref();
        let [min, max] = kind.expect("it has things").key.bounds();
        let axes = [model.x_axis, model.y_axis, model.z_axis];
        thing.scale = axes
            .map(|a| a.truncate().length())
            .into_iter()
            .fold(0.0, f32::max);
        thing.center = model.transform_point3((min + max) / 2.0);
        thing.model = *model;
        thing.radius = (max - min).length() / 2.0 * thing.scale;
        let thing = *thing;
        self.changed_things.push(index);
        self.note(thing);
    }

    /// Notes a change where `thing` is.
    fn note(&mut self, thing: Thing) {
        if thing.is & CASTS == 0 {
            return;
        }
        self.revision += 1;
        let kind = self.kinds[thing.kind as usize].as_ref();
        let bounds = kind.expect("it has things").key.bounds();
        self.changes.push_back((self.revision, thing.model, bounds));
        if self.changes.len() > CHANGES {
            self.changes.clear();
            self.forgotten = self.revision;
        }
    }

    /// The kind with that key, for one more thing.
    fn kind(&mut self, key: KindKey) -> u32 {
        let index = *self.by_key.entry(key).or_insert_with_key(|key| {
            let kind = Kind {
                key: key.clone(),
                things: 0,
                room: 0,
                first_batch: 0,
                first_shown: 0,
            };
            let free = self.kinds.iter().position(Option::is_none);
            let index = free.unwrap_or_else(|| {
                self.kinds.push(None);
                self.kinds.len() - 1
            });
            self.kinds[index] = Some(kind);
            index as u32
        });
        let kind = self.kinds[index as usize].as_mut().expect("it has a key");
        kind.things += 1;
        if kind.things > kind.room {
            kind.room = kind.things.next_power_of_two().max(4);
            self.layout = None;
        }
        index
    }

    /// Takes a thing from a kind.
    fn leave(&mut self, index: u32) {
        let slot = &mut self.kinds[index as usize];
        let kind = slot.as_mut().expect("it has things");
        kind.things -= 1;
        if kind.things == 0 {
            self.by_key.remove(&kind.key);
            *slot = None;
            self.shadow_groups.remove(&index);
            self.layout = None;
        }
    }

    /// Brings the buffers up to date. Returns how many bytes it uploaded.
    fn update(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder) -> GraphicsResult<usize> {
        let mut uploaded = 0;
        let needed = self.things.len().max(1) as u64;
        let most = gpu.device.limits().max_storage_buffer_binding_size;
        if needed * INSTANCE > most {
            return Err(error(format!(
                "the graphics card has room for {} things in a mesh scene, not {needed}",
                most / INSTANCE
            )));
        }
        let make = |label, size, usage| {
            gpu.device.create_buffer(&BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | BufferUsages::STORAGE | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        if self
            .buffers
            .as_ref()
            .is_none_or(|b| u64::from(b.room) < needed)
        {
            let room = needed.next_power_of_two().min(most / INSTANCE);
            let instances = make("scene instances", room * INSTANCE, BufferUsages::COPY_SRC);
            if let Some(old) = &self.buffers {
                let size = old.instances.size();
                encoder.copy_buffer_to_buffer(&old.instances, 0, &instances, 0, size);
            }
            self.buffers = Some(Buffers {
                instances,
                things: make("scene things", room * THING, BufferUsages::empty()),
                seen: make("scene seen", room * 4, BufferUsages::empty()),
                room: room as u32,
            });
            self.changed_things = (0..self.things.len() as u32).collect();
            self.layout = None;
            self.shadow_groups.clear();
        }
        let buffers = self.buffers.as_ref().expect("just made");
        if !self.changed_things.is_empty() {
            self.changed_things.sort_unstable();
            self.changed_things.dedup();
            let data: Vec<u8> = (self.changed_things.iter())
                .flat_map(|i| self.things[*i as usize].bytes())
                .collect();
            let from = staging_buffer(gpu, encoder, &data);
            let mut at = 0;
            for run in self.changed_things.chunk_by(|a, b| a + 1 == *b) {
                let size = run.len() as u64 * THING;
                let to = u64::from(run[0]) * THING;
                encoder.copy_buffer_to_buffer(&from, at, &buffers.things, to, size);
                at += size;
            }
            uploaded += data.len();
            self.changed_things.clear();
        }
        if !self.changed.is_empty() {
            let from = staging_buffer(gpu, encoder, &self.changed_bytes);
            for (to, range) in self.changed.drain(..) {
                let (start, size) = (range.start as u64, range.len() as u64);
                encoder.copy_buffer_to_buffer(&from, start, &buffers.instances, to, size);
            }
            uploaded += self.changed_bytes.len();
            self.changed_bytes.clear();
        }
        if self.layout.is_none() {
            uploaded += self.lay_out(gpu)?;
        }
        Ok(uploaded)
    }

    /// Gives each kind its batches and its part of the list of what is shown.
    fn lay_out(&mut self, gpu: &Gpu) -> GraphicsResult<usize> {
        let (mut batches, mut shown) = (0u32, 0u32);
        let mut kinds = Vec::with_capacity(self.kinds.len() * KIND);
        let (mut empty, mut firsts) = (Vec::new(), Vec::new());
        for kind in &mut self.kinds {
            let Some(kind) = kind else {
                kinds.extend([0; KIND]);
                continue;
            };
            (kind.first_batch, kind.first_shown) = (batches, shown);
            kinds.extend(kind.bytes());
            for (_, count, _) in &kind.key.versions {
                empty.extend([*count, 0, 0, 0, 0].into_iter().flat_map(u32::to_ne_bytes));
                firsts.extend(shown.to_ne_bytes());
                firsts.resize(firsts.len().next_multiple_of(STRIDE as usize), 0);
                batches += 1;
                shown += kind.room;
            }
        }
        kinds.resize(kinds.len().max(KIND), 0);
        empty.resize(empty.len().max(ARGS as usize), 0);
        firsts.resize(firsts.len().max(STRIDE as usize), 0);
        let most = gpu.device.limits().max_storage_buffer_binding_size;
        if u64::from(shown) * 4 > most {
            return Err(error(
                "too many things with simpler versions in a mesh scene",
            ));
        }
        let firsts_buffer = buffer(gpu, "scene batches", &firsts, BufferUsages::UNIFORM);
        let shown = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("scene shown"),
            size: u64::from(shown).max(1) * 4,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.layout = Some(Layout {
            kinds: buffer(gpu, "scene kinds", &kinds, BufferUsages::STORAGE),
            args: gpu.device.create_buffer(&BufferDescriptor {
                label: Some("scene draws"),
                size: empty.len() as u64,
                usage: BufferUsages::STORAGE
                    | BufferUsages::INDIRECT
                    | BufferUsages::COPY_DST
                    | BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            group: gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("mesh scene"),
                layout: &self.group_layout,
                entries: &bind_entries([
                    (0, shown.as_entire_binding()),
                    (1, part(&self.sight, 64)),
                    (2, part(&firsts_buffer, 16)),
                ]),
            }),
            empty: buffer(gpu, "scene without things", &empty, BufferUsages::COPY_SRC),
            shown,
            batches,
        });
        Ok(kinds.len() + empty.len() + firsts.len())
    }

    /// Records what finds out what `sight` shows. `furthest` is what hides
    /// things. Returns how many instances each batch has if the CPU did it.
    fn pick(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        sight: &Sight,
        furthest: Option<&TextureView>,
    ) -> Option<Vec<u32>> {
        let data = sight.bytes(self.things.len() as u32);
        let from = staging_buffer(gpu, encoder, &data);
        encoder.copy_buffer_to_buffer(&from, 0, &self.sight, 0, SIGHT);
        let layout = self.layout.as_ref().expect("made by `update`");
        let Some(culling) = &self.culling else {
            return Some(self.pick_here(gpu, encoder, sight));
        };
        let buffers = self.buffers.as_ref().expect("made by `update`");
        encoder.copy_buffer_to_buffer(&layout.empty, 0, &layout.args, 0, layout.args.size());
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("scene culling"),
            layout: &culling.layout,
            entries: &bind_entries([
                (0, buffers.things.as_entire_binding()),
                (1, layout.kinds.as_entire_binding()),
                (2, layout.args.as_entire_binding()),
                (3, layout.shown.as_entire_binding()),
                (4, self.sight.as_entire_binding()),
                (5, buffers.seen.as_entire_binding()),
                (6, buffers.instances.as_entire_binding()),
                (
                    7,
                    BindingResource::TextureView(furthest.unwrap_or(&culling.no_depth)),
                ),
            ]),
        });
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("scene culling"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&culling.pipeline);
        pass.set_bind_group(0, &group, &[]);
        // A row of groups has a limit.
        let groups = (self.things.len() as u32).div_ceil(64);
        let row = groups.min(gpu.device.limits().max_compute_workgroups_per_dimension);
        if groups > 0 {
            pass.dispatch_workgroups(row, groups.div_ceil(row), 1);
        }
        None
    }

    /// The same as scene_cull.wgsl.
    fn pick_here(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder, sight: &Sight) -> Vec<u32> {
        let layout = self.layout.as_ref().expect("made by `update`");
        self.picked.iter_mut().for_each(Vec::clear);
        self.picked.resize_with(layout.batches as usize, Vec::new);
        let frustum = Frustum::new(sight.view_projection);
        for (i, thing) in self.things.iter().enumerate() {
            if thing.kind == NOTHING
                || (sight.wants & ONLY_CASTERS != 0 && thing.is & CASTS == 0)
                || !frustum.sees_sphere(thing.center, thing.radius)
            {
                continue;
            }
            let kind = self.kinds[thing.kind as usize].as_ref();
            let kind = kind.expect("it has things");
            if sight.wants & NOT_AROUND != 0 && thing.is & CLOSED != 0 {
                let eye = (thing.model.inverse()).transform_point3(sight.picture.eye);
                let [min, max] = kind.key.bounds();
                if eye.cmpgt(min).all() && eye.cmplt(max).all() {
                    continue;
                }
            }
            let pixels = sight.picture.pixels(thing.center, thing.radius) * thing.scale;
            let errors = kind.key.versions[1..].iter().map(|v| f32::from_bits(v.2));
            let version = errors.take_while(|e| e * pixels <= sight.detail()).count();
            self.picked[kind.first_batch as usize + version].push(i as u32);
        }
        let mut data = Vec::new();
        let mut copies = Vec::new();
        for kind in self.kinds.iter().flatten() {
            for version in 0..kind.key.versions.len() as u32 {
                let picked = &self.picked[(kind.first_batch + version) as usize];
                if !picked.is_empty() {
                    let to = u64::from(kind.first_shown + version * kind.room) * 4;
                    copies.push((data.len() as u64, to, picked.len() as u64 * 4));
                    data.extend(picked.iter().flat_map(|i| i.to_ne_bytes()));
                }
            }
        }
        if !data.is_empty() {
            let from = staging_buffer(gpu, encoder, &data);
            for (at, to, size) in copies {
                encoder.copy_buffer_to_buffer(&from, at, &layout.shown, to, size);
            }
        }
        self.picked.iter().map(|p| p.len() as u32).collect()
    }

    /// Issues the draws of a kind after its pipeline and first group are set.
    fn draw_kind(&self, pass: &mut RenderPass<'_>, kind: &Kind, counts: Option<&[u32]>) {
        let layout = self.layout.as_ref().expect("made by `update`");
        for (i, (indices, count, _)) in kind.key.versions.iter().enumerate() {
            let batch = kind.first_batch + i as u32;
            let things = counts.map(|c| c[batch as usize]);
            if things == Some(0) {
                continue;
            }
            pass.set_bind_group(1, &layout.group, &[batch * STRIDE as u32]);
            pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
            match things {
                Some(things) => pass.draw_indexed(0..*count, 0, 0..things),
                None => pass.draw_indexed_indirect(&layout.args, u64::from(batch) * ARGS),
            }
        }
    }

    /// How many draws there are at most.
    fn draws(&self) -> usize {
        self.layout.as_ref().map_or(0, |l| l.batches as usize)
    }

    /// Records drawing what casts shadows into each of `maps`, given by their
    /// `view_projection`, over what is there. `detail` is how many pixels of a
    /// map a simpler version may be off, so that a map doesn't depend on the
    /// camera.
    pub fn shadows(
        &mut self,
        gpu: &Gpu,
        maps: &[(Mat4, DepthArea)],
        detail: f32,
    ) -> GraphicsResult<Prepared3D> {
        checked(gpu, || {
            let mut encoder = gpu.encoder("scene shadows");
            let mut stats = RenderStats {
                uniform_upload_bytes: self.update(gpu, &mut encoder)?,
                ..Default::default()
            };
            if self.shadows.is_none() {
                self.shadows = Some(ShadowPipelines::new(gpu, &self.group_layout)?);
            }
            for (view_projection, depth) in maps {
                let [width, height] = depth.size();
                let sight = Sight {
                    view_projection: *view_projection,
                    picture: PictureScale::of_map(*view_projection, height),
                    detail,
                    size: (width, height),
                    wants: ONLY_CASTERS,
                };
                let counts = self.pick(gpu, &mut encoder, &sight, None);
                self.make_shadow_groups(gpu);
                let pipelines = self.shadows.as_ref().expect("just made");
                let mut pass = depth.pass(&mut encoder, "scene shadows");
                for (i, kind) in (0..).zip(&self.kinds) {
                    let Some(kind) = kind else { continue };
                    pass.set_pipeline(if kind.key.cutout {
                        &pipelines.holes
                    } else {
                        &pipelines.solid
                    });
                    pass.set_bind_group(0, &self.shadow_groups[&i], &[]);
                    self.draw_kind(&mut pass, kind, counts.as_deref());
                }
                stats.draws += self.draws();
            }
            Ok(Prepared3D {
                commands: encoder.finish(),
                stats,
            })
        })?
    }

    fn make_shadow_groups(&mut self, gpu: &Gpu) {
        let pipelines = self.shadows.as_ref().expect("made before");
        let instances = &self.buffers.as_ref().expect("made by `update`").instances;
        for (i, kind) in (0..).zip(&self.kinds) {
            let Some(kind) = kind else { continue };
            self.shadow_groups.entry(i).or_insert_with(|| {
                gpu.device.create_bind_group(&BindGroupDescriptor {
                    label: Some("scene shadow"),
                    layout: &pipelines.layout,
                    entries: &bind_entries([
                        (0, BindingResource::TextureView(&kind.key.image)),
                        (1, kind.key.vertices.as_entire_binding()),
                        (7, instances.as_entire_binding()),
                        (16, BindingResource::Sampler(&pipelines.sampler)),
                    ]),
                })
            });
        }
    }

    /// Records copying the counts of the draws, unless the last ones are still
    /// on their way. `half` is 1 for the second time in a frame.
    fn count(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder, half: u64) {
        let layout = self.layout.as_ref().expect("made by `update`");
        let size = layout.args.size();
        if half == 0 {
            if self.counting.is_some() {
                return;
            }
            let of = |k: &Kind| k.key.versions.iter().map(|v| v.1).collect::<Vec<_>>();
            self.counting = Some(Counting {
                buffer: gpu.device.create_buffer(&BufferDescriptor {
                    label: Some("scene counts"),
                    size: size * 2,
                    usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                }),
                counts: self.kinds.iter().flatten().flat_map(of).collect(),
                done: Arc::new(AtomicU8::new(NEW)),
            });
        }
        if let Some(counting) = &self.counting
            && counting.done.load(Ordering::Acquire) == NEW
        {
            let (from, to) = (&layout.args, &counting.buffer);
            encoder.copy_buffer_to_buffer(from, 0, to, size * half, size);
        }
    }

    /// Reads the counts if they are there. Asks for new ones otherwise.
    fn read_counts(&mut self) {
        let Some(counting) = &self.counting else {
            return;
        };
        match counting.done.load(Ordering::Acquire) {
            // Its frame is on its way to the graphics card by now.
            NEW => {
                counting.done.store(ASKED, Ordering::Release);
                let done = counting.done.clone();
                counting.buffer.map_async(MapMode::Read, .., move |result| {
                    let now = if result.is_ok() { THERE } else { FAILED };
                    done.store(now, Ordering::Release);
                });
            }
            ASKED => {}
            THERE => {
                if let Ok(data) = counting.buffer.get_mapped_range(..) {
                    let numbers: Vec<u32> = (data.as_chunks::<4>().0.iter())
                        .map(|b| u32::from_ne_bytes(*b))
                        .collect();
                    let mut shown = SceneShown::default();
                    let half = numbers.len() / 2;
                    for part in [&numbers[..half], &numbers[half..]] {
                        for (draw, count) in part.as_chunks::<5>().0.iter().zip(&counting.counts) {
                            shown.things += draw[1] as usize;
                            shown.triangles += draw[1] as usize * (*count as usize / 3);
                        }
                    }
                    self.shown = shown;
                }
                self.counting = None;
            }
            _ => self.counting = None,
        }
    }
}

// How far counts have come.
const NEW: u8 = 0;
const ASKED: u8 = 1;
const THERE: u8 = 2;
const FAILED: u8 = 3;

/// The first bytes of a buffer.
fn part(buffer: &Buffer, size: u64) -> BindingResource<'_> {
    BindingResource::Buffer(BufferBinding {
        buffer,
        offset: 0,
        size: BufferSize::new(size),
    })
}

impl Thing {
    fn bytes(&self) -> [u8; THING as usize] {
        let floats = self
            .center
            .to_array()
            .into_iter()
            .chain([self.radius, self.scale]);
        let words = floats.map(f32::to_bits).chain([self.kind, self.is, 0]);
        let mut out = [0; THING as usize];
        for (to, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *to = word.to_ne_bytes();
        }
        out
    }
}

impl KindKey {
    fn new(thing: &SceneMesh) -> Self {
        let SceneMesh { mesh, material, .. } = thing;
        let version = |mesh: &Mesh, error: f32| {
            let indices = mesh.indices.clone().expect("checked before");
            (indices, mesh.count, error.to_bits())
        };
        let simpler = thing
            .levels
            .iter()
            .map(|(mesh, error)| version(mesh, *error));
        let cull = mesh.face_policy == MeshFacePolicy::SingleSided;
        Self {
            vertices: mesh.vertices.clone().expect("checked before"),
            versions: std::iter::once(version(mesh, 0.0)).chain(simpler).collect(),
            bounds: [mesh.bounds.0, mesh.bounds.1].map(|p| p.map(f32::to_bits)),
            image: material.lit.base.texture_view.clone(),
            normal: material.normal_map.as_ref().map(|m| m.texture_view.clone()),
            emissive: material
                .emissive_map
                .as_ref()
                .map(|m| m.texture_view.clone()),
            finish: material.finish_map.as_ref().map(|m| m.texture_view.clone()),
            cull,
            mirrored: cull && mirrored(thing.model),
            cutout: material.lit.alpha_cutoff > 0.0,
        }
    }

    fn bounds(&self) -> [Vec3; 2] {
        self.bounds.map(|p| Vec3::from(p.map(f32::from_bits)))
    }
}

impl Kind {
    fn bytes(&self) -> Vec<u8> {
        let [low, high] = self.key.bounds;
        let mut errors = [0; 8];
        for (to, (.., error)) in errors.iter_mut().zip(&self.key.versions[1..]) {
            *to = *error;
        }
        let simpler = self.key.versions.len() as u32 - 1;
        (low.into_iter().chain([self.first_batch]))
            .chain(high.into_iter().chain([self.room]))
            .chain(errors)
            .chain([self.first_shown, simpler, 0, 0])
            .flat_map(u32::to_ne_bytes)
            .collect()
    }
}

impl Culling {
    fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let compute = ShaderStages::COMPUTE;
        let written = |binding| BindGroupLayoutEntry {
            ty: BindingType::Buffer {
                ty: BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            ..storage_entry(binding, compute)
        };
        let layout = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("scene culling"),
                entries: &[
                    storage_entry(0, compute),
                    storage_entry(1, compute),
                    written(2),
                    written(3),
                    BindGroupLayoutEntry {
                        ty: BindingType::Buffer {
                            ty: BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        ..storage_entry(4, compute)
                    },
                    written(5),
                    storage_entry(6, compute),
                    BindGroupLayoutEntry {
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Float { filterable: false },
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        ..storage_entry(7, compute)
                    },
                ],
            });
        let pipeline = checked(gpu, || {
            let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("scene culling"),
                source: ShaderSource::Wgsl(include_str!("scene_cull.wgsl").into()),
            });
            gpu.create_compute_pipeline(&ComputePipelineDescriptor {
                label: Some("scene culling"),
                layout: Some(
                    &gpu.device
                        .create_pipeline_layout(&PipelineLayoutDescriptor {
                            label: Some("scene culling"),
                            bind_group_layouts: &[Some(&layout)],
                            immediate_size: 0,
                        }),
                ),
                module: &module,
                entry_point: Some("cull"),
                compilation_options: Default::default(),
                cache: None,
            })
        })?;
        let no_depth = texture_2d(
            &gpu.device,
            "nothing hides",
            1,
            1,
            TextureFormat::R32Float,
            TextureUsages::TEXTURE_BINDING,
        )?;
        Ok(Self {
            pipeline,
            layout,
            pyramid: None,
            no_depth: no_depth.create_view(&Default::default()),
        })
    }
}

/// The start of surface.vert.wgsl, which both vertex shaders share.
fn instance_wgsl() -> &'static str {
    let source = include_str!("../surface.vert.wgsl");
    source.split("@group").next().unwrap_or_default()
}

impl ShadowPipelines {
    fn new(gpu: &Gpu, scene: &BindGroupLayout) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("scene shadow"),
            entries: &[
                image_entry(0, TextureViewDimension::D2, false),
                storage_entry(1, ShaderStages::VERTEX),
                storage_entry(7, ShaderStages::VERTEX),
                sampler_entry(16, false),
            ],
        });
        let pipeline_layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("scene shadow"),
            bind_group_layouts: &[Some(&layout), Some(scene)],
            immediate_size: 0,
        });
        let source = [
            include_str!("../vertices.wgsl"),
            instance_wgsl(),
            include_str!("scene_shadow.wgsl"),
        ];
        let module = checked(gpu, || {
            d.create_shader_module(ShaderModuleDescriptor {
                label: Some("scene shadow"),
                source: ShaderSource::Wgsl(source.concat().into()),
            })
        })?;
        let pipeline = |has_holes: bool| {
            checked(gpu, || {
                gpu.create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("scene shadow"),
                    layout: Some(&pipeline_layout),
                    vertex: VertexState {
                        module: &module,
                        entry_point: Some("main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: PrimitiveState::default(),
                    depth_stencil: Some(DepthStencilState {
                        format: TextureFormat::Depth32Float,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias: crate::ShadowConfig::default().raster_bias,
                    }),
                    multisample: Default::default(),
                    fragment: has_holes.then(|| FragmentState {
                        module: &module,
                        entry_point: Some("holes"),
                        compilation_options: Default::default(),
                        targets: &[],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            })
        };
        Ok(Self {
            solid: pipeline(false)?,
            holes: pipeline(true)?,
            sampler: d.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                address_mode_u: AddressMode::Repeat,
                address_mode_v: AddressMode::Repeat,
                ..Default::default()
            }),
            layout,
        })
    }
}

/// What draws scenes with a [`Core3D`]'s materials.
pub(super) struct ScenePipelines {
    layout: PipelineLayout,
    vertex: ShaderModule,
    pipelines: HashMap<PipelineKey, RenderPipeline>,
}

impl ScenePipelines {
    fn new(gpu: &Gpu, core: &BindGroupLayout, scene: &BindGroupLayout) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let source = [
            include_str!("../vertices.wgsl"),
            instance_wgsl(),
            include_str!("scene.vert.wgsl"),
        ];
        Ok(Self {
            layout: d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("mesh scene"),
                bind_group_layouts: &[Some(core), Some(scene)],
                immediate_size: 0,
            }),
            vertex: checked(gpu, || {
                d.create_shader_module(ShaderModuleDescriptor {
                    label: Some("mesh scene"),
                    source: ShaderSource::Wgsl(source.concat().into()),
                })
            })?,
            pipelines: HashMap::new(),
        })
    }
}

impl Core3D {
    /// Draws a scene with the lights and shadows given as bytes.
    #[allow(
        clippy::too_many_arguments,
        reason = "as `prepare`, with a scene instead of draws"
    )]
    pub(crate) fn prepare_scene(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view_projection: Mat4,
        eye: Vec3,
        scene: &mut MeshScene,
        options: &ScenePass,
        lights: &[u8],
        shadow: Option<&ShadowBinding>,
    ) -> GraphicsResult<Prepared3D> {
        let camera = Camera3D {
            view_projection,
            light_direction: [0., 1., 0.],
        };
        checked(gpu, || {
            self.validate(camera, &[], options.pass)?;
            let mut encoder = self.upload(gpu, &mut Vec::new(), Some(lights), shadow)?;
            let mut stats = RenderStats {
                uniform_upload_bytes: lights.len() + scene.update(gpu, &mut encoder)?,
                ..Default::default()
            };
            scene.read_counts();
            let mut keys = Vec::with_capacity(scene.kinds.len());
            let mut groups = Vec::with_capacity(scene.kinds.len());
            for kind in scene.kinds.iter().flatten() {
                let key = self.scene_key(target.format, &kind.key);
                self.scene_pipeline(gpu, key, &scene.group_layout)?;
                keys.push(key);
                let instances = &scene.buffers.as_ref().expect("just made").instances;
                groups.push(self.scene_group(gpu, &kind.key, instances, shadow));
            }
            let depth = self.depth_view(gpu, target)?;
            let sight = Sight {
                view_projection,
                picture: PictureScale::new(view_projection, eye, target.height),
                detail: options.detail,
                size: (target.width, target.height),
                wants: if options.around_eye { 0 } else { NOT_AROUND },
            };
            let can_bind = depth
                .texture()
                .usage()
                .contains(TextureUsages::TEXTURE_BINDING)
                && depth.texture().sample_count() == 1;
            let hides = options.leave_out_hidden && can_bind && scene.culling.is_some();
            let rounds: &[u32] = if hides { &[SEEN_BEFORE, REST] } else { &[0] };
            for (round, wants) in (0..).zip(rounds) {
                let furthest = if *wants == REST {
                    let culling = scene.culling.as_mut().expect("asked before");
                    let pyramid = match &mut culling.pyramid {
                        Some(pyramid) => pyramid,
                        none => none.insert(DepthPyramid::new(gpu, false)?),
                    };
                    Some(pyramid.make(gpu, &mut encoder, &depth)?.view)
                } else {
                    None
                };
                let sight = Sight {
                    wants: sight.wants | wants,
                    ..sight
                };
                let counts = scene.pick(gpu, &mut encoder, &sight, furthest.as_ref());
                let pass_options = PassOptions {
                    clear_color: options.pass.clear_color.filter(|_| round == 0),
                    clear_depth: options.pass.clear_depth && round == 0,
                };
                let mut pass = self.begin(&mut encoder, target, &depth, pass_options);
                let pipelines = self.scene.as_ref().map(|s| &s.pipelines);
                for ((kind, key), group) in scene.kinds.iter().flatten().zip(&keys).zip(&groups) {
                    pass.set_pipeline(&pipelines.expect("made with the first kind")[key]);
                    pass.set_bind_group(0, group, &[]);
                    scene.draw_kind(&mut pass, kind, counts.as_deref());
                }
                drop(pass);
                match counts {
                    None => {
                        scene.count(gpu, &mut encoder, round);
                        stats.draws += scene.draws();
                    }
                    Some(counts) => {
                        let sizes = scene.kinds.iter().flatten().flat_map(|k| &k.key.versions);
                        let triangles = (counts.iter().zip(sizes))
                            .map(|(things, version)| *things as usize * (version.1 as usize / 3));
                        scene.shown = SceneShown {
                            things: counts.iter().map(|c| *c as usize).sum(),
                            triangles: triangles.sum(),
                        };
                        stats.draws += counts.iter().filter(|c| **c > 0).count();
                    }
                }
            }
            stats.triangles = scene.shown.triangles;
            Ok(Prepared3D {
                commands: encoder.finish(),
                stats,
            })
        })?
    }

    fn scene_key(&self, format: TextureFormat, kind: &KindKey) -> PipelineKey {
        let mut extras = [None; 7];
        for (slot, (_, format)) in extras.iter_mut().zip(&self.outputs) {
            *slot = Some(*format);
        }
        PipelineKey {
            format,
            blend: None,
            depth_write: true,
            cull: kind.cull,
            mirrored: kind.mirrored,
            shader: 0,
            extras,
        }
    }

    fn scene_pipeline(
        &mut self,
        gpu: &Gpu,
        key: PipelineKey,
        layout: &BindGroupLayout,
    ) -> GraphicsResult<()> {
        if self.scene.is_none() {
            self.scene = Some(ScenePipelines::new(gpu, &self.bindings, layout)?);
        }
        let scene = self.scene.as_mut().expect("just made");
        if !scene.pipelines.contains_key(&key) {
            let pipeline = {
                let modules = [&scene.vertex, &self.fragment];
                pipeline(gpu, &scene.layout, modules, None, key)?
            };
            scene.pipelines.insert(key, pipeline);
        }
        Ok(())
    }

    fn scene_group(
        &mut self,
        gpu: &Gpu,
        kind: &KindKey,
        instances: &Buffer,
        shadow: Option<&ShadowBinding>,
    ) -> BindGroup {
        let normal = kind.normal.clone().unwrap_or_else(|| self.normal.clone());
        let or_white = |v: &Option<TextureView>| v.clone().unwrap_or_else(|| self.emissive.clone());
        let (emissive, finish) = (or_white(&kind.emissive), or_white(&kind.finish));
        let key = BindingKey {
            vertices: kind.vertices.clone(),
            instances: instances.clone(),
            sampler: self.sampler_of([&kind.image, &finish, &emissive]),
            normal_sampler: self.normal_sampler_of(&normal),
            image: kind.image.clone(),
            normal,
            emissive,
            finish,
        };
        self.group(gpu, key, shadow)
    }
}

impl SurfaceRenderState3D {
    /// Draws a [`MeshScene`] as [`prepare`](Self::prepare) draws other meshes.
    ///
    /// The triangles in its stats are those of a few frames before. Submit what
    /// it returns in any case: it also brings the changes to the graphics card.
    #[allow(
        clippy::too_many_arguments,
        reason = "the same inputs as `prepare`, for the same reason"
    )]
    pub fn prepare_scene(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: LitCamera3D,
        lighting: Lighting<'_>,
        scene: &mut MeshScene,
        shadows: Option<&ShadowBinding>,
        options: &ScenePass,
    ) -> GraphicsResult<Prepared3D> {
        self.validate(&lighting, &[], shadows)?;
        if lighting.output_color_space == ColorSpace::Srgb && target.format.is_srgb() {
            return Err(error("encode sRGB only once"));
        }
        let eye = Vec3::from(camera.position);
        let lights = self.light_bytes(camera, lighting)?;
        let to_clip = camera.view_projection;
        (self.core).prepare_scene(gpu, target, to_clip, eye, scene, options, &lights, shadows)
    }
}
