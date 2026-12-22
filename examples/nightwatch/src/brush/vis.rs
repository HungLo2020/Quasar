//! Cells and portals: which cells and props can be seen from an eye.
//!
//! Starting in the eye's cell, the view flows through each portal it can
//! see: the portal polygon is clipped to the current view volume, and the
//! view narrows to the planes through the eye and the clipped polygon's
//! edges before entering the next cell. Cells are never re-entered along
//! the same path, so loops terminate; results are sorted.

use super::geom::{Plane, clip_front};
use super::map::BrushMap;
use quasar_math::Vec3;
use std::collections::BTreeSet;

/// A view volume: the space in front of every plane (`distance >= 0`).
pub type Frustum = Vec<Plane>;

/// Builds a view frustum for an eye looking along `forward` with `up`,
/// vertical field of view `fov_y` (radians) and `aspect` width/height.
pub fn frustum(eye: Vec3, forward: Vec3, up: Vec3, fov_y: f32, aspect: f32) -> Frustum {
    let f = forward.normalize();
    let r = f.cross(up).normalize();
    let u = r.cross(f);
    let ty = (fov_y * 0.5).tan();
    let tx = ty * aspect;
    // Each side plane holds the eye, one edge direction and the axis along
    // that edge; it faces the view direction.
    let side = |edge: Vec3, along: Vec3| {
        let plane = Plane::through(eye, edge.cross(along));
        if plane.distance(eye + f) < 0.0 {
            plane.flipped()
        } else {
            plane
        }
    };
    vec![
        side(f + r * tx, u),
        side(f - r * tx, u),
        side(f + u * ty, r),
        side(f - u * ty, r),
        Plane::through(eye, f),
    ]
}

impl BrushMap {
    /// Cells visible from `eye` within `view` (everything around the eye
    /// with `None`), sorted. Empty if the eye is in no cell.
    pub fn visible_cells(&self, eye: Vec3, view: Option<&[Plane]>) -> Vec<usize> {
        let Some(start) = self.cell_at(eye) else {
            return Vec::new();
        };
        let mut visible = BTreeSet::from([start]);
        let mut path = vec![start];
        let frustum: Frustum = view.map(<[Plane]>::to_vec).unwrap_or_default();
        self.flow(eye, start, &frustum, &mut path, &mut visible);
        visible.into_iter().collect()
    }

    /// Props in visible cells, sorted.
    pub fn visible_props(&self, eye: Vec3, view: Option<&[Plane]>) -> Vec<usize> {
        let mut props: BTreeSet<usize> = BTreeSet::new();
        for cell in self.visible_cells(eye, view) {
            props.extend(self.cell_props[cell].iter().copied());
        }
        props.into_iter().collect()
    }

    fn flow(
        &self,
        eye: Vec3,
        cell: usize,
        frustum: &[Plane],
        path: &mut Vec<usize>,
        visible: &mut BTreeSet<usize>,
    ) {
        if path.len() > 64 {
            return;
        }
        for &p in &self.cell_portals[cell] {
            let portal = &self.portals[p];
            let next = if portal.cells[0] == cell {
                portal.cells[1]
            } else {
                portal.cells[0]
            };
            if path.contains(&next) {
                continue;
            }
            let mut poly = portal.points.clone();
            for plane in frustum {
                poly = clip_front(&poly, plane, 1e-4);
                if poly.len() < 3 {
                    break;
                }
            }
            if area(&poly) < 1e-6 {
                // Clipped to a sliver: the view only grazes the portal.
                continue;
            }
            let side = portal.plane.distance(eye);
            let narrowed: Frustum = if side.abs() < 1e-3 {
                // The eye is in the portal's plane: the view passes as is.
                frustum.to_vec()
            } else {
                // Planes through the eye and each edge, facing the portal.
                let center = poly.iter().copied().sum::<Vec3>() / poly.len() as f32;
                let mut planes: Frustum = (0..poly.len())
                    .filter_map(|i| {
                        let a = poly[i] - eye;
                        let b = poly[(i + 1) % poly.len()] - eye;
                        let n = a.cross(b);
                        (n.length_squared() > 1e-10).then(|| {
                            let plane = Plane::through(eye, n);
                            if plane.distance(center) < 0.0 {
                                plane.flipped()
                            } else {
                                plane
                            }
                        })
                    })
                    .collect();
                // And only what lies beyond the portal.
                planes.push(if side > 0.0 {
                    portal.plane.flipped()
                } else {
                    portal.plane
                });
                planes
            };
            visible.insert(next);
            path.push(next);
            self.flow(eye, next, &narrowed, path, visible);
            path.pop();
        }
    }
}

/// Area of a planar convex polygon (zero for fewer than 3 points).
fn area(points: &[Vec3]) -> f32 {
    if points.len() < 3 {
        return 0.0;
    }
    let sum = (1..points.len() - 1)
        .map(|k| (points[k] - points[0]).cross(points[k + 1] - points[0]))
        .fold(Vec3::ZERO, |a, b| a + b);
    sum.length() * 0.5
}
