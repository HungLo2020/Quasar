use quasar_icons::{BUILTIN, IconSet, MAX_ICON_PIXELS};

fn alpha(icon: &quasar_icons::Icon, x: u32, y: u32) -> u8 {
    icon.rgba[((y * icon.size + x) * 4 + 3) as usize]
}

#[test]
fn every_builtin_icon_draws_in_white_and_fits() {
    let mut set = IconSet::builtin();
    assert_eq!(
        set.names().collect::<Vec<_>>(),
        BUILTIN,
        "sorted, no doubles"
    );
    for name in BUILTIN {
        for size in [16, 20, 24, 32, 48] {
            let icon = set.render(name, size).unwrap();
            assert_eq!(icon.rgba.len(), (size * size * 4) as usize);
            let pixels = || icon.rgba.as_chunks::<4>().0.iter();
            let covered = pixels().map(|p| u32::from(p[3])).sum::<u32>() / 255;
            assert!(covered > size / 3, "{name} at {size}: {covered}");
            assert!(
                pixels().filter(|p| p[3] > 0).all(|p| p[..3] == [255; 3]),
                "{name} at {size} is not all white"
            );
            for i in 0..size {
                for (x, y) in [(i, 0), (i, size - 1), (0, i), (size - 1, i)] {
                    assert!(alpha(&icon, x, y) < 200, "{name} at {size} is cut off");
                }
            }
        }
    }
}

#[test]
fn straight_lines_are_whole_pixels_at_one_and_two_times() {
    let mut set = IconSet::builtin();
    for (size, thick) in [(16, 1), (32, 2)] {
        let menu = set.render("menu", size).unwrap();
        let column: Vec<u8> = (0..size).map(|y| alpha(&menu, size / 2, y)).collect();
        assert!(column.iter().all(|&a| a == 0 || a == 255), "{column:?}");
        assert_eq!(column.iter().filter(|&&a| a == 255).count(), 3 * thick);
    }
}

#[test]
fn a_program_adds_and_replaces_icons() {
    let mut set = IconSet::empty();
    assert!(set.render("logo", 8).is_none());
    let wide = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"><path fill="#ff0000" d="M0 0h4v4H0z"/><path fill="currentColor" d="M4 0h4v4H4z"/></svg>"##;
    set.add_svg("logo", wide).unwrap();
    let logo = set.render("logo", 8).unwrap();
    let at = |x: usize, y: usize| &logo.rgba[(y * 8 + x) * 4..][..4];
    assert_eq!(at(1, 1), [0, 0, 0, 0], "above a wide icon");
    assert_eq!(at(1, 4), [255, 0, 0, 255], "its own colour");
    assert_eq!(at(6, 4), [255, 255, 255, 255], "currentColor");
    assert!(std::sync::Arc::ptr_eq(
        &logo,
        &set.render("logo", 8).unwrap()
    ));

    let half = br##"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><path fill="#0000ff" fill-opacity="0.5" d="M0 0h1v1H0z"/></svg>"##;
    set.add_svg("logo", half).unwrap();
    let half = set.render("logo", 1).unwrap();
    assert_eq!(half.rgba[..3], [0, 0, 255], "straight alpha");
    assert!((127..=128).contains(&half.rgba[3]));

    let error = set.add_svg("bad", b"not an svg").unwrap_err();
    assert!(error.to_string().starts_with("icon \"bad\""), "{error}");
    assert!(!set.contains("bad"));
    assert!(set.render("logo", 0).is_none());
    assert!(set.render("logo", MAX_ICON_PIXELS + 1).is_none());
}
