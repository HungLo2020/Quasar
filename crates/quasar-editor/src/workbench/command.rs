//! What the buttons and menu items do.
use super::*;

pub(super) const COMMAND_BASE: u64 = 0x5745_0000_0000; // "WE"

/// Something a button or menu item does.
#[derive(Clone, Debug)]
pub(super) enum Command {
    Act(ActionRequest),
    Tab(String),
    /// Closes an open panel or reopens a closed one (`ui:panel:NAME`).
    TogglePanel(String),
    /// Maximizes the viewport's (or the hovered panel's) stack, or restores.
    Maximize,
    /// Floats the panel last under the pointer in a window of its own.
    Float,
    /// Puts every floating panel back in the main window.
    DockAll,
    /// Opens the list of things to add, to the scene or into the selection.
    Add {
        inside: bool,
    },
    Rename,
    Copy,
    Cut,
    Paste,
    /// Opens the list of components the selected node can add.
    AddComponent,
    /// Opens the menu of the running game's states.
    PlayStates,
    AddComponentNamed(String),
    RemoveComponent(String),
    CopyComponent(String),
    Instance,
    AssetsUp,
    RefreshAssets,
    RenameAsset,
    AssetReferences,
    ResetLayout,
    Palette,
    /// Opens the palette with a command line to finish (`ui:palette:LINE`).
    PaletteWith(String),
    /// Opens a form for an action's arguments (`ui:form:ACTION`).
    Form(String),
    /// The same, filled in with the arguments the request has
    /// (`ui:ask:REQUEST`).
    Ask(ActionRequest),
    FormSubmit,
    FormCancel,
    /// Shows a panel, then performs the request (`ui:show:PANEL:REQUEST`).
    ShowAct(String, ActionRequest),
    Quit,
    /// Shows the list of projects.
    Projects,
    /// Shows the guide.
    Guide,
    /// Shows the finished game's folder.
    Finished,
    /// Opens or closes what Help shows.
    Help(Option<Help>),
    /// An answer to the question about unsaved work.
    Leave(Answer),
    /// Decides later which version of a file stays.
    CloseConflict,
}

/// Saves the scene to its file.
pub(super) const SAVE: EditorAction = EditorAction::SceneSave {
    path: None,
    force: false,
    replace: false,
};

impl Command {
    /// Menu items carry commands as text.
    pub(super) fn from_text(text: &str) -> Option<Self> {
        match text {
            "ui:quit" => Some(Self::Quit),
            "ui:projects" => Some(Self::Projects),
            "ui:finished" => Some(Self::Finished),
            "ui:guide" => Some(Self::Guide),
            "ui:shortcuts" => Some(Self::Help(Some(Help::Shortcuts))),
            "ui:about" => Some(Self::Help(Some(Help::About))),
            "ui:reset_layout" => Some(Self::ResetLayout),
            "ui:add" => Some(Self::Add { inside: false }),
            "ui:add:inside" => Some(Self::Add { inside: true }),
            "ui:rename" => Some(Self::Rename),
            "ui:copy" => Some(Self::Copy),
            "ui:cut" => Some(Self::Cut),
            "ui:paste" => Some(Self::Paste),
            "ui:maximize" => Some(Self::Maximize),
            "ui:float" => Some(Self::Float),
            "ui:dock_all" => Some(Self::DockAll),
            t if t.starts_with("ui:panel:") => {
                Some(Self::TogglePanel(t["ui:panel:".len()..].to_owned()))
            }
            "ui:instance" => Some(Self::Instance),
            "ui:uses" => Some(Self::AssetReferences),
            "ui:refresh_assets" => Some(Self::RefreshAssets),
            "ui:palette" => Some(Self::Palette),
            t if t.starts_with("ui:palette:") => {
                Some(Self::PaletteWith(t["ui:palette:".len()..].to_owned()))
            }
            t if t.starts_with("ui:show:") => {
                let (panel, line) = t["ui:show:".len()..].split_once(':')?;
                let request = ActionRequest::parse_command(line).ok()?;
                Some(Self::ShowAct(panel.to_owned(), request))
            }
            t if t.starts_with("ui:tab:") => Some(Self::Tab(t["ui:tab:".len()..].to_owned())),
            t if t.starts_with("ui:ask:") => {
                let request = ActionRequest::parse_command(&t["ui:ask:".len()..]).ok()?;
                Some(Self::Ask(request))
            }
            t if t.starts_with("ui:form:") => Some(Self::Form(t["ui:form:".len()..].to_owned())),
            t if t.starts_with("ui:remove_component:") => Some(Self::RemoveComponent(
                t["ui:remove_component:".len()..].to_owned(),
            )),
            t if t.starts_with("ui:copy_component:") => Some(Self::CopyComponent(
                t["ui:copy_component:".len()..].to_owned(),
            )),
            t if t.starts_with("ui:add_component:") => Some(Self::AddComponentNamed(
                t["ui:add_component:".len()..].to_owned(),
            )),
            _ => ActionRequest::parse_command(text).ok().map(Self::Act),
        }
    }
}

pub(super) fn as_text(value: &impl serde::Serialize) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub(super) fn act(action: EditorAction) -> Command {
    Command::Act(action.into())
}

pub(super) fn act_text(action: EditorAction) -> String {
    serde_json::to_string(&ActionRequest::from(action)).expect("requests serialize")
}

pub(super) fn side(side: ViewSide) -> EditorAction {
    EditorAction::CameraSide { side }
}

pub(super) fn gizmo_mode(mode: GizmoMode) -> EditorAction {
    EditorAction::GizmoSet {
        mode: Some(mode),
        space: None,
        snap: None,
    }
}

/// Whether a request shows a file in the code editor (so its tab comes to
/// the front).
pub(super) fn opens_code(request: &ActionRequest) -> bool {
    match request.action.as_str() {
        "code.open" | "code.definition" => true,
        "code.component.new" | "code.system.new" => request.args["open"].as_bool() != Some(false),
        _ => false,
    }
}

impl Workbench {
    pub(super) fn run(&mut self, editor: &mut Editor, command: Command) {
        match command {
            Command::Act(mut request) => {
                // A panel's "Add to scene": where the person looks.
                let instance = request.action == "asset.instance";
                if instance && request.args.get("at").is_none() {
                    request.args["at"] = json!(Self::looked_at(editor));
                }
                self.perform(editor, request);
            }
            Command::Tab(panel) => self.show_panel(editor, &panel),
            Command::TogglePanel(panel) => {
                if self.dock.is_open(&panel) {
                    if self.dock.close(&panel) {
                        self.commit_layout(editor);
                    }
                } else if self.dock.show(&panel) {
                    self.commit_layout(editor);
                }
            }
            Command::Maximize => {
                let panel = self
                    .dock
                    .maximized()
                    .map(str::to_owned)
                    .or_else(|| self.focused_panel());
                if let Some(panel) = panel {
                    self.dock.toggle_maximize(&panel);
                    self.generation += 1;
                }
            }
            Command::Float => {
                let panel = self
                    .last_panel
                    .clone()
                    .filter(|p| p != VIEWPORT && self.dock.layout().in_tree(p))
                    .or_else(|| {
                        self.dock
                            .frame()
                            .stacks
                            .iter()
                            .filter_map(|s| s.active.clone())
                            .find(|p| p != VIEWPORT)
                    });
                match panel {
                    Some(panel) => {
                        let size = self
                            .dock
                            .frame()
                            .stack_of(&panel)
                            .map_or(FLOAT_SIZE, |s| (s.rect.width, s.rect.height));
                        let rect = self
                            .screen
                            .map(|m| [m.x + (m.width - size.0) / 2.0, m.y + 80.0, size.0, size.1]);
                        self.float_panel(editor, &panel, rect);
                    }
                    None => self.status = "no panel to float".into(),
                }
            }
            Command::DockAll => {
                let ids: Vec<u32> = self.dock.floating().iter().map(|f| f.id).collect();
                for id in ids {
                    self.dock.dock_back(id);
                }
                self.commit_layout(editor);
            }
            Command::ResetLayout => {
                self.dock.set_layout(default_layout_for(editor));
                self.commit_layout(editor);
            }
            Command::Palette => self.open_palette(),
            Command::Form(action) => {
                self.open_form(editor, &action);
            }
            Command::Ask(request) => {
                self.open_form(editor, &request.action);
                if let (Some(form), Some(args)) = (&mut self.form, request.args.as_object()) {
                    form.fill(args);
                }
            }
            Command::FormSubmit => self.submit_form(editor),
            Command::FormCancel => {
                self.form = None;
                self.after_save = None;
                self.generation += 1;
            }
            Command::PaletteWith(line) => {
                self.palette = Some(line);
                self.generation += 1;
            }
            Command::ShowAct(panel, request) => {
                self.show_panel(editor, &panel);
                // "Find file" and "Find in project" are for typing at once.
                match request.args["side"].as_str() {
                    Some("files") => self.code.focus_find(false),
                    Some("search") => self.code.focus_find(true),
                    _ => {}
                }
                self.generation += 1;
                self.perform(editor, request);
            }
            Command::Quit => self.leave(editor, Leaving::Quit),
            Command::Projects => self.out.projects = true,
            Command::Guide => {
                self.out.page = Some(GUIDE.into());
                self.status = format!("The guide is at {GUIDE}");
                self.generation += 1;
            }
            Command::Finished => {
                let dist = editor.project_root().map(|root| root.join("dist"));
                let built = editor.extension::<crate::code::CodeWorkspace>();
                let folder = built.and_then(|ws| ws.built.clone()).or(dist);
                self.status = match folder.filter(|f| f.is_dir()) {
                    Some(folder) => {
                        let text = folder.display().to_string();
                        self.out.page = Some(text.clone());
                        format!("The finished game is in {text}")
                    }
                    None => "No finished game yet: Build finished game makes one".into(),
                };
                self.generation += 1;
            }
            Command::Help(help) => {
                self.help = help;
                self.generation += 1;
            }
            Command::Leave(answer) => self.answer(editor, answer),
            Command::CloseConflict => self.close_conflict(),
            Command::Add { inside } => self.open_add(editor, inside),
            Command::Rename => self.begin_rename(editor),
            Command::Copy => {
                self.copy_nodes(editor);
            }
            Command::Cut => {
                if self.copy_nodes(editor) {
                    self.perform_action(editor, EditorAction::NodeDelete { ids: None });
                }
            }
            Command::Paste => self.paste_nodes(editor),
            Command::AddComponent => {
                if editor.state().primary().is_some() {
                    self.open_components();
                }
            }
            Command::CopyComponent(component) => self.copy_component(editor, &component),
            Command::PlayStates => {
                let states = editor.play_states();
                let Some(anchor) = self.part("button:State").filter(|_| !states.is_empty()) else {
                    return;
                };
                let name = |s: &PlayStates, state: &str| match states.len() {
                    1 => state.to_owned(),
                    _ => format!("{}::{state}", s.kind),
                };
                let mut items = Vec::new();
                for s in states {
                    for (i, state) in s.all.iter().enumerate() {
                        let only = s.now.len() == 1 && s.now[0] == *state;
                        let name = name(s, state);
                        let action = act_text(EditorAction::PlayState {
                            set: Some(name.clone()),
                            push: None,
                            leave: None,
                        });
                        let item = MenuItem::new(name, action).checked(only);
                        items.push(if i == 0 && !items.is_empty() {
                            item.separated()
                        } else {
                            item
                        });
                    }
                }
                // On top of the one below, as a pause is.
                let mut first = true;
                for s in states {
                    for state in s.all.iter().filter(|a| s.now.first() != Some(a)) {
                        let there = s.now.contains(state);
                        let name = name(s, state);
                        let action = act_text(EditorAction::PlayState {
                            set: None,
                            push: (!there).then(|| name.clone()),
                            leave: there.then(|| name.clone()),
                        });
                        let item = MenuItem::new(format!("On top: {name}"), action).checked(there);
                        items.push(if std::mem::take(&mut first) {
                            item.separated()
                        } else {
                            item
                        });
                    }
                }
                self.open_menu_near(items, anchor);
            }
            Command::AddComponentNamed(component) => self.add_component(editor, &component),
            Command::RemoveComponent(component) => {
                let has = |id: &String| {
                    let node = editor.scene().node(id);
                    node.is_some_and(|n| n.components.contains_key(&component))
                };
                let ids = editor.state().selection.iter().filter(|id| has(id));
                let each = ids.map(|id| EditCommand::RemoveComponent {
                    id: id.clone(),
                    component: component.clone(),
                });
                self.perform_edits(editor, each.collect());
            }
            Command::Instance => {
                let Some(item) = self.asset_items.get(self.asset_index).cloned() else {
                    return;
                };
                if item.folder {
                    self.status = "choose a model, picture or scene to add".into();
                    self.generation += 1;
                    return;
                }
                if !self.placeable(&item) {
                    return;
                }
                let parent = editor.state().primary().map(str::to_owned);
                // Where the person looks, if it goes under no node.
                let at = Self::looked_at(editor).filter(|_| parent.is_none());
                self.perform_action(
                    editor,
                    EditorAction::AssetInstance {
                        path: item.path,
                        id: None,
                        parent,
                        at,
                    },
                );
            }
            Command::RefreshAssets => {
                self.assets_dirty = true;
                self.generation += 1;
            }
            Command::RenameAsset => {
                let Some(item) = self.asset_items.get(self.asset_index).cloned() else {
                    return;
                };
                let text = self.text_of(self.parts.rename).trim().to_owned();
                if let Some(input) = self.parts.rename {
                    self.ui.set_edited(input, false);
                }
                if text.is_empty() {
                    self.status = "type the new name first".into();
                    self.generation += 1;
                    return;
                }
                // A bare name stays in the same folder.
                let to = match (text.contains('/'), item.path.rsplit_once('/')) {
                    (false, Some((dir, _))) => format!("{dir}/{text}"),
                    _ => text,
                };
                self.perform_action(
                    editor,
                    EditorAction::AssetRename {
                        from: item.path,
                        to,
                    },
                );
            }
            Command::AssetReferences => {
                let Some(item) = self.asset_items.get(self.asset_index).cloned() else {
                    return;
                };
                let path = item.path.clone();
                self.perform_action(editor, EditorAction::AssetReferences { path });
                if let Some((_, Ok(uses))) = self.out.performed.last() {
                    let open = uses["open"].as_array().map_or(0, Vec::len);
                    let files = uses["files"].as_array().map_or(0, Vec::len);
                    self.status = format!(
                        "{}: {open} in this scene, used by {files} other scene files",
                        item.path
                    );
                    self.generation += 1;
                }
            }
            Command::AssetsUp => {
                let folder = editor.state().asset_folder.clone();
                let up = folder.rsplit_once('/').map_or("", |(a, _)| a).to_owned();
                self.perform_action(editor, EditorAction::AssetsFolder { path: up });
            }
        }
    }
}
