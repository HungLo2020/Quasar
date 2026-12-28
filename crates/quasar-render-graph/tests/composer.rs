use quasar_frame::{Gpu, GraphicsResult, OffscreenTarget, Presentation, RenderTarget};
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
                triangles: 0,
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

fn triangle_pipeline(gpu: &Gpu) -> RenderPipeline {
    let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
        label: Some("triangle"),
        source: ShaderSource::Wgsl(TRIANGLE.into()),
    });
    gpu.device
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
        })
}

/// A raw wgpu pass drawing a yellow triangle over the middle.
fn triangle(gpu: &Gpu) -> impl RenderFeature + use<> {
    let pipeline = triangle_pipeline(gpu);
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

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn an_offscreen_output_follows_the_window() {
    /// Clears to the size it was told, and notes the one it draws into.
    #[derive(Default)]
    struct Told((u32, u32));
    impl RenderFeature for Told {
        fn name(&self) -> &str {
            "told"
        }
        fn resize(&mut self, _: &Gpu, width: u32, height: u32) -> GraphicsResult<()> {
            self.0 = (width, height);
            Ok(())
        }
        fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
            let target = frame.target()?.expect("offscreen");
            assert_eq!(target.format, TextureFormat::Bgra8Unorm);
            assert!(self.0 == (0, 0) || self.0 == target.size());
            let red = Color {
                r: 1.0,
                ..Color::BLACK
            };
            frame.clear_into(&[(&target.color, Some(red))], None);
            Ok(FeatureStats::default())
        }
    }
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::with_format(&gpu, 8, 8, TextureFormat::Bgra8Unorm).unwrap();
    let mut thread = SubmitThread::spawn(gpu, Output::Offscreen(target), |_| {
        let mut composer = Composer::new();
        composer.add(0, Told::default());
        Ok(composer)
    })
    .unwrap();
    // A window that is minimized changes nothing.
    let sizes = [(8, 8), (20, 10), (0, 0), (20, 10), (6, 4)];
    let pixels = [64, 200, 200, 200, 24];
    let limit = Presentation {
        unfinished: Some(1),
        ..Presentation::default()
    };
    thread.set_presentation(limit).unwrap();
    assert!(thread.surface().is_none());
    for (frame, (width, height)) in sizes.into_iter().enumerate() {
        thread.resize(width, height).unwrap();
        thread
            .submit(OwnedSnapshot::new(frame as u64), true)
            .unwrap();
        // One frame may be left, so the others are there.
        let mut left = thread.pending();
        while let Some(result) = thread.try_result() {
            left -= 1;
            let result = result.unwrap();
            let rgba = result.rgba.unwrap();
            assert_eq!(rgba.len(), pixels[result.frame as usize] * 4);
            assert_eq!(rgba[..4], [255, 0, 0, 255], "red comes first");
        }
        assert!(left <= 1, "{left} frames left");
    }
    let (_, output, rest) = thread.finish().unwrap();
    assert!(rest.len() <= 1);
    assert!(matches!(output, Output::Offscreen(target) if target.size() == (6, 4)));

    let gpu = Gpu::headless().unwrap();
    assert!(OffscreenTarget::with_format(&gpu, 8, 8, TextureFormat::R8Unorm).is_err());
}

/// Draws the triangle in a pass that it shares with its neighbours, and may
/// use an encoder first.
struct Shared {
    name: &'static str,
    pipeline: RenderPipeline,
    scissor: Option<[u32; 4]>,
    uploads: bool,
}

impl RenderFeature for Shared {
    fn name(&self) -> &str {
        self.name
    }
    fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
        if self.uploads {
            frame.encoder().insert_debug_marker("uploads");
        }
        let Some(pass) = frame.color_pass()? else {
            return Ok(FeatureStats::default());
        };
        pass.set_pipeline(&self.pipeline);
        if let Some([x, y, width, height]) = self.scissor {
            pass.set_scissor_rect(x, y, width, height);
        }
        pass.draw(0..3, 0..1);
        Ok(FeatureStats {
            draws: 1,
            triangles: 0,
            upload_bytes: 0,
        })
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn neighbours_share_an_encoder_and_a_pass() {
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, 64, 64).unwrap();
    let mut snapshot = RenderSnapshot::new(0);
    snapshot.insert(ClearColor([0.0, 0.0, 1.0, 1.0]));
    let shared = |name, scissor, uploads| Shared {
        name,
        pipeline: triangle_pipeline(&gpu),
        scissor,
        uploads,
    };
    let mut c = Composer::new();
    c.add(0, shared("hidden", None, false))
        .add(1, Clear)
        .add(2, shared("corner", Some([0, 0, 1, 1]), false))
        .add(3, shared("whole", None, false))
        .add(4, shared("uploads", None, true));
    let commands = c.compose(&gpu, target.target(), &snapshot).unwrap();
    assert_eq!(commands.len(), 3, "hidden, the clear, and the rest");
    gpu.queue.submit(commands);
    let buffers = |c: &Composer| -> Vec<usize> {
        let features = &c.last_report().features;
        features.iter().map(|f| f.command_buffers).collect()
    };
    assert_eq!(buffers(&c), [0, 1, 0, 0, 0]);

    let picture = |c: &mut Composer| c.render_offscreen(&gpu, &target, &snapshot).unwrap().rgba;
    c.set_enabled("uploads", false);
    let rgba = picture(&mut c);
    let yellow = [255, 255, 0, 255];
    assert_eq!(pixel(&rgba, 64, 32, 32), yellow, "the scissor is reset");
    assert_eq!(pixel(&rgba, 64, 2, 2), [0, 0, 255, 255], "in order");
    // Each feature is a step of its own while they are timed.
    gpu.set_gpu_timestamps(true);
    assert_eq!(picture(&mut c), rgba);
    if let Some(times) = &c.last_report().gpu_steps {
        let steps = times.get().unwrap();
        let names: Vec<&str> = steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["hidden", "clear", "corner", "whole"]);
    }
    gpu.set_gpu_timestamps(false);
    // The clear on top hides what was recorded before it.
    c.set_order("clear", 9);
    let rgba = picture(&mut c);
    assert_eq!(pixel(&rgba, 64, 32, 32), [0, 0, 255, 255]);
    c.release(&gpu).unwrap();
    target.release(&gpu).unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn passes_into_textures_of_the_game_are_shared_until_another_is_named() {
    struct Into(TextureView, bool);
    impl RenderFeature for Into {
        fn name(&self) -> &str {
            "into"
        }
        fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
            let pass = frame.pass_into(&[&self.0], None, (8, 8));
            if self.1 {
                pass.set_viewport(0.0, 0.0, 16.0, 16.0, 0.0, 1.0);
            }
            Ok(FeatureStats::default())
        }
    }
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, 64, 64).unwrap();
    let usage = TextureUsages::RENDER_ATTACHMENT;
    let view = |size| {
        quasar_frame::texture_2d(
            &gpu.device,
            "own",
            size,
            size,
            TextureFormat::R8Unorm,
            usage,
        )
        .unwrap()
        .create_view(&Default::default())
    };
    let (small, large) = (view(8), view(16));
    let mut c = Composer::new();
    // The viewport of the last is too large for the small texture.
    c.add(0, Into(small.clone(), false))
        .add(1, Into(small, false))
        .add(2, Into(large, true));
    let snapshot = RenderSnapshot::new(0);
    let compose = || c.compose(&gpu, target.target(), &snapshot);
    let commands = quasar_frame::validation_scope(&gpu, compose);
    let commands = commands.unwrap().unwrap();
    assert_eq!(commands.len(), 1);
    gpu.queue.submit(commands);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_pass_that_clears_is_shared_with_the_neighbour_after_it() {
    /// Clears one picture and the depth, and draws over the left half.
    struct Left(RenderPipeline, [TextureView; 3]);
    /// Goes on with the pipeline of the pass that it shares.
    struct Right([TextureView; 3]);

    impl RenderFeature for Left {
        fn name(&self) -> &str {
            "left"
        }
        fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
            let [cleared, kept, depth] = &self.1;
            // The same textures, but nothing goes on in an earlier pass.
            frame.pass_into(&[cleared, kept], Some(depth), (8, 8));
            let colors = [(cleared, Some(Color::BLUE)), (kept, None)];
            let pass = frame.clear_into(&colors, Some((depth, Some(0.5))));
            pass.set_pipeline(&self.0);
            pass.set_scissor_rect(0, 0, 4, 4);
            // The first is behind the cleared depth.
            pass.draw(0..3, 1..2);
            pass.set_scissor_rect(0, 4, 4, 4);
            pass.draw(0..3, 0..1);
            Ok(FeatureStats::default())
        }
    }
    impl RenderFeature for Right {
        fn name(&self) -> &str {
            "right"
        }
        fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
            let [cleared, kept, depth] = &self.0;
            let pass = frame.pass_into(&[cleared, kept], Some(depth), (8, 8));
            pass.set_scissor_rect(4, 4, 4, 4);
            pass.draw(0..3, 0..1);
            Ok(FeatureStats::default())
        }
    }

    let gpu = Gpu::headless().unwrap();
    let texture = |format, usage| {
        let usage = usage | TextureUsages::RENDER_ATTACHMENT;
        quasar_frame::texture_2d(&gpu.device, "own", 8, 8, format, usage).unwrap()
    };
    let color = TextureFormat::Rgba8Unorm;
    let copied = TextureUsages::COPY_SRC | TextureUsages::COPY_DST;
    let (cleared, kept) = (texture(color, copied), texture(color, copied));
    let depth = texture(TextureFormat::Depth32Float, TextureUsages::empty());
    let gray = [9; 8 * 8 * 4];
    for texture in [&cleared, &kept] {
        gpu.queue.write_texture(
            texture.as_image_copy(),
            &gray,
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(32),
                rows_per_image: None,
            },
            texture.size(),
        );
    }
    let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
        label: None,
        source: ShaderSource::Wgsl(
            "@vertex fn vs(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32)
                -> @builtin(position) vec4<f32> {
                let at = vec2(f32((i << 1) & 2), f32(i & 2));
                return vec4(at * 2.0 - 1.0, select(0.25, 0.75, n == 1), 1.0);
            }
            struct Out { @location(0) a: vec4<f32>, @location(1) b: vec4<f32> }
            @fragment fn fs() -> Out { return Out(vec4(1.0), vec4(1.0)); }"
                .into(),
        ),
    });
    let pipeline = gpu.create_render_pipeline(&RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: VertexState {
            module: &module,
            entry_point: None,
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(DepthStencilState {
            format: TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module: &module,
            entry_point: None,
            compilation_options: Default::default(),
            targets: &[Some(color.into()), Some(color.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    let views = || [&cleared, &kept, &depth].map(|t| t.create_view(&Default::default()));
    let views = views();
    let target = OffscreenTarget::new(&gpu, 8, 8).unwrap();
    let mut c = Composer::new();
    c.add(0, Left(pipeline, views.clone())).add(1, Right(views));
    let snapshot = RenderSnapshot::new(0);
    // Drawing without a pipeline is an error, so the two share the pass.
    let compose = || {
        let commands = c.compose(&gpu, target.target(), &snapshot).unwrap();
        gpu.queue.submit(commands);
    };
    quasar_frame::validation_scope(&gpu, compose).unwrap();

    let white = [255; 4];
    for (texture, untouched) in [(&cleared, [0, 0, 255, 255]), (&kept, [9; 4])] {
        let rgba = quasar_frame::read_rgba(&gpu, texture).unwrap();
        let pixels = [(1, 1), (6, 1), (1, 6), (6, 6)].map(|(x, y)| pixel(&rgba, 8, x, y));
        assert_eq!(pixels, [untouched, untouched, white, white]);
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_mask_in_the_stencil_counts_in_the_passes_after_it() {
    /// Draws a mask over half of the picture, or white where there is none.
    struct Masked {
        /// With where it starts.
        mask: Option<(RenderPipeline, u32)>,
        draw: RenderPipeline,
        color: TextureView,
        depth: TextureView,
        separate: bool,
    }
    impl RenderFeature for Masked {
        fn name(&self) -> &str {
            "masked"
        }
        fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
            let size = (8, 8);
            if let Some((mask, x)) = &self.mask {
                let clear = Some((&self.depth, Some(1.0)));
                let pass = frame.clear_into(&[(&self.color, Some(Color::BLUE))], clear);
                pass.set_pipeline(mask);
                pass.set_stencil_reference(1);
                pass.set_scissor_rect(*x, 0, 4, 8);
                pass.draw(0..3, 0..1);
            } else {
                if self.separate {
                    frame.encoder();
                }
                let pass = frame.pass_into(&[&self.color], Some(&self.depth), size);
                pass.set_pipeline(&self.draw);
                pass.set_stencil_reference(1);
                pass.draw(0..3, 0..1);
            }
            Ok(FeatureStats::default())
        }
    }

    let gpu = Gpu::headless().unwrap();
    let texture = |format, usage| {
        let usage = usage | TextureUsages::RENDER_ATTACHMENT;
        quasar_frame::texture_2d(&gpu.device, "own", 8, 8, format, usage).unwrap()
    };
    let picture = texture(TextureFormat::Rgba8Unorm, TextureUsages::COPY_SRC);
    let depth = texture(TextureFormat::Depth24PlusStencil8, TextureUsages::empty());
    let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
        label: None,
        source: ShaderSource::Wgsl(
            "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                let at = vec2(f32((i << 1) & 2), f32(i & 2));
                return vec4(at * 2.0 - 1.0, 0.5, 1.0);
            }
            @fragment fn fs() -> @location(0) vec4<f32> { return vec4(1.0); }"
                .into(),
        ),
    });
    let pipeline = |compare, pass_op, write_mask| {
        let face = StencilFaceState {
            compare,
            pass_op,
            ..Default::default()
        };
        gpu.create_render_pipeline(&RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: VertexState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth24PlusStencil8,
                depth_write_enabled: Some(false),
                depth_compare: Some(CompareFunction::Always),
                stencil: StencilState {
                    front: face,
                    back: face,
                    read_mask: 0xff,
                    write_mask: 0xff,
                },
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let mask = pipeline(
        CompareFunction::Always,
        StencilOperation::Replace,
        ColorWrites::empty(),
    );
    let draw = pipeline(
        CompareFunction::NotEqual,
        StencilOperation::Keep,
        ColorWrites::ALL,
    );
    let target = OffscreenTarget::new(&gpu, 8, 8).unwrap();
    // In the pass of the mask, and in one of its own.
    for separate in [false, true] {
        let feature = |mask| Masked {
            mask,
            draw: draw.clone(),
            color: picture.create_view(&Default::default()),
            depth: depth.create_view(&Default::default()),
            separate,
        };
        let mut c = Composer::new();
        // Nothing is left of the first mask.
        c.add(0, feature(Some((mask.clone(), 4))))
            .add(1, feature(Some((mask.clone(), 0))))
            .add(2, feature(None));
        let snapshot = RenderSnapshot::new(0);
        let compose = || c.compose(&gpu, target.target(), &snapshot);
        let commands = quasar_frame::validation_scope(&gpu, compose);
        gpu.queue.submit(commands.unwrap().unwrap());
        let rgba = quasar_frame::read_rgba(&gpu, &picture).unwrap();
        assert_eq!(pixel(&rgba, 8, 1, 4), [0, 0, 255, 255], "masked");
        assert_eq!(pixel(&rgba, 8, 6, 4), [255; 4], "not masked");
    }
}
