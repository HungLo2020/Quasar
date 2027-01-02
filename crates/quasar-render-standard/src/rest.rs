//! Meshes that rest stay on the graphics card: only what changes is worked out
//! again.
use super::objects::{Objects, ShapeKey, shape_key};
use super::{LookFrame, MeshItem, Step, StepContext, StillMeshes, material};
use quasar_components::render::Shape;
use quasar_components::{Material, MaterialFile};
use quasar_ecs::prelude::Entity;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::Mat4;
use quasar_render_3d::{
    BounceThing, LitMaterial, MAX_SCENE_LEVELS, Mesh as GpuMesh, MeshScene, PassOptions, PropCull,
    SceneMesh, SceneMeshId, ScenePass, ShaderMaterial, SurfaceMaterial, SurfaceRenderState3D,
};
use quasar_systems::models::{PoseChanges, SceneModel};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use vulkanic_gal::TextureView;

/// From so many things on, finding out which are hidden behind others takes
/// less time than drawing them.
const MANY: usize = 512;
/// How many texels a simpler version may be off in a shadow map.
const SHADOW_DETAIL: f32 = 0.5;

/// What the looks of things depend on besides their own numbers.
#[derive(Clone, PartialEq)]
struct LookKey {
    shape: Shape,
    texture: String,
    material: Option<Material>,
}

impl Eq for LookKey {}

impl Hash for LookKey {
    fn hash<H: Hasher>(&self, to: &mut H) {
        std::mem::discriminant(&self.shape).hash(to);
        if let Shape::Model(path) = &self.shape {
            path.hash(to);
        }
        self.texture.hash(to);
        if let Some(m) = &self.material {
            (&m.file, &m.normal_map, &m.roughness_map, &m.metal_map).hash(to);
            m.shader.hash(to);
            [m.metal, m.roughness, m.transmission]
                .map(f32::to_bits)
                .hash(to);
        }
    }
}

/// What a look was made of the last time. Another one looks different.
#[derive(PartialEq)]
struct Made {
    material: Option<MaterialFile>,
    pictures: Option<([Option<TextureView>; 4], Option<ShaderMaterial>)>,
    /// Which model it is, and how many of its parts light can bounce off.
    model: Option<(usize, usize)>,
}

struct Look {
    item: Arc<MeshItem>,
    things: usize,
    made: Option<Made>,
    file: Option<MaterialFile>,
    texture: String,
    /// The bones of a model that isn't animated.
    pose: Vec<[[f32; 4]; 4]>,
}

/// A part of a thing in the scene.
struct Part {
    id: SceneMeshId,
    mesh: GpuMesh,
    model: Mat4,
}

struct Thing {
    item: Arc<MeshItem>,
    look: usize,
    /// None if it can't stay on the graphics card, because its far side, its
    /// bones or another model of it depend on the camera or the time, or it
    /// has a shader of its own.
    parts: Option<Vec<Part>>,
    bounces: Vec<BounceThing>,
}

/// What rests in the scene that is drawn.
#[derive(Default)]
pub(super) struct Still {
    scene: Option<MeshScene>,
    /// The groups that `things` are of.
    groups: StillMeshes,
    things: Vec<Vec<Thing>>,
    looks: Vec<Option<Look>>,
    by_key: HashMap<LookKey, usize>,
    /// Those that are drawn as if they moved.
    pub loose: Vec<Arc<MeshItem>>,
    /// Whether the scene is lit as in the world, and light bounces in it.
    lit: (bool, bool),
}

impl Still {
    pub fn casts_shadows(&self) -> bool {
        self.scene.as_ref().is_some_and(|s| s.casts_shadows())
    }

    pub fn stamp(&self, view_projection: Mat4) -> u64 {
        self.scene.as_ref().map_or(0, |s| s.stamp(view_projection))
    }

    pub fn bounces(&self) -> impl Iterator<Item = &BounceThing> {
        self.things.iter().flatten().flat_map(|t| &t.bounces)
    }

    /// Adds the built-in shapes that are in use.
    pub fn add_shapes(&self, to: &mut HashSet<ShapeKey>) {
        for look in self.looks.iter().flatten() {
            let tiles = look.file.as_ref().map(|f| material::tiles(&f.material));
            to.insert(shape_key(&look.item.mesh.shape, tiles.unwrap_or([1.0; 2])));
        }
    }

    pub fn shadows(&mut self, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let Some(scene) = &mut self.scene else {
            return Ok(());
        };
        let maps = ctx.shadow_maps.iter();
        let maps: Vec<_> = maps.map(|m| (m.view_projection, m.depth.clone())).collect();
        let prepared = scene.shadows(ctx.gpu, &maps, SHADOW_DETAIL)?;
        let stats = prepared.stats;
        ctx.count(stats.draws as u64, stats.uniform_upload_bytes as u64);
        ctx.submit(prepared.commands);
        Ok(())
    }

    pub fn draw(
        &mut self,
        surface: &mut SurfaceRenderState3D,
        step: Step,
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        let Some(scene) = self.scene.as_mut().filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        let detail = ctx.snapshot.get::<LookFrame>().map(|f| f.detail);
        surface.set_fog(ctx.fog())?;
        let prepared = surface.prepare_scene(
            ctx.gpu,
            ctx.target,
            ctx.view.lit_camera(),
            ctx.lighting(),
            scene,
            ctx.shadows,
            &ScenePass {
                pass: PassOptions::load(),
                detail: detail.unwrap_or_default().0,
                leave_out_hidden: {
                    // It is found out from what the last picture of this view hid.
                    step == Step::Solid && !ctx.is_picture() && scene.len() >= MANY
                },
                // A probe stands in what would hide the room from it.
                around_eye: step != Step::Reflections,
            },
        )?;
        let stats = prepared.stats;
        ctx.count(stats.draws as u64, stats.uniform_upload_bytes as u64);
        ctx.count_triangles(stats.triangles as u64);
        ctx.submit(prepared.commands);
        Ok(())
    }

    fn look_of(&mut self, item: &Arc<MeshItem>) -> usize {
        let key = LookKey {
            shape: item.mesh.shape.clone(),
            texture: item.mesh.texture.clone(),
            material: item.material.clone(),
        };
        let index = *self.by_key.entry(key).or_insert_with(|| {
            let look = Look {
                item: item.clone(),
                things: 0,
                made: None,
                file: None,
                texture: String::new(),
                pose: Vec::new(),
            };
            let free = self.looks.iter().position(Option::is_none);
            let index = free.unwrap_or_else(|| {
                self.looks.push(None);
                self.looks.len() - 1
            });
            self.looks[index] = Some(look);
            index
        });
        let look = self.looks[index].as_mut().expect("it has a key");
        look.things += 1;
        index
    }

    /// Takes the parts of a thing out of the scene.
    fn take_out(&mut self, parts: &[Part]) {
        if let Some(scene) = &mut self.scene {
            for part in parts {
                scene.remove(part.id);
            }
        }
    }
}

impl Objects {
    /// Brings what is on the graphics card up to date with `now`. If frames
    /// are added up, what begins to move is noted with the place where it was.
    pub(super) fn keep_still(
        &mut self,
        gpu: &Gpu,
        now: &StillMeshes,
        bounces: bool,
        adds_up: bool,
    ) -> GraphicsResult<()> {
        let lit = (self.realistic, bounces);
        let is_lit_otherwise = std::mem::replace(&mut self.still.lit, lit) != lit;
        // Which looks changed since the last frame.
        let mut other = vec![is_lit_otherwise; self.still.looks.len()];
        for (index, is_other) in other.iter_mut().enumerate() {
            *is_other |= self.remake(gpu, index, bounces)?;
        }
        let has_other = other.contains(&true);
        let groups = now.groups();
        let mut is_changed = has_other;
        let count = groups.len().max(self.still.things.len());
        self.still.things.resize_with(count, Vec::new);
        for (i, before) in (0..count).zip(0..) {
            let was = self.still.groups.groups().get(before);
            let same = groups
                .get(i)
                .zip(was)
                .is_some_and(|(a, b)| Arc::ptr_eq(a, b));
            if same && !has_other {
                continue;
            }
            let items = groups.get(i).map_or(&[][..], |g| g.as_slice());
            let mut things = std::mem::take(&mut self.still.things[i]);
            for at in 0..items.len().max(things.len()) {
                let old = things.get(at);
                let new = items.get(at);
                let stays = (old.zip(new)).is_some_and(|(o, n)| Arc::ptr_eq(&o.item, n));
                if stays && old.is_none_or(|o| !other.get(o.look).is_some_and(|o| *o)) {
                    continue;
                }
                is_changed = true;
                if let Some(old) = things.get_mut(at) {
                    let parts = old.parts.take().unwrap_or_default();
                    self.still.take_out(&parts);
                    self.leave_look(old.look);
                    if adds_up && !stays {
                        let entity: Entity = old.item.entity;
                        for (i, part) in parts.into_iter().enumerate() {
                            self.last.insert((entity, i), (part.mesh, part.model));
                        }
                    }
                }
                if let Some(new) = new {
                    let thing = self.put(gpu, new, bounces)?;
                    match things.get_mut(at) {
                        Some(old) => *old = thing,
                        None => things.push(thing),
                    }
                }
            }
            things.truncate(items.len());
            self.still.things[i] = things;
        }
        self.still.groups = now.clone();
        if is_changed {
            let things = self.still.things.iter().flatten();
            let loose = things.filter(|t| t.parts.is_none());
            self.still.loose = loose.map(|t| t.item.clone()).collect();
        }
        Ok(())
    }

    fn leave_look(&mut self, index: usize) {
        let look = self.still.looks[index].as_mut().expect("it has things");
        look.things -= 1;
        if look.things == 0 {
            self.still.looks[index] = None;
            self.still.by_key.retain(|_, i| *i != index);
        }
    }

    /// Reads again what a look is made of if that changed. Returns whether it
    /// did.
    fn remake(&mut self, gpu: &Gpu, index: usize, bounces: bool) -> GraphicsResult<bool> {
        let Some(mut look) = self.still.looks[index].take() else {
            return Ok(false);
        };
        let item = look.item.clone();
        let (file, texture) = self.need(gpu, &item)?;
        let mut path = "";
        if let Shape::Model(model) = &item.mesh.shape {
            path = model;
        }
        if bounces {
            self.sort(&item.mesh.shape, path);
        }
        let model = self.model(path);
        let made = Made {
            pictures: match model {
                // What its own material puts on any part.
                Some(_) => file.as_ref().map(|f| {
                    let white = LitMaterial::textured(self.white()).into();
                    pictures(self.material_of_part(&item, Some(f), white))
                }),
                None => (self.shape_of(&item, file.as_ref(), &texture)).map(|(_, m)| pictures(m)),
            },
            model: model.map(|m| (Arc::as_ptr(m.scene()) as usize, m.bounces())),
            material: file.clone(),
        };
        let is_other = look.made.as_ref() != Some(&made);
        if is_other {
            look.pose = model.map_or(Vec::new(), |m| rest_pose(m.scene()));
        }
        (look.made, look.file, look.texture) = (Some(made), file, texture);
        self.still.looks[index] = Some(look);
        Ok(is_other)
    }

    /// Puts something into the scene.
    fn put(&mut self, gpu: &Gpu, item: &Arc<MeshItem>, bounces: bool) -> GraphicsResult<Thing> {
        let index = self.still.look_of(item);
        if self.still.looks[index]
            .as_ref()
            .is_some_and(|l| l.made.is_none())
        {
            self.remake(gpu, index, bounces)?;
        }
        let mut thing = Thing {
            item: item.clone(),
            look: index,
            parts: None,
            bounces: Vec::new(),
        };
        let look = self.still.looks[index].as_ref().expect("just found");
        let file = look.file.as_ref();
        let mut meshes = Vec::new();
        if let Shape::Model(path) = &item.mesh.shape {
            let Some(model) = self.model(path) else {
                // Its file may come later.
                return Ok(thing);
            };
            if !model.can_rest() {
                return Ok(thing);
            }
            for part in model.draws(0, item.world, &look.pose) {
                let material = self.material_of_part(item, file, part.draw.material.clone());
                if bounces {
                    let light = self.bounce_of_part(item, file, model, &part, &material);
                    thing.bounces.extend(light);
                }
                meshes.push(SceneMesh {
                    levels: model.levels(&part, MAX_SCENE_LEVELS),
                    mesh: part.draw.mesh.clone(),
                    model: part.draw.model,
                    material,
                    casts_shadows: item.mesh.shadows,
                    closed: false,
                });
            }
        } else if let Some((mesh, material)) = self.shape_of(item, file, &look.texture) {
            if bounces {
                let light = self.bounce_of_shape(item, file, &look.texture, &material);
                thing.bounces.extend(light);
            }
            meshes.push(SceneMesh {
                mesh,
                levels: Vec::new(),
                model: item.world,
                material,
                casts_shadows: item.mesh.shadows && !item.mesh.unlit,
                closed: !super::objects::is_flat(&item.mesh.shape),
            });
        }
        let is_loose = |m: &SurfaceMaterial| m.lit.base.transparent || m.shader.is_some();
        if meshes.iter().any(|m| is_loose(&m.material)) {
            thing.bounces.clear();
            return Ok(thing);
        }
        let scene = match &mut self.still.scene {
            Some(scene) => scene,
            none => none.insert(MeshScene::new(gpu, PropCull::Auto)?),
        };
        let mut parts = Vec::with_capacity(meshes.len());
        for mut m in meshes {
            if self.realistic {
                material::as_light(&mut m.material.lit, m.material.emissive_map.as_mut());
            }
            parts.push(Part {
                id: scene.insert(&m)?,
                model: m.model,
                mesh: m.mesh,
            });
        }
        thing.parts = Some(parts);
        Ok(thing)
    }
}

/// The pictures that it is made of, and its shader.
fn pictures(m: SurfaceMaterial) -> ([Option<TextureView>; 4], Option<ShaderMaterial>) {
    let pictures = [
        Some(m.lit.base.texture_view),
        m.normal_map.map(|n| n.texture_view),
        m.emissive_map.map(|e| e.texture_view),
        m.finish_map.map(|f| f.texture_view),
    ];
    (pictures, m.shader)
}

/// The bones of a model as its file has them.
fn rest_pose(model: &SceneModel) -> Vec<[[f32; 4]; 4]> {
    if model.is_posable() {
        model.changed_pose(None, &PoseChanges::default())
    } else {
        Vec::new()
    }
}
