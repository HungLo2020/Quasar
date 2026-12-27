use crate::*;
#[test]
fn camera_transform_clip_and_order_have_expected_pixels() {
    let textures = Textures::default();
    let mut canvas = Canvas::new(16, 16).unwrap();
    canvas.rect(Rect::new(0.0, 0.0, 16.0, 16.0), [0, 0, 255, 255]);
    canvas.set_camera(Camera2D {
        center: [4.0, 4.0],
        zoom: 2.0,
        rotation: 0.0,
    });
    canvas.set_clip(Some(Rect::new(4.0, 4.0, 4.0, 4.0)));
    canvas.rect(Rect::new(2.0, 2.0, 4.0, 4.0), [255, 0, 0, 128]);
    let pixels = reference::rasterize(&canvas, &textures).unwrap();
    assert_eq!(
        &pixels[(5 * 16 + 5) * 4..(5 * 16 + 5) * 4 + 4],
        &[128, 0, 127, 255]
    );
    assert_eq!(
        &pixels[(3 * 16 + 3) * 4..(3 * 16 + 3) * 4 + 4],
        &[0, 0, 255, 255]
    );
}
#[test]
fn removed_textures_invalid_regions_and_non_finite_geometry_are_rejected() {
    let mut textures = Textures::default();
    let id = textures.insert(Image::new(1, 1, vec![255; 4]).unwrap());
    let mut canvas = Canvas::new(8, 8).unwrap();
    canvas.sprite(Sprite::new(id, Rect::new(0.0, 0.0, 2.0, 2.0)));
    assert!(canvas.validate(&textures).is_ok());
    textures.remove(id);
    assert!(canvas.validate(&textures).is_err());
    let mut canvas = Canvas::new(8, 8).unwrap();
    let mut sprite = Sprite::new(TextureId::WHITE, Rect::new(0.0, 0.0, 2.0, 2.0));
    sprite.source = Some(Rect::new(0.0, 0.0, 2.0, 2.0));
    canvas.sprite(sprite);
    assert!(canvas.validate(&textures).is_err());
    let mut canvas = Canvas::new(8, 8).unwrap();
    canvas.rect(Rect::new(f32::NAN, 0.0, 1.0, 1.0), Color::WHITE);
    assert!(canvas.validate(&textures).is_err());
}
#[test]
fn reference_supports_asymmetric_atlases_and_text() {
    let mut textures = Textures::default();
    let id = textures.insert(
        Image::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        )
        .unwrap(),
    );
    let mut canvas = Canvas::new(16, 16).unwrap();
    canvas.sprite(Sprite::new(id, Rect::new(0.0, 0.0, 8.0, 8.0)));
    canvas.text([8.0, 8.0], "A", 1.0, Color::WHITE);
    let pixels = reference::rasterize(&canvas, &textures).unwrap();
    assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
    assert_eq!(
        &pixels[(7 * 16 + 7) * 4..(7 * 16 + 7) * 4 + 4],
        &[255, 255, 0, 255]
    );
    assert!(
        pixels[(8 * 16 + 8) * 4..]
            .as_chunks::<4>()
            .0
            .contains(&[255; 4])
    );
}
#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_pixels_match_reference_for_sprites_blending_camera_rotation_and_clips() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let id = textures.insert(
        Image::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        )
        .unwrap(),
    );
    let mut canvas = Canvas::new(64, 64).unwrap();
    canvas.clear = Color([0, 0, 255, 255]);
    canvas.rect(Rect::new(8.0, 8.0, 20.0, 20.0), [255, 0, 0, 255]);
    let mut sprite = Sprite::new(id, Rect::new(16.0, 16.0, 16.0, 16.0));
    sprite.source = Some(Rect::new(1.0, 0.0, 1.0, 1.0));
    canvas.sprite(sprite);
    canvas.rect(Rect::new(12.0, 12.0, 12.0, 12.0), [0, 255, 0, 128]);
    canvas.set_transform(Transform2D::rotation(0.4).then(Transform2D::translation(38.0, 8.0)));
    canvas.rect(Rect::new(-4.0, -4.0, 8.0, 12.0), [255, 255, 0, 255]);
    canvas.set_transform(Transform2D::IDENTITY);
    canvas.set_clip(Some(Rect::new(44.0, 10.0, 4.0, 16.0)));
    canvas.rect(Rect::new(40.0, 4.0, 16.0, 32.0), [0, 255, 255, 255]);
    canvas.set_clip(None);
    canvas.sprite(Sprite::new(id, Rect::new(36.0, 40.0, 16.0, 16.0)));
    canvas.text([2.0, 42.0], "A2", 1.0, Color::WHITE);
    let expected = reference::rasterize(&canvas, &textures).unwrap();
    let pixels = renderer.render_to_image(&canvas, &textures).unwrap();
    let different: Vec<_> = pixels
        .iter()
        .zip(&expected)
        .enumerate()
        .filter(|(_, (a, b))| a.abs_diff(**b) > 1)
        .collect();
    assert!(
        different.is_empty(),
        "{} channels differ; first {:?}",
        different.len(),
        different.first()
    );
    let stats = renderer.stats();
    assert!(stats.batches < stats.quads);
    assert!(stats.texture_upload_bytes > 0);
    renderer.render_to_image(&canvas, &textures).unwrap();
    assert_eq!(renderer.stats().texture_upload_bytes, 0);
    textures.remove(id);
    assert!(renderer.render_to_image(&canvas, &textures).is_err());
    let mut empty = Canvas::new(4, 4).unwrap();
    empty.clear = Color([7, 8, 9, 255]);
    assert_eq!(
        renderer.render_to_image(&empty, &textures).unwrap(),
        [7, 8, 9, 255].repeat(16)
    );
}
#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_batches_many_quads_and_grows_buffers_without_losing_resources() {
    let mut renderer = Renderer2D::headless().unwrap();
    let textures = Textures::default();
    for count in [1, 1000, 2000, 3] {
        let mut canvas = Canvas::new(16, 16).unwrap();
        for _ in 0..count {
            canvas.rect(Rect::new(0.0, 0.0, 8.0, 8.0), [64, 128, 255, 255]);
        }
        let pixels = renderer.render_to_image(&canvas, &textures).unwrap();
        assert_eq!(&pixels[0..4], &[64, 128, 255, 255]);
        assert_eq!(renderer.stats().batches, 1);
        assert_eq!(renderer.stats().quads, count);
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn dynamic_framebuffer_updates_reuse_texture_and_match_pixels() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let dynamic = renderer
        .create_dynamic_texture(&mut textures, 2, 2)
        .unwrap();
    let mut canvas = Canvas::new(2, 2).unwrap();
    canvas.sprite(Sprite::new(dynamic.id(), Rect::new(0.0, 0.0, 2.0, 2.0)));
    let first = [
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    renderer.update_dynamic_texture(dynamic, &first).unwrap();
    assert_eq!(renderer.render_to_image(&canvas, &textures).unwrap(), first);
    assert_eq!(renderer.stats().texture_upload_bytes, first.len());
    assert_eq!(renderer.dynamic_texture_count(), 1);

    let second = [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];
    renderer.update_dynamic_texture(dynamic, &second).unwrap();
    assert_eq!(
        renderer.render_to_image(&canvas, &textures).unwrap(),
        second
    );
    assert_eq!(renderer.stats().texture_upload_bytes, second.len());
    assert_eq!(renderer.dynamic_texture_count(), 1);

    renderer
        .destroy_dynamic_texture(&mut textures, dynamic)
        .unwrap();
    assert_eq!(renderer.dynamic_texture_count(), 0);
    assert!(renderer.update_dynamic_texture(dynamic, &first).is_err());
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn dynamic_texture_requires_staged_pixels_before_draw() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let dynamic = renderer
        .create_dynamic_texture(&mut textures, 2, 2)
        .unwrap();
    let mut canvas = Canvas::new(2, 2).unwrap();
    canvas.sprite(Sprite::new(dynamic.id(), Rect::new(0.0, 0.0, 2.0, 2.0)));
    assert!(renderer.render_to_image(&canvas, &textures).is_err());
    renderer
        .update_dynamic_texture(dynamic, &[9, 8, 7, 255].repeat(4))
        .unwrap();
    assert!(renderer.render_to_image(&canvas, &textures).is_ok());
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn dynamic_texture_uses_nearest_and_linear_sampling() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let dynamic = renderer
        .create_dynamic_texture(&mut textures, 2, 2)
        .unwrap();
    let checker = [
        0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255,
    ];
    let mut nearest_canvas = Canvas::new(8, 8).unwrap();
    let mut sprite = Sprite::new(dynamic.id(), Rect::new(0.0, 0.0, 8.0, 8.0));
    sprite.filter = Some(Filter::Nearest);
    nearest_canvas.sprite(sprite);
    renderer.update_dynamic_texture(dynamic, &checker).unwrap();
    let nearest = renderer
        .render_to_image(&nearest_canvas, &textures)
        .unwrap();

    let mut linear_canvas = Canvas::new(8, 8).unwrap();
    let mut sprite = Sprite::new(dynamic.id(), Rect::new(0.0, 0.0, 8.0, 8.0));
    sprite.filter = Some(Filter::Linear);
    linear_canvas.sprite(sprite);
    renderer.update_dynamic_texture(dynamic, &checker).unwrap();
    let linear = renderer.render_to_image(&linear_canvas, &textures).unwrap();

    let center = (4 * 8 + 4) * 4;
    assert_ne!(
        &nearest[center..center + 4],
        &linear[center..center + 4],
        "linear sampling should blend the checkerboard"
    );
    assert_eq!(&nearest[0..4], &checker[0..4]);
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn dynamic_and_static_textures_compose_in_one_draw_list() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let dynamic = renderer
        .create_dynamic_texture(&mut textures, 2, 2)
        .unwrap();
    let dynamic_two = renderer
        .create_dynamic_texture(&mut textures, 2, 2)
        .unwrap();
    let static_id = textures.insert(Image::new(2, 2, [0, 0, 255, 255].repeat(4)).unwrap());
    let mut canvas = Canvas::new(6, 2).unwrap();
    canvas.sprite(Sprite::new(dynamic.id(), Rect::new(0.0, 0.0, 2.0, 2.0)));
    canvas.sprite(Sprite::new(dynamic_two.id(), Rect::new(2.0, 0.0, 2.0, 2.0)));
    canvas.sprite(Sprite::new(static_id, Rect::new(4.0, 0.0, 2.0, 2.0)));
    let dynamic_pixels = [
        255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
    ];
    let second_pixels = [
        0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255, 0, 255,
    ];
    renderer
        .update_dynamic_texture(dynamic, &dynamic_pixels)
        .unwrap();
    renderer
        .update_dynamic_texture(dynamic_two, &second_pixels)
        .unwrap();
    let pixels = renderer.render_to_image(&canvas, &textures).unwrap();
    assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
    assert_eq!(&pixels[(2 * 4)..(2 * 4) + 4], &[0, 255, 0, 255]);
    assert_eq!(&pixels[(4 * 4)..(4 * 4) + 4], &[0, 0, 255, 255]);
    assert_eq!(
        renderer.stats().texture_upload_bytes,
        48,
        "two 16-byte dynamic uploads plus the first static image upload"
    );
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "native GPU snapshot ownership"]
fn out_of_order_prepared_dynamic_frames_keep_their_own_pixels() {
    use quasar_frame::{Gpu, OffscreenTarget, read_rgba};
    let gpu = Gpu::headless().unwrap();
    let mut state = RenderState2D::new(&gpu).unwrap();
    let mut textures = Textures::default();
    let dynamic = state
        .create_dynamic_texture(&gpu, &mut textures, 2, 2)
        .unwrap();
    let mut canvas = Canvas::new(2, 2).unwrap();
    canvas.sprite(Sprite::new(dynamic.id(), Rect::new(0., 0., 2., 2.)));
    let ta = OffscreenTarget::new(&gpu, 2, 2).unwrap();
    let tb = OffscreenTarget::new(&gpu, 2, 2).unwrap();
    let first = [255, 0, 0, 255].repeat(4);
    let second = [0, 255, 0, 255].repeat(4);
    state.update_dynamic_texture(dynamic, &first).unwrap();
    let a = state
        .prepare(
            &gpu,
            &canvas,
            &textures,
            ta.target(),
            DisplayOptions::default(),
            LoadOp::Clear,
        )
        .unwrap();
    state.update_dynamic_texture(dynamic, &second).unwrap();
    let b = state
        .prepare(
            &gpu,
            &canvas,
            &textures,
            tb.target(),
            DisplayOptions::default(),
            LoadOp::Clear,
        )
        .unwrap();
    state
        .destroy_dynamic_texture(&gpu, &mut textures, dynamic)
        .unwrap();
    state.release(&gpu).unwrap();
    drop(state);
    gpu.queue.submit([b.commands, a.commands]);
    assert_eq!(read_rgba(&gpu, &ta.texture).unwrap(), first);
    assert_eq!(read_rgba(&gpu, &tb.texture).unwrap(), second);
}

#[cfg(feature = "png")]
#[test]
fn png_write_round_trips_rgba() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("framebuffer.png");
    let pixels = [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 128, 10, 11, 12, 255];
    write_png(&path, 2, 2, &pixels).unwrap();
    let image = Image::load_png(&path).unwrap();
    assert_eq!(image.rgba(), &pixels);
    assert!(write_png(&path, 2, 2, &pixels[..4]).is_err());
    let bytes = encode_png(2, 2, &pixels).unwrap();
    assert_eq!(bytes, std::fs::read(&path).unwrap());
    assert!(encode_png(2, 2, &pixels[..4]).is_err());
    assert!(encode_png(0, 2, &[]).is_err());
}

#[test]
fn pixels_come_and_go_without_a_copy() {
    let pixels = vec![7; 16];
    let at = pixels.as_ptr();
    let image = Image::new(2, 2, pixels).unwrap();
    assert_eq!(image.rgba().as_ptr(), at);
    let shared = image.clone();
    let mut own = image.into_rgba();
    own[0] = 1;
    assert_eq!((own[0], shared.rgba()[0]), (1, 7));
    let shared = shared.into_rgba();
    assert_eq!(shared.as_ptr(), at);
}

#[cfg(feature = "png")]
#[test]
fn an_animated_png_is_its_still_picture() {
    let still = [1, 2, 3, 4, 5, 6, 7, 8];
    for separate in [false, true] {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_animated(2, 0).unwrap();
        encoder.set_sep_def_img(separate).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&still).unwrap();
        for frame in 0..1 + u8::from(separate) {
            writer.write_image_data(&[90 + frame; 8]).unwrap();
        }
        writer.finish().unwrap();
        let image = Image::decode_png(&bytes[..]).unwrap();
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(image.rgba(), still);
    }
}

#[cfg(feature = "png")]
#[test]
fn how_large_a_png_may_be_is_up_to_the_game() {
    let read = |bytes: &[u8], max_bytes| {
        let options = PngOptions {
            max_bytes,
            ..PngOptions::default()
        };
        Image::decode_png_with(bytes, options)
    };
    let small = encode_png(2, 2, &[7; 16]).unwrap();
    assert!(read(&small, 16).is_ok());
    let error = read(&small, 15).unwrap_err().to_string();
    assert!(error.contains("2x2") && error.contains("15"), "{error}");
    // Just over 4096 x 4096.
    let (width, height) = (16384, 1025);
    let large = encode_png(width, height, &vec![9; (width * height * 4) as usize]).unwrap();
    assert!(Image::decode_png(&large[..]).is_err());
    let image = read(&large, 128 * 1024 * 1024).unwrap();
    assert_eq!((image.width(), image.height()), (width, height));
    // More than an image can be.
    let mut wide = Vec::new();
    let encoder = png::Encoder::new(&mut wide, 16385, 1);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[0; 16385]).unwrap();
    writer.finish().unwrap();
    assert!(read(&wide, usize::MAX).is_err());
}

#[test]
fn sprite_transforms_match_all_eight_asymmetric_orientations() {
    let mut textures = Textures::default();
    let colors = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
    ];
    let id = textures
        .insert(Image::new(2, 2, colors.into_iter().flatten().collect::<Vec<_>>()).unwrap());
    // Source A B / C D. Transpose first, then H/V in destination coordinates.
    let expected = [
        [0, 1, 2, 3],
        [1, 0, 3, 2],
        [2, 3, 0, 1],
        [3, 2, 1, 0],
        [0, 2, 1, 3],
        [2, 0, 3, 1],
        [1, 3, 0, 2],
        [3, 1, 2, 0],
    ];
    for (bits, pose) in expected.iter().enumerate() {
        let mut canvas = Canvas::new(2, 2).unwrap();
        canvas.sprite_transformed(
            Sprite::new(id, Rect::new(0., 0., 2., 2.)),
            SpriteTransform {
                flip_x: bits & 1 != 0,
                flip_y: bits & 2 != 0,
                transpose: bits & 4 != 0,
            },
        );
        let image = reference::rasterize(&canvas, &textures).unwrap();
        for (pixel, source) in image.as_chunks::<4>().0.iter().zip(*pose) {
            assert_eq!(*pixel, colors[source], "pose {bits}");
        }
    }
}
#[test]
fn atlases_and_animation_boundaries_are_checked() {
    let atlas = SpriteAtlas::grid(TextureId::WHITE, [10, 10], [3, 3], 1, 2).unwrap();
    assert_eq!(atlas.len(), 4);
    assert_eq!(atlas.region(3).unwrap(), Rect::new(6., 6., 3., 3.));
    assert!(atlas.region(4).is_err());
    assert!(SpriteAtlas::grid(TextureId::WHITE, [9, 9], [3, 3], 1, 2).is_err());
    let clip = AnimationClip::new(vec![
        AnimationFrame {
            frame: 4,
            duration_ms: 100,
        },
        AnimationFrame {
            frame: 9,
            duration_ms: 200,
        },
    ])
    .unwrap();
    for (time, frame) in [
        (0, 4),
        (99, 4),
        (100, 9),
        (299, 9),
        (300, 4),
        (u64::MAX, (if u64::MAX % 300 < 100 { 4 } else { 9 })),
    ] {
        assert_eq!(clip.frame_at(time), frame);
    }
    assert!(AnimationClip::new(vec![]).is_err());
    assert!(
        AnimationClip::new(vec![AnimationFrame {
            frame: 0,
            duration_ms: 0
        }])
        .is_err()
    );
}
#[cfg(feature = "png")]
#[test]
fn png_decode_expands_color_types_and_rejects_corruption() {
    for (kind, depth, pixels, expected) in [
        (
            png::ColorType::Rgb,
            png::BitDepth::Eight,
            vec![12, 34, 56],
            vec![12, 34, 56, 255],
        ),
        (
            png::ColorType::Grayscale,
            png::BitDepth::Eight,
            vec![42],
            vec![42, 42, 42, 255],
        ),
        (
            png::ColorType::GrayscaleAlpha,
            png::BitDepth::Eight,
            vec![42, 100],
            vec![42, 42, 42, 100],
        ),
        (
            png::ColorType::Rgba,
            png::BitDepth::Sixteen,
            vec![12, 0, 34, 0, 56, 0, 128, 0],
            vec![12, 34, 56, 128],
        ),
    ] {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(kind);
            encoder.set_depth(depth);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&pixels)
                .unwrap();
        }
        let image = Image::decode_png(std::io::Cursor::new(&bytes)).unwrap();
        assert_eq!(image.rgba(), expected);
        assert!(Image::decode_png(std::io::Cursor::new(&bytes[..bytes.len() / 2])).is_err());
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(vec![10, 20, 30]);
        encoder.set_trns(vec![90]);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[0])
            .unwrap();
    }
    assert_eq!(
        Image::decode_png(std::io::Cursor::new(bytes))
            .unwrap()
            .rgba(),
        [10, 20, 30, 90]
    );
    assert!(Image::decode_png(std::io::Cursor::new(b"invalid")).is_err());
}

#[cfg(feature = "png")]
#[test]
fn png_checksums_are_ignored_only_on_request() {
    let mut good = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut good, 2, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[1, 2, 3, 4, 5, 6, 7, 8])
            .unwrap();
    }
    // A chunk is its length, its name, its data and a checksum.
    let mut chunks = Vec::new();
    let mut at = 8;
    while at < good.len() {
        let length = u32::from_be_bytes(good[at..at + 4].try_into().unwrap()) as usize;
        chunks.push((good[at + 4..at + 8].to_vec(), at + 8 + length));
        at += length + 12;
    }
    let ignoring = |file: &[u8]| {
        let options = PngOptions {
            ignore_checksums: true,
            ..PngOptions::default()
        };
        Image::decode_png_with(file, options)
    };
    for name in [b"IHDR", b"IDAT"] {
        let checksum = chunks.iter().find(|(n, _)| n == name).unwrap().1;
        let mut bad = good.clone();
        bad[checksum] ^= 0xff;
        assert!(Image::decode_png(&bad[..]).is_err());
        let image = ignoring(&bad[..]).unwrap();
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(image.rgba(), [1, 2, 3, 4, 5, 6, 7, 8]);
    }
    // The pixels have a checksum of their own, at the end of their data.
    let pixels = chunks.iter().find(|(n, _)| n == b"IDAT").unwrap().1;
    let mut bad = good.clone();
    bad[pixels - 1] ^= 0xff;
    bad[pixels] ^= 0xff;
    let image = ignoring(&bad[..]).unwrap();
    assert_eq!(image.rgba(), [1, 2, 3, 4, 5, 6, 7, 8]);
    // What can't be read is still an error.
    assert!(ignoring(&good[..pixels - 6]).is_err());
    assert!(ignoring(&b"invalid"[..]).is_err());
}

#[cfg(feature = "png")]
#[test]
fn other_pictures_need_the_pictures_feature() {
    let files = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../quasar-pictures/tests/files"
    );
    let read = Image::load(format!("{files}/quarters.jpg"));
    if cfg!(feature = "pictures") {
        let image = read.unwrap();
        assert_eq!((image.width(), image.height()), (12, 8));
    } else {
        assert!(read.unwrap_err().to_string().contains("quarters.jpg"));
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "native GPU palette and stencil generations"]
fn prepared_palette_generations_and_masks_survive_reverse_submission() {
    use quasar_frame::{Gpu, OffscreenTarget, read_rgba};
    let gpu = Gpu::headless().unwrap();
    let mut state = RenderState2D::new(&gpu).unwrap();
    let mut textures = Textures::default();
    let id = textures.insert(IndexedImage::new(2, 2, [1; 4]).unwrap().image().clone());
    let pa = textures.insert(
        Palette::new(vec![Color::BLACK, Color([255, 0, 0, 255])])
            .unwrap()
            .image(),
    );
    let pb = textures.insert(
        Palette::new(vec![Color::BLACK, Color([0, 0, 255, 255])])
            .unwrap()
            .image(),
    );
    let ta = OffscreenTarget::new(&gpu, 2, 2).unwrap();
    let tb = OffscreenTarget::new(&gpu, 2, 2).unwrap();
    let make = |palette, write| {
        let mut c = Canvas::new(2, 2).unwrap();
        c.set_palette(Some(PaletteBinding {
            texture: palette,
            transparent_index: Some(0),
        }));
        c.set_pixel_state(PixelState {
            reference: if write { 4 } else { 0 },
            write_mask: if write { 4 } else { 0 },
            read_mask: if write { 0 } else { 4 },
            ..Default::default()
        });
        c.sprite(Sprite::new(id, Rect::new(0., 0., 2., 2.)));
        c
    };
    let a = state
        .prepare(
            &gpu,
            &make(pa, true),
            &textures,
            ta.target(),
            DisplayOptions::default(),
            LoadOp::Clear,
        )
        .unwrap();
    assert_eq!(a.stats.texture_upload_bytes, 16 + 1024);
    textures.remove(pa);
    let b = state
        .prepare(
            &gpu,
            &make(pb, true),
            &textures,
            tb.target(),
            DisplayOptions::default(),
            LoadOp::Clear,
        )
        .unwrap();
    assert_eq!(b.stats.texture_upload_bytes, 1024);
    // Releasing renderer caches cannot invalidate already encoded native buffers.
    state.release_targets(&gpu).unwrap();
    gpu.queue.submit([b.commands, a.commands]);
    assert_eq!(
        read_rgba(&gpu, &ta.texture).unwrap(),
        [255, 0, 0, 255].repeat(4)
    );
    assert_eq!(
        read_rgba(&gpu, &tb.texture).unwrap(),
        [0, 0, 255, 255].repeat(4)
    );
    for _ in 0..3 {
        let c = make(pb, false);
        let out = tb
            .render(&gpu, |gpu, target| {
                Ok(vec![
                    state
                        .prepare(
                            gpu,
                            &c,
                            &textures,
                            target,
                            DisplayOptions::default(),
                            LoadOp::Clear,
                        )?
                        .commands,
                ])
            })
            .unwrap();
        assert_eq!(out.rgba, [0, 0, 255, 255].repeat(4));
        assert_eq!(state.stats().texture_upload_bytes, 0);
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "native GPU indexed palette animation reuses dynamic uploads"]
fn dynamic_palette_updates_only_the_small_palette_texture() {
    let mut r = Renderer2D::headless().unwrap();
    let mut t = Textures::default();
    let index = t.insert(
        IndexedImage::new(256, 128, vec![1; 256 * 128])
            .unwrap()
            .image()
            .clone(),
    );
    let dynamic = r.create_dynamic_texture(&mut t, 256, 1).unwrap();
    let mut c = Canvas::new(4, 4).unwrap();
    c.set_palette(Some(PaletteBinding {
        texture: dynamic.id(),
        transparent_index: None,
    }));
    c.sprite(Sprite::new(index, Rect::new(0., 0., 4., 4.)));
    for (frame, color) in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]
        .into_iter()
        .enumerate()
    {
        let p = Palette::new(vec![Color::BLACK, Color(color)])
            .unwrap()
            .image();
        r.update_dynamic_texture(dynamic, p.rgba()).unwrap();
        assert_eq!(r.render_to_image(&c, &t).unwrap(), color.repeat(16));
        assert_eq!(
            r.stats().texture_upload_bytes,
            1024 + if frame == 0 { 256 * 128 * 4 } else { 0 }
        );
    }
    r.render_to_image(&c, &t).unwrap();
    assert_eq!(r.stats().texture_upload_bytes, 0);
    r.destroy_dynamic_texture(&mut t, dynamic).unwrap();
    assert!(r.render_to_image(&c, &t).is_err());
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "native GPU pipeline state and device ownership"]
fn dynamic_effect_values_reuse_pipeline_and_foreign_device_views_return_errors() {
    use quasar_frame::{Gpu, OffscreenTarget};
    let gpu = Gpu::headless().unwrap();
    // Both devices share the native instance; resources may only be bound on their owner.
    let (device, queue) = quasar_frame::block_on(
        gpu.adapter
            .request_device(&vulkanic_gal::DeviceDescriptor::default()),
    )
    .unwrap();
    let foreign = Gpu::from_parts(gpu.instance.clone(), gpu.adapter.clone(), device, queue);
    let mut state = RenderState2D::new(&gpu).unwrap();
    let mut textures = Textures::default();
    let other = quasar_frame::texture_2d(
        &foreign.device,
        "foreign source",
        1,
        1,
        vulkanic_gal::TextureFormat::Rgba8Unorm,
        vulkanic_gal::TextureUsages::TEXTURE_BINDING,
    )
    .unwrap();
    assert!(
        state
            .register_texture(&gpu, &mut textures, &other.create_view(&Default::default()))
            .is_err()
    );
    let target = OffscreenTarget::new(&gpu, 400, 1).unwrap();
    let mut canvas = Canvas::new(400, 1).unwrap();
    for i in 0..400 {
        canvas.set_pixel_state(PixelState {
            reference: (i % 256) as u8,
            alpha_min: (i % 256) as u8,
            exclude_index: Some((i % 200) as u8),
            ..Default::default()
        });
        canvas.rect(Rect::new(i as f32, 0., 1., 1.), [255, 0, 0, 255]);
    }
    let image = target
        .render(&gpu, |gpu, target| {
            Ok(vec![
                state
                    .prepare(
                        gpu,
                        &canvas,
                        &textures,
                        target,
                        DisplayOptions::default(),
                        LoadOp::Clear,
                    )?
                    .commands,
            ])
        })
        .unwrap();
    assert_eq!(image.rgba, [255, 0, 0, 255].repeat(400));
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "native caller-selected device limits"]
fn caller_selected_device_limits_fail_cleanly_before_renderer_allocation() {
    let gpu = Gpu::headless().unwrap();
    let (device, queue) =
        quasar_frame::block_on(gpu.adapter.request_device(&vulkanic_gal::DeviceDescriptor {
            required_limits: vulkanic_gal::Limits::downlevel_webgl2_defaults(),
            ..Default::default()
        }))
        .unwrap();
    let gpu = Gpu::from_parts(gpu.instance, gpu.adapter, device, queue);
    assert_eq!(gpu.device.limits().max_storage_buffers_per_shader_stage, 0);
    assert!(RenderState2D::new(&gpu).is_err());
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "native backend capability and error reporting"]
fn gpu_backend_capability_errors_are_explicit() {
    let gpu = Gpu::headless().unwrap();
    let backend = gpu.adapter.get_info().backend;
    let result = (|| -> GraphicsResult<Vec<u8>> {
        let mut state = RenderState2D::new(&gpu)?;
        let textures = Textures::default();
        let mut canvas = Canvas::new(4, 4).map_err(quasar_frame::error)?;
        canvas.rect(Rect::new(0., 0., 4., 4.), [128, 64, 32, 255]);
        let target = quasar_frame::OffscreenTarget::new(&gpu, 4, 4)?;
        Ok(target
            .render(&gpu, |gpu, target| {
                Ok(vec![
                    state
                        .prepare(
                            gpu,
                            &canvas,
                            &textures,
                            target,
                            DisplayOptions::default(),
                            LoadOp::Clear,
                        )?
                        .commands,
                ])
            })?
            .rgba)
    })();
    match result {
        Ok(rgba) => assert_eq!(rgba, [128, 64, 32, 255].repeat(16)),
        Err(error) => {
            let message = error.to_string();
            assert!(
                backend == vulkanic_gal::Backend::Gl
                    && (message.contains("BUFFER_STORAGE")
                        || message.contains("requires vertex storage buffers")),
                "unexpected native backend error: {message}"
            );
            println!(
                "GLES rendering unavailable: upstream shader storage-buffer capability: {message}"
            );
        }
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "native reusable software framebuffer with padded rows"]
fn framebuffer_presenter_reuses_a_private_image_and_preserves_rgba_updates() {
    let mut presenter =
        FramebufferPresenter::from_renderer(Renderer2D::headless().unwrap(), (3, 5)).unwrap();
    let instance = presenter.renderer.gpu.instance.clone();
    for frame in 0..4 {
        let pixels: Vec<_> = (0..15)
            .flat_map(|i| [(i * 13 + frame) as u8, (frame * 41) as u8, 255, 255])
            .collect();
        assert_eq!(presenter.render_to_image(&pixels).unwrap(), pixels);
        assert_eq!(presenter.stats().texture_upload_bytes, pixels.len());
    }
    assert!(presenter.render_to_image(&[0; 4]).is_err());
    assert_eq!(
        presenter
            .render_to_image(&[12, 34, 56, 255].repeat(15))
            .unwrap(),
        [12, 34, 56, 255].repeat(15)
    );
    presenter.renderer.gpu.wait().unwrap();
    drop(presenter);
    let h = instance.generate_report().unwrap().hub;
    assert_eq!(
        h.buffers.num_kept_from_user
            + h.textures.num_kept_from_user
            + h.texture_views.num_kept_from_user,
        0
    );
}

#[test]
fn composed_canvas_remaps_resources_clips_and_preserves_state() {
    let mut textures = Textures::default();
    let image = textures.insert(Image::new(1, 1, vec![255, 0, 0, 255]).unwrap());
    let mut source = Canvas::new(4, 4).unwrap();
    source.sprite(Sprite::new(image, Rect::new(0., 0., 4., 4.)));
    let mut destination = Canvas::new(12, 12).unwrap();
    destination.set_transform(Transform2D::translation(2., 0.));
    destination
        .append_canvas(
            &source,
            [2., 2.],
            [2., 2.],
            Some(Rect::new(4., 4., 3., 3.)),
            |id| id,
        )
        .unwrap();
    destination.rect(Rect::new(0., 0., 1., 1.), [255, 255, 255, 255]);
    assert_eq!(destination.quads()[0].clip, Rect::new(4., 4., 3., 3.));
    assert_eq!(destination.quads()[1].origin, [2., 0.]);
    let pixels = reference::rasterize(&destination, &textures).unwrap();
    let pixel = |x: usize, y: usize| &pixels[(y * 12 + x) * 4..(y * 12 + x) * 4 + 4];
    assert_eq!(pixel(4, 4), &[255, 0, 0, 255]);
    assert_eq!(pixel(3, 4), &[0, 0, 0, 255]);
    let count = destination.quads().len();
    assert!(
        destination
            .append_canvas(&source, [0., 0.], [-1., 1.], None, |id| id)
            .is_err()
    );
    assert_eq!(destination.quads().len(), count);
}

#[test]
fn drawing_helpers_keep_transform_and_measure_bitmap_text() {
    let mut canvas = Canvas::new(32, 32).unwrap();
    canvas.set_transform(Transform2D::translation(2., 3.));
    canvas.line([0., 0.], [8., 0.], 2., Color::WHITE);
    canvas.polyline(&[[0., 0.], [2., 2.], [4., 0.]], 1., Color::WHITE);
    canvas.outline_rect(Rect::new(1., 1., 8., 8.), 1., Color::WHITE);
    canvas.circle_outline([16., 16.], 4., 8, 1., Color::WHITE);
    canvas.rect(Rect::new(0., 0., 1., 1.), Color::WHITE);
    assert_eq!(canvas.quads().last().unwrap().origin, [2., 3.]);
    assert_eq!(Canvas::bitmap_text_width("", 2.), 0.);
    assert_eq!(Canvas::bitmap_text_width("A B", 2.), 34.);
    canvas.validate(&Textures::default()).unwrap();
}

#[test]
fn composition_remaps_images_and_palettes_and_retains_pixel_state() {
    let mut textures = Textures::default();
    let old_image = textures.insert(Image::new(1, 1, vec![1, 1, 1, 255]).unwrap());
    let new_image = textures.insert(Image::new(1, 1, vec![1, 1, 1, 255]).unwrap());
    let old_palette = textures.insert(Image::new(256, 1, vec![255; 1024]).unwrap());
    let new_palette = textures.insert(Image::new(256, 1, vec![255; 1024]).unwrap());
    let mut source = Canvas::new(2, 2).unwrap();
    source.set_palette(Some(PaletteBinding {
        texture: old_palette,
        transparent_index: Some(0),
    }));
    let pixels = PixelState {
        write_mask: 1,
        ..Default::default()
    };
    source.set_pixel_state(pixels);
    source.sprite(Sprite::new(old_image, Rect::new(0., 0., 2., 2.)));
    let mut dest = Canvas::new(4, 4).unwrap();
    dest.append_canvas(&source, [1., 1.], [1., 1.], None, |id| {
        if id == old_image {
            new_image
        } else if id == old_palette {
            new_palette
        } else {
            id
        }
    })
    .unwrap();
    let quad = &dest.quads()[0];
    assert_eq!(quad.texture, new_image);
    assert_eq!(quad.palette.unwrap().texture, new_palette);
    assert_eq!(quad.pixels, pixels);
    dest.validate(&textures).unwrap();
}
