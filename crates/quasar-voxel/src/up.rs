//! Which way is up.
//!
//! Gravity, the sky, standing ground and far terrain all depend on "up".
//! Flat worlds have one up everywhere; planets and asteroids have an up that
//! depends on where you are. [`Up`] answers both ways: per cell as a
//! [`Face`] (for light, navigation and other grid rules) and per point as a
//! smooth vector (for cameras, physics and character controllers).
use crate::layout::Face;
use quasar_math::{DVec3, IVec3};

/// The up direction of a world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Up {
    /// The same everywhere (`Up::Fixed(Face::PosY)` for most worlds).
    Fixed(Face),
    /// Away from a centre, like a cube-shaped planet: a cell's up is the
    /// axis along which its middle lies furthest from `center` (ties go to
    /// Y, then X, then Z, so the answer is deterministic). `center` is a
    /// point where cells meet: the least corner of the cell of that number.
    Radial { center: IVec3 },
}

impl Default for Up {
    fn default() -> Self {
        Self::Y
    }
}

impl Up {
    /// +Y everywhere.
    pub const Y: Self = Self::Fixed(Face::PosY);

    /// The up face of the cell at `cell`.
    pub fn at(&self, cell: IVec3) -> Face {
        match *self {
            Self::Fixed(face) => face,
            Self::Radial { center } => {
                // Offsets of cell centres, doubled to stay in integers.
                let d = (cell - center) * 2 + IVec3::ONE;
                let (ax, ay, az) = (d.x.abs(), d.y.abs(), d.z.abs());
                if ay >= ax && ay >= az {
                    if d.y >= 0 { Face::PosY } else { Face::NegY }
                } else if ax >= az {
                    if d.x >= 0 { Face::PosX } else { Face::NegX }
                } else if d.z >= 0 {
                    Face::PosZ
                } else {
                    Face::NegZ
                }
            }
        }
    }

    /// Whether every cell has the same up.
    pub fn is_fixed(&self) -> bool {
        matches!(self, Self::Fixed(_))
    }

    /// A smooth unit up vector at a point in voxel units (for cameras and
    /// physics). Radial up points straight away from the centre.
    pub fn vector(&self, point: DVec3) -> DVec3 {
        match *self {
            Self::Fixed(face) => face.normal().as_dvec3(),
            Self::Radial { center } => {
                let d = point - center.as_dvec3();
                d.try_normalize().unwrap_or(DVec3::Y)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radial_up_follows_the_dominant_axis() {
        let up = Up::Radial {
            center: IVec3::ZERO,
        };
        assert_eq!(up.at(IVec3::new(0, 10, 3)), Face::PosY);
        assert_eq!(up.at(IVec3::new(0, -10, 3)), Face::NegY);
        assert_eq!(up.at(IVec3::new(12, 3, -4)), Face::PosX);
        assert_eq!(up.at(IVec3::new(-12, 3, -4)), Face::NegX);
        assert_eq!(up.at(IVec3::new(1, 2, -9)), Face::NegZ);
        // The centre cell and exact diagonals resolve the same way every time.
        assert_eq!(up.at(IVec3::ZERO), Face::PosY);
        assert_eq!(up.at(IVec3::new(5, 5, 5)), Face::PosY);
        assert_eq!(up.at(IVec3::new(5, 0, 5)), Face::PosX);
        assert!((up.vector(DVec3::new(0.0, 10.5, 0.0)) - DVec3::Y).length() < 1e-12);
        // Both ways to ask agree, on every side of the centre.
        for i in 0..12 * 12 * 12 {
            let cell = IVec3::new(i % 12, i / 12 % 12, i / 144) - 6;
            let smooth = up.vector(cell.as_dvec3() + 0.5);
            let along = smooth.dot(up.at(cell).normal().as_dvec3());
            assert!((along - smooth.abs().max_element()).abs() < 1e-12, "{cell}");
        }
        assert_eq!(Up::default().at(IVec3::new(-4, -900, 7)), Face::PosY);
    }
}
