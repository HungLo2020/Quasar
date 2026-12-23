//! The scene file and the unsaved work: opening, saving, recovery copies and
//! what other programs change.
use super::Editor;
use crate::action::EditorAction;
use crate::command::EditSession;
use crate::recovery::{RecoveryInfo, SCENE, Slot};
use crate::state::PlayMode;
use crate::watched::{Found, Watched, in_conflict};
use crate::xform;
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

impl Editor {
    pub(super) fn files_action(&mut self, action: EditorAction) -> Result<Value, String> {
        use EditorAction as A;
        match action {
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
            _ => Err("not an action on the scene file".into()),
        }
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
    pub(super) fn scene_key_path(&self) -> Option<String> {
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
}
