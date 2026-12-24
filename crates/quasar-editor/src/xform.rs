//! Transforms as the editor sees them: read from and written to scene JSON
//! (`Transform` with `translation`, `rotation` as `[x, y, z, w]` and
//! `scale`), composed through parents for the viewport, picking and
//! gizmos. Plain `f32` math so the editor core needs no math crate.
use quasar_scene::{Node, Scene};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

/// The component the editor treats as the node transform.
pub const TRANSFORM: &str = "Transform";

/// A 3-vector.
pub type V3 = [f32; 3];
/// A quaternion `[x, y, z, w]`.
pub type Q = [f32; 4];

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn mul(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub fn mul3(a: V3, b: V3) -> V3 {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
}
pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn length(a: V3) -> f32 {
    dot(a, a).sqrt()
}
pub fn normalize(a: V3) -> V3 {
    let l = length(a);
    if l > 1e-12 {
        mul(a, 1.0 / l)
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// The identity rotation.
pub const QID: Q = [0.0, 0.0, 0.0, 1.0];

/// Rotation of `radians` about `axis`.
pub fn quat_axis_angle(axis: V3, radians: f32) -> Q {
    let a = normalize(axis);
    let (s, c) = (radians * 0.5).sin_cos();
    [a[0] * s, a[1] * s, a[2] * s, c]
}

/// `a * b` (apply `b`, then `a`).
pub fn quat_mul(a: Q, b: Q) -> Q {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

pub fn quat_normalize(q: Q) -> Q {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l > 1e-12 {
        [q[0] / l, q[1] / l, q[2] / l, q[3] / l]
    } else {
        QID
    }
}

/// Rotates `v` by `q`.
pub fn quat_rotate(q: Q, v: V3) -> V3 {
    let u = [q[0], q[1], q[2]];
    let t = mul(cross(u, v), 2.0);
    add(add(v, mul(t, q[3])), cross(u, t))
}

/// A node's local transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Xform {
    pub translation: V3,
    pub rotation: Q,
    pub scale: V3,
}

impl Default for Xform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

pub(crate) fn read_n<const N: usize>(v: Option<&Value>, default: [f32; N]) -> [f32; N] {
    let mut out = default;
    if let Some(Value::Array(a)) = v {
        for (i, x) in a.iter().take(N).enumerate() {
            if let Some(f) = x.as_f64() {
                out[i] = f as f32;
            }
        }
    }
    out
}

impl Xform {
    pub const IDENTITY: Self = Self {
        translation: [0.0; 3],
        rotation: QID,
        scale: [1.0; 3],
    };

    /// Reads a `Transform` component value (missing fields default).
    pub fn from_value(v: &Value) -> Self {
        Self {
            translation: read_n(v.get("translation"), [0.0; 3]),
            rotation: read_n(v.get("rotation"), QID),
            scale: read_n(v.get("scale"), [1.0; 3]),
        }
    }

    /// Writes into a `Transform` component value, keeping any other fields
    /// it has.
    pub fn write(&self, base: Option<&Value>) -> Value {
        let mut out = match base {
            Some(Value::Object(o)) => o.clone(),
            _ => serde_json::Map::new(),
        };
        let r = |x: f32| (f64::from(x) * 1e6).round() / 1e6;
        out.insert("translation".into(), json!(self.translation.map(r)));
        out.insert("rotation".into(), json!(self.rotation.map(r)));
        out.insert("scale".into(), json!(self.scale.map(r)));
        Value::Object(out)
    }

    /// Maps a local point to the parent space.
    pub fn apply(&self, p: V3) -> V3 {
        add(
            quat_rotate(self.rotation, mul3(p, self.scale)),
            self.translation,
        )
    }

    /// Maps a point in the parent space back to local space.
    pub fn inverse_point(&self, p: V3) -> V3 {
        let inv = [
            -self.rotation[0],
            -self.rotation[1],
            -self.rotation[2],
            self.rotation[3],
        ];
        let local = quat_rotate(inv, sub(p, self.translation));
        let s = self.scale.map(|v| if v.abs() > 1e-12 { v } else { 1.0 });
        [local[0] / s[0], local[1] / s[1], local[2] / s[2]]
    }

    /// The transform that, below `self`, ends up at `world` (exact for
    /// uniform scale).
    pub fn inside(&self, world: &Xform) -> Xform {
        let [x, y, z, w] = self.rotation;
        let scale = |i: usize| match self.scale[i] {
            s if s.abs() > 1e-12 => world.scale[i] / s,
            _ => world.scale[i],
        };
        Xform {
            translation: self.inverse_point(world.translation),
            rotation: quat_normalize(quat_mul([-x, -y, -z, w], world.rotation)),
            scale: [scale(0), scale(1), scale(2)],
        }
    }

    /// `self` (parent) then `child`: the child's transform in this one's
    /// parent space (exact for uniform scale).
    pub fn then(&self, child: &Xform) -> Xform {
        Xform {
            translation: self.apply(child.translation),
            rotation: quat_normalize(quat_mul(self.rotation, child.rotation)),
            scale: mul3(self.scale, child.scale),
        }
    }
}

/// Euler angles in degrees `[x, y, z]` of a rotation (applied X, then Y,
/// then Z: `q = qz * qy * qx`), as the inspector shows rotations.
pub fn quat_to_euler_degrees(q: Q) -> V3 {
    let [x, y, z, w] = quat_normalize(q);
    let rx = (2.0 * (w * x + y * z)).atan2(1.0 - 2.0 * (x * x + y * y));
    let sy = (2.0 * (w * y - z * x)).clamp(-1.0, 1.0);
    let ry = sy.asin();
    // Straight up or down X and Z turn about the same line: all of it is X's.
    if sy.abs() > 0.999_999 {
        let rx = 2.0 * x.atan2(w).to_degrees();
        let rx = if rx.abs() > 180.0 {
            rx - 360.0_f32.copysign(rx)
        } else {
            rx
        };
        return [rx, ry.to_degrees(), 0.0];
    }
    let rz = (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z));
    let angles = [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()];
    // Half a turn about Y is also one about X and Z: show the smaller angles.
    let half = |a: f32| if a > 0.0 { a - 180.0 } else { a + 180.0 };
    let other = [half(angles[0]), half(-angles[1]), half(angles[2])];
    let sum = |e: V3| e.iter().map(|a| a.abs()).sum::<f32>();
    if sum(other) + 0.01 < sum(angles) {
        other
    } else {
        angles
    }
}

/// The rotation of Euler angles in degrees (see [`quat_to_euler_degrees`]).
pub fn quat_from_euler_degrees(e: V3) -> Q {
    let q = |axis: V3, deg: f32| quat_axis_angle(axis, deg.to_radians());
    quat_normalize(quat_mul(
        q([0.0, 0.0, 1.0], e[2]),
        quat_mul(q([0.0, 1.0, 0.0], e[1]), q([1.0, 0.0, 0.0], e[0])),
    ))
}

/// Where the bones are that nodes with an `OnBone` follow, below the nodes'
/// parents, by node.
pub type Bones = BTreeMap<String, Xform>;

/// World transforms of every node (identity for nodes without a
/// `Transform`), composed through parents.
pub fn world_transforms(scene: &Scene) -> BTreeMap<String, Xform> {
    world_transforms_on(scene, &Bones::new())
}

/// The same with nodes on their bones, as the viewport shows them.
pub fn world_transforms_on(scene: &Scene, bones: &Bones) -> BTreeMap<String, Xform> {
    let index = node_index(scene);
    let mut out: BTreeMap<String, Xform> = BTreeMap::new();
    fn resolve(
        index: &HashMap<&str, &Node>,
        bones: &Bones,
        id: &str,
        out: &mut BTreeMap<String, Xform>,
        depth: u32,
    ) -> Xform {
        if let Some(x) = out.get(id) {
            return *x;
        }
        let Some(node) = index.get(id) else {
            return Xform::IDENTITY;
        };
        let own = node
            .components
            .get(TRANSFORM)
            .map(Xform::from_value)
            .unwrap_or_default();
        let own = bones.get(id).map_or(own, |bone| bone.then(&own));
        let world = match &node.parent {
            Some(p) if depth < 256 => resolve(index, bones, p, out, depth + 1).then(&own),
            _ => own,
        };
        out.insert(id.to_owned(), world);
        world
    }
    for node in &scene.nodes {
        resolve(&index, bones, &node.id, &mut out, 0);
    }
    out
}

/// Nodes by ID (`Scene::node` searches the list; large scenes look many
/// nodes up through this instead).
pub fn node_index(scene: &Scene) -> HashMap<&str, &Node> {
    scene.nodes.iter().map(|n| (n.id.as_str(), n)).collect()
}

/// Finds the nodes of a scene, and what is below them, for work on many
/// nodes. For a few it searches the scene, which is quicker than an index.
pub struct Finder<'a> {
    scene: &'a Scene,
    index: Option<HashMap<&'a str, &'a Node>>,
    children: std::cell::OnceCell<HashMap<&'a str, Vec<&'a str>>>,
}

impl<'a> Finder<'a> {
    /// For about `lookups` nodes.
    pub fn new(scene: &'a Scene, lookups: usize) -> Self {
        Self {
            scene,
            index: (lookups > 8).then(|| node_index(scene)),
            children: Default::default(),
        }
    }

    pub fn get(&self, id: &str) -> Option<&'a Node> {
        match &self.index {
            Some(index) => index.get(id).copied(),
            None => self.scene.node(id),
        }
    }

    /// A node's own transform, if it has one.
    pub fn local(&self, id: &str) -> Option<Xform> {
        let value = self.get(id)?.components.get(TRANSFORM)?;
        Some(Xform::from_value(value))
    }

    /// The nodes below `id`, each after its parent.
    pub fn below(&self, id: &str) -> Vec<String> {
        let children = self.children.get_or_init(|| {
            let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
            for node in &self.scene.nodes {
                if let Some(parent) = &node.parent {
                    children.entry(parent).or_default().push(&node.id);
                }
            }
            children
        });
        let in_order = |id: &str| children.get(id).into_iter().flatten().rev().copied();
        let mut out = Vec::new();
        let mut next: Vec<&str> = in_order(id).collect();
        while let Some(id) = next.pop() {
            // Never more than there are, whatever the parents say.
            if out.len() >= self.scene.nodes.len() {
                break;
            }
            out.push(id.to_owned());
            next.extend(in_order(id));
        }
        out
    }
}

/// `ids` without those below another of them: what an action on all of them
/// moves, copies or deletes once.
pub fn roots_of(scene: &Scene, ids: &[String]) -> Vec<String> {
    let nodes = Finder::new(scene, ids.len());
    let set = crate::view::id_set(ids);
    let inside = |id: &str| {
        let above = |id: &str| nodes.get(id).and_then(|n| n.parent.as_deref());
        std::iter::successors(above(id), |p| above(p))
            .take(256)
            .any(|p| set.contains(p))
    };
    ids.iter().filter(|id| !inside(id)).cloned().collect()
}

/// The world transform of a node's parent (identity at the top level).
pub fn parent_world(nodes: &Finder<'_>, node: &Node) -> Xform {
    parent_world_on(nodes, &Bones::new(), node)
}

/// The world transform of what a node's own `Transform` counts from: its
/// bone, or its parent.
pub fn parent_world_on(nodes: &Finder<'_>, bones: &Bones, node: &Node) -> Xform {
    let mut chain = Vec::new();
    let mut at = node.parent.as_deref();
    while let Some(p) = at
        && chain.len() < 256
    {
        let Some(node) = nodes.get(p) else { break };
        chain.push(node);
        at = node.parent.as_deref();
    }
    let bone = |node: &Node| bones.get(&node.id).copied().unwrap_or_default();
    let parent = chain.iter().rev().fold(Xform::IDENTITY, |world, node| {
        let own = node
            .components
            .get(TRANSFORM)
            .map(Xform::from_value)
            .unwrap_or_default();
        world.then(&bone(node)).then(&own)
    });
    parent.then(&bone(node))
}

#[cfg(test)]
mod tests {
    /// Where X and Z turn about the same line, other angles may come back,
    /// but not another rotation.
    #[test]
    fn a_quarter_turn_about_y_keeps_the_rotation() {
        for y in [90.0, -90.0, 89.99, -89.95, 89.9] {
            for (x, z) in [(30.0, 0.0), (0.0, 45.0), (-120.0, 30.0), (170.0, -170.0)] {
                let q = super::quat_from_euler_degrees([x, y, z]);
                let shown = super::quat_to_euler_degrees(q);
                let back = super::quat_from_euler_degrees(shown);
                let same: f32 = q.iter().zip(back).map(|(a, b)| a * b).sum();
                let off = 2.0 * same.abs().min(1.0).acos().to_degrees();
                assert!(off < 0.3, "[{x}, {y}, {z}] shows as {shown:?}, {off} off");
                assert!(shown[0].abs() <= 180.0, "{shown:?}");
            }
        }
    }

    #[test]
    fn a_turn_about_y_shows_as_one() {
        for y in [180.0, 120.0, -100.0, 30.0] {
            let shown = super::quat_to_euler_degrees(super::quat_from_euler_degrees([0.0, y, 0.0]));
            assert!(shown[0].abs() + shown[2].abs() < 0.1, "{y}: {shown:?}");
            assert!((shown[1].abs() - f32::abs(y)).abs() < 0.1, "{y}: {shown:?}");
        }
    }

    #[test]
    fn euler_round_trip() {
        for e in [[0.0, 0.0, 0.0], [30.0, -45.0, 120.0], [-170.0, 80.0, 10.0]] {
            let back = super::quat_to_euler_degrees(super::quat_from_euler_degrees(e));
            for i in 0..3 {
                assert!((back[i] - e[i]).abs() < 1e-2, "{e:?} -> {back:?}");
            }
        }
    }

    use super::*;

    fn close(a: V3, b: V3) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4)
    }

    #[test]
    fn rotation_and_composition() {
        let q = quat_axis_angle([0.0, 1.0, 0.0], std::f32::consts::FRAC_PI_2);
        assert!(close(quat_rotate(q, [1.0, 0.0, 0.0]), [0.0, 0.0, -1.0]));
        let parent = Xform {
            translation: [10.0, 0.0, 0.0],
            rotation: q,
            scale: [2.0; 3],
        };
        let child = Xform {
            translation: [1.0, 0.0, 0.0],
            ..Xform::IDENTITY
        };
        assert!(close(parent.then(&child).translation, [10.0, 0.0, -2.0]));
    }

    #[test]
    fn reads_partial_values_and_keeps_extra_fields() {
        let v = json!({"translation": [1, 2, 3], "yaw": 0.5});
        let x = Xform::from_value(&v);
        assert_eq!(x.scale, [1.0; 3]);
        let w = x.write(Some(&v));
        assert_eq!(w["yaw"], 0.5);
        assert_eq!(w["rotation"], json!([0.0, 0.0, 0.0, 1.0]));
    }
}
