//! How cells and the numbers of the game's world belong together.
use super::Voxels;
use quasar_components::{GlobalTransform, Transform};
use quasar_math::{Affine3A, DMat3, DVec3, IVec3, Vec3};
use quasar_voxel_world::live::EDGE;

/// The cell of a voxel world that a point in the game's world is in.
pub fn cell_at(at: &GlobalTransform, point: Vec3) -> IVec3 {
    CellSpace::of(at).cell_at(point)
}

/// How a voxel world's cells and the numbers of the game's world belong
/// together. Billions of cells from the first one, 32-bit numbers no longer
/// tell one cell from the next; this counts from a [`base`](Self::base) near
/// the game's own zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellSpace {
    /// The cell that others are counted from: a chunk's corner. It is
    /// (0, 0, 0) unless that is far away.
    pub base: IVec3,
    /// From cells, counted from the base, to the game's world.
    pub place: Affine3A,
    /// From the game's world to cells counted from the base. All zeros for a
    /// world that is squashed flat.
    pub inside: Affine3A,
}

impl CellSpace {
    /// For the voxel world at `at`.
    pub fn of(at: &GlobalTransform) -> Self {
        /// Closer than this, nothing is lost by counting from the first.
        const NEAR: f64 = 4096.0;
        let own = Self {
            base: IVec3::ZERO,
            place: at.0,
            inside: inverse(at),
        };
        let turn = DMat3::from_cols(
            at.0.matrix3.x_axis.as_dvec3(),
            at.0.matrix3.y_axis.as_dvec3(),
            at.0.matrix3.z_axis.as_dvec3(),
        );
        let from = at.translation().as_dvec3();
        let middle = turn.inverse() * -from;
        if !middle.is_finite() || middle.abs().max_element() < NEAR {
            return own;
        }
        let edge = f64::from(EDGE);
        let base = (middle / edge).round() * edge;
        let corner = from + turn * base;
        let place = Affine3A {
            translation: corner.as_vec3a(),
            ..at.0
        };
        Self {
            base: base.as_ivec3(),
            place,
            inside: inverse(&GlobalTransform(place)),
        }
    }

    /// The cell that a point in the game's world is in.
    pub fn cell_at(&self, point: Vec3) -> IVec3 {
        self.base + self.inside.transform_point3(point).floor().as_ivec3()
    }

    /// Where a point in the game's world is among the cells, exactly.
    pub fn exact(&self, point: Vec3) -> DVec3 {
        self.base.as_dvec3() + self.inside.transform_point3(point).as_dvec3()
    }

    /// Where the corner of a cell is in the game's world.
    pub fn corner_of(&self, cell: IVec3) -> Vec3 {
        self.place.transform_point3((cell - self.base).as_vec3())
    }

    /// The first cell along a ray in the game's world whose block `wanted`
    /// says yes to. `reach` and the hit's distance are in cells.
    pub fn raycast(
        &self,
        voxels: &Voxels,
        from: Vec3,
        direction: Vec3,
        reach: f32,
        wanted: impl Fn(u16) -> bool,
    ) -> Option<quasar_voxel::RayHit> {
        let from = self.inside.transform_point3(from);
        let along = self.inside.transform_vector3(direction);
        voxels.raycast_from(self.base, from, along, reach, wanted)
    }
}

/// A [`Transform`] that puts a voxel world's cell (0, 0, 0) at `corner`,
/// with blocks of `size`.
pub fn placed(corner: Vec3, size: f32) -> Transform {
    Transform {
        translation: corner,
        scale: Vec3::splat(size),
        ..Transform::default()
    }
}

/// From the world to a voxel world's cells. All zeros for one that is
/// squashed flat.
fn inverse(at: &GlobalTransform) -> Affine3A {
    let inverse = at.0.inverse();
    if inverse.is_finite() {
        inverse
    } else {
        Affine3A::ZERO
    }
}
