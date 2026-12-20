#![cfg(feature = "runtime")]

use quasar_components::{ComponentsPlugin, Transform};
use quasar_runtime::prelude::*;
use quasar_world::*;
use std::time::Duration;

fn app() -> (App, LevelId) {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin::default(), WorldPlugin));
    let level = app.world_mut().resource_mut::<WorldStreams>().add_level(
        LevelDesc::new("overworld", 16.0, Neighborhood::Columns),
        StreamConfig {
            max_level: 12,
            load_level: 10,
            ..StreamConfig::new(Neighborhood::Columns, 10, 2)
        },
    );
    (app, level)
}

#[test]
fn sources_stream_cells_around_their_transforms() {
    let (mut app, level) = app();
    let player = app
        .world_mut()
        .spawn((
            Transform::from_xyz(8.0, 64.0, 8.0),
            StreamingSource { level, radius: 1 },
        ))
        .id();
    app.frame(Duration::from_millis(50));
    let streams = app.world().resource::<WorldStreams>();
    let plan = streams.plan(level).unwrap();
    assert_eq!(plan.load.len(), 9);
    assert_eq!(plan.load[0], Cell::column(0, 0));

    // Walk two cells east: the west column unloads, the east one loads.
    app.world_mut()
        .entity_mut(player)
        .insert(Transform::from_xyz(40.0, 64.0, 8.0));
    app.frame(Duration::from_millis(50));
    let plan = app
        .world()
        .resource::<WorldStreams>()
        .plan(level)
        .unwrap()
        .clone();
    assert_eq!(plan.unload.len(), 6);
    assert_eq!(plan.load.len(), 6);
    assert!(plan.load.iter().all(|c| c.x >= 2));

    // Despawning the source unloads everything.
    app.world_mut().despawn(player);
    app.frame(Duration::from_millis(50));
    let streams = app.world().resource::<WorldStreams>();
    assert_eq!(streams.plan(level).unwrap().unload.len(), 9);
    assert_eq!(streams.streamer(level).unwrap().stats().resident, 0);
}
