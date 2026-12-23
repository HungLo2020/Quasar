use quasar_frame::{Gpu, GraphicsResult, OffscreenTarget, RenderTarget};
use quasar_render_graph::*;
use vulkanic_gal::*;

/// The clear color, extracted per frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ClearColor([f64; 4]);

/// Clears the target to the snapshot's color.
struct Clear;

fn pass<'e>(
    encoder: &'e mut CommandEncoder,
    target: &RenderTarget,
    load: LoadOp<Color>,
) -> RenderPass<'e> {
    encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("test pass"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &target.color,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load,
                store: StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

impl RenderFeature for Clear {
    fn name(&self) -> &str {
        "clear"
    }
    fn prepare(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        let Some(ClearColor([r, g, b, a])) = ctx.snapshot.get::<ClearColor>().copied() else {
            return Ok(FeatureOutput::default());
        };
        let mut encoder = ctx.gpu.encoder("clear");
        drop(pass(
            &mut encoder,
            ctx.target,
            LoadOp::Clear(Color { r, g, b, a }),
        ));
        Ok(
            FeatureOutput::new(vec![encoder.finish()]).with_stats(FeatureStats {
                draws: 0,
                upload_bytes: 0,
            }),
        )
    }
}

const TRIANGLE: &str = r#"
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(p[i] * 0.5, 0.0, 1.0);
}
@fragment fn fs() -> @location(0) vec4<f32> { return vec4(1.0, 1.0, 0.0, 1.0); }
"#;

/// A raw wgpu pass drawing a yellow triangle over the middle.
fn triangle(gpu: &Gpu) -> impl RenderFeature + use<> {
    let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
        label: Some("triangle"),
        source: ShaderSource::Wgsl(TRIANGLE.into()),
    });
    let pipeline = gpu
        .device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("triangle"),
            layout: None,
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(TextureFormat::Rgba8Unorm.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
    RawPass::new("triangle", move |ctx: &FeatureContext<'_>| {
        let mut encoder = ctx.gpu.encoder("triangle");
        {
            let mut p = pass(&mut encoder, ctx.target, LoadOp::Load);
            p.set_pipeline(&pipeline);
            p.draw(0..3, 0..1);
        }
        Ok(vec![encoder.finish()])
    })
}

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    rgba[i..i + 4].try_into().unwrap()
}

#[test]
fn snapshots_hold_owned_and_borrowed_values() {
    let local = String::from("menu");
    let mut s = RenderSnapshot::new(3);
    s.insert(ClearColor([1.0, 0.0, 0.0, 1.0])).borrow(&local);
    assert_eq!(s.get::<String>().unwrap(), "menu");
    assert_eq!(s.len(), 2);
    assert!(!s.is_owned());
    assert!(
        s.into_owned().is_none(),
        "borrowed values cannot cross threads"
    );
    let mut owned = OwnedSnapshot::new(4);
    owned
        .insert(ClearColor([0.0; 4]))
        .insert(ClearColor([0.5; 4]));
    let view = owned.view();
    assert_eq!(view.len(), 1, "insert replaces");
    assert_eq!(view.get::<ClearColor>(), Some(&ClearColor([0.5; 4])));
    assert_eq!(view.frame, 4);
}

#[test]
fn features_run_in_order_then_insertion() {
    let mut c = Composer::new();
    c.add(10, RawPass::new("hud", |_: &FeatureContext<'_>| Ok(vec![])))
        .add(
            0,
            RawPass::new("world", |_: &FeatureContext<'_>| Ok(vec![])),
        )
        .add(
            10,
            RawPass::new("menu", |_: &FeatureContext<'_>| Ok(vec![])),
        )
        .add(5, Clear);
    assert_eq!(c.names(), ["world", "clear", "hud", "menu"]);
    assert!(c.set_order("world", 20));
    assert_eq!(c.names(), ["clear", "hud", "menu", "world"]);
    assert!(c.feature_mut::<Clear>().is_some());
    assert!(!c.set_enabled("missing", false));
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn order_decides_what_is_on_top() {
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, 64, 64).unwrap();
    let mut snapshot = RenderSnapshot::new(0);
    snapshot.insert(ClearColor([0.0, 0.0, 1.0, 1.0]));

    let mut c = Composer::new();
    c.add(0, Clear).add(1, triangle(&gpu));
    let rgba = c.render_offscreen(&gpu, &target, &snapshot).unwrap().rgba;
    assert_eq!(
        pixel(&rgba, 64, 32, 32),
        [255, 255, 0, 255],
        "triangle over the clear"
    );
    assert_eq!(pixel(&rgba, 64, 2, 2), [0, 0, 255, 255]);
    let report = c.last_report();
    assert_eq!(report.features.len(), 2);
    assert_eq!(report.features[0].name, "clear");
    assert_eq!(report.features[1].command_buffers, 1);

    // Clearing last hides the triangle.
    c.set_order("clear", 2);
    let rgba = c.render_offscreen(&gpu, &target, &snapshot).unwrap().rgba;
    assert_eq!(pixel(&rgba, 64, 32, 32), [0, 0, 255, 255]);
    // A disabled feature is skipped.
    c.set_enabled("clear", false);
    let rgba = c.render_offscreen(&gpu, &target, &snapshot).unwrap().rgba;
    assert_eq!(pixel(&rgba, 64, 32, 32), [255, 255, 0, 255]);
    assert_eq!(c.frames(), 3);
    c.release(&gpu).unwrap();
    target.release(&gpu).unwrap();
}

fn frames() -> Vec<ClearColor> {
    (0..6)
        .map(|i| ClearColor([i as f64 / 6.0, 0.25, 1.0 - i as f64 / 6.0, 1.0]))
        .collect()
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_submit_thread_draws_the_same_frames() {
    let size = (48, 32);
    // Inline.
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, size.0, size.1).unwrap();
    let mut c = Composer::new();
    c.add(0, Clear).add(1, triangle(&gpu));
    let inline: Vec<Vec<u8>> = frames()
        .into_iter()
        .enumerate()
        .map(|(i, color)| {
            let mut s = RenderSnapshot::new(i as u64);
            s.insert(color);
            c.render_offscreen(&gpu, &target, &s).unwrap().rgba
        })
        .collect();
    c.release(&gpu).unwrap();
    target.release(&gpu).unwrap();

    // Threaded: the composer, GPU and target move to the submit thread.
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, size.0, size.1).unwrap();
    let mut thread = SubmitThread::spawn(gpu, Output::Offscreen(target), |gpu| {
        let mut c = Composer::new();
        c.add(0, Clear).add(1, triangle(gpu));
        Ok(c)
    })
    .unwrap();
    let mut threaded = Vec::new();
    for (i, color) in frames().into_iter().enumerate() {
        let mut s = OwnedSnapshot::new(i as u64);
        s.insert(color);
        thread.submit(s, true).unwrap();
        while let Some(r) = thread.try_result() {
            threaded.push(r.unwrap());
        }
    }
    let (gpu, output, rest) = thread.finish().unwrap();
    threaded.extend(rest);
    assert_eq!(threaded.len(), 6);
    for (i, r) in threaded.iter().enumerate() {
        assert_eq!(r.frame, i as u64);
        assert_eq!(r.rgba.as_ref().unwrap(), &inline[i], "frame {i}");
        assert!(r.report.cpu_frame_nanos > 0, "frame time is measured");
        assert_eq!(r.compose.features.len(), 2);
    }
    if let Output::Offscreen(t) = output {
        t.release(&gpu).unwrap();
    }
}

fn target_thread(build: impl FnOnce(&Gpu) -> Composer + Send + 'static) -> SubmitThread {
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, 8, 8).unwrap();
    SubmitThread::spawn(gpu, Output::Offscreen(target), |gpu| Ok(build(gpu))).unwrap()
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_submit_thread_goes_on_when_nobody_collects_its_frames() {
    let mut thread = target_thread(|_| Composer::new());
    for frame in 0..12 {
        thread.submit(OwnedSnapshot::new(frame), false).unwrap();
    }
    assert_eq!(thread.pending(), 12);
    // Dropping it with frames left ends too.
    drop(thread);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_submit_thread_that_stopped_says_so_once() {
    let mut thread = target_thread(|_| {
        let mut composer = Composer::new();
        composer.add(
            0,
            RawPass::new("broken", |_: &FeatureContext<'_>| {
                panic!("a broken feature")
            }),
        );
        composer
    });
    thread.submit(OwnedSnapshot::new(0), false).unwrap();
    let first = loop {
        match thread.try_result() {
            Some(result) => break result,
            None => std::thread::yield_now(),
        }
    };
    assert!(first.is_err());
    assert!(thread.try_result().is_none());
    assert_eq!(thread.pending(), 0);
}
