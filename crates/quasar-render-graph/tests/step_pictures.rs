//! Pictures of what each step of a frame drew (`--include-ignored` on a
//! Vulkan device).
use quasar_frame::{
    Gpu, GraphicsResult, OffscreenTarget, StepPicture, TextureDesc, validation_scope,
};
use quasar_render_graph::passes::*;
use quasar_render_graph::*;
use vulkanic_gal::*;

const SIZE: (u32, u32) = (10, 6);

fn color(r: f64, g: f64, b: f64) -> Color {
    Color { r, g, b, a: 0.0 }
}

fn view(gpu: &Gpu, format: TextureFormat, usage: TextureUsages) -> TextureView {
    let mut desc = TextureDesc::new("test", format, SIZE);
    desc.usage = usage | TextureUsages::RENDER_ATTACHMENT;
    desc.create(&gpu.device)
        .unwrap()
        .create_view(&Default::default())
}

/// Draws in every way that a feature can.
struct World {
    linear: TextureView,
    srgb: TextureView,
    ids: TextureView,
    depth: TextureView,
    stencil: TextureView,
    hidden: TextureView,
    effects: GamePasses,
}

impl World {
    fn new(gpu: &Gpu) -> Self {
        let read = TextureUsages::TEXTURE_BINDING;
        let blue = "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
                return vec4(uv * 2.0 - 1.0, 0.0, 1.0);
            }
            @fragment fn fs() -> @location(0) vec4<f32> { return vec4(0.0, 0.0, 1.0, 1.0); }";
        let pass = |name: &str| GamePass::new(name, PassShader::wgsl(blue, "fs"));
        let effects = GamePassesDesc {
            name: "effects".into(),
            targets: vec![PassTarget::new("glow", TextureFormat::Rgba8Unorm).ping_pong()],
            externals: vec![PassExternal::new("out", TextureFormat::Rgba16Float)],
            passes: vec![
                {
                    let mut glow = pass("glow").output("glow");
                    glow.step.flips = vec!["glow".into()];
                    glow
                },
                pass("fog").output("out"),
            ],
            ..Default::default()
        };
        Self {
            linear: view(gpu, TextureFormat::Rgba16Float, read),
            srgb: view(gpu, TextureFormat::Bgra8UnormSrgb, read),
            ids: view(gpu, TextureFormat::R16Uint, read),
            depth: view(gpu, TextureFormat::Depth32Float, read),
            stencil: view(gpu, TextureFormat::Depth24PlusStencil8, read),
            hidden: view(gpu, TextureFormat::Rgba8Unorm, TextureUsages::empty()),
            effects: GamePasses::new(gpu, effects).unwrap(),
        }
    }
}

impl RenderFeature for World {
    fn name(&self) -> &str {
        "world"
    }
    fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
        let half = Some(color(0.5, 2.0, -1.0));
        let colors = [(&self.linear, half), (&self.srgb, half)];
        let pass = frame.clear_into(&colors, Some((&self.depth, Some(0.25))));
        pass.set_viewport(0.0, 0.0, 5.0, 6.0, 0.0, 1.0);
        frame.end_step("solid: far away");
        frame.clear_into(&[(&self.ids, Some(color(300.0, 0.0, 0.0)))], None);
        frame.clear_into(&[], Some((&self.stencil, Some(0.5))));
        frame.end_step("ids");
        // Nothing tells what this draws to, unless the feature does.
        frame.encoder().insert_debug_marker("of its own");
        frame.end_step("silent");
        frame.steps.draws_to(&[&self.hidden], None);
        frame.end_step("hidden");
        let (gpu, steps) = (frame.gpu, frame.steps);
        let views = [("out", &self.linear)];
        self.effects
            .record_steps(gpu, frame.encoder(), SIZE, &views, &[], steps)?;
        Ok(FeatureStats::default())
    }
}

/// Clears the frame's target in a command buffer of its own.
fn sky(ctx: &FeatureContext<'_>) -> GraphicsResult<Vec<CommandBuffer>> {
    let mut encoder = ctx.gpu.encoder("sky");
    encoder.begin_render_pass(&RenderPassDescriptor {
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &ctx.target.color,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Clear(color(0.0, 1.0, 0.0)),
                store: StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    Ok(vec![encoder.finish()])
}

fn first(picture: &StepPicture) -> [u8; 4] {
    let image = picture.image.as_ref().unwrap();
    assert_eq!((image.width, image.height), SIZE);
    let first = image.pixel(0, 0).unwrap();
    assert!(image.rgba.as_chunks::<4>().0.iter().all(|p| *p == first));
    first
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn every_step_has_pictures_of_what_it_drew() {
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
    let mut composer = Composer::new();
    composer
        .add(0, World::new(&gpu))
        .add(1, RawPass::new("sky", sky));
    let mut draw = || {
        let snapshot = RenderSnapshot::new(0);
        let frame = || composer.render_offscreen(&gpu, &target, &snapshot);
        let rgba = validation_scope(&gpu, frame).unwrap().unwrap().rgba;
        assert_eq!(rgba[..4], [0, 255, 0, 0]);
        composer.last_report().gpu_steps.clone()
    };
    let pictures = gpu.picture_steps("");
    assert!(pictures.get().is_none());
    assert_eq!(draw(), None, "it isn't timed");
    let taken = pictures.get().expect("the frame is done");
    let names: Vec<_> = taken.iter().map(StepPicture::file_name).collect();
    assert_eq!(
        names,
        [
            "000-solid-far-away-c0",
            "000-solid-far-away-c1",
            "000-solid-far-away-depth",
            "001-ids-c0",
            "001-ids-depth",
            "003-hidden-c0",
            "004-effects-glow-c0",
            "005-effects-fog-c0",
            "006-sky-c0",
            "006-sky-depth",
        ]
    );
    // Clamped, opaque, and as the texture stores it: sRGB stays encoded.
    assert_eq!(first(&taken[0]), [128, 255, 0, 255]);
    assert_eq!(first(&taken[1]), [188, 255, 0, 255]);
    assert_eq!(first(&taken[2]), [64, 64, 64, 255]);
    // 300 is 44 past a full round.
    assert_eq!(first(&taken[3]), [44, 0, 0, 255]);
    assert_eq!(first(&taken[4])[3], 255);
    let hidden = taken[5].image.as_ref().unwrap_err();
    assert!(hidden.0.contains("TEXTURE_BINDING"), "{hidden:?}");
    // The side that was drawn, although the step flips them.
    assert_eq!(first(&taken[6]), [0, 0, 255, 255]);
    assert_eq!(first(&taken[7]), [0, 0, 255, 255]);
    assert_eq!(first(&taken[8]), [0, 255, 0, 255]);

    // Only one frame, and only what was asked for. A frame without it leaves
    // the request to the next one.
    let one = gpu.picture_steps("fog");
    let work = FrameRecorder::without_target(&gpu, &RenderSnapshot::new(0), |frame| {
        frame.encoder().insert_debug_marker("icons");
        frame.end_step("icons");
        Ok(())
    });
    gpu.queue.submit(work.unwrap().commands);
    gpu.wait().unwrap();
    assert!(one.get().is_none());
    // Times and pictures go together.
    gpu.set_gpu_timestamps(true);
    let times = draw();
    gpu.set_gpu_timestamps(false);
    if gpu.gpu_timestamps_supported() {
        assert!(times.unwrap().get().unwrap().len() >= 6);
    }
    let one = one.get().unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].name, "effects: fog");

    // Nobody waits for this one.
    drop(gpu.picture_steps(""));
    assert_eq!(draw(), None);
}
