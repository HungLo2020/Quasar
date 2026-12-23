use quasar_tilemap::*;
use serde_json::{Value, json};
fn fixture() -> Value {
    json!({"type":"map","version":"1.10","orientation":"orthogonal","renderorder":"right-down","tilewidth":2,"tileheight":2,"width":4,"height":3,"class":"test-level","custom":{"seed":7},"properties":[{"name":"story","type":"string","value":"test"}],"tilesets":[{"firstgid":1,"name":"atlas","image":"atlas.png","imagewidth":4,"imageheight":2,"tilewidth":2,"tileheight":2,"columns":2,"tilecount":2,"tiles":[{"id":0,"properties":[{"name":"solid","type":"bool","value":true}],"animation":[{"tileid":0,"duration":100},{"tileid":1,"duration":200}]}]}],"layers":[{"id":1,"name":"ground","type":"tilelayer","width":4,"height":3,"data":[1,2,0,0,2,1,0,0,0,0,0,0],"opacity":1,"visible":true},{"id":2,"name":"markers","type":"objectgroup","objects":[{"id":1,"name":"spawn","class":"start","x":1,"y":1,"point":true,"properties":[{"name":"payload","type":"class","propertytype":"Quest","value":{"count":2}}]},{"id":2,"name":"trigger","x":4,"y":0,"width":2,"height":2}]}]})
}
fn parse_fixture(value: Value) -> Map {
    let dir = tempfile::tempdir().unwrap();
    parse(
        &serde_json::to_vec(&value).unwrap(),
        &AssetRoot::new(dir.path()).unwrap(),
    )
    .unwrap()
}
#[test]
fn map_paths_without_a_parent_are_rejected_without_panicking() {
    assert!(quasar_tilemap::load("/").is_err());
}
#[test]
fn canonical_and_tiled_round_trips_preserve_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let root = AssetRoot::new(dir.path()).unwrap();
    let map = parse_fixture(fixture());
    let canonical = map.canonical_json().unwrap();
    let loaded = parse(&canonical, &root).unwrap();
    assert_eq!(map, loaded);
    assert_eq!(canonical, loaded.canonical_json().unwrap());
    let exported = to_tiled_json(&map).unwrap();
    assert_eq!(map, parse(&exported, &root).unwrap());
    assert_eq!(map.metadata["custom"]["seed"], 7);
    assert_eq!(property(&map.properties, "story"), Some(&json!("test")));
}
#[test]
fn sparse_negative_chunks_animate_and_edit_atomically() {
    let mut value = fixture();
    value["infinite"] = json!(true);
    value["width"] = json!(0);
    value["height"] = json!(0);
    let layer = &mut value["layers"][0];
    layer.as_object_mut().unwrap().remove("data");
    layer["chunks"] = json!([{"x":-3,"y":-2,"width":2,"height":2,"data":[1,0,2,1]}]);
    let mut map = parse_fixture(value);
    let grid = Grid::new(&map, "solid").unwrap();
    assert_eq!(map.tile(1, -3, -2), 1);
    assert_eq!(map.tile(1, 0, 0), 0);
    assert_eq!(grid.frame(0, 0, 99), 0);
    assert_eq!(grid.frame(0, 0, 100), 1);
    assert_eq!(grid.frame(0, 0, 299), 1);
    assert_eq!(grid.frame(0, 0, 300), 0);
    let previous = map.clone();
    assert!(map.set_tile(1, -3, -2, 999).is_err());
    assert_eq!(map, previous);
    map.set_tile(1, -3, -2, 2 | FLIP_X | TRANSPOSE).unwrap();
    assert_eq!(map.tile(1, -3, -2), 2 | FLIP_X | TRANSPOSE);
    map.set_tile(1, 20, -10, 2).unwrap();
    assert_eq!(map.tile(1, 20, -10), 2);
}
#[test]
fn malformed_versions_regions_and_semantics_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let root = AssetRoot::new(dir.path()).unwrap();
    for mutate in 0..12 {
        let mut v = fixture();
        match mutate {
            0 => v["orientation"] = json!("isometric"),
            1 => v["layers"][0]["data"] = json!([1]),
            2 => v["layers"][0]["data"][0] = json!(99),
            3 => v["layers"][1]["id"] = json!(1),
            4 => v["tilesets"][0]["tiles"][0]["animation"][0]["duration"] = json!(0),
            5 => v["layers"][0]["type"] = json!("group"),
            6 => v["tilesets"][0]["image"] = json!("../outside.png"),
            7 => v["layers"][0]["opacity"] = json!(2),
            8 => v["layers"][0]["mode"] = json!("multiply"),
            9 => v["tilesets"][0]["transparentcolor"] = json!("#ffffff"),
            10 => v["type"] = json!("tileset"),
            _ => {
                v["infinite"] = json!(true);
                v["layers"][0]["x"] = json!(1);
                v["layers"][0].as_object_mut().unwrap().remove("data");
                v["layers"][0]["chunks"] = json!([{ "x":0,"y":0,"width":1,"height":1,"data":[1]}]);
            }
        };
        assert!(
            parse(&serde_json::to_vec(&v).unwrap(), &root).is_err(),
            "case {mutate}"
        );
    }
    let mut canonical = serde_json::to_value(parse_fixture(fixture())).unwrap();
    canonical["quasar_version"] = json!(999);
    assert!(parse(&serde_json::to_vec(&canonical).unwrap(), &root).is_err());
}
#[test]
fn overlapping_chunks_are_refused() {
    let mut map = parse_fixture(fixture());
    if let LayerContent::Tiles { chunks } = &mut map.layers[0].content {
        chunks.push(chunks[0].clone());
    }
    assert!(map.validate().is_err());
}
#[test]
fn external_tilesets_resolve_paths_and_bundle_without_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let root = AssetRoot::new(dir.path()).unwrap();
    std::fs::create_dir(dir.path().join("sets")).unwrap();
    let mut value = fixture();
    let mut set = value["tilesets"][0].clone();
    set.as_object_mut().unwrap().remove("firstgid");
    set["image"] = json!("../atlas.png");
    std::fs::write(
        dir.path().join("sets/atlas.tsj"),
        serde_json::to_vec(&set).unwrap(),
    )
    .unwrap();
    std::fs::write(dir.path().join("atlas.png"), b"opaque test payload").unwrap();
    value["tilesets"] = json!([{"firstgid":1,"source":"sets/atlas.tsj"}]);
    let map = parse(&serde_json::to_vec(&value).unwrap(), &root).unwrap();
    assert_eq!(map.tilesets[0].image, "atlas.png");
    let output = tempfile::tempdir().unwrap();
    write_bundle(&map, &root, output.path().join("level.json"), false).unwrap();
    assert_eq!(load(output.path().join("level.json")).unwrap().0, map);
    assert_eq!(
        std::fs::read(output.path().join("atlas.png")).unwrap(),
        b"opaque test payload"
    );
    write_bundle(&map, &root, dir.path().join("converted.json"), false).unwrap();
    assert_eq!(
        std::fs::read(dir.path().join("atlas.png")).unwrap(),
        b"opaque test payload"
    );
}
#[cfg(unix)]
#[test]
fn symlink_escapes_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("image.png"), b"x").unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("image.png"),
        root.path().join("image.png"),
    )
    .unwrap();
    assert!(
        AssetRoot::new(root.path())
            .unwrap()
            .read("image.png")
            .is_err()
    );
    let map = parse_fixture(fixture());
    let assets = AssetRoot::new(root.path()).unwrap();
    std::fs::write(root.path().join("atlas.png"), b"atlas").unwrap();
    std::os::unix::fs::symlink(root.path().join("atlas.png"), root.path().join("map.json"))
        .unwrap();
    assert!(write_bundle(&map, &assets, root.path().join("map.json"), false).is_err());
    assert_eq!(
        std::fs::read(root.path().join("atlas.png")).unwrap(),
        b"atlas"
    );
    std::os::unix::fs::symlink(
        outside.path().join("not-yet-created.json"),
        root.path().join("dangling.json"),
    )
    .unwrap();
    assert!(write_bundle(&map, &assets, root.path().join("dangling.json"), false).is_err());
    assert!(!outside.path().join("not-yet-created.json").exists());
}
#[cfg(feature = "png")]
#[test]
fn previews_decode_png_and_check_declared_atlas_dimensions() {
    let root = tempfile::tempdir().unwrap();
    let map = parse_fixture(fixture());
    let mut pixels = vec![0; 4 * 2 * 4];
    for p in pixels.as_chunks_mut::<4>().0.iter_mut() {
        p.copy_from_slice(&[200, 100, 50, 255]);
    }
    quasar_render_2d::write_png(root.path().join("atlas.png"), 4, 2, &pixels).unwrap();
    let (image, tiles) = quasar_tilemap::render::preview(
        &map,
        &AssetRoot::new(root.path()).unwrap(),
        quasar_tilemap::render::View {
            x: 0.,
            y: 0.,
            width: 8,
            height: 6,
            zoom: 1.,
        },
        0,
    )
    .unwrap();
    assert_eq!(&image[..4], &[200, 100, 50, 255]);
    assert_eq!(tiles, 4);
    let mut bad = map;
    bad.tilesets[0].image_width = 6;
    bad.tilesets[0].columns = 3;
    assert!(
        quasar_tilemap::render::preview(
            &bad,
            &AssetRoot::new(root.path()).unwrap(),
            quasar_tilemap::render::View {
                x: 0.,
                y: 0.,
                width: 8,
                height: 6,
                zoom: 1.
            },
            0
        )
        .is_err()
    );
}

#[test]
fn live_batches_are_transactional_and_preserve_existing_storage() {
    let mut map = parse_fixture(fixture());
    let buffer = match &map.layers[0].content {
        LayerContent::Tiles { chunks } => chunks[0].cells.as_ptr(),
        _ => unreachable!(),
    };
    let before = map.clone();
    assert!(
        map.set_tiles(&[
            TileEdit {
                layer: 1,
                x: 0,
                y: 0,
                gid: 2
            },
            TileEdit {
                layer: 99,
                x: 1,
                y: 0,
                gid: 1
            }
        ])
        .is_err()
    );
    assert_eq!(map, before);
    assert_eq!(map.tile(1, 0, 0), 1);
    assert!(
        map.set_tiles(&[TileEdit {
            layer: 1,
            x: 0,
            y: 0,
            gid: 999
        }])
        .is_err()
    );
    assert!(map.set_tile(1, -1, 0, 1).is_err());
    let stats = map
        .set_tiles(&[
            TileEdit {
                layer: 1,
                x: 0,
                y: 0,
                gid: 2,
            },
            TileEdit {
                layer: 1,
                x: 0,
                y: 0,
                gid: 1 | FLIP_X,
            },
        ])
        .unwrap();
    assert_eq!(stats.changed_cells, 1);
    assert_eq!(map.tile(1, 0, 0), 1 | FLIP_X, "the last one counts");
    assert_eq!(stats.inserted_cells, 0);
    let after = match &map.layers[0].content {
        LayerContent::Tiles { chunks } => chunks[0].cells.as_ptr(),
        _ => unreachable!(),
    };
    assert_eq!(buffer, after);
    assert_eq!(map.set_tiles(&[]).unwrap(), EditStats::default());
    map.validate().unwrap();
}

#[test]
fn map_batch_validates_every_edit_without_copying_or_partial_mutation() {
    let mut map = parse_fixture(fixture());
    let before = map.clone();
    assert!(
        map.set_tiles(&[
            TileEdit {
                layer: 1,
                x: 0,
                y: 0,
                gid: 2
            },
            TileEdit {
                layer: 1,
                x: 4,
                y: 0,
                gid: 1
            }
        ])
        .is_err()
    );
    assert_eq!(map, before);
    map.set_tiles(&[
        TileEdit {
            layer: 1,
            x: 0,
            y: 0,
            gid: 2,
        },
        TileEdit {
            layer: 1,
            x: 1,
            y: 0,
            gid: 2,
        },
    ])
    .unwrap();
    map.validate().unwrap();
    let mut rectangular = map;
    rectangular.tile_height = 1;
    rectangular.tilesets[0].tile_height = 1;
    rectangular.validate().unwrap();
    assert!(rectangular.set_tile(1, 0, 0, 1 | TRANSPOSE).is_err());
    assert!(rectangular.set_tile(1, i32::MIN, 0, 1).is_err());
}

/// Which tiles are drawn, by where they are on the canvas.
#[cfg(feature = "png")]
#[test]
fn only_tiles_in_view_are_drawn() {
    let root = tempfile::tempdir().unwrap();
    let mut pixels = vec![255; 4 * 2 * 4];
    for y in 0..2 {
        pixels[y * 16..][..8].copy_from_slice(&[255, 0, 0, 255, 255, 0, 0, 255]);
    }
    quasar_render_2d::write_png(root.path().join("atlas.png"), 4, 2, &pixels).unwrap();
    let assets = AssetRoot::new(root.path()).unwrap();
    let mut map = parse_fixture(fixture());
    (map.width, map.height) = (1000, 1000);
    map.layers.truncate(1);
    map.layers[0].offset = [10., -4.];
    let mut cells = vec![2; 1_000_000];
    cells[402 * 1000 + 295] = 1;
    map.layers[0].content = LayerContent::Tiles {
        chunks: vec![Chunk {
            x: 0,
            y: 0,
            width: 1000,
            height: 1000,
            cells,
        }],
    };
    let mut view = quasar_tilemap::render::View {
        x: 600.,
        y: 800.,
        width: 32,
        height: 32,
        zoom: 1.,
    };
    let (image, tiles) = quasar_tilemap::render::preview(&map, &assets, view, 0).unwrap();
    assert_eq!(tiles, 256);
    let red = |i: &[u8]| {
        i.as_chunks::<4>()
            .0
            .iter()
            .position(|p| *p == [255, 0, 0, 255])
    };
    assert_eq!(red(&image), Some(0), "295 * 2 + 10, 402 * 2 - 4");
    // Half a tile further, one more column and row show.
    (view.x, view.y) = (601., 801.);
    let (_, tiles) = quasar_tilemap::render::preview(&map, &assets, view, 0).unwrap();
    assert_eq!(tiles, 17 * 17);
}

#[cfg(feature = "render-2d")]
#[test]
fn preloaded_tilesets_share_identity_without_io_and_validate_all_declarations() {
    use quasar_render_2d::{Image, Textures};
    use quasar_tilemap::render::LoadedTilesets;
    let mut map = parse_fixture(fixture());
    let image = Image::new(4, 2, vec![255; 32]).unwrap();
    let mut textures = Textures::default();
    let id = textures.insert(image.clone());
    assert_eq!(
        image.rgba().as_ptr(),
        textures.get(id).unwrap().rgba().as_ptr()
    );
    let mut set = map.tilesets[0].clone();
    set.first_gid = 3;
    set.image = "./textures/../atlas.png".into();
    map.tilesets.push(set);
    let mut calls = 0;
    let loaded = LoadedTilesets::from_textures(&map, &textures, |path| {
        calls += 1;
        assert_eq!(path, "atlas.png");
        Ok(id)
    })
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(
        loaded
            .atlas(0)
            .unwrap()
            .sprite(0, quasar_render_2d::Rect::new(0., 0., 2., 2.))
            .unwrap()
            .texture,
        id
    );
    assert_eq!(
        loaded
            .atlas(1)
            .unwrap()
            .sprite(0, quasar_render_2d::Rect::new(0., 0., 2., 2.))
            .unwrap()
            .texture,
        id
    );
    let bad = textures.declare_external(8, 2).unwrap();
    assert!(LoadedTilesets::from_textures(&map, &textures, |_| Ok(bad)).is_err());
    textures.remove(id);
    assert!(LoadedTilesets::from_textures(&map, &textures, |_| Ok(id)).is_err());
}

#[test]
fn live_edit_budgets_reject_complete_batch_before_any_write() {
    let mut map = parse_fixture(fixture());
    map.infinite = true;
    map.layers[0].content = LayerContent::Tiles {
        chunks: vec![Chunk {
            x: 0,
            y: 0,
            width: 2048,
            height: 2048,
            cells: vec![1; MAX_CELLS],
        }],
    };
    assert!(
        map.set_tiles(&[
            TileEdit {
                layer: 1,
                x: 0,
                y: 0,
                gid: 2
            },
            TileEdit {
                layer: 1,
                x: -1,
                y: 0,
                gid: 2
            }
        ])
        .is_err()
    );
    assert_eq!(map.tile(1, 0, 0), 1);
    assert_eq!(map.tile(1, -1, 0), 0);
    let mut map = parse_fixture(fixture());
    map.infinite = true;
    map.layers[0].content = LayerContent::Tiles {
        chunks: (0..65536)
            .map(|x| Chunk {
                x: x * 2,
                y: 0,
                width: 1,
                height: 1,
                cells: vec![1],
            })
            .collect(),
    };
    assert!(map.set_tile(1, 1, 0, 2).is_err());
    assert_eq!(map.tile(1, 1, 0), 0);
    // Replacing cells never consumes chunk budget, including empty cells.
    map.set_tile(1, 0, 0, 0).unwrap();
    assert_eq!(map.tile(1, 0, 0), 0);
}

#[test]
fn editing_far_edge_of_valid_infinite_chunk_preserves_origin_bound_semantics() {
    let mut map = parse_fixture(fixture());
    map.infinite = true;
    map.layers[0].content = LayerContent::Tiles {
        chunks: vec![Chunk {
            x: 1_000_000,
            y: 1_000_000,
            width: 2,
            height: 2,
            cells: vec![1; 4],
        }],
    };
    map.set_tile(1, 1_000_001, 1_000_001, 2).unwrap();
    map.set_tile(1, 1_000_001, 1_000_001, 1).unwrap();
    assert_eq!(map.tile(1, 1_000_001, 1_000_001), 1);
    assert!(map.set_tile(1, 1_000_002, 1_000_001, 2).is_err());
    map.validate().unwrap();
}

#[test]
fn painting_an_endless_map_fills_chunks() {
    let mut map = parse_fixture(fixture());
    map.infinite = true;
    map.layers[0].content = LayerContent::Tiles { chunks: vec![] };
    let edit = |x, y, gid| TileEdit {
        layer: 1,
        x,
        y,
        gid,
    };
    let chunks = |map: &Map| match &map.layers[0].content {
        LayerContent::Tiles { chunks } => chunks.len(),
        _ => unreachable!(),
    };
    map.set_tiles(&[edit(500, 500, 0)]).unwrap();
    assert_eq!(chunks(&map), 0, "nothing was taken away there");
    for x in -40..40 {
        map.set_tiles(&[edit(x, 3, 2)]).unwrap();
    }
    assert_eq!(chunks(&map), 4);
    assert!((-40..40).all(|x| map.tile(1, x, 3) == 2) && map.tile(1, 40, 3) == 0);
    map.validate().unwrap();
}

#[test]
fn new_chunks_stay_inside_a_map_that_ends_and_off_others() {
    let mut map = parse_fixture(fixture());
    let (width, height) = (map.width as i32, map.height as i32);
    let one = |x, y| Chunk {
        x,
        y,
        width: 1,
        height: 1,
        cells: vec![1],
    };
    map.layers[0].content = LayerContent::Tiles { chunks: vec![] };
    let edit = |x, y| TileEdit {
        layer: 1,
        x,
        y,
        gid: 2,
    };
    map.set_tiles(&[edit(width - 1, height - 1)]).unwrap();
    assert_eq!(map.tile(1, width - 1, height - 1), 2);
    map.validate().unwrap();
    map.layers[0].content = LayerContent::Tiles {
        chunks: vec![one(0, 0)],
    };
    map.set_tiles(&[edit(1, 0), edit(0, 0)]).unwrap();
    assert_eq!([0, 1].map(|x| map.tile(1, x, 0)), [2, 2]);
    map.validate().unwrap();
}
