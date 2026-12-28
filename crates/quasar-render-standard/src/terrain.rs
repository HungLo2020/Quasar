//! The built-in part `terrain`: landscapes.
use super::bounced::Sorted;
use super::material::average_light;
use super::pictures::{Problems, read_picture};
use super::{SceneView, StandardPart, StandardParts, Step, StepContext, TERRAIN_ORDER};
use quasar_assets::{AssetCache, AssetFiles};
use quasar_components::{GlobalTransform, InLevel, OutOfSight, Terrain, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Affine3A, Mat4, Vec3};
use quasar_render_3d::{
    BounceThing, Pixels, TerrainRenderer, TerrainScene, TerrainStats, chosen_light,
};
use quasar_render_graph::runtime::Extracted;
use quasar_runtime::{App, Extract};
use quasar_systems::terrain::{
    Drawn, Grounds, MAX_GROUNDS, TerrainLand, TerrainPlugin, TerrainSystems, TerrainView, Tile,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// One [`Terrain`] to draw.
#[derive(Clone)]
pub struct TerrainItem {
    pub entity: Entity,
    pub place: Vec3,
    pub drawn: Vec<Drawn>,
    pub grounds: Arc<Grounds>,
    pub amounts: [f32; MAX_GROUNDS],
    pub spacing: f32,
    /// How high the camera is above the ground below it.
    pub above: f32,
    pub shadows: bool,
    pub loading: bool,
}

/// The landscapes of a frame (in the extracted snapshot).
#[derive(Clone, Default)]
pub struct TerrainFrame(pub Vec<TerrainItem>);

/// What it took to draw the landscapes of the last frame (a resource).
#[derive(Resource, Clone, Default)]
pub struct TerrainDrawing(Arc<Mutex<TerrainStats>>);

impl TerrainDrawing {
    pub fn stats(&self) -> TerrainStats {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Draws the [`Terrain`]s of a game.
pub(super) fn install(app: &mut App, parts: &StandardParts, files: &AssetFiles) {
    app.add_plugins(TerrainPlugin);
    app.add_systems(Extract, extract_terrains.after(TerrainSystems));
    let files = files.clone();
    let drawing = TerrainDrawing::default();
    app.insert_resource(drawing.clone());
    parts.add(TERRAIN_ORDER, "terrain", move |_| {
        Ok(Box::new(Terrains::new(files.clone(), drawing.clone())))
    });
}

/// `Extract`: lists what is seen of the [`Terrain`]s in a [`TerrainFrame`].
#[allow(clippy::type_complexity)]
pub fn extract_terrains(
    mut out: ResMut<Extracted>,
    terrains: Query<
        (
            Entity,
            &Terrain,
            &TerrainLand,
            &TerrainView,
            &GlobalTransform,
            &InLevel,
        ),
        Without<OutOfSight>,
    >,
    viewed: Option<Res<ViewedLevel>>,
) {
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    let mut frame: Vec<TerrainItem> = terrains
        .iter()
        .filter(|(.., level)| viewed.shows(Some(level)))
        .map(|(entity, terrain, land, view, at, _)| TerrainItem {
            entity,
            place: at.translation(),
            drawn: view.drawn().to_vec(),
            grounds: land.shared_grounds(),
            amounts: land.amounts(),
            spacing: land.spacing(),
            above: view.above(),
            shadows: terrain.shadows,
            loading: view.is_loading(),
        })
        .collect();
    frame.sort_by_key(|t| t.entity);
    out.insert(TerrainFrame(frame));
}

struct One {
    entity: Entity,
    renderer: TerrainRenderer,
    grounds: Option<Arc<Grounds>>,
    /// Notes when the pictures of the grounds change.
    pictures: AssetCache<()>,
    item: TerrainItem,
    /// Which of them can't be read.
    wrong: Vec<String>,
    /// The light that each ground gives back.
    lights: Vec<[f32; 3]>,
    /// How much there is of each ground in the light of `near`.
    amounts: Vec<f32>,
    /// The squares around the camera that light bounces off.
    near: HashMap<*const Tile, Near>,
}

/// A square that light bounces off.
struct Near {
    tile: Arc<Tile>,
    shape: Sorted,
    light: [f32; 3],
}

/// How far from the camera light bounces off the land, in units.
const BOUNCES: f32 = 96.0;
/// Every how many points of a square light bounces.
const COARSE: usize = 4;
/// How many points a square has along a side.
const WIDE: usize = 33;
/// A change in how much there is of a ground that shows in its light.
const SHOWS: f32 = 1.0 / 16.0;

impl Near {
    fn new(tile: &Arc<Tile>, spacing: f32, amounts: &[f32], lights: &[[f32; 3]]) -> Self {
        let node = tile.node;
        let from = node.area().from;
        let wide = WIDE;
        let step = node.step() as f32 * spacing;
        let mut corners = Vec::new();
        for j in (0..wide).step_by(COARSE) {
            for i in (0..wide).step_by(COARSE) {
                corners.push([
                    from.0 as f32 * spacing + i as f32 * step,
                    tile.heights[j * wide + i],
                    from.1 as f32 * spacing + j as f32 * step,
                ]);
            }
        }
        let row = (wide / COARSE + 1) as u32;
        let mut indices = Vec::new();
        for j in 0..row - 1 {
            for i in 0..row - 1 {
                let hole = |i: usize, j: usize| tile.facing[j * wide + i][3] > 127;
                let (ci, cj) = (i as usize * COARSE, j as usize * COARSE);
                // Light gets in where there is any hole.
                if (0..COARSE * COARSE).any(|k| hole(ci + k % COARSE, cj + k / COARSE)) {
                    continue;
                }
                let a = j * row + i;
                indices.extend([a, a + row, a + 1, a + 1, a + row, a + row + 1]);
            }
        }
        Self {
            tile: tile.clone(),
            shape: Sorted::new(corners, indices),
            light: Self::light(tile, amounts, lights),
        }
    }

    /// The light that a square gives back on average.
    fn light(tile: &Tile, amounts: &[f32], lights: &[[f32; 3]]) -> [f32; 3] {
        // Each ground lies over those before it.
        let mut light = [0.0; 3];
        let points = WIDE * WIDE;
        for p in (0..points).step_by(7) {
            let mut here = lights.first().copied().unwrap_or([0.0; 3]);
            for (k, ground) in lights.iter().enumerate().skip(1) {
                let part = f32::from(tile.layers[k / 4][p][k % 4]) / 255.0 * amounts[k].min(1.0);
                here = std::array::from_fn(|i| here[i] + (ground[i] - here[i]) * part);
            }
            light = std::array::from_fn(|i| light[i] + here[i]);
        }
        let count = points.div_ceil(7) as f32;
        light.map(|l| l / count)
    }
}

impl One {
    /// Gets the squares around `eye` ready that light bounces off.
    fn sort(&mut self, eye: Vec3) {
        let item = &self.item;
        let near = item.drawn.iter().filter(|d| {
            let area = d.tile.node.area();
            let at = eye - item.place;
            let away = |v: f32, from: i32, to: i32| {
                (from as f32 * item.spacing - v).max(v - to as f32 * item.spacing)
            };
            away(at.x, area.from.0, area.to.0).max(away(at.z, area.from.1, area.to.1)) < BOUNCES
        });
        let mut old = std::mem::take(&mut self.near);
        let amounts = &item.amounts[..];
        let same = self.amounts.len() == amounts.len()
            && (self.amounts.iter().zip(amounts)).all(|(a, b)| (a - b).abs() < SHOWS);
        if !same {
            self.amounts = amounts.to_vec();
            for near in old.values_mut() {
                near.light = Near::light(&near.tile, amounts, &self.lights);
            }
        }
        for d in near {
            let key = Arc::as_ptr(&d.tile);
            let known = old.remove(&key);
            let near = known
                .unwrap_or_else(|| Near::new(&d.tile, item.spacing, &self.amounts, &self.lights));
            self.near.insert(key, near);
        }
    }

    fn bounces(&self) -> impl Iterator<Item = BounceThing> {
        self.item.drawn.iter().filter_map(|d| {
            let near = self.near.get(&Arc::as_ptr(&d.tile))?;
            debug_assert!(Arc::ptr_eq(&near.tile, &d.tile));
            Some(BounceThing {
                mesh: near.shape.get()?.clone(),
                place: Affine3A::from_translation(self.item.place),
                color: near.light,
                glow: [0.0; 3],
                double_sided: false,
                shadows: self.item.shadows,
            })
        })
    }
}

/// Draws a [`TerrainFrame`].
pub(super) struct Terrains {
    files: AssetFiles,
    drawing: TerrainDrawing,
    terrains: Vec<One>,
    problems: Problems,
}

impl Terrains {
    pub fn new(files: AssetFiles, drawing: TerrainDrawing) -> Self {
        Self {
            files,
            drawing,
            terrains: Vec::new(),
            problems: Problems::default(),
        }
    }

    fn update(&mut self, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let mut old = std::mem::take(&mut self.terrains);
        self.problems.sweep();
        for item in ctx.snapshot.get::<TerrainFrame>().map_or(&[][..], |f| &f.0) {
            let mut one = match old.iter().position(|o| o.entity == item.entity) {
                Some(i) => old.swap_remove(i),
                None => One {
                    entity: item.entity,
                    renderer: TerrainRenderer::new(ctx.gpu)?,
                    grounds: None,
                    pictures: AssetCache::default(),
                    item: item.clone(),
                    wrong: Vec::new(),
                    lights: Vec::new(),
                    amounts: Vec::new(),
                    near: HashMap::new(),
                },
            };
            one.item = item.clone();
            self.pictures(&mut one, ctx.gpu)?;
            one.wrong.iter().for_each(|e| self.problems.keep(e));
            one.renderer.update(
                ctx.gpu,
                &TerrainScene {
                    drawn: &item.drawn,
                    place: item.place,
                    spacing: item.spacing,
                    amounts: item.amounts,
                    above: item.above,
                },
            )?;
            if ctx.bounces() {
                one.sort(ctx.view.eye);
            } else {
                one.near.clear();
            }
            self.terrains.push(one);
        }
        Ok(())
    }

    /// Reads the pictures of the grounds, again when they change.
    fn pictures(&mut self, one: &mut One, gpu: &Gpu) -> GraphicsResult<()> {
        let grounds = &one.item.grounds;
        let same = |g: &Arc<_>| Arc::ptr_eq(g, grounds) || g == grounds;
        if !one.grounds.as_ref().is_some_and(same) {
            one.pictures.clear();
            one.grounds = Some(grounds.clone());
        }
        let mut pictures = Vec::new();
        let wrong = &mut one.wrong;
        let read = one.pictures.get(&self.files, "", |files, _| {
            wrong.clear();
            pictures.extend(grounds.grounds.iter().map(|g| {
                let path = Some(&g.picture).filter(|p| !p.is_empty())?;
                let read = read_picture(files, path);
                wrong.extend(read.as_ref().err().map(|e| format!("{path}: {e}")));
                read.ok()
            }));
            Ok(())
        });
        if !read.is_new {
            return Ok(());
        }
        let pixels: Vec<_> = pictures
            .iter()
            .map(|p| {
                p.as_ref().map(|(w, h, rgba)| Pixels {
                    size: (*w, *h),
                    rgba,
                })
            })
            .collect();
        one.renderer.set_grounds(gpu, grounds, &pixels)?;
        one.near.clear();
        let lights = grounds.grounds.iter().zip(&pictures).map(|(g, picture)| {
            let color = chosen_light(g.color);
            let light = picture.as_ref().map(|(.., rgba)| average_light(rgba));
            let light = light.unwrap_or([1.0; 3]);
            std::array::from_fn(|i| color[i] * light[i])
        });
        one.lights = lights.collect();
        Ok(())
    }
}

impl StandardPart for Terrains {
    fn name(&self) -> &str {
        "terrain"
    }

    fn problems(&self) -> &[String] {
        &self.problems
    }

    fn is_loading(&self) -> bool {
        self.terrains.iter().any(|t| t.item.loading)
    }

    fn bounces(&self) -> Vec<BounceThing> {
        self.terrains.iter().flat_map(One::bounces).collect()
    }

    fn shadow_stamp(&self, view_projection: Mat4, view: &SceneView) -> Option<u64> {
        let casting = self.terrains.iter().filter(|t| t.item.shadows);
        let stamps = casting.map(|t| t.renderer.depth_stamp(view_projection, view.eye));
        Some(stamps.fold(0, u64::wrapping_add))
    }

    fn casts_shadows(&self) -> bool {
        self.terrains.iter().any(|t| t.item.shadows)
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        match step {
            Step::Prepare => self.update(ctx),
            Step::Shadows => {
                for one in self.terrains.iter_mut().filter(|t| t.item.shadows) {
                    for map in ctx.shadow_maps {
                        let commands = one.renderer.draw_depth(
                            ctx.gpu,
                            &map.depth,
                            map.view_projection,
                            ctx.view.eye,
                            map.front,
                        )?;
                        if let Some(commands) = commands {
                            ctx.submit(commands);
                            ctx.count(1, 0);
                        }
                    }
                }
                Ok(())
            }
            Step::Solid | Step::Reflections => {
                let mut sum = TerrainStats::default();
                for one in &mut self.terrains {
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
                        ctx.count(1, stats.uploaded as u64);
                        sum.squares += stats.squares;
                        sum.triangles += stats.triangles;
                        sum.uploaded += stats.uploaded;
                        sum.missing += stats.missing;
                    }
                }
                *self.drawing.0.lock().unwrap_or_else(|e| e.into_inner()) = sum;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.terrains.clear();
        gpu.wait()
    }
}
