//! What grows on a terrain.
use quasar_assets::AssetFiles;
use quasar_math::Vec3;
use quasar_terrain::*;
use std::sync::Arc;

fn land(shape: impl TerrainShape) -> Land {
    Land::new(Arc::new(shape), Grounds::default(), LandSettings::default())
}

fn plants(kinds: Vec<PlantKind>) -> Plants {
    let kinds = PlantKinds {
        format: 1,
        plants: kinds,
    };
    Plants::new(Arc::new(kinds), 3)
}

fn square(kind: usize, from: f32, to: f32) -> PlantSquare {
    PlantSquare {
        kind,
        from: [from; 2],
        to: [to; 2],
    }
}

fn tree() -> PlantKind {
    PlantKind {
        name: "tree".into(),
        density: 2.0,
        trunk: [0.5, 5.0],
        ..PlantKind::default()
    }
}

#[test]
fn they_are_as_many_as_asked_and_the_same_in_any_square() {
    let land = land(|_: f32, _: f32| 1.0);
    let plants = plants(vec![tree()]);
    let all = plants.in_square(&land, &square(0, -100.0, 100.0));
    assert!((760..=840).contains(&all.len()), "{}", all.len());
    let mut parts = Vec::new();
    for x in 0..8 {
        for z in 0..8 {
            let at = |v: i32| v as f32 * 25.0 - 100.0;
            parts.extend(plants.in_square(
                &land,
                &PlantSquare {
                    kind: 0,
                    from: [at(x), at(z)],
                    to: [at(x + 1), at(z + 1)],
                },
            ));
        }
    }
    let ids = |v: &[Plant]| {
        let mut ids: Vec<_> = v.iter().map(|p| p.id).collect();
        ids.sort();
        ids
    };
    assert_eq!(ids(&all), ids(&parts));
    assert!(all.iter().all(|p| p.at.y == 1.0));
    for p in &all[..20] {
        assert_eq!(plants.get(&land, p.id), Some(*p));
    }
}

#[test]
fn they_keep_to_their_ground_height_and_slope() {
    // Flat, then a slope of 60 degrees, then high up.
    let land = land(|x: f32, _: f32| (x.clamp(0.0, 20.0)) * 1.732);
    let kind = PlantKind {
        density: 100.0,
        grounds: vec!["grass".into()],
        height: [-5.0, 10.0],
        ..tree()
    };
    let plants = plants(vec![kind]);
    let of = |from: f32, to: f32| {
        let square = PlantSquare {
            kind: 0,
            from: [from, 0.0],
            to: [to, 40.0],
        };
        plants.in_square(&land, &square).len()
    };
    assert!(of(-20.0, -1.0) > 700);
    assert_eq!((of(2.0, 19.0), of(22.0, 40.0)), (0, 0));
}

#[test]
fn they_grow_with_the_amount_one_by_one() {
    let land = land(|_: f32, _: f32| 0.0);
    let plants = plants(vec![tree()]);
    let all = plants.in_square(&land, &square(0, -100.0, 100.0));
    let count = |amount: f32| all.iter().filter(|p| p.grown(amount) > 0.0).count();
    assert_eq!((count(0.0), count(1.0)), (0, all.len()));
    let half = count(0.5) as f32 / all.len() as f32;
    assert!((0.4..0.7).contains(&half), "{half}");
    for p in &all {
        let mut before = 0.0;
        for i in 0..=200 {
            let now = p.grown(i as f32 / 200.0);
            assert!(now >= before && now - before < 0.12);
            before = now;
        }
        assert_eq!(before, p.size);
    }
}

#[test]
fn taken_and_planted_ones_are_kept_in_readable_files() {
    let land = land(|_: f32, _: f32| 0.0);
    let mut plants = plants(vec![tree()]);
    let all = plants.in_square(&land, &square(0, 0.0, 60.0));
    let (gone, stays) = (all[0], all[1]);
    assert!(plants.remove(gone.id));
    let new = plants.add(0, [-12.3456, 7.0], 1.0, 2.0).unwrap();
    assert!(plants.get(&land, gone.id).is_none());
    assert!(plants.get(&land, stays.id).is_some());
    assert_eq!(
        plants.near(&land, Vec3::new(-12.3, 0.0, 7.0), 0.2, None)[0].id,
        new
    );

    let folder = tempfile::tempdir().unwrap();
    let which = plants.take_unsaved();
    plants.save(folder.path(), &which).unwrap();
    let mut again = Plants::new(plants.kinds().clone(), 3);
    assert!(
        again
            .load(&AssetFiles::folder(folder.path()), "")
            .is_empty()
    );
    assert!(again.get(&land, gone.id).is_none());
    let added = again.get(&land, new).unwrap();
    assert!((added.at.x + 12.346).abs() < 1e-3 && added.size == 2.0);
    assert!(again.remove(new) && again.get(&land, new).is_none());
    let text = std::fs::read_to_string(folder.path().join("-1_0.json")).unwrap();
    assert!(text.contains("\"-12.346 7 57.3 2.000\""), "{text}");
    assert!(
        again
            .read_json((0, 0), r#"{"format": 1, "removed": {"tree": ["1"]}}"#)
            .is_err()
    );
}

#[test]
fn brushes_clear_and_sow_and_rays_hit_trunks() {
    let land = land(|_: f32, _: f32| 0.0);
    let mut plants = plants(vec![tree()]);
    let brush = Brush {
        at: [10.0, 10.0],
        radius: 20.0,
        soft: 0.0,
    };
    assert!(plants.clear(&land, &brush, None) > 15);
    let middle = Vec3::new(10.0, 0.0, 10.0);
    assert!(plants.near(&land, middle, 19.9, None).is_empty());
    let sown = plants.sow(&land, &brush, 0, 1.0);
    assert!((12..40).contains(&sown), "{sown}");
    assert_eq!(plants.near(&land, middle, 19.99, None).len(), sown);
    // Again changes little: it is dense enough.
    assert!(plants.sow(&land, &brush, 0, 1.0) < 3);

    let one = plants.near(&land, middle, 19.0, None)[0];
    let eye = one.at + Vec3::new(3.0, 1.5, 0.0);
    let (hit, away) = plants.cast_ray(&land, eye, Vec3::NEG_X, 50.0).unwrap();
    assert_eq!(hit.id, one.id);
    assert!((away - (3.0 - 0.5 * one.size)).abs() < 0.01);
    assert!(
        plants
            .cast_ray(&land, Vec3::Y * 40.0, Vec3::Y, 50.0)
            .is_none()
    );
}

#[test]
fn the_built_in_kinds_fit_the_built_in_grounds() {
    let kinds = PlantKinds::default();
    let text = serde_json::to_string(&kinds).unwrap();
    assert_eq!(PlantKinds::from_json(&text).unwrap(), kinds);
    let land = Land::new(
        Arc::new(Hills::new(4)),
        Grounds::default(),
        LandSettings::default(),
    );
    let plants = Plants::new(Arc::new(kinds.clone()), 1);
    for (i, kind) in kinds.plants.iter().enumerate() {
        let count = plants.in_square(&land, &square(i, -200.0, 200.0)).len();
        assert!(count > 20, "{}: {count}", kind.name);
    }
}

#[test]
fn changes_fit_in_one_file() {
    use quasar_terrain::{Changes, Squares, Stroke};
    let folder = tempfile::tempdir().unwrap();
    let mut land = land(|_: f32, _: f32| 1.0);
    let soft = Brush {
        at: [60.0, 10.0],
        ..Brush::default()
    };
    land.apply(&soft, &Stroke::Raise(3.0)).unwrap();
    let files = AssetFiles::folder(folder.path());
    let file = folder.path().join("maps/land.json");
    let which = land.take_unsaved();
    assert_eq!(which.len(), 2);
    let save = |which: &std::collections::BTreeSet<_>| {
        land.changes().save(&file, which, land.grounds()).unwrap()
    };
    save(&which);
    // One after the other is the same.
    let whole = std::fs::read_to_string(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    which.iter().for_each(|at| save(&[*at].into()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), whole);
    let (back, problems) = Changes::load(&files, "maps/land.json", land.grounds());
    assert!(problems.is_empty() && back == *land.changes());

    let mut plants = Plants::new(Default::default(), 3);
    plants.add(3, [5.0, 5.0], 1.0, 1.0).unwrap();
    let file = folder.path().join("plants.json");
    plants.save(&file, &plants.clone().take_unsaved()).unwrap();
    let mut other = Plants::new(Default::default(), 3);
    assert!(other.load(&files, "plants.json").is_empty());
    let near = |p: &Plants| p.near(&land, quasar_math::Vec3::ZERO, 90.0, Some(3)).len();
    assert_eq!(near(&other), near(&plants));
    let mut third = Plants::new(Default::default(), 3);
    third.set_changes(&other);
    assert!(third.has_changed() && near(&third) == near(&plants));

    let wrong = r#"{"format": 1, "squares": {"5": {}}}"#;
    assert!(
        Squares::from_json(wrong)
            .unwrap_err()
            .to_string()
            .contains("'5'")
    );
}
