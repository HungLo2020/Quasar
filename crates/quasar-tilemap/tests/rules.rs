//! Tiles that pick their own edges and corners.
use quasar_tilemap::{Autotile, Grid, Map, TileEdit, TileRules};

const RULES: &str = r#"{ "terrains": {
    "dirt": {
        "tileset": "ground",
        "tiles": { "layout": "blob", "first": 0, "random": { "46": [47, 48] } },
        "joins": ["ore"],
        "beside": { "stone": { "layout": "edges", "first": 64 } }
    },
    "ore": { "tileset": "ground", "tiles": { "first": 50 }, "joins": ["dirt"] },
    "stone": { "tileset": "ground", "tiles": { "layout": "box", "first": 80 } }
} }"#;

fn map(rows: &[&str]) -> Map {
    let (wide, high) = (rows[0].len(), rows.len());
    let cells: Vec<u32> = rows
        .iter()
        .flat_map(|r| r.bytes())
        .map(|b| match b {
            b'#' => 1,
            b'o' => 51,
            b's' => 81,
            b'x' => 100,
            _ => 0,
        })
        .collect();
    serde_json::from_value(serde_json::json!({
        "quasar_version": 1, "tile_width": 8, "tile_height": 8, "width": wide, "height": high,
        "tilesets": [{
            "first_gid": 1, "name": "ground", "image": "g.png", "image_width": 80,
            "image_height": 80, "tile_width": 8, "tile_height": 8, "columns": 10,
            "tile_count": 100
        }],
        "layers": [{"id": 1, "name": "l", "content": {"kind": "tiles", "chunks":
            [{"x": 0, "y": 0, "width": wide, "height": high, "cells": cells}]}}]
    }))
    .unwrap()
}

fn rules(map: &Map) -> Autotile {
    let rules = TileRules::parse(RULES).unwrap();
    // What is written is read the same.
    let text = serde_json::to_string(&rules).unwrap();
    assert_eq!(TileRules::parse(&text).unwrap(), rules);
    rules.for_tilesets(&map.tilesets).unwrap()
}

fn grid(rows: &[&str]) -> Grid {
    let map = map(rows);
    Grid::new(&map, "solid").unwrap().with_rules(rules(&map))
}

/// The number of a tile in its tileset, or -1 for none.
fn at(grid: &Grid, x: i32, y: i32) -> i64 {
    i64::from(grid.tile(0, x, y)) - 1
}

#[test]
fn edges_and_corners_fit_and_the_end_of_the_map_is_joined() {
    let mut grid = grid(&["......", ".####.", ".####.", ".####.", "......"]);
    // Joined right and down with the corner between: 4 + 8 + 16 is the 9th
    // mix from 0.
    let mixes: Vec<u8> = (0..=255u8)
        .filter(|m| {
            [(1, 2, 4), (4, 8, 16), (16, 32, 64), (64, 128, 1)]
                .iter()
                .all(|(a, corner, b)| m & corner == 0 || (m & a != 0 && m & b != 0))
        })
        .collect();
    assert_eq!(mixes.len(), 47);
    let of = |mix: u8| mixes.iter().position(|m| *m == mix).unwrap() as i64;
    assert_eq!(at(&grid, 1, 1), of(4 + 8 + 16));
    assert_eq!(at(&grid, 4, 3), of(64 + 128 + 1));
    assert_eq!(at(&grid, 2, 1), of(4 + 8 + 16 + 32 + 64));
    assert!([46, 47, 48].contains(&at(&grid, 2, 2)));
    // A hole changes all that is around it.
    assert!(grid.set_tile(0, 3, 2, 0).unwrap());
    assert_eq!(at(&grid, 2, 2), of(1 + 16 + 32 + 64 + 128));
    assert_eq!(at(&grid, 2, 1), of(4 + 16 + 32 + 64));
    // Dirt where dirt is changes nothing, whichever tile is named.
    assert!(!grid.set_tile(0, 2, 2, 5).unwrap());
    let dirt = grid.terrain("dirt").unwrap();
    assert!(grid.set_tile(0, 3, 2, dirt).unwrap());
    assert!([46, 47, 48].contains(&at(&grid, 2, 2)));
    // A tile without rules is left as it is.
    grid.set_tile(0, 0, 0, 100).unwrap();
    assert_eq!(at(&grid, 0, 0), 99);
    let full = self::grid(&["###", "###", "###"]);
    assert!([46, 47, 48].contains(&at(&full, 0, 0)), "beyond the end");
}

#[test]
fn terrains_join_and_blend() {
    let grid = grid(&["#####", "##o##", "#####", "sssss", "sssss", "....."]);
    assert_eq!(at(&grid, 2, 1), 50);
    assert!(
        [46, 47, 48].contains(&at(&grid, 1, 1)),
        "joined with the ore"
    );
    // Everything but down, where the stone is.
    assert_eq!(at(&grid, 2, 2), 64 + 1 + 2 + 8);
    assert_eq!(at(&grid, 2, 3), 80 + 1, "the stone has its own edge");
    assert_eq!(at(&grid, 2, 4), 80 + 7);
    // With air on another side it is an edge toward air only:
    // toward the stone it goes on, whichever side is looked at first.
    let up = self::grid(&["...", "###", "sss", "sss"]);
    let alone = self::grid(&["...", "###", "###", "###"]);
    assert_eq!(at(&up, 1, 1), at(&alone, 1, 1));
    let down = self::grid(&["sss", "sss", "###", "..."]);
    let alone = self::grid(&["###", "###", "###", "..."]);
    assert_eq!(at(&down, 1, 2), at(&alone, 1, 2));
}

#[test]
fn it_never_matters_how_the_ground_came_to_be() {
    let size = 70;
    let empty = ".".repeat(size as usize);
    let rows = vec![empty.as_str(); size as usize];
    let mut grid = grid(&rows);
    let mut plain = Grid::new(&map(&rows), "solid").unwrap();
    let mut painted = map(&rows);
    let rules = rules(&painted);
    let mut seed = 7u32;
    for i in 0..6000 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let (x, y) = ((seed >> 8) as i32 % size, (seed >> 18) as i32 % size);
        let gid = [1, 1, 1, 81, 51, 0][(seed >> 27) as usize % 6];
        grid.set_tile(0, x, y, gid).unwrap();
        plain.set_tile(0, x, y, gid).unwrap();
        if i % 20 == 0 {
            // As the editor does it.
            let edits: Vec<TileEdit> = (0..size * size)
                .map(|i| (i % size, i / size))
                .filter(|&(x, y)| !rules.alike(painted.tile(1, x, y), plain.tile(0, x, y)))
                .map(|(x, y)| TileEdit {
                    layer: 1,
                    x,
                    y,
                    gid: plain.tile(0, x, y),
                })
                .collect();
            let edits = painted.joined(&rules, &edits);
            painted.set_tiles(&edits).unwrap();
        }
    }
    let at_once = plain.with_rules(rules);
    for (x, y) in (0..size * size).map(|i| (i % size, i / size)) {
        assert_eq!(grid.tile(0, x, y), at_once.tile(0, x, y), "{x} {y}");
    }
    // Chunk by chunk, in any order, with nothing beside the first ones.
    let mut open = at_once.open(at_once.size());
    let mut chunks: Vec<_> = (0..9).map(|i| (i * 5 % 9 % 3, i * 5 % 9 / 3)).collect();
    for at in chunks.clone() {
        let mut chunk = open.chunk(at);
        for (x, y) in chunk.places().collect::<Vec<_>>() {
            let gid = at_once.tile(0, x, y);
            let any = at_once.rules().unwrap().terrain_of(gid);
            chunk.set(0, x, y, any.map_or(0, |t| chunk.terrain(t).unwrap()));
        }
        chunk.join();
        open.insert_chunk(chunk);
    }
    chunks.dedup();
    for (x, y) in (0..size * size).map(|i| (i % size, i / size)) {
        assert_eq!(open.tile(0, x, y), at_once.tile(0, x, y), "{x} {y}");
    }
}

#[test]
fn mistakes_are_explained() {
    let map = map(&["."]);
    let why = |text: &str| match TileRules::parse(text) {
        Ok(rules) => rules.for_tilesets(&map.tilesets).unwrap_err().message,
        Err(e) => e.message,
    };
    for (text, part) in [
        (r#"{"terrains": {"a": {"tileset": "x"}}}"#, "no tileset x"),
        (
            r#"{"terrains": {"a": {"tileset": "ground", "tiles": {"layout": "blob", "first": 60}}}}"#,
            "no tile 100",
        ),
        (
            r#"{"terrains": {"a": {"tileset": "ground", "joins": ["b"]}}}"#,
            "no terrain b",
        ),
        (
            r#"{"terrains": {"a": {"tileset": "ground"}, "b": {"tileset": "ground"}}}"#,
            "a has the same tile",
        ),
        (
            r#"{"terrains": {"a": {"tileset": "ground", "tiles": {"layout": "rules",
                "rules": [{"tile": 1, "joined": ["up"]}]}}}}"#,
            "the last rule",
        ),
        (
            r#"{"terrains": {"a": {"tileset": "ground", "tiles": {"layot": "blob"}}}}"#,
            "layot",
        ),
    ] {
        assert!(why(text).contains(part), "{part}: {}", why(text));
    }
}
