//! The part `shader pack`: draws the scene through a [`ShaderPack`].
use super::pictures::Problems;
use super::{ShadowMap, StandardPart, Step, StepContext};
use quasar_assets::{AssetFiles, AssetPath, Seen};
use quasar_components::{InLevel, PackValue, ShaderPack, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, TargetInfo, error};
use quasar_math::Mat4;
use quasar_render_3d::Light;
use quasar_render_graph::RenderSnapshot;
use quasar_render_graph::pipeline::{
    DataPipeline, ImageData, OptionValue, PackFiles, PipelineDesc,
};
use quasar_render_graph::runtime::Extracted;
use quasar_runtime::Clock;
use std::time::{Duration, Instant};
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

/// Whether the scene is drawn through a pack.
pub(super) fn is_drawn(snapshot: &RenderSnapshot<'_>) -> bool {
    snapshot.get::<PackFrame>().is_some()
}

struct Loaded {
    /// The pack's settings it has.
    set: ShaderPack,
    pipeline: DataPipeline,
}

/// Draws through the pack of a [`PackFrame`].
pub(super) struct Pack {
    files: AssetFiles,
    file: String,
    /// The files that it was read from.
    seen: Option<Seen>,
    looked: Instant,
    loaded: Option<Loaded>,
    /// What it could not draw with. It tries again when that changes.
    failed: Option<ShaderPack>,
    shadow: Option<ShadowMap>,
    normals: Option<TextureView>,
    problems: Problems,
}

/// The files of a pack, relative to the one that describes it.
struct PackIn<'a>(&'a AssetFiles, AssetPath);

impl PackIn<'_> {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        let path = self.1.resolve_relative(path);
        path.and_then(|path| self.0.read(path.as_str()))
            .map_err(|e| e.message().to_owned())
    }
}

impl PackFiles for PackIn<'_> {
    fn shader(&self, path: &str) -> GraphicsResult<String> {
        self.read(path)
            .and_then(|text| String::from_utf8(text).map_err(|e| e.to_string()))
            .map_err(|e| error(format!("read shader {path}: {e}")))
    }
    fn image(&self, path: &str) -> GraphicsResult<ImageData> {
        self.read(path)
            .and_then(|file| ImageData::decode(&file))
            .map_err(|e| error(format!("{path}: {e}")))
    }
}

impl Loaded {
    fn new(gpu: &Gpu, files: &AssetFiles, file: &str) -> GraphicsResult<Self> {
        let wrong = |e: quasar_assets::AssetError| error(e.message());
        let desc = PipelineDesc::from_json(&files.read_text(file).map_err(wrong)?)?;
        let pack = PackIn(files, AssetPath::parse(file).map_err(wrong)?);
        Ok(Self {
            set: ShaderPack::new(file),
            pipeline: DataPipeline::with_files(gpu, desc, &pack)?,
        })
    }

    /// Takes on the settings of `pack` that it has. Returns what is wrong with
    /// the others.
    fn set(&mut self, gpu: &Gpu, files: &AssetFiles, pack: &ShaderPack) -> Vec<String> {
        let mut wrong = Vec::new();
        let mut check = |result: GraphicsResult<()>| {
            wrong.extend(result.err().map(|e| e.to_string()));
        };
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
            check(Self::new(gpu, files, &pack.file).map(|new| *self = new));
        }
        for (name, values) in &pack.buffers {
            let buffers = &self.pipeline.desc().buffers;
            if !(buffers.iter()).any(|b| b.name == *name && b.values == *values) {
                check(self.pipeline.set_buffer(gpu, name, values));
            }
        }
        for (name, value) in &pack.options {
            let value = match *value {
                PackValue::Switch(on) => OptionValue::Bool(on),
                PackValue::Number(n) => OptionValue::Number(n),
            };
            check(self.pipeline.set_option(name, value));
        }
        self.set = pack.clone();
        wrong
    }
}

impl Pack {
    pub fn new(files: AssetFiles) -> Self {
        Self {
            files,
            file: String::new(),
            seen: None,
            looked: Instant::now(),
            loaded: None,
            failed: None,
            shadow: None,
            normals: None,
            problems: Problems::default(),
        }
    }

    /// Makes `loaded` what `pack` asks for, or `None` if it can't be.
    fn update(&mut self, gpu: &Gpu, pack: &ShaderPack) {
        let other = self.file != pack.file || self.failed.as_ref().is_some_and(|p| p != pack);
        if other || self.looked.elapsed() > LOOK {
            self.looked = Instant::now();
            let current = |seen: &Seen| seen.is_current(&self.files);
            if other || !self.seen.as_ref().is_some_and(current) {
                self.file = pack.file.clone();
                self.problems.clear();
                self.failed = None;
                let read = |files: &_| Loaded::new(gpu, files, &pack.file);
                let (loaded, seen) = self.files.watch(read);
                self.seen = Some(seen);
                self.loaded = match loaded {
                    Ok(loaded) => Some(loaded),
                    Err(e) => {
                        self.fail(pack, &e);
                        None
                    }
                };
            }
        }
        if let Some(loaded) = &mut self.loaded
            && loaded.set != *pack
        {
            let wrong = loaded.set(gpu, &self.files, pack).into_iter();
            let wrong: Vec<_> = wrong
                .map(|e| format!("shader pack {}: {e}", pack.file))
                .collect();
            self.problems.retain(|p| wrong.iter().any(|w| w == p));
            wrong.into_iter().for_each(|w| self.problems.add(w));
        }
    }

    /// Goes on without the pack.
    fn fail(&mut self, pack: &ShaderPack, why: &dyn std::fmt::Display) {
        self.loaded = None;
        self.failed = Some(pack.clone());
        self.problems.clear();
        self.problems
            .add(format!("shader pack {}: {why}", pack.file));
    }

    fn drop_pack(&mut self) {
        self.file.clear();
        self.loaded = None;
        self.failed = None;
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

    fn scene_target(
        &mut self,
        gpu: &Gpu,
        snapshot: &RenderSnapshot<'_>,
        output: &TargetInfo,
    ) -> GraphicsResult<Option<RenderTarget>> {
        self.shadow = None;
        self.normals = None;
        let Some(frame) = snapshot.get::<PackFrame>() else {
            self.drop_pack();
            return Ok(None);
        };
        self.update(gpu, &frame.pack);
        let Some(loaded) = &mut self.loaded else {
            return Ok(None);
        };
        let (width, height) = output.size();
        let pipeline = &mut loaded.pipeline;
        let target = pipeline
            .prepare(gpu, output)
            .and_then(|()| pipeline.scene_target(gpu, width, height, output.format));
        match target {
            Ok(target) => Ok(Some(target)),
            Err(e) => {
                self.fail(&frame.pack, &e);
                Ok(None)
            }
        }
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
                    depth: map.view.into(),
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
