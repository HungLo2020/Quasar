//! Parts of textures: writing, copying, mip levels and reading back.
use quasar_frame::*;
use vulkanic_gal::*;

const ATTACHED: TextureUsages = TextureUsages::RENDER_ATTACHMENT;
const READ: TextureUsages = TextureUsages::COPY_SRC;

/// Bytes that are different in every texel.
fn count(texels: u32, bytes: u32) -> Vec<u8> {
    (0..texels)
        .flat_map(|t| (0..bytes).map(move |b| (t * 7 + b * 31) as u8))
        .collect()
}

fn encode(gpu: &Gpu, record: impl FnOnce(&mut CommandEncoder) -> GraphicsResult<()>) {
    let mut encoder = gpu.encoder("test");
    let work = || {
        record(&mut encoder).unwrap();
        gpu.queue.submit([encoder.finish()]);
    };
    validation_scope(gpu, work).unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn parts_of_any_format_come_back_as_they_were_written() {
    use TextureFormat::*;
    let gpu = Gpu::headless().unwrap();
    for (format, bytes) in [
        (R8Unorm, 1),
        (Rg8Uint, 2),
        (Rgba16Float, 8),
        (Rgba32Float, 16),
    ] {
        let texture = TextureDesc::new("array", format, (37, 21))
            .levels(3)
            .layers(4)
            .also(READ)
            .create(&gpu.device)
            .unwrap();
        // Small floats, so that no number is changed on the way.
        let texels = |n| match bytes {
            16 => (0..n * 4).flat_map(|i| (i as f32).to_le_bytes()).collect(),
            8 => (0..n * 4).flat_map(|i| (i as u16).to_le_bytes()).collect(),
            _ => count(n, bytes),
        };
        let tile = TextureRegion::part((3, 2), (5, 4)).in_level(1).in_layer(2);
        let row = TextureRegion::part((0, 1), (37, 1)).in_layer(3);
        let small = TextureRegion::part((8, 4), (1, 1)).in_level(2);
        let mut batch = StagingBatch::new(&gpu);
        for (region, n) in [(tile, 20), (row, 37), (small, 1)] {
            batch.write_texture(&texture, &region, &texels(n)).unwrap();
        }
        // The later write wins.
        let corner = TextureRegion {
            size: [1, 1, 1],
            ..tile
        };
        let last = vec![1; bytes as usize];
        batch.write_texture(&texture, &corner, &last).unwrap();
        encode(&gpu, |encoder| {
            batch.encode(encoder);
            Ok(())
        });
        assert!(batch.is_empty());
        let mut expected = texels(20);
        expected[..bytes as usize].copy_from_slice(&last);
        assert_eq!(read_texels(&gpu, &texture, &tile).unwrap(), expected);
        assert_eq!(read_texels(&gpu, &texture, &row).unwrap(), texels(37));
        assert_eq!(read_texels(&gpu, &texture, &small).unwrap(), texels(1));
        // What wasn't written is empty.
        let other = tile.in_layer(1);
        assert_eq!(
            read_texels(&gpu, &texture, &other).unwrap(),
            vec![0; 20 * bytes as usize]
        );
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn volumes_and_arrays_are_written_at_once_and_copied() {
    let gpu = Gpu::headless().unwrap();
    let desc = TextureDesc::new("volume", TextureFormat::Rgba8Unorm, (6, 5)).also(READ);
    let noise = count(6 * 5 * 7, 4);
    let volume = desc.clone().volume(7).filled(&gpu, &noise).unwrap();
    let all = TextureRegion::level(&volume, 0);
    assert_eq!(all.size, [6, 5, 7]);
    assert_eq!(read_texels(&gpu, &volume, &all).unwrap(), noise);

    // Slices 2 and 3 become layers 1 and 2 of an array.
    let array = desc.layers(3).create(&gpu.device).unwrap();
    let from = TextureRegion {
        level: 0,
        origin: [1, 0, 2],
        size: [4, 5, 2],
    };
    encode(&gpu, |encoder| {
        copy_texels(encoder, (&volume, &from), &array, (0, [2, 0, 1]))
    });
    let there = TextureRegion {
        origin: [2, 0, 1],
        ..from
    };
    assert_eq!(
        read_texels(&gpu, &array, &there).unwrap(),
        read_texels(&gpu, &volume, &from).unwrap()
    );
}

/// Rows of a copy are 256 bytes apart. The side of a volume that follows the
/// camera has a few bytes in each.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn narrow_parts_are_staged_without_most_of_the_padding() {
    use TextureFormat::*;
    let options = GpuOptions {
        features: Features::TEXTURE_COMPRESSION_BC,
        ..GpuOptions::default()
    };
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle_from_env());
    let gpu = Gpu::request_with(instance, None, &options).unwrap();
    // The format with the size of its volume, a box, and the most bytes for it.
    let cases = [
        (R8Uint, [20, 128, 256], [3, 0, 0], [1, 128, 256], 128 << 10),
        (R8Uint, [20, 128, 256], [2, 5, 9], [7, 67, 131], 128 << 10),
        (Rg8Uint, [20, 200, 9], [1, 11, 2], [3, 181, 5], 64 << 10),
        (Rgba16Float, [20, 90, 90], [4, 0, 1], [9, 90, 89], 1 << 20),
        // Wide or small ones are copied at once.
        (R8Uint, [256, 128, 2], [0, 0, 1], [256, 128, 1], 32 << 10),
        (Rgba8Unorm, [64, 64, 1], [16, 0, 0], [16, 16, 1], 4 << 10),
        (Bc1RgbaUnorm, [16, 512, 1], [4, 8, 0], [4, 492, 1], 16 << 10),
    ];
    for (format, [width, height, depth], origin, size, most) in cases {
        let compressed = format.is_compressed();
        if compressed && !gpu.device.features().contains(options.features) {
            continue;
        }
        let desc = TextureDesc::new("volume", format, (width, height)).also(READ);
        let desc = if compressed { desc } else { desc.volume(depth) };
        let bytes = |[width, height, depth]: [u32; 3]| {
            let (x, y) = format.block_dimensions();
            let blocks = (width / x) * (height / y) * depth;
            // Never a float that isn't a number.
            let bytes = count(blocks, format.block_copy_size(None).unwrap());
            bytes.into_iter().map(|b| b & 0x3f).collect::<Vec<u8>>()
        };
        let before: Vec<u8> = bytes([width, height, depth])
            .iter()
            .map(|b| !b & 0x3f)
            .collect();
        let [staged, direct] = [0, 1].map(|_| desc.filled(&gpu, &before).unwrap());
        let region = TextureRegion {
            level: 0,
            origin,
            size,
        };
        let texels = bytes(size);
        write_texels(&gpu, &direct, &region, &texels).unwrap();
        let mut batch = StagingBatch::new(&gpu);
        batch.write_texture(&staged, &region, &texels).unwrap();
        assert!(batch.len() <= most, "{size:?} {format:?}: {}", batch.len());
        // Again, from the middle of a buffer.
        batch.write_texture(&staged, &region, &texels).unwrap();
        encode(&gpu, |encoder| {
            batch.encode(encoder);
            Ok(())
        });
        let all = TextureRegion::level(&staged, 0);
        let [staged, direct] = [staged, direct].map(|t| read_texels(&gpu, &t, &all).unwrap());
        assert!(staged == direct, "{size:?} {format:?}");
        assert!(staged != before);
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn depth_is_copied_whole_and_read_back() {
    let gpu = Gpu::headless().unwrap();
    let desc = TextureDesc::new("depth", TextureFormat::Depth32Float, (9, 3)).also(READ | ATTACHED);
    let [from, to] = [(); 2].map(|_| desc.create(&gpu.device).unwrap());
    let whole = TextureRegion::level(&from, 0);
    encode(&gpu, |encoder| {
        encoder.begin_render_pass(&RenderPassDescriptor {
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &from.create_view(&Default::default()),
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(0.25),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        let part = TextureRegion::part((0, 0), (4, 3));
        assert!(copy_texels(encoder, (&from, &part), &to, (0, [0; 3])).is_err());
        copy_texels(encoder, (&from, &whole), &to, (0, [0; 3]))
    });
    let bytes = read_texels(&gpu, &to, &whole).unwrap();
    assert_eq!(bytes, 0.25f32.to_le_bytes().repeat(27));
    assert!(write_texels(&gpu, &to, &whole, &bytes).is_err());
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn mip_levels_are_made_with_a_filter_of_the_game() {
    let gpu = Gpu::headless().unwrap();
    let desc = TextureDesc::new("leaves", TextureFormat::Rgba8Unorm, (4, 4))
        .layers(2)
        .all_levels()
        .also(READ | ATTACHED);
    assert_eq!(desc.mip_levels, 3);
    // One leaf texel in four, white in the first layer and red in the second.
    let layer = |color: [u8; 4]| [color, [0; 4]].concat().repeat(2);
    let texels = [[255; 4], [255, 0, 0, 255]].map(|color| {
        let rows = [layer(color), vec![0; 16]].concat();
        rows.repeat(2)
    });
    let texture = desc.filled(&gpu, &texels.concat()).unwrap();
    let mut mips = MipMaker::new();
    let mut make = |filter: &MipFilter| {
        let mut encoder = gpu.encoder("mips");
        mips.make(&gpu, &mut encoder, &texture, filter)?;
        gpu.queue.submit([encoder.finish()]);
        let last = TextureRegion::level(&texture, 2);
        read_texels(&gpu, &texture, &last)
    };
    let thin = make(&MipFilter::Average).unwrap();
    assert!(thin[0].abs_diff(64) <= 1, "{thin:?}");
    // The color of the leaf stays, and it covers as much.
    let keep = "fn mip(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>) -> vec4<f32> {
        return max(max(a, b), max(c, d));
    }";
    let full = make(&MipFilter::Wgsl(keep.into())).unwrap();
    assert_eq!(full, [255, 255, 255, 255, 255, 0, 0, 255]);
    let broken = make(&MipFilter::Wgsl("fn mip() {}".into()));
    assert!(broken.is_err());
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn what_does_not_fit_is_an_error() {
    let gpu = Gpu::headless().unwrap();
    let desc = TextureDesc::new("small", TextureFormat::Rgba8Unorm, (8, 8)).levels(2);
    let texture = desc.create(&gpu.device).unwrap();
    let write = |region: TextureRegion, bytes: usize| {
        write_texels(&gpu, &texture, &region, &vec![0; bytes])
    };
    let part = TextureRegion::part((4, 4), (4, 4));
    write(part, 64).unwrap();
    assert!(write(part, 63).is_err(), "too few bytes");
    assert!(
        write(part.in_level(1), 64).is_err(),
        "too large for the level"
    );
    assert!(write(part.in_level(2), 64).is_err(), "no such level");
    assert!(write(part.in_layer(1), 64).is_err(), "no such layer");
    let far = TextureRegion::part((u32::MAX, 0), (4, 4));
    assert!(write(far, 64).is_err());
    assert!(write(TextureRegion::part((0, 0), (0, 4)), 0).is_err());
    assert!(read_texels(&gpu, &texture, &part).is_err(), "not readable");
    let empty = TextureDesc::new("empty", TextureFormat::Rgba8Unorm, (8, 0));
    assert!(empty.create(&gpu.device).is_err());
    assert!(desc.layers(1 << 20).create(&gpu.device).is_err());
}

/// One view for each level.
fn levels(texture: &Texture) -> Vec<TextureView> {
    let view = |level| {
        texture.create_view(&TextureViewDescriptor {
            base_mip_level: level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    };
    (0..texture.mip_level_count()).map(view).collect()
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn computed_mip_levels_are_the_drawn_ones() {
    let gpu = Gpu::headless().unwrap();
    let drawn = TextureUsages::TEXTURE_BINDING | ATTACHED;
    assert_eq!(MipMaker::usage(&gpu, TextureFormat::Rgba8Unorm), drawn);
    let own = MipFilter::Wgsl(
        "fn mip(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>) -> vec4<f32> {
            return max(a, d) * 0.7 + b * c;
        }"
        .into(),
    );
    let mut mips = MipMaker::new();
    for (format, parts) in [
        (TextureFormat::Rgba16Float, 4),
        (TextureFormat::R32Float, 1),
        (TextureFormat::Rgba32Float, 4),
    ] {
        let computed = MipMaker::usage(&gpu, format);
        assert_eq!(computed, drawn | TextureUsages::STORAGE_BINDING);
        // Odd, even and lopsided sizes.
        for size in [(45, 23), (64, 32), (37, 3)] {
            // Numbers without a pattern, from 0 to 1.
            let mut seed = 1_u32;
            let mut next = || {
                seed = seed.wrapping_mul(48271) % 0x7fff_ffff;
                seed as f32 / 0x7fff_ffff as f32
            };
            let count = size.0 * size.1 * parts;
            let bytes: Vec<u8> = if format == TextureFormat::Rgba16Float {
                // Halves between 0.5 and 1.
                let half = |x: f32| 0x3800 | (x * 1023.0) as u16;
                (0..count)
                    .flat_map(|_| half(next()).to_le_bytes())
                    .collect()
            } else {
                (0..count).flat_map(|_| next().to_le_bytes()).collect()
            };
            let linear = filterable(&gpu, format).then_some(&MipFilter::Linear);
            for filter in [&MipFilter::Average, &own].into_iter().chain(linear) {
                let made = [drawn, computed].map(|usage| {
                    let desc = TextureDesc::new("mips", format, size).all_levels();
                    let texture = desc.also(usage | READ).create(&gpu.device).unwrap();
                    write_texels(&gpu, &texture, &TextureRegion::level(&texture, 0), &bytes)
                        .unwrap();
                    let mut encoder = gpu.encoder("mips");
                    mips.make(&gpu, &mut encoder, &texture, filter).unwrap();
                    gpu.queue.submit([encoder.finish()]);
                    let level = |i| {
                        let level = TextureRegion::level(&texture, i);
                        read_texels(&gpu, &texture, &level).unwrap()
                    };
                    (1..texture.mip_level_count())
                        .map(level)
                        .collect::<Vec<_>>()
                });
                assert_eq!(made[0], made[1], "{format:?} {size:?} {filter:?}");
            }
        }
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn every_row_and_column_counts_in_the_average() {
    let gpu = Gpu::headless().unwrap();
    let format = TextureFormat::R32Float;
    for size in [(45_u32, 45_u32), (7, 1), (6, 5), (3, 8)] {
        // Only the last column and row are bright.
        let bright = |x, y| {
            if x == size.0 - 1 || y == size.1 - 1 {
                1.0
            } else {
                0.0
            }
        };
        let texels = (0..size.1).flat_map(|y| (0..size.0).map(move |x| bright(x, y)));
        let texels: Vec<f32> = texels.collect();
        let mean = texels.iter().sum::<f32>() / texels.len() as f32;
        let bytes: Vec<u8> = texels.iter().flat_map(|v| v.to_le_bytes()).collect();
        let desc = TextureDesc::new("odd", format, size).all_levels();
        let desc = desc.also(MipMaker::usage(&gpu, format) | READ);
        let texture = desc.create(&gpu.device).unwrap();
        write_texels(&gpu, &texture, &TextureRegion::level(&texture, 0), &bytes).unwrap();
        let mut encoder = gpu.encoder("mips");
        MipMaker::new()
            .make(&gpu, &mut encoder, &texture, &MipFilter::Average)
            .unwrap();
        gpu.queue.submit([encoder.finish()]);
        for level in 1..texture.mip_level_count() {
            let region = TextureRegion::level(&texture, level);
            let bytes = read_texels(&gpu, &texture, &region).unwrap();
            let values = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b));
            let count = values.len() as f32;
            let now = values.sum::<f32>() / count;
            assert!(
                (now - mean).abs() < 1e-5,
                "{size:?} level {level}: {now} {mean}"
            );
        }
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_linear_filter_makes_what_a_chain_of_blits_does() {
    let gpu = Gpu::headless().unwrap();
    let made = |filter: MipFilter, size: (u32, u32)| {
        let desc = TextureDesc::new("odd", TextureFormat::Rgba8Unorm, size).levels(2);
        // Steps of 40 to the right, of 100 down.
        let texel = |x, y| [(x * 40) as u8, (y * 100) as u8, 0, 255];
        let texels = (0..size.1).flat_map(|y| (0..size.0).flat_map(move |x| texel(x, y)));
        let texels: Vec<u8> = texels.collect();
        let desc = desc.also(READ | ATTACHED);
        let texture = desc.filled(&gpu, &texels).unwrap();
        let mut mips = MipMaker::new();
        encode(&gpu, |encoder| mips.make(&gpu, encoder, &texture, &filter));
        read_texels(&gpu, &texture, &TextureRegion::level(&texture, 1)).unwrap()
    };
    // In the middle of each half of the row: at 0.75 and 3.25 of 0 to 4.
    let blitted = made(MipFilter::Linear, (5, 1));
    assert_eq!(blitted, [30, 0, 0, 255, 130, 0, 0, 255]);
    assert_eq!(made(MipFilter::Average, (5, 1))[0], 32);
    // The third row of three stays out.
    assert_eq!(made(MipFilter::Linear, (2, 3)), [20, 100, 0, 255]);
    let even = made(MipFilter::Average, (6, 2));
    assert_eq!(made(MipFilter::Linear, (6, 2)), even);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_format_without_a_filter_is_an_error() {
    let gpu = Gpu::headless().unwrap();
    let format = TextureFormat::R32Float;
    assert!(!filterable(&gpu, format), "not asked for");
    let desc = TextureDesc::new("heights", format, (8, 8)).levels(2);
    let texture = desc.also(ATTACHED).create(&gpu.device).unwrap();
    let mut encoder = gpu.encoder("mips");
    let made = MipMaker::new().make(&gpu, &mut encoder, &texture, &MipFilter::Linear);
    assert!(made.unwrap_err().0.contains("R32Float"));
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn mip_levels_can_be_part_of_a_texture_or_textures_of_their_own() {
    let gpu = Gpu::headless().unwrap();
    let format = TextureFormat::R32Float;
    let desc =
        |size| TextureDesc::new("level", format, size).also(MipMaker::usage(&gpu, format) | READ);
    let one = desc((64, 64)).all_levels().create(&gpu.device).unwrap();
    let own: Vec<_> = [32, 16, 8]
        .map(|size| desc((size, size)).create(&gpu.device).unwrap())
        .into();
    let half = 0.5_f32.to_le_bytes().repeat(32 * 32);
    write_texels(&gpu, &one, &TextureRegion::level(&one, 1), &half).unwrap();
    write_texels(&gpu, &own[0], &TextureRegion::level(&own[0], 0), &half).unwrap();
    let mut mips = MipMaker::new();
    let mut encoder = gpu.encoder("mips");
    let own_views: Vec<_> = own.iter().map(|t| levels(t).remove(0)).collect();
    for views in [&levels(&one)[1..4], &own_views] {
        mips.make_views(&gpu, &mut encoder, format, views, &MipFilter::Average)
            .unwrap();
    }
    gpu.queue.submit([encoder.finish()]);
    let quarter = 0.5_f32.to_le_bytes().repeat(8 * 8);
    let last = read_texels(&gpu, &one, &TextureRegion::level(&one, 3)).unwrap();
    assert_eq!(last, quarter);
    let last = read_texels(&gpu, &own[2], &TextureRegion::level(&own[2], 0)).unwrap();
    assert_eq!(last, quarter);
    // Not asked for.
    let after = read_texels(&gpu, &one, &TextureRegion::level(&one, 4)).unwrap();
    assert_eq!(after, vec![0; 4 * 4 * 4]);
}

/// Uploads of many frames go through buffers that are used again, and each
/// frame's commands still see their own bytes.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn uploads_of_waiting_commands_keep_their_bytes() {
    let gpu = Gpu::headless().unwrap();
    let texture = TextureDesc::new("out", TextureFormat::Rgba8Unorm, (64, 64))
        .layers(40)
        .also(READ)
        .create(&gpu.device)
        .unwrap();
    let layer = |i: u32| TextureRegion::part((0, 0), (64, 64)).in_layer(i);
    let mut batch = StagingBatch::new(&gpu);
    let mut waiting = Vec::new();
    for i in 0..40u32 {
        let mut encoder = gpu.encoder("frame");
        // More than one buffer holds, and rows with padding.
        for y in 0..64 {
            let row = TextureRegion::part((0, y), (64, 1)).in_layer(i);
            batch
                .write_texture(&texture, &row, &[i as u8 + 1; 256])
                .unwrap();
        }
        let dot = TextureRegion::part((1, 1), (1, 1)).in_layer(i);
        batch.write_texture(&texture, &dot, &[200; 4]).unwrap();
        batch.encode(&mut encoder);
        waiting.push(encoder.finish());
        match i % 4 {
            // Commands that never run lose nothing for the others.
            1 => drop(waiting.pop()),
            3 => {
                waiting.reverse();
                gpu.queue.submit(waiting.drain(..));
            }
            _ => {}
        }
        // One that is thrown away.
        batch.write_texture(&texture, &dot, &[99; 4]).unwrap();
        batch = StagingBatch::new(&gpu);
    }
    for i in 0..40u32 {
        let mut expected = vec![if i % 4 == 1 { 0 } else { i as u8 + 1 }; 64 * 64 * 4];
        if i % 4 != 1 {
            expected[260..264].fill(200);
        }
        assert_eq!(
            read_texels(&gpu, &texture, &layer(i)).unwrap(),
            expected,
            "{i}"
        );
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn small_uploads_keep_their_buffers_after_a_large_one() {
    let gpu = Gpu::headless().unwrap();
    let frame = |sizes: &[usize]| -> Vec<Buffer> {
        let encoder = gpu.encoder("frame");
        let buffers = sizes
            .iter()
            .map(|size| staging_buffer(&gpu, &encoder, &vec![1; *size]))
            .collect();
        gpu.queue.submit([encoder.finish()]);
        gpu.wait().unwrap();
        buffers
    };
    // As much as is kept in all.
    frame(&[8 << 20]);
    let small = [1000; 10];
    frame(&small);
    let kept = frame(&small);
    for _ in 0..3 {
        // A texture that comes in the middle of a game, too.
        frame(&[8 << 20]);
        let made = frame(&small);
        let made = made.iter().filter(|b| !kept.contains(b)).count();
        assert!(made <= 1, "{made} new buffers");
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_drawn_copy_of_depth_is_exact() {
    use TextureFormat::*;
    let gpu = Gpu::headless().unwrap();
    let mut copier = DepthCopier::new();
    let desc = |format, usage| {
        TextureDesc::new("depth", format, (64, 32))
            .also(usage | READ)
            .create(&gpu.device)
            .unwrap()
    };
    let bound = TextureUsages::TEXTURE_BINDING;
    // Only this one can be filled with bytes.
    let source = desc(Depth16Unorm, bound | TextureUsages::COPY_DST);
    let bytes: Vec<_> = (0..64 * 32u16)
        .flat_map(|i| (i * 32 + i / 64).to_ne_bytes())
        .collect();
    let whole = TextureRegion::level(&source, 0);
    write_texels(&gpu, &source, &whole, &bytes).unwrap();
    let target = desc(Depth16Unorm, ATTACHED);
    let [from, to] = [&source, &target].map(|t| t.create_view(&Default::default()));
    encode(&gpu, |encoder| {
        copier.copy(&gpu, encoder, &from, &to)?;
        copier.copy(&gpu, encoder, &from, &to)
    });
    assert_eq!(read_texels(&gpu, &target, &whole).unwrap(), bytes);

    // Values between those of 16 bits, drawn to one and copied to the other.
    let [a, b] = [bound | ATTACHED, ATTACHED].map(|usage| desc(Depth32Float, usage));
    let [from, to] = [&a, &b].map(|t| t.create_view(&Default::default()));
    let depth = 0.123_456_79_f32;
    encode(&gpu, |encoder| {
        encoder.begin_render_pass(&RenderPassDescriptor {
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &from,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(depth),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        copier.copy(&gpu, encoder, &from, &to)
    });
    let copied = read_texels(&gpu, &b, &whole).unwrap();
    assert_eq!(copied, depth.to_ne_bytes().repeat(64 * 32));

    let stencil = desc(Depth24PlusStencil8, bound | ATTACHED);
    let stencil = stencil.create_view(&Default::default());
    let other = source.create_view(&Default::default());
    let mut encoder = gpu.encoder("test");
    for (from, to) in [(&stencil, &stencil), (&other, &to)] {
        assert!(copier.copy(&gpu, &mut encoder, from, to).is_err());
    }
}

/// Every texel has the furthest depth of the pixels below it, and those past
/// the edge of the picture don't count.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_depth_pyramid_has_the_furthest_depth_of_each_square() {
    let gpu = Gpu::headless().unwrap();
    let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
        label: None,
        source: ShaderSource::Wgsl(
            "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                return vec4(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
            }
            @fragment fn fs(@builtin(position) at: vec4<f32>) -> @builtin(frag_depth) f32 {
                return f32((u32(at.x) * 7919u + u32(at.y) * 104729u) % 4096u) / 4096.0;
            }"
            .into(),
        ),
    });
    let depth_at = |x: u32, y: u32| ((x * 7919 + y * 104_729) % 4096) as f32 / 4096.0;
    let format = TextureFormat::Depth32Float;
    let pipeline = gpu
        .device
        .create_render_pipeline(&RenderPipelineDescriptor {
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
                format,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
    for reversed in [false, true] {
        let mut pyramid = DepthPyramid::new(&gpu, reversed).unwrap();
        for (width, height) in [(300, 131), (1, 1), (128, 256)] {
            let depth = TextureDesc::new("depth", format, (width, height))
                .also(ATTACHED)
                .create(&gpu.device)
                .unwrap();
            let depth = depth.create_view(&Default::default());
            let mut made = None;
            encode(&gpu, |encoder| {
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                        view: &depth,
                        depth_ops: Some(Operations::default()),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
                pass.set_pipeline(&pipeline);
                pass.draw(0..3, 0..1);
                drop(pass);
                made = Some(pyramid.make(&gpu, encoder, &depth)?);
                Ok(())
            });
            let made = made.unwrap();
            assert_eq!((made.size, made.reversed), ([width, height], reversed));
            let texture = made.view.texture();
            for level in 0..texture.mip_level_count() {
                let size = [texture.width() >> level, texture.height() >> level];
                let region = TextureRegion::part((0, 0), size.into()).in_level(level);
                let bytes = read_texels(&gpu, texture, &region).unwrap();
                let texels = bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b));
                let edge = 2 << level;
                for (i, texel) in (0..).zip(texels) {
                    let (x, y) = (i % size[0] * edge, i / size[0] * edge);
                    let pixels = (y..height.min(y + edge))
                        .flat_map(|y| (x..width.min(x + edge)).map(move |x| (x, y)));
                    let sign = if reversed { -1.0 } else { 1.0 };
                    let furthest = pixels
                        .map(|(x, y)| depth_at(x, y) * sign)
                        .fold(-1.0, f32::max);
                    assert_eq!(texel, furthest, "{width}x{height} {level} {x} {y}");
                }
            }
        }
        let color = TextureDesc::new("color", TextureFormat::Rgba8Unorm, (4, 4));
        let color = color.create(&gpu.device).unwrap();
        let mut encoder = gpu.encoder("test");
        let view = color.create_view(&Default::default());
        assert!(pyramid.make(&gpu, &mut encoder, &view).is_err());
    }
}
