//! What was dug and built, on its own.
use quasar_tilemap::{AssetRoot, Grid, GridChanges, Map};
use serde_json::json;

fn map() -> Map {
    let cells = vec![1u32; 40 * 40];
    let map = json!({
        "type": "map", "version": "1.10", "orientation": "orthogonal",
        "renderorder": "right-down", "width": 40, "height": 40,
        "tilewidth": 8, "tileheight": 8, "infinite": false,
        "nextlayerid": 2, "nextobjectid": 1,
        "layers": [{"type": "tilelayer", "id": 1, "name": "ground", "x": 0, "y": 0,
            "width": 40, "height": 40, "opacity": 1, "visible": true, "data": cells}],
        "tilesets": [{"firstgid": 1, "name": "t", "tilewidth": 8, "tileheight": 8,
            "tilecount": 4, "columns": 2, "image": "t.png",
            "imagewidth": 16, "imageheight": 16}],
    });
    quasar_tilemap::parse(map.to_string().as_bytes(), &AssetRoot::new(".").unwrap()).unwrap()
}

#[test]
fn changes_come_back() {
    let old = Grid::new(&map(), "solid").unwrap();
    let mut new = old.clone();
    assert!(new.changes_since(&old).is_empty());
    for x in 30..36 {
        new.set_tile(0, x, 5, 3).unwrap();
    }
    new.set_tile(0, 7, 39, 0).unwrap();
    new.set_tile(0, 1, 1, 2).unwrap();
    // As it was.
    new.set_tile(0, 1, 1, 1).unwrap();
    let changes = new.changes_since(&old);
    let text = serde_json::to_string(&changes).unwrap();
    assert_eq!(
        text,
        r#"{"layers":{"ground":[[30,5,2,3],[7,39,1,0],[32,5,4,3]]}}"#
    );
    let changes: GridChanges = serde_json::from_str(&text).unwrap();
    let mut back = Grid::new(&map(), "solid").unwrap();
    assert_eq!(back.apply_changes(&changes), 0);
    for y in 0..40 {
        for x in 0..40 {
            assert_eq!(back.tile(0, x, y), new.tile(0, x, y), "{x}, {y}");
        }
    }
    let gone = r#"{"layers":{"sky":[[0,0,2,1]],"ground":[[39,0,3,1]]}}"#;
    let gone = serde_json::from_str(gone).unwrap();
    assert_eq!(back.apply_changes(&gone), 4);
}

#[test]
fn a_run_without_end_is_left_out_at_once() {
    let mut grid = Grid::new(&map(), "solid").unwrap();
    let changes = r#"{"layers":{"ground":[[0,0,2147483647,2],[3,0,1,2]]}}"#;
    let lost = grid.apply_changes(&serde_json::from_str(changes).unwrap());
    assert_eq!(lost, i32::MAX as usize);
    assert_eq!([0, 3].map(|x| grid.tile(0, x, 0)), [1, 2]);
}

#[test]
fn layers_and_tilesets_with_the_same_name_are_refused() {
    let mut two = map();
    let mut layer = two.layers[0].clone();
    layer.id = 2;
    two.layers.push(layer);
    let wrong = Grid::new(&two, "solid").unwrap_err().message;
    assert!(wrong.contains("two layers are called 'ground'"), "{wrong}");
    let mut two = map();
    let mut set = two.tilesets[0].clone();
    set.first_gid = 5;
    two.tilesets.push(set);
    let wrong = Grid::new(&two, "solid").unwrap_err().message;
    assert!(wrong.contains("two tilesets are called 't'"), "{wrong}");
}
