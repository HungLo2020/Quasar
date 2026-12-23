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
pub(super) fn badge_of(name: &str) -> String {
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

/// The edit that makes `id` of the material `file`: if that is a material,
/// and the node is a mesh.
pub(super) fn made_of(editor: &Editor, id: &str, file: &str) -> Option<EditorAction> {
    let node = editor.scene().node(id)?;
    let fits = Placeable::of(file) == Some(Placeable::Material);
    (fits && node.components.contains_key("Mesh")).then(|| {
        EditorAction::Edit(EditCommand::SetComponent {
            id: id.to_owned(),
            component: "Material".into(),
            value: json!({ "file": file }),
        })
    })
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
            self.change_property(editor, &address, &PropertyValue::Asset(item.path), true);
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
    pub(super) fn placeable(&mut self, item: &AssetItem) -> bool {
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
}
