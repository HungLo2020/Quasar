//! The editor through the remote-control API and the console, so agents
//! and scripts do everything the window does.
//!
//! | query | `args` | result |
//! |---|---|---|
//! | `editor.do` | an action `{action, args}` or an array of them | the action's result (an array for an array) |
//! | `editor.actions` | | every action: `{name, description, args (JSON Schema), edits_scene}` |
//! | `editor.state` | | the editor state (selection, camera, gizmo, play, layout, ...) |
//! | `editor.screenshot` | `{path, width?, height?}` | the path written |
//! | `editor.log` | `{since?}` | performed actions after `since` |
//! | `editor.apply` | a command or an array of commands | `{applied, revision}` |
//! | `editor.undo` / `editor.redo` | | the command undone or redone |
//! | `editor.scene` | | the scene document text |
//! | `editor.history` | | the applied commands |
//! | `editor.hierarchy` | | `[{depth, id, name, instance}]` |
//! | `editor.inspect` | `{id}` | `{Component: {path: value}}`; while playing, `live` has the play world's values |
//! | `editor.save` | `{path}` (optional) | the path written |
//!
//! Console: `node.add ID [PARENT]`, `node.remove ID`,
//! `node.set NODE:Component.field JSON`, `edit.undo`, `edit.redo`,
//! `edit.save [PATH]`, and `editor.do ACTION [key=value ...]` (`ids=a,b`;
//! values that parse as JSON, such as `delta=[1,0,0]`, are JSON).
use crate::action::{ActionRequest, EditorAction};
use crate::command::EditCommand;
use crate::editor::Editor;
use crate::inspect::{hierarchy, inspect};
use quasar_runtime::prelude::*;
use quasar_tools::{ConsoleExt, RemoteExt};
use serde_json::{Map, Value, json};
use std::sync::{Arc, Mutex, MutexGuard};

/// The editor shared between the window, the headless loop and remote
/// control (a resource).
#[derive(Resource, Clone)]
pub struct EditorHandle(pub Arc<Mutex<Editor>>);

impl EditorHandle {
    pub fn new(editor: Editor) -> Self {
        Self(Arc::new(Mutex::new(editor)))
    }

    /// Locks the editor (a panic while locked is recovered from: the
    /// editor's state is only changed through refusable actions).
    pub fn lock(&self) -> MutexGuard<'_, Editor> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn editor(world: &mut World) -> Result<EditorHandle, String> {
    world
        .get_resource::<EditorHandle>()
        .cloned()
        .ok_or_else(|| "no editor".to_owned())
}

fn perform(world: &mut World, request: ActionRequest) -> Result<Value, String> {
    editor(world)?.lock().perform(request)
}

/// Adds the editor to an app.
pub trait EditorExt {
    /// Inserts the editor (as an [`EditorHandle`]) and registers the
    /// `editor.*` remote queries and the editing console commands.
    fn add_editor(&mut self, editor: impl Into<EditorHandle>) -> &mut Self;
}

impl From<Editor> for EditorHandle {
    fn from(editor: Editor) -> Self {
        Self::new(editor)
    }
}

impl EditorExt for App {
    fn add_editor(&mut self, handle: impl Into<EditorHandle>) -> &mut Self {
        self.insert_resource(handle.into())
            .add_remote_query("editor.do", |world, args| match args {
                Value::Array(items) => {
                    let handle = editor(world)?;
                    let mut e = handle.lock();
                    let mut out = Vec::new();
                    for (n, item) in items.iter().enumerate() {
                        let request = ActionRequest::from_value(item.clone())
                            .map_err(|err| format!("action {n}: {err}"))?;
                        out.push(e.perform(request).map_err(|err| format!("action {n}: {err}"))?);
                    }
                    Ok(Value::Array(out))
                }
                other => perform(world, ActionRequest::from_value(other.clone())?),
            })
            .add_remote_query("editor.actions", |world, _| {
                serde_json::to_value(editor(world)?.lock().actions()).map_err(|e| e.to_string())
            })
            .add_remote_query("editor.state", |world, _| {
                Ok(editor(world)?.lock().state_json())
            })
            .add_remote_query("editor.screenshot", |world, args| {
                perform(world, ActionRequest::new("screenshot", args.clone()))
            })
            .add_remote_query("editor.log", |world, args| {
                let since = args.get("since").and_then(Value::as_u64).unwrap_or(0);
                let handle = editor(world)?;
                let e = handle.lock();
                serde_json::to_value(e.log().iter().filter(|l| l.seq > since).collect::<Vec<_>>())
                    .map_err(|e| e.to_string())
            })
            .add_remote_query("editor.apply", |world, args| {
                let commands =
                    EditCommand::from_value_many(args.clone()).map_err(|e| e.to_string())?;
                let handle = editor(world)?;
                let mut e = handle.lock();
                let mut applied = 0;
                for c in commands {
                    e.act(EditorAction::Edit(c))
                        .map_err(|err| format!("command {applied}: {err}"))?;
                    applied += 1;
                }
                Ok(json!({"applied": applied, "revision": e.session().revision()}))
            })
            .add_remote_query("editor.undo", |world, _| {
                perform(world, ActionRequest::new("undo", Value::Null))
            })
            .add_remote_query("editor.redo", |world, _| {
                perform(world, ActionRequest::new("redo", Value::Null))
            })
            .add_remote_query("editor.scene", |world, _| {
                Ok(Value::String(editor(world)?.lock().scene().to_text()))
            })
            .add_remote_query("editor.history", |world, _| {
                serde_json::to_value(editor(world)?.lock().session().history())
                    .map_err(|e| e.to_string())
            })
            .add_remote_query("editor.hierarchy", |world, _| {
                let handle = editor(world)?;
                let e = handle.lock();
                Ok(hierarchy(e.scene())
                    .into_iter()
                    .map(|r| {
                        json!({"depth": r.depth, "id": r.id, "name": r.name, "instance": r.instance})
                    })
                    .collect())
            })
            .add_remote_query("editor.inspect", |world, args| {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("inspect needs 'id'")?
                    .to_owned();
                let handle = editor(world)?;
                let mut e = handle.lock();
                let components =
                    inspect(e.scene(), &id).ok_or_else(|| format!("no node '{id}'"))?;
                let mut out = Map::new();
                for c in components {
                    let fields: Map<String, Value> =
                        c.fields.into_iter().map(|f| (f.path, f.value)).collect();
                    out.insert(c.name, Value::Object(fields));
                }
                if let Some(live) = e.live_components(&id) {
                    out.insert("live".into(), serde_json::to_value(live).unwrap_or_default());
                }
                Ok(Value::Object(out))
            })
            .add_remote_query("editor.save", |world, args| {
                perform(world, ActionRequest::new("scene.save", args.clone()))
            })
            .add_console_command("node.add", "node.add ID [PARENT]: adds a node", |world, args| {
                let id = args.first().ok_or("node.add ID [PARENT]")?.clone();
                let parent = args.get(1).cloned();
                apply(world, EditCommand::AddNode { id, parent, name: String::new() })
            })
            .add_console_command("node.remove", "node.remove ID: removes a node and its children", |world, args| {
                let id = args.first().ok_or("node.remove ID")?.clone();
                apply(world, EditCommand::RemoveNode { id })
            })
            .add_console_command(
                "node.set",
                "node.set NODE:Component.field JSON: writes a field",
                |world, args| {
                    let [address, rest @ ..] = args else {
                        return Err("node.set NODE:Component.field JSON".into());
                    };
                    let text = rest.join(" ");
                    let value = serde_json::from_str(&text)
                        .unwrap_or_else(|_| Value::String(text.clone()));
                    apply(world, EditCommand::SetField { address: address.clone(), value })
                },
            )
            .add_console_command("edit.undo", "undoes the last edit", |world, _| {
                let c = perform(world, ActionRequest::new("undo", Value::Null))?;
                Ok(format!("undid {c}"))
            })
            .add_console_command("edit.redo", "redoes the last undone edit", |world, _| {
                let c = perform(world, ActionRequest::new("redo", Value::Null))?;
                Ok(format!("redid {c}"))
            })
            .add_console_command("edit.save", "edit.save [PATH]: saves the scene", |world, args| {
                let args = match args.first() {
                    Some(p) => json!({"path": p}),
                    None => Value::Null,
                };
                let path = perform(world, ActionRequest::new("scene.save", args))?;
                Ok(format!("saved {}", path.as_str().unwrap_or_default()))
            })
            .add_console_command(
                "editor.do",
                "editor.do ACTION [key=value ...]: performs an editor action (lists: a,b; JSON values allowed)",
                |world, args| {
                    let [name, rest @ ..] = args else {
                        return Err("editor.do ACTION [key=value ...]".into());
                    };
                    let mut map = Map::new();
                    for pair in rest {
                        let (key, value) = pair
                            .split_once('=')
                            .ok_or_else(|| format!("'{pair}' is not key=value"))?;
                        let value = serde_json::from_str(value).unwrap_or_else(|_| {
                            if value.contains(',') || key == "ids" {
                                Value::Array(value.split(',').map(|v| Value::String(v.to_owned())).collect())
                            } else {
                                Value::String(value.to_owned())
                            }
                        });
                        map.insert(key.to_owned(), value);
                    }
                    let out = perform(world, ActionRequest::new(name.clone(), Value::Object(map)))?;
                    Ok(out.to_string())
                },
            )
    }
}

fn apply(world: &mut World, command: EditCommand) -> Result<String, String> {
    let line = command.to_line();
    editor(world)?.lock().act(EditorAction::Edit(command))?;
    Ok(format!("applied {line}"))
}
