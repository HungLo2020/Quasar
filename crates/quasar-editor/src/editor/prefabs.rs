//! The actions for prefabs: scenes that other scenes use as one node.
use super::Editor;
use super::nodes::Names;
use crate::action::EditorAction;
use crate::command::EditCommand;
use crate::xform::{Finder, TRANSFORM};
use quasar_scene::{AssetResolver, FlatNode, Node, Scene};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

const END: &str = ".scene.json";

/// Where to go back to when a prefab is closed.
#[derive(Clone, Debug)]
pub(super) struct Before {
    pub(super) scene: PathBuf,
    camera: crate::CameraState,
    selection: Vec<String>,
}

impl Editor {
    /// The selected node, or the one called `id`, which must be there.
    fn one(&self, id: Option<String>) -> Result<String, String> {
        let id = id.or_else(|| self.state.primary().map(str::to_owned));
        let id = id.ok_or("nothing is selected")?;
        match self.scene().node(&id) {
            Some(_) => Ok(id),
            None => Err(format!("no node '{id}'")),
        }
    }

    fn prefab_of(&self, id: &str) -> Result<&quasar_scene::Instance, String> {
        let node = self.scene().node(id);
        let instance = node.and_then(|n| n.instance.as_ref());
        instance.ok_or_else(|| format!("'{id}' is not a prefab"))
    }

    fn prefab_scene(&self, path: &str) -> Result<Scene, String> {
        let scene = self.assets().scene(path);
        scene.map_err(|e| e.to_string())
    }

    /// Everything in the prefab that the node `id` is, as it is there:
    /// with the changes `id` makes to it. Paths begin with `id/`.
    pub fn inside_prefab(&self, id: &str) -> Vec<FlatNode> {
        let Some(node) = self.scene().node(id).filter(|n| n.instance.is_some()) else {
            return Vec::new();
        };
        let mut alone = Scene::new("inside");
        alone.nodes.push(Node {
            id: node.id.clone(),
            instance: node.instance.clone(),
            ..Node::default()
        });
        let assets = self.assets();
        let mut nodes = alone.flatten(assets).unwrap_or_default();
        nodes.retain(|n| n.path != id);
        nodes
    }

    /// The scene that [`EditorAction::PrefabClose`] goes back to.
    pub fn scene_before(&self) -> Option<&std::path::Path> {
        self.before.last().map(|b| b.scene.as_path())
    }

    /// Performs the actions of this file.
    pub(super) fn prefab(&mut self, action: EditorAction) -> Result<Value, String> {
        use EditorAction as A;
        match action {
            A::PrefabSave { id, path, replace } => {
                let id = self.one(id)?;
                self.save_prefab(&id, path, replace)
            }
            A::PrefabOpen { id, path } => {
                let path = match path {
                    Some(path) => super::refs::clean_asset_path(&path)?,
                    None => {
                        let id = self.one(id)?;
                        self.prefab_of(&id)?.scene.clone()
                    }
                };
                let file = self.assets_root.join(&path);
                let scene = self.state.scene_path.clone();
                let scene = scene.ok_or("save the scene first, to come back to it")?;
                if scene == file {
                    return Err(format!("'{path}' is open already"));
                }
                self.save_if_changed()?;
                let mut before = std::mem::take(&mut self.before);
                before.push(Before {
                    scene,
                    camera: self.state.camera,
                    selection: self.state.selection.clone(),
                });
                let opened = self.builtin(A::SceneOpen {
                    path: file.display().to_string(),
                    discard: false,
                });
                match opened {
                    Ok(_) => {
                        // It is in the middle of the view, whatever its size.
                        let all = self.scene().nodes.iter().map(|n| n.id.clone());
                        let ids = Some(all.collect());
                        let _ = self.builtin(A::CameraFocus { ids });
                    }
                    Err(_) => {
                        before.pop();
                    }
                }
                self.before = before;
                opened
            }
            A::PrefabClose {} => {
                let last = self.before.last().cloned();
                let last = last.ok_or("no prefab was opened from another scene")?;
                self.save_if_changed()?;
                let mut before = std::mem::take(&mut self.before);
                let opened = self.builtin(A::SceneOpen {
                    path: last.scene.display().to_string(),
                    discard: false,
                });
                if opened.is_ok() {
                    before.pop();
                    self.state.camera = last.camera;
                    let scene = self.session.scene();
                    self.state.selection = last.selection;
                    self.state.selection.retain(|id| scene.node(id).is_some());
                }
                self.before = before;
                opened
            }
            A::PrefabUnpack { ids } => {
                let ids = self.ids(ids)?;
                let (mut commands, mut added) = (Vec::new(), Vec::new());
                let mut names = Names::new(self.scene());
                for id in &ids {
                    let instance = self.prefab_of(id)?;
                    let mut scene = self.prefab_scene(&instance.scene)?;
                    Self::write_changes(&mut scene, id, instance)?;
                    for key in instance.overrides.keys() {
                        commands.push(EditCommand::SetOverride {
                            id: id.clone(),
                            key: key.clone(),
                            value: None,
                        });
                    }
                    commands.push(EditCommand::SetInstance {
                        id: id.clone(),
                        scene: None,
                    });
                    let (add, tops) = Self::add_copies(&scene.nodes, Some(id), &mut names);
                    commands.extend(add);
                    added.extend(tops);
                }
                self.edit(commands)?;
                Ok(json!({"added": added, "revision": self.session.revision()}))
            }
            A::PrefabApply { id } => {
                let id = self.one(id)?;
                let instance = self.prefab_of(&id)?.clone();
                let mut scene = self.prefab_scene(&instance.scene)?;
                Self::write_changes(&mut scene, &id, &instance)?;
                let clear = instance
                    .overrides
                    .keys()
                    .map(|key| EditCommand::SetOverride {
                        id: id.clone(),
                        key: key.clone(),
                        value: None,
                    });
                let clear: Vec<_> = clear.collect();
                if clear.is_empty() {
                    return Err(format!("'{id}' is as its prefab"));
                }
                let changes = clear.len();
                self.write_prefab(&instance.scene, &scene, clear)?;
                Ok(json!({"path": instance.scene, "changes": changes}))
            }
            _ => unreachable!("only prefab actions come here"),
        }
    }

    /// Writes what the node `id` changes in its prefab into `scene`, a copy of
    /// that. Fails when one of the changes has no place there: it would be
    /// lost.
    fn write_changes(
        scene: &mut Scene,
        id: &str,
        instance: &quasar_scene::Instance,
    ) -> Result<(), String> {
        let written = scene.apply_overrides(&instance.overrides);
        written.map_err(|e| format!("'{id}' has changes that don't fit its prefab: {e}"))
    }

    fn save_if_changed(&mut self) -> Result<(), String> {
        if self.session.is_dirty() {
            self.builtin(EditorAction::SceneSave {
                path: None,
                force: false,
                replace: false,
            })?;
        }
        Ok(())
    }

    /// Writes `scene` to the asset `path`, then edits the open scene. When
    /// that is refused, the file is as it was.
    fn write_prefab(
        &mut self,
        path: &str,
        scene: &Scene,
        commands: Vec<EditCommand>,
    ) -> Result<(), String> {
        let file = self.assets_root.join(path);
        let old = std::fs::read(&file).ok();
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        }
        crate::docs::save(&file, scene.to_text().as_bytes())?;
        if let Err(e) = self.edit(commands) {
            let back = match old {
                Some(old) => crate::docs::save(&file, &old),
                None => std::fs::remove_file(&file).map_err(|e| e.to_string()),
            };
            return Err(match back {
                Ok(()) => e,
                Err(why) => {
                    format!("{e}. The prefab file was changed and could not be put back: {why}")
                }
            });
        }
        Ok(())
    }

    /// Makes a prefab of `id` and all under it, and `id` an instance of it.
    /// `id` keeps its place and is turned as before; the prefab stands at 0 and
    /// has its size.
    fn save_prefab(
        &mut self,
        id: &str,
        path: Option<String>,
        replace: bool,
    ) -> Result<Value, String> {
        let node = self.scene().node(id).expect("checked").clone();
        if let Some(instance) = &node.instance {
            let scene = &instance.scene;
            return Err(format!(
                "'{id}' is the prefab '{scene}' already; unpack it first"
            ));
        }
        // A folder gets a file with a free name.
        let folder = match path.as_deref().map(|p| p.strip_suffix('/')) {
            None => Some("prefabs".to_owned()),
            Some(Some(folder)) => Some(super::refs::clean_asset_path(folder)?),
            Some(None) => None,
        };
        let path = match path.filter(|_| folder.is_none()) {
            Some(path) => {
                let path = super::refs::clean_asset_path(&path)?;
                if !path.ends_with(END) {
                    return Err(format!("'{path}' must end in {END}"));
                }
                if !replace && self.assets_root.join(&path).exists() {
                    return Err(format!(
                        "'{path}' is there already (replace: true writes over it)"
                    ));
                }
                path
            }
            None => {
                let folder = folder.unwrap_or_default();
                let name = |n: u32| match n {
                    1 => format!("{folder}/{id}{END}"),
                    n => format!("{folder}/{id}{n}{END}"),
                };
                let mut names = (1..).map(name);
                let free = names.find(|path| !self.assets_root.join(path).exists());
                free.expect("one of all numbers is free")
            }
        };
        let own: Vec<&String> = node.components.keys().filter(|c| *c != TRANSFORM).collect();
        // The prefab has the node's size; where it is and how it is turned
        // stay with the node.
        let place = node.components.get(TRANSFORM);
        let size = place.map(|p| crate::xform::read_n(p.get("scale"), [1.0; 3]));
        let sized = size.is_some_and(|size| size != [1.0; 3]);
        // A plain group only holds others: these are the prefab's top.
        let group = own.is_empty() && !sized;
        let mut scene = Scene::new(id);
        if !group {
            let mut top = node.clone();
            top.parent = None;
            if let Some(place) = top.components.get_mut(TRANSFORM) {
                let start = self.schema.default_value(TRANSFORM);
                let scale = place.get("scale").cloned();
                *place = start.map_or_else(|| json!({}), crate::choices::tidy);
                if let (Some(scale), true) = (scale, sized) {
                    place["scale"] = scale;
                }
            }
            scene.nodes.push(top);
        }
        let nodes = Finder::new(self.scene(), usize::MAX);
        let below = nodes.below(id);
        let below = below.iter().filter_map(|id| nodes.get(id));
        for node in below {
            let mut node = node.clone();
            if group && node.parent.as_deref() == Some(id) {
                node.parent = None;
            }
            scene.nodes.push(node);
        }
        if scene.nodes.is_empty() {
            return Err(format!("there is nothing in '{id}' to save"));
        }
        let mut commands = Vec::new();
        let tops = (self.scene().nodes.iter()).filter(|n| n.parent.as_deref() == Some(id));
        commands.extend(tops.map(|n| EditCommand::RemoveNode { id: n.id.clone() }));
        commands.extend(own.iter().map(|component| EditCommand::RemoveComponent {
            id: id.to_owned(),
            component: (*component).clone(),
        }));
        commands.push(EditCommand::SetInstance {
            id: id.to_owned(),
            scene: Some(path.clone()),
        });
        if sized {
            commands.push(EditCommand::SetField {
                address: format!("{id}:{TRANSFORM}.scale"),
                value: json!([1.0, 1.0, 1.0]),
            });
        }
        let nodes = scene.nodes.len();
        self.write_prefab(&path, &scene, commands)?;
        Ok(json!({"path": path, "id": id, "nodes": nodes}))
    }
}

/// The value of `component` of the node `id`, or of one inside a prefab
/// (`crate1/box`).
pub(crate) fn component_of(editor: &Editor, id: &str, component: &str) -> Option<Value> {
    if let Some(node) = editor.scene().node(id) {
        return node.components.get(component).cloned();
    }
    let (instance, _) = id.split_once('/')?;
    let inside = editor.inside_prefab(instance);
    let node: &FlatNode = inside.iter().find(|n| n.path == id)?;
    node.components.get(component).cloned()
}

/// The changes that the prefab instance above `id` (`crate1/box`) makes to
/// the field at `path` (`Mesh.color`) there: their keys.
pub(crate) fn overrides_of(editor: &Editor, id: &str, path: &str) -> Vec<String> {
    let Some((instance, inner)) = id.split_once('/') else {
        return Vec::new();
    };
    let node = editor.scene().node(instance);
    let overrides = node.and_then(|n| n.instance.as_ref()).map(|i| &i.overrides);
    let empty = BTreeMap::new();
    let within = |key: &str, of: &str| {
        let rest = key.strip_prefix(of);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    };
    let own = format!("{inner}:{path}");
    let keys = overrides.unwrap_or(&empty).keys();
    keys.filter(|key| within(key, &own) || within(&own, key))
        .cloned()
        .collect()
}
