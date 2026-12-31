use quasar_input::Key;
use quasar_runtime::prelude::*;
use quasar_test::*;
use std::time::Duration;

#[derive(Resource, Default)]
struct Moves(Vec<(u64, i32)>);

fn movement(input: Res<Input>, clock: Res<Clock>, mut moves: ResMut<Moves>) {
    let mut dx = 0;
    if input.0.held(Key::KeyD) {
        dx += 1;
    }
    if input.0.pressed(Key::Space) {
        dx += 100;
    }
    if dx != 0 {
        moves.0.push((clock.tick(), dx));
    }
}

#[test]
fn scripted_input_drives_a_headless_app_reproducibly() {
    let script = InputScript::parse(
        "# walk right for two frames, jump once\n1 press D\n3 release D\n3 tap Space\n5 exit 0\n",
    )
    .unwrap();
    let run = || {
        let mut app = App::new();
        app.set_clock(Clock::new(20.0, 4))
            .init_resource::<Moves>()
            .add_plugins(ScriptedInputPlugin(script.clone()))
            .add_systems(FixedTick, movement);
        let mut frames = 0;
        while app.exit_requested().is_none() {
            app.frame(Duration::from_millis(50));
            frames += 1;
        }
        (frames, app.world().resource::<Moves>().0.clone())
    };
    let (frames, moves) = run();
    assert_eq!(frames, 5);
    assert_eq!(moves, vec![(1, 1), (2, 1), (3, 100)]);
    assert_eq!(run().1, moves);
}

#[test]
fn script_errors_name_the_line() {
    let err = InputScript::parse("1 press D\n2 hop X\n").unwrap_err();
    assert_eq!(err.line, 2);
    assert!(InputScript::parse("0 press D").is_err());
    assert!(InputScript::parse("1 press NotAKey").is_err());
}

#[derive(Resource, Default)]
struct Loaded(u32);

#[test]
fn capture_gate_waits_for_a_settled_world() {
    let mut app = App::new();
    app.init_resource::<Loaded>()
        .add_systems(FixedTick, |mut l: ResMut<Loaded>| l.0 = (l.0 + 7).min(100));
    let ran = run_until(&mut app, 3, 100, |w| w.resource::<Loaded>().0 == 100).unwrap();
    assert_eq!(ran, 15 + 2);
    let mut never = App::new();
    assert_eq!(
        run_until(&mut never, 1, 10, |_| false),
        Err(GateTimeout { ticks: 10 })
    );
}

#[derive(Resource, Default, Clone)]
struct Mailbox(Vec<u64>);

#[test]
fn lockstep_ticks_apps_in_order_and_exchanges() {
    let mut ls = LockStep::new();
    for name in ["server", "bot1", "bot2"] {
        let mut app = App::new();
        app.init_resource::<Mailbox>().add_systems(
            FixedTick,
            |clock: Res<Clock>, mut m: ResMut<Mailbox>| {
                m.0.push(clock.tick());
            },
        );
        ls.add(name, app);
    }
    let ran = ls.run(10, |tick, apps| {
        // The server "sends" its last tick to each bot.
        let last = *apps[0].1.world().resource::<Mailbox>().0.last().unwrap();
        assert_eq!(last, tick);
        for (_, bot) in &mut apps[1..] {
            assert_eq!(bot.world().resource::<Clock>().tick(), tick);
        }
    });
    assert_eq!(ran, 10);
    assert_eq!(
        ls.app("bot2")
            .unwrap()
            .world()
            .resource::<Mailbox>()
            .0
            .len(),
        10
    );
}

#[test]
fn golden_images_pass_fail_and_write_diffs() {
    let dir = tempfile::tempdir().unwrap();
    let mut pixels = vec![10u8; 8 * 8 * 4];
    let image = RgbaImage::new(8, 8, pixels.clone());
    image.save_png(&dir.path().join("scene.png")).unwrap();
    let golden = GoldenImage::new(dir.path(), "scene", Tolerance::EXACT);
    assert!(golden.check(&image).is_ok());
    pixels[0] = 200;
    let changed = RgbaImage::new(8, 8, pixels);
    assert!(golden.check(&changed).is_err());
    assert!(dir.path().join("scene.diff.png").exists());
    let loose = GoldenImage::new(
        dir.path(),
        "scene",
        Tolerance {
            channel: 0,
            max_differing: 0.02,
        },
    );
    assert!(loose.check(&changed).is_ok());
    let (diff, _) = ImageDiff::compare(&image, &changed, Tolerance::EXACT);
    assert_eq!((diff.differing, diff.max_channel), (1, 190));
    assert_eq!(
        diff.first_differing,
        [quasar_test::PixelDiff {
            x: 0,
            y: 0,
            expected: [10; 4],
            actual: [200, 10, 10, 10],
        }]
    );
    let message = golden.check(&changed).unwrap_err();
    assert!(
        message.contains("(0, 0) expected [10, 10, 10, 10] actual [200, 10, 10, 10]"),
        "{message}"
    );
    // Many differences: the first few in row order, then a count.
    let other = RgbaImage::new(8, 8, vec![0; 8 * 8 * 4]);
    let (diff, _) = ImageDiff::compare(&image, &other, Tolerance::EXACT);
    assert_eq!(diff.first_differing.len(), quasar_test::PIXEL_DIFF_SAMPLES);
    assert_eq!(
        (diff.first_differing[7].x, diff.first_differing[7].y),
        (7, 0)
    );
    assert!(diff.to_string().ends_with("... 56 more"));
}

#[test]
fn image_diff_counts_pixels_at_strict_channel_and_fraction_boundaries() {
    // Four pixels: unchanged, exactly within tolerance, alpha-only mismatch,
    // and multiple channels outside tolerance (still one differing pixel).
    let expected = RgbaImage::new(2, 2, [20, 40, 60, 80].repeat(4));
    let actual = RgbaImage::new(
        2,
        2,
        vec![
            20, 40, 60, 80, 22, 38, 60, 80, 20, 40, 60, 83, 17, 44, 60, 80,
        ],
    );
    let tolerance = Tolerance {
        channel: 2,
        max_differing: 0.5,
    };
    let (diff, map) = ImageDiff::compare(&expected, &actual, tolerance);
    assert_eq!((diff.differing, diff.total, diff.max_channel), (2, 4, 4));
    assert!(!diff.size_mismatch);
    assert!(diff.passes(tolerance));
    assert!(!diff.passes(Tolerance {
        max_differing: 0.49,
        ..tolerance
    }));
    assert_eq!(
        diff.first_differing,
        [
            PixelDiff {
                x: 0,
                y: 1,
                expected: [20, 40, 60, 80],
                actual: [20, 40, 60, 83],
            },
            PixelDiff {
                x: 1,
                y: 1,
                expected: [20, 40, 60, 80],
                actual: [17, 44, 60, 80],
            },
        ]
    );
    assert_eq!(
        map,
        RgbaImage::new(
            2,
            2,
            vec![
                5, 10, 15, 255, 5, 9, 15, 255, 255, 0, 255, 255, 255, 0, 255, 255
            ],
        )
    );
    let (exact, _) = ImageDiff::compare(&expected, &actual, Tolerance::EXACT);
    assert_eq!((exact.differing, exact.total, exact.max_channel), (3, 4, 4));
    assert!(!exact.passes(Tolerance::EXACT));

    // Max channel delta is reported even when no pixel exceeds tolerance.
    let (within, _) = ImageDiff::compare(
        &expected,
        &actual,
        Tolerance {
            channel: 4,
            max_differing: 0.0,
        },
    );
    assert_eq!((within.differing, within.max_channel), (0, 4));
    assert!(within.first_differing.is_empty());
}

#[test]
fn image_diff_rejects_equal_byte_counts_with_different_dimensions() {
    let pixels = [20, 40, 60, 80].repeat(6);
    let expected = RgbaImage::new(2, 3, pixels.clone());
    let actual = RgbaImage::new(3, 2, pixels);
    let tolerance = Tolerance {
        channel: u8::MAX,
        max_differing: 1.0,
    };
    let (diff, map) = ImageDiff::compare(&expected, &actual, tolerance);
    assert!(diff.size_mismatch);
    assert!(!diff.passes(tolerance));
    assert_eq!((diff.differing, diff.total), (0, 0));
    assert!(diff.first_differing.is_empty());
    assert_eq!(map, actual);
}

#[test]
fn rgba_image_constructor_rejects_short_and_long_buffers() {
    for len in [15, 17] {
        let result = std::panic::catch_unwind(|| RgbaImage::new(2, 2, vec![0; len]));
        assert!(result.is_err(), "accepted {len} bytes for a 2x2 RGBA image");
    }
}

#[test]
fn a_plain_verifier_compares_at_the_call_site() {
    use quasar_test::{Authority, Verifier, VerifySettings};
    let mut verify = Verifier::new(VerifySettings {
        authority: Authority::New,
        ..VerifySettings::default()
    });
    assert!(verify.is_on());
    assert_eq!(verify.step("palette", 3, || 1, || 2), 2);
    assert_eq!(verify.step("palette", 4, || 5, || 5), 5);
    let report = verify.take_report();
    assert_eq!(report.compared("palette"), 2);
    assert_eq!(
        report
            .first()
            .map(|m| (m.tick, m.old.as_str(), m.new.as_str())),
        Some((3, "1", "2"))
    );
    // Off unless the variable is set.
    let off = Verifier::from_env("QUASAR_TEST_UNSET_VERIFY_VAR", Authority::Old);
    assert!(!off.is_on());
    let mut strict = Verifier::new(VerifySettings {
        fail_fast: true,
        ..VerifySettings::default()
    });
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        strict.step("light", 9, || 1, || 2);
    }));
    assert!(panic.is_err());
}

#[derive(Resource, Default)]
struct Total(i64);

#[test]
fn verify_mode_compares_and_applies_the_authority() {
    let build = |authority| {
        let mut app = App::new();
        app.init_resource::<Total>()
            .insert_resource(VerifySettings {
                authority,
                ..Default::default()
            })
            .add_verified(
                FixedTick,
                "sum",
                |w: &mut World| w.resource::<Clock>().tick() as i64,
                // The new implementation is wrong from tick 4.
                |w: &mut World| {
                    let t = w.resource::<Clock>().tick() as i64;
                    if t >= 4 { t + 1 } else { t }
                },
                |w: &mut World, v: i64| w.resource_mut::<Total>().0 += v,
            );
        app.run_ticks(6);
        app
    };
    let old = build(Authority::Old);
    let report = old.world().resource::<VerifyReport>();
    assert_eq!(report.compared("sum"), 6);
    assert_eq!(report.first().unwrap().tick, 4);
    assert_eq!(report.mismatches.len(), 3);
    assert_eq!(old.world().resource::<Total>().0, 21);
    let new = build(Authority::New);
    assert_eq!(new.world().resource::<Total>().0, 24);
}
