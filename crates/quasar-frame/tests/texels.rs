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
        let mut batch = StagingBatch::new();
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
            batch.encode(&gpu, encoder, "tiles");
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
