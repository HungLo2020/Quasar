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
//! <editor> actions
//! <editor> bench
//! <editor> mcp [--remote ADDR] [--scene FILE]
//! <editor> run SCRIPT [--scene FILE | --new NAME] [--out FILE]
//! <editor> serve [--scene FILE] [--remote ADDR] [--stdio]           (feature tools)
//! <editor> gui    [--scene FILE] [--schema FILE] [--assets DIR] [--remote ADDR] (feature gui)
//! <editor> screenshot [--scene FILE] --out PNG [--select ID]      (feature gui)
//! <editor> new PATH [--name NAME] [--kind 3d|2d] [--quasar-tag TAG | --quasar-branch B | --quasar-path DIR] [--no-git]
//! <editor> open PATH [ARGS...]
//! <editor> projects
//! <editor> launcher [--screenshot PNG] [--frames N]                 (feature gui)
//! ```
//!
//! `new` makes a game project from Quasar's template in an empty or new
//! folder (see [`crate::newproject`]). `open` builds a project's own
//! editor (showing Cargo's progress) and runs it there with `ARGS`
//! (none opens its window). `projects` prints the launcher's project list.
//! With no subcommand outside a project, the windowed editor opens the
//! project launcher ([`crate::launcher`]).
//!
//! `--commands` is one JSON command per line (`-` reads stdin). Values are
//! checked against, in order: `--schema` (a data schema,
//! `{"components": {"Name": default}}`), the game's registered types (in a
//! project's editor), or nothing (any component is accepted). `--assets`
//! resolves asset references and prefabs; it defaults to the project's
//! asset root, then the scene's folder. In a project, `--scene` defaults to
//! the project's main scene and running with no subcommand opens the
//! window.
//!
//! `run` performs an action script (one `{"action", "args"}` per line;
//! bare edit commands are accepted) on a headless editor, then saves the
//! scene to `--out` (or back to `--scene`) when it changed, and every
//! document and code file with unsaved changes. `serve` runs a
//! headless editor that agents drive through remote control (`editor.do`
//! and friends, see [`crate::remote`]) until a `quit` request; `--headless`
//! is accepted as its alias. `actions` prints every action with its
//! description and argument schema as JSON. `bench` prints the editor's
//! performance metrics as `key=value` lines (see [`crate::bench`]).
//! `mcp` serves the editor to AI agents over the Model Context Protocol
//! on stdin and stdout, headless or attached to an open editor's remote
//! control (`--remote`); see [`crate::mcp`].
use crate::project::Project;
use crate::{DataSchema, EditCommand, EditSession, OpenSchema, hierarchy, inspect};
use quasar_reflect::TypeRegistry;
use quasar_scene::{AssetFiles, Scene};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The usage text.
pub const USAGE: &str = "usage:
  apply --commands FILE [--scene IN | --new NAME] [--out OUT] [--schema FILE] [--assets DIR]
  show [--scene FILE]
  inspect [--scene FILE] --node ID
  schema [--out FILE]
  project
  actions
  bench
  mcp [--remote ADDR] [--scene FILE]
  run SCRIPT [--scene FILE | --new NAME] [--out FILE] [--schema FILE] [--assets DIR]
  serve [--scene FILE] [--remote ADDR] [--stdio]   (also: --headless)
  gui [--scene FILE] [--schema FILE] [--assets DIR] [--frames N] [--remote ADDR]
  screenshot [--scene FILE] --out PNG [--select ID] [--schema FILE] [--assets DIR]
  new PATH [--name NAME] [--kind 3d|2d] [--quasar-tag TAG | --quasar-branch BRANCH | --quasar-path DIR] [--no-git]
  open PATH [ARGS...]
  build [--out DIR]                                 (the finished game, in dist/)
  projects
  launcher [--screenshot PNG] [--frames N]";

/// Makes a play host for an editor (the game, for play mode).
pub type PlayFactory = std::sync::Arc<dyn Fn() -> Box<dyn crate::PlayHost> + Send + Sync>;

/// Sets up an editor after it is made (plugin actions, hooks).
pub type EditorSetup = std::sync::Arc<dyn Fn(&mut crate::Editor) + Send + Sync>;

/// What the command line knows beyond its arguments.
#[derive(Clone, Default)]
pub struct Context {
    /// The game's registered types, in a project's editor.
    pub registry: Option<TypeRegistry>,
    /// The project (`quasar.toml`), when one was found.
    pub project: Option<Project>,
    /// The program name for messages.
    pub program: String,
    /// Play mode for the game, in a project's editor.
    pub play: Option<PlayFactory>,
    /// Builds the game's app, for tools that need what the game adds (its
    /// kinds of voxel terrain).
    #[cfg(feature = "tools")]
    pub game: Option<crate::play::AppFactory>,
    /// Prepares the assets of the finished game with the game's own
    /// processors too. Without it there are only those of Quasar.
    #[cfg(feature = "cook")]
    pub cooker: Option<std::sync::Arc<quasar_cook::Cooker>>,
    /// Extra setup for every editor this context makes.
    pub setup: Option<EditorSetup>,
    /// Draws the game's content in the window's viewport (2D, on top).
    #[cfg(feature = "gui")]
    pub painter: Option<crate::gui::PainterFactory>,
    /// Draws the scene in the viewport with the game's own GPU renderer
    /// (set by [`crate::game_context`] when the game has a `RenderSetup`).
    #[cfg(feature = "gui")]
    pub renderer: Option<crate::scene_view::RendererFactory>,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("registry", &self.registry.as_ref().map(|r| r.len()))
            .field("project", &self.project)
            .field("program", &self.program)
            .field("play", &self.play.is_some())
            .finish()
    }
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
    remote: Option<String>,
    stdio: bool,
    script: Option<PathBuf>,
    restore: Option<PathBuf>,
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
            "--remote" => out.remote = Some(value()?),
            "--restore" => out.restore = Some(value()?.into()),
            "--stdio" => out.stdio = true,
            "--headless" => {}
            "--frames" => {
                out.frames = Some(value()?.parse().map_err(|_| "--frames needs a number")?)
            }
            other if !other.starts_with("--") && out.script.is_none() => {
                out.script = Some(other.into())
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(out)
}

fn parse_new(args: &[String]) -> Result<crate::newproject::NewProject, String> {
    use crate::newproject::{NewProject, QuasarSource, Starter};
    let mut path = None;
    let mut new = NewProject {
        path: PathBuf::new(),
        name: None,
        quasar: None,
        no_git: false,
        kind: Starter::default(),
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        let source = match flag.as_str() {
            "--name" => {
                new.name = Some(value()?);
                None
            }
            "--kind" => {
                new.kind = Starter::from_id(&value()?)?;
                None
            }
            "--quasar-tag" => Some(QuasarSource::Tag(value()?)),
            "--quasar-branch" => Some(QuasarSource::Branch(value()?)),
            "--quasar-path" => Some(QuasarSource::Path(
                std::path::absolute(value()?).map_err(|e| e.to_string())?,
            )),
            "--no-git" => {
                new.no_git = true;
                None
            }
            other if !other.starts_with("--") && path.is_none() => {
                path = Some(PathBuf::from(other));
                None
            }
            other => return Err(format!("unknown argument {other}")),
        };
        if let Some(source) = source {
            if new.quasar.is_some() {
                return Err("give only one of --quasar-tag, --quasar-branch, --quasar-path".into());
            }
            new.quasar = Some(source);
        }
    }
    new.path = path.ok_or("new needs a PATH")?;
    Ok(new)
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn load_scene(path: &Path) -> Result<Scene, String> {
    Scene::from_text(&read(path)?).map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether remote control can use `addr`, before anything is opened.
#[cfg(any(feature = "gui", feature = "tools"))]
fn can_listen(addr: &str) -> Result<(), String> {
    let tried = std::net::TcpListener::bind(addr);
    tried
        .map(drop)
        .map_err(|e| format!("--remote {addr}: {e}; choose another port"))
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

/// The process's standard output for answers alone: what the game or a
/// library prints from here on goes to the error output instead of between
/// them.
fn own_stdout() -> Result<impl std::io::Write, String> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        let own = std::io::stdout().as_fd().try_clone_to_owned();
        let own = std::fs::File::from(own.map_err(|e| e.to_string())?);
        rustix::stdio::dup2_stdout(std::io::stderr()).map_err(|e| e.to_string())?;
        Ok(own)
    }
    #[cfg(not(unix))]
    Ok(std::io::stdout())
}

/// Says where the unsaved changes are of a scene that does not open after a
/// reload, whose session is in `file`.
#[cfg(feature = "gui")]
fn kept(editor: &crate::Editor, scene: Option<&Path>, text: &str, file: &Path) -> String {
    use crate::recovery::SCENE;
    let key = scene.map(|p| p.display().to_string());
    let copy = editor.documents().copies().filter(|copies| {
        let copy = copies.read(SCENE, key.as_deref());
        copy.is_ok_and(|copy| copy == text.as_bytes())
    });
    match copy {
        Some(copies) => format!(
            "Your unsaved changes to it are kept in {} and offered when the scene opens again.",
            copies.file(SCENE, key.as_deref()).display()
        ),
        None => format!("Your unsaved changes to it are kept in {}.", file.display()),
    }
}

impl Context {
    fn warn(&self, problems: impl Iterator<Item = impl std::fmt::Display>) {
        for problem in problems {
            eprintln!("{}: warning: {problem}", self.program);
        }
    }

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
        let assets = AssetFiles::folder(self.assets_root(args, path));
        match (&args.schema, &self.registry) {
            (Some(file), _) => {
                EditSession::new(scene, DataSchema::from_json(&read(file)?)?, assets)
            }
            (None, Some(registry)) => EditSession::new(scene, registry.clone(), assets),
            (None, None) => EditSession::new(scene, OpenSchema, assets),
        }
        .map_err(|e| e.to_string())
    }

    fn shared_schema(&self, args: &Args) -> Result<crate::SharedSchema, String> {
        Ok(match (&args.schema, &self.registry) {
            (Some(file), _) => std::sync::Arc::new(DataSchema::from_json(&read(file)?)?),
            (None, Some(registry)) => std::sync::Arc::new(registry.clone()),
            (None, None) => std::sync::Arc::new(OpenSchema),
        })
    }

    /// A headless editor on `scene` (saved to `path`), with this context's
    /// schema, project, play mode and setup.
    pub fn editor(&self, scene: Scene, path: Option<PathBuf>) -> Result<crate::Editor, String> {
        self.editor_with(&Args::default(), scene, path)
    }

    fn editor_with(
        &self,
        args: &Args,
        scene: Scene,
        path: Option<PathBuf>,
    ) -> Result<crate::Editor, String> {
        let schema = self.shared_schema(args)?;
        #[cfg(feature = "content")]
        let (schema, kinds) = crate::tools::content::with_kinds(schema);
        let mut editor = crate::Editor::new(scene, schema, self.assets_root(args, path.as_deref()))
            .map_err(|e| match &path {
                Some(p) => format!("{}: {e}", p.display()),
                None => e,
            })?;
        editor.state_mut().scene_path = path;
        // As it is now, right after it was read.
        editor.scene_file();
        if let Some(p) = &self.project {
            editor.set_project_root(Some(p.root.clone()));
            editor.set_pictures(p.pictures);
        }
        if let Some(play) = &self.play {
            editor.set_play_host(Some(play()));
        }
        #[cfg(feature = "tools")]
        if let Some(p) = &self.project
            && let Some(command) = &p.play_command
        {
            editor.set_process_play_host(Some(Box::new(
                crate::play::ProcessPlay::new(command.clone(), p.root.clone())
                    .with_watch(p.play_watch.iter().map(|w| p.root.join(w)).collect()),
            )));
        }
        #[cfg(feature = "gui")]
        editor.set_screenshot_hook(Some(crate::gui::offscreen_hook(self.viewport())));
        #[cfg(feature = "tools")]
        if let Some(game) = &self.game {
            #[cfg(feature = "content")]
            editor.set_extension(kinds);
            editor.set_extension(crate::tools::GameApp(game.clone()));
        }
        #[cfg(feature = "cook")]
        if let Some(cooker) = &self.cooker {
            editor.set_extension(crate::tools::cooking::GameCooker(cooker.clone()));
        }
        crate::tools::install(&mut editor)?;
        crate::code::install(&mut editor)?;
        crate::reload::install(&mut editor)?;
        crate::unsaved::install(&mut editor)?;
        crate::project::install(&mut editor)?;
        crate::prefs::install(&mut editor)?;
        #[cfg(feature = "terminal")]
        crate::terminal::install(&mut editor)?;
        if let Some(setup) = &self.setup {
            setup(&mut editor);
        }
        // The recovery folder is final now: offer a copy a crashed editor
        // left for this scene.
        editor.check_scene_recovery();
        // After setup, so shortcuts can name the game's own actions.
        if let Some(p) = &self.project {
            if let Some(theme) = &p.theme {
                editor.act(crate::EditorAction::ThemeSet {
                    name: theme.clone(),
                })?;
            }
            for (chord, line) in &p.shortcuts {
                editor.act(crate::EditorAction::ShortcutSet {
                    chord: chord.clone(),
                    action: Some(line.clone()),
                })?;
            }
        }
        Ok(editor)
    }

    /// The data schema of the game's registered components (their default
    /// values, or `null` for components without one, the names their enum
    /// fields accept and the fields that may not be left out), for tools that run without the game's Rust
    /// types.
    pub fn data_schema(&self) -> DataSchema {
        use crate::Schema;
        let mut out = DataSchema::default();
        if let Some(registry) = &self.registry {
            for name in registry.components() {
                let value = registry
                    .default_value(&name)
                    .unwrap_or(serde_json::Value::Null);
                for (path, options) in crate::choices::all(registry, &name, &value) {
                    out.choices.insert(format!("{name}.{path}"), options);
                }
                let order = registry.field_order(&name, &value);
                if !order.is_empty() {
                    out.order.insert(name.clone(), order);
                }
                let required = crate::schema::required(registry, &name, &value);
                if !required.is_empty() {
                    out.required.insert(name.clone(), required);
                }
                out.components.insert(name, value);
            }
        }
        out
    }

    /// Runs one command line (without the program name).
    pub fn run(&self, argv: &[String]) -> Result<(), String> {
        // `cargo editor -- show` passes a separator through the alias.
        let argv = argv.strip_prefix(&["--".to_owned()]).unwrap_or(argv);
        if argv.first().is_some_and(|a| a == "help")
            || argv.iter().any(|a| a == "--help" || a == "-h")
        {
            println!("{USAGE}");
            return Ok(());
        }
        let (command, rest) = match argv.split_first() {
            _ if argv.iter().any(|a| a == "--headless") => ("serve", argv),
            Some((c, rest)) if !c.starts_with("--") => (c.as_str(), rest),
            // No subcommand: open the window in a project, the launcher
            // outside one, else usage.
            _ if self.project.is_some() && cfg!(feature = "gui") => ("gui", argv),
            _ if argv.is_empty() && cfg!(feature = "gui") => ("launcher", argv),
            _ => return Err(USAGE.into()),
        };
        if command == "new" {
            let made = crate::newproject::create(&parse_new(rest)?)?;
            println!(
                "made {} in {} ({} files{})",
                made.name,
                made.root.display(),
                made.files.len(),
                if made.git { ", git repository" } else { "" }
            );
            crate::newproject::remember(&made.root);
            println!("next: cd {} && cargo editor", made.root.display());
            return Ok(());
        }
        if command == "open" {
            let (root, args) = rest.split_first().ok_or("usage: open PATH [ARGS...]")?;
            let root = std::path::absolute(root).map_err(|e| e.to_string())?;
            if !crate::newproject::is_project(&root) {
                return Err(format!("{} is not a Quasar project", root.display()));
            }
            crate::newproject::remember(&root);
            let exe = crate::newproject::EditorBuild::start(&root)?.wait(|e| {
                if let crate::newproject::BuildEvent::Line(line) = e {
                    eprintln!("{line}");
                }
            })?;
            let status = std::process::Command::new(&exe)
                .args(args)
                .current_dir(&root)
                .status()
                .map_err(|e| format!("{}: {e}", exe.display()))?;
            return if status.success() {
                Ok(())
            } else {
                Err(format!("the editor exited with {status}"))
            };
        }
        if command == "projects" {
            let list = crate::newproject::RecentProjects::default_path()
                .map(|p| crate::newproject::RecentProjects::load(&p))
                .unwrap_or_default();
            for root in &list.projects {
                let state = if crate::newproject::is_project(root) {
                    ""
                } else {
                    "\t(missing)"
                };
                println!("{}{state}", root.display());
            }
            return Ok(());
        }
        #[cfg(feature = "gui")]
        if command == "launcher" {
            let mut options = crate::launcher::LauncherOptions::default();
            let mut shot = None;
            let mut it = rest.iter();
            while let Some(flag) = it.next() {
                match flag.as_str() {
                    "--screenshot" => {
                        shot = Some(PathBuf::from(it.next().ok_or("--screenshot needs a path")?))
                    }
                    "--frames" => {
                        options.quit_after = Some(
                            it.next()
                                .and_then(|n| n.parse().ok())
                                .ok_or("--frames needs a number")?,
                        )
                    }
                    other => return Err(format!("unknown argument {other}")),
                }
            }
            return match shot {
                Some(path) => crate::launcher::screenshot(&options, (1100, 700), &path),
                None => crate::launcher::run(options),
            };
        }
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
                self.warn(session.problems());
                let applied = session
                    .apply_all(commands)
                    .map_err(|(n, e)| format!("command {}: {e}", n + 1))?;
                let out = args
                    .out
                    .clone()
                    .or(path)
                    .ok_or("--out is required with --new")?;
                crate::docs::save(&out, session.scene().to_text().as_bytes())?;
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
                        crate::docs::save(out, (text + "\n").as_bytes())?;
                        println!("wrote {}", out.display());
                    }
                    None => println!("{text}"),
                }
            }
            "actions" => {
                let editor = self.editor_with(&args, Scene::new("actions"), None)?;
                let text =
                    serde_json::to_string_pretty(&editor.actions()).map_err(|e| e.to_string())?;
                println!("{text}");
            }
            "build" => {
                let project = self.project.as_ref().ok_or("not in a project")?;
                let out = args
                    .out
                    .clone()
                    .unwrap_or_else(|| project.root.join("dist"));
                eprintln!("building the finished game (cargo build --release)...");
                let editor = self.editor_with(&args, Scene::new("build"), None)?;
                let assets = editor.extension::<crate::code::build::MakeAssets>();
                let built = crate::code::build::build_game(project, &out, assets);
                let built = built.map_err(|e| {
                    let lines = e.problems.iter();
                    let lines =
                        lines.map(|p| format!("{}: {}", p.path.display(), p.diagnostic.message));
                    let all: Vec<_> = std::iter::once(e.message).chain(lines).collect();
                    all.join("\n")
                })?;
                println!("{}", built.summary());
            }
            "bench" => {
                let make = |scene: Scene| self.editor_with(&args, scene, None);
                for (key, value) in crate::bench::run(&make)? {
                    println!("{key}={value}");
                }
            }
            "mcp" => {
                let stdin = std::io::BufReader::new(std::io::stdin());
                let stdout = own_stdout()?;
                let served = match &args.remote {
                    Some(addr) => crate::mcp::Server::new(crate::mcp::Remote::connect(addr)?)
                        .serve(stdin, stdout),
                    None => {
                        let path = self.scene_path(&args);
                        let scene = match &path {
                            Some(p) => load_or_new(p)?,
                            None => Scene::new("untitled"),
                        };
                        let editor = self.editor_with(&args, scene, path)?;
                        self.warn(editor.session().problems());
                        crate::mcp::Server::new(crate::mcp::Local(editor)).serve(stdin, stdout)
                    }
                };
                served.map_err(|e| e.to_string())?;
            }
            "run" => {
                let script = args.script.clone().ok_or("run needs a SCRIPT")?;
                let text = match script.to_str() {
                    Some("-") => {
                        std::io::read_to_string(std::io::stdin()).map_err(|e| e.to_string())?
                    }
                    _ => read(&script)?,
                };
                let requests = crate::ActionRequest::parse_lines(&text)?;
                let (scene, path) = match (&args.new, self.scene_path(&args)) {
                    (Some(name), _) => (Scene::new(name), None),
                    (None, Some(path)) => (load_or_new(&path)?, Some(path)),
                    (None, None) => return Err("give --scene or --new".into()),
                };
                let mut editor = self.editor_with(&args, scene, path.clone())?;
                self.warn(editor.session().problems());
                let results = editor
                    .perform_all(requests)
                    .map_err(|(n, e)| format!("action {}: {e}", n + 1))?;
                for r in &results {
                    if !r.is_null() {
                        println!("{r}");
                    }
                }
                let mut wrote = Vec::new();
                if editor.session().is_dirty() {
                    let out = args.out.clone().or(editor.state().scene_path.clone());
                    let out = out.ok_or("the scene changed; give --out")?;
                    match &args.out {
                        Some(out) => {
                            crate::docs::save(out, editor.scene().to_text().as_bytes())?;
                            editor.session_mut().mark_saved();
                        }
                        None => {
                            editor.perform(crate::ActionRequest::new(
                                "scene.save",
                                serde_json::json!({}),
                            ))?;
                        }
                    }
                    wrote.push(out.display().to_string());
                }
                // Documents and code that the script changed but didn't save.
                let others = editor.save_everything()?;
                wrote.extend(others.iter().map(crate::unsaved::Unsaved::title));
                match wrote.is_empty() {
                    true => println!("performed {} actions", results.len()),
                    false => println!(
                        "performed {} actions, wrote {}",
                        results.len(),
                        wrote.join(", ")
                    ),
                }
            }
            #[cfg(feature = "tools")]
            "serve" => {
                let path = self.scene_path(&args);
                let scene = match &path {
                    Some(p) => load_or_new(p)?,
                    None => Scene::new("untitled"),
                };
                let editor = self.editor_with(&args, scene, path)?;
                self.warn(editor.session().problems());
                if args.remote.is_none() && !args.stdio {
                    return Err("serve needs --remote ADDR and/or --stdio".into());
                }
                if let Some(addr) = &args.remote {
                    can_listen(addr)?;
                    eprintln!("{}: serving remote control on {addr}", self.program);
                }
                let code = crate::serve::serve(editor, args.remote.clone(), args.stdio);
                if code != 0 {
                    return Err(format!("exit code {code}"));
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
                let window = command == "gui";
                if let Some(addr) = &args.remote {
                    can_listen(addr)?;
                }
                let prefs = crate::prefs::Preferences::default_path().filter(|_| window);
                // After a reload (`--restore`): the scene, unsaved edits
                // included, and the rest of the session. Otherwise where the
                // person left off, unless they ask for a scene.
                let session = match (&args.restore, &self.project) {
                    (Some(file), _) => Some(crate::session::Session::load(file)?),
                    (None, Some(p)) if window && args.scene.is_none() => prefs
                        .as_deref()
                        .and_then(|p| crate::prefs::Preferences::load(p).ok())
                        .is_none_or(|p| p.reopens())
                        .then(|| crate::session::last(&p.root))
                        .flatten(),
                    _ => None,
                };
                let unsaved = session.as_ref().and_then(|s| s.unsaved_scene.as_deref());
                let path = session.as_ref().and_then(|s| s.state.scene_path.clone());
                let path = match unsaved {
                    // One that had no file yet has none now either.
                    Some(_) => path,
                    None => Some(
                        path.or_else(|| self.scene_path(&args))
                            .ok_or("--scene is required")?,
                    ),
                };
                let scene = match (unsaved, &path) {
                    (Some(text), _) => Scene::from_text(text).map_err(|e| e.to_string()),
                    (None, Some(path)) => load_or_new(path),
                    (None, None) => Ok(Scene::new("untitled")),
                };
                let mut problems = Vec::new();
                let editor = scene.and_then(|s| self.editor_with(&args, s, path.clone()));
                let opened = editor.is_ok();
                let mut editor = match editor {
                    Ok(editor) => editor,
                    // The window opens all the same, to put it right: the
                    // broken file stays as it is.
                    Err(e) if window => {
                        eprintln!("{}: {e}", self.program);
                        problems.push(format!("The scene does not open. {e}"));
                        let editor = self.editor_with(&args, Scene::new("untitled"), None)?;
                        if let (Some(text), Some(file)) = (unsaved, &args.restore) {
                            problems.push(kept(&editor, path.as_deref(), text, file));
                        }
                        editor
                    }
                    Err(e) => return Err(e),
                };
                let missing: Vec<String> = editor.session().problems().collect();
                self.warn(missing.iter());
                if !missing.is_empty() {
                    let more = match missing.len() {
                        0..=3 => String::new(),
                        n => format!("; and {} more", n - 3),
                    };
                    let first = missing[..missing.len().min(3)].join("; ");
                    problems.push(format!(
                        "Files that this scene uses are gone: {first}{more}"
                    ));
                }
                if let Some(path) = &prefs {
                    for problem in crate::prefs::open(&mut editor, path) {
                        eprintln!("{}: preferences: {problem}", self.program);
                        problems.push(format!("Your preferences: {problem}"));
                    }
                }
                if let Some(session) = &session {
                    if unsaved.is_some() && opened {
                        editor.session_mut().mark_unsaved();
                        if let Some(file) = editor.scene_file() {
                            file.changes_of(session.scene_base.clone());
                        }
                    }
                    for problem in crate::session::restore(&mut editor, session) {
                        eprintln!("{}: reload: {problem}", self.program);
                    }
                    // Used once, and until then it may be the only copy.
                    if let Some(file) = args.restore.as_ref().filter(|_| opened) {
                        let _ = std::fs::remove_file(file);
                    }
                }
                if let (None, true, Some(project)) = (&session, window, &self.project) {
                    for f in crate::session::unsaved_code(&project.root) {
                        if let Err(e) = crate::session::restore_file(&mut editor, &f) {
                            problems.push(format!("Unsaved code is still in .quasar: {e}"));
                        }
                    }
                }
                if let Some(id) = &args.select {
                    editor.perform(crate::ActionRequest::new(
                        "select",
                        serde_json::json!({"ids": [id]}),
                    ))?;
                }
                if command == "gui" {
                    // All of the scene is in view to begin with, or what
                    // its 2D camera shows.
                    let flat = editor.state().camera.mode == crate::ViewMode::TwoD;
                    if session.is_none() && !flat && !editor.scene().nodes.is_empty() {
                        editor.perform(crate::ActionRequest::new(
                            "camera.focus",
                            serde_json::json!({}),
                        ))?;
                    }
                    let options = crate::gui::WindowOptions {
                        quit_after: args.frames,
                        listen: args.remote.clone(),
                        content: self.viewport(),
                        play: session.is_some_and(|s| s.play),
                        problems,
                    };
                    crate::gui::run(editor, options)?;
                } else {
                    let out = args.out.clone().ok_or("--out is required")?;
                    crate::gui::workbench_screenshot(&editor, (1600, 960), &out, &self.viewport())?;
                    println!("wrote {}", out.display());
                }
            }
            _ => return Err(USAGE.into()),
        }
        Ok(())
    }

    /// What the window's viewport draws besides the editor overlay.
    #[cfg(feature = "gui")]
    pub fn viewport(&self) -> crate::gui::ViewportContent {
        crate::gui::ViewportContent {
            renderer: self.renderer.clone(),
            painter: self.painter.clone(),
        }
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
