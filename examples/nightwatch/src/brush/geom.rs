//! Planes, boxes and convex solids.

use quasar_math::Vec3;
use serde::{Deserialize, Serialize};

/// A plane: points with `normal . p - dist <= 0` are behind it (inside a
/// brush or cell made of such planes).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Plane {
    pub normal: Vec3,
    pub dist: f32,
}

impl Plane {
    pub fn new(normal: Vec3, dist: f32) -> Self {
        Self { normal, dist }
    }

    /// The plane through `point` facing `normal` (normalized here).
    pub fn through(point: Vec3, normal: Vec3) -> Self {
        let normal = normal.normalize();
        Self {
            normal,
            dist: normal.dot(point),
        }
    }

    /// Signed distance: positive in front.
    pub fn distance(&self, point: Vec3) -> f32 {
        self.normal.dot(point) - self.dist
    }

    /// The same plane facing the other way.
    pub fn flipped(&self) -> Self {
        Self {
            normal: -self.normal,
            dist: -self.dist,
        }
    }
}

/// An axis-aligned box.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn new(min: Vec3, max: Vec3) -> Self {
        Self {
            min: min.min(max),
            max: min.max(max),
        }
    }

    pub const EMPTY: Aabb = Aabb {
        min: Vec3::splat(f32::INFINITY),
        max: Vec3::splat(f32::NEG_INFINITY),
    };

    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y || self.min.z > self.max.z
    }

    pub fn union(&self, other: &Aabb) -> Aabb {
        Aabb {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    pub fn include(&mut self, p: Vec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }

    pub fn overlaps(&self, other: &Aabb) -> bool {
        self.min.cmple(other.max).all() && other.min.cmple(self.max).all()
    }

    pub fn contains(&self, p: Vec3) -> bool {
        self.min.cmple(p).all() && p.cmple(self.max).all()
    }

    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    pub fn expanded(&self, by: Vec3) -> Aabb {
        Aabb {
            min: self.min - by,
            max: self.max + by,
        }
    }

    /// The six planes of the box, facing out: -x, +x, -y, +y, -z, +z.
    pub fn planes(&self) -> Vec<Plane> {
        vec![
            Plane::new(Vec3::NEG_X, -self.min.x),
            Plane::new(Vec3::X, self.max.x),
            Plane::new(Vec3::NEG_Y, -self.min.y),
            Plane::new(Vec3::Y, self.max.y),
            Plane::new(Vec3::NEG_Z, -self.min.z),
            Plane::new(Vec3::Z, self.max.z),
        ]
    }
}

/// Whether `point` is behind every plane (within `epsilon`).
pub fn inside(planes: &[Plane], point: Vec3, epsilon: f32) -> bool {
    planes.iter().all(|p| p.distance(point) <= epsilon)
}

/// The corners of the convex solid bounded by `planes`, by intersecting
/// plane triples. Empty if the solid is empty or unbounded in a way that
/// yields no corners.
pub fn corners(planes: &[Plane]) -> Vec<Vec3> {
    let mut out: Vec<Vec3> = Vec::new();
    for i in 0..planes.len() {
        for j in i + 1..planes.len() {
            for k in j + 1..planes.len() {
                let (a, b, c) = (planes[i], planes[j], planes[k]);
                let denom = a.normal.dot(b.normal.cross(c.normal));
                if denom.abs() < 1e-6 {
                    continue;
                }
                let p = (b.normal.cross(c.normal) * a.dist
                    + c.normal.cross(a.normal) * b.dist
                    + a.normal.cross(b.normal) * c.dist)
                    / denom;
                if inside(planes, p, 1e-3) && !out.iter().any(|q| q.distance(p) < 1e-4) {
                    out.push(p);
                }
            }
        }
    }
    out
}

/// Bounds of the convex solid bounded by `planes`, if it is bounded and
/// non-empty.
pub fn solid_bounds(planes: &[Plane]) -> Option<Aabb> {
    let corners = corners(planes);
    if corners.len() < 4 {
        return None;
    }
    let mut b = Aabb::EMPTY;
    for c in corners {
        b.include(c);
    }
    // Unbounded solids have corners but miss a closing plane: check the
    // center is inside and every axis direction is closed.
    let closed = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ]
    .iter()
    .all(|d| planes.iter().any(|p| p.normal.dot(*d) > 1e-6));
    (closed && inside(planes, b.center(), 1e-3)).then_some(b)
}

/// Clips a convex polygon to the front (`distance >= -epsilon`) of `plane`.
pub fn clip_front(points: &[Vec3], plane: &Plane, epsilon: f32) -> Vec<Vec3> {
    let mut out = Vec::with_capacity(points.len() + 1);
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        let da = plane.distance(a);
        let db = plane.distance(b);
        if da >= -epsilon {
            out.push(a);
        }
        if (da >= -epsilon) != (db >= -epsilon) {
            let t = da / (da - db);
            out.push(a + (b - a) * t);
        }
    }
    out
}
