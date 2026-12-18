//! The editor's command line: the same edit commands as the editor shell.
//!
//! ```text
//! quasar-editor apply  --commands FILE [--scene IN | --new NAME] [--out OUT]
//!                      [--schema FILE] [--assets DIR]
//! quasar-editor show   --scene FILE
//! quasar-editor inspect --scene FILE --node ID
//! quasar-editor gui    --scene FILE [--schema FILE] [--assets DIR]   (feature gui)
//! quasar-editor screenshot --scene FILE --out PNG [--select ID]      (feature gui)
//! ```
//!
//! `--commands` is one JSON command per line (`-` reads stdin). `--schema`
//! is a data schema (`{"components": {"Name": default}}`); without it any
//! component is accepted. `--assets` resolves asset references and prefabs
//! (default: the scene's folder).
use quasar_editor::{DataSchema, EditCommand, EditSession, OpenSchema, hierarchy, inspect};
use quasar_scene::{DirAssets, Scene};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage:
  quasar-editor apply --commands FILE [--scene IN | --new NAME] [--out OUT] [--schema FILE] [--assets DIR]
  quasar-editor show --scene FILE
  quasar-editor inspect --scene FILE --node ID
  quasar-editor gui --scene FILE [--schema FILE] [--assets DIR] [--frames N]
  quasar-editor screenshot --scene FILE --out PNG [--select ID] [--schema FILE] [--assets DIR]";

#[derive(Default)]
struct Args {
    commands: Option<String>,
    scene: Option<PathBuf>,
    new: Option<String>,
    out: Option<PathBuf>,
    schema: Option<PathBuf>,
    assets: Option<PathBuf>,
    node: Option<String>,
    select: Option<String>,
    frames: Option<u64>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "--commands" => out.commands = Some(value()?),
            "--scene" => out.scene = Some(value()?.into()),
            "--new" => out.new = Some(value()?),
            "--out" => out.out = Some(value()?.into()),
            "--schema" => out.schema = Some(value()?.into()),
            "--assets" => out.assets = Some(value()?.into()),
            "--node" => out.node = Some(value()?),
            "--select" => out.select = Some(value()?),
            "--frames" => {
                out.frames = Some(value()?.parse().map_err(|_| "--frames needs a number")?)
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(out)
}

fn read(path: &std::path::Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn load_scene(path: &std::path::Path) -> Result<Scene, String> {
    Scene::from_text(&read(path)?).map_err(|e| format!("{}: {e}", path.display()))
}

fn session(args: &Args, scene: Scene) -> Result<EditSession, String> {
    let assets = assets_root(args);
    match &args.schema {
        Some(path) => EditSession::new(
            scene,
            DataSchema::from_json(&read(path)?)?,
            DirAssets(assets),
        ),
        None => EditSession::new(scene, OpenSchema, DirAssets(assets)),
    }
    .map_err(|e| e.to_string())
}

fn assets_root(args: &Args) -> PathBuf {
    args.assets
        .clone()
        .or_else(|| {
            args.scene
                .as_ref()
                .and_then(|s| s.parent().map(PathBuf::from))
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

fn run(argv: &[String]) -> Result<(), String> {
    let (command, rest) = argv.split_first().ok_or(USAGE)?;
    let args = parse(rest)?;
    match command.as_str() {
        "apply" => {
            let commands = match args.commands.as_deref().ok_or("--commands is required")? {
                "-" => std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?,
                path => read(std::path::Path::new(path))?,
            };
            let commands = EditCommand::parse_lines(&commands).map_err(|e| e.to_string())?;
            let scene = match (&args.scene, &args.new) {
                (Some(path), None) => load_scene(path)?,
                (None, Some(name)) => Scene::new(name),
                _ => return Err("give one of --scene or --new".into()),
            };
            let mut session = session(&args, scene)?;
            let applied = session
                .apply_all(commands)
                .map_err(|(n, e)| format!("command {}: {e}", n + 1))?;
            let out = args
                .out
                .or(args.scene)
                .ok_or("--out is required with --new")?;
            std::fs::write(&out, session.scene().to_text())
                .map_err(|e| format!("{}: {e}", out.display()))?;
            println!("applied {applied} commands, wrote {}", out.display());
        }
        "show" => {
            let scene = load_scene(&args.scene.ok_or("--scene is required")?)?;
            for row in hierarchy(&scene) {
                println!("{}", row.label());
            }
        }
        "inspect" => {
            let scene = load_scene(&args.scene.ok_or("--scene is required")?)?;
            let node = args.node.ok_or("--node is required")?;
            for c in inspect(&scene, &node).ok_or(format!("no node '{node}'"))? {
                println!("{}", c.name);
                for f in c.fields {
                    println!("  {} = {}", f.path, f.text());
                }
            }
        }
        #[cfg(feature = "gui")]
        "gui" | "screenshot" => {
            use quasar_editor::{AssetBrowser, EditorShell};
            let path = args.scene.clone().ok_or("--scene is required")?;
            let scene = if path.exists() {
                load_scene(&path)?
            } else {
                Scene::new(
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("scene")
                        .trim_end_matches(".scene"),
                )
            };
            let mut session = session(&args, scene)?;
            let mut shell = EditorShell::new(quasar_ui::Theme::modern());
            shell.set_assets(AssetBrowser::new(assets_root(&args)));
            shell.select(args.select.as_deref());
            if command == "gui" {
                quasar_editor::gui::run(shell, session, Some(path), args.frames)?;
            } else {
                let out = args.out.ok_or("--out is required")?;
                quasar_editor::gui::screenshot(&mut shell, &mut session, (1600, 960), &out)?;
                println!("wrote {}", out.display());
            }
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match run(&argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("quasar-editor: {e}");
            ExitCode::FAILURE
        }
    }
}
