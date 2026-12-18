//! Editing a scene through the remote-control API and the console, so
//! agents and scripts use the same commands as the editor shell.
//!
//! | query | `args` | result |
//! |---|---|---|
//! | `editor.apply` | a command or an array of commands | `{applied, revision}` |
//! | `editor.undo` / `editor.redo` | | the command undone or redone |
//! | `editor.scene` | | the scene document text |
//! | `editor.history` | | the applied commands |
//! | `editor.hierarchy` | | `[{depth, id, name, instance}]` |
//! | `editor.inspect` | `{id}` | `{Component: {path: value}}` |
//! | `editor.save` | `{path}` (optional) | the path written |
//!
//! Console: `node.add ID [PARENT]`, `node.remove ID`,
//! `node.set NODE:Component.field JSON`, `edit.undo`, `edit.redo`,
//! `edit.save [PATH]`.
use crate::command::{EditCommand, EditSession};
use crate::inspect::{hierarchy, inspect};
use quasar_runtime::prelude::*;
use quasar_tools::{ConsoleExt, RemoteExt};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

/// The scene being edited (a resource), and where it saves.
#[derive(Resource)]
pub struct EditorDocument {
    pub session: EditSession,
    pub path: Option<PathBuf>,
}

impl EditorDocument {
    /// Writes the scene to `path` (or the document's path) and marks it
    /// saved.
    pub fn save(&mut self, path: Option<PathBuf>) -> Result<PathBuf, String> {
        let path = path
            .or_else(|| self.path.clone())
            .ok_or("no path to save to")?;
        std::fs::write(&path, self.session.scene().to_text())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        self.session.mark_saved();
        self.path = Some(path.clone());
        Ok(path)
    }
}

fn document(world: &mut World) -> Result<Mut<'_, EditorDocument>, String> {
    world
        .get_resource_mut::<EditorDocument>()
        .ok_or_else(|| "no editor document".to_owned())
}

/// Adds editing to an app.
pub trait EditorExt {
    /// Inserts `document` and registers the `editor.*` remote queries and
    /// the editing console commands.
    fn add_editor(&mut self, document: EditorDocument) -> &mut Self;
}

impl EditorExt for App {
    fn add_editor(&mut self, editor: EditorDocument) -> &mut Self {
        self.insert_resource(editor)
            .add_remote_query("editor.apply", |world, args| {
                let commands =
                    EditCommand::from_value_many(args.clone()).map_err(|e| e.to_string())?;
                let mut doc = document(world)?;
                let applied = doc
                    .session
                    .apply_all(commands)
                    .map_err(|(n, e)| format!("command {n}: {e}"))?;
                Ok(json!({"applied": applied, "revision": doc.session.revision()}))
            })
            .add_remote_query("editor.undo", |world, _| {
                let c = document(world)?.session.undo().map_err(|e| e.to_string())?;
                serde_json::to_value(c).map_err(|e| e.to_string())
            })
            .add_remote_query("editor.redo", |world, _| {
                let c = document(world)?.session.redo().map_err(|e| e.to_string())?;
                serde_json::to_value(c).map_err(|e| e.to_string())
            })
            .add_remote_query("editor.scene", |world, _| {
                Ok(Value::String(document(world)?.session.scene().to_text()))
            })
            .add_remote_query("editor.history", |world, _| {
                serde_json::to_value(document(world)?.session.history())
                    .map_err(|e| e.to_string())
            })
            .add_remote_query("editor.hierarchy", |world, _| {
                let doc = document(world)?;
                Ok(hierarchy(doc.session.scene())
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
                let doc = document(world)?;
                let components =
                    inspect(doc.session.scene(), &id).ok_or_else(|| format!("no node '{id}'"))?;
                let mut out = Map::new();
                for c in components {
                    let fields: Map<String, Value> =
                        c.fields.into_iter().map(|f| (f.path, f.value)).collect();
                    out.insert(c.name, Value::Object(fields));
                }
                Ok(Value::Object(out))
            })
            .add_remote_query("editor.save", |world, args| {
                let path = args.get("path").and_then(Value::as_str).map(PathBuf::from);
                let written = document(world)?.save(path)?;
                Ok(Value::String(written.display().to_string()))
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
                let c = document(world)?.session.undo().map_err(|e| e.to_string())?;
                Ok(format!("undid {}", c.to_line()))
            })
            .add_console_command("edit.redo", "redoes the last undone edit", |world, _| {
                let c = document(world)?.session.redo().map_err(|e| e.to_string())?;
                Ok(format!("redid {}", c.to_line()))
            })
            .add_console_command("edit.save", "edit.save [PATH]: saves the scene", |world, args| {
                let path = document(world)?.save(args.first().map(PathBuf::from))?;
                Ok(format!("saved {}", path.display()))
            })
    }
}

fn apply(world: &mut World, command: EditCommand) -> Result<String, String> {
    let line = command.to_line();
    document(world)?
        .session
        .apply(command)
        .map_err(|e| e.to_string())?;
    Ok(format!("applied {line}"))
}
