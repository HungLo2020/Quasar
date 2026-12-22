//! The triangles of model files, for colliders that take their shape from
//! what is drawn.
use quasar_assets::model::Model3D;
use quasar_assets::{AssetCache, AssetFiles};
use std::sync::Arc;

/// A model's corners in its own space, three to a triangle through
/// `triangles`.
#[derive(Debug, Default)]
pub(super) struct Hull {
    pub points: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

/// Loaded models by path.
pub(super) type Hulls = AssetCache<Arc<Hull>>;

pub(super) fn load(files: &AssetFiles, path: &str) -> Result<Arc<Hull>, String> {
    let model = Model3D::read(files, path).map_err(|e| e.message().to_owned())?;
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
    Ok(Arc::new(hull))
}
