//! GUI features: corner colours, blend modes, custom passes, exact nearest
//! sampling at GUI scales, and inventory-sized batching numbers.
use crate::*;

fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    pixels[i..i + 4].try_into().unwrap()
}
/// A texture where every texel has a different colour.
fn checker(textures: &mut Textures, width: u32, height: u32) -> TextureId {
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            rgba.extend([
                (x * 37 + y * 11) as u8,
                (y * 53 + x * 7) as u8,
                (x * y * 13 + 101) as u8,
                255,
            ]);
        }
    }
    textures.insert(Image::new(width, height, rgba).unwrap())
}
#[cfg(feature = "gpu")]
fn assert_close(gpu: &[u8], reference: &[u8], tolerance: u8, what: &str) {
    let different: Vec<_> = gpu
        .iter()
        .zip(reference)
        .enumerate()
        .filter(|(_, (a, b))| a.abs_diff(**b) > tolerance)
        .collect();
    assert!(
        different.is_empty(),
        "{what}: {} channels differ; first (index, (gpu, reference)) {:?}",
        different.len(),
        different.first()
    );
}

#[test]
fn reference_gradients_interpolate_corner_colours() {
    let textures = Textures::default();
    let mut canvas = Canvas::new(16, 16).unwrap();
    canvas.vertical_gradient(
        Rect::new(0.0, 0.0, 16.0, 16.0),
        [255, 0, 0, 255],
        [0, 0, 255, 255],
    );
    let pixels = reference::rasterize(&canvas, &textures).unwrap();
    // Row y has v = (y + 0.5) / 16.
    for y in 0..16 {
        let v = (y as f32 + 0.5) / 16.0;
        let expected = [
            (255.0 * (1.0 - v)).round() as u8,
            0,
            (255.0 * v).round() as u8,
            255,
        ];
        for x in 0..16 {
            let got = pixel(&pixels, 16, x, y);
            assert!(
                got.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1),
                "({x},{y}) {got:?} {expected:?}"
            );
        }
    }
    // Four corners: the tint is the corner colour times the quad colour.
    let mut canvas = Canvas::new(2, 2).unwrap();
    canvas.gradient_rect(
        Rect::new(0.0, 0.0, 2.0, 2.0),
        [
            Color([255, 0, 0, 255]),
            Color([0, 255, 0, 255]),
            Color([0, 0, 255, 255]),
            Color([255, 255, 255, 255]),
        ],
    );
    let pixels = reference::rasterize(&canvas, &textures).unwrap();
    // (0.25, 0.75) is below the diagonal: tl * 0.25 + bl * 0.5 + br * 0.25.
    assert_eq!(pixel(&pixels, 2, 0, 1), [128, 64, 191, 255]);
    // (0.75, 0.25) is above it: tl * 0.25 + tr * 0.5 + br * 0.25.
    assert_eq!(pixel(&pixels, 2, 1, 0), [128, 191, 64, 255]);
}

#[test]
fn reference_blend_modes_follow_their_formulas() {
    let textures = Textures::default();
    let dst = [200u8, 100, 50, 255];
    let src = [100u8, 200, 255, 128];
    let run = |mode: BlendMode| {
        let mut canvas = Canvas::new(1, 1).unwrap();
        canvas.clear = Color(dst);
        canvas.set_blend(mode);
        canvas.rect(Rect::new(0.0, 0.0, 1.0, 1.0), src);
        assert_eq!(canvas.quads()[0].blend, mode);
        reference::rasterize(&canvas, &textures).unwrap()
    };
    let a = 128.0 / 255.0;
    let f = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    let mix = |c: usize| f(src[c] as f32 * a + dst[c] as f32 * (1.0 - a));
    assert_eq!(run(BlendMode::Alpha), [mix(0), mix(1), mix(2), 255]);
    assert_eq!(run(BlendMode::Replace), src);
    let add = |c: usize| f(src[c] as f32 * a + dst[c] as f32);
    assert_eq!(run(BlendMode::Additive), [add(0), add(1), add(2), 255]);
    let inv = |c: usize| {
        let (s, d) = (src[c] as f32 / 255.0, dst[c] as f32 / 255.0);
        f((s * (1.0 - d) + d * (1.0 - s)) * 255.0)
    };
    assert_eq!(run(BlendMode::Invert), [inv(0), inv(1), inv(2), 128]);
    let mul = |c: usize| f(src[c] as f32 * dst[c] as f32 / 255.0);
    assert_eq!(run(BlendMode::Multiply), [mul(0), mul(1), mul(2), 255]);
    let pre = |c: usize| f(src[c] as f32 + dst[c] as f32 * (1.0 - a));
    assert_eq!(run(BlendMode::Premultiplied), [pre(0), pre(1), pre(2), 255]);
    let one = |c: usize| f(src[c] as f32 + dst[c] as f32);
    assert_eq!(run(BlendMode::AddOne), [one(0), one(1), one(2), 255]);
    let glint = |c: usize| f(src[c] as f32 * src[c] as f32 / 255.0 + dst[c] as f32);
    assert_eq!(
        run(BlendMode::AddSourceColor),
        [glint(0), glint(1), glint(2), 255]
    );
    let vignette = |c: usize| f(dst[c] as f32 * (1.0 - src[c] as f32 / 255.0));
    assert_eq!(
        run(BlendMode::InverseModulate),
        [vignette(0), vignette(1), vignette(2), 255]
    );
    // Weighted by alpha: half of the way to what an opaque colour does.
    let half = |full: f32, c: usize| f(full * a + dst[c] as f32 * (1.0 - a));
    let inverted = |c: usize| {
        let (s, d) = (src[c] as f32 / 255.0, dst[c] as f32 / 255.0);
        half((s * (1.0 - d) + d * (1.0 - s)) * 255.0, c)
    };
    assert_eq!(
        run(BlendMode::InvertAlpha),
        [inverted(0), inverted(1), inverted(2), 255]
    );
    let darkened = |c: usize| half(src[c] as f32 * dst[c] as f32 / 255.0, c);
    assert_eq!(
        run(BlendMode::MultiplyAlpha),
        [darkened(0), darkened(1), darkened(2), 255]
    );
    // Custom factors: a named preset written out gives the same pixels, and
    // operations other than Add work.
    let alpha = BlendMode::Alpha.factors().unwrap();
    assert_eq!(run(BlendMode::Custom(alpha)), run(BlendMode::Alpha));
    let max = BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::Max,
    };
    let sub = BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: BlendFactor::One,
        operation: BlendOperation::ReverseSubtract,
    };
    assert_eq!(
        run(BlendMode::Custom(BlendFactors {
            color: max,
            alpha: sub
        })),
        [200, 200, 255, 127]
    );
    // White inverts to its complement: the crosshair case.
    let mut canvas = Canvas::new(1, 1).unwrap();
    canvas.clear = Color(dst);
    canvas.set_blend(BlendMode::Invert);
    canvas.rect(Rect::new(0.0, 0.0, 1.0, 1.0), Color::WHITE);
    assert_eq!(
        reference::rasterize(&canvas, &textures).unwrap(),
        [55, 155, 205, 255]
    );
}

#[test]
fn custom_passes_keep_order_clip_and_transform() {
    let textures = Textures::default();
    let mut canvas = Canvas::new(8, 4).unwrap();
    canvas.rect(Rect::new(0.0, 0.0, 8.0, 4.0), [255, 0, 0, 255]);
    canvas.set_transform(Transform2D::translation(2.0, 1.0));
    canvas.set_clip(Some(Rect::new(1.0, 0.0, 4.0, 4.0)));
    canvas.custom_pass(42);
    canvas.set_clip(None);
    canvas.set_transform(Transform2D::IDENTITY);
    canvas.rect(Rect::new(0.0, 0.0, 2.0, 4.0), [0, 255, 0, 255]);
    canvas.custom_pass(43);
    let passes = canvas.custom_passes();
    assert_eq!((passes[0].key, passes[0].at), (42, 1));
    assert_eq!(passes[0].clip, Rect::new(1.0, 0.0, 4.0, 4.0));
    assert_eq!(passes[0].transform.point([0.0, 0.0]), [2.0, 1.0]);
    assert_eq!((passes[1].key, passes[1].at), (43, 2));
    let mut seen = Vec::new();
    let pixels = reference::rasterize_with_passes(&canvas, &textures, Filter::Nearest, |p, px| {
        seen.push(p.key);
        if p.key == 42 {
            // Fill the clip with blue, as a native pass would.
            for y in 0..4u32 {
                for x in 1..5u32 {
                    let i = ((y * 8 + x) * 4) as usize;
                    px[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
                }
            }
        }
    })
    .unwrap();
    assert_eq!(seen, [42, 43]);
    // Under the green rect, blue pass, then red outside the clip.
    let row: Vec<_> = (0..8)
        .map(|x| pixel(&pixels, 8, x, 0)[..3].to_vec())
        .collect();
    assert_eq!(
        row,
        [
            [0, 255, 0],
            [0, 255, 0],
            [0, 0, 255],
            [0, 0, 255],
            [0, 0, 255],
            [255, 0, 0],
            [255, 0, 0],
            [255, 0, 0]
        ]
    );
    // Composition offsets pass positions and maps clip and transform.
    let mut outer = Canvas::new(32, 32).unwrap();
    outer.rect(Rect::new(0.0, 0.0, 1.0, 1.0), Color::WHITE);
    outer
        .append_canvas(&canvas, [10.0, 20.0], [2.0, 2.0], None, |id| id)
        .unwrap();
    let pass = outer.custom_passes()[0];
    assert_eq!(pass.at, 2);
    assert_eq!(pass.clip, Rect::new(12.0, 20.0, 8.0, 8.0));
    assert_eq!(pass.transform.point([0.0, 0.0]), [14.0, 22.0]);
    assert_eq!(pass.transform.point([1.0, 0.0]), [16.0, 22.0]);
}

/// Logical sprite positions and GUI scales Minecraft uses (1-4, and the
/// fractional scales item and text scaling produce).
#[cfg(feature = "gpu")]
const SCALES: [f32; 9] = [1.0, 2.0, 3.0, 4.0, 1.5, 2.5, 0.5, 0.75, 1.25];
fn gui_scale_canvas(textures: &mut Textures, scale: f32) -> (Canvas, TextureId) {
    // A 64x16 atlas of four 16x16 sprites; sprites must not bleed.
    let atlas = checker(textures, 64, 16);
    let mut canvas = Canvas::new(160, 96).unwrap();
    canvas.clear = Color([10, 20, 30, 255]);
    canvas.set_transform(Transform2D::scale(scale, scale));
    for (i, (x, y)) in [(1.0, 1.0), (19.0, 1.0), (1.0, 19.5), (20.25, 21.0)]
        .into_iter()
        .enumerate()
    {
        let mut sprite = Sprite::new(atlas, Rect::new(x, y, 16.0, 16.0));
        sprite.source = Some(Rect::new(i as f32 * 16.0, 0.0, 16.0, 16.0));
        canvas.sprite(sprite);
    }
    // A 9-slice style stretched edge and a sub-texel source.
    let mut sprite = Sprite::new(atlas, Rect::new(40.0, 1.0, 20.0, 4.0));
    sprite.source = Some(Rect::new(17.0, 3.0, 5.0, 1.0));
    canvas.sprite(sprite);
    (canvas, atlas)
}

#[test]
fn reference_integer_gui_scales_copy_texels_exactly() {
    for scale in [1u32, 2, 3, 4] {
        let mut textures = Textures::default();
        let (canvas, atlas) = gui_scale_canvas(&mut textures, scale as f32);
        let image = textures.get(atlas).unwrap().clone();
        let pixels = reference::rasterize(&canvas, &textures).unwrap();
        // Sprite 1 (source x 16) at logical (19, 1).
        for ty in 0..16 {
            for tx in 0..16 {
                let i = ((ty * 64 + 16 + tx) * 4) as usize;
                let texel: [u8; 4] = image.rgba()[i..i + 4].try_into().unwrap();
                for sy in 0..scale {
                    for sx in 0..scale {
                        let x = (19 + tx) * scale + sx;
                        let y = (1 + ty) * scale + sy;
                        assert_eq!(
                            pixel(&pixels, 160, x, y),
                            texel,
                            "scale {scale} ({tx},{ty})"
                        );
                    }
                }
            }
        }
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_nearest_sampling_matches_reference_exactly_at_gui_scales() {
    let mut renderer = Renderer2D::headless().unwrap();
    for scale in SCALES {
        let mut textures = Textures::default();
        let (canvas, _) = gui_scale_canvas(&mut textures, scale);
        let expected = reference::rasterize(&canvas, &textures).unwrap();
        let pixels = renderer.render_to_image(&canvas, &textures).unwrap();
        assert_close(&pixels, &expected, 0, &format!("GUI scale {scale}"));
    }
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_gradients_and_blend_modes_match_reference() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let atlas = checker(&mut textures, 8, 8);
    let mut canvas = Canvas::new(96, 64).unwrap();
    canvas.clear = Color([30, 60, 90, 255]);
    canvas.sprite(Sprite::new(atlas, Rect::new(0.0, 0.0, 96.0, 64.0)));
    // Tooltip-style background and border gradients.
    canvas.vertical_gradient(
        Rect::new(4.0, 4.0, 40.0, 24.0),
        [16, 0, 16, 240],
        [16, 0, 16, 240],
    );
    canvas.vertical_gradient(
        Rect::new(4.0, 4.0, 1.0, 24.0),
        [80, 0, 255, 80],
        [40, 0, 127, 80],
    );
    canvas.gradient_rect(
        Rect::new(48.0, 4.0, 44.0, 26.0),
        [
            Color([255, 0, 0, 255]),
            Color([0, 255, 0, 200]),
            Color([0, 0, 255, 128]),
            Color([255, 255, 255, 64]),
        ],
    );
    // A tinted, rotated sprite with corner colours.
    canvas.set_transform(Transform2D::rotation(0.3).then(Transform2D::translation(20.0, 34.0)));
    let mut sprite = Sprite::new(atlas, Rect::new(0.0, 0.0, 20.0, 14.0));
    sprite.tint = Color([255, 200, 255, 230]);
    canvas.sprite_with_corners(
        sprite,
        [
            Color::WHITE,
            Color([255, 0, 0, 255]),
            Color([0, 255, 0, 255]),
            Color([0, 0, 255, 128]),
        ],
    );
    canvas.set_transform(Transform2D::IDENTITY);
    for (i, mode) in [
        BlendMode::Replace,
        BlendMode::Additive,
        BlendMode::Invert,
        BlendMode::Multiply,
        BlendMode::Alpha,
        BlendMode::Premultiplied,
        BlendMode::AddOne,
        BlendMode::AddSourceColor,
        BlendMode::InverseModulate,
        BlendMode::InvertAlpha,
        BlendMode::MultiplyAlpha,
        BlendMode::Custom(BlendFactors {
            color: BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::One,
                operation: BlendOperation::ReverseSubtract,
            },
            alpha: BlendComponent::add(BlendFactor::Zero, BlendFactor::One),
        }),
    ]
    .into_iter()
    .enumerate()
    {
        canvas.set_blend(mode);
        let x = 1.0 + i as f32 * 8.0;
        canvas.rect(Rect::new(x, 34.0, 7.0, 12.0), [200, 120, 40, 160]);
        canvas.vertical_gradient(
            Rect::new(x, 48.0, 7.0, 12.0),
            [255, 255, 255, 255],
            [20, 220, 90, 90],
        );
    }
    let expected = reference::rasterize(&canvas, &textures).unwrap();
    let pixels = renderer.render_to_image(&canvas, &textures).unwrap();
    // Vertex colour interpolation precision is up to the GPU, so allow
    // 2/255 (one rounding each for the interpolated tint and the blend).
    assert_close(&pixels, &expected, 2, "gradients and blend modes");
    // Blend mode changes split batches but never reorder draws.
    assert_eq!(renderer.stats().quads, canvas.quads().len());
}

/// A soft disc: opaque inside, clear outside.
fn disc(textures: &mut Textures, size: u32) -> TextureId {
    let middle = size as f32 / 2.0;
    let texels = (0..size * size).flat_map(|i| {
        let (x, y) = ((i % size) as f32 + 0.5, (i / size) as f32 + 0.5);
        let away = (x - middle).hypot(y - middle);
        [9, 9, 9, ((middle - away).clamp(0.0, 1.0) * 255.0) as u8]
    });
    textures.insert(Image::new(size, size, texels.collect::<Vec<_>>()).unwrap())
}

#[test]
fn a_mask_shows_what_its_picture_covers() {
    let mut textures = Textures::default();
    let disc = disc(&mut textures, 16);
    let mut canvas = Canvas::new(32, 32).unwrap();
    canvas.clear = Color([10, 20, 30, 255]);
    let mask = Mask {
        texture: disc,
        destination: Rect::new(8.0, 8.0, 16.0, 16.0),
        source: None,
    };
    canvas.set_mask(Some(mask));
    let placed = canvas.mask();
    let all = Rect::new(0.0, 0.0, 32.0, 32.0);
    canvas.rect(all, [255, 0, 0, 255]);
    canvas.set_mask(None);
    canvas.rect(Rect::new(0.0, 0.0, 2.0, 2.0), [0, 255, 0, 255]);
    let pixels = reference::rasterize(&canvas, &textures).unwrap();
    let back = [10, 20, 30, 255];
    assert_eq!(pixel(&pixels, 32, 16, 16), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, 32, 8, 8), back, "the disc's corner");
    assert_eq!(pixel(&pixels, 32, 4, 16), back, "outside the picture");
    assert_eq!(pixel(&pixels, 32, 1, 1), [0, 255, 0, 255], "not masked");

    // The mask stays where the transform put it, what it shows turns.
    canvas.restore_mask(placed);
    canvas.set_transform(Transform2D::rotation(1.0));
    canvas.rect(all, Color::WHITE);
    let quad = canvas.quads().last().unwrap();
    assert_eq!(quad.mask, placed);
    assert_eq!(canvas.masks().last().unwrap().origin, [8.0, 8.0]);

    // In every mode, no trace is left outside, and full strength inside.
    let factors = BlendMode::Alpha.factors().unwrap();
    for mode in [
        BlendMode::Alpha,
        BlendMode::Replace,
        BlendMode::Additive,
        BlendMode::Invert,
        BlendMode::Multiply,
        BlendMode::InvertAlpha,
        BlendMode::MultiplyAlpha,
        BlendMode::Premultiplied,
        BlendMode::AddOne,
        BlendMode::AddSourceColor,
        BlendMode::InverseModulate,
        BlendMode::Custom(factors),
    ] {
        let draw = |mask: Option<Mask>| {
            let mut canvas = Canvas::new(32, 32).unwrap();
            canvas.clear = Color(back);
            canvas.set_mask(mask);
            canvas.set_blend(mode);
            canvas.rect(all, [200, 120, 40, 160]);
            reference::rasterize(&canvas, &textures).unwrap()
        };
        let (masked, plain) = (draw(Some(mask)), draw(None));
        assert_eq!(pixel(&masked, 32, 8, 8), back, "{mode:?}");
        assert_eq!(pixel(&masked, 32, 2, 2), back, "{mode:?}");
        let inside = pixel(&masked, 32, 16, 16);
        assert_eq!(inside, pixel(&plain, 32, 16, 16), "{mode:?}");
    }

    let mut wrong = Canvas::new(4, 4).unwrap();
    wrong.set_mask(Some(Mask {
        source: Some(Rect::new(8.0, 0.0, 16.0, 16.0)),
        ..mask
    }));
    wrong.rect(all, Color::WHITE);
    assert!(wrong.validate(&textures).is_err());
}

#[test]
fn appended_canvases_bring_their_masks() {
    let mut textures = Textures::default();
    let disc = disc(&mut textures, 16);
    let mask = |x: f32| Mask {
        texture: disc,
        destination: Rect::new(x, 0.0, 4.0, 4.0),
        source: None,
    };
    let mut part = Canvas::new(8, 8).unwrap();
    part.rect(Rect::new(0.0, 0.0, 8.0, 8.0), Color::WHITE);
    part.set_mask(Some(mask(2.0)));
    part.rect(Rect::new(0.0, 0.0, 8.0, 8.0), Color::WHITE);
    let mut whole = Canvas::new(32, 32).unwrap();
    whole.set_mask(Some(mask(20.0)));
    whole
        .append_canvas(&part, [10.0, 0.0], [2.0, 2.0], None, |id| id)
        .unwrap();
    let origins: Vec<_> = whole
        .quads()
        .iter()
        .map(|q| whole.masks()[q.mask.unwrap().0 as usize].origin)
        .collect();
    assert_eq!(origins, [[20.0, 0.0], [14.0, 0.0]]);
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_masks_match_reference() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let atlas = checker(&mut textures, 8, 8);
    let round = disc(&mut textures, 16);
    let ramp = CoverageImage::new(8, 1, (0..8).map(|i| i * 36).collect::<Vec<u8>>()).unwrap();
    let ramp = textures.insert_coverage(ramp);
    let mut canvas = Canvas::new(96, 64).unwrap();
    canvas.clear = Color([30, 60, 90, 255]);
    canvas.sprite(Sprite::new(atlas, Rect::new(0.0, 0.0, 96.0, 64.0)));
    let modes = [
        BlendMode::Alpha,
        BlendMode::Replace,
        BlendMode::Additive,
        BlendMode::Invert,
        BlendMode::Multiply,
        BlendMode::InvertAlpha,
        BlendMode::MultiplyAlpha,
        BlendMode::Premultiplied,
        BlendMode::AddOne,
        BlendMode::AddSourceColor,
        BlendMode::InverseModulate,
    ];
    for (i, mode) in modes.into_iter().enumerate() {
        let (x, y) = ((i % 6) as f32 * 16.0, (i / 6) as f32 * 20.0);
        canvas.set_blend(mode);
        // The mask is upright, what it shows is turned; then the other way.
        let turned = Transform2D::rotation(0.4).then(Transform2D::translation(x + 4.0, y));
        let place = Transform2D::translation(x, y);
        let (first, second) = if i % 2 == 0 {
            (place, turned)
        } else {
            (turned, place)
        };
        canvas.set_transform(first);
        canvas.set_mask(Some(Mask {
            texture: round,
            destination: Rect::new(0.0, 0.0, 15.0, 19.0),
            source: (i % 3 == 0).then_some(Rect::new(0.0, 0.0, 16.0, 8.0)),
        }));
        canvas.set_transform(second);
        let mut sprite = Sprite::new(atlas, Rect::new(0.0, 0.0, 16.0, 16.0));
        sprite.tint = Color([220, 160, 90, 200]);
        canvas.sprite(sprite);
        canvas.rect(Rect::new(3.0, 6.0, 9.0, 9.0), [120, 200, 40, 160]);
    }
    canvas.set_blend(BlendMode::Alpha);
    canvas.set_transform(Transform2D::IDENTITY);
    canvas.set_mask(Some(Mask {
        texture: ramp,
        destination: Rect::new(4.0, 44.0, 80.0, 16.0),
        source: None,
    }));
    canvas.rect(Rect::new(0.0, 40.0, 96.0, 24.0), Color::WHITE);
    canvas.set_mask(None);
    canvas.rect(Rect::new(90.0, 60.0, 4.0, 4.0), [255, 0, 255, 255]);
    let expected = reference::rasterize(&canvas, &textures).unwrap();
    let pixels = renderer.render_to_image(&canvas, &textures).unwrap();
    assert_close(&pixels, &expected, 2, "masks");
}

/// A pipeline that fills the scissor with one colour, standing in for a
/// caller's native pass (an item model, a player preview, a blur).
#[cfg(feature = "gpu")]
fn fill_pipeline(gpu: &Gpu, format: vulkanic_gal::TextureFormat) -> vulkanic_gal::RenderPipeline {
    use vulkanic_gal as g;
    let shader = gpu.device.create_shader_module(g::ShaderModuleDescriptor {
        label: Some("fill"),
        source: g::ShaderSource::Wgsl(
            "@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                let p = vec2(f32((i << 1u) & 2u), f32(i & 2u));
                return vec4(p * 2. - 1., 0., 1.);
            }
            @fragment fn f() -> @location(0) vec4<f32> { return vec4(1., 0., 1., 1.); }"
                .into(),
        ),
    });
    gpu.device
        .create_render_pipeline(&g::RenderPipelineDescriptor {
            label: Some("fill"),
            layout: None,
            vertex: g::VertexState {
                module: &shader,
                entry_point: Some("v"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(g::FragmentState {
                module: &shader,
                entry_point: Some("f"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        })
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_custom_passes_draw_between_quads_with_clip_and_masks() {
    use vulkanic_gal as g;
    let mut renderer = Renderer2D::headless().unwrap();
    let textures = Textures::default();
    let mut canvas = Canvas::new(48, 32).unwrap();
    canvas.clear = Color([0, 0, 0, 255]);
    // Mask writer before the pass, mask reader after it: the stencil must
    // survive the pass.
    canvas.set_pixel_state(PixelState {
        write_mask: 1,
        reference: 1,
        ..Default::default()
    });
    canvas.rect(Rect::new(0.0, 0.0, 24.0, 32.0), [255, 0, 0, 255]);
    canvas.set_pixel_state(PixelState::default());
    canvas.set_clip(Some(Rect::new(4.5, 4.0, 16.0, 8.0)));
    canvas.set_transform(Transform2D::translation(4.5, 4.0));
    canvas.custom_pass(1);
    canvas.set_transform(Transform2D::IDENTITY);
    canvas.set_clip(None);
    // The item count on top of the item.
    canvas.rect(Rect::new(14.0, 8.0, 10.0, 10.0), [255, 255, 0, 255]);
    canvas.set_clip(Some(Rect::new(30.0, 20.0, 12.0, 8.0)));
    canvas.custom_pass(2);
    canvas.set_clip(None);
    canvas.set_pixel_state(PixelState {
        read_mask: 1,
        reference: 1,
        ..Default::default()
    });
    canvas.rect(Rect::new(0.0, 24.0, 48.0, 4.0), [0, 255, 255, 255]);
    let expected =
        reference::rasterize_with_passes(&canvas, &textures, Filter::Nearest, |p, px| {
            let clip = p.clip.bounds();
            for y in 0..32u32 {
                for x in 0..48u32 {
                    let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                    if cx >= clip[0] && cy >= clip[1] && cx < clip[2] && cy < clip[3] {
                        let i = ((y * 48 + x) * 4) as usize;
                        px[i..i + 4].copy_from_slice(&[255, 0, 255, 255]);
                    }
                }
            }
        })
        .unwrap();
    let pipeline = fill_pipeline(&renderer.gpu, g::TextureFormat::Rgba8Unorm);
    let mut keys = Vec::new();
    let pixels = renderer
        .render_to_image_with(&canvas, &textures, &mut |ctx| {
            keys.push(ctx.pass.key);
            if ctx.pass.key == 1 {
                assert_eq!(ctx.local_to_target().point([0.0, 0.0]), [4.5, 4.0]);
                assert_eq!(ctx.scissor(), Some((4, 4, 16, 8)));
            }
            let Some((x, y, w, h)) = ctx.scissor() else {
                return Ok(());
            };
            let mut pass = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
                label: Some("custom"),
                color_attachments: &[Some(g::RenderPassColorAttachment {
                    view: &ctx.target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: g::Operations {
                        load: g::LoadOp::Load,
                        store: g::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_scissor_rect(x, y, w, h);
            pass.draw(0..3, 0..1);
            Ok(())
        })
        .unwrap();
    assert_eq!(keys, [1, 2]);
    assert_close(&pixels, &expected, 0, "custom passes");
}

/// A Minecraft-sized inventory screen at GUI scale 2 (854x480 window):
/// dimmed background, container panels, creative tabs, 180 item slots with
/// counts (shadowed glyphs) and durability bars, recipe-book buttons, a
/// long tooltip and chat lines. Textures: GUI sprite atlas, item/block
/// atlas, font page and the built-in white texture. `grouped` draws every
/// slot's item first and all counts after, which is valid when slots do
/// not overlap; otherwise items and counts alternate, Minecraft's order.
fn inventory_screen(textures: &mut Textures, grouped: bool) -> Canvas {
    let gui = checker(textures, 256, 256);
    let items = checker(textures, 512, 512);
    let font = checker(textures, 128, 128);
    let mut canvas = Canvas::new(854, 480).unwrap();
    canvas.set_transform(Transform2D::scale(2.0, 2.0));
    let glyph = |canvas: &mut Canvas, x: f32, y: f32, c: u8, color: [u8; 4]| {
        let mut sprite = Sprite::new(font, Rect::new(x, y, 5.0, 8.0));
        sprite.source = Some(Rect::new(
            f32::from(c % 16) * 8.0,
            f32::from(c / 16 % 16) * 8.0,
            5.0,
            8.0,
        ));
        sprite.tint = Color(color);
        canvas.sprite(sprite);
    };
    let text = |canvas: &mut Canvas, x: f32, y: f32, s: &str| {
        for (i, c) in s.bytes().enumerate() {
            // Shadow, then the glyph (Minecraft's drawString with shadow).
            glyph(
                canvas,
                x + i as f32 * 6.0 + 1.0,
                y + 1.0,
                c,
                [63, 63, 63, 255],
            );
            glyph(canvas, x + i as f32 * 6.0, y, c, [255, 255, 255, 255]);
        }
    };
    let gui_sprite = |canvas: &mut Canvas, r: Rect, sx: f32, sy: f32| {
        let mut sprite = Sprite::new(gui, r);
        sprite.source = Some(Rect::new(
            sx,
            sy,
            r.width.min(256.0 - sx),
            r.height.min(256.0 - sy),
        ));
        canvas.sprite(sprite);
    };
    canvas.vertical_gradient(
        Rect::new(0.0, 0.0, 427.0, 240.0),
        [16, 16, 16, 192],
        [16, 16, 16, 208],
    );
    // Container panel as a 9-slice, plus the recipe-book panel.
    for (px, py) in [(125.0, 37.0), (-22.0, 37.0)] {
        for (i, (w, h)) in [
            (4.0, 4.0),
            (168.0, 4.0),
            (4.0, 4.0),
            (4.0, 158.0),
            (168.0, 158.0),
            (4.0, 158.0),
            (4.0, 4.0),
            (168.0, 4.0),
            (4.0, 4.0),
        ]
        .into_iter()
        .enumerate()
        {
            let x = px + [0.0, 4.0, 172.0][i % 3];
            let y = py + [0.0, 4.0, 162.0][i / 3];
            gui_sprite(
                &mut canvas,
                Rect::new(x, y, w, h),
                (i % 3) as f32 * 8.0,
                (i / 3) as f32 * 8.0,
            );
        }
    }
    // Creative tabs: tab sprite, then its icon.
    for i in 0..14 {
        let x = 125.0 + (i % 7) as f32 * 26.0;
        let y = if i < 7 { 9.0 } else { 199.0 };
        gui_sprite(&mut canvas, Rect::new(x, y, 26.0, 32.0), 0.0, 32.0);
        let mut icon = Sprite::new(items, Rect::new(x + 5.0, y + 9.0, 16.0, 16.0));
        icon.source = Some(Rect::new((i * 16) as f32, 0.0, 16.0, 16.0));
        canvas.sprite(icon);
    }
    let slots: Vec<(f32, f32, usize)> = (0..180)
        .map(|i| {
            let (panel, j) = (i / 90, i % 90);
            let x = if panel == 0 { 133.0 } else { -14.0 } + (j % 9) as f32 * 18.0;
            (x, 50.0 + (j / 9) as f32 * 14.5, i)
        })
        .collect();
    let item = |canvas: &mut Canvas, (x, y, i): (f32, f32, usize)| {
        let mut icon = Sprite::new(items, Rect::new(x, y, 16.0, 16.0));
        icon.source = Some(Rect::new(
            (i % 32 * 16) as f32,
            (i / 32 * 16) as f32,
            16.0,
            16.0,
        ));
        canvas.sprite(icon);
    };
    let decorations = |canvas: &mut Canvas, (x, y, i): (f32, f32, usize)| {
        if i % 2 == 0 {
            text(canvas, x + 6.0, y + 9.0, &format!("{}", 10 + i % 54));
        }
        if i % 6 == 1 {
            canvas.rect(Rect::new(x + 2.0, y + 13.0, 13.0, 2.0), [0, 0, 0, 255]);
            canvas.rect(Rect::new(x + 2.0, y + 13.0, 9.0, 1.0), [80, 255, 0, 255]);
        }
    };
    if grouped {
        slots.iter().for_each(|s| item(&mut canvas, *s));
        slots.iter().for_each(|s| decorations(&mut canvas, *s));
    } else {
        for s in &slots {
            item(&mut canvas, *s);
            decorations(&mut canvas, *s);
        }
    }
    // Hovered slot highlight.
    canvas.vertical_gradient(
        Rect::new(133.0, 50.0, 16.0, 16.0),
        [255, 255, 255, 128],
        [255, 255, 255, 128],
    );
    // Recipe-book buttons: button, then result icon.
    for i in 0..40 {
        let (x, y) = (-200.0 + (i % 5) as f32 * 25.0, 30.0 + (i / 5) as f32 * 25.0);
        gui_sprite(
            &mut canvas,
            Rect::new(x.max(0.0), y, 25.0, 25.0),
            29.0,
            206.0,
        );
        item(&mut canvas, (x.max(0.0) + 4.0, y + 4.0, i * 3));
    }
    // A long tooltip: gradient background and border, then 30 lines.
    let (tx, ty, tw, th) = (190.0, 20.0, 236.0, 300.0);
    canvas.vertical_gradient(
        Rect::new(tx - 3.0, ty - 4.0, tw + 6.0, 1.0),
        [16, 0, 16, 240],
        [16, 0, 16, 240],
    );
    canvas.vertical_gradient(
        Rect::new(tx - 3.0, ty + th + 3.0, tw + 6.0, 1.0),
        [16, 0, 16, 240],
        [16, 0, 16, 240],
    );
    canvas.vertical_gradient(
        Rect::new(tx - 3.0, ty - 3.0, tw + 6.0, th + 6.0),
        [16, 0, 16, 240],
        [16, 0, 16, 240],
    );
    canvas.vertical_gradient(
        Rect::new(tx - 4.0, ty - 3.0, 1.0, th + 6.0),
        [16, 0, 16, 240],
        [16, 0, 16, 240],
    );
    canvas.vertical_gradient(
        Rect::new(tx + tw + 3.0, ty - 3.0, 1.0, th + 6.0),
        [16, 0, 16, 240],
        [16, 0, 16, 240],
    );
    canvas.vertical_gradient(
        Rect::new(tx - 3.0, ty - 2.0, 1.0, th + 4.0),
        [80, 0, 255, 80],
        [40, 0, 127, 80],
    );
    canvas.vertical_gradient(
        Rect::new(tx + tw + 2.0, ty - 2.0, 1.0, th + 4.0),
        [80, 0, 255, 80],
        [40, 0, 127, 80],
    );
    canvas.vertical_gradient(
        Rect::new(tx - 3.0, ty - 3.0, tw + 6.0, 1.0),
        [80, 0, 255, 80],
        [80, 0, 255, 80],
    );
    canvas.vertical_gradient(
        Rect::new(tx - 3.0, ty + th + 2.0, tw + 6.0, 1.0),
        [40, 0, 127, 80],
        [40, 0, 127, 80],
    );
    for line in 0..30 {
        text(
            &mut canvas,
            tx,
            ty + line as f32 * 10.0,
            "Enchanted Netherite Sword of Sharpness",
        );
    }
    // Chat.
    for line in 0..10 {
        text(
            &mut canvas,
            2.0,
            140.0 + line as f32 * 9.0,
            "<Player> the quick brown fox jumps over",
        );
    }
    canvas
}

#[test]
fn inventory_screen_is_several_thousand_quads() {
    let mut textures = Textures::default();
    let canvas = inventory_screen(&mut textures, false);
    assert!(canvas.quads().len() > 3500, "{}", canvas.quads().len());
    canvas.validate(&textures).unwrap();
}

/// Batching numbers for an inventory-sized screen. Prints quads, batches,
/// instance bytes and CPU preparation time; run with `--nocapture`.
#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored --nocapture"]
fn gpu_inventory_screen_batching_numbers() {
    let mut renderer = Renderer2D::headless().unwrap();
    for grouped in [false, true] {
        let mut textures = Textures::default();
        let canvas = inventory_screen(&mut textures, grouped);
        let image = renderer.render_to_image(&canvas, &textures).unwrap();
        // The GPU frame must still match the reference.
        let expected = reference::rasterize(&canvas, &textures).unwrap();
        assert_close(&image, &expected, 2, "inventory screen");
        let target = quasar_frame::OffscreenTarget::new(&renderer.gpu, 854, 480).unwrap();
        let options = renderer.options();
        let frames = 200;
        let start = std::time::Instant::now();
        let mut stats = RenderStats::default();
        let mut prepare = std::time::Duration::ZERO;
        for _ in 0..frames {
            let begin = std::time::Instant::now();
            let prepared = renderer
                .state
                .prepare(
                    &renderer.gpu,
                    &canvas,
                    &textures,
                    target.target(),
                    options,
                    LoadOp::Clear,
                )
                .unwrap();
            prepare += begin.elapsed();
            stats = prepared.stats;
            renderer.gpu.queue.submit([prepared.commands]);
        }
        let _ = renderer
            .gpu
            .device
            .poll(vulkanic_gal::PollType::wait_indefinitely());
        let per_frame = start.elapsed() / frames;
        println!(
            "inventory ({}): {} quads, {} batches, {} instance bytes, CPU prepare {:?}, whole frame {:?} ({})",
            if grouped {
                "items then counts"
            } else {
                "Minecraft order"
            },
            stats.quads,
            stats.batches,
            stats.geometry_upload_bytes,
            prepare / frames,
            per_frame,
            renderer.device_name(),
        );
        assert_eq!(stats.geometry_upload_bytes, stats.quads * 96);
        assert!(stats.batches < stats.quads / 4, "{stats:?}");
        assert_eq!(stats.texture_upload_bytes, 0, "atlases upload once");
    }
}

/// Fractional and minified sprites, the cases where sampler parity matters.
fn sampled_scene(textures: &mut Textures, filter: Filter) -> Canvas {
    let atlas = checker(textures, 16, 16);
    let mut canvas = Canvas::new(64, 64).unwrap();
    let mut sprite = Sprite::new(atlas, Rect::new(3.3, 2.7, 23.4, 17.9));
    sprite.filter = Some(filter);
    canvas.sprite(sprite);
    let mut sprite = Sprite::new(atlas, Rect::new(30.0, 30.0, 7.0, 7.0));
    sprite.filter = Some(filter);
    canvas.sprite(sprite);
    canvas
}

#[test]
fn nearest_sampled_takes_the_texel_under_the_coordinate() {
    let mut textures = Textures::default();
    let canvas = sampled_scene(&mut textures, Filter::NearestSampled);
    let pixels = reference::rasterize(&canvas, &textures).unwrap();
    let atlas = textures.get(canvas.quads()[0].texture).unwrap();
    // 16 texels into 7 pixels: pixel x samples floor((x + 0.5) * 16 / 7).
    for x in 0..7u32 {
        let t = ((x as f32 + 0.5) * 16.0 / 7.0).floor() as u32;
        let i = ((t * 16 + t) * 4) as usize; // the diagonal texel (t, t)
        assert_eq!(
            pixel(&pixels, 64, 30 + x, 30 + x),
            <[u8; 4]>::try_from(&atlas.rgba[i..i + 4]).unwrap()
        );
    }
    // Whole-pixel positions at integer scale match Nearest exactly.
    let mut nearest = Canvas::new(32, 32).unwrap();
    let mut sampled = Canvas::new(32, 32).unwrap();
    let atlas = checker(&mut textures, 8, 8);
    for (canvas, filter) in [
        (&mut nearest, Filter::Nearest),
        (&mut sampled, Filter::NearestSampled),
    ] {
        let mut sprite = Sprite::new(atlas, Rect::new(4.0, 4.0, 24.0, 16.0));
        sprite.filter = Some(filter);
        canvas.sprite(sprite);
    }
    assert_eq!(
        reference::rasterize(&nearest, &textures).unwrap(),
        reference::rasterize(&sampled, &textures).unwrap()
    );
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_nearest_sampled_matches_the_sampler_rule() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let canvas = sampled_scene(&mut textures, Filter::NearestSampled);
    let expected = reference::rasterize(&canvas, &textures).unwrap();
    let pixels = renderer.render_to_image(&canvas, &textures).unwrap();
    // The reference takes floor() of the solved coordinate; the GPU
    // interpolates it, so a texel edge exactly at a pixel centre may round
    // either way. Count the pixels that differ.
    let differing = pixels
        .chunks(4)
        .zip(expected.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(differing <= 8, "{differing} pixels differ");
}

/// One sprite for [`standard_pipeline`]: target pixels `(x, y, w, h)`,
/// texels `(x, y, w, h)` of the texture.
#[cfg(feature = "gpu")]
type StandardSprite = ([f32; 4], [f32; 4]);

/// Corner positions (top-left, top-right, bottom-left, bottom-right) and
/// the normalized texture coordinates `(u0, v0, u1, v1)` of one quad for
/// [`standard_quads`].
#[cfg(feature = "gpu")]
type StandardQuad = ([[f32; 2]; 4], [f32; 4]);

/// A texel rectangle's normalized edges, `(u + w) / width`.
#[cfg(feature = "gpu")]
fn normalized_edges(image: &Image, [u, v, w, h]: [f32; 4]) -> [f32; 4] {
    let (tw, th) = (image.width as f32, image.height as f32);
    [u / tw, v / th, (u + w) / tw, (v + h) / th]
}

/// [`standard_quads`] for upright sprites in target pixels, nearest.
#[cfg(feature = "gpu")]
fn standard_pipeline(
    gpu: &Gpu,
    image: &Image,
    sprites: &[StandardSprite],
    size: (u32, u32),
    order: [usize; 6],
) -> Vec<u8> {
    let quads: Vec<StandardQuad> = sprites
        .iter()
        .map(|&([x, y, w, h], texels)| {
            let (x1, y1) = (x + w, y + h);
            (
                [[x, y], [x1, y], [x, y1], [x1, y1]],
                normalized_edges(image, texels),
            )
        })
        .collect();
    let extent = [size.0 as f32, size.1 as f32];
    standard_quads(gpu, image, &quads, size, extent, order, false)
}

/// A standard GL/Vulkan-style sprite pipeline, as games and ports write
/// one: vertex buffer of positions and normalized texture coordinates
/// per corner, clip `position * (2 / extent) - 1`, a
/// nearest or linear sampler, two triangles per quad split top-left to
/// bottom-right, vertices in `order` (corner indices: 0 top-left, 1
/// top-right, 2 bottom-left, 3 bottom-right).
#[cfg(feature = "gpu")]
fn standard_quads(
    gpu: &Gpu,
    image: &Image,
    quads: &[StandardQuad],
    size: (u32, u32),
    extent: [f32; 2],
    order: [usize; 6],
    linear: bool,
) -> Vec<u8> {
    use vulkanic_gal as g;
    use vulkanic_gal::util::DeviceExt;
    let mut vertices: Vec<f32> = Vec::new();
    for &(corners, [u0, v0, u1, v1]) in quads {
        let texels = [[u0, v0], [u1, v0], [u0, v1], [u1, v1]];
        for i in order {
            vertices.extend(corners[i]);
            vertices.extend(texels[i]);
        }
    }
    let texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &g::TextureDescriptor {
            label: Some("standard sprite texture"),
            size: g::Extent3d {
                width: image.width,
                height: image.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: g::TextureDimension::D2,
            format: g::TextureFormat::Rgba8Unorm,
            usage: g::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        Default::default(),
        &image.rgba,
    );
    let view = texture.create_view(&Default::default());
    let filter = if linear {
        g::FilterMode::Linear
    } else {
        g::FilterMode::Nearest
    };
    let sampler = gpu.device.create_sampler(&g::SamplerDescriptor {
        mag_filter: filter,
        min_filter: filter,
        ..Default::default()
    });
    let buffer = gpu
        .device
        .create_buffer_init(&g::util::BufferInitDescriptor {
            label: Some("standard sprite vertices"),
            contents: &vertices
                .iter()
                .flat_map(|v| v.to_ne_bytes())
                .collect::<Vec<_>>(),
            usage: g::BufferUsages::VERTEX,
        });
    let source = format!(
        "struct Out {{ @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }}
        @group(0) @binding(0) var t: texture_2d<f32>;
        @group(0) @binding(1) var s: sampler;
        @vertex fn v(@location(0) pixel: vec2<f32>, @location(1) uv: vec2<f32>) -> Out {{
            let clip = vec2(pixel.x * (2. / {w:?}) - 1., -(pixel.y * (2. / {h:?}) - 1.));
            return Out(vec4(clip, 0., 1.), uv);
        }}
        @fragment fn f(input: Out) -> @location(0) vec4<f32> {{
            return textureSampleLevel(t, s, input.uv, 0.);
        }}",
        w = extent[0],
        h = extent[1]
    );
    let shader = gpu.device.create_shader_module(g::ShaderModuleDescriptor {
        label: Some("standard sprite"),
        source: g::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = gpu
        .device
        .create_render_pipeline(&g::RenderPipelineDescriptor {
            label: Some("standard sprite"),
            layout: None,
            vertex: g::VertexState {
                module: &shader,
                entry_point: Some("v"),
                compilation_options: Default::default(),
                buffers: &[Some(g::VertexBufferLayout {
                    array_stride: 16,
                    step_mode: g::VertexStepMode::Vertex,
                    attributes: &g::vertex_attr_array![0 => Float32x2, 1 => Float32x2],
                })],
            },
            primitive: Default::default(),
            depth_stencil: Some(g::DepthStencilState {
                format: g::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(g::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(g::FragmentState {
                module: &shader,
                entry_point: Some("f"),
                compilation_options: Default::default(),
                targets: &[Some(g::TextureFormat::Rgba8Unorm.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
    let bind = gpu.device.create_bind_group(&g::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            g::BindGroupEntry {
                binding: 0,
                resource: g::BindingResource::TextureView(&view),
            },
            g::BindGroupEntry {
                binding: 1,
                resource: g::BindingResource::Sampler(&sampler),
            },
        ],
    });
    let count = vertices.len() as u32 / 4;
    quasar_frame::render_offscreen(gpu, size.0, size.1, |gpu, target| {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&g::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(g::RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: g::Operations {
                        load: g::LoadOp::Clear(g::Color::BLACK),
                        store: g::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: target.depth.as_ref().map(|depth| {
                    g::RenderPassDepthStencilAttachment {
                        view: depth,
                        depth_ops: Some(g::Operations {
                            load: g::LoadOp::Clear(1.0),
                            store: g::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..count, 0..1);
        }
        Ok(vec![encoder.finish()])
    })
    .unwrap()
    .rgba
}

/// The sprites where a nearest sampler's choice is decided by rounding:
/// fractional positions and scales, minification and atlas sub-rects.
#[cfg(feature = "gpu")]
fn edge_sprites() -> Vec<StandardSprite> {
    vec![
        ([2.5, 2.5, 20.0, 20.0], [0.0, 0.0, 16.0, 16.0]),
        ([3.3, 26.7, 23.4, 17.9], [0.0, 0.0, 16.0, 16.0]),
        ([30.0, 30.0, 7.0, 7.0], [0.0, 0.0, 16.0, 16.0]),
        ([40.0, 4.0, 11.0, 5.0], [0.0, 0.0, 16.0, 16.0]),
        ([28.25, 44.75, 10.0, 10.0], [3.0, 5.0, 8.0, 8.0]),
        ([44.0, 12.0, 15.0, 9.5], [1.0, 2.0, 13.0, 11.0]),
        ([40.0, 40.0, 24.0, 24.0], [4.0, 4.0, 9.0, 9.0]),
    ]
}

/// `Filter::NearestSampled` against [`standard_pipeline`] on the same
/// device, in each quad vertex order: every pixel must match.
#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_nearest_sampled_matches_a_standard_sprite_pipeline() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let atlas = checker(&mut textures, 16, 16);
    let image = textures.get(atlas).unwrap().clone();
    let orders = [
        QuadVertexOrder::CLOCKWISE,
        QuadVertexOrder::COUNTER_CLOCKWISE,
        QuadVertexOrder::new([0, 2, 3, 0, 3, 1]).unwrap(),
    ];
    for order in orders {
        let mut canvas = Canvas::new(64, 64).unwrap();
        canvas.clear = Color([0, 0, 0, 255]);
        canvas.set_quad_vertex_order(order);
        for ([x, y, w, h], [u, v, uw, vh]) in edge_sprites() {
            let mut sprite = Sprite::new(atlas, Rect::new(x, y, w, h));
            sprite.source = Some(Rect::new(u, v, uw, vh));
            sprite.filter = Some(Filter::NearestSampled);
            canvas.sprite(sprite);
        }
        let ours = renderer.render_to_image(&canvas, &textures).unwrap();
        let corners = order.corners().map(usize::from);
        let theirs = standard_pipeline(&renderer.gpu, &image, &edge_sprites(), (64, 64), corners);
        let differing: Vec<(usize, usize)> = ours
            .chunks(4)
            .zip(theirs.chunks(4))
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, _)| (i % 64, i / 64))
            .collect();
        assert!(
            differing.is_empty(),
            "{order:?}: {} pixels differ on {}: {:?}",
            differing.len(),
            renderer.device_name(),
            &differing[..differing.len().min(20)]
        );
    }
}

#[test]
fn quad_vertex_orders_keep_the_top_left_to_bottom_right_diagonal() {
    assert_eq!(QuadVertexOrder::default(), QuadVertexOrder::CLOCKWISE);
    assert_eq!(
        QuadVertexOrder::new([3, 1, 0, 2, 0, 3]).map(|o| o.corners()),
        Some([3, 1, 0, 2, 0, 3])
    );
    // A top-right to bottom-left split, a repeated corner, a corner past 3.
    assert_eq!(QuadVertexOrder::new([0, 1, 2, 1, 3, 2]), None);
    assert_eq!(QuadVertexOrder::new([0, 0, 3, 0, 3, 2]), None);
    assert_eq!(QuadVertexOrder::new([0, 1, 3, 0, 3, 4]), None);
}

/// A 16 x 16 soft mask and the same mask as white RGBA.
fn glyph_mask(textures: &mut Textures) -> (TextureId, TextureId, Vec<u8>) {
    let mask: Vec<u8> = (0..=255u32).map(|i| (i * 73 % 256) as u8).collect();
    let white: Vec<u8> = mask.iter().flat_map(|a| [255, 255, 255, *a]).collect();
    let coverage = textures.insert_coverage(CoverageImage::new(16, 16, mask.clone()).unwrap());
    let rgba = textures.insert(Image::new(16, 16, white).unwrap());
    (coverage, rgba, mask)
}

fn glyphs(texture: TextureId, filter: Filter) -> Canvas {
    let mut canvas = Canvas::new(64, 48).unwrap();
    canvas.clear = Color([30, 60, 90, 255]);
    for (rect, tint) in [
        (Rect::new(0.0, 0.0, 16.0, 16.0), [255, 255, 255, 255]),
        (Rect::new(20.3, 1.7, 33.4, 21.9), [250, 120, 10, 200]),
        (Rect::new(2.0, 26.0, 9.0, 13.0), [0, 255, 40, 90]),
    ] {
        let mut sprite = Sprite::new(texture, rect);
        sprite.tint = Color(tint);
        sprite.filter = Some(filter);
        canvas.sprite(sprite);
    }
    canvas
}

#[test]
fn coverage_images_draw_as_white_with_their_byte_as_alpha() {
    assert!(CoverageImage::new(2, 2, vec![0; 16]).is_err());
    let mut textures = Textures::default();
    let (coverage, rgba, _) = glyph_mask(&mut textures);
    assert!(textures.is_coverage(coverage) && !textures.is_coverage(rgba));
    assert_eq!(textures.dimensions(coverage), Some((16, 16)));
    for filter in [
        Filter::Nearest,
        Filter::Linear,
        Filter::NearestSampled,
        Filter::LinearSampled,
    ] {
        assert_eq!(
            reference::rasterize(&glyphs(coverage, filter), &textures).unwrap(),
            reference::rasterize(&glyphs(rgba, filter), &textures).unwrap(),
            "{filter:?}"
        );
    }
    // Not usable as a palette.
    let palette = textures.insert_coverage(CoverageImage::new(256, 1, vec![0; 256]).unwrap());
    let mut canvas = glyphs(rgba, Filter::Nearest);
    canvas.set_palette(Some(PaletteBinding {
        texture: palette,
        transparent_index: None,
    }));
    canvas.sprite(Sprite::new(rgba, Rect::new(0.0, 0.0, 16.0, 16.0)));
    assert!(canvas.validate(&textures).is_err());
    assert!(textures.remove(coverage));
    assert_eq!(textures.dimensions(coverage), None);
}

/// Alphas 0, 128 and 255 under every tint alpha, replacing what is there.
fn faded_sprites(textures: &mut Textures, pixels: PixelState, blend: BlendMode) -> Canvas {
    let texels = [[9, 8, 7, 0], [200, 100, 50, 128], [20, 220, 120, 255]];
    let image = textures.insert(Image::new(3, 1, texels.concat()).unwrap());
    let mut canvas = Canvas::new(48, 16).unwrap();
    canvas.clear = Color([10, 200, 90, 255]);
    canvas.set_pixel_state(pixels);
    canvas.set_blend(blend);
    for alpha in 0..=255u8 {
        let (x, y) = (alpha % 16, alpha / 16);
        let rect = Rect::new(f32::from(x) * 3.0, f32::from(y), 3.0, 1.0);
        let mut sprite = Sprite::new(image, rect);
        sprite.tint = Color([255, 255, 255, alpha]);
        canvas.sprite(sprite);
    }
    canvas
}

#[test]
fn zero_alpha_alone_can_be_discarded() {
    let mut textures = Textures::default();
    let mut draw = |pixels| {
        let canvas = faded_sprites(&mut textures, pixels, BlendMode::Replace);
        reference::rasterize(&canvas, &textures).unwrap()
    };
    let kept = |image: &[u8], x: usize, y: usize| image[(y * 48 + x) * 4..][..3] == [10, 200, 90];
    let all = draw(PixelState::default());
    let nonzero = draw(PixelState {
        discard_zero_alpha: true,
        ..Default::default()
    });
    let whole = draw(PixelState {
        alpha_min: 1,
        ..Default::default()
    });
    // Texel alpha 0 under tint alpha 255, then 128 under tint alpha 1.
    assert!(!kept(&all, 45, 15) && kept(&nonzero, 45, 15) && kept(&whole, 45, 15));
    assert!(!kept(&all, 4, 0) && !kept(&nonzero, 4, 0) && kept(&whole, 4, 0));
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "native GPU coverage textures and zero-alpha discard"]
fn gpu_coverage_and_zero_alpha_match_their_rgba_and_cpu_forms() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let (coverage, rgba, mask) = glyph_mask(&mut textures);
    let native = quasar_frame::texture_2d(
        &renderer.gpu.device,
        "glyphs",
        16,
        16,
        vulkanic_gal::TextureFormat::R8Unorm,
        vulkanic_gal::TextureUsages::TEXTURE_BINDING | vulkanic_gal::TextureUsages::COPY_DST,
    )
    .unwrap();
    renderer.gpu.queue.write_texture(
        native.as_image_copy(),
        &mask,
        vulkanic_gal::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(16),
            rows_per_image: Some(16),
        },
        native.size(),
    );
    let view = native.create_view(&Default::default());
    let Renderer2D { gpu, state, .. } = &mut renderer;
    assert!(state.register_texture(gpu, &mut textures, &view).is_err());
    let registered = state
        .register_coverage_texture(gpu, &mut textures, &view)
        .unwrap();
    for filter in [
        Filter::Nearest,
        Filter::Linear,
        Filter::NearestSampled,
        Filter::LinearSampled,
    ] {
        let expected = renderer
            .render_to_image(&glyphs(rgba, filter), &textures)
            .unwrap();
        for texture in [coverage, registered] {
            let image = renderer
                .render_to_image(&glyphs(texture, filter), &textures)
                .unwrap();
            assert_close(&image, &expected, 0, "coverage texture");
        }
    }
    // The bytes are indices under a palette.
    let colors: Vec<_> = (0..=255).map(|i| Color([i, 255 - i, 7, 255])).collect();
    let palette = textures.insert(Palette::new(colors).unwrap().image());
    let mut canvas = Canvas::new(16, 16).unwrap();
    canvas.set_palette(Some(PaletteBinding {
        texture: palette,
        transparent_index: None,
    }));
    canvas.sprite(Sprite::new(coverage, Rect::new(0.0, 0.0, 16.0, 16.0)));
    let image = renderer.render_to_image(&canvas, &textures).unwrap();
    let expected: Vec<u8> = mask.iter().flat_map(|i| [*i, 255 - i, 7, 255]).collect();
    assert_close(&image, &expected, 0, "indexed coverage");
    assert_close(
        &reference::rasterize(&canvas, &textures).unwrap(),
        &expected,
        0,
        "indexed coverage reference",
    );
    // Zero-alpha discard: invisible under alpha blending, where a whole-byte
    // threshold is not; exact under blends that write transparent pixels.
    let mut draw = |pixels, blend| {
        let canvas = faded_sprites(&mut textures, pixels, blend);
        let image = renderer.render_to_image(&canvas, &textures).unwrap();
        let expected = reference::rasterize(&canvas, &textures).unwrap();
        assert_close(&image, &expected, 1, "zero-alpha discard");
        image
    };
    let nonzero = PixelState {
        discard_zero_alpha: true,
        ..Default::default()
    };
    let all = draw(PixelState::default(), BlendMode::Alpha);
    assert_eq!(draw(nonzero, BlendMode::Alpha), all);
    assert_ne!(
        draw(nonzero, BlendMode::Replace),
        draw(PixelState::default(), BlendMode::Replace)
    );
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "native GPU recording into the caller's encoder; prints timings"]
fn gpu_canvases_record_into_the_callers_encoder() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let atlas = checker(&mut textures, 16, 16);
    let hud = |shift: f32| {
        let mut canvas = Canvas::new(256, 256).unwrap();
        for i in 0..70 {
            let at = [(i % 10) as f32 * 24.0 + shift, (i / 10) as f32 * 30.0];
            let mut sprite = Sprite::new(atlas, Rect::new(at[0], at[1], 20.0, 20.0));
            sprite.tint = Color([255, 255 - i, 255, 180]);
            canvas.sprite(sprite);
        }
        canvas
    };
    let (first, second) = (hud(0.0), hud(6.0));
    let options = renderer.options();
    let target = quasar_frame::OffscreenTarget::new(&renderer.gpu, 256, 256).unwrap();
    let Renderer2D { gpu, state, .. } = &mut renderer;
    let gpu = &*gpu;
    let separate = target
        .render(gpu, |gpu, target| {
            let a = state.prepare(gpu, &first, &textures, target, options, LoadOp::Clear)?;
            let b = state.prepare(gpu, &second, &textures, target, options, LoadOp::Load)?;
            Ok(vec![a.commands, b.commands])
        })
        .unwrap();
    // Two canvases in one encoder: each keeps its own quads.
    let together = target
        .render(gpu, |gpu, target| {
            let mut encoder = gpu.encoder("frame");
            for (canvas, load) in [(&first, LoadOp::Clear), (&second, LoadOp::Load)] {
                let stats = state.encode(
                    gpu,
                    &mut encoder,
                    canvas,
                    &textures,
                    target,
                    options,
                    load,
                    &mut |_| Ok(()),
                )?;
                assert_eq!(stats.quads, 70);
            }
            Ok(vec![encoder.finish()])
        })
        .unwrap();
    assert_eq!(separate.rgba, together.rgba);

    let frames = 400;
    let mut times = [std::time::Duration::ZERO; 2];
    for frame in 0..frames * 2 {
        let own = frame % 2 == 0;
        let begin = std::time::Instant::now();
        // The game's frame: something before the UI and something after.
        let mut encoder = gpu.encoder("frame");
        encoder.push_debug_group("world");
        encoder.pop_debug_group();
        let mut commands = Vec::new();
        if own {
            commands.push(encoder.finish());
            let ui = state
                .prepare(
                    gpu,
                    &first,
                    &textures,
                    target.target(),
                    options,
                    LoadOp::Load,
                )
                .unwrap();
            commands.push(ui.commands);
            encoder = gpu.encoder("after");
        } else {
            state
                .encode(
                    gpu,
                    &mut encoder,
                    &first,
                    &textures,
                    target.target(),
                    options,
                    LoadOp::Load,
                    &mut |_| Ok(()),
                )
                .unwrap();
        }
        commands.push(encoder.finish());
        gpu.queue.submit(commands);
        times[usize::from(!own)] += begin.elapsed();
        gpu.wait().unwrap();
    }
    println!(
        "70-quad HUD, CPU record and submit per frame: own command buffer {:?}, caller's encoder {:?}",
        times[0] / frames,
        times[1] / frames
    );
}

/// A canvas in fractional units: `size` pixels, `size / scale` units.
fn projected(size: u32, scale: f32) -> Canvas {
    let mut canvas = Canvas::new(size, size).unwrap();
    canvas
        .set_projection(Some([size as f32 / scale; 2]))
        .unwrap();
    canvas
}

/// Sprites, rectangles, a clip, an outline and a turned sprite.
fn scaled_ui(canvas: &mut Canvas, atlas: TextureId, transform: Transform2D) {
    canvas.set_transform(transform);
    canvas.sprite(Sprite::new(atlas, Rect::new(2.0, 3.0, 16.0, 16.0)));
    canvas.rect(Rect::new(20.0, 1.0, 7.0, 9.0), [200, 40, 10, 255]);
    canvas.outline_rect(Rect::new(1.0, 20.0, 12.0, 6.0), 1.0, [0, 255, 0, 255]);
    canvas.set_transform(
        Transform2D::rotation(0.4)
            .then(Transform2D::translation(24.0, 16.0))
            .then(transform),
    );
    canvas.sprite(Sprite::new(atlas, Rect::new(0.0, 0.0, 9.0, 9.0)));
}

#[test]
fn a_projection_draws_in_units_of_its_extent() {
    let mut textures = Textures::default();
    let atlas = checker(&mut textures, 16, 16);
    let mut units = projected(128, 4.0);
    assert_eq!(units.extent(), [32.0, 32.0]);
    assert_eq!((units.width(), units.height()), (128, 128));
    scaled_ui(&mut units, atlas, Transform2D::IDENTITY);
    let mut pixels = Canvas::new(128, 128).unwrap();
    assert_eq!(pixels.extent(), [128.0, 128.0]);
    scaled_ui(&mut pixels, atlas, Transform2D::scale(4.0, 4.0));
    let expected = reference::rasterize(&pixels, &textures).unwrap();
    let image = reference::rasterize(&units, &textures).unwrap();
    assert!(image == expected, "projected reference");

    // Without a clip the whole extent is drawn on, down to the last pixel.
    let mut canvas = projected(1024, 3.0);
    let extent = canvas.extent();
    canvas.rect(Rect::new(0.0, 0.0, 400.0, 400.0), [9, 8, 7, 255]);
    canvas.custom_pass(1);
    let screen = Rect::new(0.0, 0.0, extent[0], extent[1]);
    assert_eq!(canvas.quads()[0].clip, screen);
    assert_eq!(canvas.custom_passes()[0].clip, screen);
    let image = reference::rasterize(&canvas, &textures).unwrap();
    assert!(image.chunks(4).all(|p| p == [9, 8, 7, 255]));
}

#[test]
fn a_projection_keeps_positions_exact_and_is_set_before_drawing() {
    let mut canvas = projected(1024, 3.0);
    let turn = Transform2D::rotation(-0.35).then(Transform2D::translation(211.7, 93.3));
    canvas.set_transform(turn);
    canvas.rect(Rect::new(0.0, 0.0, 1.0, 1.0), [255; 4]);
    assert_eq!(canvas.quads()[0].origin, turn.translation);
    assert!(canvas.set_projection(None).is_err());
    let mut canvas = projected(1024, 3.0);
    for bad in [0.0, -4.0, f32::NAN, f32::INFINITY, 1e9] {
        assert!(canvas.set_projection(Some([bad, 100.0])).is_err(), "{bad}");
    }
    assert_eq!(canvas.projection(), Some([1024.0 / 3.0; 2]));
    canvas.set_projection(None).unwrap();
    assert_eq!(canvas.extent(), [1024.0; 2]);
    assert_eq!(canvas.camera(), Camera2D::top_left(1024, 1024));
}

/// Letterboxed, a projected canvas and its custom passes land where the
/// same canvas in pixels does.
#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_projection_matches_the_reference_and_fits_any_target() {
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let atlas = checker(&mut textures, 16, 16);
    let clip = Rect::new(2.0, 2.0, 25.0, 20.0);
    let mut units = projected(128, 4.0);
    units.set_clip(Some(clip));
    scaled_ui(&mut units, atlas, Transform2D::IDENTITY);
    units.custom_pass(1);
    let expected = reference::rasterize(&units, &textures).unwrap();
    let image = renderer.render_to_image(&units, &textures).unwrap();
    assert_close(&image, &expected, 1, "projected canvas");

    let mut pixels = Canvas::new(128, 128).unwrap();
    pixels.set_clip(Some(Rect::new(8.0, 8.0, 100.0, 80.0)));
    scaled_ui(&mut pixels, atlas, Transform2D::scale(4.0, 4.0));
    pixels.custom_pass(1);
    let options = renderer.options();
    let Renderer2D { gpu, state, .. } = &mut renderer;
    let mut scissors = Vec::new();
    let mut draw = |canvas: &Canvas| {
        quasar_frame::render_offscreen(gpu, 200, 150, |gpu, target| {
            let prepared = state.prepare_with(
                gpu,
                canvas,
                &textures,
                target,
                options,
                LoadOp::Clear,
                &mut |pass| {
                    scissors.push(pass.scissor());
                    Ok(())
                },
            )?;
            Ok(vec![prepared.commands])
        })
        .unwrap()
        .rgba
    };
    let (a, b) = (draw(&units), draw(&pixels));
    assert_close(&a, &b, 1, "letterboxed projection");
    assert!(scissors[0].is_some());
    assert_eq!(scissors[0], scissors[1]);
}

/// Rotated and upright quads on a canvas with a fractional projection
/// extent, against [`standard_quads`] with the same extent: every pixel
/// must match, for both sampled filters.
#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_projected_canvases_match_a_standard_sprite_pipeline() {
    const SIZE: u32 = 1024;
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let atlas = checker(&mut textures, 16, 16);
    let image = textures.get(atlas).unwrap().clone();
    let order = QuadVertexOrder::COUNTER_CLOCKWISE;
    for filter in [Filter::NearestSampled, Filter::LinearSampled] {
        for degrees in [0.0f32, -20.0] {
            let mut canvas = projected(SIZE, 3.0);
            canvas.clear = Color::BLACK;
            canvas.set_quad_vertex_order(order);
            let mut quads = Vec::new();
            for i in 0..2400u32 {
                let at = [(i % 60) as f32 * 5.6 + 1.37, (i / 60) as f32 * 8.4 + 2.91];
                let transform = Transform2D::scale(1.13, 1.13)
                    .then(Transform2D::rotation(degrees.to_radians()))
                    .then(Transform2D::translation(at[0], at[1]));
                let texels = [(i % 12) as f32, (i / 60 % 12) as f32, 4.0, 4.0];
                canvas.set_transform(transform);
                let mut sprite = Sprite::new(atlas, Rect::new(0.0, 0.0, 4.0, 4.0));
                sprite.source = Some(Rect::new(texels[0], texels[1], texels[2], texels[3]));
                sprite.filter = Some(filter);
                canvas.sprite(sprite);
                let corners = [[0.0, 0.0], [4.0, 0.0], [0.0, 4.0], [4.0, 4.0]];
                quads.push((
                    corners.map(|p| transform.point(p)),
                    normalized_edges(&image, texels),
                ));
            }
            let ours = renderer.render_to_image(&canvas, &textures).unwrap();
            let theirs = standard_quads(
                &renderer.gpu,
                &image,
                &quads,
                (SIZE, SIZE),
                canvas.extent(),
                order.corners().map(usize::from),
                filter == Filter::LinearSampled,
            );
            let differing = ours
                .chunks(4)
                .zip(theirs.chunks(4))
                .filter(|(a, b)| a != b)
                .count();
            assert_eq!(
                differing,
                0,
                "{filter:?} at {degrees} degrees on {}",
                renderer.device_name()
            );
        }
    }
}

/// The same part of `atlas` (16 by 16) with every filter, given in texels
/// or normalized. Dividing by 16 is exact, so both must look alike.
fn source_scene(atlas: TextureId, normalized: bool) -> Canvas {
    let filters = [
        Filter::Nearest,
        Filter::Linear,
        Filter::NearestSampled,
        Filter::LinearSampled,
    ];
    let mut canvas = Canvas::new(80, 20).unwrap();
    for (at, filter) in filters.into_iter().enumerate() {
        let place = Rect::new(at as f32 * 20.0 + 0.7, 1.2, 17.3, 15.9);
        let mut sprite = Sprite::new(atlas, place);
        sprite.filter = Some(filter);
        if normalized {
            sprite.source_uv = Some(Rect::new(0.25, 0.125, 0.5, 0.75));
        } else {
            sprite.source = Some(Rect::new(4.0, 2.0, 8.0, 12.0));
        }
        canvas.sprite(sprite);
    }
    canvas
}

#[test]
fn normalized_sources_draw_like_texels() {
    let mut textures = Textures::default();
    let atlas = checker(&mut textures, 16, 16);
    let [texels, normalized] =
        [false, true].map(|uv| reference::rasterize(&source_scene(atlas, uv), &textures).unwrap());
    assert!(texels == normalized);
}

#[test]
fn normalized_sources_are_checked() {
    let mut textures = Textures::default();
    let atlas = checker(&mut textures, 100, 100);
    let check = |source, uv| {
        let mut canvas = Canvas::new(8, 8).unwrap();
        let mut sprite = Sprite::new(atlas, Rect::new(0.0, 0.0, 8.0, 8.0));
        (sprite.source, sprite.source_uv) = (source, uv);
        canvas.sprite(sprite);
        canvas.validate(&textures).is_ok()
    };
    let all = Rect::new(0.0, 0.0, 1.0, 1.0);
    assert!(check(None, Some(all)));
    // An end a rounding step past 1.
    let rounded = f32::from_bits(1.0f32.to_bits() + 1);
    assert!(check(None, Some(Rect::new(0.0, 0.0, rounded, 1.0))));
    assert!(!check(Some(all), Some(all)));
    for bad in [
        Rect::new(-0.1, 0.0, 0.5, 0.5),
        Rect::new(0.6, 0.0, 0.5, 0.5),
        Rect::new(0.0, 0.0, 100.0, 100.0),
        Rect::new(0.0, f32::NAN, 1.0, 1.0),
    ] {
        assert!(!check(None, Some(bad)), "{bad:?}");
    }
}

/// Normalized sources whose edges cannot be written in texels, stretched so
/// that pixel centres land exactly on texel edges, against
/// [`standard_quads`] with the same coordinates: every pixel must match.
#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan; run cargo test -p quasar-render-2d -- --include-ignored"]
fn gpu_normalized_sources_match_a_standard_sprite_pipeline() {
    const SIZE: u32 = 256;
    let mut renderer = Renderer2D::headless().unwrap();
    let mut textures = Textures::default();
    let small = checker(&mut textures, 16, 16);
    let [texels, normalized] = [false, true].map(|uv| {
        let canvas = source_scene(small, uv);
        renderer.render_to_image(&canvas, &textures).unwrap()
    });
    assert!(texels == normalized, "every filter");

    let texels = (0..100u32 * 100).flat_map(|i| {
        let (x, y) = (i % 100, i / 100);
        [
            (x * 97 % 256) as u8,
            (y * 151 % 256) as u8,
            (y % 2 * 255) as u8,
            255,
        ]
    });
    let atlas = textures.insert(Image::new(100, 100, texels.collect::<Vec<u8>>()).unwrap());
    let image = textures.get(atlas).unwrap().clone();
    let (region, size) = ([0.1f32, 0.1f32], [0.1f32, 0.8f32]);
    let order = QuadVertexOrder::COUNTER_CLOCKWISE;
    for filter in [Filter::NearestSampled, Filter::LinearSampled] {
        // The pixels that differ, with a normalized source and with the
        // nearest thing in texels.
        let mut differing = |normalized: bool| {
            let mut canvas = Canvas::new(SIZE, SIZE).unwrap();
            canvas.clear = Color::BLACK;
            canvas.set_quad_vertex_order(order);
            let mut quads = Vec::new();
            for i in 1..=7u32 {
                let (x, height) = ((i * 32) as f32, (i * 12) as f32);
                let place = Rect::new(x, 4.0, 30.0, height);
                let mut sprite = Sprite::new(atlas, place);
                sprite.filter = Some(filter);
                let uv = Rect::new(region[0], region[1], size[0], size[1]);
                if normalized {
                    sprite.source_uv = Some(uv);
                } else {
                    sprite.source = Some(Rect::new(10.0, 10.0, 10.0, 80.0));
                }
                canvas.sprite(sprite);
                let (x1, y1) = (x + 30.0, 4.0 + height);
                let corners = [[x, 4.0], [x1, 4.0], [x, y1], [x1, y1]];
                let ends = [region[0] + size[0], region[1] + size[1]];
                quads.push((corners, [region[0], region[1], ends[0], ends[1]]));
            }
            let ours = renderer.render_to_image(&canvas, &textures).unwrap();
            let theirs = standard_quads(
                &renderer.gpu,
                &image,
                &quads,
                (SIZE, SIZE),
                canvas.extent(),
                order.corners().map(usize::from),
                filter == Filter::LinearSampled,
            );
            let pixels = ours.chunks(4).zip(theirs.chunks(4));
            pixels.filter(|(a, b)| a != b).count()
        };
        assert_eq!(differing(true), 0, "{filter:?}");
        let texels = differing(false);
        println!("{filter:?}: {texels} pixels differ with a source in texels");
    }
}
