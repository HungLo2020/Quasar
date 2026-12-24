//! Canvases that stay on the graphics card.
#![cfg(feature = "gpu")]
use quasar_frame::{Gpu, OffscreenTarget, RenderTarget, StagingBatch};
use quasar_render_2d::*;
use vulkanic_gal as gal;

const SIZE: u32 = 128;

/// Draws `canvas` in a pass of ours, with a depth attachment or without.
fn in_a_pass(gpu: &Gpu, target: &RenderTarget, canvas: &PreparedCanvas) -> gal::CommandBuffer {
    let depth = canvas.target().depth.map(|format| {
        let texture = gpu.device.create_texture(&gal::TextureDescriptor {
            label: None,
            size: gal::Extent3d {
                width: target.width,
                height: target.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: gal::TextureDimension::D2,
            format,
            usage: gal::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        texture.create_view(&Default::default())
    });
    let mut encoder = gpu.encoder("ours");
    let mut pass = encoder.begin_render_pass(&gal::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(gal::RenderPassColorAttachment {
            view: &target.color,
            depth_slice: None,
            resolve_target: None,
            ops: gal::Operations {
                load: gal::LoadOp::Clear(gal::Color::BLACK),
                store: gal::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: depth.as_ref().map(|view| {
            gal::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(gal::Operations {
                    // Nothing would pass a depth test.
                    load: gal::LoadOp::Clear(0.0),
                    store: gal::StoreOp::Discard,
                }),
                stencil_ops: None,
            }
        }),
        ..Default::default()
    });
    canvas.draw(&mut pass);
    drop(pass);
    encoder.finish()
}

fn image(size: u32, seed: u32) -> Image {
    let texel = |i: u32| [i * seed, i * 7 + seed, i * i, 255 - i % 90].map(|v| v as u8);
    Image::new(
        size,
        size,
        (0..size * size).flat_map(texel).collect::<Vec<_>>(),
    )
    .unwrap()
}

/// Everything that a quad can have, apart from pixel masks.
fn everything(textures: &mut Textures, projected: bool) -> Canvas {
    let atlas = textures.insert(image(16, 3));
    let cover: Vec<u8> = (0..=255).collect();
    let cover = textures.insert_coverage(CoverageImage::new(16, 16, cover).unwrap());
    let palette = (0..256u32).flat_map(|i| [i, 255 - i, i / 2, 255].map(|v| v as u8));
    let palette = textures.insert(Image::new(256, 1, palette.collect::<Vec<_>>()).unwrap());
    let mut canvas = Canvas::new(SIZE, SIZE).unwrap();
    if projected {
        canvas.set_projection(Some([SIZE as f32 / 1.5; 2])).unwrap();
    }
    canvas.set_quad_vertex_order(QuadVertexOrder::new([3, 1, 0, 2, 0, 3]).unwrap());
    canvas.gradient_rect(
        Rect::new(0.0, 0.0, 80.0, 80.0),
        [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 90],
            [9, 9, 9, 255],
        ]
        .map(Color),
    );
    for (i, filter) in [
        Filter::Nearest,
        Filter::Linear,
        Filter::NearestSampled,
        Filter::LinearSampled,
    ]
    .into_iter()
    .enumerate()
    {
        let mut sprite = Sprite::new(atlas, Rect::new(i as f32 * 19.3, 2.7, 17.1, 23.0));
        sprite.filter = Some(filter);
        canvas.sprite(sprite);
        sprite.texture = cover;
        sprite.destination.y = 30.2;
        sprite.tint = Color([250, 200, 30, 220]);
        canvas.sprite(sprite);
    }
    canvas.set_mask(Some(Mask {
        texture: cover,
        destination: Rect::new(5.0, 50.0, 30.0, 30.0),
        source: None,
    }));
    canvas.set_blend(BlendMode::Additive);
    canvas.rect(Rect::new(0.0, 45.0, 60.0, 40.0), [80, 90, 200, 255]);
    canvas.set_mask(None);
    canvas.set_blend(BlendMode::Alpha);
    canvas.set_clip(Some(Rect::new(40.0, 50.0, 21.5, 21.5)));
    canvas.set_palette(Some(PaletteBinding {
        texture: palette,
        transparent_index: Some(3),
    }));
    canvas.sprite(Sprite::new(atlas, Rect::new(38.0, 48.0, 32.0, 32.0)));
    canvas
}

#[test]
#[ignore = "needs a graphics device"]
fn a_prepared_canvas_looks_like_an_encoded_one() {
    let gpu = Gpu::headless().unwrap();
    let mut state = RenderState2D::new(&gpu).unwrap();
    let mut textures = Textures::default();
    let options = DisplayOptions::default();
    for (projected, size) in [
        (false, (SIZE, SIZE)),
        (true, (SIZE, SIZE)),
        (true, (300, 200)),
    ] {
        let canvas = everything(&mut textures, projected);
        let target = OffscreenTarget::new(&gpu, size.0, size.1).unwrap();
        let encoded = target.render(&gpu, |gpu, target| {
            let drawn = state.prepare(gpu, &canvas, &textures, target, options, LoadOp::Clear)?;
            Ok(vec![drawn.commands])
        });
        let encoded = encoded.unwrap().rgba;
        for depth in [None, Some(gal::TextureFormat::Depth32Float)] {
            let mut kind = CanvasTarget::new(target.target().format, size);
            kind.depth = depth;
            let kept = state
                .prepare_canvas(&gpu, &canvas, &textures, kind, options)
                .unwrap();
            let shown = target
                .render(&gpu, |gpu, target| Ok(vec![in_a_pass(gpu, target, &kept)]))
                .unwrap();
            assert!(shown.rgba == encoded, "{projected} {size:?} {depth:?}");
        }
    }

    // What needs passes of its own is refused.
    let kind = CanvasTarget::new(gal::TextureFormat::Rgba8Unorm, (8, 8));
    let mut custom = Canvas::new(8, 8).unwrap();
    custom.custom_pass(1);
    let mut masked = Canvas::new(8, 8).unwrap();
    masked.set_pixel_state(PixelState {
        write_mask: 1,
        ..PixelState::default()
    });
    masked.rect(Rect::new(0.0, 0.0, 8.0, 8.0), Color::WHITE);
    for canvas in [custom, masked] {
        let refused = state.prepare_canvas(&gpu, &canvas, &textures, kind, options);
        assert!(refused.is_err());
    }
}

#[test]
#[ignore = "needs a graphics device"]
fn an_unchanged_canvas_makes_nothing_and_notices_new_images() {
    let gpu = Gpu::headless().unwrap();
    let mut state = RenderState2D::new(&gpu).unwrap();
    let mut textures = Textures::default();
    let options = DisplayOptions::default();
    let target = OffscreenTarget::new(&gpu, 8, 8).unwrap();
    let kind = CanvasTarget::new(target.target().format, (8, 8));
    let live = state
        .create_dynamic_texture(&gpu, &mut textures, 1, 1)
        .unwrap();
    state
        .update_dynamic_texture(live, &[255, 0, 0, 255])
        .unwrap();
    let still = textures.insert(Image::new(1, 1, vec![0, 0, 255, 255]).unwrap());
    let with = |quads: u32, texture| {
        let mut canvas = Canvas::new(8, 8).unwrap();
        for _ in 0..quads {
            canvas.sprite(Sprite::new(texture, Rect::new(0.0, 0.0, 8.0, 8.0)));
        }
        canvas
    };
    let canvas = with(1, live.id());
    let mut kept = state
        .prepare_canvas(&gpu, &canvas, &textures, kind, options)
        .unwrap();
    let show = |kept: &PreparedCanvas| {
        let shown = target.render(&gpu, |gpu, target| Ok(vec![in_a_pass(gpu, target, kept)]));
        <[u8; 4]>::try_from(&shown.unwrap().rgba[..4]).unwrap()
    };
    assert_eq!(show(&kept), [255, 0, 0, 255]);

    let made = || {
        let hub = gpu.instance.generate_report().unwrap().hub;
        (hub.buffers.num_allocated, hub.bind_groups.num_allocated)
    };
    let before = made();
    let mut encoder = gpu.encoder("many");
    let view = target.target().color.clone();
    let mut pass = encoder.begin_render_pass(&gal::RenderPassDescriptor {
        color_attachments: &[Some(gal::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: gal::Operations::default(),
        })],
        ..Default::default()
    });
    for _ in 0..1000 {
        assert!(state.is_current(&kept, &textures));
        kept.draw(&mut pass);
    }
    drop(pass);
    assert_eq!(made(), before);
    drop(encoder);

    // New pixels, and then a larger canvas with another image.
    state
        .update_dynamic_texture(live, &[0, 255, 0, 255])
        .unwrap();
    assert!(!state.is_current(&kept, &textures));
    for (canvas, color) in [
        (canvas, [0, 255, 0, 255]),
        (with(9000, still), [0, 0, 255, 255]),
    ] {
        let mut uploads = StagingBatch::new();
        state
            .update_canvas(&gpu, &mut kept, &canvas, &textures, &mut uploads)
            .unwrap();
        assert!(state.is_current(&kept, &textures));
        let mut encoder = gpu.encoder("uploads");
        uploads.encode(&gpu, &mut encoder, "uploads");
        gpu.queue.submit([encoder.finish()]);
        assert_eq!(show(&kept), color);
    }
    // An image that isn't drawn any more doesn't matter; one that is does.
    state
        .destroy_dynamic_texture(&gpu, &mut textures, live)
        .unwrap();
    assert!(state.is_current(&kept, &textures));
    textures.remove(still);
    assert!(!state.is_current(&kept, &textures));
    let refused = state.update_canvas(
        &gpu,
        &mut kept,
        &with(1, still),
        &textures,
        &mut StagingBatch::new(),
    );
    assert!(refused.is_err());
    assert_eq!(show(&kept), [0, 0, 255, 255], "it is as it was");
}
