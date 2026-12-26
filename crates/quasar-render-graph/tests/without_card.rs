//! Drawing code of a game, tested on a computer without a graphics card.
use quasar_frame::*;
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
