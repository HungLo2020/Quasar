use quasar_diagnostics::Diagnostics;
use quasar_frame::Gpu;
use quasar_frame::OffscreenTarget;
use starfall::render::Graphics;
use starfall::settings::{GameCli, GameSettings};
use starfall::world::{GameRules, GameWorld};

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn world_and_hud_render_to_a_non_uniform_offscreen_frame() {
    let settings = GameSettings::load(
        &quasar_config::CommonArgs::default(),
        &GameCli {
            ticks: 30,
            ..GameCli::default()
        },
    )
    .unwrap();
    let content = starfall::load_content_blocking(&settings, &Diagnostics::disabled()).unwrap();
    let world = GameWorld::new(content.level, GameRules::default()).unwrap();
    let gal = Gpu::headless().unwrap();
    let mut graphics = Graphics::new(&gal, &content.texture).unwrap();
    let target = OffscreenTarget::new(&gal, 320, 180).unwrap();
    let report = target
        .render(&gal, |gal, target| {
            graphics.commands(gal, target, &world, None)
        })
        .unwrap();
    assert_eq!(report.rgba.len(), 320 * 180 * 4);
    let colors: std::collections::BTreeSet<_> =
        report.rgba.as_chunks::<4>().0.iter().copied().collect();
    assert!(colors.len() > 16, "offscreen frame is unexpectedly uniform");
    assert!(graphics.last_stats().draws > 10);
    target.release(&gal).unwrap();
    graphics.release(&gal).unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn offscreen_dimensions_are_validated() {
    assert!(quasar_frame::OffscreenTarget::new(&Gpu::headless().unwrap(), 0, 10).is_err());
}

/// The submit thread draws the same pixels as inline composition and
/// measures every frame.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn submit_thread_frames_match_inline_frames() {
    use quasar_render_graph::{Output, SubmitThread};
    use starfall::render::owned_snapshot;
    use starfall::world::GameInput;

    let settings =
        GameSettings::load(&quasar_config::CommonArgs::default(), &GameCli::default()).unwrap();
    let content = starfall::load_content_blocking(&settings, &Diagnostics::disabled()).unwrap();
    let mut world = GameWorld::new(content.level.clone(), GameRules::default()).unwrap();
    let mut worlds = Vec::new();
    for tick in 0..60 {
        world.update(GameInput {
            forward: 1.0,
            turn: if tick % 20 < 10 { 1.0 } else { -1.0 },
            shoot: tick % 7 == 0,
            ..GameInput::default()
        });
        if tick % 12 == 0 {
            worlds.push(world.clone());
        }
    }
    let (width, height) = (240, 135);

    let gal = Gpu::headless().unwrap();
    let mut graphics = Graphics::new(&gal, &content.texture).unwrap();
    let target = OffscreenTarget::new(&gal, width, height).unwrap();
    let inline: Vec<Vec<u8>> = worlds
        .iter()
        .map(|w| {
            target
                .render(&gal, |gal, t| graphics.commands(gal, t, w, None))
                .unwrap()
                .rgba
        })
        .collect();
    assert_eq!(
        graphics.composer.names(),
        vec!["starfall.world", "starfall.hud"]
    );
    target.release(&gal).unwrap();
    graphics.release(&gal).unwrap();
    gal.wait().unwrap();

    let gal = Gpu::headless().unwrap();
    let target = OffscreenTarget::new(&gal, width, height).unwrap();
    let texture = content.texture.clone();
    let mut thread = SubmitThread::spawn(gal, Output::Offscreen(target), move |gal| {
        starfall::render::composer(gal, &texture)
    })
    .unwrap();
    for (frame, w) in worlds.iter().enumerate() {
        thread
            .submit(owned_snapshot(frame as u64, w, [0.; 3]), true)
            .unwrap();
    }
    let (gal, output, results) = thread.finish().unwrap();
    assert_eq!(results.len(), inline.len());
    for (i, result) in results.iter().enumerate() {
        assert_eq!(result.frame, i as u64);
        assert!(
            result.rgba.as_ref().unwrap() == &inline[i],
            "frame {i} differs"
        );
        assert!(result.report.cpu_frame_nanos > 0, "frame time is measured");
        let names: Vec<_> = result
            .compose
            .features
            .iter()
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(names, ["starfall.world", "starfall.hud"]);
        assert!(result.compose.totals().draws > 10);
    }
    if let Output::Offscreen(target) = output {
        target.release(&gal).unwrap();
    }
    gal.wait().unwrap();
}
