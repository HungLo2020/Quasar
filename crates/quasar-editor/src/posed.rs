//! What a clip shows while the scene is edited: values that nodes have in the
//! viewport and in the inspector, but not in the scene.
use crate::xform::{Bones, TRANSFORM, Xform};
use crate::{EditCommand, Editor};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Instant;

/// Components as they are shown: by node (for one inside a prefab, its path),
/// then by field (`Light.intensity`).
pub type Posed = BTreeMap<String, BTreeMap<String, Value>>;

/// Where a node's clip is while the scene is edited.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Preview {
    /// It plays since then.
    Since(Instant),
    /// It is held at a time, in seconds.
    At(f32),
}

impl Preview {
    /// How long it has played, or the time it is held at.
    pub fn seconds(self) -> f32 {
        match self {
            Self::Since(start) => start.elapsed().as_secs_f32(),
            Self::At(seconds) => seconds,
        }
    }
}

/// What nodes hang on or are shown at, instead of what the scene says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Poses {
    /// Where the bones are that nodes with an `OnBone` follow, below their
    /// parents.
    pub bones: Bones,
    /// Transforms that a clip shows, by node.
    pub own: BTreeMap<String, Xform>,
}

impl Poses {
    /// The transform of a node below its parent, or below its bone, which has
    /// `value` for a `Transform` in the scene.
    pub fn local(&self, id: &str, value: Option<&Value>) -> Xform {
        let own = self.own.get(id).copied();
        own.or_else(|| value.map(Xform::from_value))
            .unwrap_or_default()
    }
}

/// `component` with the values that are shown instead of its own.
pub fn with_posed(
    posed: Option<&BTreeMap<String, Value>>,
    component: &str,
    value: &Value,
) -> Value {
    let mut value = value.clone();
    for (path, shown) in posed.into_iter().flatten() {
        let field = path.strip_prefix(component);
        if let Some(field) = field.and_then(|f| f.strip_prefix('.'))
            && let Some(new) = crate::choices::with(&value, field, shown.clone())
        {
            value = new;
        }
    }
    value
}

/// Changes that go into a document, not into the scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Keyed {
    pub document: String,
    pub op: Value,
}

/// Shows clips while the scene is edited: the timeline.
pub trait Poser: Send + Sync {
    /// What the clips of [`Editor::animated`] nodes show now.
    fn posed(&self, editor: &Editor) -> Posed;

    /// Takes out of `commands` what becomes a key of a clip that is held at a
    /// time.
    fn keys(&self, editor: &Editor, commands: &mut Vec<EditCommand>) -> Option<Keyed>;
}

/// The transforms in `posed`, for nodes of the scene.
pub(crate) fn transforms(editor: &Editor, posed: &Posed) -> BTreeMap<String, Xform> {
    let start = format!("{TRANSFORM}.");
    let moved = posed
        .iter()
        .filter(|(_, fields)| fields.keys().any(|f| f.starts_with(&start)));
    let moved = moved.filter_map(|(id, fields)| {
        let value = editor.scene().node(id)?.components.get(TRANSFORM)?;
        let whole = Xform::from_value(value).write(None);
        let shown = with_posed(Some(fields), TRANSFORM, &whole);
        Some((id.clone(), Xform::from_value(&shown)))
    });
    moved.collect()
}
