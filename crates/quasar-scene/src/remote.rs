//! Remote-control queries over a running game's scene entities (feature
//! `tools`), so a tool in another process (the editor's separate-process
//! play mode, a test, an agent) can read the play world as a scene.
//!
//! * `scene.capture` `{"name"?: string}`: every entity with a
//!   [`SceneId`](crate::ecs::SceneId), as a scene document (see
//!   [`crate::ecs::capture`]).
//! * `scene.inspect` `{"id": string}`: the registered components of one
//!   scene node (by authoring path, `~` or `/` separated).
use crate::ecs::{SceneId, capture};
use quasar_ecs::prelude::*;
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
                .ok_or("scene.inspect needs 'id'")?
                .replace('~', "/");
            let mut q = world.query::<(Entity, &SceneId)>();
            let entity = q
                .iter(world)
                .find(|(_, s)| s.0 == id)
                .map(|(e, _)| e)
                .ok_or_else(|| format!("no scene node '{id}'"))?;
            let mut out = quasar_reflect::reflect_entity(world, entity);
            out.remove("SceneId");
            out.remove("Name");
            Ok(json!(out))
        });
    }
}
