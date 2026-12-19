//! The editor's command line, shared by the generic `quasar-editor` binary
//! and every project's own editor binary ([`crate::run`]).
//!
//! ```text
//! <editor> apply  --commands FILE [--scene IN | --new NAME] [--out OUT]
//!                 [--schema FILE] [--assets DIR]
//! <editor> show   --scene FILE
//! <editor> inspect --scene FILE --node ID
//! <editor> schema [--out FILE]
//! <editor> project
//! <editor> gui    [--scene FILE] [--schema FILE] [--assets DIR]   (feature gui)
//! <editor> screenshot [--scene FILE] --out PNG [--select ID]      (feature gui)
//! ```
//!
//! `--commands` is one JSON command per line (`-` reads stdin). Values are
//! checked against, in order: `--schema` (a data schema,
//! `{"components": {"Name": default}}`), the game's registered types (in a
//! project's editor), or nothing (any component is accepted). `--assets`
//! resolves asset references and prefabs; it defaults to the project's
//! asset root, then the scene's folder. In a project, `--scene` defaults to
//! the project's main scene and running with no subcommand opens the
//! window.
use crate::project::Project;
use crate::{DataSchema, EditCommand, EditSession, OpenSchema, hierarchy, inspect};
use quasar_reflect::TypeRegistry;
use quasar_scene::{DirAssets, Scene};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The usage text.
pub const USAGE: &str = "usage:
  apply --commands FILE [--scene IN | --new NAME] [--out OUT] [--schema FILE] [--assets DIR]
  show [--scene FILE]
  inspect [--scene FILE] --node ID
  schema [--out FILE]
  project
  gui [--scene FILE] [--schema FILE] [--assets DIR] [--frames N]
  screenshot [--scene FILE] --out PNG [--select ID] [--schema FILE] [--assets DIR]";

/// What the command line knows beyond its arguments.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// The game's registered types, in a project's editor.
    pub registry: Option<TypeRegistry>,
    /// The project (`quasar.toml`), when one was found.
    pub project: Option<Project>,
    /// The program name for messages.
    pub program: String,
}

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

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn load_scene(path: &Path) -> Result<Scene, String> {
    Scene::from_text(&read(path)?).map_err(|e| format!("{}: {e}", path.display()))
}

/// A scene file, or a new empty scene named after the file when it does
/// not exist yet.
pub fn load_or_new(path: &Path) -> Result<Scene, String> {
    if path.exists() {
        load_scene(path)
    } else {
        Ok(Scene::new(
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("scene")
                .trim_end_matches(".json")
                .trim_end_matches(".scene"),
        ))
    }
}

impl Context {
    fn scene_path(&self, args: &Args) -> Option<PathBuf> {
        args.scene
            .clone()
            .or_else(|| self.project.as_ref().map(Project::main_scene_path))
    }

    fn assets_root(&self, args: &Args, scene: Option<&Path>) -> PathBuf {
        args.assets
            .clone()
            .or_else(|| self.project.as_ref().map(Project::assets_path))
            .or_else(|| scene.and_then(|s| s.parent().map(PathBuf::from)))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn session(
        &self,
        args: &Args,
        scene: Scene,
        path: Option<&Path>,
    ) -> Result<EditSession, String> {
        let assets = DirAssets(self.assets_root(args, path));
        match (&args.schema, &self.registry) {
            (Some(file), _) => {
                EditSession::new(scene, DataSchema::from_json(&read(file)?)?, assets)
            }
            (None, Some(registry)) => EditSession::new(scene, registry.clone(), assets),
            (None, None) => EditSession::new(scene, OpenSchema, assets),
        }
        .map_err(|e| e.to_string())
    }

    /// The data schema of the game's registered components (their default
    /// values, or `null` for components without one), for tools that run
    /// without the game's Rust types.
    pub fn data_schema(&self) -> DataSchema {
        use crate::Schema;
        let mut out = DataSchema::default();
        if let Some(registry) = &self.registry {
            for name in registry.components() {
                let value = registry
                    .default_value(&name)
                    .unwrap_or(serde_json::Value::Null);
                out.components.insert(name, value);
            }
        }
        out
    }

    /// Runs one command line (without the program name).
    pub fn run(&self, argv: &[String]) -> Result<(), String> {
        // `cargo editor -- show` passes a separator through the alias.
        let argv = argv.strip_prefix(&["--".to_owned()]).unwrap_or(argv);
        let (command, rest) = match argv.split_first() {
            Some((c, rest)) if !c.starts_with("--") => (c.as_str(), rest),
            // No subcommand: open the window in a project, else usage.
            _ if self.project.is_some() && cfg!(feature = "gui") => ("gui", argv),
            _ => return Err(USAGE.into()),
        };
        let args = parse(rest)?;
        match command {
            "apply" => {
                let commands = match args.commands.as_deref().ok_or("--commands is required")? {
                    "-" => std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?,
                    path => read(Path::new(path))?,
                };
                let commands = EditCommand::parse_lines(&commands).map_err(|e| e.to_string())?;
                let (scene, path) = match (&args.scene, &args.new) {
                    (Some(path), None) => (load_scene(path)?, Some(path.clone())),
                    (None, Some(name)) => (Scene::new(name), None),
                    _ => return Err("give one of --scene or --new".into()),
                };
                let mut session = self.session(&args, scene, path.as_deref())?;
                let applied = session
                    .apply_all(commands)
                    .map_err(|(n, e)| format!("command {}: {e}", n + 1))?;
                let out = args
                    .out
                    .clone()
                    .or(path)
                    .ok_or("--out is required with --new")?;
                std::fs::write(&out, session.scene().to_text())
                    .map_err(|e| format!("{}: {e}", out.display()))?;
                println!("applied {applied} commands, wrote {}", out.display());
            }
            "show" => {
                let path = self.scene_path(&args).ok_or("--scene is required")?;
                for row in hierarchy(&load_scene(&path)?) {
                    println!("{}", row.label());
                }
            }
            "inspect" => {
                let path = self.scene_path(&args).ok_or("--scene is required")?;
                let scene = load_scene(&path)?;
                let node = args.node.clone().ok_or("--node is required")?;
                for c in inspect(&scene, &node).ok_or(format!("no node '{node}'"))? {
                    println!("{}", c.name);
                    for f in c.fields {
                        println!("  {} = {}", f.path, f.text());
                    }
                }
            }
            "schema" => {
                let text =
                    serde_json::to_string_pretty(&self.data_schema()).map_err(|e| e.to_string())?;
                match &args.out {
                    Some(out) => {
                        std::fs::write(out, text + "\n")
                            .map_err(|e| format!("{}: {e}", out.display()))?;
                        println!("wrote {}", out.display());
                    }
                    None => println!("{text}"),
                }
            }
            "project" => match &self.project {
                Some(p) => {
                    println!("name        {}", p.name);
                    println!("root        {}", p.root.display());
                    println!("main scene  {}", p.main_scene_path().display());
                    println!("assets      {}", p.assets_path().display());
                }
                None => return Err("no quasar.toml found in this folder or above".into()),
            },
            #[cfg(feature = "gui")]
            "gui" | "screenshot" => {
                use crate::{AssetBrowser, EditorShell};
                let path = self.scene_path(&args).ok_or("--scene is required")?;
                let scene = load_or_new(&path)?;
                let mut session = self.session(&args, scene, Some(&path))?;
                let mut shell = EditorShell::new(quasar_ui::Theme::modern());
                shell.set_assets(AssetBrowser::new(self.assets_root(&args, Some(&path))));
                shell.select(args.select.as_deref());
                if command == "gui" {
                    crate::gui::run(shell, session, Some(path), args.frames)?;
                } else {
                    let out = args.out.clone().ok_or("--out is required")?;
                    crate::gui::screenshot(&mut shell, &mut session, (1600, 960), &out)?;
                    println!("wrote {}", out.display());
                }
            }
            _ => return Err(USAGE.into()),
        }
        Ok(())
    }

    /// Runs the process's command line and reports errors on stderr.
    pub fn main(&self) -> ExitCode {
        let argv: Vec<String> = std::env::args().skip(1).collect();
        match self.run(&argv) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}: {e}", self.program);
                ExitCode::FAILURE
            }
        }
    }
}
