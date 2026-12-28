//! Watching animations while editing (feature `tools`).
//!
//! - `animation.preview {node?, play?}` plays the `Animation` of a node in
//!   the viewport, or with `play` false lets it rest again. Nothing in the
//!   scene changes, and what the clip, its speed and looping are can be
//!   changed meanwhile.
use crate::plugin::{EditorPlugin, PanelItem};
use crate::{ActionInfo, ActionRequest, Editor};
use serde_json::{Value, json};

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClipsPlugin;

/// The file of clips that change the fields of the node `id`.
fn property_clips<'a>(editor: &'a Editor, id: &str) -> Option<&'a str> {
    let clips = editor.scene().node(id)?.components.get("PropertyClips")?;
    clips["file"].as_str().filter(|f| !f.is_empty())
}

/// Whether the node `id` shows a model or plays clips that change its fields;
/// one inside a prefab may.
fn can_play(editor: &Editor, id: &str) -> bool {
    if property_clips(editor, id).is_some() {
        return true;
    }
    editor.scene().node(id).is_none_or(|n| {
        let mesh = n.components.get("Mesh");
        mesh.is_some_and(|m| m["shape"].get("model").is_some())
    })
}

impl EditorPlugin for ClipsPlugin {
    fn name(&self) -> &str {
        "clips"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.register_action(
            ActionInfo::new(
                "animation.preview",
                "Plays the Animation of a node with a model or PropertyClips in the viewport while the scene is edited, or with `play` false lets it rest again. The scene doesn't change.",
                json!({"type": "object", "properties": {
                    "node": {"type": "string", "description": "the selected node when left out"},
                    "play": {"type": "boolean"},
                }, "additionalProperties": false}),
                false,
            ),
            preview,
        )?;
        editor.add_inspector("Animation", |editor, id, _| {
            if !can_play(editor, id) {
                return Vec::new();
            }
            let on = editor.animated().contains_key(id);
            let request = json!({"node": id, "play": !on});
            vec![PanelItem::toggle(
                if on { "Stop preview" } else { "Preview" },
                on,
                ActionRequest::new("animation.preview", request),
            )]
        });
        Ok(())
    }
}

fn preview(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let node = match args.get("node").and_then(Value::as_str) {
        Some(node) => node.to_owned(),
        None => (editor.state().primary())
            .ok_or("select a node, or give 'node'")?
            .to_owned(),
    };
    if let Some(n) = editor.scene().node(&node) {
        if !n.components.contains_key("Animation") {
            return Err(format!("{node} has no Animation"));
        }
        if !can_play(editor, &node) {
            return Err(format!("{node} has no model to move and no clips"));
        }
    } else if !node.contains('/') {
        return Err(format!("no node '{node}'"));
    }
    let play = args.get("play").and_then(Value::as_bool).unwrap_or(true);
    if play && let Some(file) = property_clips(editor, &node).map(str::to_owned) {
        // Only an editor with the timeline knows these files.
        let kinds = editor.documents();
        if kinds.kind_of(&file).is_some() {
            editor.open_beside(&file)?;
        }
    }
    let since = crate::posed::Preview::Since(std::time::Instant::now());
    editor.animate(&node, play.then_some(since));
    let playing: Vec<&String> = editor.animated().keys().collect();
    Ok(json!({ "playing": playing }))
}
