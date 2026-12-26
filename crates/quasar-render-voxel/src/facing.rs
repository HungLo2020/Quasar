//! Face groups that can't be seen because they face away from the camera.
use crate::{VoxelCamera, VoxelRenderer, grids::GridSlot, grids::region_base};
use quasar_math::{DVec3, DVec4, Mat4, Vec3, Vec4};
use quasar_voxel_view::DrawRecord;

impl VoxelCamera {
    /// The point that all lines of sight come from, relative to
    /// [`position`](Self::position), with a `w` of 1. Where they are parallel,
    /// the way towards the camera, with a `w` of 0.
    pub(crate) fn eye(&self) -> Vec4 {
        let view_projection = self.relative_view_projection();
        // The point in the middle of the picture, from left to right and from
        // top to bottom, that has no depth.
        let [x, y, z, w] = view_projection
            .to_cols_array_2d()
            .map(|[x, y, _, w]| DVec3::new(x.into(), y.into(), w.into()));
        let eye = DVec4::new(
            y.dot(z.cross(w)),
            -x.dot(z.cross(w)),
            x.dot(y.cross(w)),
            -x.dot(y.cross(z)),
        );
        if eye.w != 0.0 {
            return (eye / eye.w).as_vec4();
        }
        let back = self.view.row(2).truncate();
        let away = eye.truncate().normalize_or(back);
        (away * away.dot(back).signum()).as_vec3().extend(0.0)
    }
}

/// Whether any quad of a face-direction group can face an `eye` (see
/// [`VoxelCamera::eye`]). `model` is from the record's grid to relative to the
/// camera. Records facing any way always can.
pub(crate) fn faces(model: &Mat4, eye: Vec4, r: &DrawRecord) -> bool {
    let Some(face) = r.key.facing else {
        return true;
    };
    let axis = model.col(face.axis()).truncate();
    let (normal, corner) = if face.is_positive() {
        (axis, r.min)
    } else {
        (-axis, r.max)
    };
    normal.dot(eye.truncate() - model.transform_point3(corner) * eye.w) > 0.0
}

impl GridSlot {
    /// Where a camera's eye is in the region's numbers: infinitely far away
    /// when the lines of sight are parallel.
    fn eye(&self, camera: &VoxelCamera, eye: Vec4) -> Vec3 {
        let back = self.transform.rotation.inverse();
        if eye.w == 0.0 {
            let way = (back * eye.truncate().as_dvec3()).as_vec3();
            return way.signum() * f32::INFINITY;
        }
        let at = camera.position + eye.truncate().as_dvec3() - self.transform.position;
        (back * at / self.cell - region_base(self.region)).as_vec3()
    }
}

impl VoxelRenderer {
    /// Where the eye of `camera` is, in the numbers of each grid slot.
    pub(crate) fn eyes(&self, camera: &VoxelCamera) -> Vec<Vec3> {
        let eye = camera.eye();
        let slots = self.grid_slots.iter();
        slots
            .map(|slot| slot.map_or(Vec3::ZERO, |slot| slot.eye(camera, eye)))
            .collect()
    }
}

/// Where the eye can be, in one grid slot's numbers, without a face group
/// coming into sight or going out of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Room {
    min: Vec3,
    max: Vec3,
}

impl Room {
    const ALL: Self = Self {
        min: Vec3::NEG_INFINITY,
        max: Vec3::INFINITY,
    };

    fn has(&self, eye: Vec3) -> bool {
        self.min.cmple(eye).all() && self.max.cmpge(eye).all()
    }

    /// Whether `r` is seen from `eye`, and only as far as that stays so.
    fn look(&mut self, eye: Vec3, r: &DrawRecord) -> bool {
        let Some(face) = r.key.facing else {
            return true;
        };
        let axis = face.axis();
        let seen = r.faces_camera(eye);
        let (min, max) = (&mut self.min[axis], &mut self.max[axis]);
        match (face.is_positive(), seen) {
            (true, true) => *min = min.max(r.min[axis].next_up()),
            (true, false) => *max = max.min(r.min[axis]),
            (false, true) => *max = max.min(r.max[axis].next_down()),
            (false, false) => *min = min.max(r.max[axis]),
        }
        seen
    }

    fn and(&self, other: &Self) -> Self {
        Self {
            min: self.min.max(other.min),
            max: self.max.min(other.max),
        }
    }
}

/// What one step of a pass left out.
#[derive(Clone, Copy, Debug)]
struct Look {
    slot: u32,
    /// How many records.
    hidden: u32,
    room: Room,
}

impl Look {
    const NOTHING: Self = Self {
        slot: 0,
        hidden: 0,
        room: Room::ALL,
    };
}

/// What the steps of a pass in the game's order left out because it faces away
/// from the camera, and how far the camera can go before that changes.
#[derive(Default)]
pub(crate) struct Looks {
    /// Empty when the pass leaves out nothing.
    steps: Vec<Look>,
    /// Of all steps, by grid slot.
    rooms: Vec<Room>,
    hidden: usize,
}

impl Looks {
    pub fn clear(&mut self) {
        self.steps.clear();
        self.rooms.clear();
        self.hidden = 0;
    }

    /// Records that were left out.
    pub fn hidden(&self) -> usize {
        self.hidden
    }

    /// Whether every step still draws the same with these `eyes`.
    pub fn hold(&self, eyes: &[Vec3]) -> bool {
        self.steps.is_empty()
            || self
                .rooms
                .iter()
                .zip(eyes)
                .all(|(room, eye)| room.has(*eye))
    }

    /// Whether one step does.
    #[inline]
    pub fn holds(&self, step: usize, eyes: &[Vec3]) -> bool {
        let look = self.steps.get(step);
        look.is_none_or(|look| look.room.has(eyes[look.slot as usize]))
    }
}

/// Decides for each record of a new list whether it is drawn.
pub(crate) struct Looking<'a> {
    /// `None`: all are.
    eyes: Option<&'a [Vec3]>,
    now: Look,
    pub looks: Looks,
}

impl<'a> Looking<'a> {
    pub fn new(eyes: Option<&'a [Vec3]>, mut looks: Looks) -> Self {
        looks.clear();
        Self {
            eyes,
            now: Look::NOTHING,
            looks,
        }
    }

    /// Whether to draw a record of a program that skips what faces away.
    #[inline]
    pub fn sees(&mut self, renderer: &VoxelRenderer, r: &DrawRecord) -> bool {
        let Some(eyes) = self.eyes.filter(|_| r.key.facing.is_some()) else {
            return true;
        };
        // All records of a chunk are in one slot.
        self.now.slot = renderer.instance_grid(r.instance);
        let seen = self.now.room.look(eyes[self.now.slot as usize], r);
        self.now.hidden += u32::from(!seen);
        seen
    }

    pub fn end_step(&mut self) {
        if self.eyes.is_some() {
            self.looks.steps.push(self.now);
            self.now = Look::NOTHING;
        }
    }

    /// Whether a step of the list before still draws the same.
    #[inline]
    pub fn keeps(&self, old: &Looks, step: usize) -> bool {
        self.eyes.is_none_or(|eyes| old.holds(step, eyes))
    }

    /// Takes over steps of the list before.
    pub fn keep(&mut self, old: &Looks, steps: std::ops::Range<usize>) {
        if self.eyes.is_some() {
            self.looks.steps.extend_from_slice(&old.steps[steps]);
        }
    }

    pub fn finish(self) -> Looks {
        let mut looks = self.looks;
        looks
            .rooms
            .resize(self.eyes.map_or(0, <[_]>::len), Room::ALL);
        for step in &looks.steps {
            let room = &mut looks.rooms[step.slot as usize];
            *room = room.and(&step.room);
            looks.hidden += step.hidden as usize;
        }
        looks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_eye_is_where_the_lines_of_sight_meet() {
        let at = DVec3::new(1000.25, -20.5, 3.0);
        let way = Vec3::new(1.0, -2.0, 0.5).normalize();
        let eye = |projection: Mat4| {
            let camera = VoxelCamera::looking(at, way, Vec3::Y, projection);
            camera.unwrap().eye()
        };
        let flip = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        let perspective = quasar_math::perspective(1.0, 1.5, 0.1, 100.0).unwrap();
        let parallel = quasar_math::orthographic(-9.0, 5.0, -4.0, 4.0, 0.0, 50.0).unwrap();
        for flip in [Mat4::IDENTITY, flip] {
            assert!((eye(flip * perspective) - Vec4::W).length() < 1e-5);
            // What moves the picture, such as steps, moves the eye.
            let moved =
                eye(flip * perspective * Mat4::from_translation(way.any_orthonormal_vector()));
            assert!((moved.truncate().length() - 1.0).abs() < 1e-4, "{moved}");
            assert_eq!(moved.w, 1.0);
            let far = eye(flip * parallel);
            assert!((far - (-way).extend(0.0)).length() < 1e-5, "{far}");
        }
    }
}
