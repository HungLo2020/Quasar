//! The game's own loop drives the runtime.

use host_driven::*;

#[test]
fn the_host_loop_drives_one_runtime_frame_per_iteration() {
    let mut app = build_app();
    run(&mut app, 30);
    let world = app.world();
    assert_eq!(world.resource::<LegacyTime>().0, 30);
    assert_eq!(world.resource::<quasar_runtime::Clock>().tick(), 30);
    assert_eq!(world.resource::<ChunkTable>().chunks.len(), 25);
}

#[test]
fn engine_streaming_matches_the_games_chunk_table() {
    let mut app = build_app();
    for _ in 0..8 {
        run(&mut app, 10);
        assert!(streaming_matches(app.world()));
    }
    // A change that only the game makes shows up.
    let mut table = app.world_mut().resource_mut::<ChunkTable>();
    table.chunks.insert(
        (999, 999),
        ChunkRecord {
            loaded_at: 0,
            seed: 0,
        },
    );
    assert!(!streaming_matches(app.world()));
}
