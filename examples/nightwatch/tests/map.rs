//! The shooter fixture's brush map: loading, traces and portal visibility.

use nightwatch::brush::{BrushMap, contents, frustum};
use nightwatch::map::compound;
use quasar_math::Vec3;
use std::path::Path;

const EYE: f32 = 1.6;

fn load() -> BrushMap {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/maps/compound.json");
    if std::env::var_os("NIGHTWATCH_WRITE_MAP").is_some() {
        let map = BrushMap::build(compound()).unwrap();
        let tmp = path.with_extension(format!("{:?}.tmp", std::thread::current().id()));
        std::fs::write(&tmp, map.to_json() + "\n").unwrap();
        std::fs::rename(&tmp, &path).unwrap();
    }
    let text = std::fs::read_to_string(&path).unwrap();
    let map = BrushMap::from_json(&text).unwrap();
    assert_eq!(
        map.file(),
        &compound(),
        "assets/maps/compound.json is stale: rerun with NIGHTWATCH_WRITE_MAP=1"
    );
    map
}

#[test]
fn the_compound_loads_with_cells_portals_and_props() {
    let map = load();
    assert_eq!(map.cell_count(), 4);
    assert_eq!(map.file().portals.len(), 3);
    assert!(map.props().len() >= 5);
    assert!(map.props().iter().all(|p| p.solid));
    let id = |n| map.cell_id(n).unwrap();
    assert_eq!(map.cell_at(Vec3::new(0.0, EYE, 0.0)), Some(id("courtyard")));
    assert_eq!(
        map.cell_at(Vec3::new(0.0, EYE, -30.0)),
        Some(id("bunker_store"))
    );
    assert_eq!(map.cell_at(Vec3::new(20.0, EYE, 0.0)), Some(id("shed")));
}

#[test]
fn shots_hit_walls_and_props_and_pass_through_doors() {
    let map = load();
    let west = map.ray(
        Vec3::new(0.0, EYE, -10.0),
        Vec3::new(-20.0, EYE, -10.0),
        contents::MASK_SHOT,
    );
    assert_eq!(west.plane.unwrap().normal, Vec3::X);
    assert!((west.end.x + 15.25).abs() < 0.2, "{}", west.end.x);
    let north = map.ray(
        Vec3::new(0.0, EYE, -10.0),
        Vec3::new(0.0, EYE, -25.0),
        contents::MASK_SHOT,
    );
    assert!(!north.hit(), "through the bunker door");
    let lintel = map.ray(
        Vec3::new(0.0, 4.0, -10.0),
        Vec3::new(0.0, 4.0, -25.0),
        contents::MASK_SHOT,
    );
    assert!(lintel.hit());
    let crate_shot = map.ray(
        Vec3::new(0.0, 1.0, -2.0),
        Vec3::new(-10.0, 1.0, -2.0),
        contents::MASK_SHOT,
    );
    assert_eq!(crate_shot.contents, contents::PROP);
    assert!((crate_shot.end.x + 3.6).abs() < 0.2, "{}", crate_shot.end.x);
    // A player-sized box walks from the courtyard into the shed.
    let player = Vec3::new(0.4, 0.9, 0.4);
    let walk = map.trace(
        Vec3::new(12.0, 1.0, 0.0),
        Vec3::new(20.0, 1.0, 0.0),
        player,
        contents::MASK_PLAYER,
    );
    assert!(!walk.hit());
    // Water in the drain does not block.
    assert_eq!(
        map.point_contents(Vec3::new(0.0, 0.1, 12.5)),
        contents::WATER
    );
}

#[test]
fn portals_decide_what_each_spot_sees() {
    let map = load();
    let names = |eye: Vec3, view: Option<&[nightwatch::brush::Plane]>| -> Vec<String> {
        map.visible_cells(eye, view)
            .into_iter()
            .map(|c| map.cell_name(c).to_owned())
            .collect()
    };
    assert_eq!(
        names(Vec3::new(-10.0, EYE, 10.0), None),
        ["courtyard", "bunker_hall", "bunker_store", "shed"]
    );
    // From the east side the store's door is out of line.
    assert_eq!(
        names(Vec3::new(10.0, EYE, 10.0), None),
        ["courtyard", "bunker_hall", "shed"]
    );
    assert_eq!(
        names(Vec3::new(20.0, EYE, 0.0), None),
        ["courtyard", "shed"]
    );
    // Facing south from the middle, no doors are in view.
    let eye = Vec3::new(0.0, EYE, 0.0);
    let south = frustum(eye, Vec3::Z, Vec3::Y, 1.2, 16.0 / 9.0);
    assert_eq!(names(eye, Some(&south)), ["courtyard"]);
    let north = frustum(eye, Vec3::NEG_Z, Vec3::Y, 1.2, 16.0 / 9.0);
    assert_eq!(
        names(eye, Some(&north)),
        ["courtyard", "bunker_hall", "bunker_store"]
    );
    // Props in the courtyard are seen from the shed but not from the store.
    assert!(
        !map.visible_props(Vec3::new(20.0, EYE, 0.0), None)
            .is_empty()
    );
    // The store sees the hall, but the courtyard door is out of line.
    let store = Vec3::new(0.0, EYE, -35.0);
    assert_eq!(names(store, None), ["bunker_hall", "bunker_store"]);
    assert!(map.visible_props(store, None).is_empty());
}
