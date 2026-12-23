use quasar_assets::AssetFiles;
use quasar_math::Vec3;
use quasar_terrain::*;
use std::collections::BTreeSet;
use std::sync::Arc;

fn hills() -> Land {
    Land::new(
        Arc::new(Hills::new(3)),
        Grounds::default(),
        LandSettings::default(),
    )
}

fn flat(size: f32) -> Land {
    let settings = LandSettings {
        size: [size; 2],
        spacing: 1.0,
    };
    Land::new(Arc::new(|_: f32, _: f32| 2.0), Grounds::default(), settings)
}

fn brush(x: f32, z: f32, radius: f32) -> Brush {
    Brush {
        at: [x, z],
        radius,
        soft: 0.5,
    }
}

#[test]
fn heights_between_points_lie_on_the_triangles_that_are_drawn() {
    let shape = |x: f32, z: f32| if (x, z) == (1.0, 0.0) { 4.0 } else { 0.0 };
    let land = Land::new(Arc::new(shape), Grounds::default(), LandSettings::default());
    assert_eq!(land.height(1.0, 0.0), Some(4.0));
    assert_eq!(land.height(0.75, 0.25), Some(2.0));
    // The other triangle of the cell doesn't reach that point.
    assert_eq!(land.height(0.25, 0.75), Some(0.0));
}

#[test]
fn strokes_change_the_land_and_are_saved_readably() {
    let mut land = flat(256.0);
    land.apply(&brush(10.0, -4.0, 6.0), &Stroke::Raise(3.0))
        .unwrap();
    assert_eq!(land.height(10.0, -4.0), Some(5.0));
    assert_eq!(land.height(17.0, -4.0), Some(2.0));
    land.apply(&brush(70.0, 0.0, 5.0), &Stroke::Cut);
    assert_eq!(land.height(70.2, 0.2), None);
    let paint = Stroke::Paint {
        ground: "rock".into(),
        strength: 1.0,
    };
    land.apply(&brush(-30.0, -30.0, 8.0), &paint);
    assert_eq!(land.ground(-30.0, -30.0), Some("rock"));
    assert_eq!(land.ground(-50.0, -30.0), Some("grass"));
    assert!(
        land.apply(&brush(500.0, 0.0, 5.0), &Stroke::Raise(1.0))
            .is_none()
    );

    let folder = tempfile::tempdir().unwrap();
    let which = land.take_unsaved();
    assert!(!which.is_empty() && !land.has_unsaved());
    land.changes()
        .save(folder.path(), &which, land.grounds())
        .unwrap();
    let (again, problems) = Changes::load(&AssetFiles::folder(folder.path()), "", land.grounds());
    assert_eq!(problems, Vec::<String>::new());
    let mut copy = flat(256.0);
    copy.set_changes(again);
    for z in -40..40 {
        for x in -40..80 {
            let (x, z) = (x as f32 + 0.3, z as f32 + 0.6);
            assert_eq!(copy.height(x, z), land.height(x, z));
            assert_eq!(copy.cover(x, z), land.cover(x, z));
        }
    }
    let text = std::fs::read_to_string(folder.path().join("-1_-1.json")).unwrap();
    assert!(text.contains("\"rock\"") && text.contains(" x"), "{text}");

    // Undoing everything takes the file away.
    copy.apply(&brush(-30.0, -30.0, 40.0), &Stroke::Unpaint(1.0));
    copy.apply(
        &Brush {
            soft: 0.0,
            ..brush(-30.0, -30.0, 40.0)
        },
        &Stroke::Unpaint(1.0),
    );
    let which = BTreeSet::from([(-1, -1)]);
    copy.changes()
        .save(folder.path(), &which, copy.grounds())
        .unwrap();
    assert!(!folder.path().join("-1_-1.json").exists());
}

#[test]
fn a_file_with_a_mistake_says_where() {
    let mut changes = Changes::default();
    let bad = r#"{"format": 1, "raised": ["5 x12", "7 x99"]}"#;
    let e = changes
        .read_json((0, 0), bad, &Grounds::default())
        .unwrap_err();
    assert!(e.to_string().contains("line 2 has a wrong 'x99'"), "{e}");
    let e = Grounds::from_json(r#"{"format": 1, "grounds": []}"#).unwrap_err();
    assert!(e.to_string().contains("1 to 8"), "{e}");
}

#[test]
fn pictures_keep_their_heights() {
    let values: Vec<u16> = (0..64 * 32).map(|i| (i * 31) as u16).collect();
    let picture = HeightPicture::new(64, 32, values).unwrap();
    let again = HeightPicture::read(&picture.to_png().unwrap()).unwrap();
    assert_eq!(again, picture);
    let shape = PictureShape {
        picture,
        size: [630.0, 310.0],
        range: [10.0, 110.0],
    };
    assert_eq!(shape.height(-315.0, -155.0), 10.0);
    let top = 10.0 + 100.0 * (63.0 * 31.0) / 65535.0;
    assert!((shape.height(315.0, -155.0) - top).abs() < 1e-3);
}

#[test]
fn rays_find_the_ground_and_pass_through_holes() {
    let mut land = hills();
    let from = Vec3::new(40.0, 400.0, 70.0);
    let hit = land
        .cast_ray(from, Vec3::new(0.3, -1.0, 0.1), 2000.0)
        .unwrap();
    let ground = land.height(hit.point.x, hit.point.z).unwrap();
    assert!((ground - hit.point.y).abs() < 0.01, "{hit:?} {ground}");
    assert!(land.cast_ray(from, Vec3::Y, 2000.0).is_none());
    land.apply(&brush(40.0, 70.0, 6.0), &Stroke::Cut);
    assert!(land.cast_ray(from, Vec3::NEG_Y, 2000.0).is_none());
}

/// Loads everything for one place, and returns how often it asked.
fn settle(detail: &mut Detail, land: &Land, eye: Vec3, settings: DetailSettings) -> usize {
    let mut made = 0;
    loop {
        let missing = detail.update(land, eye, settings, 1.0);
        if missing.is_empty() {
            return made;
        }
        for node in missing {
            made += 1;
            detail.insert(Tile::build(land, node));
        }
    }
}

#[test]
fn what_is_drawn_covers_everything_once_and_neighbors_fit() {
    let land = hills();
    let mut detail = Detail::new();
    let settings = DetailSettings {
        distance: 3000.0,
        detail: 1.0,
    };
    for eye in [Vec3::new(10.0, 40.0, -20.0), Vec3::new(260.0, 60.0, 90.0)] {
        settle(&mut detail, &land, eye, settings);
        let level_at = |x: f32, z: f32| {
            let mut found = detail.drawn().iter().filter(|d| {
                let a = d.tile.node.area();
                (a.from.0 as f32..a.to.0 as f32).contains(&x)
                    && (a.from.1 as f32..a.to.1 as f32).contains(&z)
            });
            let level = found.next().expect("a gap").tile.node.level;
            assert!(found.next().is_none(), "drawn twice");
            level
        };
        assert_eq!(level_at(eye.x, eye.z), 0);
        for i in 0..4000 {
            let turn = i as f32 * 0.7;
            let far = i as f32 * 0.7;
            let (x, z) = (eye.x + turn.cos() * far, eye.z + turn.sin() * far);
            let level = level_at(x, z);
            for (dx, dz) in [(16.0, 0.0), (0.0, 16.0)] {
                assert!(level_at(x + dx, z + dz).abs_diff(level) <= 1);
            }
        }
        // The same points have the same heights at every level.
        for d in detail.drawn() {
            let from = d.tile.node.area().from;
            assert_eq!(d.tile.heights[0], land.point(from.0, from.1));
            assert!(d.parent.is_some() || d.tile.node.level > 3);
        }
    }
    let count = detail.drawn().len();
    assert!((150..700).contains(&count), "{count} squares");
}

#[test]
fn a_change_makes_only_what_shows_it_again() {
    let mut land = hills();
    let mut detail = Detail::new();
    let settings = DetailSettings {
        distance: 1500.0,
        detail: 1.0,
    };
    let eye = Vec3::new(5.0, 50.0, 5.0);
    let all = settle(&mut detail, &land, eye, settings);
    land.apply(&brush(16.0, 16.0, 3.0), &Stroke::Raise(9.0));
    for area in land.take_changed() {
        detail.changed(area);
    }
    let shown = detail.drawn().len();
    let again = settle(&mut detail, &land, eye, settings);
    assert!(again < 40 && again < all / 5, "{again} of {all}");
    assert_eq!(detail.drawn().len(), shown);
    let changed = detail.drawn().iter().any(|d| {
        d.tile.node
            == Node {
                level: 0,
                x: 0,
                z: 0,
            }
            && d.tile.heights[16 * 33 + 16] == land.point(16, 16)
    });
    assert!(changed);
}

#[test]
fn an_end_is_an_end() {
    let land = flat(100.0);
    assert_eq!(land.size(), Some([100.0; 2]));
    assert_eq!(land.height(49.9, 0.0), Some(2.0));
    assert_eq!(land.height(50.1, 0.0), None);
    let mut detail = Detail::new();
    settle(
        &mut detail,
        &land,
        Vec3::new(0.0, 5.0, 0.0),
        DetailSettings::default(),
    );
    assert!(detail.drawn().iter().all(|d| {
        let a = d.tile.node.area();
        a.from.0 < 50 && a.to.0 > -50
    }));
}

#[test]
fn less_of_a_ground_shows_what_is_below_in_patches() {
    let mut land = Land::new(
        Arc::new(|x: f32, _: f32| x),
        Grounds::default(),
        LandSettings::default(),
    );
    let rock = |land: &Land| {
        let all: f32 = (0..400)
            .map(|i| land.cover((i % 20) as f32 * 7.0, (i / 20) as f32 * 7.0)[1])
            .sum();
        all / 400.0
    };
    assert_eq!(rock(&land), 1.0);
    let mut last = 1.0;
    for amount in [0.8, 0.5, 0.2, 0.0] {
        land.set_amount(1, amount);
        let now = rock(&land);
        assert!(now <= last, "{now} at {amount}");
        last = now;
    }
    assert_eq!(last, 0.0);
}

#[test]
fn a_file_of_changes_that_cannot_be_read_is_not_overwritten() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("changes.json");
    let mut land = flat(256.0);
    land.apply(&brush(0.0, 0.0, 5.0), &Stroke::Raise(1.0));
    let save = |land: &Land| {
        land.changes()
            .save(&file, land.unsaved(), land.grounds())
            .map_err(|e| e.to_string())
    };
    save(&land).unwrap();
    let broken = "<<<<<<< ours\n".to_owned() + &std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, &broken).unwrap();
    assert!(save(&land).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
}

#[test]
fn runs_that_are_too_long_are_refused() {
    let text = r#"{"format": 1, "raised": ["5 5 x18446744073709551615"]}"#;
    let mut changes = Changes::default();
    let read = changes.read_json((0, 0), text, &Grounds::default());
    assert!(read.unwrap_err().to_string().contains("raised: line 1"));
}

#[test]
fn a_brush_reaches_as_far_to_every_side() {
    let mut land = flat(64.0);
    let sharp = Brush {
        soft: 0.0,
        ..brush(0.0, 0.0, 5.0)
    };
    let area = land.apply(&sharp, &Stroke::Raise(1.0)).unwrap();
    assert_eq!((area.from, area.to), ((-5, -5), (5, 5)));
    for (i, j) in [(-5, 0), (5, 0), (0, -5), (0, 5)] {
        assert_eq!(land.point(i, j), 3.0, "{i} {j}");
    }
    assert_eq!(land.point(6, 0), 2.0);
}

#[test]
fn beyond_the_end_the_ground_stays_as_it_is_there() {
    let mut land = flat(20.0);
    let all = Brush {
        soft: 0.0,
        ..brush(0.0, 0.0, 50.0)
    };
    land.apply(&all, &Stroke::Raise(30.0));
    assert_eq!(land.point(10, 0), 32.0);
    assert_eq!(land.point(11, 0), 32.0);
    assert_eq!(land.surface(10.0, 0.0).1, Vec3::Y);
}

#[test]
fn roughening_does_not_depend_on_what_was_saved() {
    let (mut a, mut b) = (flat(64.0), flat(64.0));
    for land in [&mut a, &mut b] {
        land.apply(&brush(0.0, 0.0, 9.0), &Stroke::Raise(1.0));
    }
    b.take_unsaved();
    for land in [&mut a, &mut b] {
        land.apply(&brush(0.0, 0.0, 9.0), &Stroke::Roughen(1.0));
    }
    assert_eq!(a.changes(), b.changes());
}

#[test]
fn a_ray_into_the_sky_ends() {
    let sky = flat(0.0).cast_ray(Vec3::Y * 9.0, Vec3::Y, f32::INFINITY);
    assert_eq!(sky, None);
}
