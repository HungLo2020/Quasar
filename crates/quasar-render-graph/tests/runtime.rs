#![cfg(feature = "runtime")]

use quasar_frame::{Gpu, GraphicsResult, OffscreenTarget};
use quasar_render_graph::runtime::*;
use quasar_render_graph::*;
use quasar_runtime::prelude::*;
use std::time::Duration;

#[derive(Clone, Copy)]
struct Shade(f64);

struct Clear;

impl RenderFeature for Clear {
    fn name(&self) -> &str {
        "clear"
    }
    fn prepare(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        let shade = ctx.snapshot.get::<Shade>().map_or(0.0, |s| s.0);
        let mut encoder = ctx.gpu.encoder("clear");
        drop(
            encoder.begin_render_pass(&vulkanic_gal::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(vulkanic_gal::RenderPassColorAttachment {
                    view: &ctx.target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: vulkanic_gal::Operations {
                        load: vulkanic_gal::LoadOp::Clear(vulkanic_gal::Color {
                            r: shade,
                            g: shade,
                            b: shade,
                            a: 1.0,
                        }),
                        store: vulkanic_gal::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            }),
        );
        Ok(FeatureOutput::new(vec![encoder.finish()]))
    }
}

/// Extract: the shade is the tick count over ten.
fn extract(clock: Res<Clock>, mut out: ResMut<Extracted>) {
    out.insert(Shade(clock.tick() as f64 / 10.0));
}

fn app(threaded: bool) -> App {
    let mut app = App::new();
    app.add_plugins(RenderGraphPlugin)
        .add_systems(Extract, extract)
        .insert_resource(RenderRequests {
            readback: true,
            ..Default::default()
        });
    let gpu = Gpu::headless().unwrap();
    let composer = || {
        let mut composer = Composer::new();
        composer.add(0, Clear);
        composer
    };
    let renderer = if threaded {
        let target = OffscreenTarget::new(&gpu, 8, 8).unwrap();
        Renderer::threaded(
            SubmitThread::spawn(gpu, Output::Offscreen(target), move |_| Ok(composer())).unwrap(),
        )
    } else {
        let composer = composer();
        Renderer::inline_offscreen(gpu, composer, 8, 8).unwrap()
    };
    app.world_mut().insert_non_send(renderer);
    app
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn extract_then_render_inline_and_threaded() {
    for threaded in [false, true] {
        let mut app = app(threaded);
        for _ in 0..5 {
            app.frame(Duration::from_millis(50));
        }
        flush(app.world_mut()).unwrap();
        let last = app.world().resource::<LastFrame>().clone();
        assert_eq!(last.finished, 5, "threaded={threaded}");
        assert_eq!(last.frame, 4);
        // Tick 5 extracted a shade of 0.5 (sRGB-unaware Rgba8Unorm).
        assert_eq!(&last.rgba.unwrap()[..4], &[128, 128, 128, 255]);
        let gpu = app.world().resource::<RenderDevice>().0.clone();
        for timed in [true, false] {
            app.world_mut().resource_mut::<RenderRequests>().gpu_times = timed;
            app.frame(Duration::ZERO);
            assert_eq!(gpu.gpu_timestamps_enabled(), timed, "it is the renderer's");
        }
        let mut renderer = app.world_mut().remove_non_send::<Renderer>().unwrap();
        renderer.resize(16, 4).unwrap();
        renderer.resize(0, 0).unwrap();
        app.world_mut().insert_non_send(renderer);
        app.frame(Duration::ZERO);
        flush(app.world_mut()).unwrap();
        let rgba = app.world().resource::<LastFrame>().rgba.clone();
        assert_eq!(rgba.unwrap().len(), 16 * 4 * 4);
        let mut renderer = app.world_mut().remove_non_send::<Renderer>().unwrap();
        renderer.shutdown().unwrap();
    }
}
