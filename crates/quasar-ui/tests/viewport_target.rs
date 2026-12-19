//! GPU viewports: several offscreen targets on one device, drawn by a
//! renderer and composited inside UI cells (`--include-ignored` on a Vulkan
//! device; lavapipe works).
#![cfg(feature = "viewport-gpu")]
use quasar_frame::{Gpu, OffscreenTarget, RenderTarget};
use quasar_render_2d::{Canvas, DisplayOptions, LoadOp, Rect, RenderState2D, Textures};
use quasar_ui::Rect as UiRect;
use quasar_ui::viewport_target::ViewportTarget;
use vulkanic_gal as gal;

fn clear(gpu: &Gpu, target: &RenderTarget, c: [f64; 3]) -> gal::CommandBuffer {
    let mut encoder = gpu
        .device
        .create_command_encoder(&gal::CommandEncoderDescriptor { label: None });
    let _ = encoder.begin_render_pass(&gal::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(gal::RenderPassColorAttachment {
            view: &target.color,
            depth_slice: None,
            resolve_target: None,
            ops: gal::Operations {
                load: gal::LoadOp::Clear(gal::Color {
                    r: c[0],
                    g: c[1],
                    b: c[2],
                    a: 1.0,
                }),
                store: gal::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: target.depth.as_ref().map(|view| {
            gal::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(gal::Operations {
                    load: gal::LoadOp::Clear(1.0),
                    store: gal::StoreOp::Store,
                }),
                stencil_ops: None,
            }
        }),
        ..Default::default()
    });
    encoder.finish()
}

fn at(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * width + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn two_viewports_share_one_device_and_follow_their_cells() {
    let gpu = Gpu::headless().unwrap();
    let mut state = RenderState2D::new(&gpu).unwrap();
    let mut textures = Textures::default();
    let (w, h) = (320u32, 200u32);
    let output = OffscreenTarget::new(&gpu, w, h).unwrap();
    let left = UiRect::new(10.0, 20.0, 100.0, 80.0);
    let right = UiRect::new(160.0, 20.0, 140.0, 160.0);
    let mut a = ViewportTarget::new(&gpu, &mut state, &mut textures, left, 1.0).unwrap();
    let mut b = ViewportTarget::new(&gpu, &mut state, &mut textures, right, 2.0).unwrap();
    assert_eq!(a.size(), (100, 80));
    assert_eq!(b.size(), (280, 320), "DPI scale 2 doubles the pixels");
    assert_ne!(a.texture(), b.texture());

    let draw =
        |a: &ViewportTarget, b: &ViewportTarget, state: &mut RenderState2D, textures: &Textures| {
            output
                .render(&gpu, |gpu, target| {
                    let mut canvas = Canvas::new(w, h).map_err(quasar_frame::error)?;
                    canvas.rect(Rect::new(0.0, 0.0, w as f32, h as f32), [20, 20, 20, 255]);
                    canvas.sprite(a.sprite());
                    canvas.sprite(b.sprite());
                    let ui = state.prepare(
                        gpu,
                        &canvas,
                        textures,
                        target,
                        DisplayOptions::default(),
                        LoadOp::Clear,
                    )?;
                    Ok(vec![
                        clear(gpu, a.target(), [1.0, 0.0, 0.0]),
                        clear(gpu, b.target(), [0.0, 0.0, 1.0]),
                        ui.commands,
                    ])
                })
                .unwrap()
                .rgba
        };
    let rgba = draw(&a, &b, &mut state, &textures);
    assert_eq!(at(&rgba, w, 50, 60), [255, 0, 0]);
    assert_eq!(at(&rgba, w, 250, 150), [0, 0, 255]);
    assert_eq!(at(&rgba, w, 130, 60), [20, 20, 20], "between the cells");
    assert_eq!(at(&rgba, w, 50, 150), [20, 20, 20], "below the left cell");

    // Moving a cell keeps the target; resizing it makes a new one and
    // retires the old image.
    let old = a.texture();
    let moved = UiRect::new(10.0, 110.0, 100.0, 80.0);
    assert!(!a.fit(&gpu, &mut state, &mut textures, moved, 1.0).unwrap());
    assert_eq!(a.texture(), old);
    let grown = UiRect::new(10.0, 110.0, 120.0, 80.0);
    assert!(a.fit(&gpu, &mut state, &mut textures, grown, 1.0).unwrap());
    assert_ne!(a.texture(), old);
    assert_eq!(a.resizes(), 1);
    assert_eq!(textures.dimensions(old), None);
    assert_eq!(a.size(), (120, 80));
    // DPI change: same cell, new pixel size.
    assert!(b.fit(&gpu, &mut state, &mut textures, right, 1.0).unwrap());
    assert_eq!(b.size(), (140, 160));

    let rgba = draw(&a, &b, &mut state, &textures);
    assert_eq!(at(&rgba, w, 50, 60), [20, 20, 20], "the left cell moved");
    assert_eq!(at(&rgba, w, 125, 150), [255, 0, 0]);
    assert_eq!(at(&rgba, w, 250, 150), [0, 0, 255]);

    // Cell coordinates to target pixels.
    assert_eq!(a.to_pixels([60.0, 40.0]), Some([60.0, 40.0]));
    assert_eq!(a.to_pixels([121.0, 40.0]), None);

    a.release(&mut state, &mut textures).unwrap();
    b.release(&mut state, &mut textures).unwrap();
    output.release(&gpu).unwrap();
    gpu.wait().unwrap();
}
