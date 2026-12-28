//! The menu bar and the right-click menus.
use super::*;

pub(super) fn menus(
    view: ViewMode,
    ui: bool,
    levels: &[(String, String, bool)],
    panels: &[(String, bool)],
    maximized: bool,
    floating: bool,
) -> Vec<Menu> {
    vec![
        file_menu(),
        edit_menu(),
        view_menu(view, ui, levels),
        code_menu(),
        play_menu(),
        window_menu(panels, maximized, floating),
        help_menu(),
    ]
}

fn file_menu() -> Menu {
    let a = act_text;
    Menu::new(
        "File",
        vec![
            MenuItem::new(
                "New scene",
                a(EditorAction::SceneNew {
                    name: "untitled".into(),
                    path: None,
                    discard: false,
                    replace: false,
                }),
            ),
            MenuItem::new("Open scene...", "ui:form:scene.open").shortcut("Ctrl+O"),
            MenuItem::new("Save", a(SAVE)).shortcut("Ctrl+S"),
            MenuItem::new("Save as...", "ui:form:scene.save"),
            MenuItem::new("Save everything", "editor.save"),
            MenuItem::new("Start the game with this scene", "project.main_scene").separated(),
            MenuItem::new("Build finished game", format!("ui:show:{CODE}:build.game")),
            MenuItem::new("Open the finished game's folder", "ui:finished"),
            MenuItem::new("Projects...", "ui:projects").separated(),
            MenuItem::new("Quit", "ui:quit").separated(),
        ],
    )
}

fn edit_menu() -> Menu {
    let a = act_text;
    Menu::new(
        "Edit",
        vec![
            MenuItem::new("Undo", a(EditorAction::Undo {})).shortcut("Ctrl+Z"),
            MenuItem::new("Redo", a(EditorAction::Redo {})).shortcut("Ctrl+Shift+Z"),
            MenuItem::new("Add...", "ui:add")
                .shortcut("Shift+A")
                .icon("add")
                .separated(),
            MenuItem::new("Add inside selection...", "ui:add:inside").shortcut("Ctrl+Shift+A"),
            MenuItem::new("Cut", "ui:cut")
                .shortcut("Ctrl+X")
                .icon("cut")
                .separated(),
            MenuItem::new("Copy", "ui:copy")
                .shortcut("Ctrl+C")
                .icon("copy"),
            MenuItem::new("Paste", "ui:paste")
                .shortcut("Ctrl+V")
                .icon("paste"),
            MenuItem::new("Duplicate", a(EditorAction::NodeDuplicate { ids: None }))
                .shortcut("Ctrl+D"),
            MenuItem::new("Rename", "ui:rename")
                .shortcut("F2")
                .icon("edit"),
            MenuItem::new("Delete", a(EditorAction::NodeDelete { ids: None }))
                .shortcut("Del")
                .icon("delete"),
            MenuItem::new(
                "Save as prefab",
                a(EditorAction::PrefabSave {
                    id: None,
                    path: None,
                    replace: false,
                }),
            )
            .icon("package")
            .separated(),
            MenuItem::new(
                "Open prefab",
                a(EditorAction::PrefabOpen {
                    id: None,
                    path: None,
                }),
            ),
            MenuItem::new("Unpack prefab", a(EditorAction::PrefabUnpack { ids: None })),
            MenuItem::new("Drop to floor", a(EditorAction::NodeDrop { ids: None }))
                .shortcut("End")
                .separated(),
            MenuItem::new(
                "Move to the view's camera",
                a(EditorAction::NodeToCamera { ids: None }),
            ),
            MenuItem::new("Select all", a(EditorAction::SelectAll {}))
                .shortcut("Ctrl+A")
                .separated(),
            MenuItem::new("Select none", a(EditorAction::SelectNone {})).shortcut("Esc"),
            MenuItem::new("Preferences...", "ui:form:preferences.set").separated(),
        ],
    )
}

fn view_menu(view: ViewMode, ui: bool, levels: &[(String, String, bool)]) -> Menu {
    let a = act_text;
    // The level that is shown, if there are several.
    let levels = levels.iter().enumerate().map(|(i, (id, name, shown))| {
        let action = a(EditorAction::ViewLevel { level: id.clone() });
        let item = MenuItem::new(format!("Level: {name}"), action).checked(*shown);
        if i == 0 { item.separated() } else { item }
    });
    let levels: Vec<MenuItem> = levels.collect();
    Menu::new(
        "View",
        [
            vec![
                MenuItem::new(
                    "2D",
                    a(EditorAction::ViewMode {
                        mode: ViewMode::TwoD,
                    }),
                )
                .checked(view == ViewMode::TwoD),
                MenuItem::new(
                    "3D",
                    a(EditorAction::ViewMode {
                        mode: ViewMode::ThreeD,
                    }),
                )
                .checked(view == ViewMode::ThreeD),
                MenuItem::new("Game UI", a(EditorAction::ViewUi { shown: !ui }))
                    .checked(ui)
                    .separated(),
                MenuItem::new(
                    "Focus selection",
                    a(EditorAction::CameraFocus { ids: None }),
                )
                .shortcut("F")
                .separated(),
                MenuItem::new("From the front", a(side(ViewSide::Front)))
                    .shortcut("Num 1")
                    .separated(),
                MenuItem::new("From the back", a(side(ViewSide::Back))).shortcut("Ctrl+Num 1"),
                MenuItem::new("From the right", a(side(ViewSide::Right))).shortcut("Num 3"),
                MenuItem::new("From the left", a(side(ViewSide::Left))).shortcut("Ctrl+Num 3"),
                MenuItem::new("From above", a(side(ViewSide::Top))).shortcut("Num 7"),
                MenuItem::new("From below", a(side(ViewSide::Bottom))).shortcut("Ctrl+Num 7"),
                MenuItem::new(
                    "Look through selection",
                    a(EditorAction::CameraToNode { id: None }),
                )
                .separated(),
                MenuItem::new("Command palette", "ui:palette")
                    .shortcut("Ctrl+Shift+P")
                    .separated(),
                MenuItem::new("Dark theme", "preferences.set theme=dark").separated(),
                MenuItem::new("Light theme", "preferences.set theme=light"),
                MenuItem::new("Midnight theme", "preferences.set theme=midnight"),
            ],
            levels,
        ]
        .concat(),
    )
}

fn code_menu() -> Menu {
    Menu::new(
        "Code",
        vec![
            MenuItem::new("Code editor", format!("ui:tab:{CODE}")),
            MenuItem::new("Terminal", format!("ui:tab:{TERMINAL}")),
            MenuItem::new("New terminal", format!("ui:show:{TERMINAL}:terminal.new")),
            MenuItem::new("Find file", format!("ui:show:{CODE}:code.panel side=files"))
                .shortcut("Ctrl+P")
                .separated(),
            MenuItem::new(
                "Find in project",
                format!("ui:show:{CODE}:code.panel side=search"),
            )
            .shortcut("Ctrl+Shift+F"),
            MenuItem::new(
                "Problems",
                format!("ui:show:{CODE}:code.panel side=problems"),
            ),
            MenuItem::new("Save all", "code.save all=true").separated(),
            MenuItem::new("Format file", "code.format"),
            MenuItem::new("Check (cargo check)", format!("ui:show:{CODE}:build.check")),
            MenuItem::new("Stop building", "build.stop"),
            MenuItem::new("New component...", "ui:form:code.component.new").separated(),
            MenuItem::new("New system...", "ui:form:code.system.new"),
            MenuItem::new("Add field...", "ui:form:code.field.add"),
            MenuItem::new("Rebuild and reopen editor", "editor.reload")
                .shortcut("Ctrl+Shift+R")
                .separated(),
        ],
    )
}

fn play_menu() -> Menu {
    let a = act_text;
    Menu::new(
        "Play",
        vec![
            MenuItem::new("Play", a(EditorAction::Play { process: false })).shortcut("F5"),
            MenuItem::new(
                "Play as separate process",
                a(EditorAction::Play { process: true }),
            ),
            MenuItem::new("Pause", a(EditorAction::Pause {})).shortcut("F6"),
            MenuItem::new("Step", a(EditorAction::Step { ticks: 1 })).shortcut("F7"),
            MenuItem::new("Stop", a(EditorAction::Stop { keep: false })).shortcut("F8"),
            MenuItem::new(
                "Show the game's view",
                a(EditorAction::PlayView {
                    view: PlayView::Game,
                }),
            )
            .separated(),
            MenuItem::new(
                "Show the scene view",
                a(EditorAction::PlayView {
                    view: PlayView::Scene,
                }),
            ),
        ],
    )
}

fn window_menu(panels: &[(String, bool)], maximized: bool, floating: bool) -> Menu {
    let mut window = vec![
        MenuItem::new("Maximize panel", "ui:maximize")
            .shortcut("Ctrl+M")
            .checked(maximized),
        MenuItem::new("Float panel in a window", "ui:float"),
    ];
    if floating {
        window.push(MenuItem::new("Dock floating panels", "ui:dock_all"));
    }
    window.push(MenuItem::new("Reset layout", "ui:reset_layout"));
    for (i, (panel, open)) in panels.iter().enumerate() {
        let item = MenuItem::new(panel.clone(), format!("ui:panel:{panel}")).checked(*open);
        window.push(if i == 0 { item.separated() } else { item });
    }
    Menu::new("Window", window)
}

fn help_menu() -> Menu {
    Menu::new(
        "Help",
        vec![
            MenuItem::new("Guide", "ui:guide"),
            MenuItem::new("Keyboard shortcuts", "ui:shortcuts"),
            MenuItem::new("About Quasar", "ui:about").separated(),
        ],
    )
}

/// What the Assets panel's menu makes: the action (offered if the editor has
/// it), what the menu calls it and the file's name to start from.
const NEW_ASSETS: &[(&str, &str, &str)] = &[
    ("tilemap.new", "New tile map…", "level.tilemap.json"),
    (
        "particles.new",
        "New particle effect…",
        "effect.particles.json",
    ),
    ("material.new", "New material…", "new.material.json"),
    ("shader.new", "New shader…", "new.wgsl"),
    ("graph.new", "New material graph…", "new.shader.json"),
    ("timeline.new", "New clips…", "new.clips.json"),
    ("tree.new", "New behaviour tree…", "new.tree.json"),
];

/// Opens the shader at `path` in the code editor, if it is one.
pub(super) fn edit_shader(editor: &Editor, path: &str) -> Option<ActionRequest> {
    #[cfg(feature = "gui")]
    if path.ends_with(crate::tools::shaders::SUFFIX)
        && editor.actions().iter().any(|a| a.name == "code.open")
    {
        let file = crate::tools::shaders::file_of(editor, path);
        return Some(ActionRequest::new("code.open", json!({ "path": file })));
    }
    let _ = (editor, path);
    None
}

impl Workbench {
    /// The menu bar.
    pub(super) fn build_menus(
        &mut self,
        ui: &mut Ui,
        root: NodeId,
        editor: &Editor,
        parts: &mut Parts,
        measure: &dyn TextMeasure,
    ) {
        let (rect, old) = (self.rect, &self.ui);
        let menu_row = Rect::new(rect.x, rect.y, rect.width, MENU_HEIGHT);
        let bar = add(
            ui,
            root,
            hstack(2.0, Edges::new(4.0, 0.0, 4.0, 0.0)),
            self.placed(menu_row),
        );
        let state = editor.state();
        let mut all_panels: Vec<String> = PANELS.iter().map(|p| (*p).to_owned()).collect();
        for p in &editor.plugins().panels {
            if !all_panels.contains(&p.title) {
                all_panels.push(p.title.clone());
            }
        }
        let panel_items: Vec<(String, bool)> = all_panels
            .into_iter()
            .map(|p| {
                let open = self.dock.is_open(&p);
                (p, open)
            })
            .collect();
        let scene = editor.live_scene().unwrap_or(editor.scene());
        let mut levels: Vec<(String, String, bool)> = Vec::new();
        for (id, name) in view::levels(scene) {
            if levels.is_empty() {
                levels.push((String::new(), "main".into(), state.level.is_none()));
            }
            let shown = state.level.as_deref() == Some(id);
            levels.push((id.to_owned(), name.to_owned(), shown));
        }
        self.menubar.menus = menus(
            state.camera.mode,
            !state.hide_ui,
            &levels,
            &panel_items,
            self.dock.maximized().is_some(),
            !self.dock.floating().is_empty(),
        );
        let _ = self.menubar.build(
            ui,
            bar,
            MENU_HEIGHT,
            measure,
            Some(&|n: NodeId| {
                old.layout_entries()
                    .iter()
                    .find(|e| e.id == n)
                    .map(|e| e.rect)
            }),
        );
        for (menu, node) in self.menubar.menus.iter().zip(self.menubar.title_nodes()) {
            parts.named.push((format!("menu:{}", menu.title), *node));
        }
    }

    /// Opens a popup menu under `anchor`, or above it when there is no room
    /// below.
    pub(super) fn open_menu_near(&mut self, items: Vec<MenuItem>, anchor: Rect) {
        let anchor = Rect::new(anchor.x, anchor.y - 2.0, anchor.width, anchor.height + 4.0);
        self.context = Some(ContextMenu::beside(items, anchor));
        self.popup_in = self.current_float;
        self.generation += 1;
    }

    /// Where a popup menu item is on screen (for tests and agents that drive
    /// the window by pointer).
    pub fn menu_item_point(&self, label: &str) -> Option<Vec2> {
        let items = &self.context.as_ref()?.items;
        let index = items.iter().position(|item| item.label == label)?;
        let item = ActionId::new(quasar_ui::menu::MENU_ACTION_BASE | index as u64);
        let is_item = |id| match self.ui.node(id).map(|node| &node.widget) {
            Some(Widget::Button { action, .. }) => *action == Some(item),
            _ => false,
        };
        let entry = self.ui.layout_entries().iter().find(|e| is_item(e.id))?;
        Some(Vec2::new(
            entry.rect.x + 35.0,
            entry.rect.y + entry.rect.height / 2.0,
        ))
    }

    /// Opens the menu of an asset, or that of the open folder.
    pub(super) fn open_asset_menu(&mut self, editor: &Editor, index: Option<usize>, at: Vec2) {
        let ask = |request: ActionRequest| {
            let request = serde_json::to_string(&request).expect("requests serialize");
            format!("ui:ask:{request}")
        };
        let mut items = Vec::new();
        if let Some(item) = index.and_then(|i| self.asset_items.get(i)) {
            let path = &item.path;
            if item.folder {
                let path = path.clone();
                let open = act_text(EditorAction::AssetsFolder { path });
                items.push(MenuItem::new("Open", open));
            } else if item.scene {
                let file = editor.assets_root().join(path).display().to_string();
                let open = act_text(EditorAction::SceneOpen {
                    path: file,
                    discard: false,
                });
                items.push(MenuItem::new("Open scene", open));
            }
            if editor.documents().kind_of(path).is_some() {
                let open = ActionRequest::new("doc.open", json!({ "path": path }));
                let open = serde_json::to_string(&open).expect("requests serialize");
                items.push(MenuItem::new("Edit", open));
            }
            if let Some(open) = edit_shader(editor, path) {
                let open = serde_json::to_string(&open).expect("requests serialize");
                items.push(MenuItem::new("Edit", open));
            }
            if crate::assets::is_sound(path)
                && editor.actions().iter().any(|a| a.name == "sound.play")
            {
                let play = ActionRequest::new("sound.play", json!({ "path": path }));
                let play = serde_json::to_string(&play).expect("requests serialize");
                items.push(MenuItem::new("Listen", play));
            }
            if Placeable::of(path).is_some() {
                items.push(MenuItem::new("Add to scene", "ui:instance"));
            }
            #[cfg(feature = "tools")]
            if crate::assets::is_picture(path) {
                let file = editor.assets_root().join(path);
                let unit = editor.pictures().pixels_per_unit.map(|u| u.get());
                let [width, height] = crate::assets::guess_frame(&file, unit);
                let args = json!({"path": path, "width": width, "height": height});
                let cut = ask(ActionRequest::new("asset.sheet", args));
                items.push(MenuItem::new("Cut into frames…", cut));
            }
            let rename = ActionRequest::new("asset.rename", json!({"from": path, "to": path}));
            let rename = MenuItem::new("Rename or move…", ask(rename));
            items.push(if items.is_empty() {
                rename
            } else {
                rename.separated()
            });
            if !item.folder {
                items.push(MenuItem::new("Find uses", "ui:uses"));
                let path = path.clone();
                let delete = act_text(EditorAction::AssetDelete { path });
                items.push(MenuItem::new("Delete", delete));
            }
        }
        let folder = editor.state().asset_folder.trim_matches('/');
        let mut first = true;
        for (action, label, file) in NEW_ASSETS {
            if editor.actions().iter().any(|a| a.name == *action) {
                let path = match folder {
                    "" => (*file).to_owned(),
                    folder => format!("{folder}/{file}"),
                };
                let args = json!({"path": path, "node": null});
                let new = ask(ActionRequest::new(*action, args));
                let item = MenuItem::new(*label, new);
                items.push(if first { item.separated() } else { item });
                first = false;
            }
        }
        items.push(MenuItem::new("Refresh", "ui:refresh_assets"));
        self.context = Some(ContextMenu::new(items, at));
        self.generation += 1;
    }
}
