//! Pictures of rooms, for what mirrors in the `ReflectionProbe`s of a scene.
use super::steps::SceneView;
use super::{MeshItem, StandardFrame, StillMeshes, lighting_of, shadows};
use quasar_components::{ReflectionProbe, ReflectionRefresh};
use quasar_ecs::prelude::Entity;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget};
use quasar_math::glam::camera::rh::proj::directx::perspective;
use quasar_math::glam::camera::rh::view::look_to_mat4 as look_to;
use quasar_math::{Affine3A, Vec3};
use quasar_render_3d::{Light, ROOM_FACES, Room, SurroundingsRenderer};
use quasar_render_graph::RenderSnapshot;
use vulkanic_gal::{
    CommandBuffer, Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    TextureView, TextureViewDescriptor, TextureViewDimension,
};

/// Rooms that are mirrored at the same time: those nearest to the camera.
pub(super) const ROOMS: usize = 8;
/// Pixels across one side of a picture.
const SIZE: u32 = 128;
const NEAR: f32 = 0.05;
const FAR: f32 = 2000.0;

/// A [`ReflectionProbe`] of the scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProbeItem {
    pub entity: Entity,
    pub probe: ReflectionProbe,
    /// Its box: 1 along each side with its middle at the origin.
    pub place: Affine3A,
}

impl ProbeItem {
    pub fn new(entity: Entity, probe: &ReflectionProbe, place: Affine3A) -> Self {
        let size = Vec3::from(probe.size.map(|s| if s.is_finite() { s } else { 1.0 }));
        Self {
            entity,
            probe: *probe,
            place: place * Affine3A::from_scale(size.max(Vec3::splat(0.01))),
        }
    }

    fn volume(&self) -> f32 {
        self.place.matrix3.determinant().abs()
    }

    /// How far outside of the box `at` is, 0 inside.
    fn distance(&self, at: Vec3) -> f32 {
        let inside = self.place.inverse().transform_point3(at);
        let nearest = inside.clamp(Vec3::splat(-0.5), Vec3::splat(0.5));
        self.place.transform_point3(nearest).distance(at)
    }

    fn is_sound(&self) -> bool {
        self.place.is_finite() && self.volume() > 1e-9 && self.probe.strength > 0.0
    }
}

/// What a picture was taken of.
struct Seen {
    item: ProbeItem,
    /// The things in and near the box, but not those with bones that move.
    meshes: Vec<MeshItem>,
    /// How many of them rested, which come first.
    resting: usize,
    /// All that rested, near or not.
    still: StillMeshes,
    lights: Vec<Light>,
    ambient: [f32; 3],
}

impl Seen {
    fn of(item: &ProbeItem, frame: &StandardFrame, lights: &[Light], ambient: [f32; 3]) -> Self {
        let resting = frame.still.iter().map(|m| &**m);
        Self {
            item: *item,
            resting: resting.filter(Self::is_near(item)).count(),
            meshes: Self::near(item, frame).cloned().collect(),
            still: frame.still.clone(),
            lights: lights.to_vec(),
            ambient,
        }
    }

    /// Whether a picture taken now would be of the same.
    fn is(
        &self,
        item: &ProbeItem,
        frame: &StandardFrame,
        lights: &[Light],
        ambient: [f32; 3],
    ) -> bool {
        (&self.item, &self.lights[..], self.ambient) == (item, lights, ambient)
            && self.has_same_meshes(item, frame)
    }

    fn has_same_meshes(&self, item: &ProbeItem, frame: &StandardFrame) -> bool {
        // Most frames are like the last one: only a few things move.
        let is_near = Self::is_near(item);
        let moving = || self.meshes.iter().skip(self.resting);
        if self.still.is_same(&frame.still) {
            return moving().eq(frame.meshes.iter().filter(&is_near));
        }
        self.meshes.iter().eq(Self::near(item, frame))
    }

    fn near<'a>(item: &ProbeItem, frame: &'a StandardFrame) -> impl Iterator<Item = &'a MeshItem> {
        frame.all_meshes().filter(Self::is_near(item))
    }

    fn is_near(item: &ProbeItem) -> impl Fn(&&MeshItem) -> bool {
        let wide = item.place.matrix3;
        let half = 0.5
            * wide
                .x_axis
                .length()
                .max(wide.y_axis.length())
                .max(wide.z_axis.length());
        move |m: &&MeshItem| {
            let world = m.world;
            let own = world.to_scale_rotation_translation().0.max_element();
            m.animation.is_none() && item.distance(world.w_axis.truncate()) <= half + own
        }
    }
}

/// Which picture a probe has.
struct Slot {
    entity: Entity,
    /// `None` until the first picture is there.
    seen: Option<Seen>,
    /// Light still changed after it was taken.
    unsettled: bool,
    /// Whether a frame was drawn with it.
    shown: bool,
    /// Frames since it was last of use.
    idle: u32,
}

/// A picture on its way.
struct Taking {
    slot: usize,
    seen: Seen,
    face: usize,
    settled: bool,
}

/// One side of a picture, to draw now.
pub(super) struct Side {
    pub view: SceneView,
    pub target: RenderTarget,
}

struct Paper {
    cube: TextureView,
    faces: Vec<TextureView>,
    depth: TextureView,
}

impl Paper {
    fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let cube = gpu.device.create_texture(&TextureDescriptor {
            label: Some("reflection probe"),
            size: Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba16Float,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth = quasar_frame::texture_2d(
            &gpu.device,
            "reflection probe depth",
            SIZE,
            SIZE,
            TextureFormat::Depth32Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?;
        let face = |layer| {
            cube.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };
        Ok(Self {
            faces: (0..6).map(face).collect(),
            cube: cube.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::Cube),
                ..Default::default()
            }),
            depth: depth.create_view(&Default::default()),
        })
    }
}

/// Takes the pictures, one side in a frame.
#[derive(Default)]
pub(super) struct Probes {
    slots: Vec<Option<Slot>>,
    taking: Option<Taking>,
    paper: Option<Paper>,
    /// For the pictures, whose views are not the camera's.
    pub shadows: shadows::Shadows,
    /// The probes of this frame that have a slot.
    now: Vec<(usize, ProbeItem)>,
    /// Whose turn it is.
    turn: usize,
}

impl Probes {
    /// Whether the scene has any, so that there has to be space for pictures.
    pub fn wanted(snapshot: &RenderSnapshot<'_>) -> bool {
        let frame = snapshot.get::<StandardFrame>();
        lighting_of(snapshot).is_some() && frame.is_some_and(|f| !f.probes.is_empty())
    }

    /// The rooms of this frame, the ones that cover others first.
    pub fn rooms(&mut self, snapshot: &RenderSnapshot<'_>, eye: Vec3) -> Vec<Room> {
        if !Self::wanted(snapshot) {
            // The shadow maps are kept for the next scene with probes.
            self.slots.clear();
            self.now.clear();
            (self.taking, self.paper) = (None, None);
            return Vec::new();
        }
        let all = snapshot
            .get::<StandardFrame>()
            .map_or(&[][..], |f| &f.probes);
        let mut items: Vec<ProbeItem> = all.iter().filter(|p| p.is_sound()).copied().collect();
        items.sort_by(|a, b| {
            let key = |p: &ProbeItem| (p.distance(eye), p.volume());
            key(a)
                .partial_cmp(&key(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        items.truncate(ROOMS);
        self.slots.resize_with(ROOMS, || None);
        for slot in self.slots.iter_mut().flatten() {
            let used = items.iter().any(|i| i.entity == slot.entity);
            slot.idle = if used { 0 } else { slot.idle + 1 };
        }
        self.now.clear();
        for item in &items {
            let has = |s: &Option<Slot>| s.as_ref().is_some_and(|s| s.entity == item.entity);
            let at = self.slots.iter().position(has).unwrap_or_else(|| {
                // An empty one, or that of the probe that was not needed for
                // longest.
                let idle = |i: &usize| self.slots[*i].as_ref().map_or(u32::MAX, |s| s.idle);
                let at = (0..ROOMS).max_by_key(idle).unwrap_or(0);
                self.slots[at] = Some(Slot {
                    entity: item.entity,
                    seen: None,
                    unsettled: false,
                    shown: false,
                    idle: 0,
                });
                at
            });
            self.now.push((at, *item));
        }
        let mut rooms: Vec<(f32, Room)> = Vec::new();
        for (at, item) in &self.now {
            // Where the picture was taken, also while the next one is on its
            // way.
            let Some(slot) = &mut self.slots[*at] else {
                continue;
            };
            let Some(taken) = &slot.seen else { continue };
            slot.shown = true;
            let room = Room {
                place: item.place,
                seen_from: Vec3::from(taken.item.place.translation),
                blend: item.probe.blend.max(0.0),
                strength: item.probe.strength.min(1.0),
                picture: *at as u32,
            };
            rooms.push((item.volume(), room));
        }
        rooms.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        rooms.into_iter().map(|(_, room)| room).collect()
    }

    /// The side to draw in this frame, if any. `settled` is whether the light
    /// that bounces is found, and `loading` whether things are still missing.
    pub fn next(
        &mut self,
        gpu: &Gpu,
        frame: Option<&StandardFrame>,
        view: &SceneView,
        lights: &[Light],
        settled: bool,
        loading: bool,
    ) -> GraphicsResult<Option<Side>> {
        let Some(frame) = frame.filter(|_| !self.now.is_empty() && !loading) else {
            return Ok(None);
        };
        // One that lost its place meanwhile is not finished.
        let kept = |t: &Taking| {
            let entity = t.seen.item.entity;
            self.now
                .iter()
                .any(|(at, i)| *at == t.slot && i.entity == entity)
        };
        if !self.taking.as_ref().is_some_and(kept) {
            self.taking = None;
            for i in 0..self.now.len() {
                let (at, item) = self.now[(self.turn + i) % self.now.len()];
                let Some(slot) = &self.slots[at] else {
                    continue;
                };
                let due = match (&slot.seen, item.probe.refresh) {
                    (None, _) | (_, ReflectionRefresh::Always) => true,
                    (Some(old), ReflectionRefresh::Once) => {
                        old.item.place != item.place || (slot.unsettled && settled)
                    }
                    (Some(old), ReflectionRefresh::Changes) => {
                        !old.is(&item, frame, lights, view.ambient) || (slot.unsettled && settled)
                    }
                };
                if due {
                    self.turn = (self.turn + i + 1) % self.now.len();
                    self.taking = Some(Taking {
                        slot: at,
                        seen: Seen::of(&item, frame, lights, view.ambient),
                        face: 0,
                        settled,
                    });
                    break;
                }
            }
        }
        let Some(taking) = &self.taking else {
            return Ok(None);
        };
        let paper = match &self.paper {
            Some(paper) => paper,
            None => self.paper.insert(Paper::new(gpu)?),
        };
        let (forward, up) = ROOM_FACES[taking.face];
        let eye = Vec3::from(taking.seen.item.place.translation);
        let looking = look_to(eye, forward, up);
        let lens = perspective(std::f32::consts::FRAC_PI_2, 1.0, NEAR, FAR);
        Ok(Some(Side {
            view: SceneView {
                view_projection: lens * looking,
                steady: lens * looking,
                eye,
                forward,
                ..*view
            },
            target: RenderTarget {
                color: paper.faces[taking.face].clone(),
                depth: Some(paper.depth.clone()),
                format: TextureFormat::Rgba16Float,
                width: SIZE,
                height: SIZE,
            },
        }))
    }

    /// The side from [`Self::next`] is drawn. After the last, this turns them
    /// into what things mirror.
    pub fn drawn(
        &mut self,
        gpu: &Gpu,
        renderer: &SurroundingsRenderer,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        let (Some(taking), Some(paper)) = (&mut self.taking, &self.paper) else {
            return Ok(None);
        };
        taking.face += 1;
        if taking.face < ROOM_FACES.len() {
            return Ok(None);
        }
        let done = self.taking.take().expect("just looked");
        let work = renderer.room(gpu, done.slot as u32, &paper.cube)?;
        if let Some(slot) = &mut self.slots[done.slot] {
            slot.seen = Some(done.seen);
            slot.unsettled = !done.settled;
            slot.shown = false;
        }
        Ok(Some(work))
    }

    /// Whether a picture is still missing or shows light that was not all
    /// there yet.
    pub fn is_loading(&self) -> bool {
        let missing = |s: &Slot| !s.shown || s.unsettled;
        let mut slots = self.now.iter().map(|(at, _)| &self.slots[*at]);
        slots.any(|s| s.as_ref().is_none_or(missing))
    }

    pub fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.shadows.release();
        gpu.wait()
    }
}
