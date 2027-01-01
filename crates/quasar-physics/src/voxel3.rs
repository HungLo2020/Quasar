//! Voxels to collide with, for Rapier 3D (feature `voxel`).
//!
//! [`VoxelGrid`] is a world or a ship of blocks, with whole and partial cells.
//! [`smooth_trimesh`] is the shape of a chunk of smooth ground, from
//! `quasar-voxel-mesh` output. [`VoxelMass`] is what blocks weigh.
use quasar_math::{DMat3, DVec3, IVec3, Vec3};
use quasar_voxel_mesh::MeshBuffers;
use rapier3d::dynamics::MassProperties;
use rapier3d::geometry::SharedShape;
use rapier3d::math::{Pose, Vector};

mod grid;
mod sweep;
mod touch;

pub use grid::{BlockSource, Cell, EDGE, Followed, Solid, VoxelGrid, set_weight};
pub use sweep::{bounds, step};
pub use touch::narrow_phase;

/// A triangle mesh from every smooth layer of `mesh` (chunk-local units),
/// placed at grid voxel `origin` with `scale` voxels per unit.
pub fn smooth_trimesh(
    mesh: &MeshBuffers,
    origin: IVec3,
    scale: f32,
    cell_size: f32,
) -> Option<SharedShape> {
    let mut vertices: Vec<Vector> = Vec::new();
    let mut indices: Vec<[u32; 3]> = Vec::new();
    for (_, layer) in &mesh.layers {
        let base = vertices.len() as u32;
        vertices.extend(
            layer
                .vertices
                .iter()
                .map(|v| Vector::from((origin.as_vec3() + v.position * scale) * cell_size)),
        );
        indices.extend(
            layer
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| [t[0] + base, t[1] + base, t[2] + base]),
        );
    }
    if indices.is_empty() {
        return None;
    }
    SharedShape::trimesh(vertices, indices).ok()
}

/// The weight of a grid of blocks: how much, where its middle is, and how
/// hard it is to turn. Colliders of merged or hollow shapes don't know that;
/// this adds it up from the blocks. Sums of chunks can be kept, so that an
/// edit only counts its own chunk again.
///
/// ```
/// use quasar_math::Vec3;
/// use quasar_physics::voxel3::VoxelMass;
/// let mut ship = VoxelMass::default();
/// ship.add_box(Vec3::ZERO, Vec3::new(4.0, 1.0, 1.0), 2.0);
/// ship.add_box(Vec3::new(4.0, 0.0, 0.0), Vec3::new(5.0, 1.0, 1.0), 8.0);
/// assert_eq!(ship.mass(), 16.0);
/// assert_eq!(ship.center(), Vec3::new(3.25, 0.5, 0.5));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VoxelMass {
    mass: f64,
    /// Mass times place, and times xx, yy, zz, xy, yz and zx.
    first: DVec3,
    square: DVec3,
    mixed: DVec3,
}

impl VoxelMass {
    /// Adds a box from `min` to `max`, in cells, of `density` for each
    /// cell's volume.
    pub fn add_box(&mut self, min: Vec3, max: Vec3, density: f32) {
        let (min, max) = (min.as_dvec3(), max.as_dvec3());
        let size = (max - min).max(DVec3::ZERO);
        let mass = size.x * size.y * size.z * f64::from(density);
        let middle = (min + max) * 0.5;
        self.mass += mass;
        self.first += middle * mass;
        self.square += (middle * middle + size * size / 12.0) * mass;
        self.mixed += DVec3::new(
            middle.x * middle.y,
            middle.y * middle.z,
            middle.z * middle.x,
        ) * mass;
    }

    /// The mass with cells of size 1.
    pub fn mass(&self) -> f32 {
        self.mass as f32
    }

    /// Its middle, in cells.
    pub fn center(&self) -> Vec3 {
        if self.mass > 0.0 {
            (self.first / self.mass).as_vec3()
        } else {
            Vec3::ZERO
        }
    }

    /// What Rapier wants to know, for a grid with cells of `size`, placed at
    /// `pose` on its body. For
    /// [`set_additional_mass_properties`](rapier3d::dynamics::RigidBody::set_additional_mass_properties),
    /// with a density of 0 for the colliders.
    pub fn properties(&self, size: Vec3, pose: &Pose) -> MassProperties {
        if self.mass <= 0.0 {
            return MassProperties::default();
        }
        let size = size.as_dvec3();
        let mass = self.mass * size.x * size.y * size.z;
        let middle = self.first / self.mass;
        // Around its middle, and stretched.
        let square = (self.square / self.mass - middle * middle) * size * size * mass;
        let mixed = self.mixed / self.mass
            - DVec3::new(
                middle.x * middle.y,
                middle.y * middle.z,
                middle.z * middle.x,
            );
        let mixed = mixed * DVec3::new(size.x * size.y, size.y * size.z, size.z * size.x) * mass;
        let inertia = DMat3::from_cols(
            DVec3::new(square.y + square.z, -mixed.x, -mixed.z),
            DVec3::new(-mixed.x, square.x + square.z, -mixed.y),
            DVec3::new(-mixed.z, -mixed.y, square.x + square.y),
        );
        let properties = MassProperties::with_inertia_matrix(
            (middle * size).as_vec3(),
            mass as f32,
            inertia.as_mat3(),
        );
        properties.transform_by(pose)
    }
}

impl std::ops::AddAssign for VoxelMass {
    fn add_assign(&mut self, other: Self) {
        self.mass += other.mass;
        self.first += other.first;
        self.square += other.square;
        self.mixed += other.mixed;
    }
}

impl std::iter::Sum for VoxelMass {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), |mut sum, one| {
            sum += one;
            sum
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rapier3d::math::Rotation;

    #[test]
    fn a_grid_weighs_what_its_boxes_weigh() {
        // An L of two heavy boxes and a light one, stretched and turned.
        let boxes = [
            (Vec3::ZERO, Vec3::new(4.0, 1.0, 2.0), 2.0),
            (Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 5.0, 1.0), 3.0),
            (Vec3::new(3.0, 1.0, 1.0), Vec3::new(4.0, 1.5, 2.0), 0.5),
        ];
        let size = Vec3::new(0.5, 2.0, 1.0);
        let on = Pose::from_parts(
            Vector::new(3.0, -1.0, 0.5),
            Rotation::from_rotation_y(0.7) * Rotation::from_rotation_x(0.3),
        );
        let mut grid = VoxelMass::default();
        let mut right = MassProperties::default();
        for (min, max, density) in boxes {
            grid.add_box(min, max, density);
            let half = (max - min) * size * 0.5;
            let at = Pose::from_translation((min + max) * 0.5 * size);
            let one = SharedShape::cuboid(half.x, half.y, half.z).mass_properties(density);
            right += one.transform_by(&(on * at));
        }
        let made = grid.properties(size, &on);
        assert!((made.mass() - right.mass()).abs() < 1e-3);
        assert!(made.local_com.abs_diff_eq(right.local_com, 1e-4));
        let tensor = |p: &MassProperties| p.reconstruct_inertia_matrix();
        assert!(
            tensor(&made).abs_diff_eq(tensor(&right), 1e-2),
            "{} {}",
            tensor(&made),
            tensor(&right)
        );
    }
}
