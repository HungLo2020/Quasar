//! The built-in part `terrain`: landscapes.
use super::{StandardPart, Step, StepContext};
use crate::pipeline::read_picture;
use crate::runtime::Extracted;
use quasar_components::{GlobalTransform, InLevel, Terrain, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::Vec3;
use quasar_render_3d::{Pixels, TerrainRenderer, TerrainScene, TerrainStats};
use quasar_systems::terrain::{Drawn, Grounds, MAX_GROUNDS, TerrainLand, TerrainView};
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
            Step::Solid => {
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
