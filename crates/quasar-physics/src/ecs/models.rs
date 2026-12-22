//! The triangles of model files, for colliders that take their shape from
//! what is drawn.
use quasar_assets::{AssetServer, GltfLoader};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

/// A model's corners in its own space, three to a triangle through
/// `triangles`.
#[derive(Debug, Default)]
pub(super) struct Hull {
    pub points: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

type Loaded = Result<Arc<Hull>, String>;

/// Loaded models by path, read again when the file changes.
#[derive(Default)]
pub(super) struct Hulls(HashMap<String, (Option<SystemTime>, Loaded)>);

impl Hulls {
    pub fn get(&mut self, root: &Path, path: &str) -> Loaded {
        let changed = std::fs::metadata(root.join(path))
            .and_then(|m| m.modified())
            .ok();
        match self.0.get(path) {
            Some((at, hull)) if *at == changed => hull.clone(),
            _ => {
                let hull = load(root, path).map(Arc::new);
                self.0.insert(path.to_owned(), (changed, hull.clone()));
                hull
            }
        }
    }
}

fn load(root: &Path, path: &str) -> Result<Hull, String> {
    let mut server = AssetServer::new();
    server.register(GltfLoader::lenient());
    server.mount_file("", root).map_err(|e| e.to_string())?;
    let model = server
        .load::<GltfLoader>(path)
        .map_err(|e| e.message().to_owned())?;
    let mut hull = Hull::default();
    for instance in &model.instances {
        let primitive = &model.primitives[instance.primitive];
        let place = quasar_math::Mat4::from_cols_array_2d(&instance.transform);
        let first = hull.points.len() as u32;
        hull.points.extend(primitive.vertices.iter().map(|v| {
            place
                .transform_point3(quasar_math::Vec3::from_array(v.position))
                .to_array()
        }));
        hull.triangles.extend(
            primitive
                .indices
                .as_chunks()
                .0
                .iter()
                .map(|t: &[u32; 3]| t.map(|i| i + first)),
        );
    }
    if hull.triangles.is_empty() {
        return Err("the model has no triangles".into());
    }
    Ok(hull)
}
