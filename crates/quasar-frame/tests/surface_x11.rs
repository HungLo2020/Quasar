//! A window's surface that changes size, has none for a while, and whose
//! drawing fails or is cancelled, first with one thread and then with two. Run under `xvfb-run` with `QUASAR_X11_TESTS=1`; without it
//! the test reports a skip.

#[cfg(target_os = "linux")]
mod x11 {
    use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, run};
    use quasar_frame::{
        CompletionPolicy, FrameSurface, Gpu, GraphicsError, GraphicsResult, Presentation,
        RenderTarget, error,
    };
    use quasar_window::{WindowConfig, winit::dpi::LogicalSize};
    use vulkanic_gal::*;

    #[derive(Default)]
    struct Test {
        surface: Option<(Gpu, FrameSurface)>,
        drawn: u32,
        own_thread: bool,
    }

    fn is_done(device: &Device, submission: &SubmissionIndex) -> bool {
        let now = PollType::Wait {
            submission_index: Some(submission.clone()),
            timeout: Some(std::time::Duration::ZERO),
        };
        device.poll(now).is_ok()
    }

    /// Work that takes the graphics card some milliseconds.
    fn slow(gpu: &Gpu, target: &RenderTarget) -> GraphicsResult<Vec<CommandBuffer>> {
        let size = 32 << 20;
        let buffer = gpu.device.create_buffer(&BufferDescriptor {
            label: None,
            size,
            usage: BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.encoder("slow");
        for _ in 0..8 {
            encoder.clear_buffer(&buffer, 0, None);
        }
        let mut commands = vec![encoder.finish()];
        commands.extend(clear(gpu, target)?);
        Ok(commands)
    }

    fn clear(gpu: &Gpu, target: &RenderTarget) -> GraphicsResult<Vec<CommandBuffer>> {
        let mut encoder = gpu.encoder("clear");
        drop(encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &target.color,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(Color::GREEN),
                    store: StoreOp::Store,
                },
            })],
            ..Default::default()
        }));
        Ok(vec![encoder.finish()])
    }

    impl Application for Test {
        type Error = GraphicsError;

        fn setup(&mut self, context: &mut AppContext<'_>) -> GraphicsResult<()> {
            let x11 = context.window.unwrap().portal_parent();
            assert!(x11.is_some(), "the window is not on X11");
            let window = context.window.unwrap().shared_native();
            let (width, height) = context.size;
            self.surface = Some(FrameSurface::for_window(window, width, height)?);
            Ok(())
        }

        fn render(&mut self, context: &mut AppContext<'_>) -> GraphicsResult<Flow> {
            let window = context.window.unwrap();
            let (gpu, surface) = self.surface.as_mut().unwrap();
            let (width, height) = context.size;
            surface.resize(width, height);
            // Without a depth texture first, then with one, then without.
            let depth = (4..8).contains(&self.drawn);
            surface.set_depth(depth);
            let drawn = surface.render(gpu, CompletionPolicy::Poll, |gpu, target| {
                assert_eq!(target.depth.is_some(), depth);
                if let Some(view) = &target.depth {
                    let texture = view.texture();
                    assert_eq!((texture.width(), texture.height()), target.size());
                }
                clear(gpu, target)
            })?;
            self.drawn += u32::from(drawn.is_some());
            match self.drawn {
                3 => {
                    let _ = window
                        .native()
                        .request_inner_size(LogicalSize::new(480, 360));
                }
                6 => window.set_fullscreen(true),
                9 => window.set_fullscreen(false),
                12 => {
                    surface.resize(0, 0);
                    let drawn = surface.render(gpu, CompletionPolicy::Poll, clear)?;
                    assert!(drawn.is_none(), "nothing to draw on");
                }
                15 => {
                    // More of them than the window has images.
                    for _ in 0..8 {
                        let failed = surface
                            .render(gpu, CompletionPolicy::Poll, |_, _| Err(error("on purpose")));
                        assert!(failed.is_err(), "no image was left");
                        let frame = surface.acquire(gpu)?.expect("an image");
                        surface.cancel(frame);
                    }
                    let shown = surface.render(gpu, CompletionPolicy::Poll, clear)?;
                    assert!(shown.is_some());
                    assert!(!surface.needs_resize(), "it is made again only once");
                }
                18 if self.own_thread => return Ok(Flow::Exit),
                18 => {
                    self.own_thread = true;
                    self.drawn = 0;
                    let wanted = Presentation {
                        own_thread: true,
                        ..surface.presentation()
                    };
                    surface.set_presentation(gpu, wanted)?;
                    assert_eq!(surface.presentation(), wanted);
                }
                _ => {}
            }
            assert!(context.frame < 2000, "stuck after {} frames", self.drawn);
            Ok(Flow::Continue)
        }

        fn shutdown(&mut self, _: &mut AppContext<'_>) -> GraphicsResult<()> {
            let (gpu, mut surface) = self.surface.take().unwrap();
            // Back to one thread, with an image that no frame has used.
            let one = Presentation {
                own_thread: false,
                ..surface.presentation()
            };
            surface.set_presentation(&gpu, one)?;
            assert!(
                surface
                    .render(&gpu, CompletionPolicy::Poll, clear)?
                    .is_some()
            );
            surface.set_presentation(
                &gpu,
                Presentation {
                    own_thread: true,
                    ..one
                },
            )?;
            for policy in [
                CompletionPolicy::Poll,
                CompletionPolicy::Wait,
                CompletionPolicy::Poll,
            ] {
                assert!(surface.render(&gpu, policy, clear)?.is_some());
            }
            // Work that doesn't wait for the image, also twice for one frame
            // and for one that isn't shown.
            for i in 0..12 {
                let started = std::time::Instant::now();
                for _ in 0..1 + i % 2 {
                    let work = vec![gpu.encoder("early").finish()];
                    surface.submit_early(&gpu, work, started);
                }
                let frame = surface.acquire(&gpu)?.expect("an image");
                if i % 5 == 4 {
                    surface.cancel(frame);
                    continue;
                }
                let commands = clear(&gpu, &frame.target)?;
                surface.present(&gpu, frame, commands, CompletionPolicy::Poll)?;
            }
            // Presented on another thread: here a software driver waits for
            // the frame's work.
            for unfinished in [Some(2), Some(0), Some(1)] {
                let limited = Presentation {
                    mode: PresentMode::AutoNoVsync,
                    own_thread: true,
                    unfinished,
                    ..one
                };
                surface.set_presentation(&gpu, limited)?;
                assert_eq!(surface.presentation(), limited);
                let mut frames = Vec::new();
                for i in 0..6 {
                    if i == 3 {
                        // A frame that fails doesn't count.
                        let failed =
                            surface.render(&gpu, CompletionPolicy::Poll, |_, _| Err(error("no")));
                        assert!(failed.is_err());
                    }
                    let shown = surface.render(&gpu, CompletionPolicy::Poll, slow)?;
                    let report = shown.expect("an image");
                    let waited = report.blocking_waits == 1;
                    assert_eq!(waited, i >= unfinished.unwrap(), "{unfinished:?}: {i}");
                    frames.push(report.submission.unwrap());
                    for frame in frames.iter().rev().skip(unfinished.unwrap() as usize) {
                        assert!(is_done(&gpu.device, frame), "{unfinished:?}: frame {i}");
                    }
                }
            }
            // Another limit alone leaves the window's images as they are, also
            // the one that a frame has. Other changes can't.
            let frame = surface.acquire(&gpu)?.expect("an image");
            let mut wanted = Presentation {
                unfinished: Some(3),
                ..surface.presentation()
            };
            surface.set_presentation(&gpu, wanted)?;
            assert_eq!(surface.presentation(), wanted);
            wanted.latency += 1;
            assert!(surface.set_presentation(&gpu, wanted).is_err());
            assert!(surface.needs_resize());
            surface.cancel(frame);
            surface.set_presentation(&gpu, wanted)?;
            assert!(!surface.needs_resize());
            surface.finish(&gpu)?;
            drop(surface);
            gpu.wait()?;
            let left = gpu.instance.generate_report().unwrap().hub;
            assert_eq!(left.buffers.num_kept_from_user, 0);
            assert_eq!(left.textures.num_kept_from_user, 0);
            assert_eq!(left.texture_views.num_kept_from_user, 0);
            Ok(())
        }
    }

    impl DesktopApplication for Test {}

    // winit wants its event loop on the main thread: this test has no harness.
    pub fn main() {
        if std::env::var_os("QUASAR_X11_TESTS").is_none() {
            eprintln!("skipped: set QUASAR_X11_TESTS=1 under an X server (xvfb-run)");
            return;
        }
        let config = AppConfig::for_window(WindowConfig {
            title: "Surface".into(),
            application_id: "quasar-frame-test".into(),
            size: (320, 240),
            ..WindowConfig::default()
        });
        run(Test::default(), config).expect("the run ends cleanly");
        println!("surface: ok");
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    x11::main();
    #[cfg(not(target_os = "linux"))]
    eprintln!("skipped: runs on Linux/X11");
}
