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
//! Feature `gui` adds the windowed editor (`quasar-editor gui`), which
//! draws the shell with `quasar-render-2d` beside a schematic top-down
//! viewport, and offscreen screenshots (`quasar-editor screenshot`).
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

pub mod assets;
pub mod command;
#[cfg(feature = "gui")]
pub mod gui;
pub mod inspect;
#[cfg(feature = "tools")]
pub mod remote;
pub mod schema;
pub mod shell;

pub use assets::{AssetBrowser, AssetEntry};
pub use command::{EditCommand, EditError, EditSession};
pub use inspect::{
    ComponentView, FieldKind, FieldView, HierarchyRow, display_value, hierarchy, inspect,
    parse_input,
};
pub use schema::{DataSchema, OpenSchema, Schema};
pub use shell::{EditorShell, ShellOutput, ShellPart, VIEWPORT_KIND};
