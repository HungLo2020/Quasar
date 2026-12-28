//! The built-in part `foliage`: what grows on landscapes.
use super::objects::scale_of;
use super::pictures::Problems;
use super::{FOLIAGE_ORDER, SceneView, StandardPart, StandardParts, Step, StepContext};
use quasar_assets::model::ModelAlpha;
use quasar_components::{
    AssetRoot, DrawnTransforms, GlobalTransform, InLevel, OutOfSight, ViewedLevel,
};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::{
    FoliageRenderer, FoliageScene, FoliageStats, Pixels, PlantAmount, PlantGroup, PlantLook,
    PlantMesh, PlantPart,
};
use quasar_render_graph::runtime::Extracted;
use quasar_runtime::{App, Extract};
use quasar_systems::foliage::{
    FoliageQuality, FoliageView, LoosePlant, Plant, PlantFiles, PlantId, PlantKinds, PlantShape,
    TerrainPlants,
};
use quasar_systems::models::{Models, RETRY, SceneModel};
use quasar_systems::sky::{SkyNow, SkySystems};
use quasar_systems::terrain::{TerrainLand, TerrainSystems};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The plants of one `Foliage`, or all `LoosePlant`s of one file.
#[derive(Clone)]
pub struct FoliageItem {
    /// `None` for loose ones.
    pub entity: Option<Entity>,
    pub kinds: Arc<PlantKinds>,
    pub groups: Vec<PlantGroup>,
    pub amounts: Vec<PlantAmount>,
    pub place: Vec3,
    pub loading: bool,
}

/// What grows in a frame (in the extracted snapshot).
#[derive(Clone, Default)]
pub struct FoliageFrame {
    pub items: Vec<FoliageItem>,
    /// What is multiplied with how far each kind is seen.
    pub distance: f32,
    /// Where the wind blows to.
    pub wind: [f32; 2],
    pub seconds: f64,
}

/// What it took to draw the foliage of the last frame (a resource).
#[derive(Resource, Clone, Default)]
pub struct FoliageDrawing(Arc<Mutex<FoliageStats>>);

impl FoliageDrawing {
    pub fn stats(&self) -> FoliageStats {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The least wind there is: nothing outdoors is ever quite still.
const BREEZE: f32 = 0.6;

/// Draws what grows on the landscapes of a game.
pub(super) fn install(app: &mut App, parts: &StandardParts, models: Models) {
    app.add_systems(
        Extract,
        extract_foliage.after(TerrainSystems).after(SkySystems),
    );
    let drawing = FoliageDrawing::default();
    app.insert_resource(drawing.clone());
    parts.add(FOLIAGE_ORDER, "foliage", move |_| {
        Ok(Box::new(FoliagePart::new(models.clone(), drawing.clone())))
    });
}

/// The loose plants of the last frame, by file and kind. A list that is still
/// right is passed on as it is, and isn't sent to the GPU again.
pub type LooseGroups = BTreeMap<(String, usize), Arc<Vec<Plant>>>;

/// `Extract`: lists what is seen of foliage in a [`FoliageFrame`].
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn extract_foliage(
    mut out: ResMut<Extracted>,
    all: Query<
        (
            Entity,
            &TerrainLand,
            &TerrainPlants,
            &FoliageView,
            &GlobalTransform,
            &InLevel,
        ),
        Without<OutOfSight>,
    >,
    loose: Query<(Entity, &LoosePlant, &GlobalTransform, &InLevel), Without<OutOfSight>>,
    viewed: Option<Res<ViewedLevel>>,
    drawn: Option<Res<DrawnTransforms>>,
    quality: Option<Res<FoliageQuality>>,
    sky: Option<Res<SkyNow>>,
    root: Res<AssetRoot>,
    mut files: ResMut<PlantFiles>,
    mut before: Local<LooseGroups>,
) {
    let quality = quality.map_or_else(FoliageQuality::default, |q| *q);
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    let mut items: Vec<FoliageItem> = all
        .iter()
        .filter(|(.., level)| viewed.shows(Some(level)))
        .map(|(entity, land, plants, view, at, _)| {
            let kinds = plants.kinds().clone();
            let amount = |k: usize| PlantAmount {
                amount: plants.amount(k),
                ground: plants.ground_amount(land, k),
                density: if kinds.plants[k].trunk[0] > 0.0 {
                    1.0
                } else {
                    quality.density
                },
            };
            FoliageItem {
                entity: Some(entity),
                groups: view
                    .tiles()
                    .filter(|t| !t.plants.is_empty())
                    .map(|t| PlantGroup {
                        kind: t.kind,
                        plants: t.plants.clone(),
                        min: t.min,
                        max: t.max,
                    })
                    .collect(),
                amounts: (0..kinds.plants.len()).map(amount).collect(),
                kinds,
                place: at.translation(),
                loading: view.is_loading(),
            }
        })
        .collect();
    items.sort_by_key(|i| i.entity);
    let mut by_file: BTreeMap<&str, BTreeMap<usize, Vec<Plant>>> = BTreeMap::new();
    let loose = loose.iter().filter(|(.., l)| viewed.shows(Some(l)));
    for (entity, plant, at, _) in loose {
        let Some(kinds) = files.get(&root, &plant.plants) else {
            continue;
        };
        let Some(kind) = kinds.find(&plant.kind) else {
            continue;
        };
        let at = drawn.as_ref().map_or(*at, |d| d.get(entity, at));
        let (scale, turn, at) = at.0.to_scale_rotation_translation();
        let one = Plant {
            id: PlantId {
                kind: kind as u32,
                added: true,
                at: (0, 0),
            },
            at,
            turn,
            size: scale.abs().max_element(),
            from: 0.0,
            own: 0.5,
        };
        let kinds = by_file.entry(&plant.plants).or_default();
        kinds.entry(kind).or_default().push(one);
    }
    let mut old = std::mem::take(&mut *before);
    for (file, by_kind) in by_file {
        let Some(kinds) = files.get(&root, file) else {
            continue;
        };
        let group = |(kind, plants): (usize, Vec<Plant>)| {
            let key = (file.to_owned(), kind);
            let same = old.remove(&key).filter(|old| **old == plants);
            let plants = same.unwrap_or_else(|| Arc::new(plants));
            before.insert(key, plants.clone());
            let first = plants[0].at;
            let (min, max) = plants.iter().fold((first, first), |(min, max), p| {
                (min.min(p.at), max.max(p.at))
            });
            PlantGroup {
                kind,
                plants,
                min,
                max,
            }
        };
        items.push(FoliageItem {
            entity: None,
            amounts: vec![PlantAmount::default(); kinds.plants.len()],
            kinds,
            groups: by_kind.into_iter().map(group).collect(),
            place: Vec3::ZERO,
            loading: false,
        });
    }
    let (mut wind, seconds) = sky.map_or(([0.0; 2], 0.0), |s| (s.wind, s.time));
    if wind[0].hypot(wind[1]) < BREEZE {
        wind = [BREEZE, 0.0];
    }
    out.insert(FoliageFrame {
        items,
        distance: quality.distance.clamp(0.0, 4.0),
        wind,
        seconds,
    });
}

struct One {
    entity: Option<Entity>,
    kinds: Option<Arc<PlantKinds>>,
    renderer: FoliageRenderer,
    /// Models that were not there; they may come.
    missing: Vec<String>,
    /// Why they were not.
    wrong: Vec<String>,
    looked: Instant,
    loading: bool,
}

/// Draws a [`FoliageFrame`].
pub(super) struct FoliagePart {
    models: Models,
    drawing: FoliageDrawing,
    all: Vec<One>,
    problems: Problems,
}

/// A model as a plant that is seen up to `distance`, near and from afar, with
/// its pictures added to `pictures`.
fn plant_of(
    model: &SceneModel,
    distance: f32,
    pictures: &mut Vec<(u32, u32, Vec<u8>)>,
) -> [PlantMesh; 2] {
    // The most that nobody sees where the second mesh begins: a pixel, 1080
    // of them high, with a view of 60 degrees.
    let most = distance * PlantLook::FINE / 935.0;
    let data = model.data();
    let mut layers: BTreeMap<usize, usize> = BTreeMap::new();
    let whole: Vec<(usize, Mat4)> = if data.instances.is_empty() {
        (0..data.primitives.len())
            .map(|p| (p, Mat4::IDENTITY))
            .collect()
    } else {
        let instances = data.instances.iter();
        instances
            .map(|i| (i.primitive, Mat4::from_cols_array_2d(&i.transform)))
            .collect()
    };
    let mut points = Vec::new();
    for (p, _) in &whole {
        let primitive = &data.primitives[*p];
        let uv = data.materials.get(primitive.material).map(|m| m.base_uv);
        let of = |v: &quasar_assets::model::ModelVertex| {
            (v.position, v.normal, uv.map_or(v.uv, |t| t.apply(v.uv)))
        };
        points.push(primitive.vertices.iter().map(of).collect::<Vec<_>>());
    }
    let mut far = Vec::with_capacity(whole.len());
    let near: Vec<PlantPart<'_>> = whole
        .iter()
        .zip(&points)
        .map(|((p, place), points)| {
            let primitive = &data.primitives[*p];
            let material = data.materials.get(primitive.material);
            let image = material
                .and_then(|m| m.base_texture)
                .and_then(|t| data.textures.get(t))
                .map(|t| t.image);
            let picture = image.and_then(|image| {
                let there = data.images.get(image)?;
                Some(*layers.entry(image).or_insert_with(|| {
                    pictures.push((there.width, there.height, there.rgba().into_owned()));
                    pictures.len() - 1
                }))
            });
            let mut color = material.map_or([1.0; 4], |m| m.base_color);
            if material.is_none_or(|m| m.alpha == ModelAlpha::Opaque) {
                // Whatever its picture says, it has no holes.
                color[3] = 1e6;
            }
            let part = PlantPart {
                points,
                colors: primitive.colors.as_deref(),
                indices: &primitive.indices,
                color,
                picture,
                place: *place,
            };
            let most = most / scale_of(*place).max(1e-6);
            let level = primitive.levels.iter().rfind(|l| l.error <= most);
            let indices = level.map_or(part.indices, |l| &l.indices);
            far.push(PlantPart { indices, ..part });
            part
        })
        .collect();
    let is_simpler = far
        .iter()
        .zip(&near)
        .any(|(far, near)| far.indices.len() < near.indices.len());
    let far = if is_simpler { far } else { Vec::new() };
    [PlantMesh::from_parts(&near), PlantMesh::from_parts(&far)]
}

impl FoliagePart {
    pub fn new(models: Models, drawing: FoliageDrawing) -> Self {
        Self {
            models,
            drawing,
            all: Vec::new(),
            problems: Problems::default(),
        }
    }

    /// Makes the meshes of its kinds, if they are new.
    fn shapes(&mut self, one: &mut One, kinds: &Arc<PlantKinds>, gpu: &Gpu) -> GraphicsResult<()> {
        let same = one
            .kinds
            .as_ref()
            .is_some_and(|k| Arc::ptr_eq(k, kinds) || k == kinds);
        let look = !same || (!one.missing.is_empty() && one.looked.elapsed() >= RETRY);
        if look {
            one.looked = Instant::now();
        }
        if !look || (same && !one.missing.iter().any(|path| self.models.get(path).is_ok())) {
            return Ok(());
        }
        one.missing.clear();
        one.wrong.clear();
        let mut pictures = Vec::new();
        let mut looks = Vec::new();
        for kind in &kinds.plants {
            let meshes = match &kind.shape {
                PlantShape::Model(path) => match self.models.get(path) {
                    Ok(model) => plant_of(&model, kind.distance, &mut pictures),
                    Err(e) => {
                        one.wrong.push(format!("{path}: {e}"));
                        one.missing.push(path.clone());
                        Default::default()
                    }
                },
                shape => PlantMesh::built_in(shape),
            };
            looks.push(PlantLook {
                meshes,
                color: kind.color,
                wind: kind.wind,
                distance: kind.distance,
                shadows: kind.shadows,
            });
        }
        let pixels: Vec<_> = pictures
            .iter()
            .map(|(w, h, rgba)| Pixels {
                size: (*w, *h),
                rgba,
            })
            .collect();
        one.renderer.set_kinds(gpu, &looks, &pixels)?;
        one.kinds = Some(kinds.clone());
        Ok(())
    }

    fn update(&mut self, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let mut old = std::mem::take(&mut self.all);
        self.problems.sweep();
        let Some(frame) = ctx.snapshot.get::<FoliageFrame>() else {
            return Ok(());
        };
        for item in &frame.items {
            let same = |o: &One| {
                let kinds = o.kinds.as_ref();
                o.entity == item.entity
                    && (item.entity.is_some() || kinds.is_some_and(|k| *k == item.kinds))
            };
            let mut one = match old.iter().position(same) {
                Some(i) => old.swap_remove(i),
                None => One {
                    entity: item.entity,
                    kinds: None,
                    renderer: FoliageRenderer::new(ctx.gpu)?,
                    missing: Vec::new(),
                    wrong: Vec::new(),
                    looked: Instant::now(),
                    loading: false,
                },
            };
            one.loading = item.loading;
            self.shapes(&mut one, &item.kinds, ctx.gpu)?;
            one.wrong.iter().for_each(|e| self.problems.keep(e));
            one.renderer.update(
                ctx.gpu,
                &FoliageScene {
                    groups: &item.groups,
                    amounts: &item.amounts,
                    place: item.place,
                    distance: frame.distance,
                    wind: frame.wind,
                    // So that a number of few digits is fine enough.
                    seconds: (frame.seconds % 3600.0) as f32,
                },
            );
            self.all.push(one);
        }
        Ok(())
    }
}

impl StandardPart for FoliagePart {
    fn name(&self) -> &str {
        "foliage"
    }

    fn problems(&self) -> &[String] {
        &self.problems
    }

    fn is_loading(&self) -> bool {
        self.all.iter().any(|o| o.loading)
    }

    fn shadow_stamp(&self, view_projection: Mat4, view: &SceneView) -> Option<u64> {
        // The wind moves them all the time.
        let sway = |o: &One| o.renderer.casts_into(view_projection, view.eye);
        (!self.all.iter().any(sway)).then_some(0)
    }

    fn casts_shadows(&self) -> bool {
        self.all.iter().any(|o| o.renderer.casts_shadows())
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        match step {
            Step::Prepare => self.update(ctx),
            Step::Shadows => {
                for one in &mut self.all {
                    for map in ctx.shadow_maps {
                        let eye = ctx.view.eye;
                        let (depth, view) = (&map.depth, map.view_projection);
                        let commands = one.renderer.draw_depth(ctx.gpu, depth, view, eye)?;
                        if let Some(commands) = commands {
                            ctx.submit(commands);
                            ctx.count(1, 0);
                        }
                    }
                }
                Ok(())
            }
            Step::Solid | Step::Reflections => {
                let mut sum = FoliageStats::default();
                for one in &mut self.all {
                    let drawn = one.renderer.draw(
                        ctx.gpu,
                        ctx.target,
                        ctx.view.lit_camera(),
                        ctx.lighting(),
                        ctx.shadows,
                        ctx.fog(),
                    )?;
                    if let Some((commands, stats)) = drawn {
                        ctx.submit(commands);
                        ctx.count(stats.draws as u64, stats.uploaded as u64);
                        ctx.count_triangles(stats.triangles as u64);
                        sum.plants += stats.plants;
                        sum.triangles += stats.triangles;
                        sum.draws += stats.draws;
                        sum.uploaded += stats.uploaded;
                    }
                }
                *self.drawing.0.lock().unwrap_or_else(|e| e.into_inner()) = sum;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.all.clear();
        gpu.wait()
    }
}
