//! Remote-control queries over a running game's scene entities (feature
//! `tools`), so a tool in another process (the editor's separate-process
//! play mode, a test, an agent) can read the play world as a scene.
//!
//! * `scene.capture` `{"name"?: string}`: every entity with a
//!   [`SceneId`](crate::ecs::SceneId), as a scene document (see
//!   [`crate::ecs::capture`]).
//! * `scene.inspect` `{"id": string}`: the registered components of one
//!   scene node, by its path or by the ID it has in the captured scene.
use crate::ecs::{capture, node_ids};
use quasar_runtime::{App, Plugin};
use quasar_tools::RemoteExt;
use serde_json::{Value, json};

/// Adds the `scene.*` remote queries.
pub struct SceneRemotePlugin;

impl Plugin for SceneRemotePlugin {
    fn build(&self, app: &mut App) {
        app.add_remote_query("scene.capture", |world, args| {
            let name = args.get("name").and_then(Value::as_str).unwrap_or("play");
            serde_json::to_value(capture(world, name)).map_err(|e| e.to_string())
        })
        .add_remote_query("scene.inspect", |world, args| {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or("scene.inspect needs 'id'")?;
            let nodes = node_ids(world);
            let by_path = nodes.iter().find(|(path, ..)| path == id);
            let (_, entity, _) = by_path
                .or_else(|| nodes.iter().find(|(.., captured)| captured == id))
                .ok_or_else(|| format!("no scene node '{id}'"))?;
            let mut out = quasar_reflect::reflect_entity(world, *entity);
            out.append(&mut quasar_reflect::reflect_states(world, *entity));
            out.remove("SceneId");
            out.remove("Name");
            Ok(json!(out))
        });
    }
}
