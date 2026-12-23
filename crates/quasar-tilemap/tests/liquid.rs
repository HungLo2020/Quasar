//! Liquid in the tiles of a map.
use quasar_liquid::{FULL, Flow, Layout, Liquid, Liquids};
use quasar_tilemap::{Grid, LiquidRules, Map};

fn grid(rows: &[&str], infinite: bool) -> Grid {
    let (wide, high) = (rows[0].len(), rows.len());
    let number = |b| "#~=".find(char::from(b)).map_or(0, |i| i + 1);
    let cells: Vec<usize> = rows.iter().flat_map(|r| r.bytes()).map(number).collect();
    let map: Map = serde_json::from_value(serde_json::json!({
        "quasar_version": 1, "tile_width": 8, "tile_height": 8, "infinite": infinite,
        "width": wide, "height": high,
        "tilesets": [{
            "first_gid": 1, "name": "ground", "image": "g.png", "image_width": 24,
            "image_height": 8, "tile_width": 8, "tile_height": 8, "columns": 3, "tile_count": 3,
            "tiles": {
                "0": {"properties": [{"name": "solid", "type": "bool", "value": true}]},
                "1": {"properties": [{"name": "liquid", "type": "string", "value": "water"}]},
                "2": {"properties": [{"name": "liquid", "type": "string", "value": "lava"}]}
            }
        }],
        "layers": [{"id": 1, "name": "l", "content": {"kind": "tiles", "chunks":
            [{"x": 0, "y": 0, "width": wide, "height": high, "cells": cells}]}}]
    }))
    .unwrap();
    let rules = LiquidRules::parse(r#"{"kinds": {"lava": {}, "water": {}}}"#).unwrap();
    Grid::new(&map, "solid")
        .unwrap()
        .with_liquids(rules)
        .unwrap()
}

#[test]
fn painted_lakes_flow_when_a_wall_is_dug_away() {
    let mut grid = grid(&["#~~#..#", "#~~#..#", "#######"], false);
    assert_eq!(grid.tile(0, 1, 0), 0, "the tile became water");
    assert_eq!(grid.liquid(1, 0), Liquid::new(2, FULL));
    let before = (grid.version(), grid.liquid_version());
    let mut liquids = Liquids::new(Layout::Tiles, vec![Flow::default(); 2]);
    grid.set_tile(0, 3, 1, 0).unwrap();
    liquids.wake(&grid, [3, 1, 0]);
    while !liquids.is_still() {
        liquids.tick(&mut grid, 100);
    }
    let row: Vec<u16> = (1..6).map(|x| grid.liquid(x, 1).amount()).collect();
    // 4 cells in 5 at the bottom.
    assert_eq!(row, [800; 5]);
    assert!(before.0 < grid.version() && before.1 < grid.liquid_version());
    // A tile that stands for water is water when it is placed, too.
    grid.set_tile(0, 4, 0, 3).unwrap();
    assert_eq!(
        (grid.tile(0, 4, 0), grid.liquid(4, 0)),
        (0, Liquid::new(1, FULL))
    );
    assert!(grid.set_liquid(4, 9, Liquid::NONE).is_err());
    assert!(grid.set_liquid(4, 0, Liquid::new(3, 1)).is_err());
}

#[test]
fn chunks_keep_their_liquid_in_readable_files() {
    let mut map = grid(&["#~=", "###"], true);
    map.set_liquid(2, 0, Liquid::new(1, 40)).unwrap();
    let mut open = map.open(None);
    let mut chunk = open.chunk((0, 0));
    chunk.lay_over(&map);
    chunk.set_liquid(31, 31, Liquid::new(2, 7));
    chunk.set_liquid(32, 0, Liquid::new(2, 7));
    let text = chunk.to_json();
    assert!(
        text.contains(r#""0 1000 30*0""#) && text.contains(r#""2*0 40 29*0""#),
        "{text}"
    );
    let mut read = open.chunk((0, 0));
    read.read_json(&text).unwrap();
    assert_eq!(read.liquid(1, 0), Liquid::new(2, FULL));
    assert_eq!(read.liquid(2, 0), Liquid::new(1, 40));
    assert_eq!(read.liquid(31, 31), Liquid::new(2, 7));
    open.insert_chunk(read);
    assert_eq!(open.liquid(2, 0), Liquid::new(1, 40));
    let gone = open.remove_chunk((0, 0)).unwrap();
    assert_eq!(
        (gone.liquid(2, 0), open.liquid(2, 0)),
        (Liquid::new(1, 40), Liquid::NONE)
    );
    // Files from before there were liquids can still be read.
    let old = r#"{"tilesets": {"ground": 1}, "layers": {}}"#;
    open.chunk((0, 0)).read_json(old).unwrap();
}

#[test]
fn a_painted_lake_is_no_rock_of_the_generated_world() {
    let map = grid(&["~~."], true);
    let world = map.open(None);
    let mut chunk = world.chunk((0, 0));
    for (x, y) in chunk.places().collect::<Vec<_>>() {
        chunk.set(0, x, y, 1);
    }
    chunk.lay_over(&map);
    assert_eq!([0, 1, 2].map(|x| chunk.tile(0, x, 0)), [0, 0, 1]);
    assert_eq!(chunk.liquid(1, 0), Liquid::new(2, FULL));
    // As a tile of the generator, and in the finished world.
    chunk.set(0, 5, 5, 3);
    assert_eq!((chunk.tile(0, 5, 5), chunk.liquid(5, 5).kind()), (0, 1));
    let mut grid = world;
    grid.insert_chunk(chunk);
    assert!(grid.set_tile(0, 9, 9, 2).unwrap());
    assert_eq!((grid.tile(0, 9, 9), grid.liquid(9, 9).kind()), (0, 2));
}

#[test]
fn saved_liquid_outside_the_map_is_left_out() {
    let mut grid = grid(&["~~~", "~~~"], false);
    let row = |text: &str| {
        let mut rows = vec!["32*0".to_owned(); 32];
        rows[0] = text.into();
        serde_json::json!({ "water": rows })
    };
    let changes = serde_json::json!({ "layers": {}, "liquids": {
        "0,0": row("32*500"), "1,0": row("32*500"), "99999999,0": row("32*500"), "-1,0": row("32*1"),
    }});
    assert_eq!(
        grid.apply_changes(&serde_json::from_value(changes).unwrap()),
        3
    );
    assert_eq!([2, 3].map(|x| grid.liquid(x, 0).amount()), [500, 0]);
    assert_eq!(grid.liquid_chunks().count(), 1);
}
