//! Saving from the console and remote control.
use super::*;
use quasar_tools::{ConsoleExt, RemoteExt};
use serde_json::json;

/// The console commands `save` and `load`, and the remote query `saves`.
pub fn add(app: &mut App) {
    let help = "save [slot]: save the game, in its slot or another";
    app.add_console_command("save", help, |world, args| {
        let mut saves = world.resource_mut::<Saves>();
        match args {
            [] if saves.slot.is_none() => return Err("name a slot: save <slot>".into()),
            [] => {}
            [slot] if saves.slot.is_none() => saves.start(slot, slot),
            [slot] if saves.slot.as_ref() == Some(slot) => {}
            [slot] => saves.go_on_in(slot, slot),
            _ => return Err("usage: save [slot]".into()),
        }
        saves.save();
        Ok(String::new())
    })
    .add_console_command("load", "load <slot>: load a saved game", |world, args| {
        let mut saves = world.resource_mut::<Saves>();
        let list = saves.list();
        match args {
            [slot] if list.iter().any(|s| s.slot == *slot) => {
                saves.load(slot);
                Ok(String::new())
            }
            _ => {
                let all: Vec<_> = list.iter().map(|s| s.slot.as_str()).collect();
                Err(format!("usage: load <slot>; there is {}", all.join(", ")))
            }
        }
    })
    .add_remote_query("saves", |world, _| {
        let saves = world.resource::<Saves>();
        let list = saves.list();
        let list = list.iter().map(|s| {
            json!({
                "slot": s.slot,
                "name": s.info.name,
                "saved_at": s.info.saved_at,
                "played": s.info.played,
                "details": s.info.details,
                "path": s.path,
            })
        });
        Ok(json!({
            "slot": saves.slot(),
            "saving": saves.is_saving(),
            "loading": saves.is_loading(),
            "asleep": world.resource::<Sleepers>().count(),
            "list": list.collect::<Vec<_>>(),
        }))
    });
}
