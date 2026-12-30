//! The Assets panel, and what dropping an asset does.
use super::*;

/// Image IDs of asset thumbnails start here.
pub const THUMB_BASE: u64 = 0x5448_0000_0000; // "TH"

/// One entry of the asset panel: a folder or a file.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct AssetItem {
    pub(super) path: String,
    pub(super) folder: bool,
    pub(super) scene: bool,
    /// Width and height of a picture.
    pub(super) size: Option<(u32, u32)>,
}

/// What the Assets panel shows for a file without a picture: `sprites` for
/// `hero.sprites.json`, `wav` for `jump.wav`.
fn badge_of(name: &str) -> String {
    let mut parts = name.rsplit('.');
    let last = parts.next().unwrap_or_default().to_ascii_lowercase();
    match (last.as_str(), parts.next(), parts.next()) {
        ("json", Some(kind), Some(_)) => kind.to_ascii_lowercase(),
        (_, None, _) => "file".into(),
        _ => last,
    }
}

/// Around the picture of a [`PanelItem::Image`]; shows whether it is on.
pub(super) const TILE_EDGE: f32 = 2.0;
/// The height of the text under one.
pub(super) const TILE_LABEL: f32 = 14.0;

pub(super) fn asset_items(browser: &AssetBrowser, folder: &str) -> Vec<AssetItem> {
    let prefix = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for e in browser.entries() {
        let Some(rest) = e.path.strip_prefix(&prefix) else {
            continue;
        };
        match rest.split_once('/') {
            Some((sub, _)) => {
                let path = format!("{prefix}{sub}");
                if !folders.iter().any(|f: &AssetItem| f.path == path) {
                    folders.push(AssetItem {
                        path,
                        folder: true,
                        scene: false,
                        size: None,
                    });
                }
            }
            None => files.push(AssetItem {
                size: crate::assets::is_picture(&e.path)
                    .then(|| crate::assets::picture_size(&browser.root().join(&e.path)))
                    .flatten(),
                path: e.path.clone(),
                folder: false,
                scene: e.scene,
            }),
        }
    }
    folders.extend(files);
    folders
}

/// The edit that makes `id` of the material `file`: if that is a material
/// or a shader, and the node is a mesh.
fn made_of(editor: &Editor, id: &str, file: &str) -> Option<EditorAction> {
    let node = editor.scene().node(id)?;
    node.components.get("Mesh")?;
    let edit = match Placeable::of(file)? {
        // The rest of the material stays.
        Placeable::Shader if node.components.contains_key("Material") => EditCommand::SetField {
            address: format!("{id}:Material.shader"),
            value: json!(file),
        },
        kind => EditCommand::SetComponent {
            id: id.to_owned(),
            component: "Material".into(),
            value: match kind {
                Placeable::Material => json!({ "file": file }),
                Placeable::Shader => json!({ "shader": file }),
                _ => return None,
            },
        },
    };
    Some(EditorAction::Edit(edit))
}

/// How large the tile of an asset is.
const TILE: (f32, f32) = (84.0, 96.0);

pub(super) fn assets_panel(
    ui: &mut Ui,
    content: NodeId,
    editor: &Editor,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    s: PanelState<'_>,
) {
    let row = s.row;
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let state = editor.state();
    let root_changed = s
        .browser
        .as_ref()
        .is_some_and(|b| b.root() != editor.assets_root());
    let folder = state.asset_folder.trim_matches('/');
    let mut stale = s.asset_folder.as_deref() != Some(folder);
    if s.browser.is_none() || root_changed {
        *s.browser = Some(AssetBrowser::new(editor.assets_root()));
        stale = true;
    } else if *s.assets_dirty
        && let Some(b) = s.browser.as_mut()
    {
        b.refresh();
        stale = true;
    }
    *s.assets_dirty = false;
    if stale {
        let browser = s.browser.as_ref().expect("browser");
        *s.asset_items = asset_items(browser, folder);
        *s.asset_folder = Some(folder.to_owned());
    }
    let tools = add(ui, content, hstack(4.0, Edges::ZERO), line);
    for (name, text, command) in [
        ("Up", "↑", Command::AssetsUp),
        ("Refresh", "↻", Command::RefreshAssets),
    ] {
        let a = cmd(parts, command);
        let b = add(ui, tools, button(text, a), fixed(30.0, row));
        flat_button(ui, b);
        parts.named.push((format!("button:{name}"), b));
    }
    let shown = if folder.is_empty() {
        "assets".to_owned()
    } else {
        format!("assets / {}", folder.replace('/', " / "))
    };
    add(
        ui,
        tools,
        label(&shown, TextStyle::Small),
        LayoutItem::fill().with_align(quasar_ui::Align::Center),
    );
    *s.asset_index = (*s.asset_index).min(s.asset_items.len().saturating_sub(1));
    let columns = ((s.width - 12.0) / (TILE.0 + 4.0)).floor().max(1.0) as u32;
    let grid = add(
        ui,
        content,
        Widget::Panel {
            layout: PanelLayout::Grid { columns, gap: 4.0 },
            padding: Edges::ZERO,
            clip: true,
            scrollable: true,
        },
        LayoutItem::fill(),
    );
    let _ = ui.set_key(grid, Some(format!("scroll:{ASSETS}:{folder}")));
    parts.assets = Some(grid);
    if s.asset_items.is_empty() {
        let hint = if folder.is_empty() {
            "No assets yet: files you put in the assets folder show here."
        } else {
            "This folder is empty."
        };
        add(
            ui,
            grid,
            Widget::wrapped_label(UiText::literal(hint), TextStyle::Dim, None),
            fixed((s.width - 16.0).max(80.0), row * 2.0),
        );
    }
    for (i, item) in s.asset_items.iter().enumerate() {
        let on = i == *s.asset_index;
        let tile = asset_tile(ui, grid, item, on, s.thumbs);
        parts.asset_tiles.push((tile, i));
        parts.named.push((format!("asset:{}", item.path), tile));
    }
    // What to do with the selected asset.
    let selected = s.asset_items.get(*s.asset_index);
    let name = selected.map_or("", |i| i.path.rsplit('/').next().unwrap_or(&i.path));
    let tools = add(ui, content, hstack(4.0, Edges::ZERO), line);
    let rename = add(
        ui,
        tools,
        text_input("", &format!("Rename {name} to…")),
        LayoutItem::fill(),
    );
    parts.rename = Some(rename);
    parts.named.push(("input:rename".into(), rename));
    let a = cmd(parts, Command::RenameAsset);
    let b = add(ui, tools, button("Rename", a), fixed(66.0, row));
    parts.named.push(("button:Rename".into(), b));
    let tools = add(ui, content, hstack(4.0, Edges::ZERO), line);
    let inst = cmd(parts, Command::Instance);
    let b = add(ui, tools, button("Add to scene", inst), LayoutItem::fill());
    accent_button(ui, b);
    parts.named.push(("button:Instance".into(), b));
    let a = cmd(parts, Command::AssetReferences);
    let b = add(ui, tools, button("Find uses", a), fixed(84.0, row));
    parts.named.push(("button:References".into(), b));
}

/// An asset's picture, or the kind of file it is, over its name.
fn asset_tile(
    ui: &mut Ui,
    grid: NodeId,
    item: &AssetItem,
    on: bool,
    thumbs: &mut BTreeMap<String, u64>,
) -> NodeId {
    let tile = add(
        ui,
        grid,
        vstack(2.0, Edges::all(4.0)),
        fixed(TILE.0, TILE.1),
    );
    let _ = ui.set_pointer_events(tile, true);
    let _ = ui.set_style(
        tile,
        Some(NodeStyle {
            background: Some(if on {
                ui.theme().selection
            } else {
                ui.theme().panel_alt
            }),
            border: None,
            radius: 4.0,
            ..NodeStyle::default()
        }),
    );
    let name = item.path.rsplit('/').next().unwrap_or(&item.path);
    let mut image = || {
        let next = THUMB_BASE + thumbs.len() as u64;
        *thumbs.entry(item.path.clone()).or_insert(next)
    };
    if crate::assets::is_picture(name) {
        let id = image();
        // In its own proportions, in the middle.
        let room = (TILE.0 - 8.0, 64.0);
        let (w, h) = item.size.unwrap_or((1, 1));
        let scale = (room.0 / w as f32).min(room.1 / h as f32);
        let size = Vec2::new(w as f32 * scale, h as f32 * scale);
        let mut place = fixed(size.x, size.y);
        place.margin = Edges {
            left: (room.0 - size.x) / 2.0,
            top: (room.1 - size.y) / 2.0,
            right: 0.0,
            bottom: (room.1 - size.y) / 2.0,
        };
        add(
            ui,
            tile,
            Widget::Image {
                image: id,
                source: None,
                size,
                tint: Color::WHITE,
            },
            place,
        );
    } else {
        let (badge, color) = if item.folder {
            ("folder".to_owned(), Color::rgb(170, 140, 70))
        } else if item.scene {
            ("scene".to_owned(), Color::rgb(70, 120, 180))
        } else {
            (badge_of(name), Color::rgb(80, 88, 104))
        };
        let place = fixed(TILE.0 - 8.0, 64.0);
        #[cfg(feature = "gui")]
        let drawn = !item.folder && crate::asset_pictures::is_drawn(name);
        #[cfg(not(feature = "gui"))]
        let drawn = false;
        let holder = if drawn {
            add(ui, tile, layers(), place)
        } else {
            tile
        };
        let node = add(ui, holder, label(&badge, TextStyle::Body), place);
        let _ = ui.set_style(
            node,
            Some(NodeStyle {
                background: Some(color),
                border: None,
                radius: 3.0,
                ..NodeStyle::default()
            }),
        );
        // Covers the name of its kind once it is there.
        if drawn {
            let picture = Widget::Image {
                image: image(),
                source: None,
                size: Vec2::new(TILE.0 - 8.0, 64.0),
                tint: Color::WHITE,
            };
            add(ui, holder, picture, place);
        }
    }
    add(
        ui,
        tile,
        label(name, TextStyle::Small),
        fixed(TILE.0 - 8.0, 18.0),
    );
    tile
}

impl Workbench {
    /// The path of the asset that is being dragged (for drawing its label).
    pub fn asset_drag(&self) -> Option<&str> {
        match &self.drag {
            Some(Drag::Asset {
                index,
                active: true,
                ..
            }) => self.asset_items.get(*index).map(|i| i.path.as_str()),
            _ => None,
        }
    }

    /// Image IDs and files of the thumbnails the asset panel shows: the
    /// host loads each into its renderer (`UiRenderer::set_texture`).
    pub fn thumbnails(&self, editor: &Editor) -> Vec<(u64, std::path::PathBuf)> {
        self.thumbs
            .iter()
            .filter(|(path, _)| crate::assets::is_picture(path))
            .map(|(path, id)| (*id, editor.assets_root().join(path)))
            .collect()
    }

    /// Image IDs and asset paths of the models, prefabs and other things
    /// that the asset panel shows a picture of when the host has drawn one
    /// ([`crate::asset_pictures`]).
    #[cfg(feature = "gui")]
    pub fn drawn_thumbnails(&self) -> Vec<(u64, String)> {
        let drawn = |path: &String| crate::asset_pictures::is_drawn(path);
        let all = self.asset_items.iter().filter(|i| !i.folder);
        all.filter(|i| drawn(&i.path))
            .filter_map(|i| Some((*self.thumbs.get(&i.path)?, i.path.clone())))
            .collect()
    }

    /// Whether the main window (`float` `None`) or a floating one shows the
    /// Assets panel.
    pub fn shows_assets(&self, float: Option<u32>) -> bool {
        let parts = match float {
            None => Some(&self.parts),
            Some(id) => self.floats.iter().find(|f| f.id == id).map(|f| &f.parts),
        };
        parts.is_some_and(|p| p.assets.is_some())
    }

    /// Rescans the asset folder (after files changed on disk).
    pub fn refresh_assets(&mut self) {
        self.assets_dirty = true;
        self.generation += 1;
    }

    /// Drops the asset `index` at window point `p`: a scene into the
    /// viewport (at the ground point) or onto a tree row (as its child),
    /// any asset onto an inspector asset or text field.
    pub(super) fn drop_asset(&mut self, editor: &mut Editor, index: usize, p: [f32; 2]) {
        let Some(item) = self.asset_items.get(index).cloned() else {
            return;
        };
        if item.folder {
            return;
        }
        let point = Vec2::new(p[0], p[1]);
        if let Some(view) = self.view(editor)
            && view.rect.contains(point)
        {
            if self.placeable(&item) {
                let world = self.world(editor);
                let hidden = &editor.state().hidden;
                let below = crate::marks::meets(editor, &world, view.ray(p), hidden)
                    .filter(|_| view.mode == ViewMode::ThreeD);
                let made = below.and_then(|(_, id)| made_of(editor, &id, &item.path));
                let action = made.unwrap_or_else(|| EditorAction::AssetInstance {
                    at: self.landing(editor, &view, p, &item.path),
                    path: item.path,
                    id: None,
                    parent: None,
                });
                self.perform_action(editor, action);
            }
            return;
        }
        if let Some(tree) = self.part("tree")
            && tree.contains(point)
        {
            if self.placeable(&item) {
                let h = self.theme.row_height * self.scale;
                let row = ((p[1] - tree.y) / h).floor().max(0.0) as usize + self.tree_scroll();
                let parent = self.tree_rows.get(row).map(|r| r.id.clone());
                let made = parent
                    .as_deref()
                    .and_then(|id| made_of(editor, id, &item.path));
                let action = made.unwrap_or(EditorAction::AssetInstance {
                    path: item.path,
                    id: None,
                    parent,
                    at: None,
                });
                self.perform_action(editor, action);
            }
            return;
        }
        let field = self.parts.grids.iter().find_map(|g| {
            g.rows().find_map(|r| {
                let node = g.editor_node(&r.path)?;
                self.node_rect(node)?
                    .contains(point)
                    .then(|| (r.path.clone(), r.value.clone()))
            })
        });
        let Some((address, value)) = field else {
            return;
        };
        if self.parts.fields.contains_key(&address)
            && matches!(value, PropertyValue::Asset(_))
            && inspector::file_fits(&address, &item.path)
        {
            let file = PropertyValue::Asset(item.path);
            self.change_property(editor, &PropertyChange::new(address, file, true));
            return;
        }
        let edit = Some(()).filter(|()| !self.parts.fields.contains_key(&address));
        match edit.and_then(|()| asset_edit(editor, &address, &value, &item.path)) {
            Some((address, value)) => {
                self.perform_action(
                    editor,
                    EditorAction::Edit(EditCommand::SetField { address, value }),
                );
            }
            None => {
                let field = address.rsplit(':').next().unwrap_or(&address);
                self.status = format!("{field} doesn't take a file");
                self.generation += 1;
            }
        }
    }

    /// Whether the asset can be added to the scene; says why not.
    fn placeable(&mut self, item: &AssetItem) -> bool {
        let ok = Placeable::of(&item.path).is_some();
        if !ok {
            self.status = format!(
                "{} can't be added to the scene (models, pictures, sprite sheets, tile maps, effects, materials and scenes can)",
                item.path
            );
            self.generation += 1;
        }
        ok
    }

    /// Adds the selected asset to the scene.
    pub(super) fn add_asset(&mut self, editor: &mut Editor) {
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

    /// Renames the selected asset to what was typed.
    pub(super) fn rename_asset(&mut self, editor: &mut Editor) {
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

    /// Counts where the selected asset is used.
    pub(super) fn find_uses(&mut self, editor: &mut Editor) {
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

    /// Opens the selected asset: a folder, a document or a sound; the rest
    /// goes into the scene.
    pub(super) fn open_asset(&mut self, editor: &mut Editor) {
        let item = self.asset_items.get(self.asset_index).cloned();
        self.drag = None;
        match item {
            Some(i) if i.folder => {
                self.perform_action(editor, EditorAction::AssetsFolder { path: i.path });
            }
            Some(i)
                if crate::assets::is_sound(&i.path)
                    && editor.actions().iter().any(|a| a.name == "sound.play") =>
            {
                let play = json!({ "path": i.path });
                self.perform(editor, ActionRequest::new("sound.play", play));
            }
            Some(i) if editor.documents().kind_of(&i.path).is_some() => {
                let open = ActionRequest::new("doc.open", json!({ "path": i.path }));
                self.perform(editor, open);
            }
            Some(i) => match super::menus::edit_shader(editor, &i.path) {
                Some(open) => self.run(editor, Command::Act(open)),
                None => self.run(editor, Command::Instance),
            },
            _ => {}
        }
    }

    /// A press on a tile of the Assets panel, or beside them.
    pub(super) fn press_assets(
        &mut self,
        editor: &Editor,
        id: NodeId,
        button: PointerButton,
        at: Vec2,
    ) {
        let tiles = &self.parts.asset_tiles;
        let tile = tiles.iter().find(|(n, _)| *n == id).map(|(_, i)| *i);
        if tile.is_none() && Some(id) != self.parts.assets {
            return;
        }
        match (button, tile) {
            (PointerButton::Secondary, _) => {
                self.asset_index = tile.unwrap_or(self.asset_index);
                self.open_asset_menu(editor, tile, at);
            }
            (PointerButton::Primary, Some(index)) => {
                if self.asset_index != index {
                    self.asset_index = index;
                    self.generation += 1;
                }
                self.drag = Some(Drag::Asset {
                    index,
                    start: [at.x, at.y],
                    active: false,
                });
            }
            _ => {}
        }
    }
}
