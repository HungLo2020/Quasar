//! Features that draw to a window and into textures of their own. Run under
//! `xvfb-run` with `QUASAR_X11_TESTS=1`; without it the test reports a skip.

#[cfg(target_os = "linux")]
mod x11 {
    use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, run};
    use quasar_frame::*;
    use quasar_render_graph::*;
    use quasar_window::WindowConfig;
    use std::sync::atomic::{AtomicU32, Ordering};
    use vulkanic_gal::*;

    /// Frames that a feature found an image for.
    static DRAWN: AtomicU32 = AtomicU32::new(0);

    /// Goes over a texture of its own, which doesn't
    /// need the window.
    struct Offscreen(Option<TextureView>);

    impl RenderFeature for Offscreen {
        fn name(&self) -> &str {
            "offscreen"
        }
        fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
            let usage = TextureUsages::RENDER_ATTACHMENT;
            let format = frame.info().format;
            let view = self.0.get_or_insert_with(|| {
                texture_2d(&frame.gpu.device, "own", 64, 64, format, usage)
                    .unwrap()
                    .create_view(&Default::default())
            });
            frame.pass_into(&[view], None, (64, 64));
            Ok(FeatureStats::default())
        }
    }

    /// Keeps the graphics card busy for some milliseconds, if the snapshot
    /// says so.
    struct Slow;

    impl RenderFeature for Slow {
        fn name(&self) -> &str {
            "slow"
        }
        fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
            if frame.snapshot.contains::<Slow>() {
                let buffer = frame.gpu.device.create_buffer(&BufferDescriptor {
                    label: None,
                    size: 32 << 20,
                    usage: BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let mut encoder = frame.gpu.encoder("slow");
                for _ in 0..8 {
                    encoder.clear_buffer(&buffer, 0, None);
                }
                frame.push(vec![encoder.finish()]);
            }
            Ok(FeatureStats::default())
        }
    }

    fn is_done(device: &Device, submission: &SubmissionIndex) -> bool {
        let now = PollType::Wait {
            submission_index: Some(submission.clone()),
            timeout: Some(std::time::Duration::ZERO),
        };
        device.poll(now).is_ok()
    }

    /// Whether each `submit` waits until the graphics card has only
    /// `limit` frames left, also when frames fail or have no window.
    fn limits_unfinished(thread: &mut SubmitThread, limit: u32) -> GraphicsResult<()> {
        let (size, _) = thread.surface().unwrap();
        thread.set_presentation(Presentation {
            mode: PresentMode::AutoNoVsync,
            own_thread: true,
            unfinished: Some(limit),
            ..Presentation::default()
        })?;
        let mut submissions = Vec::new();
        for frame in 0..12 {
            let mut snapshot = OwnedSnapshot::new(frame);
            snapshot.insert(Slow);
            match frame {
                4 => _ = snapshot.insert(Fail),
                6 => thread.resize(0, 0)?,
                8 => thread.resize(size.0, size.1)?,
                _ => {}
            }
            thread.submit(snapshot, false)?;
            if thread.pending() > limit as usize {
                let result = thread.try_result().expect("the frame is submitted");
                let finished = frame - u64::from(limit);
                assert_eq!(result.is_err(), finished == 4);
                submissions.push(result.ok().and_then(|r| r.report.submission));
                assert_eq!(
                    submissions.last().unwrap().is_none(),
                    [4, 6, 7].contains(&finished),
                    "{finished}"
                );
            }
            for submission in submissions.iter().flatten() {
                assert!(
                    is_done(&thread.gpu().device, submission),
                    "{limit}: {frame}"
                );
            }
        }
        while thread.pending() > 0 {
            thread.wait_result()?;
        }
        Ok(())
    }

    /// Draws to the window, and fails when the snapshot says so.
    struct Window;

    struct Fail;

    impl RenderFeature for Window {
        fn name(&self) -> &str {
            "window"
        }
        fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
            let info = frame.info();
            let Some(target) = frame.target()? else {
                return Ok(FeatureStats::default());
            };
            assert_eq!(info.size(), target.size());
            assert_eq!(info.format, target.format);
            assert_eq!(info.usage, target.color.texture().usage());
            if frame.snapshot.contains::<Fail>() {
                return Err(error("on purpose"));
            }
            assert!(frame.color_pass()?.is_some());
            DRAWN.fetch_add(1, Ordering::Relaxed);
            Ok(FeatureStats::default())
        }
    }

    #[derive(Default)]
    struct Test {
        output: Option<(Gpu, FrameSurface, Composer)>,
        shown: u32,
    }

    impl Application for Test {
        type Error = GraphicsError;

        fn setup(&mut self, context: &mut AppContext<'_>) -> GraphicsResult<()> {
            let x11 = context.window.unwrap().portal_parent();
            assert!(x11.is_some(), "the window is not on X11");
            let window = context.window.unwrap().shared_native();
            let (width, height) = context.size;
            let (gpu, surface) = FrameSurface::for_window(window, width, height)?;
            let mut composer = Composer::new();
            composer.add(0, Offscreen(None)).add(1, Window);
            self.output = Some((gpu, surface, composer));
            Ok(())
        }

        fn render(&mut self, context: &mut AppContext<'_>) -> GraphicsResult<Flow> {
            let (gpu, surface, composer) = self.output.as_mut().unwrap();
            surface.resize(context.size.0, context.size.1);
            let mut snapshot = RenderSnapshot::new(context.frame);
            let policy = CompletionPolicy::Poll;
            match self.shown {
                3 => {
                    snapshot.insert(Fail);
                    let failed = composer.render_window(gpu, surface, &snapshot, policy);
                    assert!(failed.is_err());
                    snapshot = RenderSnapshot::new(context.frame);
                }
                5 => {
                    surface.resize(0, 0);
                    let shown = composer.render_window(gpu, surface, &snapshot, policy)?;
                    assert!(shown.is_none(), "nothing to draw on");
                    surface.resize(context.size.0, context.size.1);
                }
                // The window is shown also when nothing draws to it.
                7 => assert!(composer.set_enabled("window", false)),
                8 => assert!(composer.set_enabled("window", true)),
                9 => gpu.set_gpu_timestamps(true),
                12 => return Ok(Flow::Exit),
                _ => {}
            }
            if let Some(report) = composer.render_window(gpu, surface, &snapshot, policy)? {
                self.shown += 1;
                assert!(report.submit_nanos > 0 && report.cpu_frame_nanos >= report.submit_nanos);
                assert!(report.prepare_nanos <= report.cpu_frame_nanos);
            }
            assert!(context.frame < 2000, "stuck after {} frames", self.shown);
            Ok(Flow::Continue)
        }

        fn shutdown(&mut self, _: &mut AppContext<'_>) -> GraphicsResult<()> {
            let (gpu, mut surface, mut composer) = self.output.take().unwrap();
            assert_eq!(
                DRAWN.load(Ordering::Relaxed),
                11,
                "all but the disabled one"
            );
            composer.release(&gpu)?;
            surface.finish(&gpu)?;

            // On a thread of its own, with changes between frames.
            let modes = surface.present_modes(&gpu);
            let mut thread = SubmitThread::spawn(gpu, Output::Surface(surface), |_| {
                let mut composer = Composer::new();
                composer.add(0, Offscreen(None)).add(1, Window).add(2, Slow);
                Ok(composer)
            })?;
            let size = thread.surface().unwrap().0;
            let wanted = |mode, latency, own_thread| Presentation {
                mode,
                latency,
                own_thread,
                unfinished: None,
            };
            let changes = [
                wanted(PresentMode::Fifo, 1, false),
                wanted(PresentMode::Mailbox, 2, true),
                wanted(PresentMode::AutoNoVsync, 0, true),
                wanted(PresentMode::Immediate, 2, false),
            ];
            for change in changes {
                thread.set_presentation(change)?;
                assert_eq!(thread.surface(), Some((size, change)));
                for frame in 0..4 {
                    thread.submit(OwnedSnapshot::new(frame), false)?;
                    assert!(thread.wait_result()?.presented, "{change:?}");
                }
            }
            for limit in [2, 0, 1] {
                limits_unfinished(&mut thread, limit)?;
            }
            thread.set_presentation(changes[3])?;
            let (gpu, output, _) = thread.finish()?;
            let Output::Surface(mut surface) = output else {
                unreachable!()
            };
            let last = surface.presentation();
            assert_eq!(last.latency, 2);
            assert!(modes.contains(&last.mode) || last.mode == PresentMode::AutoNoVsync);
            surface.finish(&gpu)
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
            title: "Composer".into(),
            application_id: "quasar-render-graph-test".into(),
            size: (320, 240),
            ..WindowConfig::default()
        });
        run(Test::default(), config).expect("the run ends cleanly");
        println!("window: ok");
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    x11::main();
    #[cfg(not(target_os = "linux"))]
    eprintln!("skipped: runs on Linux/X11");
}
