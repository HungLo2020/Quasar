//! Box and ray traces against brushes (Quake's `CM_ClipBoxToBrush`, which
//! Call of Duty keeps).

use crate::geom::{Aabb, Plane};
use crate::map::BrushMap;
use quasar_math::Vec3;

/// The result of a trace.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trace {
    /// How far along the move the box got, 0 to 1.
    pub fraction: f32,
    pub end: Vec3,
    /// The plane hit, if any.
    pub plane: Option<Plane>,
    /// Contents of the solid hit (0 for none).
    pub contents: u32,
    /// Index of the solid hit: brushes first, then solid props in order.
    pub solid: Option<usize>,
    /// The start was inside a solid.
    pub start_solid: bool,
    /// The whole move was inside a solid.
    pub all_solid: bool,
}

impl Trace {
    pub fn hit(&self) -> bool {
        self.fraction < 1.0 || self.start_solid
    }
}

impl BrushMap {
    /// Sweeps a box of half-size `extents` (zero for a ray) from `start` to
    /// `end` against solids whose contents intersect `mask`. Ties between
    /// solids hit at the same fraction go to the lowest index.
    pub fn trace(&self, start: Vec3, end: Vec3, extents: Vec3, mask: u32) -> Trace {
        let mut trace = Trace {
            fraction: 1.0,
            end,
            plane: None,
            contents: 0,
            solid: None,
            start_solid: false,
            all_solid: false,
        };
        let swept = Aabb::new(start.min(end), start.max(end)).expanded(extents + Vec3::splat(1.0));
        let epsilon = self.epsilon;
        self.tree.query(&swept, &mut |i| {
            let s = &self.solids[i];
            if s.contents & mask == 0 || trace.all_solid {
                return;
            }
            clip_box_to_brush(
                &s.planes, start, end, extents, epsilon, i, s.contents, &mut trace,
            );
        });
        if trace.all_solid {
            trace.fraction = 0.0;
        }
        trace.end = start + (end - start) * trace.fraction;
        trace
    }

    /// A ray trace (zero extents).
    pub fn ray(&self, start: Vec3, end: Vec3, mask: u32) -> Trace {
        self.trace(start, end, Vec3::ZERO, mask)
    }
}

#[allow(clippy::too_many_arguments)]
fn clip_box_to_brush(
    planes: &[Plane],
    start: Vec3,
    end: Vec3,
    extents: Vec3,
    epsilon: f32,
    index: usize,
    contents: u32,
    trace: &mut Trace,
) {
    let mut enter = -1.0f32;
    let mut leave = 1.0f32;
    let mut clip: Option<Plane> = None;
    let mut get_out = false;
    let mut start_out = false;
    for plane in planes {
        // Push the plane out by the box's support along its normal.
        let dist = plane.dist + plane.normal.abs().dot(extents);
        let d1 = plane.normal.dot(start) - dist;
        let d2 = plane.normal.dot(end) - dist;
        if d2 > 0.0 {
            get_out = true;
        }
        if d1 > 0.0 {
            start_out = true;
        }
        // Completely in front of this face: no hit.
        if d1 > 0.0 && (d2 >= epsilon || d2 >= d1) {
            return;
        }
        // Completely behind: does not clip.
        if d1 <= 0.0 && d2 <= 0.0 {
            continue;
        }
        if d1 > d2 {
            let f = ((d1 - epsilon) / (d1 - d2)).max(0.0);
            if f > enter {
                enter = f;
                clip = Some(*plane);
            }
        } else {
            let f = ((d1 + epsilon) / (d1 - d2)).min(1.0);
            if f < leave {
                leave = f;
            }
        }
    }
    if !start_out {
        trace.start_solid = true;
        if !get_out {
            trace.all_solid = true;
            trace.fraction = 0.0;
            trace.contents = contents;
            trace.solid = Some(index);
        }
        return;
    }
    if enter < leave && enter > -1.0 && enter < trace.fraction {
        trace.fraction = enter.max(0.0);
        trace.plane = clip;
        trace.contents = contents;
        trace.solid = Some(index);
    }
}
