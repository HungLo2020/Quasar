//! The built-in part `terrain`: landscapes.
use super::bounced::Sorted;
use super::material::average_light;
use super::{StandardPart, StandardParts, Step, StepContext, TERRAIN_ORDER};
use crate::pipeline::read_picture;
use crate::runtime::Extracted;
use quasar_components::{GlobalTransform, InLevel, Terrain, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Affine3A, Vec3};
use quasar_render_3d::{
    BounceThing, Pixels, TerrainRenderer, TerrainScene, TerrainStats, chosen_light,
};
use quasar_runtime::{App, Extract};
use quasar_systems::terrain::{
    Drawn, Grounds, MAX_GROUNDS, TerrainLand, TerrainPlugin, TerrainSystems, TerrainView, Tile,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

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
pub(super) fn install(app: &mut App, parts: &StandardParts, root: &Path) {
    app.add_plugins(TerrainPlugin);
    app.add_systems(Extract, extract_terrains.after(TerrainSystems));
    let root = root.to_owned();
    let drawing = TerrainDrawing::default();
    app.insert_resource(drawing.clone());
    parts.add(TERRAIN_ORDER, "terrain", move |_| {
        Ok(Box::new(Terrains::new(root.clone(), drawing.clone())))
    });
}

/// `Extract`: lists what is seen of the [`Terrain`]s in a [`TerrainFrame`].
#[allow(clippy::type_complexity)]
pub fn extract_terrains(
    mut out: ResMut<Extracted>,
    terrains: Query<(
        Entity,
        &Terrain,
        &TerrainLand,
        &TerrainView,
        &GlobalTransform,
        &InLevel,
    )>,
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
    /// The pictures' files, as they were when they were read.
    files: Vec<Option<SystemTime>>,
    looked: Instant,
    item: TerrainItem,
    /// The light that each ground gives back.
    lights: Vec<[f32; 3]>,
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

impl Near {
    fn new(tile: &Arc<Tile>, spacing: f32, amounts: &[f32], lights: &[[f32; 3]]) -> Self {
        let node = tile.node;
        let from = node.area().from;
        let wide = 33;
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
        // Each ground lies over those before it.
        let mut light = [0.0; 3];
        let points = wide * wide;
        for p in (0..points).step_by(7) {
            let mut here = lights.first().copied().unwrap_or([0.0; 3]);
            for (k, ground) in lights.iter().enumerate().skip(1) {
                let part = f32::from(tile.layers[k / 4][p][k % 4]) / 255.0 * amounts[k].min(1.0);
                here = std::array::from_fn(|i| here[i] + (ground[i] - here[i]) * part);
            }
            light = std::array::from_fn(|i| light[i] + here[i]);
        }
        let count = points.div_ceil(7) as f32;
        Self {
            tile: tile.clone(),
            shape: Sorted::new(corners, indices),
            light: light.map(|l| l / count),
        }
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
        for d in near {
            let key = Arc::as_ptr(&d.tile);
            let known = old.remove(&key);
            let near = known
                .unwrap_or_else(|| Near::new(&d.tile, item.spacing, &item.amounts, &self.lights));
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

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Draws a [`TerrainFrame`].
pub(super) struct Terrains {
    root: PathBuf,
    drawing: TerrainDrawing,
    terrains: Vec<One>,
    problems: Vec<String>,
}

impl Terrains {
    pub fn new(root: PathBuf, drawing: TerrainDrawing) -> Self {
        Self {
            root,
            drawing,
            terrains: Vec::new(),
            problems: Vec::new(),
        }
    }

    fn update(&mut self, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let mut old = std::mem::take(&mut self.terrains);
        for item in ctx.snapshot.get::<TerrainFrame>().map_or(&[][..], |f| &f.0) {
            let mut one = match old.iter().position(|o| o.entity == item.entity) {
                Some(i) => old.swap_remove(i),
                None => One {
                    entity: item.entity,
                    renderer: TerrainRenderer::new(ctx.gpu)?,
                    grounds: None,
                    files: Vec::new(),
                    looked: Instant::now(),
                    item: item.clone(),
                    lights: Vec::new(),
                    near: HashMap::new(),
                },
            };
            one.item = item.clone();
            self.pictures(&mut one, ctx.gpu)?;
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
        let same = one
            .grounds
            .as_ref()
            .is_some_and(|g| Arc::ptr_eq(g, grounds) || g == grounds);
        if same && one.looked.elapsed() < super::models::RETRY {
            return Ok(());
        }
        one.looked = Instant::now();
        let path = |picture: &String| self.root.join(picture);
        let files: Vec<_> = grounds
            .grounds
            .iter()
            .map(|g| (!g.picture.is_empty()).then(|| modified(&path(&g.picture)))?)
            .collect();
        if same && files == one.files {
            return Ok(());
        }
        self.problems.clear();
        let pictures: Vec<_> = grounds
            .grounds
            .iter()
            .map(|g| {
                if g.picture.is_empty() {
                    return None;
                }
                match read_picture(&path(&g.picture)) {
                    Ok(picture) => Some(picture),
                    Err(e) => {
                        eprintln!("standard renderer: {e}");
                        self.problems.push(e);
                        None
                    }
                }
            })
            .collect();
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
        (one.grounds, one.files) = (Some(grounds.clone()), files);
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
