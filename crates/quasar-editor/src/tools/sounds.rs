//! Listening to sounds while editing (feature `sound`).
//!
//! - `sound.play {path, volume?, pitch?}` plays a file of the asset folder
//!   on the computer's speakers, once and in place of the one before; it
//!   returns how many `seconds` it lasts.
//! - `sound.stop`
use super::doc_path;
use crate::plugin::{EditorPlugin, PanelItem};
use crate::{ActionInfo, ActionRequest, Editor};
use quasar_audio::{AudioEngine, Clip, EngineConfig, PlaybackConfig};
use serde_json::{Value, json};
use std::sync::{Mutex, PoisonError};

/// Opened when the first sound plays.
static SPEAKERS: Mutex<Option<AudioEngine>> = Mutex::new(None);

/// See the module docs.
#[derive(Clone, Copy, Debug, Default)]
pub struct SoundsPlugin;

impl EditorPlugin for SoundsPlugin {
    fn name(&self) -> &str {
        "sounds"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        let number = json!({"type": "number"});
        editor.register_action(
            ActionInfo::new(
                "sound.play",
                "Plays a sound file once, on this computer, to hear what it is like. Returns how many seconds it lasts.",
                json!({"type": "object", "properties": {"path": {"type": "string"}, "volume": number, "pitch": number},
                    "required": ["path"], "additionalProperties": false}),
                false,
            ),
            play,
        )?;
        editor.register_action(
            ActionInfo::new(
                "sound.stop",
                "Stops the sound that sound.play started.",
                json!({"type": "object", "properties": {}, "additionalProperties": false}),
                false,
            ),
            |_, _| {
                let speakers = SPEAKERS.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(engine) = &*speakers {
                    engine.stop_all().map_err(|e| e.to_string())?;
                }
                Ok(Value::Null)
            },
        )?;
        editor.add_inspector("Sound", |_, _, value| {
            let file = value["file"].as_str().unwrap_or_default();
            if file.is_empty() {
                return Vec::new();
            }
            let args = json!({"path": file, "volume": value["volume"], "pitch": value["pitch"]});
            vec![PanelItem::Row(vec![
                PanelItem::button("Listen", ActionRequest::new("sound.play", args)),
                PanelItem::button("Stop", ActionRequest::new("sound.stop", json!({}))),
            ])]
        });
        Ok(())
    }
}

fn play(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = doc_path(args).ok_or("give the 'path' of a sound")?;
    let path = crate::docs::clean_path(path)?;
    let clip = Clip::load(editor.assets_root().join(&path)).map_err(|e| format!("{path}: {e}"))?;
    let seconds = clip.duration_seconds();
    let number = |key: &str| args.get(key).and_then(Value::as_f64).unwrap_or(1.0) as f32;
    let config = PlaybackConfig {
        volume: number("volume"),
        pitch: number("pitch"),
        ..Default::default()
    };
    let mut speakers = SPEAKERS.lock().unwrap_or_else(PoisonError::into_inner);
    if speakers.as_ref().is_none_or(AudioEngine::device_lost) {
        let engine = AudioEngine::open(None, EngineConfig::default());
        *speakers = Some(engine.map_err(|e| format!("nothing to play it on: {e}"))?);
    }
    if let Some(engine) = &*speakers {
        engine.stop_all().map_err(|e| e.to_string())?;
        engine.play(clip, config).map_err(|e| e.to_string())?;
    }
    Ok(json!({ "seconds": seconds }))
}
