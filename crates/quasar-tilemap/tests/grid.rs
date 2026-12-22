//! The map to play on: digging, building, sharing and saving it.
use quasar_tilemap::*;

fn island() -> Map {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/tilequest/assets/island.tmj"
    );
    load(path).unwrap().0
}

#[test]
fn it_has_the_maps_tiles() {
    let map = island();
    let grid = Grid::new(&map, "solid").unwrap();
    let runtime = Runtime::new(map.clone()).unwrap();
    assert_eq!(grid.size(), Some([128, 96]));
    for (i, layer) in map.layers.iter().enumerate() {
        if grid.layers()[i].objects.is_some() {
            continue;
        }
        for y in 0..96 {
            for x in 0..128 {
                assert_eq!(
                    grid.tile(i, x, y),
                    runtime.tile(layer.id, x, y).map_or(0, |c| c.gid)
                );
            }
        }
    }
    // Water by its tile, a wall by its layer, and grass.
    assert!(grid.is_solid(0, 0) && grid.is_solid(43, 14) && !grid.is_solid(14, 16));
    let chunk = grid.solid_in_chunk((1, 0));
    assert!(chunk[14 * 32 + 43 - 32] && !chunk[13 * 32 + 43 - 32]);
}

#[test]
fn a_change_leaves_copies_and_other_chunks_alone() {
    let mut grid = Grid::new(&island(), "solid").unwrap();
    let ground = grid.layer("ground").unwrap();
    let before = grid.clone();
    assert!(
        !grid
            .set_tile(ground, 5, 5, before.tile(ground, 5, 5))
            .unwrap()
    );
    assert!(!grid.edited());
    assert!(grid.set_tile(ground, 5, 5, 0).unwrap());
    assert!(grid.edited() && grid.version() != before.version());
    assert_eq!(grid.tile(ground, 5, 5), 0);
    assert_ne!(before.tile(ground, 5, 5), 0);
    let changed: Vec<_> = grid
        .chunks(ground)
        .zip(before.chunks(ground))
        .filter(|((_, a), (_, b))| a.version() != b.version())
        .map(|((at, _), _)| at)
        .collect();
    assert_eq!(changed, [(0, 0)]);
}

#[test]
fn impossible_changes_are_refused() {
    let mut grid = Grid::new(&island(), "solid").unwrap();
    let ground = grid.layer("ground").unwrap();
    let markers = grid.layer("markers").unwrap();
    for (layer, x, y, gid) in [
        (ground, -1, 0, 1),
        (ground, 128, 0, 1),
        (ground, 0, 0, 33),
        (markers, 0, 0, 1),
        (99, 0, 0, 1),
    ] {
        assert!(grid.set_tile(layer, x, y, gid).is_err());
    }
    assert!(!grid.edited());
}

#[test]
fn an_endless_map_grows_and_an_empty_chunk_goes() {
    let mut map = island();
    map.infinite = true;
    let mut grid = Grid::new(&map, "solid").unwrap();
    let walls = grid.layer("collision").unwrap();
    let count = grid.chunks(walls).count();
    assert!(grid.set_tile(walls, -33, 500, 8).unwrap());
    assert!(grid.is_solid(-33, 500));
    assert_eq!(grid.chunks(walls).count(), count + 1);
    assert!(grid.set_tile(walls, -33, 500, 0).unwrap());
    assert_eq!(grid.chunks(walls).count(), count);
}

#[test]
fn a_changed_map_can_be_saved_and_loaded() {
    let mut map = island();
    let mut grid = Grid::new(&map, "solid").unwrap();
    let ground = grid.layer("ground").unwrap();
    grid.set_tile(ground, 127, 95, 1).unwrap();
    grid.write_to(&mut map).unwrap();
    let json = map.canonical_json().unwrap();
    let again: Map = serde_json::from_slice(&json).unwrap();
    let again = Grid::new(&again, "solid").unwrap();
    for y in 0..96 {
        for x in 0..128 {
            assert_eq!(again.tile(ground, x, y), grid.tile(ground, x, y));
        }
    }
    assert!(!again.is_solid(127, 95));
}

#[test]
fn water_moves() {
    let grid = Grid::new(&island(), "solid").unwrap();
    let (set, tile) = grid.resolve(5).unwrap();
    assert_eq!(grid.frame(set, tile, 0), 4);
    assert_eq!(grid.frame(set, tile, 350), 5);
    assert_eq!(grid.frame(set, tile, 700), 4);
    assert_eq!(grid.frame(set, 0, 700), 0);
}

/// Maps read as if written by hand, and may use pictures of other folders.
#[test]
fn saved_maps_are_easy_to_read() {
    let map = |image: &str| {
        serde_json::json!({
            "quasar_version": 1, "tile_width": 8, "tile_height": 8, "width": 3, "height": 2,
            "tilesets": [{"first_gid": 1, "name": "cave", "image": image, "image_width": 20,
                "image_height": 9, "tile_width": 8, "tile_height": 8, "columns": 2, "tile_count": 2,
                "tiles": {"1": {"properties": [{"name": "solid", "type": "bool", "value": true}]}}}],
            "layers": [{"id": 1, "name": "ground", "content": {"kind": "tiles", "chunks": [
                {"x": 0, "y": 0, "width": 3, "height": 2, "cells": [1, 2, 0, 2, 2, 1]}]}}]
        })
        .to_string()
    };
    let dir = std::env::temp_dir().join(format!("quasar-maps-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("maps")).unwrap();
    let file = dir.join("maps").join("a.tilemap.json");
    std::fs::write(&file, map("../art/cave.png")).unwrap();
    let root = quasar_tilemap::AssetRoot::within(&dir, dir.join("maps")).unwrap();
    let load = |file| quasar_tilemap::load_from(&root, file);
    let loaded = load(&file).unwrap();
    let text = String::from_utf8(loaded.canonical_json().unwrap()).unwrap();
    assert!(
        text.contains("[\n              1, 2, 0,\n              2, 2, 1\n"),
        "{text}"
    );
    assert!(text.contains("\"parallax\": [1.0, 1.0]"), "{text}");
    std::fs::write(&file, &text).unwrap();
    assert_eq!(load(&file).unwrap(), loaded);
    // Not from its folder alone, nor out of the asset folder.
    assert!(quasar_tilemap::load(&file).is_err());
    std::fs::write(&file, map("../../cave.png")).unwrap();
    assert!(load(&file).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}
