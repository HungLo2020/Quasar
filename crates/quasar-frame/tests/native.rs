use quasar_frame::*;
use vulkanic_gal::*;
fn clear(gpu: &Gpu, view: &TextureView, color: Color) -> CommandBuffer {
    let mut encoder = gpu.encoder("native clear");
    {
        let _pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(color),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    encoder.finish()
}
#[test]
#[ignore = "native GPU aligned readback and independent devices"]
fn native_devices_coexist_and_readback_handles_unaligned_rows_and_bgra() {
    let native = Gpu::headless().unwrap();
    let a = Gpu::from_parts(native.instance, native.adapter, native.device, native.queue);
    let b = Gpu::headless().unwrap();
    for gpu in [&a, &b] {
        for format in [TextureFormat::Rgba8Unorm, TextureFormat::Bgra8Unorm] {
            let texture = texture_2d(
                &gpu.device,
                "odd-width target",
                3,
                5,
                format,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            )
            .unwrap();
            let view = texture.create_view(&Default::default());
            gpu.queue.submit([clear(
                gpu,
                &view,
                Color {
                    r: 1.,
                    g: 0.5,
                    b: 0.,
                    a: 1.,
                },
            )]);
            let rgba = read_rgba(gpu, &texture).unwrap();
            for pixel in rgba.as_chunks::<4>().0.iter() {
                assert_eq!([pixel[0], pixel[2], pixel[3]], [255, 0, 255]);
                assert!(
                    pixel[1].abs_diff(128) <= 1,
                    "UNORM clear rounding: {pixel:?}"
                );
            }
        }
    }
    assert!(OffscreenTarget::new(&a, 0, 8).is_err());
    assert!(OffscreenTarget::new(&a, u32::MAX, 8).is_err());
    let unsampled = texture_2d(
        &a.device,
        "not readable",
        4,
        4,
        TextureFormat::Rgba8Unorm,
        TextureUsages::TEXTURE_BINDING,
    )
    .unwrap();
    assert!(read_rgba(&a, &unsampled).is_err());
}
#[test]
#[ignore = "native GPU timestamp query and validation errors"]
fn timestamps_remain_frame_correlated_without_polling_waits() {
    let gpu = Gpu::headless().unwrap();
    gpu.set_gpu_timestamps(true);
    let target = OffscreenTarget::new(&gpu, 16, 16).unwrap();
    let mut pending = Vec::new();
    for _ in 0..8 {
        let (_, report) = record_and_submit(&gpu, |gpu| {
            Ok(vec![clear(gpu, &target.target.color, Color::BLUE)])
        })
        .unwrap();
        assert_eq!(report.blocking_waits, 0);
        pending.push(report);
    }
    gpu.wait().unwrap();
    let supported = gpu
        .device
        .features()
        .contains(Features::TIMESTAMP_QUERY | Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
    for report in pending {
        assert_eq!(report.gpu_timing.is_some(), supported);
        if let Some(timing) = report.gpu_timing {
            assert!(timing.nanos().is_some());
        }
    }
    let error = validation_scope(&gpu, || {
        gpu.device.create_buffer(&BufferDescriptor {
            label: Some("invalid usage"),
            size: 4,
            usage: BufferUsages::empty(),
            mapped_at_creation: false,
        })
    });
    assert!(error.is_err());
    // A scoped validation failure leaves the native device usable.
    assert_eq!(
        target
            .render(&gpu, |gpu, target| Ok(vec![clear(
                gpu,
                &target.color,
                Color::BLUE
            )]))
            .unwrap()
            .rgba,
        [0, 0, 255, 255].repeat(256)
    );
}

/// Draws two steps, one of them in two parts, and one that does nothing.
fn stepped(gpu: &Gpu, target: &OffscreenTarget) -> Option<GpuStepTimes> {
    let mut times = None;
    record_and_submit(gpu, |gpu| {
        let mut commands = Vec::new();
        let steps = GpuSteps::begin(gpu, &mut commands);
        for name in ["one", "nothing", "two", "one"] {
            let start = steps.start(&commands);
            if name != "nothing" {
                commands.push(clear(gpu, &target.target.color, Color::BLUE));
            }
            steps.end(start, &mut commands, name);
        }
        // Split into steps of its own.
        let start = steps.start(&commands);
        let mut encoder = gpu.encoder("split");
        steps.end_in(&mut encoder, "first half");
        steps.end_in(&mut encoder, "second half");
        commands.push(encoder.finish());
        steps.end(start, &mut commands, "whole");
        let before = commands.len();
        times = steps.finish(&mut commands);
        assert_eq!(commands.len() - before, usize::from(times.is_some()));
        if times.is_none() {
            assert_eq!(commands.len(), 4, "nothing extra is recorded");
        }
        Ok(commands)
    })
    .unwrap();
    gpu.wait().unwrap();
    times
}

#[test]
#[ignore = "native GPU timestamp query"]
fn steps_are_timed_by_name_only_when_asked() {
    let gpu = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gpu, 256, 256).unwrap();
    assert!(stepped(&gpu, &target).is_none());
    gpu.set_gpu_timestamps(true);
    let times = stepped(&gpu, &target);
    assert_eq!(times.is_some(), gpu.gpu_timestamps_supported());
    if let Some(times) = times {
        let steps = times.get().expect("the GPU is done");
        let names: Vec<_> = steps.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["one", "two", "first half", "second half"]);
        assert!(steps[0].nanos > 0);
    }
}

#[test]
#[ignore = "native GPU device without timestamp queries"]
fn a_card_that_cannot_time_draws_the_same() {
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle_from_env());
    let gpu = Gpu::request(instance, None).unwrap();
    let plain = DeviceDescriptor::default();
    let (device, queue) = quasar_frame::block_on(gpu.adapter.request_device(&plain)).unwrap();
    let gpu = Gpu::from_parts(gpu.instance, gpu.adapter, device, queue);
    gpu.set_gpu_timestamps(true);
    assert!(!gpu.gpu_timestamps_supported());
    let target = OffscreenTarget::new(&gpu, 16, 16).unwrap();
    assert!(stepped(&gpu, &target).is_none());
    let (_, report) = record_and_submit(&gpu, |_| Ok(Vec::new())).unwrap();
    assert!(report.gpu_timing.is_none());
}

#[test]
#[ignore = "native GPU device with features of the game's choice"]
fn a_game_chooses_features_and_memory() {
    let instance = || Instance::new(InstanceDescriptor::new_without_display_handle_from_env());
    let plain = Gpu::request(instance(), None).unwrap();
    // Everything but what is experimental, whether this card has it or not.
    let options = GpuOptions {
        features: Features::all(),
        memory_hints: MemoryHints::MemoryUsage,
    };
    let gpu = Gpu::request_with(instance(), None, &options).unwrap();
    let has = gpu.adapter.features() - Features::all_experimental_mask();
    assert_eq!(gpu.device.features(), has);
    assert!(has.contains(plain.device.features()) && has != plain.device.features());

    let reserved = |gpu: &Gpu| {
        let target = OffscreenTarget::new(gpu, 16, 16).unwrap();
        gpu.wait().unwrap();
        let report = gpu.device.generate_allocator_report();
        drop(target);
        report.map(|report| report.total_reserved_bytes)
    };
    if let (Some(large), Some(small)) = (reserved(&plain), reserved(&gpu)) {
        println!("{large} bytes reserved, {small} with small blocks");
        assert!(small < large);
    }
}

#[test]
#[ignore = "native GPU offscreen render helper"]
fn render_offscreen_returns_packed_pixels_of_the_recorded_frame() {
    let gpu = Gpu::headless().unwrap();
    let image = render_offscreen(&gpu, 7, 3, |gpu, target| {
        Ok(vec![clear(
            gpu,
            &target.color,
            Color {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0,
            },
        )])
    })
    .unwrap();
    assert_eq!((image.width, image.height), (7, 3));
    assert_eq!(image.rgba.len(), 7 * 3 * 4);
    assert_eq!(image.pixel(6, 2), Some([255, 0, 0, 255]));
    assert_eq!(image.pixel(7, 0), None);
    let failed = render_offscreen(&gpu, 4, 4, |_, _| Err(error("recording failed")));
    assert!(failed.is_err());
}
