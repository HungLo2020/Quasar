use quasar_world::*;
use serde_json::json;

fn exercise(store: impl CellStore) {
    let mut p = Persistence::new(JsonCodec::<serde_json::Value>::default(), store);
    assert!(p.load("overworld", Cell::column(0, 0)).unwrap().is_none());
    let cells = [
        (Cell::column(5, -3), json!({"blocks": [1, 2, 3]})),
        (Cell::column(-7, 2), json!({"blocks": []})),
        (Cell::column(0, 0), json!({"biome": "plains"})),
    ];
    assert_eq!(
        p.save_all("overworld", cells.iter().map(|(c, d)| (*c, d)))
            .unwrap(),
        3
    );
    p.save("the_nether", Cell::column(1, 1), &json!(null))
        .unwrap();
    assert_eq!(
        p.store.cells("overworld").unwrap(),
        vec![Cell::column(-7, 2), Cell::column(0, 0), Cell::column(5, -3)]
    );
    assert_eq!(p.store.cells("the_nether").unwrap().len(), 1);
    assert_eq!(p.store.cells("the_end").unwrap(), vec![]);
    assert_eq!(
        p.load("overworld", Cell::column(5, -3)).unwrap(),
        Some(json!({"blocks": [1, 2, 3]}))
    );
    let generated = p
        .load_or(
            "overworld",
            Cell::column(9, 9),
            |c| json!({"generated": c.x}),
        )
        .unwrap();
    assert_eq!(generated, json!({"generated": 9}));
    assert!(p.store.delete("overworld", Cell::column(0, 0)).unwrap());
    assert!(!p.store.delete("overworld", Cell::column(0, 0)).unwrap());
    p.store
        .write("overworld", Cell::column(2, 2), b"{not json")
        .unwrap();
    assert!(matches!(
        p.load("overworld", Cell::column(2, 2)),
        Err(StoreError::Corrupt { .. })
    ));
}

#[test]
fn memory_store_round_trips() {
    exercise(MemoryStore::new());
}

#[test]
fn directory_store_round_trips_and_rejects_bad_level_names() {
    let dir = tempfile::tempdir().unwrap();
    exercise(DirStore::new(dir.path()));
    assert!(dir.path().join("overworld/5.0.-3.cell").exists());
    let mut store = DirStore::new(dir.path());
    for bad in ["", "..", "a/b", "../escape"] {
        assert!(matches!(
            store.write(bad, Cell::default(), b"x"),
            Err(StoreError::BadLevelName(_))
        ));
    }
    // Stray files are ignored by listings.
    std::fs::write(dir.path().join("overworld/notes.txt"), "hi").unwrap();
    assert_eq!(store.cells("overworld").unwrap().len(), 3);
}

#[test]
fn levels_are_runtime_data() {
    let mut levels = Levels::new();
    let overworld = levels.add(LevelDesc::new("overworld", 16.0, Neighborhood::Columns));
    let nether = levels.add(LevelDesc::new("the_nether", 16.0, Neighborhood::Columns));
    assert_eq!(
        levels.add(LevelDesc::new("overworld", 8.0, Neighborhood::Volume)),
        overworld
    );
    assert_eq!(levels.id("the_nether"), Some(nether));
    assert_eq!(levels.get(overworld).unwrap().cell_size, 16.0);
    let text = serde_json::to_string(&levels).unwrap();
    let back: Levels = serde_json::from_str(&text).unwrap();
    assert_eq!(back, levels);
    assert_eq!(
        Cell::containing([-0.5, 70.0, 33.0], 16.0, Neighborhood::Columns),
        Cell::column(-1, 2)
    );
}
