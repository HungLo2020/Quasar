//! Quasar's optional editor.
//!
//! Every scene change is an [`EditCommand`]: validated against a
//! [`Schema`] (the game's registered components) and the asset tree, and
//! undoable through an [`EditSession`]. Three front ends send the same
//! commands:
//!
//! * the **editor shell** ([`EditorShell`]): hierarchy, inspector, asset
//!   browser, toolbar and a viewport cell, built on `quasar-ui` and drawn by
//!   the host (headless in tests);
//! * the **command line** (`quasar-editor apply`): a command list, one JSON
//!   command per line, applied to a scene file;
//! * **remote control** (feature `tools`, `remote::EditorExt`): the
//!   `editor.*` queries and console commands for agents and scripts.
//!
//! Feature `gui` adds the windowed editor: the dockable
//! [`workbench::Workbench`] (scene tree, viewport with gizmos, inspector,
//! assets, console, history) where every gesture is one [`EditorAction`],
//! plus offscreen screenshots.
//!
//! A level built in the shell and the same command list replayed on the
//! command line produce byte-identical scene files.
//!
//! ```
//! use quasar_editor::{EditCommand, EditSession, OpenSchema};
//! use quasar_scene::{NoAssets, Scene};
//! use serde_json::json;
//!
//! let mut session = EditSession::new(Scene::new("level"), OpenSchema, NoAssets).unwrap();
//! session.apply(EditCommand::AddNode { id: "lamp".into(), parent: None, name: String::new() }).unwrap();
//! session.apply(EditCommand::SetField { address: "lamp:Light.range".into(), value: json!(8) }).unwrap();
//! assert_eq!(session.scene().get("lamp:Light.range"), Some(&json!(8)));
//! session.undo().unwrap();
//! assert_eq!(session.scene().get("lamp:Light.range"), None);
//! ```

pub mod about;
pub mod action;
#[cfg(feature = "gui")]
pub mod asset_pictures;
pub mod assets;
pub mod bench;
pub mod choices;
pub mod cli;
pub mod code;
pub mod code_panel;
pub mod command;
pub mod docs;
pub mod editor;
pub mod flat;
pub mod form;
#[cfg(feature = "gui")]
pub mod gui;
pub mod inspect;
pub mod keys;
pub mod kinds;
#[cfg(feature = "gui")]
pub mod launcher;
pub mod marks;
pub mod mcp;
#[cfg(feature = "gui")]
pub mod mono;
pub mod newproject;
pub mod outlines;
#[cfg(feature = "tools")]
pub mod play;
pub mod plugin;
pub mod prefs;
pub mod project;
pub mod recovery;
pub mod refs;
pub mod reload;
#[cfg(feature = "tools")]
pub mod remote;
#[cfg(feature = "gui")]
pub mod scene_view;
pub mod schema;
#[cfg(feature = "tools")]
pub mod serve;
pub mod session;
pub mod shapes;
pub mod shell;
pub mod state;
pub mod stats;
#[cfg(feature = "terminal")]
pub mod terminal;
pub mod tools;
pub mod ui_view;
pub mod unsaved;
pub mod view;
mod watched;
pub mod workbench;
pub mod xform;

pub use action::{ActionInfo, ActionRequest, EditorAction, SelectMode, catalog};
pub use assets::{AssetBrowser, AssetEntry, Placeable};
pub use command::{EditCommand, EditError, EditSession};
pub use docs::{Document, DocumentKind};
pub use editor::{Editor, LogEntry, PlayHost, PlayStates, SharedSchema, StateChange};
pub use inspect::{
    ComponentView, FieldKind, FieldView, HierarchyRow, display_value, hierarchy, inspect,
    parse_input,
};
pub use plugin::{EditorPlugin, Panel, PanelItem, ToolInput, ViewportTool};
pub use project::Project;
pub use schema::{DataSchema, OpenSchema, Schema};
pub use shell::{EditorShell, ShellOutput, ShellPart, VIEWPORT_KIND};
pub use state::{
    CameraState, EditorState, GizmoMode, GizmoSpace, GizmoState, PlayMode, PlayState, PlayView,
    ViewMode, ViewSide,
};

/// The entry point of a project's editor binary: the editor for `game`.
///
/// A project's `editor/src/main.rs` is
///
/// ```no_run
/// # #[derive(Clone)] struct MyGame;
/// # impl quasar_runtime::Plugin for MyGame { fn build(&self, _: &mut quasar_runtime::App) {} }
/// fn main() -> std::process::ExitCode {
///     quasar_editor::run(MyGame)
/// }
/// ```
///
/// `game` is built into an app that never runs, to read the types it
/// registers with `quasar-reflect`; scene values are then checked against
/// those Rust types. The project is found from `quasar.toml` in the working
/// directory or above (or `QUASAR_PROJECT`). See [`cli`] for the command
/// line; with no arguments the window opens on the project's main scene.
#[cfg(feature = "tools")]
pub fn run(game: impl quasar_runtime::Plugin + Clone) -> std::process::ExitCode {
    let context = match game_context(game) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("editor: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    context.main()
}

/// The command-line context for `game`: its registered types and the
/// project found from the working directory.
#[cfg(feature = "tools")]
pub fn game_context(game: impl quasar_runtime::Plugin + Clone) -> Result<cli::Context, String> {
    let mut app = quasar_runtime::App::new();
    app.add_plugins(game.clone());
    let registry = app
        .world_mut()
        .remove_resource::<quasar_reflect::TypeRegistry>()
        .unwrap_or_default();
    let project = Project::discover().transpose()?;
    let program = project
        .as_ref()
        .map(|p| format!("{} editor", p.name))
        .unwrap_or_else(|| "editor".into());
    let assets = project
        .as_ref()
        .map(Project::assets_path)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let make: play::AppFactory = std::sync::Arc::new(move || {
        let mut app = quasar_runtime::App::new();
        app.add_plugins(game.clone());
        app
    });
    // Play mode hands the viewport what the running game draws.
    #[cfg(feature = "gui")]
    let frame = play::PlayFrame::default();
    #[cfg(feature = "gui")]
    let renderer = scene_view::GameViewport::available(&make).then(|| {
        scene_view::GameViewport::factory(make.clone(), assets.clone(), Some(frame.clone()))
    });
    let app = make.clone();
    let play: cli::PlayFactory = std::sync::Arc::new(move || {
        let play = play::GamePlay::new(make.clone(), assets.clone());
        #[cfg(feature = "gui")]
        let play = play.with_frame(frame.clone());
        Box::new(play) as Box<dyn PlayHost>
    });
    Ok(cli::Context {
        registry: Some(registry),
        project,
        program,
        play: Some(play),
        game: Some(app),
        #[cfg(feature = "gui")]
        renderer,
        ..Default::default()
    })
}
