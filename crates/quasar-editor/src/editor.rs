//! The editor without a window: the scene session, the editor state and
//! every action. The window, the command line, action scripts and remote
//! control all drive an [`Editor`] through [`Editor::perform`].
mod nodes;
pub(crate) mod prefabs;

use crate::Placeable;
use crate::action::{ActionInfo, ActionRequest, EditorAction, SelectMode, catalog};
use crate::command::{EditCommand, EditSession};
use crate::docs::{Document, DocumentKind, Documents, Step};
use crate::plugin::{EditorPlugin, InspectorBuild, Panel, PanelItem, Plugins, ViewportTool};
use crate::recovery::{RecoveryInfo, SCENE, Slot};
use crate::refs;
use crate::schema::Schema;
use crate::state::{EditorState, PlayMode, PlayView, ViewMode};
use crate::watched::{Found, Watched, in_conflict};
use crate::xform::{self, TRANSFORM, Xform};
use quasar_input::InputCommand;
use quasar_scene::{AssetFiles, Scene};
use quasar_ui::dock::DockSide;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A schema shared by every scene the editor opens.
pub type SharedSchema = Arc<dyn Schema + Send + Sync>;

/// A plugin action's handler.
pub type ActionHandler = Arc<dyn Fn(&mut Editor, &Value) -> Result<Value, String> + Send + Sync>;

/// Writes a PNG of the editor (window or offscreen) for `screenshot`.
pub type ScreenshotHook = Box<dyn FnMut(&Editor, &Path, (u32, u32)) -> Result<(), String> + Send>;

/// Runs the game for play mode (see `crate::play`).
pub trait PlayHost: Send {
    /// Builds a play world from `scene` and starts it.
    fn start(&mut self, scene: &Scene) -> Result<(), String>;
    /// Freezes or unfreezes the play world's clock.
    fn set_paused(&mut self, paused: bool) -> Result<(), String>;
    /// Whether the game is still being built or started (play already
    /// counts as on, and `advance` finishes the start).
    fn starting(&self) -> bool {
        false
    }
    /// Runs `ticks` ticks now (paused play).
    fn step(&mut self, ticks: u64) -> Result<(), String>;
    /// Advances real time by `seconds` (called by the window or the
    /// headless loop every frame while playing). An error means the game
    /// ended (it quit, or crashed) and why; the editor then stops play.
    fn advance(&mut self, seconds: f64) -> Result<(), String>;
    /// Ticks the play world has run.
    fn tick(&self) -> u64;
    /// The play world written back as a scene (for `stop` with `keep`).
    fn capture(&mut self) -> Result<Scene, String>;
    /// Drops the play world.
    fn stop(&mut self);
    /// Live component values of a scene node in the play world.
    fn inspect(&mut self, id: &str) -> Option<BTreeMap<String, Value>>;
    /// Asks the running game something, as a remote query of that name does
    /// (`quasar-tools`).
    fn query(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        let _ = args;
        Err(format!("this game does not answer '{name}'"))
    }
    /// The states of the running game, by kind.
    fn states(&mut self) -> Vec<PlayStates> {
        Vec::new()
    }
    /// Changes a state of the running game, by name.
    fn change_state(&mut self, name: &str, how: StateChange) -> Result<(), String> {
        let _ = how;
        Err(format!("this game has no state '{name}'"))
    }
    /// The name of the level to show in the running game's frames instead of
    /// that of its camera; an empty one is the main level.
    fn show_level(&mut self, level: Option<&str>) {
        let _ = level;
    }
    /// Player input for the game's next frame.
    fn input(&mut self, commands: &[InputCommand]) -> Result<(), String> {
        let _ = commands;
        Err("this game takes no input from the editor".into())
    }
    /// The viewport the game is shown in: its size in pixels, the scale
    /// of the interface around it, and whether the person plays in it.
    fn set_view(&mut self, size: (u32, u32), scale: f64, focused: bool) {
        let _ = (size, scale, focused);
    }
    /// The game asked for the mouse (hidden and locked, for mouse look).
    fn wants_mouse(&self) -> bool {
        false
    }
    /// The viewport can show the game's own frames
    /// ([`crate::PlayView::Game`]).
    fn draws(&self) -> bool {
        false
    }
    /// Whether the editor has a window: without one, a game played as its
    /// own process opens none either.
    fn set_windowed(&mut self, windowed: bool) {
        let _ = windowed;
    }
}

/// One kind of state of a running game.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayStates {
    /// The name of its type, such as `Screen`.
    pub kind: String,
    /// The states the game is in, the lowest first.
    pub now: Vec<String>,
    /// All it could be in.
    pub all: Vec<String>,
}

/// How [`PlayHost::change_state`] changes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateChange {
    /// It is the only one from now on.
    Set,
    /// It comes on top of the others.
    Push,
    /// It ends, with all on top of it.
    Leave,
}

/// One performed action, as recorded in the history log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub seq: u64,
    pub action: String,
    #[serde(default)]
    pub args: Value,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// See the module docs.
pub struct Editor {
    session: EditSession,
    state: EditorState,
    schema: SharedSchema,
    assets_root: PathBuf,
    assets: AssetFiles,
    project_root: Option<PathBuf>,
    pictures: crate::project::Pictures,
    log: Vec<LogEntry>,
    log_file: Option<PathBuf>,
    plugin_actions: BTreeMap<String, (ActionInfo, ActionHandler)>,
    play: Option<Box<dyn PlayHost>>,
    screenshot: Option<ScreenshotHook>,
    revision: u64,
    live: Option<Scene>,
    /// Bumped when the shown scene is replaced (opened, or captured from
    /// the running game); see [`Editor::scene_key`].
    scene_epoch: u64,
    /// The scenes that prefabs were opened from, the last one last.
    before: Vec<prefabs::Before>,
    process_play: Option<Box<dyn PlayHost>>,
    /// Why the last play ended by itself, if it did.
    play_error: Option<String>,
    play_starting: bool,
    /// See [`Editor::animated`].
    animated: BTreeMap<String, std::time::Instant>,
    /// See [`Editor::try_out`].
    trying: bool,
    play_states: Vec<PlayStates>,
    /// Block worlds with unsaved changes, as the running game has them.
    #[cfg(any(feature = "voxel", feature = "terrain"))]
    play_copies: Option<crate::tools::play::PlayCopies>,
    windowed: bool,
    docs: Documents,
    plugins: Plugins,
    stats: crate::stats::EditorStats,
    shapes: crate::shapes::Shapes,
    /// What `node.copy` copied.
    copied: Vec<quasar_scene::Node>,
    /// State kept by built-in subsystems and plugins, one value per type
    /// (the code editor's open files, terminals).
    extensions: BTreeMap<std::any::TypeId, Box<dyn std::any::Any + Send>>,
    /// The file at `state.scene_path`; see [`Editor::scene_file`].
    scene_file: Option<Watched>,
    scene_copy: Slot,
}

impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Editor")
            .field("session", &self.session)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl Editor {
    /// An editor on `scene`, checking values against `schema` and asset
    /// references under `assets_root`.
    pub fn new(
        scene: Scene,
        schema: SharedSchema,
        assets_root: impl Into<PathBuf>,
    ) -> Result<Self, String> {
        let assets_root = assets_root.into();
        let assets = AssetFiles::folder(&assets_root);
        let session =
            EditSession::new(scene, schema.clone(), assets.clone()).map_err(|e| e.to_string())?;
        let recovery = assets_root.join(".quasar-recovery");
        let mut state = EditorState::default();
        crate::flat::look_at(session.scene(), &mut state.camera);
        Ok(Self {
            session,
            state,
            schema,
            assets_root,
            assets,
            project_root: None,
            pictures: Default::default(),
            log: Vec::new(),
            log_file: None,
            plugin_actions: BTreeMap::new(),
            play: None,
            screenshot: None,
            revision: 0,
            live: None,
            before: Vec::new(),
            scene_epoch: 0,
            process_play: None,
            play_error: None,
            play_starting: false,
            animated: BTreeMap::new(),
            trying: false,
            play_states: Vec::new(),
            #[cfg(any(feature = "voxel", feature = "terrain"))]
            play_copies: None,
            windowed: false,
            docs: {
                let mut docs = Documents::default();
                docs.set_recovery_dir(Some(recovery));
                docs
            },
            plugins: Plugins::default(),
            stats: Default::default(),
            shapes: Default::default(),
            copied: Vec::new(),
            extensions: BTreeMap::new(),
            scene_file: None,
            scene_copy: Slot::default(),
        })
    }

    /// Relative scene paths resolve against `root` (the project folder).
    /// Recovery copies of unsaved documents go to `.quasar/recovery` in
    /// it (without a project, to `.quasar-recovery` in the asset root).
    pub fn set_project_root(&mut self, root: Option<PathBuf>) {
        self.docs.set_recovery_dir(Some(match &root {
            Some(r) => r.join(".quasar").join("recovery"),
            None => self.assets_root.join(".quasar-recovery"),
        }));
        self.project_root = root;
    }

    /// How big and how sharp pictures are when they are added to a scene.
    pub fn pictures(&self) -> crate::project::Pictures {
        self.pictures
    }

    /// Sets [`pictures`](Self::pictures); a project's come from its
    /// `quasar.toml`. With pixels to a unit the game is a flat one, so a
    /// scene that has no camera yet shows in the 2D view.
    pub fn set_pictures(&mut self, pictures: crate::project::Pictures) {
        self.pictures = pictures;
        let camera = |n: &quasar_scene::Node| n.components.contains_key("Camera");
        if pictures.pixels_per_unit.is_some() && !self.scene().nodes.iter().any(camera) {
            self.state.camera.mode = ViewMode::TwoD;
        }
    }

    /// The first `Sprite.layer` in front of the scene's tile maps, so that a
    /// new sprite isn't hidden behind the ground.
    pub(crate) fn front_layer(&self) -> i64 {
        let maps = self.scene().nodes.iter().filter_map(|node| {
            let map = node.components.get("TileMap")?;
            let file = map["map"].as_str().filter(|file| !file.is_empty())?;
            let layers = crate::assets::map_layers(&self.assets_root.join(file))?;
            Some(map["layer"].as_i64().unwrap_or(0) + layers as i64)
        });
        maps.fold(0, i64::max)
    }

    /// The edits that show the picture or sprite sheet `image` on the
    /// `Sprite` of node `id`. One that was a plain rectangle so far gets the
    /// size of the picture and its own colors.
    pub fn show_picture(&self, id: &str, image: &str) -> Vec<EditCommand> {
        let mut fields = vec![("image", json!(image))];
        let old = self
            .scene()
            .node(id)
            .and_then(|n| n.components.get("Sprite"));
        let plain = old.is_some_and(|s| s["image"].as_str().is_none_or(str::is_empty));
        let size = crate::assets::shown_size(&self.assets_root.join(image));
        if let (true, Some((w, h))) = (plain, size) {
            fields.push(("size", json!(self.pictures.size(w, h))));
            fields.push(("tint", json!([1.0, 1.0, 1.0, 1.0])));
            if self.pictures.pixel_art {
                fields.push(("smooth", json!(false)));
            }
        }
        let set = |(field, value)| EditCommand::SetField {
            address: format!("{id}:Sprite.{field}"),
            value,
        };
        fields.into_iter().map(set).collect()
    }

    /// Sets where recovery copies go (`None` turns autosave off).
    pub fn set_recovery_dir(&mut self, dir: Option<PathBuf>) {
        self.docs.set_recovery_dir(dir);
    }

    /// Checks the files of the scene and of open documents for changes made
    /// outside the editor (see [`crate::docs`]); returns what changed.
    pub fn check_documents(&mut self) -> Vec<crate::docs::DiskChange> {
        let mut changes = self.docs.check_disk();
        changes.extend(self.check_scene());
        if !changes.is_empty() {
            self.revision += 1;
        }
        changes
    }

    /// Writes recovery copies of unsaved documents; returns their paths.
    pub fn autosave_documents(&mut self) -> Result<Vec<String>, String> {
        self.docs.autosave()
    }

    /// Whether the scene or a document has unsaved changes.
    pub fn has_unsaved(&self) -> bool {
        self.session.is_dirty() || self.docs.any_dirty()
    }

    /// Writes recovery copies of the scene and documents with unsaved
    /// changes (see [`crate::recovery`]); returns what was written (`scene`
    /// for the scene, documents by path).
    pub fn autosave(&mut self) -> Result<Vec<String>, String> {
        self.docs.end_trial();
        let mut written = Vec::new();
        if self.autosave_scene()? {
            written.push("scene".to_owned());
        }
        written.extend(self.docs.autosave()?);
        Ok(written)
    }

    /// The name the scene's recovery copy is kept under.
    fn scene_key_path(&self) -> Option<String> {
        let path = self.state.scene_path.as_ref();
        path.map(|p| p.display().to_string())
    }

    /// For an editor without a window that ends: keeps what is not saved for
    /// the next start, code files too. Returns what was kept.
    pub fn keep_unsaved(&mut self) -> Result<Vec<String>, String> {
        self.autosave()?;
        crate::session::keep_code(self)?;
        Ok(self
            .unsaved()
            .iter()
            .map(crate::unsaved::Unsaved::title)
            .collect())
    }

    /// Writes a recovery copy of the scene if it changed since the last
    /// one. Never while an earlier editor's copy waits to be recovered or
    /// discarded (it would be lost).
    pub fn autosave_scene(&mut self) -> Result<bool, String> {
        // A value that is only being dragged is not kept.
        let _ = self.session.try_out(None);
        let base = self.scene_file().and_then(|f| f.base().cloned());
        let path = self.scene_key_path();
        let Some(store) = self.docs.copies().filter(|_| self.session.is_dirty()) else {
            return Ok(false);
        };
        let scene = self.session.scene();
        self.scene_copy.write(store, self.session.revision(), || {
            let info = RecoveryInfo {
                nodes: scene.nodes.len(),
                ..RecoveryInfo::new(path, SCENE, base)
            };
            Ok((info, scene.to_text().into_bytes()))
        })
    }

    /// The recovery copy an editor that stopped without saving left for
    /// this scene, until it is recovered or discarded (`scene.recover`).
    pub fn scene_recovery(&self) -> Option<&RecoveryInfo> {
        self.scene_copy.waiting.as_ref()
    }

    /// Looks for a recovery copy of the open scene (the editor does when a
    /// scene opens; call it after changing the recovery folder). One that is
    /// the same as the open scene is not offered.
    pub fn check_scene_recovery(&mut self) {
        let path = self.scene_key_path();
        let waiting = self.docs.copies().and_then(|store| {
            let found = store.find(SCENE, path.as_deref())?;
            let copy = store.read(SCENE, path.as_deref()).ok()?;
            (copy != self.session.scene().to_text().as_bytes()).then_some(found)
        });
        self.scene_copy = Slot::new(waiting);
    }

    /// Deletes this editor's recovery copy of the scene (the scene was
    /// saved, or closed on purpose). A copy an earlier editor left and
    /// nobody has looked at yet stays.
    pub fn drop_scene_copy(&mut self) {
        let path = self.scene_key_path();
        self.scene_copy
            .remove(self.docs.copies(), SCENE, path.as_deref());
    }

    /// Deletes the recovery copies of the scene and of every changed
    /// document: the person chose to drop those changes.
    pub fn drop_recovery_copies(&mut self) {
        self.drop_scene_copy();
        self.docs.drop_copies();
    }

    fn recover_scene(&mut self, discard: bool) -> Result<Value, String> {
        let Some(info) = self.scene_copy.waiting.clone() else {
            return Err("there is no recovery copy of this scene".into());
        };
        if discard {
            self.scene_copy.waiting = None;
            self.drop_scene_copy();
            return self.bump();
        }
        let store = self.docs.copies().ok_or("recovery copies are turned off")?;
        let bytes = store.read(SCENE, info.path.as_deref())?;
        let session = self
            .read_scene(&bytes)
            .map_err(|e| format!("recovery copy: {e}"))?;
        self.replace_session(session);
        self.session.mark_unsaved();
        self.before.clear();
        self.state.selection.clear();
        self.scene_copy.waiting = None;
        // The file may have changed after these changes were made to it.
        if let Some(file) = self.scene_file() {
            file.changes_of(info.base);
        }
        self.bump()?;
        Ok(json!({"nodes": info.nodes, "written": info.written}))
    }

    /// The scene's file as the editor last read or wrote it. A host can set
    /// `scene_path` itself, so the file is looked at when that is another one.
    pub(crate) fn scene_file(&mut self) -> Option<&mut Watched> {
        let path = self.state.scene_path.as_deref();
        if self.scene_file.as_ref().map(Watched::path) != path {
            self.scene_file = path.and_then(|p| Watched::new(p).ok());
        }
        self.scene_file.as_mut()
    }

    /// Whether another program changed the scene's file under unsaved
    /// changes: `scene.save` refuses until one of the two is chosen.
    pub fn scene_conflict(&self) -> bool {
        self.scene_file.as_ref().is_some_and(Watched::conflict)
    }

    fn read_scene(&self, bytes: &[u8]) -> Result<EditSession, String> {
        let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
        let scene = Scene::from_text(text).map_err(|e| e.to_string())?;
        EditSession::new(scene, self.schema.clone(), self.assets.clone()).map_err(|e| e.to_string())
    }

    /// Notices a scene file that another program changed. With nothing
    /// unsaved the scene is read again.
    fn check_scene(&mut self) -> Option<crate::docs::DiskChange> {
        use crate::docs::DiskChange;
        if self.state.play.mode != PlayMode::Stopped || self.session.is_trying() {
            return None;
        }
        let unsaved = self.session.is_dirty();
        let file = self.scene_file()?;
        let found = file.poll(unsaved)?;
        let path = file.path().to_owned();
        let name = self.scene_name(&path);
        match found {
            Found::Conflict => Some(DiskChange::Conflict(name)),
            Found::Missing => Some(DiskChange::Missing(name)),
            Found::Newer => {
                // One that is still being written is read next time.
                let bytes = std::fs::read(&path).ok()?;
                let session = self.read_scene(&bytes).ok()?;
                self.replace_session(session);
                self.scene_file()?.read(&bytes);
                let count = self.scene().nodes.len();
                self.state
                    .retain_nodes(&xform::Finder::new(self.session.scene(), count));
                Some(DiskChange::Reloaded(name))
            }
        }
    }

    /// Appends every performed action to `path` (JSON lines), so what a
    /// person did can be read and replayed by an agent.
    pub fn set_log_file(&mut self, path: Option<PathBuf>) {
        if let Some(p) = &path
            && let Some(dir) = p.parent()
        {
            let _ = std::fs::create_dir_all(dir);
        }
        self.log_file = path;
    }

    /// Gives the editor a way to run the game (play mode).
    pub fn set_play_host(&mut self, host: Option<Box<dyn PlayHost>>) {
        self.play = host;
    }

    /// Gives the editor a way to take screenshots.
    pub fn set_screenshot_hook(&mut self, hook: Option<ScreenshotHook>) {
        self.screenshot = hook;
    }

    /// Adds a plugin action. Its name must not be a built-in's.
    pub fn register_action(
        &mut self,
        info: ActionInfo,
        handler: impl Fn(&mut Editor, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Result<(), String> {
        if catalog().iter().any(|a| a.name == info.name) {
            return Err(format!("'{}' is a built-in action", info.name));
        }
        self.plugin_actions
            .insert(info.name.clone(), (info, Arc::new(handler)));
        Ok(())
    }

    /// The extension value of type `T`, if one was set.
    pub fn extension<T: std::any::Any + Send>(&self) -> Option<&T> {
        self.extensions
            .get(&std::any::TypeId::of::<T>())
            .and_then(|b| b.downcast_ref())
    }

    /// The extension value of type `T`, if one was set.
    pub fn extension_mut<T: std::any::Any + Send>(&mut self) -> Option<&mut T> {
        self.extensions
            .get_mut(&std::any::TypeId::of::<T>())
            .and_then(|b| b.downcast_mut())
    }

    /// Sets the extension value of type `T` (replacing an earlier one).
    pub fn set_extension<T: std::any::Any + Send>(&mut self, value: T) {
        self.extensions
            .insert(std::any::TypeId::of::<T>(), Box::new(value));
    }

    /// Adds a plugin: its actions, documents, panels, tools and inspectors.
    pub fn add_plugin(&mut self, plugin: impl EditorPlugin) -> Result<(), String> {
        let name = plugin.name().to_owned();
        if self.plugins.names.contains(&name) {
            return Err(format!("plugin '{name}' is already added"));
        }
        plugin.build(self)?;
        self.plugins.names.push(name);
        Ok(())
    }

    /// What the editor measured about itself (see [`crate::stats`]).
    pub fn stats(&self) -> &crate::stats::EditorStats {
        &self.stats
    }

    /// For the window: frame times and redraws.
    pub fn stats_mut(&mut self) -> &mut crate::stats::EditorStats {
        &mut self.stats
    }

    /// Lets the Memory panel show heap use (binaries that install
    /// `quasar_memory::CountingAllocator` pass its stats).
    pub fn set_memory_probe(&mut self, probe: Option<crate::stats::MemoryProbe>) {
        self.stats.memory = probe;
    }

    /// Everything plugins added (for the window).
    pub fn plugins(&self) -> &Plugins {
        &self.plugins
    }

    /// Adds a dock panel (see [`Panel`]).
    pub fn add_panel(&mut self, panel: Panel) {
        self.plugins.panels.retain(|p| p.title != panel.title);
        self.plugins.panels.push(panel);
    }

    /// Adds a viewport tool (see [`ViewportTool`]).
    pub fn add_tool(&mut self, tool: ViewportTool) {
        self.plugins.tools.retain(|t| t.id != tool.id);
        self.plugins.tools.push(tool);
    }

    /// Adds inspector rows under every `component`.
    pub fn add_inspector(
        &mut self,
        component: impl Into<String>,
        build: impl Fn(&Editor, &str, &Value) -> Vec<PanelItem> + Send + Sync + 'static,
    ) {
        let build: InspectorBuild = Arc::new(build);
        self.plugins.inspectors.push((component.into(), build));
    }

    /// Lets `doc.*` actions open files of `kind`.
    pub fn register_document(&mut self, kind: DocumentKind) -> Result<(), String> {
        self.docs.register(kind)
    }

    /// Open plugin documents.
    pub fn documents(&self) -> &crate::docs::Documents {
        &self.docs
    }

    /// The active document (`doc.open`), if it is open.
    pub fn active_document(&self) -> Option<(&str, &dyn Document)> {
        let path = self.state.document.as_deref()?;
        Some((path, self.docs.get(path)?))
    }

    /// The active document as `T`, if it is one.
    pub fn active_as<T: Document>(&self) -> Option<(&str, &T)> {
        let (path, doc) = self.active_document()?;
        Some((path, doc.as_any().downcast_ref()?))
    }

    /// A plugin tool's settings (`tool.set`), or null.
    pub fn tool_settings(&self, tool: &str) -> &Value {
        static NULL: Value = Value::Null;
        self.state.tools.get(tool).unwrap_or(&NULL)
    }

    /// Merges `settings` (an object; a null value removes its key) into a
    /// tool's settings, as `tool.set` does. Plugin actions that change
    /// their tool's settings call this.
    pub fn set_tool_settings(&mut self, tool: &str, settings: Value) -> Result<Value, String> {
        let Value::Object(new) = settings else {
            return Err("settings must be an object".into());
        };
        let entry = self
            .state
            .tools
            .entry(tool.to_owned())
            .or_insert_with(|| Value::Object(Default::default()));
        if !entry.is_object() {
            *entry = Value::Object(Default::default());
        }
        let map = entry.as_object_mut().expect("made an object");
        for (k, v) in new {
            if v.is_null() {
                map.remove(&k);
            } else {
                map.insert(k, v);
            }
        }
        self.bump()
    }

    /// Opens `path` (under the asset root) if needed and applies one
    /// document operation as an undoable step. Plugin actions call this.
    pub fn edit_document(&mut self, path: Option<&str>, op: &Value) -> Result<Value, String> {
        let path = match path {
            Some(p) => p.to_owned(),
            None => self
                .state
                .document
                .clone()
                .ok_or("no active document; doc.open one first")?,
        };
        let path = self.docs.open(&self.assets_root, &path, None)?;
        if self.trying {
            self.docs.try_out(&path, op)?;
            return Ok(json!({"path": path}));
        }
        self.docs.reconcile(self.session.undo_len());
        let Some((undo, states)) = self.docs.apply(&path, op)? else {
            return Ok(json!({"path": path}));
        };
        self.docs.undo.push(Step::Doc {
            path: path.clone(),
            op: op.clone(),
            undo,
            states,
        });
        self.docs.redo.clear();
        self.session.clear_redo();
        self.revision += 1;
        Ok(json!({"path": path}))
    }

    /// The nodes whose model moves in the viewport while the scene is edited,
    /// and since when.
    pub fn animated(&self) -> &BTreeMap<String, std::time::Instant> {
        &self.animated
    }

    /// Lets the model of `node` move in the viewport, from the start of its
    /// clip, or rest again.
    pub fn animate(&mut self, node: &str, play: bool) {
        if play {
            (self.animated).insert(node.to_owned(), std::time::Instant::now());
        } else {
            self.animated.remove(node);
        }
        self.revision += 1;
    }

    /// Shows what `request` would change in a document, for as long as a
    /// field is dragged; only for actions with [`ActionInfo::trial`]. Trying
    /// another, `None`, or performing any action takes it back.
    pub fn try_out(&mut self, request: Option<&ActionRequest>) -> Result<(), String> {
        let mut changed = self.docs.end_trial();
        let mut result = Ok(());
        if let Some(request) = request
            && let Some((info, handler)) = self.plugin_actions.get(&request.action)
            && info.trial
        {
            let handler = handler.clone();
            self.trying = true;
            result = handler(self, &request.args).map(drop);
            self.trying = false;
            changed = true;
        }
        if changed {
            self.revision += 1;
        }
        result
    }

    fn undo_any(&mut self) -> Result<Value, String> {
        self.docs.reconcile(self.session.undo_len());
        let step = self.docs.undo.pop();
        let done = match &step {
            Some(Step::Doc {
                path, undo, states, ..
            }) => self.docs.step(path, undo, states.0).map(|_| {
                self.revision += 1;
                json!({"document": path, "op": undo})
            }),
            Some(Step::Scene) | None => self.session.undo().map_err(|e| e.to_string()).map(json_of),
        };
        match done {
            Ok(done) => {
                self.docs.redo.push(step.unwrap_or(Step::Scene));
                Ok(done)
            }
            Err(e) => {
                self.docs.undo.extend(step);
                Err(e)
            }
        }
    }

    fn redo_any(&mut self) -> Result<Value, String> {
        self.docs.reconcile(self.session.undo_len());
        let mut step = self.docs.redo.pop();
        let done = match &mut step {
            Some(Step::Doc {
                path,
                op,
                undo,
                states,
            }) => self.docs.step(path, op, states.1).map(|back| {
                *undo = back;
                self.revision += 1;
                json!({"document": path, "op": op})
            }),
            Some(Step::Scene) | None => self.session.redo().map_err(|e| e.to_string()).map(json_of),
        };
        match done {
            Ok(done) => {
                self.docs.undo.push(step.unwrap_or(Step::Scene));
                Ok(done)
            }
            Err(e) => {
                self.docs.redo.extend(step);
                Err(e)
            }
        }
    }

    pub fn session(&self) -> &EditSession {
        &self.session
    }

    /// The session, for plugins that apply edit commands themselves.
    pub fn session_mut(&mut self) -> &mut EditSession {
        &mut self.session
    }

    pub fn scene(&self) -> &Scene {
        self.session.scene()
    }

    pub fn state(&self) -> &EditorState {
        &self.state
    }

    /// The state, for plugins and the window's transient changes that are
    /// not actions (hover). Prefer actions.
    pub fn state_mut(&mut self) -> &mut EditorState {
        &mut self.state
    }

    pub fn schema(&self) -> &SharedSchema {
        &self.schema
    }

    /// The shapes of the scene's nodes.
    pub fn shapes(&self) -> &crate::shapes::Shapes {
        &self.shapes
    }

    /// The asset files, with what is not saved yet.
    pub fn assets(&self) -> &AssetFiles {
        &self.assets
    }

    pub fn assets_root(&self) -> &Path {
        &self.assets_root
    }

    pub fn project_root(&self) -> Option<&Path> {
        self.project_root.as_deref()
    }

    /// The action log, oldest first.
    pub fn log(&self) -> &[LogEntry] {
        &self.log
    }

    /// Bumped by every performed action that changed anything.
    pub fn revision(&self) -> u64 {
        self.revision + self.session.revision()
    }

    /// Every action this editor offers: the built-ins and plugin actions.
    pub fn actions(&self) -> Vec<ActionInfo> {
        let mut all = catalog();
        all.extend(self.plugin_actions.values().map(|(i, _)| i.clone()));
        all
    }

    /// The play host in use (in-process, or the separate process while
    /// playing with `process`), if one is set.
    pub fn play_host(&mut self) -> Option<&mut (dyn PlayHost + 'static)> {
        if self.state.play.process {
            self.process_play.as_deref_mut()
        } else {
            self.play.as_deref_mut()
        }
    }

    /// Advances play mode by `seconds` of real time (the window and the
    /// headless loop call this every frame). An error means the game ended
    /// by itself (it quit, or crashed): play mode is stopped, the edited
    /// scene is as it was, and [`Self::play_error`] says why.
    pub fn advance(&mut self, seconds: f64) -> Result<(), String> {
        if self.state.play.mode == PlayMode::Playing
            && let Some(play) = self.play_host()
        {
            if let Err(e) = play.advance(seconds) {
                return Err(self.play_ended(e));
            }
            let tick = play.tick();
            let starting = play.starting();
            if tick != self.state.play.tick || starting != self.play_starting {
                self.state.play.tick = tick;
                self.play_starting = starting;
                self.refresh_live();
            }
        }
        Ok(())
    }

    /// Ends play because the game did, and records why.
    fn play_ended(&mut self, why: String) -> String {
        if let Some(host) = self.play_host() {
            host.stop();
        }
        self.state.play = self.state.play.stopped();
        self.live = None;
        self.play_states.clear();
        self.scene_epoch += 1;
        self.revision += 1;
        self.log.push(LogEntry {
            seq: self.log.len() as u64 + 1,
            action: "play".into(),
            args: Value::Null,
            ok: false,
            error: Some(why.clone()),
        });
        self.play_error = Some(why.clone());
        why
    }

    /// Why the last play ended by itself (the game quit or crashed); `None`
    /// when it was stopped, or since play was started again.
    pub fn play_error(&self) -> Option<&str> {
        self.play_error.as_deref()
    }

    /// The states of the running game, by kind.
    pub fn play_states(&self) -> &[PlayStates] {
        &self.play_states
    }

    /// Whether play was started but the game is still being built or
    /// started (play in a separate process).
    pub fn play_starting(&self) -> bool {
        self.state.play.mode != PlayMode::Stopped && self.play_starting
    }

    /// Whether the viewport shows the running game's own frames.
    pub fn shows_game(&self) -> bool {
        let play = &self.state.play;
        play.mode != PlayMode::Stopped
            && !play.process
            && play.view == PlayView::Game
            && self.play.as_ref().is_some_and(|p| p.draws())
    }

    /// Whether a person works in this editor's window.
    pub fn is_windowed(&self) -> bool {
        self.windowed
    }

    /// Tells the editor it has a window (see [`PlayHost::set_windowed`]).
    pub fn set_windowed(&mut self, windowed: bool) {
        self.windowed = windowed;
        if let Some(host) = self.process_play.as_mut() {
            host.set_windowed(windowed);
        }
    }

    /// The play world as a scene, while playing or paused (refreshed every
    /// tick): what the viewport and inspector show in play mode.
    pub fn live_scene(&self) -> Option<&Scene> {
        self.live.as_ref()
    }

    /// Changes whenever the scene the viewport shows
    /// (`live_scene().unwrap_or(scene())`) may have changed, so views can
    /// cache what they compute from it.
    pub fn scene_key(&self) -> (u64, u64) {
        (self.scene_epoch, self.session.revision())
    }

    fn refresh_live(&mut self) {
        self.scene_epoch += 1;
        self.live = match (self.state.play.mode, self.play_host()) {
            (PlayMode::Stopped, _) | (_, None) => None,
            (_, Some(play)) => play.capture().ok(),
        };
        self.play_states = match (self.state.play.mode, self.play_host()) {
            (PlayMode::Stopped, _) | (_, None) => Vec::new(),
            (_, Some(play)) => play.states(),
        };
        self.show_play_level();
        #[cfg(any(feature = "voxel", feature = "terrain"))]
        if let (Some(copies), Some(live)) = (&self.play_copies, &mut self.live) {
            copies.restore(live);
        }
    }

    /// Tells the running game which level the scene view looks at.
    fn show_play_level(&mut self) {
        let play = self.state.play;
        if play.mode == PlayMode::Stopped {
            return;
        }
        let level = (play.view == PlayView::Scene).then(|| {
            let scene = self.live.as_ref().unwrap_or(self.session.scene());
            let levels = crate::view::levels(scene).into_iter();
            let shown = self.state.level.as_deref();
            let mut shown = levels.filter(|(id, _)| Some(*id) == shown);
            shown.next().map_or(String::new(), |(_, name)| name.into())
        });
        if let Some(host) = self.play_host() {
            host.show_level(level.as_deref());
        }
    }

    /// Performs a built-in action.
    pub fn act(&mut self, action: EditorAction) -> Result<Value, String> {
        self.perform(action.into())
    }

    /// Performs one action and records it in the log. A refused action
    /// changes nothing.
    pub fn perform(&mut self, request: ActionRequest) -> Result<Value, String> {
        let started = std::time::Instant::now();
        let selected = self.state.primary().map(str::to_owned);
        self.docs.end_trial();
        let _ = self.session.try_out(None);
        // Before the scene changes: what the changes are made to.
        self.scene_file();
        let result = match request.builtin() {
            Ok(Some(action)) => self.builtin(action),
            Ok(None) => match self.plugin_actions.get(&request.action) {
                Some((_, handler)) => {
                    let handler = handler.clone();
                    handler(self, &request.args)
                }
                None => Err(format!("unknown action '{}'", request.action)),
            },
            Err(e) => Err(e),
        };
        let scene = self.session.scene();
        self.state.retain_nodes(&xform::Finder::new(
            scene,
            self.state.selection.len() + self.state.hidden.len() + self.state.locked.len(),
        ));
        // What is selected can be seen.
        if let Some(id) = self
            .state
            .primary()
            .filter(|id| Some(*id) != selected.as_deref())
        {
            let level = crate::view::level_of(scene, id);
            // A brush doesn't stay in the hand for a node it can't work on.
            let tool = self.state.tool.as_ref().and_then(|t| self.plugins.tool(t));
            let works = tool
                .and_then(|t| t.component.as_ref())
                .is_none_or(|c| scene.node(id).is_none_or(|n| n.components.contains_key(c)));
            self.state.level = level;
            if !works {
                self.state.tool = None;
            }
            self.show_play_level();
        }
        self.stats
            .record_action(&request.action, started.elapsed().as_micros() as u64);
        let entry = LogEntry {
            seq: self.log.len() as u64 + 1,
            action: request.action,
            args: request.args,
            ok: result.is_ok(),
            error: result.as_ref().err().cloned(),
        };
        if let Some(path) = &self.log_file
            && let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
        {
            let _ = writeln!(f, "{}", serde_json::to_string(&entry).unwrap_or_default());
        }
        self.log.push(entry);
        result
    }

    /// Performs requests in order, stopping at the first refused one.
    /// Returns the results.
    pub fn perform_all(
        &mut self,
        requests: impl IntoIterator<Item = ActionRequest>,
    ) -> Result<Vec<Value>, (usize, String)> {
        let mut out = Vec::new();
        for (n, r) in requests.into_iter().enumerate() {
            out.push(self.perform(r).map_err(|e| (n, e))?);
        }
        Ok(out)
    }

    fn resolve(&self, path: &str) -> PathBuf {
        let p = PathBuf::from(path);
        match (&self.project_root, p.is_relative()) {
            (Some(root), true) => root.join(p),
            _ => p,
        }
    }

    fn ids(&self, ids: Option<Vec<String>>) -> Result<Vec<String>, String> {
        let ids = ids.unwrap_or_else(|| self.state.selection.clone());
        let nodes = xform::Finder::new(self.scene(), ids.len());
        for id in &ids {
            if nodes.get(id).is_none() {
                return Err(format!("no node '{id}'"));
            }
        }
        Ok(ids)
    }

    /// `ids` without nodes that have an ancestor in `ids`, in document order.
    fn roots_of(&self, ids: &[String]) -> Vec<String> {
        xform::roots_of(self.scene(), ids)
    }

    /// Folders searched for scene files: the project, or the asset root
    /// and the open scene's folder.
    fn scene_files(&self) -> Vec<PathBuf> {
        let mut roots = match &self.project_root {
            Some(r) => vec![r.clone()],
            None => {
                let mut v = vec![self.assets_root.clone()];
                if let Some(dir) = self.state.scene_path.as_ref().and_then(|p| p.parent()) {
                    v.push(dir.to_path_buf());
                }
                v
            }
        };
        roots.dedup();
        let open = self
            .state
            .scene_path
            .as_ref()
            .and_then(|p| std::fs::canonicalize(p).ok());
        let mut out: Vec<PathBuf> = roots.iter().flat_map(|r| refs::scene_files(r)).collect();
        out.sort();
        out.dedup();
        out.retain(|f| std::fs::canonicalize(f).ok() != open || open.is_none());
        out
    }

    /// The references to `asset` in the project's other scenes and in the
    /// asset files that name pictures ([`refs::NAMING`]), by file.
    fn references_in_files(&self, asset: &str) -> Vec<(PathBuf, Vec<refs::Reference>)> {
        let read = |f: &PathBuf| std::fs::read_to_string(f).unwrap_or_default();
        let scenes = self.scene_files().into_iter().map(|f| {
            let scene = Scene::from_text(&read(&f));
            let found = scene.map(|scene| refs::references(&scene, asset));
            (f, found.unwrap_or_default())
        });
        let others = refs::files_ending(&self.assets_root, &refs::NAMING);
        let others = others.into_iter().map(|f| {
            let found = refs::references_in_file(&read(&f), asset);
            (f, found)
        });
        scenes
            .chain(others)
            .filter(|(_, found)| !found.is_empty())
            .collect()
    }

    /// Where `file` is once the asset `from` is called `to`, if it is there.
    fn moved(&self, file: &Path, from: &str, to: &str) -> Option<PathBuf> {
        let inside = file.strip_prefix(&self.assets_root).ok()?.to_str()?;
        let moved = refs::renamed(&inside.replace('\\', "/"), from, to)?;
        Some(self.assets_root.join(moved))
    }

    fn rename_asset(&mut self, from: &str, to: &str) -> Result<Value, String> {
        let (from, to) = (refs::clean_asset_path(from)?, refs::clean_asset_path(to)?);
        if refs::renamed(&to, &from, &from).is_some() {
            return Err(format!("cannot move '{from}' into itself"));
        }
        let (src, dst) = (self.assets_root.join(&from), self.assets_root.join(&to));
        if !src.exists() {
            return Err(format!("no asset '{from}'"));
        }
        if dst.exists() {
            return Err(format!("'{to}' already exists"));
        }
        // Read every other file first, so a bad one stops the rename before
        // anything moves.
        let read = |file: &Path| {
            std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))
        };
        let mut rewrites = Vec::new();
        for file in self.scene_files() {
            let Ok(mut scene) = Scene::from_text(&read(&file)?) else {
                continue;
            };
            let n = refs::rename_in_scene(&mut scene, &from, &to);
            if n > 0 {
                rewrites.push((file, scene.to_text(), n));
            }
        }
        for file in refs::files_ending(&self.assets_root, &refs::NAMING) {
            let Some((text, n)) = refs::rename_in_file(&read(&file)?, &from, &to) else {
                continue;
            };
            let name = file.strip_prefix(&self.assets_root).unwrap_or(&file);
            let name = name.to_string_lossy().replace('\\', "/");
            if self.docs.is_dirty(&name) {
                return Err(format!(
                    "'{name}' names '{from}' and has unsaved changes: doc.save it first"
                ));
            }
            rewrites.push((file, text, n));
        }
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&src, &dst).map_err(|e| format!("rename {from}: {e}"))?;
        // What is open moves with its file.
        self.docs.renamed(&self.assets_root, &from, &to);
        if let Some(document) = &mut self.state.document
            && let Some(new) = refs::renamed(document, &from, &to)
        {
            *document = new;
        }
        for i in 0..self.before.len() {
            if let Some(new) = self.moved(&self.before[i].scene, &from, &to) {
                self.before[i].scene = new;
            }
        }
        if let Some(path) = &self.state.scene_path
            && let Some(new) = self.moved(path, &from, &to)
        {
            let old = self.scene_key_path();
            if let Some(file) = &mut self.scene_file {
                file.rename(&new);
            }
            self.state.scene_path = Some(new);
            let new = self.scene_key_path();
            self.scene_copy
                .rename(self.docs.copies(), SCENE, old.as_deref(), new.as_deref());
        }
        let mut failed = Vec::new();
        let (mut files, mut references) = (0, 0);
        for (file, text, n) in rewrites {
            // A file inside the renamed folder has moved with it.
            let file = self.moved(&file, &from, &to).unwrap_or(file);
            match crate::docs::save(&file, text.as_bytes()) {
                Ok(()) => {
                    files += 1;
                    references += n;
                }
                Err(e) => failed.push(e),
            }
        }
        // Open documents among them show what was written.
        self.docs.check_disk();
        let commands = refs::rename_commands(self.scene(), &from, &to);
        references += commands.len();
        failed.extend(self.edit(commands).err());
        if !failed.is_empty() {
            return Err(format!(
                "'{from}' is '{to}' now, but these still use the old name: {}",
                failed.join("; ")
            ));
        }
        Ok(json!({"from": from, "to": to, "files": files, "references": references}))
    }

    /// A file as `path` arguments take it, and as people know it.
    fn scene_name(&self, file: &Path) -> String {
        let root = self.project_root.as_deref();
        let inside = root.and_then(|root| file.strip_prefix(root).ok());
        let name = inside.unwrap_or(file).to_string_lossy();
        name.replace('\\', "/")
    }

    fn display_path(&self, file: &Path) -> String {
        let base = self.project_root.as_deref().unwrap_or(&self.assets_root);
        file.strip_prefix(base)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/")
    }

    pub(crate) fn unused_id(&self, base: &str) -> String {
        unused_id(base, |id| self.scene().node(id).is_some())
    }

    pub(crate) fn edit(&mut self, commands: Vec<EditCommand>) -> Result<Value, String> {
        let command = match <[EditCommand; 1]>::try_from(commands) {
            Ok([one]) => one,
            Err(many) if many.is_empty() => {
                return Ok(json!({"revision": self.session.revision()}));
            }
            Err(many) => EditCommand::Batch { commands: many },
        };
        self.session.apply(command).map_err(|e| e.to_string())?;
        Ok(json!({"revision": self.session.revision()}))
    }

    fn transform_edit(
        &mut self,
        ids: Option<Vec<String>>,
        f: impl Fn(&Self, &str, &mut Xform, &Xform) -> Result<(), String>,
    ) -> Result<Value, String> {
        let ids = self.ids(ids)?;
        if ids.is_empty() {
            return Err("nothing selected".into());
        }
        let roots = self.roots_of(&ids);
        let mut commands = Vec::with_capacity(roots.len());
        let nodes = xform::Finder::new(self.scene(), roots.len());
        for id in roots {
            let node = nodes.get(&id).expect("checked");
            let base = node.components.get(TRANSFORM).cloned();
            let mut x = base.as_ref().map(Xform::from_value).unwrap_or_default();
            let parent = xform::parent_world(&nodes, node);
            f(self, &id, &mut x, &parent)?;
            let value = x.write(base.as_ref());
            commands.push(EditCommand::SetComponent {
                id,
                component: TRANSFORM.into(),
                value,
            });
        }
        self.edit(commands)
    }

    /// Tells the window that something it shows changed, for plugins that
    /// keep their own state.
    pub fn touch(&mut self) {
        self.revision += 1;
    }

    /// Asks the running game ([`PlayHost::query`]).
    pub fn ask_play(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        self.play_host_mut()?.query(name, args)
    }

    fn bump(&mut self) -> Result<Value, String> {
        self.revision += 1;
        Ok(Value::Null)
    }

    /// The dock layout the window shows (the default when none is set).
    pub fn dock_layout(&self) -> Result<quasar_ui::dock::DockLayout, String> {
        if self.state.layout.is_null() {
            return Ok(crate::workbench::default_layout_for(self));
        }
        serde_json::from_value(self.state.layout.clone()).map_err(|e| format!("layout: {e}"))
    }

    fn set_dock_layout(&mut self, layout: &quasar_ui::dock::DockLayout) -> Result<Value, String> {
        self.state.layout = serde_json::to_value(layout).map_err(|e| e.to_string())?;
        self.bump()?;
        Ok(json!({"panels": layout.panels()}))
    }

    fn builtin(&mut self, action: EditorAction) -> Result<Value, String> {
        use EditorAction as A;
        if self.state.play.mode != PlayMode::Stopped
            && (action.edits_scene()
                || matches!(
                    action,
                    A::Undo {}
                        | A::Redo {}
                        | A::SceneOpen { .. }
                        | A::SceneNew { .. }
                        | A::SceneRecover { discard: false }
                ))
        {
            return Err("stop play mode before editing the scene".into());
        }
        match action {
            A::Edit(c) => self.edit(vec![c]),
            A::Undo {} => self.undo_any(),
            A::Redo {} => self.redo_any(),
            A::DocOpen {
                path,
                kind,
                activate,
            } => {
                let path = self.docs.open(&self.assets_root, &path, kind.as_deref())?;
                if activate {
                    self.state.document = Some(path.clone());
                }
                self.revision += 1;
                Ok(json!({"path": path, "summary": self.docs.get(&path).map(|d| d.summary())}))
            }
            A::DocEdit { path, op } => self.edit_document(path.as_deref(), &op),
            A::DocSave { path, force } => {
                let written = self.docs.save_with(path.as_deref(), force)?;
                self.revision += 1;
                Ok(json!(written))
            }
            A::DocReload { path } => {
                self.docs.reload(&path)?;
                self.bump()
            }
            A::DocCheck {} => {
                let changes = self.check_documents();
                Ok(Value::Array(changes.iter().map(|c| c.to_json()).collect()))
            }
            A::DocAutosave {} => Ok(json!(self.docs.autosave()?)),
            A::DocRecover { path, discard } => {
                self.docs.recover(&path, discard)?;
                self.bump()
            }
            A::DocClose { path, discard } => {
                self.docs.close(&path, discard)?;
                let path = crate::docs::clean_path(&path)?;
                if self.state.document.as_deref() == Some(path.as_str()) {
                    self.state.document = None;
                }
                self.bump()
            }
            A::DocList {} => Ok(self.docs.list()),
            A::Stats {} => {
                let mut v = self.stats.to_json();
                v["scene_nodes"] = json!(self.scene().nodes.len());
                v["undo_depth"] = json!(self.docs.undo.len().max(self.session.undo_len()));
                v["log_entries"] = json!(self.log.len());
                v["documents"] = json!(self.docs.paths().len());
                Ok(v)
            }
            A::ThemeSet { name } => {
                if !crate::workbench::THEMES.contains(&name.as_str()) {
                    return Err(format!(
                        "no theme '{name}' (one of {:?})",
                        crate::workbench::THEMES
                    ));
                }
                self.state.theme = if name == "dark" { String::new() } else { name };
                self.bump()
            }
            A::ShortcutSet { chord, action } => {
                let chord = crate::workbench::normalize_chord(&chord)?;
                match action {
                    Some(line) => {
                        let request = ActionRequest::parse_command(&line)?;
                        if !self.actions().iter().any(|a| a.name == request.action) {
                            return Err(format!("no action '{}'", request.action));
                        }
                        self.state.shortcuts.insert(chord, line);
                    }
                    None => {
                        self.state.shortcuts.remove(&chord);
                    }
                }
                self.bump()
            }
            A::ToolSelect { tool } => {
                if let Some(t) = &tool
                    && self.plugins.tool(t).is_none()
                {
                    return Err(format!("no tool '{t}'"));
                }
                self.state.tool = tool;
                self.bump()
            }
            A::ToolSet { tool, settings } => self.set_tool_settings(&tool, settings),
            A::SceneNew {
                name,
                path,
                discard,
                replace,
            } => {
                self.may_leave(discard)?;
                let path = path.map(|p| self.resolve(&p));
                if let Some(path) = path.as_ref().filter(|p| !replace && p.exists()) {
                    return Err(self.taken(path));
                }
                let session =
                    EditSession::new(Scene::new(&name), self.schema.clone(), self.assets.clone())
                        .map_err(|e| e.to_string())?;
                self.open_session(session, path);
                self.bump()
            }
            A::SceneAutosave {} => Ok(json!(self.autosave_scene()?)),
            A::SceneRecover { discard } => self.recover_scene(discard),
            A::SceneOpen { path, discard } => {
                self.may_leave(discard)?;
                let path = self.resolve(&path);
                let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
                let bytes = std::fs::read(&path).map_err(|e| failed(&e))?;
                let session = self.read_scene(&bytes).map_err(|e| failed(&e))?;
                self.open_session(session, Some(path));
                if let Some(file) = self.scene_file() {
                    file.read(&bytes);
                }
                self.revision += 1;
                let problems: Vec<String> = self.session.problems().collect();
                Ok(match problems.is_empty() {
                    true => Value::Null,
                    false => json!({ "problems": problems }),
                })
            }
            A::SceneSave {
                path,
                force,
                replace,
            } => self.save_scene(path, force, replace),
            A::Select { ids, mode } => {
                let ids = self.ids(Some(ids))?;
                let sel = &mut self.state.selection;
                match mode {
                    SelectMode::Replace => *sel = ids,
                    SelectMode::Add => {
                        for id in ids {
                            sel.retain(|s| *s != id);
                            sel.push(id);
                        }
                    }
                    SelectMode::Toggle => {
                        for id in ids {
                            if sel.contains(&id) {
                                sel.retain(|s| *s != id);
                            } else {
                                sel.push(id);
                            }
                        }
                    }
                    SelectMode::Remove => sel.retain(|s| !ids.contains(s)),
                }
                self.bump()
            }
            A::SelectAll {} => {
                self.state.selection = self.scene().nodes.iter().map(|n| n.id.clone()).collect();
                self.bump()
            }
            A::SelectNone {} => {
                self.state.selection.clear();
                self.bump()
            }
            A::NodeCreate {
                id,
                parent,
                name,
                components,
            } => {
                let id = match id {
                    Some(id) => id,
                    None => self.unused_id(name.as_deref().unwrap_or("node")),
                };
                let mut commands = vec![EditCommand::AddNode {
                    id: id.clone(),
                    parent,
                    name: name.unwrap_or_default(),
                }];
                for (component, value) in components {
                    commands.push(EditCommand::SetComponent {
                        id: id.clone(),
                        component,
                        value,
                    });
                }
                self.edit(commands)?;
                self.state.selection = vec![id.clone()];
                Ok(json!({"id": id, "revision": self.session.revision()}))
            }
            A::AssetClips { path } => {
                let path = refs::clean_asset_path(&path)?;
                let clips = crate::assets::clips(&self.assets_root().join(&path))
                    .map_err(|e| format!("{path}: {e}"))?;
                Ok(json!({ "path": path, "clips": clips }))
            }
            #[cfg(feature = "tools")]
            A::AssetSheet {
                path,
                width,
                height,
                margin,
                spacing,
            } => {
                let path = refs::clean_asset_path(&path)?;
                let frame = [width, height];
                let (file, frames) =
                    crate::assets::make_sheet(self.assets_root(), &path, frame, margin, spacing)?;
                Ok(json!({ "path": file, "frames": frames }))
            }
            #[cfg(not(feature = "tools"))]
            A::AssetSheet { .. } => Err("asset.sheet needs the feature `tools`".into()),
            A::AssetReferences { path } => {
                let path = refs::clean_asset_path(&path)?;
                let open = refs::references(self.scene(), &path);
                let files: Vec<Value> = self
                    .references_in_files(&path)
                    .into_iter()
                    .map(|(file, found)| json!({"file": self.display_path(&file), "references": found}))
                    .collect();
                Ok(json!({"open": open, "files": files}))
            }
            A::AssetDelete { path } => {
                let path = refs::clean_asset_path(&path)?;
                let file = self.assets_root.join(&path);
                if !file.is_file() {
                    return Err(format!("no asset file '{path}'"));
                }
                if self.state.scene_path.as_deref() == Some(file.as_path()) {
                    return Err(format!("'{path}' is the open scene"));
                }
                let files = self.references_in_files(&path);
                let uses = refs::references(self.scene(), &path).len()
                    + files.iter().map(|(_, found)| found.len()).sum::<usize>();
                let root = self.project_root().unwrap_or(&self.assets_root).to_owned();
                let trash = root.join(".quasar").join("trash");
                std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
                let name = path.replace('/', "~");
                let free = |i: &u32| !trash.join(format!("{i}-{name}")).exists();
                let name = format!("{}-{name}", (1..).find(free).unwrap_or(0));
                if self.docs.is_open(&path) {
                    self.docs.close(&path, true)?;
                }
                std::fs::rename(&file, trash.join(&name))
                    .map_err(|e| format!("delete {path}: {e}"))?;
                self.revision += 1;
                let to = format!(".quasar/trash/{name}");
                Ok(json!({"path": path, "moved_to": to, "uses": uses}))
            }
            A::AssetRename { from, to } => self.rename_asset(&from, &to),
            A::AssetInstance {
                path,
                id,
                parent,
                at,
            } => {
                let path = refs::clean_asset_path(&path)?;
                let kind = Placeable::of(&path).ok_or_else(|| {
                    format!(
                        "'{path}' can't be added to a scene: only models (.glb, .gltf), pictures (.png), sprite sheets (.sprites.json), tile maps (.tmj, .tilemap.json), effects (.particles.json), materials (.material.json), sounds and scenes (.scene.json) can"
                    )
                })?;
                let mut plays = false;
                let mut material = None;
                let sprite = |w, h| {
                    let size = self.pictures.size(w, h);
                    let mut fields = json!({"image": path, "size": size});
                    let layer = self.front_layer();
                    if layer > 0 {
                        fields["layer"] = json!(layer);
                    }
                    if self.pictures.pixel_art {
                        fields["smooth"] = json!(false);
                    }
                    fields
                };
                let content = match kind {
                    Placeable::Scene => None,
                    Placeable::Model => {
                        // It moves at once, with its first clip.
                        let clips = crate::assets::clips(&self.assets_root.join(&path));
                        plays = clips.is_ok_and(|c| !c.is_empty());
                        plays &= self.schema.known("Animation");
                        // White, to show its own colours as they are.
                        let white = [1.0, 1.0, 1.0, 1.0];
                        Some(("Mesh", json!({"shape": {"model": path}, "color": white})))
                    }
                    Placeable::TileMap => {
                        let mut fields = json!({"map": path});
                        let tile = crate::assets::tile_width(&self.assets_root.join(&path));
                        if let (Some(tile), Some(_)) = (tile, self.pictures.pixels_per_unit) {
                            fields["tile_size"] = json!(self.pictures.size(tile, tile)[0]);
                        }
                        Some(("TileMap", fields))
                    }
                    Placeable::Sound => Some(("Sound", json!({"file": path}))),
                    Placeable::Particles => Some(("Particles", json!({"file": path}))),
                    Placeable::Material => {
                        if !self.schema.known("Material") {
                            return Err(format!("this game has no Material for '{path}'"));
                        }
                        material = Some(json!({"file": path}));
                        // White, to show the material as it is.
                        Some((
                            "Mesh",
                            json!({"shape": "sphere", "color": [1.0, 1.0, 1.0, 1.0]}),
                        ))
                    }
                    Placeable::Sheet => {
                        let file = self.assets_root.join(&path);
                        let (w, h) = crate::assets::shown_size(&file).unwrap_or((1, 1));
                        if crate::assets::clips(&file).is_ok_and(|c| !c.is_empty()) {
                            plays = self.schema.known("Animation");
                        }
                        Some(("Sprite", sprite(w, h)))
                    }
                    Placeable::Picture => {
                        let (w, h) = crate::assets::picture_size(&self.assets_root.join(&path))
                            .unwrap_or((1, 1));
                        Some(("Sprite", sprite(w, h)))
                    }
                };
                let content = match content {
                    Some((name, fields)) if !self.schema.known(name) => {
                        return Err(format!(
                            "this game has no {name} component to show '{path}' with ({fields})"
                        ));
                    }
                    Some((name, fields)) => {
                        let value = match self.schema.default_value(name) {
                            Some(default) => crate::choices::with_defaults(default, &fields),
                            None => fields,
                        };
                        Some((name, value))
                    }
                    None => None,
                };
                let base = path
                    .rsplit('/')
                    .next()
                    .unwrap_or("instance")
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                let id = match id {
                    Some(id) => id,
                    None => self.unused_id(&base),
                };
                let mut commands = vec![
                    EditCommand::AddNode {
                        id: id.clone(),
                        parent: parent.clone(),
                        name: String::new(),
                    },
                    match content {
                        Some((component, value)) => EditCommand::SetComponent {
                            id: id.clone(),
                            component: component.into(),
                            value,
                        },
                        None => EditCommand::SetInstance {
                            id: id.clone(),
                            scene: Some(path),
                        },
                    },
                ];
                if plays {
                    commands.push(EditCommand::SetComponent {
                        id: id.clone(),
                        component: "Animation".into(),
                        value: self.schema.default_value("Animation").unwrap_or(json!({})),
                    });
                }
                if let Some(fields) = material {
                    let default = self.schema.default_value("Material");
                    commands.push(EditCommand::SetComponent {
                        id: id.clone(),
                        component: "Material".into(),
                        value: crate::choices::with_defaults(default.unwrap_or(json!({})), &fields),
                    });
                }
                // Models and pictures need a place to be drawn at.
                let at = at.or((kind != Placeable::Scene).then_some([0.0; 3]).map(|local| {
                    parent
                        .as_deref()
                        .and_then(|p| xform::world_transforms(self.scene()).get(p).copied())
                        .map_or(local, |p| p.translation)
                }));
                if let Some(at) = at {
                    let parent_world = parent
                        .as_deref()
                        .and_then(|p| xform::world_transforms(self.scene()).get(p).copied())
                        .unwrap_or_default();
                    let local = parent_world.inverse_point(at);
                    let base = self.schema.default_value(TRANSFORM);
                    let x = Xform {
                        translation: local,
                        ..base.as_ref().map(Xform::from_value).unwrap_or_default()
                    };
                    commands.push(EditCommand::SetComponent {
                        id: id.clone(),
                        component: TRANSFORM.into(),
                        value: x.write(base.as_ref()),
                    });
                }
                self.edit(commands)?;
                self.state.selection = vec![id.clone()];
                let mut done = json!({"id": id, "revision": self.session.revision()});
                // Models come in all units: say how big it is in this world.
                if kind == Placeable::Model {
                    let world = xform::world_transforms(self.scene());
                    let node = self.scene().node(&id).expect("just added");
                    let parts = self.shapes().of(self.assets(), node, &world[&id]);
                    if let Some((low, high)) = crate::shapes::bounds(&parts) {
                        let size = [0, 1, 2].map(|i| high[i] - low[i]);
                        let size = size.map(|v| (f64::from(v) * 100.0).round() / 100.0);
                        done["size"] = json!(size);
                    }
                }
                Ok(done)
            }
            A::NodeDelete { ids } => {
                let ids = self.ids(ids)?;
                let commands = self
                    .roots_of(&ids)
                    .into_iter()
                    .map(|id| EditCommand::RemoveNode { id })
                    .collect();
                self.edit(commands)
            }
            A::NodeAdd { .. }
            | A::NodeKinds {}
            | A::NodeRename { .. }
            | A::NodeCopy { .. }
            | A::NodePaste { .. }
            | A::NodeDuplicate { .. }
            | A::NodeReparent { .. } => self.arrange(action),
            A::PrefabSave { .. }
            | A::PrefabOpen { .. }
            | A::PrefabClose {}
            | A::PrefabUnpack { .. }
            | A::PrefabApply { .. } => self.prefab(action),
            A::Translate { ref ids, .. } | A::Rotate { ref ids, .. } | A::Scale { ref ids, .. } => {
                self.transform_edit(ids.clone(), |_, _, x, parent| {
                    action.transform(x, parent);
                    Ok(())
                })
            }
            A::NodeToCamera { ids } => {
                let camera = self.state.camera;
                if camera.mode != ViewMode::ThreeD {
                    return Err("the 2D view looks from nowhere: switch to 3D".into());
                }
                self.transform_edit(ids, |_, _, x, parent| {
                    let there = Xform {
                        translation: camera.eye(),
                        rotation: camera.rotation(),
                        ..parent.then(x)
                    };
                    let scale = x.scale;
                    *x = Xform {
                        scale,
                        ..parent.inside(&there)
                    };
                    Ok(())
                })
            }
            A::NodeDrop { ids } => {
                let world = xform::world_transforms(self.scene());
                self.transform_edit(ids, |editor, id, x, parent| {
                    let down = crate::marks::above_ground(editor, &world, id)?;
                    let delta = [0.0, -down, 0.0];
                    A::Translate { ids: None, delta }.transform(x, parent);
                    Ok(())
                })
            }
            A::CameraSet { camera } => {
                self.state.camera = camera;
                self.bump()
            }
            A::CameraFocus { ids } => {
                let ids = self.ids(ids)?;
                if self.state.camera.mode == crate::ViewMode::TwoD {
                    let extent = crate::flat::extent(self.scene(), &self.assets_root, &ids);
                    let [low, high] = extent.ok_or("nothing to focus on")?;
                    let cam = &mut self.state.camera;
                    cam.target[0] = (low[0] + high[0]) / 2.0;
                    cam.target[1] = (low[1] + high[1]) / 2.0;
                    // The viewport is wider than high.
                    let size = (high[1] - low[1]).max((high[0] - low[0]) / 1.5);
                    cam.height = (size * 1.4).max(4.0);
                    return self.bump();
                }
                let scene = self.live_scene().unwrap_or(self.scene());
                let world = xform::world_transforms(scene);
                let all: Vec<&String> = if ids.is_empty() {
                    world.keys().collect()
                } else {
                    ids.iter().collect()
                };
                // Around what can be seen of them, or else where they are.
                let points = all.into_iter().flat_map(|id| {
                    let parts = crate::marks::solid(self, scene, &world, id);
                    let at = world.get(id).map(|x| x.translation);
                    let own = at.filter(|_| parts.is_empty());
                    let corners: Vec<_> = parts.iter().flat_map(|p| p.corners()).collect();
                    corners.into_iter().chain(own)
                });
                let (low, high) = crate::shapes::extent(points).ok_or("nothing to focus on")?;
                let radius = xform::length(xform::sub(high, low)) / 2.0;
                let cam = &mut self.state.camera;
                cam.target = xform::mul(xform::add(low, high), 0.5);
                if radius > 0.0 {
                    cam.distance = (radius / (cam.fov / 2.0).sin() * 1.15).max(0.2);
                    cam.height = (radius * 2.5).max(0.2);
                } else {
                    (cam.distance, cam.height) = (4.0, 6.0);
                }
                self.bump()
            }
            A::CameraLook { yaw, pitch } => {
                self.state.camera.look(yaw, pitch);
                self.bump()
            }
            A::CameraFly { right, up, forward } => {
                self.state.camera.fly(right, up, forward);
                self.bump()
            }
            A::CameraSide { side } => {
                self.state.camera.from_side(side);
                self.bump()
            }
            A::CameraToNode { id } => {
                let ids = self.ids(id.map(|id| vec![id]))?;
                let id = ids.last().ok_or("nothing selected")?;
                let scene = self.live_scene().unwrap_or(self.scene());
                let at = xform::world_transforms(scene).remove(id);
                let at = at.ok_or_else(|| format!("no node '{id}'"))?;
                self.state.camera.stand_in(&at);
                self.bump()
            }
            A::CameraOrbit { yaw, pitch } => {
                self.state.camera.orbit(yaw, pitch);
                self.bump()
            }
            A::CameraPan { right, up } => {
                self.state.camera.pan(right, up);
                self.bump()
            }
            A::CameraZoom { factor } => {
                if !(factor > 0.0 && factor.is_finite()) {
                    return Err("zoom factor must be positive".into());
                }
                self.state.camera.zoom(factor);
                self.bump()
            }
            A::ViewMode { mode } => {
                self.state.camera.mode = mode;
                self.bump()
            }
            A::ViewUi { shown } => {
                self.state.hide_ui = !shown;
                self.bump()
            }
            A::ViewLevel { level } => {
                let scene = self.scene();
                if level.is_empty() {
                    self.state.level = None;
                } else if crate::view::level_of(scene, &level).as_ref() == Some(&level) {
                    self.state.level = Some(level);
                } else {
                    let all = crate::view::levels(scene).into_iter();
                    let all: Vec<&str> = all.map(|(id, _)| id).collect();
                    return Err(format!(
                        "'{level}' is no level; there is {}",
                        all.join(", ")
                    ));
                }
                self.show_play_level();
                self.bump()
            }
            A::GizmoSet { mode, space, snap } => {
                let g = &mut self.state.gizmo;
                if let Some(m) = mode {
                    g.mode = m;
                }
                if let Some(s) = space {
                    g.space = s;
                }
                if let Some(s) = snap {
                    g.snap = s;
                }
                self.bump()
            }
            A::NodeHide { ids, hidden } => {
                let ids = self.ids(ids)?;
                let list = &mut self.state.hidden;
                list.retain(|h| !ids.contains(h));
                if hidden {
                    list.extend(ids);
                }
                self.bump()
            }
            A::NodeLock { ids, locked } => {
                let ids = self.ids(ids)?;
                let list = &mut self.state.locked;
                list.retain(|h| !ids.contains(h));
                if locked {
                    list.extend(ids);
                }
                self.bump()
            }
            A::FilterSet { text } => {
                self.state.filter = text;
                self.bump()
            }
            A::AssetsFolder { path } => {
                let clean = path.trim_matches('/').to_owned();
                if clean.split('/').any(|p| p == "..") {
                    return Err("the folder must be inside the asset root".into());
                }
                if !self.assets_root.join(&clean).is_dir() {
                    return Err(format!("no asset folder '{clean}'"));
                }
                self.state.asset_folder = clean;
                self.bump()
            }
            A::LayoutSet { layout } => {
                self.state.layout = layout;
                self.bump()
            }
            A::PanelOpen {
                panel,
                target,
                side,
            } => {
                let mut layout = self.dock_layout()?;
                let near = target.map(|t| (t, side.unwrap_or(DockSide::Center)));
                if let Some((t, _)) = &near
                    && !layout.contains(t)
                {
                    return Err(format!("no panel '{t}' is open"));
                }
                layout.restore(&panel, near.as_ref());
                self.set_dock_layout(&layout)
            }
            A::PanelClose { panel } => {
                if panel == crate::workbench::VIEWPORT {
                    return Err("the Viewport can't be closed".into());
                }
                let mut layout = self.dock_layout()?;
                if !layout.remove(&panel) {
                    return Err(format!("no panel '{panel}' is open"));
                }
                self.set_dock_layout(&layout)
            }
            A::PanelMove {
                panel,
                target,
                side,
            } => {
                let mut layout = self.dock_layout()?;
                let result = match &target {
                    Some(t) => layout.dock(&panel, t, side),
                    None => layout.dock_edge(&panel, side, quasar_ui::dock::EDGE_SHARE),
                };
                result.map_err(|e| e.to_string())?;
                self.set_dock_layout(&layout)
            }
            A::PanelFloat { panel, rect } => {
                if panel == crate::workbench::VIEWPORT {
                    return Err("the Viewport stays in the main window".into());
                }
                let mut layout = self.dock_layout()?;
                layout.float(&panel, rect).map_err(|e| e.to_string())?;
                self.set_dock_layout(&layout)
            }
            A::PanelDock { panel } => {
                let mut layout = self.dock_layout()?;
                let i = layout
                    .float_of(&panel)
                    .ok_or_else(|| format!("'{panel}' is not floating"))?;
                layout.dock_back(i);
                self.set_dock_layout(&layout)
            }
            A::Play { process } => {
                match self.state.play.mode {
                    PlayMode::Playing => {}
                    PlayMode::Paused => {
                        self.play_host_mut()?.set_paused(false)?;
                    }
                    PlayMode::Stopped => {
                        self.play_error = None;
                        self.state.play.process = process;
                        #[cfg(any(feature = "voxel", feature = "terrain"))]
                        {
                            self.play_copies = crate::tools::play::PlayCopies::of(self)?;
                        }
                        // Borrow the scene and the host apart (no copy of
                        // the scene: large scenes enter play faster).
                        let host = if process {
                            self.process_play.as_mut()
                        } else {
                            self.play.as_mut()
                        };
                        let scene = self.session.scene();
                        #[cfg(any(feature = "voxel", feature = "terrain"))]
                        let scene = self.play_copies.as_ref().map_or(scene, |c| &c.scene);
                        let started = match host {
                            Some(host) => host.start(scene),
                            None => self.play_host_mut().map(|_| ()),
                        };
                        if let Err(e) = started {
                            self.state.play.process = false;
                            return Err(e);
                        }
                        self.state.play.tick = 0;
                    }
                }
                self.state.play.mode = PlayMode::Playing;
                self.play_starting = self.play_host().is_some_and(|p| p.starting());
                // Whoever pressed Play wants to play.
                self.state.play.focused = !self.state.play.process;
                self.refresh_live();
                self.bump()
            }
            A::Pause {} => {
                if self.state.play.mode == PlayMode::Stopped {
                    return Err("not playing".into());
                }
                let host = self.play_host_mut()?;
                host.set_paused(true)?;
                let tick = host.tick();
                self.state.play.mode = PlayMode::Paused;
                self.state.play.focused = false;
                self.state.play.tick = tick;
                self.refresh_live();
                self.bump()
            }
            A::Step { ticks } => {
                if self.state.play.mode == PlayMode::Stopped {
                    #[cfg(any(feature = "voxel", feature = "terrain"))]
                    {
                        self.play_copies = crate::tools::play::PlayCopies::of(self)?;
                    }
                    let scene = self.scene().clone();
                    #[cfg(any(feature = "voxel", feature = "terrain"))]
                    let scene = self.play_copies.as_ref().map_or(scene, |c| c.scene.clone());
                    self.play_host_mut()?.start(&scene)?;
                    self.state.play.tick = 0;
                }
                let host = self.play_host_mut()?;
                host.set_paused(true)?;
                let stepped = host.step(ticks);
                let tick = host.tick();
                if let Err(e) = stepped {
                    return Err(self.play_ended(e));
                }
                self.state.play.mode = PlayMode::Paused;
                self.state.play.focused = false;
                self.state.play.tick = tick;
                self.refresh_live();
                self.revision += 1;
                Ok(json!({"tick": tick}))
            }
            A::Stop { keep } => {
                if self.state.play.mode == PlayMode::Stopped {
                    return Ok(Value::Null);
                }
                let host = self.play_host_mut()?;
                #[cfg_attr(not(any(feature = "voxel", feature = "terrain")), allow(unused_mut))]
                let mut captured = if keep { Some(host.capture()?) } else { None };
                host.stop();
                self.state.play = self.state.play.stopped();
                self.live = None;
                self.play_states.clear();
                self.scene_epoch += 1;
                self.revision += 1;
                #[cfg(any(feature = "voxel", feature = "terrain"))]
                if let (Some(copies), Some(scene)) = (self.play_copies.take(), &mut captured) {
                    copies.restore(scene);
                }
                match captured {
                    Some(scene) => {
                        let commands = keep_commands(self.scene(), &scene);
                        let n = commands.len();
                        self.edit(commands)?;
                        Ok(json!({"kept": n}))
                    }
                    None => Ok(Value::Null),
                }
            }
            A::PlayView { view } => {
                self.state.play.view = view;
                self.show_play_level();
                self.bump()
            }
            A::PlayFocus { focused } => {
                if focused && self.state.play.mode == PlayMode::Stopped {
                    return Err("not playing".into());
                }
                self.state.play.focused = focused;
                self.bump()
            }
            A::PlayState { set, push, leave } => {
                if self.state.play.mode == PlayMode::Stopped {
                    return Err("not playing".into());
                }
                let asked = [
                    (set, StateChange::Set),
                    (push, StateChange::Push),
                    (leave, StateChange::Leave),
                ];
                let mut asked = asked.into_iter().filter_map(|(n, how)| Some((n?, how)));
                let first = asked.next();
                if asked.next().is_some() {
                    return Err("one of set, push and leave at a time".into());
                }
                if let Some((name, how)) = first {
                    self.play_host_mut()?.change_state(&name, how)?;
                }
                self.refresh_live();
                self.revision += 1;
                Ok(json!(self.play_states))
            }
            A::PlayInput { events } => {
                if self.state.play.mode == PlayMode::Stopped {
                    return Err("not playing".into());
                }
                self.play_host_mut()?.input(&events)?;
                Ok(Value::Null)
            }
            A::Screenshot {
                path,
                width,
                height,
            } => {
                let path = self.resolve(&path);
                let size = (width.unwrap_or(1600), height.unwrap_or(960));
                let mut hook = self
                    .screenshot
                    .take()
                    .ok_or("screenshots need the gui feature and a GPU")?;
                let result = hook(self, &path, size);
                self.screenshot = Some(hook);
                result?;
                Ok(Value::String(path.display().to_string()))
            }
        }
    }

    /// Whether the open scene may be put away.
    fn may_leave(&self, discard: bool) -> Result<(), String> {
        if self.session.is_dirty() && !discard {
            return Err(
                "the scene has unsaved changes: scene.save first, or pass discard=true to drop them"
                    .into(),
            );
        }
        Ok(())
    }

    fn taken(&self, path: &Path) -> String {
        let path = self.scene_name(path);
        format!(
            "there is a file '{path}' already: pass replace=true to put this scene in its place"
        )
    }

    fn save_scene(
        &mut self,
        path: Option<String>,
        force: bool,
        replace: bool,
    ) -> Result<Value, String> {
        let own = self.state.scene_path.clone();
        let path = path
            .map(|p| self.resolve(&p))
            .or_else(|| own.clone())
            .ok_or("the scene has no file yet; give a path")?;
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let same = own.is_some_and(|own| own == path || real(&own) == real(&path));
        let text = self.scene().to_text();
        if same {
            let name = self.scene_name(&path);
            let file = self.scene_file();
            let file = file.ok_or_else(|| format!("'{name}' can't be read"))?;
            file.save(text.as_bytes(), force).map_err(|e| {
                use quasar_storage::SaveProblem as P;
                match e.problem {
                    P::Removed => format!(
                        "'{name}' is gone from disk: scene.save force=true writes it again"
                    ),
                    _ if in_conflict(&e) => format!(
                        "'{name}' changed on disk since the editor read it: scene.open path='{name}' discard=true takes the file's version, scene.save force=true keeps yours"
                    ),
                    _ => e.message,
                }
            })?;
            self.drop_scene_copy();
        } else {
            if path.exists() && !replace {
                return Err(self.taken(&path));
            }
            let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
            let mut file = Watched::new(&path).map_err(|e| failed(&e))?;
            file.save(text.as_bytes(), replace).map_err(|e| e.message)?;
            self.drop_scene_copy();
            self.state.scene_path = Some(path.clone());
            self.scene_file = Some(file);
            self.check_scene_recovery();
        }
        self.session.mark_saved();
        self.revision += 1;
        Ok(Value::String(path.display().to_string()))
    }

    fn play_host_mut(&mut self) -> Result<&mut Box<dyn PlayHost>, String> {
        if self.state.play.process {
            return self
                .process_play
                .as_mut()
                .ok_or_else(|| "separate-process play needs `play_command` in quasar.toml".into());
        }
        self.play.as_mut().ok_or_else(|| {
            "play mode needs the game: run the project's own editor (quasar_editor::run), or play with process=true".into()
        })
    }

    /// The host for separate-process play (`play` with `process`).
    pub fn set_process_play_host(&mut self, host: Option<Box<dyn PlayHost>>) {
        self.process_play = host;
        self.set_windowed(self.windowed);
    }

    /// Edits another scene, or other contents of the same one.
    fn replace_session(&mut self, session: EditSession) {
        // Each session counts from zero, `revision` goes on.
        self.revision += self.session.revision();
        self.session = session;
        self.scene_epoch += 1;
        self.docs.forget_scene_steps();
    }

    fn open_session(&mut self, session: EditSession, path: Option<PathBuf>) {
        self.drop_scene_copy();
        if path.is_none() || path != self.state.scene_path {
            crate::flat::look_at(session.scene(), &mut self.state.camera);
        }
        self.replace_session(session);
        self.before.clear();
        self.state.scene_path = path;
        // Read again also when it is the same one.
        self.scene_file = None;
        self.scene_file();
        self.check_scene_recovery();
        self.state.selection.clear();
        self.state.hidden.clear();
        self.state.level = None;
        self.state.locked.clear();
    }

    /// The selected node's live component values while playing.
    pub fn live_components(&mut self, id: &str) -> Option<BTreeMap<String, Value>> {
        if self.state.play.mode == PlayMode::Stopped {
            return None;
        }
        self.play_host()?.inspect(id)
    }

    /// The state as JSON, with play tick and dirty flag (for `editor.state`).
    pub fn state_json(&self) -> Value {
        let mut v = serde_json::to_value(&self.state).unwrap_or(Value::Null);
        if let Value::Object(o) = &mut v {
            o.insert("dirty".into(), Value::Bool(self.session.is_dirty()));
            if self.play_starting() {
                o.insert("play_starting".into(), Value::Bool(true));
            }
            if !self.play_states.is_empty() {
                o.insert("play_states".into(), json!(self.play_states));
            }
            if let Some(why) = &self.play_error {
                o.insert("play_error".into(), json!(why));
            }
            let problems: Vec<String> = self.session.problems().collect();
            if !problems.is_empty() {
                o.insert("problems".into(), json!(problems));
            }
            if self.scene_conflict() {
                o.insert("conflict".into(), Value::Bool(true));
            }
            if let Some(r) = self.scene_recovery() {
                o.insert(
                    "recovery".into(),
                    json!({"written": r.written, "nodes": r.nodes, "age": r.age()}),
                );
            }
            o.insert("documents_dirty".into(), Value::Bool(self.docs.any_dirty()));
            o.insert("scene".into(), Value::String(self.scene().name.clone()));
            o.insert(
                "can_undo".into(),
                Value::Bool(self.session.can_undo() || !self.docs.undo.is_empty()),
            );
            o.insert(
                "can_redo".into(),
                Value::Bool(self.session.can_redo() || !self.docs.redo.is_empty()),
            );
        }
        v
    }
}

fn json_of(command: EditCommand) -> Value {
    serde_json::to_value(command).unwrap_or_default()
}

/// Edit commands that copy every component value that differs between
/// `from` (the edited scene) and `to` (the play world written back), for
/// nodes in both.
pub fn keep_commands(from: &Scene, to: &Scene) -> Vec<EditCommand> {
    let mut out = Vec::new();
    for node in &from.nodes {
        let Some(other) = to.node(&node.id) else {
            continue;
        };
        for (component, value) in &other.components {
            if node.components.get(component) != Some(value)
                && node.components.contains_key(component)
            {
                out.push(EditCommand::SetComponent {
                    id: node.id.clone(),
                    component: component.clone(),
                    value: value.clone(),
                });
            }
        }
    }
    out
}

/// `base` as an ID, with a number when it is taken.
fn unused_id(base: &str, taken: impl Fn(&str) -> bool) -> String {
    unused_id_from(base, 1, taken).0
}

/// The same with the number it got, trying from `from` on; 1 is `base` alone.
fn unused_id_from(base: &str, from: usize, taken: impl Fn(&str) -> bool) -> (String, usize) {
    let clean: String = base
        .chars()
        .map(|c| {
            if c == '/' || c == ':' || c.is_whitespace() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let base = if clean.is_empty() {
        "node".to_owned()
    } else {
        clean
    };
    if from < 2 && !taken(&base) {
        return (base, 1);
    }
    (from.max(2)..)
        .map(|n| (format!("{base}{n}"), n))
        .find(|(id, _)| !taken(id))
        .expect("an unused id")
}
