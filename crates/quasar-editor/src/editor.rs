//! The editor without a window: the scene session, the editor state and
//! every action. The window, the command line, action scripts and remote
//! control all drive an [`Editor`] through [`Editor::perform`].
mod assets;
mod files;
mod nodes;
mod play;
pub(crate) mod prefabs;
mod view;

pub use play::{PlayHost, PlayStates, StateChange, keep_commands};

use crate::action::{ActionInfo, ActionRequest, EditorAction, SelectMode, catalog};
use crate::command::{EditCommand, EditSession};
use crate::docs::{Document, DocumentKind, Documents, Step};
use crate::plugin::{EditorPlugin, InspectorBuild, Panel, PanelItem, Plugins, ViewportTool};
use crate::posed::{Keyed, Posed, Poser, Poses, Preview};
use crate::recovery::Slot;
use crate::refs;
use crate::schema::Schema;
use crate::state::{EditorState, PlayMode, ViewMode};
use crate::watched::Watched;
use crate::xform::{self, TRANSFORM, Xform};
use quasar_scene::{AssetFiles, Scene};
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
    animated: BTreeMap<String, Preview>,
    /// See [`Editor::poses`].
    poses: Poses,
    /// See [`Editor::posed`].
    posed: Posed,
    poser: Option<Arc<dyn Poser>>,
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
            poses: Poses::default(),
            posed: Posed::new(),
            poser: None,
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

    /// The nodes whose clips the viewport shows while the scene is edited, and
    /// where they are.
    pub fn animated(&self) -> &BTreeMap<String, Preview> {
        &self.animated
    }

    /// Lets the viewport show the clip of `node`: playing, held at a time, or
    /// with `None` as the scene has it.
    pub fn animate(&mut self, node: &str, preview: Option<Preview>) {
        match preview {
            Some(preview) => self.animated.insert(node.to_owned(), preview),
            None => self.animated.remove(node),
        };
        self.revision += 1;
    }

    /// What clips show now instead of the values in the scene.
    pub fn posed(&self) -> &Posed {
        &self.posed
    }

    /// Lets `poser` say what clips show ([`Editor::posed`]).
    pub fn set_poser(&mut self, poser: impl Poser + 'static) {
        self.poser = Some(Arc::new(poser));
    }

    /// Whether clips play in the viewport while the scene is edited.
    pub(crate) fn is_playing_clips(&self) -> bool {
        let mut all = self.animated.values();
        all.any(|p| matches!(p, Preview::Since(_)))
    }

    /// Finds out again what clips show, after a change or a while.
    pub(crate) fn pose(&mut self) {
        let posed = match &self.poser {
            Some(poser) if !self.animated.is_empty() => poser.clone().posed(self),
            _ => Posed::new(),
        };
        if posed != self.posed {
            self.poses.own = crate::posed::transforms(self, &posed);
            self.posed = posed;
        }
    }

    /// Whether an action is only tried out ([`Editor::try_out`]).
    #[cfg(feature = "animation")]
    pub(crate) fn is_trying(&self) -> bool {
        self.trying
    }

    /// Opens a document without putting it in front, and returns its path.
    #[cfg(any(feature = "tools", feature = "animation"))]
    pub(crate) fn open_beside(&mut self, path: &str) -> Result<String, String> {
        self.docs.open(&self.assets_root, path, None)
    }

    /// Performs a plugin's action that changes only what is shown, without
    /// a line in the log: many of them come from one drag.
    pub(crate) fn run_quietly(&mut self, request: &ActionRequest) -> Result<Value, String> {
        let handler = self.plugin_actions.get(&request.action);
        let (_, handler) = handler.ok_or_else(|| format!("unknown action '{}'", request.action))?;
        let done = handler.clone()(self, &request.args);
        self.revision += 1;
        self.pose();
        done
    }

    /// Shows what `command` would change, for as long as a field is dragged:
    /// a key of a clip that is held at a time, or else the scene.
    pub(crate) fn try_edit(&mut self, command: EditCommand) -> Result<(), String> {
        if self.docs.end_trial() {
            self.pose();
        }
        let mut commands = vec![command];
        let keyed = (self.poser.clone()).and_then(|poser| poser.keys(self, &mut commands));
        let command = match <[EditCommand; 1]>::try_from(commands) {
            Ok([one]) => Some(one),
            Err(many) if many.is_empty() => None,
            Err(many) => Some(EditCommand::Batch { commands: many }),
        };
        if let Some(Keyed { document, op }) = keyed {
            self.docs.try_out(&document, &op)?;
            self.revision += 1;
            self.pose();
        }
        (self.session.try_out(command.as_ref())).map_err(|e| e.to_string())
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
            self.pose();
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

    /// Changes whenever the scene the viewport shows
    /// (`live_scene().unwrap_or(scene())`) may have changed, so views can
    /// cache what they compute from it.
    pub fn scene_key(&self) -> (u64, u64) {
        (self.scene_epoch, self.session.revision())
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
        if self.docs.end_trial() {
            self.pose();
        }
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
        self.pose();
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

    pub(crate) fn unused_id(&self, base: &str) -> String {
        unused_id(base, |id| self.scene().node(id).is_some())
    }

    pub(crate) fn edit(&mut self, mut commands: Vec<EditCommand>) -> Result<Value, String> {
        let keyed = (self.poser.clone()).and_then(|poser| poser.keys(self, &mut commands));
        if let Some(Keyed { document, op }) = keyed {
            self.edit_document(Some(&document), &op)?;
        }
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
            let mut x = self.poses.local(&id, base.as_ref());
            let parent = xform::parent_world_on(&nodes, &self.poses, node);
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

    /// Where the bones are that nodes with an `OnBone` follow.
    pub fn bones(&self) -> &xform::Bones {
        &self.poses.bones
    }

    /// Where bones and clips have the nodes of the scene.
    pub fn poses(&self) -> &Poses {
        &self.poses
    }

    /// Tells where those bones are (hosts that draw the models), so that
    /// handles are at them and moving a node counts from there.
    pub fn set_bones(&mut self, bones: xform::Bones) {
        if self.poses.bones != bones {
            self.poses.bones = bones;
            self.revision += 1;
        }
    }

    /// Tells the window that something it shows changed, for plugins that
    /// keep their own state.
    pub fn touch(&mut self) {
        self.revision += 1;
    }

    fn bump(&mut self) -> Result<Value, String> {
        self.revision += 1;
        Ok(Value::Null)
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
            A::SceneNew { .. }
            | A::SceneAutosave { .. }
            | A::SceneRecover { .. }
            | A::SceneOpen { .. }
            | A::SceneSave { .. } => self.files_action(action),
            A::AssetClips { .. }
            | A::AssetSheet { .. }
            | A::AssetReferences { .. }
            | A::AssetDelete { .. }
            | A::AssetRename { .. }
            | A::AssetInstance { .. } => self.assets_action(action),
            A::Play { .. }
            | A::Pause { .. }
            | A::Step { .. }
            | A::Stop { .. }
            | A::PlayView { .. }
            | A::PlayFocus { .. }
            | A::PlayState { .. }
            | A::PlayInput { .. } => self.play_action(action),
            A::NodeToCamera { .. }
            | A::CameraSet { .. }
            | A::CameraFocus { .. }
            | A::CameraLook { .. }
            | A::CameraFly { .. }
            | A::CameraSide { .. }
            | A::CameraToNode { .. }
            | A::CameraOrbit { .. }
            | A::CameraPan { .. }
            | A::CameraZoom { .. }
            | A::ViewMode { .. }
            | A::ViewUi { .. }
            | A::ViewLevel { .. }
            | A::GizmoSet { .. }
            | A::NodeHide { .. }
            | A::NodeLock { .. }
            | A::FilterSet { .. }
            | A::AssetsFolder { .. }
            | A::LayoutSet { .. }
            | A::PanelOpen { .. }
            | A::PanelClose { .. }
            | A::PanelMove { .. }
            | A::PanelFloat { .. }
            | A::PanelDock { .. } => self.view_action(action),
            A::Translate { ref ids, .. } | A::Rotate { ref ids, .. } | A::Scale { ref ids, .. } => {
                self.transform_edit(ids.clone(), |_, _, x, parent| {
                    action.transform(x, parent);
                    Ok(())
                })
            }
            A::NodeDrop { ids } => {
                let world = xform::world_transforms_on(self.scene(), &self.poses);
                self.transform_edit(ids, |editor, id, x, parent| {
                    let down = crate::marks::above_ground(editor, &world, id)?;
                    let delta = [0.0, -down, 0.0];
                    A::Translate { ids: None, delta }.transform(x, parent);
                    Ok(())
                })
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
