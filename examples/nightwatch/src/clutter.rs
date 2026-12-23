//! Thousands of static props in the compound, drawn by render-3d's
//! GPU-driven [`PropRenderer`](quasar_render_3d::PropRenderer) with portal visibility from [`brush`](crate::brush):
//! the shooter fixture for Black Ops-sized prop counts.
use crate::brush::{BrushMap, Shape, contents};
use quasar_math::Mat4;
use quasar_math::Vec3;
use quasar_render_3d::{MeshData, PropInstance, PropKindId, PropSet};

/// The meshes and kinds the clutter uses.
pub struct ClutterKinds {
    pub set: PropSet,
    pub walls: PropKindId,
    pub crates: PropKindId,
    pub barrels: PropKindId,
    pub sandbags: PropKindId,
}

/// Unit cube walls, crates, barrels with three LODs, sandbags.
pub fn kinds() -> ClutterKinds {
    let mut set = PropSet::new();
    let cube = set.add_mesh(MeshData::cuboid([0.5, 0.5, 0.5]));
    let crate_mesh = set.add_mesh(MeshData::cuboid([0.35, 0.35, 0.35]));
    let barrel_near = set.add_mesh(MeshData::cylinder(0.3, 0.45, 24));
    let barrel_mid = set.add_mesh(MeshData::cylinder(0.3, 0.45, 8));
    let barrel_far = set.add_mesh(MeshData::cuboid([0.27, 0.45, 0.27]));
    let sandbag = set.add_mesh(MeshData::cuboid([0.4, 0.12, 0.22]));
    ClutterKinds {
        walls: set.add_kind(&[(cube, 1000.0)]),
        crates: set.add_kind(&[(crate_mesh, 120.0)]),
        barrels: set.add_kind(&[(barrel_near, 10.0), (barrel_mid, 30.0), (barrel_far, 120.0)]),
        sandbags: set.add_kind(&[(sandbag, 60.0)]),
        set,
    }
}

fn hash(a: u32, b: u32) -> u32 {
    let mut h = a.wrapping_mul(0x9e37_79b9) ^ b.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^ (h >> 12)
}

/// Box brushes as wall instances (no cell: always pass the cell test).
pub fn walls(map: &BrushMap, kind: PropKindId) -> Vec<PropInstance> {
    map.file()
        .brushes
        .iter()
        .filter(|b| b.contents & contents::SOLID != 0)
        .filter_map(|b| match &b.shape {
            Shape::Box { min, max } => {
                let (c, s) = ((*min + *max) * 0.5, *max - *min);
                Some(PropInstance {
                    transform: Mat4::from_translation(Vec3::new(c.x, c.y, c.z))
                        * Mat4::from_scale(Vec3::new(s.x, s.y, s.z)),
                    color: if s.y < 1.5 {
                        [0.22, 0.22, 0.24, 1.0]
                    } else {
                        [0.42, 0.40, 0.36, 1.0]
                    },
                    kind,
                    cell: None,
                })
            }
            Shape::Planes(_) => None,
        })
        .collect()
}

/// Props on a `spacing`-metre grid over every cell's floor (with aisles),
/// stacked up to three high, kept out of walls. Deterministic.
pub fn scatter(map: &BrushMap, kinds: &ClutterKinds, spacing: f32) -> Vec<PropInstance> {
    let mut out = Vec::new();
    for (cell_index, cell) in map.file().cells.iter().enumerate() {
        let Shape::Box { min, max } = &cell.shape else {
            continue;
        };
        let (nx, nz) = (
            ((max.x - min.x) / spacing) as i32,
            ((max.z - min.z) / spacing) as i32,
        );
        for iz in 1..nz {
            for ix in 1..nx {
                let h = hash(hash(cell_index as u32, ix as u32), iz as u32);
                // Leave aisles every fourth row and column.
                if ix % 4 == 0 || iz % 4 == 0 {
                    continue;
                }
                let x = min.x + ix as f32 * spacing;
                let z = min.z + iz as f32 * spacing;
                let ground = Vec3::new(x, 0.5, z);
                if map.cell_at(ground) != Some(cell_index)
                    || map.point_contents(ground) & contents::SOLID != 0
                    || map.point_contents(ground + Vec3::new(0.0, 0.5, 0.0)) & contents::SOLID != 0
                {
                    continue;
                }
                let yaw = (h % 360) as f32 * std::f32::consts::PI / 180.0;
                let stack = 1 + (h >> 9) % 3;
                let shade = ((h >> 12) % 100) as f32 / 400.0;
                for level in 0..stack {
                    let (kind, half, color) = match (h >> 4) % 3 {
                        0 => (kinds.crates, 0.35, [0.45 + shade, 0.32 + shade, 0.16, 1.0]),
                        1 => (kinds.barrels, 0.45, [0.18, 0.30 + shade, 0.20, 1.0]),
                        _ => (
                            kinds.sandbags,
                            0.12,
                            [0.50 + shade, 0.46 + shade, 0.34, 1.0],
                        ),
                    };
                    let y = half + level as f32 * half * 2.0;
                    out.push(PropInstance {
                        transform: Mat4::from_translation(Vec3::new(x, y, z))
                            * Mat4::from_rotation_y(yaw + level as f32),
                        color,
                        kind,
                        cell: Some(cell_index as u32),
                    });
                }
            }
        }
    }
    out
}
