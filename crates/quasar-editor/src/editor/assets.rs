//! The actions on assets: placing, renaming and deleting them and finding
//! where they are used.
use super::Editor;
use crate::action::EditorAction;
use crate::command::EditCommand;
use crate::recovery::SCENE;
use crate::xform::{self, TRANSFORM, Xform};
use crate::{Placeable, refs};
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

impl Editor {
    pub(super) fn assets_action(&mut self, action: EditorAction) -> Result<Value, String> {
        use EditorAction as A;
        match action {
            A::AssetClips { path } => {
                let path = refs::clean_asset_path(&path)?;
                let clips = crate::assets::clips(self.assets_root(), &path)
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
                        "'{path}' can't be added to a scene: only models (.glb, .gltf, .model.json), pictures (.png), sprite sheets (.sprites.json), tile maps (.tmj, .tilemap.json), effects (.particles.json), materials (.material.json), sounds and scenes (.scene.json) can"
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
                        let clips = crate::assets::clips(&self.assets_root, &path);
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
                    Placeable::Material | Placeable::Shader => {
                        if !self.schema.known("Material") {
                            return Err(format!("this game has no Material for '{path}'"));
                        }
                        material = Some(match kind {
                            Placeable::Shader => json!({"shader": path}),
                            _ => json!({"file": path}),
                        });
                        // White, to show the material as it is.
                        Some((
                            "Mesh",
                            json!({"shape": "sphere", "color": [1.0, 1.0, 1.0, 1.0]}),
                        ))
                    }
                    Placeable::Sheet => {
                        let file = self.assets_root.join(&path);
                        let (w, h) = crate::assets::shown_size(&file).unwrap_or((1, 1));
                        if crate::assets::clips(&self.assets_root, &path)
                            .is_ok_and(|c| !c.is_empty())
                        {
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
            _ => Err("not an action on assets".into()),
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
    pub(super) fn scene_name(&self, file: &Path) -> String {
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
}
