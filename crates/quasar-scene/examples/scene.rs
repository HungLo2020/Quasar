//! Headless scene tool for scripts and agents.
//!
//! ```text
//! cargo run -p quasar-scene --example scene -- validate level.scene.json [--root DIR]
//! cargo run -p quasar-scene --example scene -- flatten  level.scene.json [--root DIR]
//! cargo run -p quasar-scene --example scene -- get      level.scene.json player:Transform.translation
//! cargo run -p quasar-scene --example scene -- set      level.scene.json player:Transform.translation '[0,2,0]'
//! cargo run -p quasar-scene --example scene -- fmt      level.scene.json
//! ```
//!
//! `--root` is the asset root (default: the scene file's directory).

use quasar_assets::AssetFiles;
use quasar_scene::Scene;
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("scene: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let root = match args.iter().position(|a| a == "--root") {
        Some(i) => {
            let dir = args.get(i + 1).cloned().ok_or("--root needs a directory")?;
            args.drain(i..=i + 1);
            Some(PathBuf::from(dir))
        }
        None => None,
    };
    let [command, file, rest @ ..] = args.as_slice() else {
        return Err("usage: scene <validate|flatten|get|set|fmt> FILE [ARGS] [--root DIR]".into());
    };
    let path = PathBuf::from(file);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
    let mut scene = Scene::from_text(&text).map_err(|e| e.to_string())?;
    let assets = AssetFiles::folder(root.unwrap_or_else(|| {
        path.parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }));
    match (command.as_str(), rest) {
        ("validate", []) => {
            scene.validate(&assets).map_err(|e| e.to_string())?;
            println!("ok: {} nodes", scene.nodes.len());
        }
        ("flatten", []) => {
            for node in scene.flatten(&assets).map_err(|e| e.to_string())? {
                let components: Vec<&String> = node.components.keys().collect();
                println!(
                    "{} parent={} components={components:?}",
                    node.path,
                    node.parent.as_deref().unwrap_or("-")
                );
            }
        }
        ("get", [address]) => {
            let value = scene
                .get(address)
                .ok_or_else(|| format!("no value at {address}"))?;
            println!("{value}");
        }
        ("set", [address, value]) => {
            let value = serde_json::from_str(value).map_err(|e| format!("value: {e}"))?;
            if !scene.set(address, value) {
                return Err(format!("cannot set {address}"));
            }
            std::fs::write(&path, scene.to_text()).map_err(|e| e.to_string())?;
        }
        ("fmt", []) => std::fs::write(&path, scene.to_text()).map_err(|e| e.to_string())?,
        _ => return Err(format!("unknown command '{command}' or wrong arguments")),
    }
    Ok(())
}
