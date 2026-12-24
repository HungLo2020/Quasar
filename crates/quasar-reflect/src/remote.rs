//! Remote-control queries over the registry.
//!
//! All are `{"cmd":"query","name":"reflect.<op>","args":{...}}`:
//!
//! * `reflect.types`: registered names, kinds and Rust types.
//! * `reflect.entities` `{"with": "Name"}`: entities (as `to_bits` numbers)
//!   with any registered component, or with the named one.
//! * `reflect.entity` `{"entity": n}`: every registered component of one
//!   entity, with those that can only be read.
//! * `reflect.get` `{"entity": n, "path": "Type.field"}`; omit `entity` for a
//!   resource.
//! * `reflect.set` `{"entity": n, "path": "Type.field", "value": v}`.
//! * `reflect.remove` `{"entity": n, "name": "Type"}`.

use crate::{
    Kind, TypeRegistry, reflect_entity, reflect_get, reflect_remove, reflect_resource, reflect_set,
    reflect_set_resource, reflect_states,
};
use quasar_ecs::prelude::*;
use quasar_runtime::{App, Plugin};
use quasar_tools::RemoteExt;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Adds the `reflect.*` remote queries (and the registry if missing).
pub struct ReflectRemotePlugin;

fn entity_arg(world: &World, args: &Value) -> Result<Option<Entity>, String> {
    let Some(v) = args.get("entity") else {
        return Ok(None);
    };
    let bits = v
        .as_u64()
        .ok_or("entity must be a number (Entity::to_bits)")?;
    let entity = Entity::try_from_bits(bits).ok_or("not an entity")?;
    if world.get_entity(entity).is_err() {
        return Err(format!("no entity {bits}"));
    }
    Ok(Some(entity))
}

fn path_arg(args: &Value) -> Result<String, String> {
    args.get("path")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "missing 'path'".to_owned())
}

/// The components of an entity, with those that can only be read.
fn all(world: &World, entity: Entity) -> BTreeMap<String, Value> {
    let mut all = reflect_entity(world, entity);
    all.append(&mut reflect_states(world, entity));
    all
}

impl Plugin for ReflectRemotePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TypeRegistry>()
            .add_remote_query("reflect.types", |world, _| {
                Ok(Value::Array(
                    world
                        .resource::<TypeRegistry>()
                        .iter()
                        .map(|r| {
                            json!({
                                "name": r.name(),
                                "kind": match r.kind() {
                                    Kind::Component => "component",
                                    Kind::Resource => "resource",
                                    Kind::State => "state",
                                },
                                "type": r.type_name(),
                            })
                        })
                        .collect(),
                ))
            })
            .add_remote_query("reflect.entities", |world, args| {
                let with = args.get("with").and_then(Value::as_str).map(str::to_owned);
                let mut q = world.query_filtered::<Entity, (
                    Without<quasar_ecs::resource::IsResource>,
                    Without<quasar_ecs::observer::Observer>,
                )>();
                let entities: Vec<Entity> = q.iter(world).collect();
                let mut out = Vec::new();
                for e in entities {
                    let components = all(world, e);
                    let keep = match &with {
                        Some(name) => components.contains_key(name),
                        None => !components.is_empty(),
                    };
                    if keep {
                        out.push(json!(e.to_bits()));
                    }
                }
                out.sort_by_key(|v| v.as_u64());
                Ok(Value::Array(out))
            })
            .add_remote_query("reflect.entity", |world, args| {
                let entity = entity_arg(world, args)?.ok_or("missing 'entity'")?;
                Ok(json!(all(world, entity)))
            })
            .add_remote_query("reflect.get", |world, args| {
                let path = path_arg(args)?;
                match entity_arg(world, args)? {
                    Some(e) => reflect_get(world, e, &path),
                    None => reflect_resource(world, &path),
                }
                .map_err(|e| e.to_string())
            })
            .add_remote_query("reflect.set", |world, args| {
                let path = path_arg(args)?;
                let value = args.get("value").cloned().ok_or("missing 'value'")?;
                match entity_arg(world, args)? {
                    Some(e) => reflect_set(world, e, &path, value),
                    None => reflect_set_resource(world, &path, value),
                }
                .map(|()| Value::Null)
                .map_err(|e| e.to_string())
            })
            .add_remote_query("reflect.remove", |world, args| {
                let entity = entity_arg(world, args)?.ok_or("missing 'entity'")?;
                let name = args
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("missing 'name'")?;
                reflect_remove(world, entity, name)
                    .map(Value::Bool)
                    .map_err(|e| e.to_string())
            });
    }
}
