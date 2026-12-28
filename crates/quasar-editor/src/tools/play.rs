//! What play mode gets of files with unsaved changes.
use crate::Editor;
use crate::docs::clean_path;
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Components that name a document in their field `changes`.
const CHANGED: [&str; 3] = ["VoxelWorld", "Terrain", "Foliage"];

/// The scene as play mode gets it: components whose files have unsaved
/// changes read those from copies in a hidden folder of the asset files, which
/// is gone when the game stops.
pub struct PlayCopies {
    pub scene: Scene,
    /// The copies and the files they stand for.
    #[cfg_attr(not(any(feature = "voxel", feature = "terrain")), expect(dead_code))]
    files: Vec<(String, String)>,
    dir: PathBuf,
}

impl Drop for PlayCopies {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        // The folder of all of them, unless another editor has some there.
        if let Some(all) = self.dir.parent()
            && std::fs::read_dir(all)
                .is_ok_and(|mut left| left.all(|f| f.is_ok_and(|f| f.file_name() == ".gitignore")))
        {
            let _ = std::fs::remove_dir_all(all);
        }
    }
}

fn each(scene: &mut Scene, mut f: impl FnMut(&mut Value)) {
    for node in &mut scene.nodes {
        for name in CHANGED {
            if let Some(component) = node.components.get_mut(name) {
                f(component);
            }
        }
    }
}

impl PlayCopies {
    /// `None` when everything is saved.
    pub fn of(editor: &Editor) -> Result<Option<Self>, String> {
        let docs = editor.documents();
        let mut scene = editor.scene().clone();
        let mut unsaved: Vec<String> = Vec::new();
        each(&mut scene, |component| {
            let file = component["changes"].as_str().map(clean_path);
            if let Some(Ok(file)) = file
                && docs.is_dirty(&file)
                && !unsaved.contains(&file)
            {
                unsaved.push(file);
            }
        });
        if unsaved.is_empty() {
            return Ok(None);
        }
        let failed = |e: std::io::Error| format!("play: {e}");
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            ".quasar-play/{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = editor.assets_root().join(&name);
        std::fs::create_dir_all(&dir).map_err(failed)?;
        // Should the editor be stopped by force, the copies stay out of Git.
        std::fs::write(dir.with_file_name(".gitignore"), "*\n").map_err(failed)?;
        let mut files = Vec::new();
        for (i, file) in unsaved.into_iter().enumerate() {
            let Some(doc) = docs.get(&file) else { continue };
            let copy = format!("{i}-{}", file.rsplit('/').next().unwrap_or_default());
            std::fs::write(dir.join(&copy), doc.save()?).map_err(failed)?;
            files.push((format!("{name}/{copy}"), file));
        }
        each(&mut scene, |component| {
            let own = component["changes"].as_str().map(clean_path);
            if let Some(Ok(own)) = own
                && let Some((copy, _)) = files.iter().find(|(_, file)| *file == own)
            {
                component["changes"] = json!(copy);
            }
        });
        Ok(Some(Self { scene, files, dir }))
    }

    /// Names the files themselves again in a scene that the game gave back.
    #[cfg(any(feature = "voxel", feature = "terrain"))]
    pub fn restore(&self, scene: &mut Scene) {
        each(scene, |component| {
            for (copy, file) in &self.files {
                if component["changes"] == json!(copy) {
                    component["changes"] = json!(file);
                }
            }
        });
    }
}
