//! The part `shader pack`: draws the scene through a [`ShaderPack`].
use super::{ShadowMap, StandardPart, Step, StepContext};
use crate::FeatureContext;
use crate::pipeline::{DataPipeline, OptionValue};
use crate::runtime::Extracted;
use quasar_components::{InLevel, PackValue, ShaderPack, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget};
use quasar_math::Mat4;
use quasar_render_3d::Light;
use quasar_runtime::Clock;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use vulkanic_gal::{
    LoadOp, Operations, RenderPassColorAttachment, RenderPassDescriptor, StoreOp, TextureView,
};

/// How often a pack's files are looked at for changes.
const LOOK: Duration = Duration::from_secs(1);

/// The shader pack of this frame (in the extracted snapshot).
#[derive(Clone, Debug, PartialEq)]
pub struct PackFrame {
    pub pack: ShaderPack,
    /// Seconds since the game began.
    pub time: f32,
}

/// `Extract`: copies the scene's [`ShaderPack`] into a [`PackFrame`].
pub fn extract_pack(
    mut out: ResMut<Extracted>,
    clock: Res<Clock>,
    viewed: Option<Res<ViewedLevel>>,
    packs: Query<(Entity, &ShaderPack, Option<&InLevel>)>,
) {
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    let used = packs
        .iter()
        .filter(|(_, p, level)| p.enabled && !p.file.is_empty() && viewed.shows(*level));
    if let Some((_, pack, _)) = used.min_by_key(|(e, _, _)| *e) {
        out.insert(PackFrame {
            pack: pack.clone(),
            time: clock.elapsed().as_secs_f32(),
        });
    }
}

struct Loaded {
    /// The pack's settings it has.
    set: ShaderPack,
    pipeline: DataPipeline,
}

/// Draws through the pack of a [`PackFrame`].
pub(super) struct Pack {
    root: PathBuf,
    file: String,
    /// The last change to a file of the pack.
    changed: Option<SystemTime>,
    looked: Instant,
    loaded: Option<Loaded>,
    shadow: Option<ShadowMap>,
    normals: Option<TextureView>,
    problems: Vec<String>,
}

/// When a file in the folder of `file` last changed.
fn changed(file: &Path) -> Option<SystemTime> {
    let files = std::fs::read_dir(file.parent()?).ok()?;
    files
        .filter_map(|f| f.ok()?.metadata().ok()?.modified().ok())
        .max()
}

impl Loaded {
    fn new(gpu: &Gpu, path: &Path, file: &str) -> GraphicsResult<Self> {
        Ok(Self {
            set: ShaderPack::new(file),
            pipeline: DataPipeline::load(gpu, path)?,
        })
    }

    /// Takes on the settings of `pack`.
    fn set(&mut self, gpu: &Gpu, path: &Path, pack: &ShaderPack) -> GraphicsResult<()> {
        if self.set == *pack {
            return Ok(());
        }
        let gone = self
            .set
            .buffers
            .keys()
            .any(|k| !pack.buffers.contains_key(k))
            || self
                .set
                .options
                .keys()
                .any(|k| !pack.options.contains_key(k));
        if gone {
            // Back to what the file says.
            *self = Self::new(gpu, path, &pack.file)?;
        }
        for (name, values) in &pack.buffers {
            if self.set.buffers.get(name) != Some(values) {
                self.pipeline.set_buffer(gpu, name, values)?;
            }
        }
        for (name, value) in &pack.options {
            let value = match *value {
                PackValue::Switch(on) => OptionValue::Bool(on),
                PackValue::Number(n) => OptionValue::Number(n),
            };
            self.pipeline.set_option(name, value)?;
        }
        self.set = pack.clone();
        Ok(())
    }
}

impl Pack {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            file: String::new(),
            changed: None,
            looked: Instant::now(),
            loaded: None,
            shadow: None,
            normals: None,
            problems: Vec::new(),
        }
    }

    /// Makes `loaded` what `pack` asks for, or `None` if it can't be.
    fn update(&mut self, gpu: &Gpu, pack: &ShaderPack) {
        let path = self.root.join(&pack.file);
        let other = self.file != pack.file;
        if other || self.looked.elapsed() > LOOK {
            self.looked = Instant::now();
            let changed = changed(&path);
            if other || changed != self.changed {
                self.file = pack.file.clone();
                self.changed = changed;
                self.problems.clear();
                self.loaded = match Loaded::new(gpu, &path, &pack.file) {
                    Ok(loaded) => Some(loaded),
                    Err(e) => {
                        self.fail(format!("shader pack {}: {e}", pack.file));
                        None
                    }
                };
            }
        }
        if let Some(loaded) = &mut self.loaded
            && let Err(e) = loaded.set(gpu, &path, pack)
        {
            // It goes on with the settings that work.
            loaded.set = pack.clone();
            self.fail(format!("shader pack {}: {e}", pack.file));
        }
    }

    fn fail(&mut self, problem: String) {
        if !self.problems.contains(&problem) {
            eprintln!("standard renderer: {problem}");
            self.problems.push(problem);
        }
    }

    fn drop_pack(&mut self) {
        self.file.clear();
        self.loaded = None;
        self.problems.clear();
    }
}

impl StandardPart for Pack {
    fn name(&self) -> &str {
        "shader pack"
    }

    fn problems(&self) -> &[String] {
        &self.problems
    }

    fn scene_target(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<Option<RenderTarget>> {
        self.shadow = None;
        self.normals = None;
        let Some(frame) = ctx.snapshot.get::<PackFrame>() else {
            self.drop_pack();
            return Ok(None);
        };
        self.update(ctx.gpu, &frame.pack);
        let Some(loaded) = &mut self.loaded else {
            return Ok(None);
        };
        let (width, height) = ctx.target.size();
        let format = ctx.target.format;
        let target = loaded
            .pipeline
            .scene_target(ctx.gpu, width, height, format)?;
        Ok(Some(target))
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let (Some(loaded), Some(frame)) = (&mut self.loaded, ctx.snapshot.get::<PackFrame>())
        else {
            return Ok(());
        };
        let pipeline = &mut loaded.pipeline;
        match step {
            Step::Prepare => {
                let view = ctx.view;
                // Packs work with places relative to the camera.
                let to_clip = view.view_projection * Mat4::from_translation(view.eye);
                let sun = ctx.lights.iter().enumerate().find_map(|(i, l)| match l {
                    Light::Directional { direction, .. } => Some((i, direction.map(|d| -d))),
                    _ => None,
                });
                let (light, to_sun) = sun.unwrap_or((0, [0.0, 1.0, 0.0]));
                let inputs = &mut pipeline.post_inputs;
                inputs.time = frame.time;
                inputs.frame = ctx.frame as u32;
                inputs.inverse_view_projection = to_clip.inverse().to_cols_array_2d();
                inputs.camera_position = view.eye.to_array();
                inputs.sun_direction = to_sun;
                self.shadow = pipeline.shadow_map(ctx.gpu)?.map(|map| ShadowMap {
                    front: false,
                    light,
                    view_projection: map.view_projection.as_mat4(),
                    depth: map.view,
                });
                let normals = pipeline.gbuffer("normal");
                self.normals = normals
                    .filter(|(_, format)| *format == super::steps::NORMALS)
                    .map(|(view, _)| view);
                if let Some(view) = &self.normals {
                    let mut encoder = ctx.gpu.encoder("clear normals");
                    encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some("clear normals"),
                        color_attachments: &[Some(RenderPassColorAttachment {
                            view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: Operations {
                                load: LoadOp::Clear(vulkanic_gal::Color::TRANSPARENT),
                                store: StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    });
                    ctx.submit(encoder.finish());
                }
            }
            Step::Post => {
                let commands = pipeline.run_steps(ctx.gpu, ctx.output, ctx.steps)?;
                ctx.submit(commands);
                let passes = pipeline.enabled_passes().len();
                ctx.count(passes as u64, 0);
            }
            _ => {}
        }
        Ok(())
    }

    fn shadow_maps(&self) -> Vec<ShadowMap> {
        self.shadow.iter().cloned().collect()
    }

    fn normals(&self) -> Option<TextureView> {
        self.normals.clone()
    }

    fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.drop_pack();
        Ok(())
    }
}
