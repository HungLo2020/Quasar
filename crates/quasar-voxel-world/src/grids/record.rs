//! What is saved of a grid besides its blocks.
use quasar_math::{DQuat, DVec3, IVec3};
use quasar_voxel::{GridId, GridKind, GridTransform};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The record format this module writes.
const FORMAT: u32 = 1;

/// How fast something moves and turns, in metres and radians a second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GridVelocity {
    pub linear: DVec3,
    /// The axis it turns around, as long as the speed.
    pub angular: DVec3,
}

/// One physics body of a grid. A grid can have none, one or several.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BodyRecord {
    /// Which body of the grid it is; joints name it by this.
    pub id: u32,
    /// Where it is in the scene.
    pub transform: GridTransform,
    pub velocity: GridVelocity,
    pub asleep: bool,
    /// More about it, as the game likes.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub data: Value,
}

/// One side of a [`JointRecord`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JointEnd {
    /// The grid it holds on to; without one, the scene itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grid: Option<GridId>,
    /// The [body](BodyRecord::id) of that grid.
    pub body: u32,
    /// Where it holds on, seen from the body.
    pub frame: GridTransform,
}

/// A joint between two bodies, of one grid or of two. It is saved with one
/// of the grids.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct JointRecord {
    pub id: u32,
    pub a: JointEnd,
    pub b: JointEnd,
    /// Its kind, limits and motor.
    pub settings: Value,
}

/// Everything about a grid except its blocks. As a file it is JSON:
///
/// ```json
/// {
///   "format": 1,
///   "id": 7,
///   "scene": "overworld",
///   "kind": "Dynamic",
///   "cell_size": 1.0,
///   "transform": { "position": [120.5, 64.0, -8.0], "rotation": [0.0, 0.0, 0.0, 1.0] },
///   "velocity": { "linear": [2.0, 0.0, 0.0], "angular": [0.0, 0.0, 0.0] },
///   "bounds": [[0, 0, 0], [31, 7, 15]]
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridRecord {
    format: u32,
    pub id: GridId,
    /// The scene it is in now. Where its blocks are stored doesn't depend on
    /// it.
    pub scene: String,
    #[serde(default)]
    pub kind: GridKind,
    /// Metres per cell.
    pub cell_size: f64,
    pub transform: GridTransform,
    #[serde(default)]
    pub velocity: GridVelocity,
    /// The first and the last cell it reaches, for finding it by place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[IVec3; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bodies: Vec<BodyRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<JointRecord>,
    /// What the game wants to keep with it, by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, Value>,
}

impl GridRecord {
    pub fn new(id: GridId, scene: impl Into<String>, transform: GridTransform) -> Self {
        Self {
            format: FORMAT,
            id,
            scene: scene.into(),
            kind: GridKind::Dynamic,
            cell_size: 1.0,
            transform,
            velocity: GridVelocity::default(),
            bounds: None,
            bodies: Vec::new(),
            joints: Vec::new(),
            data: BTreeMap::new(),
        }
    }

    /// Reads a record, and checks it.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let mut record: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if record.format != FORMAT {
            return Err(format!("unknown format {}", record.format));
        }
        record.check()?;
        // Someone may have typed them.
        let bodies = record.bodies.iter_mut().map(|b| &mut b.transform);
        for transform in bodies.chain([&mut record.transform]) {
            if (transform.rotation.length_squared() - 1.0).abs() > 1e-9 {
                transform.rotation = transform.rotation.normalize();
            }
        }
        Ok(record)
    }

    /// The file's text. Read back, it gives exactly the same record.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("plain data");
        text.push('\n');
        text
    }

    /// Says what is wrong if it can't be saved: a position that isn't a
    /// number, a rotation or cell size of zero.
    pub fn check(&self) -> Result<(), String> {
        if self.scene.is_empty() {
            return Err("it is in no scene".into());
        }
        if !(self.cell_size.is_finite() && self.cell_size > 0.0) {
            return Err(format!("a cell can't be {} m", self.cell_size));
        }
        if let Some([min, max]) = self.bounds
            && min.cmpgt(max).any()
        {
            return Err(format!("its bounds {min} to {max} are the wrong way round"));
        }
        let place = |what: &str, t: &GridTransform, v: &GridVelocity| {
            let turns = t.rotation.is_finite() && t.rotation.length_squared() > 1e-12;
            if !t.position.is_finite() || !turns {
                Err(format!("{what} is nowhere: {t:?}"))
            } else if !v.linear.is_finite() || !v.angular.is_finite() {
                Err(format!("{what} moves impossibly: {v:?}"))
            } else {
                Ok(())
            }
        };
        place("it", &self.transform, &self.velocity)?;
        for body in &self.bodies {
            let what = format!("its body {}", body.id);
            place(&what, &body.transform, &body.velocity)?;
        }
        for joint in &self.joints {
            let what = format!("its joint {}", joint.id);
            for end in [&joint.a, &joint.b] {
                place(&what, &end.frame, &GridVelocity::default())?;
            }
        }
        Ok(())
    }

    /// The middle of its [`bounds`](Self::bounds) in the scene, and how far
    /// it reaches from there however it turns.
    pub fn sphere(&self) -> (DVec3, f64) {
        let Some([min, max]) = self.bounds else {
            return (self.transform.position, 0.0);
        };
        let (min, max) = (min.as_dvec3(), max.as_dvec3() + DVec3::ONE);
        let middle = (min + max) * 0.5 * self.cell_size;
        let center = self.transform.position + self.transform.rotation * middle;
        (center, (max - min).length() * 0.5 * self.cell_size)
    }

    /// The other grids its joints hold on to.
    pub fn joined(&self) -> Vec<GridId> {
        let ends = self.joints.iter().flat_map(|j| [j.a.grid, j.b.grid]);
        let mut all: Vec<_> = ends.flatten().filter(|g| *g != self.id).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Moves it as a whole, with its bodies and what it does: a trip that
    /// takes something at `from` to `to`.
    pub fn carry(&mut self, from: &GridTransform, to: &GridTransform) {
        let turn = to.rotation * from.rotation.inverse();
        let carry = |t: &mut GridTransform| *t = carried(t, from, to);
        let steer = |v: &mut GridVelocity| {
            v.linear = turn * v.linear;
            v.angular = turn * v.angular;
        };
        carry(&mut self.transform);
        steer(&mut self.velocity);
        for body in &mut self.bodies {
            carry(&mut body.transform);
            steer(&mut body.velocity);
        }
    }
}

/// Where something at `place` ends up on a trip that takes `from` to `to`:
/// for what goes along with a grid, such as someone standing on it.
pub fn carried(place: &GridTransform, from: &GridTransform, to: &GridTransform) -> GridTransform {
    let turn: DQuat = to.rotation * from.rotation.inverse();
    GridTransform::new(
        to.position + turn * (place.position - from.position),
        turn * place.rotation,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ship() -> GridRecord {
        let at = GridTransform::new(
            DVec3::new(1e7 + 0.1, 64.0 / 3.0, -0.1),
            DQuat::from_rotation_y(0.7),
        );
        let mut ship = GridRecord::new(GridId(7), "sea", at);
        ship.velocity.linear = DVec3::new(0.1, 0.2, 0.3);
        ship.bounds = Some([IVec3::new(-4, 0, 0), IVec3::new(3, 1, 0)]);
        ship.bodies.push(BodyRecord {
            id: 2,
            transform: at,
            ..BodyRecord::default()
        });
        let end = |grid| JointEnd {
            grid,
            ..JointEnd::default()
        };
        ship.joints.push(JointRecord {
            a: end(Some(GridId(7))),
            b: end(Some(GridId(9))),
            settings: serde_json::json!({"kind": "hinge", "motor": 3.5}),
            ..JointRecord::default()
        });
        ship.data.insert("name".into(), "Marigold".into());
        ship
    }

    #[test]
    fn a_record_reads_back_to_the_last_bit() {
        let ship = ship();
        assert_eq!(GridRecord::from_json(&ship.to_json()), Ok(ship.clone()));
        assert_eq!(ship.joined(), [GridId(9)]);
    }

    #[test]
    fn mistakes_are_named() {
        let mut ship = ship();
        ship.transform.position.y = f64::NAN;
        assert!(ship.check().unwrap_err().contains("nowhere"));
        let newer = super::tests::ship()
            .to_json()
            .replace("\"format\": 1", "\"format\": 9");
        assert!(GridRecord::from_json(&newer).unwrap_err().contains("9"));
    }

    #[test]
    fn a_trip_takes_everything_along() {
        let mut ship = ship();
        let from = ship.transform;
        let to = GridTransform::new(DVec3::new(5.0, 6.0, 7.0), DQuat::from_rotation_x(1.0));
        let (center, radius) = ship.sphere();
        let speed = from.rotation.inverse() * ship.velocity.linear;
        let sailor = GridTransform::new(center, DQuat::IDENTITY);
        ship.carry(&from, &to);
        assert!((ship.transform.position - to.position).length() < 1e-9);
        assert_eq!(ship.bodies[0].transform, ship.transform);
        assert!((to.rotation.inverse() * ship.velocity.linear - speed).length() < 1e-9);
        let (there, same) = ship.sphere();
        assert_eq!(radius, same);
        assert!((carried(&sailor, &from, &to).position - there).length() < 1e-6);
    }
}
