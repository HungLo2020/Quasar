//! Drawing code of a game, tested on a computer without a graphics card.
use quasar_frame::*;
use quasar_render_graph::passes::*;
use quasar_render_graph::*;
use vulkanic_gal::*;

/// Fills a texture of its own, and draws from it.
struct Fog {
    pipeline: RenderPipeline,
    volume: Texture,
}

impl RenderFeature for Fog {
    fn name(&self) -> &str {
        "fog"
    }
    fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
        let mut uploads = StagingBatch::new(frame.gpu);
        let side = TextureRegion::part((3, 0), (1, 16));
        uploads.write_texture(&self.volume, &side, &[1; 16])?;
        uploads.encode(frame.encoder());
        frame.end_step("fog: uploads");
        let pass = frame.pass()?.expect("a picture");
        pass.set_pipeline(&self.pipeline);
        pass.draw(0..3, 0..1);
        frame.end_step(format_args!("fog: {}", "sky"));
        Ok(FeatureStats {
            draws: 1,
            ..Default::default()
        })
    }
}

fn fog(gpu: &Gpu, format: TextureFormat) -> GraphicsResult<Fog> {
    let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
        label: None,
        source: ShaderSource::Wgsl(
            "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                return vec4(f32(i & 1), f32(i & 2), 0.0, 1.0);
            }
            @fragment fn fs() -> @location(0) vec4<f32> { return vec4(1.0); }"
                .into(),
        ),
    });
    let volume = TextureDesc::new("fog", TextureFormat::R8Unorm, (16, 16)).volume(16);
    let depth_stencil = Some(DepthStencilState {
        format: TextureFormat::Depth32Float,
        depth_write_enabled: Some(false),
        depth_compare: Some(CompareFunction::Always),
        stencil: Default::default(),
        bias: Default::default(),
    });
    Ok(Fog {
        volume: volume.create(&gpu.device)?,
        pipeline: gpu.create_render_pipeline(&RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: VertexState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        }),
    })
}

#[test]
fn frames_are_composed_and_reported_without_a_graphics_card() {
    let gpu = Gpu::without_card().unwrap();
    let target = OffscreenTarget::new(&gpu, 64, 32).unwrap();
    let mut c = Composer::new();
    c.add(0, fog(&gpu, target.target().format).unwrap());
    let snapshot = RenderSnapshot::new(0);
    for timed in [false, true] {
        gpu.set_gpu_timestamps(timed);
        let compose = || c.render_offscreen(&gpu, &target, &snapshot).unwrap();
        let picture = validation_scope(&gpu, compose).unwrap();
        assert_eq!(picture.rgba, vec![0; 64 * 32 * 4]);
        let features = &c.last_report().features;
        assert_eq!((features.len(), features[0].stats.draws), (1, 1));
        let steps = &c.last_report().gpu_steps;
        let steps = steps.as_ref().map(|times| times.get().unwrap());
        let names = steps.map(|steps| steps.iter().map(|s| s.name.as_str()).collect());
        let expected = timed.then(|| vec!["fog: uploads", "fog: sky"]);
        assert_eq!(names, expected);
    }
    c.release(&gpu).unwrap();
}

/// A feature that draws into its own texture, and over the picture if there is
/// one.
struct Icons(TextureView);

impl RenderFeature for Icons {
    fn name(&self) -> &str {
        "icons"
    }
    fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
        frame.clear_into(&[(&self.0, Some(Color::RED))], None);
        frame.pass_into(&[&self.0], None, (8, 8));
        frame.end_step("icons");
        let over = u64::from(frame.pass()?.is_some()) + u64::from(frame.color_pass()?.is_some());
        assert_eq!(frame.target()?.is_some(), over > 0);
        assert_eq!(frame.info().size() == (0, 0), over == 0);
        Ok(FeatureStats {
            draws: over,
            triangles: 0,
            upload_bytes: frame.frame,
        })
    }
}

#[test]
fn features_record_outside_a_frame_too() {
    let gpu = Gpu::without_card().unwrap();
    let target = OffscreenTarget::new(&gpu, 64, 32).unwrap();
    let usage = TextureUsages::RENDER_ATTACHMENT;
    let icons = TextureDesc::new("icons", TextureFormat::Rgba8Unorm, (8, 8)).also(usage);
    let icons = icons.create(&gpu.device).unwrap();
    let mut c = Composer::new();
    c.add(0, Icons(icons.create_view(&Default::default())));
    c.add(1, fog(&gpu, target.target().format).unwrap());
    let snapshot = RenderSnapshot::new(0);
    c.render_offscreen(&gpu, &target, &snapshot).unwrap();
    let before = c.last_report().clone();
    assert_eq!(before.features[0].stats.draws, 2);

    for timed in [false, true] {
        gpu.set_gpu_timestamps(timed);
        let mut stats = FeatureStats::default();
        let record = || {
            FrameRecorder::without_target(&gpu, &snapshot, |frame| {
                frame.frame = 7;
                stats = c.feature_mut::<Icons>().unwrap().record(frame)?;
                Ok(())
            })
        };
        let work = validation_scope(&gpu, record).unwrap().unwrap();
        assert_eq!((stats.draws, stats.upload_bytes), (0, 7));
        // While it is timed, one buffer begins the time and one reads it.
        assert_eq!(work.commands.len(), if timed { 3 } else { 1 });
        gpu.queue.submit(work.commands);
        gpu.wait().unwrap();
        let steps = work.gpu_steps.map(|times| times.get().unwrap().to_vec());
        let names = steps.map(|steps| steps.into_iter().map(|s| s.name).collect::<Vec<_>>());
        assert_eq!(names, timed.then(|| vec!["icons".to_owned()]));
    }
    assert_eq!((c.frames(), c.last_report()), (1, &before));

    // A feature with `prepare` finds no target, and an error comes back.
    struct Prepares;
    impl RenderFeature for Prepares {
        fn name(&self) -> &str {
            "prepares"
        }
        fn prepare(&mut self, _: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
            unreachable!("there is no target")
        }
    }
    gpu.set_gpu_timestamps(false);
    let nothing = |frame: &mut FrameRecorder<'_>| Prepares.record(frame).map(drop);
    let nothing = FrameRecorder::without_target(&gpu, &snapshot, nothing).unwrap();
    assert!(nothing.commands.is_empty());
    let failed = |_: &mut FrameRecorder<'_>| Err(error("no icons"));
    assert!(FrameRecorder::without_target(&gpu, &snapshot, failed).is_err());
}

/// Mistakes are found all the same.
#[test]
fn a_pipeline_for_another_format_is_an_error() {
    let gpu = Gpu::without_card().unwrap();
    let target = OffscreenTarget::new(&gpu, 8, 8).unwrap();
    let mut c = Composer::new();
    c.add(0, fog(&gpu, TextureFormat::Rgba16Float).unwrap());
    let snapshot = RenderSnapshot::new(0);
    let compose = || c.render_offscreen(&gpu, &target, &snapshot).map(|_| ());
    let result = validation_scope(&gpu, compose);
    assert!(result.and_then(|result| result).is_err());
}

#[test]
fn many_tests_can_have_one_at_once() {
    std::thread::scope(|threads| {
        for i in 0..32u8 {
            threads.spawn(move || {
                let gpu = Gpu::without_card().unwrap();
                let texels = [i; 4 * 4 * 4];
                let desc = TextureDesc::new("own", TextureFormat::Rgba8Unorm, (4, 4));
                let [a, b] = [0, 1].map(|_| desc.filled(&gpu, &texels).unwrap());
                assert_ne!(a, b);
                assert_eq!(a.size(), b.size());
            });
        }
    });
}

#[test]
fn it_has_the_features_that_a_game_asks_for() {
    let format = TextureFormat::Rg11b10Ufloat;
    let drawn = |features| {
        let options = GpuOptions {
            features,
            ..GpuOptions::default()
        };
        let gpu = Gpu::without_card_with(&options).unwrap();
        let usage = TextureUsages::RENDER_ATTACHMENT;
        let desc = TextureDesc::new("hdr", format, (8, 8)).also(usage);
        let made = validation_scope(&gpu, || desc.create(&gpu.device).unwrap()).is_ok();
        let allowed = gpu.format_features(format).allowed_usages;
        assert_eq!(made, allowed.contains(usage), "{features:?}");
        made
    };
    let own = Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
    assert!(!drawn(Features::empty()));
    assert!(!drawn(own), "the adapter allows no texture at all");
    assert!(drawn(Features::RG11B10UFLOAT_RENDERABLE | own));
}

const DEPTH: TextureFormat = TextureFormat::Depth32Float;
const RGBA: TextureFormat = TextureFormat::Rgba8Unorm;

fn depth_pass() -> GamePass {
    GamePass::new(
        "depth",
        PassShader::wgsl(
            "@fragment fn fs() -> @builtin(frag_depth) f32 { return 0.25; }",
            "fs",
        ),
    )
    .depth("land", CompareFunction::Less)
}

fn depth_desc(pass: GamePass) -> GamePassesDesc {
    GamePassesDesc {
        externals: vec![
            PassExternal::new("land", DEPTH),
            PassExternal::new("other", DEPTH),
            PassExternal::new("color", RGBA),
        ],
        passes: vec![pass],
        ..Default::default()
    }
}

/// Description errors do not need the GPU pixel test to catch them.
#[test]
fn depth_pass_descriptions_are_checked_without_a_graphics_card() {
    let gpu = Gpu::without_card().unwrap();
    let pass = depth_pass();
    GamePasses::new(&gpu, depth_desc(pass.clone())).unwrap();
    let rejects = |pass, expected: &str| {
        let message = match GamePasses::new(&gpu, depth_desc(pass)) {
            Ok(_) => panic!("accepted: {expected}"),
            Err(e) => e.to_string(),
        };
        assert!(message.contains(expected), "{message}");
    };
    rejects(
        pass.clone().depth("color", CompareFunction::Less),
        "no depth format",
    );
    rejects(
        pass.clone().depth("missing", CompareFunction::Less),
        "is named `missing`",
    );
    rejects(
        pass.clone().within(PassFormats {
            colors: vec![],
            depth: Some(TextureFormat::Depth24PlusStencil8),
            samples: 1,
        }),
        "have the depth that it writes",
    );
    rejects(
        GamePass::step("clear").depth("land", CompareFunction::Less),
        "without a program",
    );
    let reads = GamePass::new(
        "feedback",
        PassShader::wgsl(
            "@group(0) @binding(0) var d: texture_depth_2d;
            @fragment fn fs() -> @builtin(frag_depth) f32 {
                return textureLoad(d, vec2<i32>(0, 0), 0);
            }",
            "fs",
        ),
    )
    .texture(0, 0, "land", PassSampler::NEAREST)
    .depth("land", CompareFunction::Less);
    rejects(reads, "reads the depth it writes");
}

/// A live graph must continue to address a depth external by name when a
/// replacement changes the external order, and retain the old graph if the
/// replacement is rejected.
#[test]
fn depth_externals_are_kept_by_name_when_passes_change() {
    let gpu = Gpu::without_card().unwrap();
    let size = (16, 8);
    let texture = texture_2d(
        &gpu.device,
        "land",
        size.0,
        size.1,
        DEPTH,
        TextureUsages::RENDER_ATTACHMENT,
    )
    .unwrap();
    let view = texture.create_view(&Default::default());
    let mut desc = depth_desc(depth_pass());
    let mut passes = GamePasses::new(&gpu, desc.clone()).unwrap();
    let run = |passes: &mut GamePasses, name: &str| {
        let commands = passes.run(&gpu, size, &[(name, &view)]).unwrap();
        gpu.queue.submit([commands]);
        gpu.wait().unwrap();
        assert_eq!(passes.render_passes(), 1);
    };
    let missing = |passes: &mut GamePasses| {
        let message = match passes.run(&gpu, size, &[("other", &view)]) {
            Ok(_) => panic!("the depth external was not required"),
            Err(e) => e.to_string(),
        };
        assert!(
            message.contains("external `land` was not given"),
            "{message}"
        );
    };
    missing(&mut passes);
    run(&mut passes, "land");
    desc.externals.swap(0, 1);
    passes.set_passes(&gpu, desc.clone(), None).unwrap();
    missing(&mut passes);
    run(&mut passes, "land");

    let mut bad = desc.clone();
    bad.passes[0] = depth_pass().depth("color", CompareFunction::Less);
    assert!(passes.set_passes(&gpu, bad, None).is_err());
    run(&mut passes, "land");

    desc.passes[0] = depth_pass().depth("other", CompareFunction::Always);
    passes.set_passes(&gpu, desc, None).unwrap();
    run(&mut passes, "other");
}
