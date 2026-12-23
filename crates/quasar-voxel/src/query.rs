//! Raycasts, density hits, AABB overlap/sweep and ordered region iteration.
//!
//! All coordinates are grid-local voxel units: voxel `v` occupies the unit
//! cube `[v, v + 1)`. Density samples sit at integer lattice points.
use crate::chunk::ChannelId;
use crate::edit::DENSITY_SCALE;
use crate::layout::{ChunkLayout, Face};
use crate::storage::{Raw, Value};
use crate::volume::{Cursor, Volume};
use quasar_math::{DVec3, IVec3, Vec3};

/// Which axis steps first when a ray crosses several cell boundaries at the
/// same distance (exact float ties). The default steps X, then Y, then Z.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TieBreak(pub [usize; 3]);

impl Default for TieBreak {
    fn default() -> Self {
        Self([0, 1, 2])
    }
}

/// Result of testing one cell during a raycast.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CellHit {
    Miss,
    /// Hit at distance `t` with surface normal face.
    Hit {
        t: f32,
        face: Option<Face>,
    },
    /// Stop the ray without a hit (e.g. leaving loaded data).
    Stop,
}

/// A ray hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    pub voxel: IVec3,
    /// Face of `voxel` the ray entered through (`None` if it started inside).
    pub face: Option<Face>,
    /// Distance along the normalised direction.
    pub t: f32,
    pub point: Vec3,
}

impl RayHit {
    /// The empty cell in front of the hit face: where a placed block goes.
    pub fn adjacent(&self) -> IVec3 {
        self.voxel + self.face.map_or(IVec3::ZERO, Face::normal)
    }
}

/// An axis-aligned box `[min, max)` in `f64` voxel units. Per-cell
/// collision boxes ([`Volume::clip_axis_boxes`], [`Volume::raycast_boxes`])
/// are relative to their cell (`[0, 1)³` is a full cube).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DAabb {
    pub min: DVec3,
    pub max: DVec3,
}

impl DAabb {
    pub const fn new(min: DVec3, max: DVec3) -> Self {
        Self { min, max }
    }
    /// The full cell `[0, 1)³`.
    pub const CELL: Self = Self::new(DVec3::ZERO, DVec3::ONE);
    pub fn translated(self, by: DVec3) -> Self {
        Self::new(self.min + by, self.max + by)
    }
}

/// A hit on a per-cell box ([`Volume::raycast_boxes`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxHit {
    pub voxel: IVec3,
    /// The face of the box the ray entered through (`None` if it started
    /// inside the box).
    pub face: Option<Face>,
    /// Distance along the normalised direction.
    pub t: f64,
    pub point: DVec3,
    /// Which of the cell's boxes was hit.
    pub box_index: usize,
}

/// Information about the cell being visited.
#[derive(Clone, Copy, Debug)]
pub struct CellVisit {
    pub voxel: IVec3,
    pub entry_face: Option<Face>,
    pub t_enter: f32,
    pub t_exit: f32,
}

/// DDA traversal (Amanatides–Woo) through unit cells. `visit` decides hits;
/// traversal is exact and deterministic under `tie`. A direction, origin or
/// distance that is not finite hits nothing, and no ray is followed for more
/// than 2^24 units.
pub fn traverse(
    origin: Vec3,
    direction: Vec3,
    max_distance: f32,
    tie: TieBreak,
    mut visit: impl FnMut(&CellVisit) -> CellHit,
) -> Option<RayHit> {
    let length = direction.length();
    if !(length.is_finite() && length > 0.0 && origin.is_finite() && max_distance.is_finite()) {
        return None;
    }
    // Further out, an `f32` can't tell one cell from the next.
    let max_distance = max_distance.min(16_777_215.0);
    let dir = direction / length;
    let mut cell = origin.floor().as_ivec3();
    let step = IVec3::new(sign(dir.x), sign(dir.y), sign(dir.z));
    let next_boundary = |o: f32, c: i32, s: i32| {
        if s > 0 {
            (c + 1) as f32 - o
        } else {
            o - c as f32
        }
    };
    let mut t_max = Vec3::new(
        axis_t(next_boundary(origin.x, cell.x, step.x), dir.x),
        axis_t(next_boundary(origin.y, cell.y, step.y), dir.y),
        axis_t(next_boundary(origin.z, cell.z, step.z), dir.z),
    );
    let t_delta = Vec3::new(axis_t(1.0, dir.x), axis_t(1.0, dir.y), axis_t(1.0, dir.z));
    let mut t = 0.0f32;
    let mut entry: Option<Face> = None;
    loop {
        let t_exit = t_max.min_element();
        let info = CellVisit {
            voxel: cell,
            entry_face: entry,
            t_enter: t,
            t_exit,
        };
        match visit(&info) {
            CellHit::Miss => {}
            CellHit::Stop => return None,
            CellHit::Hit { t: hit, face } => {
                return Some(RayHit {
                    voxel: cell,
                    face,
                    t: hit,
                    point: origin + dir * hit,
                });
            }
        }
        // Pick the axis with the smallest t_max; exact ties follow `tie`.
        let mut axis = tie.0[0];
        for &candidate in &tie.0[1..] {
            if t_max[candidate] < t_max[axis] {
                axis = candidate;
            }
        }
        t = t_max[axis];
        if t > max_distance {
            return None;
        }
        cell[axis] += step[axis];
        t_max[axis] += t_delta[axis];
        entry = Face::from_index(axis * 2 + usize::from(step[axis] < 0));
    }
}

fn sign(v: f32) -> i32 {
    if v > 0.0 {
        1
    } else if v < 0.0 {
        -1
    } else {
        0
    }
}

fn axis_t(distance: f32, d: f32) -> f32 {
    if d == 0.0 {
        f32::INFINITY
    } else {
        distance / d.abs()
    }
}

impl<L: ChunkLayout> Volume<L> {
    /// First voxel along the ray for which `solid(voxel, value)` holds.
    /// In a chunk with the same value everywhere, `solid` is asked once and
    /// the chunk skipped if it says no. So it may only go by the position
    /// where values differ; use [`traverse`] to go by the position alone.
    pub fn raycast<T: Value>(
        &self,
        channel: ChannelId<T>,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        tie: TieBreak,
        mut solid: impl FnMut(IVec3, T) -> bool,
    ) -> Option<RayHit> {
        let mut cursor = Cursor::default();
        let mut skip_chunk: Option<IVec3> = None;
        traverse(origin, direction, max_distance, tie, |visit| {
            let chunk = L::chunk_of(visit.voxel);
            if skip_chunk == Some(chunk) {
                return CellHit::Miss;
            }
            let uniform = match self.chunk(chunk) {
                None => Some(<T::Raw as Raw>::from_u32(self.default_raw(channel.index()))),
                Some(c) => c.storage(channel).uniform(),
            };
            if let Some(raw) = uniform
                && !solid(visit.voxel, T::from_raw(raw))
            {
                skip_chunk = Some(chunk);
                return CellHit::Miss;
            }
            skip_chunk = None;
            let value = self.get_with(&mut cursor, channel, visit.voxel);
            if solid(visit.voxel, value) {
                CellHit::Hit {
                    t: visit.t_enter,
                    face: visit.entry_face,
                }
            } else {
                CellHit::Miss
            }
        })
    }

    /// Trilinear density (in voxels, positive inside) at a lattice-space point.
    pub fn sample_density(&self, channel: ChannelId<i8>, p: Vec3) -> f32 {
        let base = p.floor();
        let f = p - base;
        let b = base.as_ivec3();
        let d = |x: i32, y: i32, z: i32| f32::from(self.get(channel, b + IVec3::new(x, y, z)));
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let x00 = lerp(d(0, 0, 0), d(1, 0, 0), f.x);
        let x10 = lerp(d(0, 1, 0), d(1, 1, 0), f.x);
        let x01 = lerp(d(0, 0, 1), d(1, 0, 1), f.x);
        let x11 = lerp(d(0, 1, 1), d(1, 1, 1), f.x);
        lerp(lerp(x00, x10, f.y), lerp(x01, x11, f.y), f.z) / DENSITY_SCALE
    }

    /// Density gradient (outward surface normal is `-gradient`).
    pub fn density_normal(&self, channel: ChannelId<i8>, p: Vec3) -> Vec3 {
        let e = 0.5;
        let g = Vec3::new(
            self.sample_density(channel, p + Vec3::X * e)
                - self.sample_density(channel, p - Vec3::X * e),
            self.sample_density(channel, p + Vec3::Y * e)
                - self.sample_density(channel, p - Vec3::Y * e),
            self.sample_density(channel, p + Vec3::Z * e)
                - self.sample_density(channel, p - Vec3::Z * e),
        );
        (-g).normalize_or_zero()
    }

    /// First crossing of the density surface along the ray, refined by
    /// bisection; `point` is on the surface and `face` is the dominant axis
    /// of the surface normal. Steps `step` voxels at a time (0.25 is
    /// accurate for typical brushes).
    pub fn raycast_density(
        &self,
        channel: ChannelId<i8>,
        origin: Vec3,
        direction: Vec3,
        max_distance: f32,
        step: f32,
    ) -> Option<(RayHit, Vec3)> {
        let dir = direction.normalize_or_zero();
        if dir == Vec3::ZERO || !max_distance.is_finite() || step.is_nan() || step <= 0.0 {
            return None;
        }
        let mut t = 0.0;
        let mut previous = self.sample_density(channel, origin);
        if previous >= 0.0 {
            let normal = self.density_normal(channel, origin);
            return Some((
                RayHit {
                    voxel: origin.floor().as_ivec3(),
                    face: None,
                    t: 0.0,
                    point: origin,
                },
                normal,
            ));
        }
        while t < max_distance {
            let next = (t + step).min(max_distance);
            if next == t {
                return None; // the steps are lost in rounding this far out
            }
            let value = self.sample_density(channel, origin + dir * next);
            if value >= 0.0 {
                let (mut lo, mut hi) = (t, next);
                let mut lo_value = previous;
                for _ in 0..16 {
                    let mid = (lo + hi) * 0.5;
                    let v = self.sample_density(channel, origin + dir * mid);
                    if (v >= 0.0) == (lo_value >= 0.0) {
                        lo = mid;
                        lo_value = v;
                    } else {
                        hi = mid;
                    }
                }
                let point = origin + dir * hi;
                let normal = self.density_normal(channel, point);
                let axis = normal.abs().max_position();
                let face = Face::from_index(axis * 2 + usize::from(normal[axis] > 0.0));
                return Some((
                    RayHit {
                        voxel: (point - normal * 0.01).floor().as_ivec3(),
                        face,
                        t: hi,
                        point,
                    },
                    normal,
                ));
            }
            previous = value;
            t = next;
        }
        None
    }

    /// Whether any solid cell overlaps the box `[min, max)`.
    pub fn overlaps<T: Value>(
        &self,
        channel: ChannelId<T>,
        min: Vec3,
        max: Vec3,
        mut solid: impl FnMut(IVec3, T) -> bool,
    ) -> bool {
        let mut cursor = Cursor::default();
        let lo = min.floor().as_ivec3();
        let hi = max.ceil().as_ivec3() - IVec3::ONE;
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let v = IVec3::new(x, y, z);
                    if solid(v, self.get_with(&mut cursor, channel, v)) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Sweeps the box `[min, max)` by `delta` and returns the first contact
    /// fraction in `[0, 1]` with the face of the solid cell that was hit. A
    /// cell that the box touches and moves into is hit at 0; one that it
    /// already overlaps is not hit.
    pub fn sweep_aabb<T: Value>(
        &self,
        channel: ChannelId<T>,
        min: Vec3,
        max: Vec3,
        delta: Vec3,
        mut solid: impl FnMut(IVec3, T) -> bool,
    ) -> Option<(f32, Face)> {
        let lo = (min.min(min + delta)).floor().as_ivec3();
        let hi = (max.max(max + delta)).ceil().as_ivec3();
        let mut cursor = Cursor::default();
        let mut best: Option<(f32, Face)> = None;
        for y in lo.y..hi.y {
            for z in lo.z..hi.z {
                for x in lo.x..hi.x {
                    let v = IVec3::new(x, y, z);
                    if !solid(v, self.get_with(&mut cursor, channel, v)) {
                        continue;
                    }
                    // Minkowski: expand the cell by the box and ray-cast its centre.
                    let cmin = v.as_vec3() - (max - min) * 0.5;
                    let cmax = v.as_vec3() + Vec3::ONE + (max - min) * 0.5;
                    let start = (min + max) * 0.5;
                    let mut t_enter = 0.0f32;
                    let mut t_exit = 1.0f32;
                    let mut face = None;
                    let mut hit = true;
                    for axis in 0..3 {
                        let (s, d) = (start[axis], delta[axis]);
                        if d.abs() < 1e-12 {
                            if s <= cmin[axis] || s >= cmax[axis] {
                                hit = false;
                                break;
                            }
                            continue;
                        }
                        let mut t0 = (cmin[axis] - s) / d;
                        let mut t1 = (cmax[axis] - s) / d;
                        let mut f = Face::from_index(axis * 2).unwrap();
                        if t0 > t1 {
                            std::mem::swap(&mut t0, &mut t1);
                            f = Face::from_index(axis * 2 + 1).unwrap();
                        }
                        // Resting against the cell, but for rounding.
                        if t0 < 0.0 && t0 * d.abs() >= -1e-6 * (1.0 + s.abs()) {
                            t0 = 0.0;
                        }
                        if t0 > t_enter || (t0 == t_enter && face.is_none()) {
                            t_enter = t0;
                            face = Some(f);
                        }
                        t_exit = t_exit.min(t1);
                        if t_enter >= t_exit {
                            hit = false;
                            break;
                        }
                    }
                    if hit
                        && let Some(face) = face
                        && best.is_none_or(|(t, _)| t_enter < t)
                    {
                        best = Some((t_enter, face));
                    }
                }
            }
        }
        best
    }

    /// Clips a move of the box `[min, max)` along one `axis` (0 = X, 1 = Y,
    /// 2 = Z) against the solid cells: returns the distance the box may move
    /// (the same sign as `distance`, never into a solid cell). Cells that
    /// only touch the box within `epsilon` on the other two axes, or that the
    /// box already overlaps, do not block. `f64` throughout, so world-scale
    /// coordinates stay exact. Character controllers clip one axis at a time
    /// in their own order, then try a step-up; those rules stay in the game.
    #[allow(clippy::too_many_arguments)]
    pub fn clip_axis<T: Value>(
        &self,
        channel: ChannelId<T>,
        min: DVec3,
        max: DVec3,
        axis: usize,
        distance: f64,
        epsilon: f64,
        mut solid: impl FnMut(IVec3, T) -> bool,
    ) -> f64 {
        self.clip_axis_boxes(
            channel,
            min,
            max,
            axis,
            distance,
            epsilon,
            |cell, value, out| {
                if solid(cell, value) {
                    out.push(DAabb::CELL);
                }
            },
        )
    }

    /// [`clip_axis`](Self::clip_axis) against per-cell collision boxes:
    /// `boxes(cell, value, out)` pushes the cell's boxes relative to the cell
    /// (slabs, stairs, fences). A box may reach up to one cell beyond its own
    /// (a fence 1.5 tall); cells one beyond the swept box are asked too.
    #[allow(clippy::too_many_arguments)]
    pub fn clip_axis_boxes<T: Value>(
        &self,
        channel: ChannelId<T>,
        min: DVec3,
        max: DVec3,
        axis: usize,
        distance: f64,
        epsilon: f64,
        mut boxes: impl FnMut(IVec3, T, &mut Vec<DAabb>),
    ) -> f64 {
        assert!(axis < 3, "axis must be 0, 1 or 2");
        if distance == 0.0 || !distance.is_finite() {
            return if distance.is_finite() { 0.0 } else { distance };
        }
        let mut swept_min = min;
        let mut swept_max = max;
        if distance > 0.0 {
            swept_max[axis] += distance;
        } else {
            swept_min[axis] += distance;
        }
        let lo = (swept_min - DVec3::ONE).floor().as_ivec3();
        let hi = (swept_max + DVec3::ONE).floor().as_ivec3();
        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut cursor = Cursor::default();
        let mut scratch = Vec::new();
        let mut d = distance;
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let cell = IVec3::new(x, y, z);
                    scratch.clear();
                    boxes(
                        cell,
                        self.get_with(&mut cursor, channel, cell),
                        &mut scratch,
                    );
                    for local in &scratch {
                        let shape = local.translated(cell.as_dvec3());
                        // Must overlap on the other two axes by more than
                        // epsilon.
                        if shape.max[a] - epsilon <= min[a]
                            || shape.min[a] + epsilon >= max[a]
                            || shape.max[b] - epsilon <= min[b]
                            || shape.min[b] + epsilon >= max[b]
                        {
                            continue;
                        }
                        if d > 0.0 && shape.min[axis] >= max[axis] - epsilon {
                            d = d.min(shape.min[axis] - max[axis]);
                        } else if d < 0.0 && shape.max[axis] <= min[axis] + epsilon {
                            d = d.max(shape.max[axis] - min[axis]);
                        }
                    }
                }
            }
        }
        // A box within epsilon of a shape may report a tiny opposite move:
        // never move backwards.
        if distance > 0.0 {
            d.max(0.0)
        } else {
            d.min(0.0)
        }
    }

    /// The first per-cell box along a ray (`f64`): exact distance, hit face
    /// and point on the box, not only the cell entry. `boxes` is as for
    /// [`clip_axis_boxes`](Self::clip_axis_boxes) (boxes are tested from
    /// the cell that owns them). Cells with no boxes are passed through.
    pub fn raycast_boxes<T: Value>(
        &self,
        channel: ChannelId<T>,
        origin: DVec3,
        direction: DVec3,
        max_distance: f64,
        mut boxes: impl FnMut(IVec3, T, &mut Vec<DAabb>),
    ) -> Option<BoxHit> {
        let length = direction.length();
        if length == 0.0 || !length.is_finite() || !max_distance.is_finite() {
            return None;
        }
        let dir = direction / length;
        let mut cell = origin.floor().as_ivec3();
        let step = IVec3::new(
            dir.x.signum() as i32,
            dir.y.signum() as i32,
            dir.z.signum() as i32,
        );
        let next_boundary = |o: f64, c: i32, d: f64| {
            if d > 0.0 {
                (f64::from(c) + 1.0 - o) / d
            } else if d < 0.0 {
                (f64::from(c) - o) / d
            } else {
                f64::INFINITY
            }
        };
        let mut t_max = DVec3::new(
            next_boundary(origin.x, cell.x, dir.x),
            next_boundary(origin.y, cell.y, dir.y),
            next_boundary(origin.z, cell.z, dir.z),
        );
        let t_delta = DVec3::new(
            if dir.x != 0.0 {
                1.0 / dir.x.abs()
            } else {
                f64::INFINITY
            },
            if dir.y != 0.0 {
                1.0 / dir.y.abs()
            } else {
                f64::INFINITY
            },
            if dir.z != 0.0 {
                1.0 / dir.z.abs()
            } else {
                f64::INFINITY
            },
        );
        let mut cursor = Cursor::default();
        let mut scratch = Vec::new();
        let mut best: Option<BoxHit> = None;
        let mut t_enter = 0.0f64;
        while t_enter <= max_distance && best.is_none_or(|hit| hit.t >= t_enter) {
            scratch.clear();
            boxes(
                cell,
                self.get_with(&mut cursor, channel, cell),
                &mut scratch,
            );
            for (index, local) in scratch.iter().enumerate() {
                let shape = local.translated(cell.as_dvec3());
                let mut near = f64::NEG_INFINITY;
                let mut far = f64::INFINITY;
                let mut face = None;
                let mut miss = false;
                for axis in 0..3 {
                    let (o, d) = (origin[axis], dir[axis]);
                    if d == 0.0 {
                        if o < shape.min[axis] || o >= shape.max[axis] {
                            miss = true;
                            break;
                        }
                        continue;
                    }
                    let (mut t0, mut t1) = ((shape.min[axis] - o) / d, (shape.max[axis] - o) / d);
                    // Entering through the min side is the box's negative face.
                    let mut f = Face::from_index(axis * 2);
                    if t0 > t1 {
                        std::mem::swap(&mut t0, &mut t1);
                        f = Face::from_index(axis * 2 + 1);
                    }
                    if t0 > near {
                        near = t0;
                        face = f;
                    }
                    far = far.min(t1);
                }
                if miss || near > far || far < 0.0 {
                    continue;
                }
                let (t, face) = if near < 0.0 {
                    (0.0, None)
                } else {
                    (near, face)
                };
                if t <= max_distance && best.is_none_or(|hit| t < hit.t) {
                    best = Some(BoxHit {
                        voxel: cell,
                        face,
                        t,
                        point: origin + dir * t,
                        box_index: index,
                    });
                }
            }
            // Step to the next cell.
            let axis = if t_max.x <= t_max.y && t_max.x <= t_max.z {
                0
            } else if t_max.y <= t_max.z {
                1
            } else {
                2
            };
            if !t_max[axis].is_finite() {
                break;
            }
            t_enter = t_max[axis];
            cell[axis] += step[axis];
            t_max[axis] += t_delta[axis];
        }
        best
    }

    /// Visits every voxel in the inclusive box in `y`, `z`, `x` order.
    pub fn for_each_in_box<T: Value>(
        &self,
        channel: ChannelId<T>,
        min: IVec3,
        max: IVec3,
        mut visit: impl FnMut(IVec3, T),
    ) {
        let mut cursor = Cursor::default();
        let (lo, hi) = (min.min(max), min.max(max));
        for y in lo.y..=hi.y {
            for z in lo.z..=hi.z {
                for x in lo.x..=hi.x {
                    let v = IVec3::new(x, y, z);
                    visit(v, self.get_with(&mut cursor, channel, v));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::Schema;
    use crate::edit::{Brush, BrushOp, BrushShape, EditBatch, EditOptions};
    use crate::layout::Cube16;
    use crate::storage::StorageKind;

    fn blocks() -> (Volume<Cube16>, ChannelId<u16>) {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, 0u16);
        (Volume::new(schema), block)
    }

    #[test]
    fn rays_without_an_end_come_back() {
        let mut schema = crate::Schema::new();
        let block = schema.channel("block", crate::StorageKind::Paletted, 0u16);
        let density = schema.channel("density", crate::StorageKind::Dense, -127i8);
        let volume = Volume::<crate::Cube16>::new(schema);
        let from = Vec3::splat(0.5);
        for far in [f32::INFINITY, f32::NAN] {
            let hit = volume.raycast_density(density, from, Vec3::X, far, 0.25);
            assert_eq!(hit, None);
            let boxes = |_, _, _: &mut Vec<DAabb>| {};
            let hit = volume.raycast_boxes(block, from.as_dvec3(), DVec3::X, f64::from(far), boxes);
            assert_eq!(hit, None);
        }
        // Past 2^24, adding 1 to a distance does nothing.
        let mut cells = 0;
        let hit = traverse(from, Vec3::X, f32::MAX, TieBreak::default(), |_| {
            cells += 1;
            CellHit::Miss
        });
        assert_eq!(hit, None);
        assert!(cells < 17_000_000, "{cells}");
    }

    #[test]
    fn clip_axis_stops_at_cells_and_slides_past_touching_ones() {
        let (mut volume, block) = blocks();
        // A wall at x = 5 and a slab (lower half) at (2, 0, 0).
        for y in 0..4 {
            volume.set(block, IVec3::new(5, y, 0), 1);
        }
        volume.set(block, IVec3::new(2, 0, 0), 2);
        let solid = |_: IVec3, v: u16| v == 1;
        let (min, max) = (DVec3::new(0.2, 1.0, 0.2), DVec3::new(0.8, 2.8, 0.8));
        let moved = volume.clip_axis(block, min, max, 0, 10.0, 1e-7, solid);
        assert_eq!(moved, 5.0 - 0.8);
        assert_eq!(
            volume.clip_axis(block, min, max, 0, -3.0, 1e-7, solid),
            -3.0
        );
        // Standing on y = 1.0: the slab cell below only touches, so moving
        // along X is free, and falling is stopped by the floor-less air.
        let (min, max) = (DVec3::new(1.2, 1.0, 0.2), DVec3::new(1.8, 2.8, 0.8));
        let boxes = |_: IVec3, v: u16, out: &mut Vec<DAabb>| match v {
            1 => out.push(DAabb::CELL),
            2 => out.push(DAabb::new(DVec3::ZERO, DVec3::new(1.0, 0.5, 1.0))),
            _ => {}
        };
        assert_eq!(
            volume.clip_axis_boxes(block, min, max, 0, 2.0, 1e-7, boxes),
            2.0
        );
        // Over the slab, falling stops on its top half-way down the cell.
        let (min, max) = (DVec3::new(2.2, 1.0, 0.2), DVec3::new(2.8, 2.8, 0.8));
        assert_eq!(
            volume.clip_axis_boxes(block, min, max, 1, -2.0, 1e-7, boxes),
            -0.5
        );
        // World-scale coordinates stay exact in f64.
        let far = 30_000_000.0;
        volume.set(block, IVec3::new(30_000_005, 0, 0), 1);
        let (min, max) = (
            DVec3::new(far + 0.2, 0.0, 0.2),
            DVec3::new(far + 0.8, 0.9, 0.8),
        );
        let moved = volume.clip_axis(block, min, max, 0, 10.0, 1e-7, solid);
        assert_eq!(max.x + moved, far + 5.0);
    }

    #[test]
    fn box_raycasts_report_the_exact_box_face_and_distance() {
        let (mut volume, block) = blocks();
        volume.set(block, IVec3::new(4, 0, 0), 2);
        let boxes = |_: IVec3, v: u16, out: &mut Vec<DAabb>| {
            if v == 2 {
                out.push(DAabb::new(DVec3::ZERO, DVec3::new(1.0, 0.5, 1.0)));
            }
        };
        // Over the slab's top half: no hit in that cell.
        let miss = volume.raycast_boxes(block, DVec3::new(0.5, 0.75, 0.5), DVec3::X, 10.0, boxes);
        assert_eq!(miss, None);
        let hit = volume
            .raycast_boxes(block, DVec3::new(0.5, 0.25, 0.5), DVec3::X, 10.0, boxes)
            .unwrap();
        assert_eq!(
            (hit.voxel, hit.face, hit.t),
            (IVec3::new(4, 0, 0), Some(Face::NegX), 3.5)
        );
        // From above: hits the slab's top face half-way into the cell.
        let hit = volume
            .raycast_boxes(block, DVec3::new(4.5, 3.0, 0.5), DVec3::NEG_Y, 10.0, boxes)
            .unwrap();
        assert_eq!((hit.face, hit.t, hit.point.y), (Some(Face::PosY), 2.5, 0.5));
    }

    #[test]
    fn raycasts_hit_the_first_solid_cell_and_report_the_entry_face() {
        let (mut volume, block) = blocks();
        volume.set(block, IVec3::new(40, 2, 2), 1);
        volume.set(block, IVec3::new(-20, 2, 2), 1);
        let hit = volume
            .raycast(
                block,
                Vec3::new(0.5, 2.5, 2.5),
                Vec3::X,
                100.0,
                TieBreak::default(),
                |_, v| v != 0,
            )
            .unwrap();
        assert_eq!(hit.voxel, IVec3::new(40, 2, 2));
        assert_eq!(hit.face, Some(Face::NegX));
        assert!((hit.t - 39.5).abs() < 1e-4);
        assert_eq!(hit.adjacent(), IVec3::new(39, 2, 2));
        let back = volume
            .raycast(
                block,
                Vec3::new(0.5, 2.5, 2.5),
                -Vec3::X,
                100.0,
                TieBreak::default(),
                |_, v| v != 0,
            )
            .unwrap();
        assert_eq!(back.face, Some(Face::PosX));
        assert!(
            volume
                .raycast(
                    block,
                    Vec3::new(0.5, 2.5, 2.5),
                    Vec3::Y,
                    100.0,
                    TieBreak::default(),
                    |_, v| v != 0
                )
                .is_none()
        );
        assert!(
            traverse(Vec3::ZERO, Vec3::ZERO, 1.0, TieBreak::default(), |_| {
                CellHit::Miss
            })
            .is_none()
        );
    }

    #[test]
    fn ties_follow_the_policy_and_traversal_matches_brute_force() {
        // A diagonal ray through a lattice corner crosses x and y at once.
        let mut visited = Vec::new();
        traverse(
            Vec3::new(0.5, 0.5, 0.5),
            Vec3::new(1.0, 1.0, 0.0),
            2.0,
            TieBreak([1, 0, 2]),
            |v| {
                visited.push(v.voxel);
                CellHit::Miss
            },
        );
        assert_eq!(
            visited[1],
            IVec3::new(0, 1, 0),
            "Y steps first under this policy"
        );
        let mut default_order = Vec::new();
        traverse(
            Vec3::new(0.5, 0.5, 0.5),
            Vec3::new(1.0, 1.0, 0.0),
            2.0,
            TieBreak::default(),
            |v| {
                default_order.push(v.voxel);
                CellHit::Miss
            },
        );
        assert_eq!(default_order[1], IVec3::new(1, 0, 0));
        // Every visited cell actually intersects the ray segment.
        let mut rng = quasar_core::Rng::seed_from_u64(5);
        for _ in 0..200 {
            let o = Vec3::new(
                rng.range_f32(-5.0..5.0),
                rng.range_f32(-5.0..5.0),
                rng.range_f32(-5.0..5.0),
            );
            let d = Vec3::new(
                rng.range_f32(-1.0..1.0),
                rng.range_f32(-1.0..1.0),
                rng.range_f32(-1.0..1.0),
            );
            let mut prev: Option<IVec3> = None;
            traverse(o, d, 10.0, TieBreak::default(), |v| {
                if let Some(p) = prev {
                    assert_eq!((v.voxel - p).abs().element_sum(), 1, "face-adjacent steps");
                }
                prev = Some(v.voxel);
                CellHit::Miss
            });
        }
    }

    #[test]
    fn density_rays_find_the_surface() {
        let mut schema = Schema::new();
        let density = schema.channel("density", StorageKind::Dense, -127i8);
        let mut volume = Volume::<Cube16>::new(schema);
        let mut batch = EditBatch::new();
        batch.brush(Brush::new(
            BrushShape::Sphere {
                center: Vec3::new(20.0, 0.0, 0.0),
                radius: 6.0,
            },
            BrushOp::Add,
            density,
        ));
        volume.apply(&batch, EditOptions::default());
        let (hit, normal) = volume
            .raycast_density(density, Vec3::ZERO, Vec3::X, 50.0, 0.25)
            .unwrap();
        assert!((hit.point.x - 14.0).abs() < 0.2, "{:?}", hit.point);
        assert!(normal.x < -0.9, "{normal}");
        assert_eq!(hit.face, Some(Face::NegX));
        assert!(
            volume
                .raycast_density(density, Vec3::ZERO, -Vec3::X, 50.0, 0.25)
                .is_none()
        );
    }

    #[test]
    fn boxes_overlap_and_sweep_against_solid_cells() {
        let (mut volume, block) = blocks();
        for x in 0..4 {
            for z in 0..4 {
                volume.set(block, IVec3::new(x, 0, z), 1);
            }
        }
        let solid = |_: IVec3, v: u16| v != 0;
        assert!(volume.overlaps(
            block,
            Vec3::new(1.0, 0.5, 1.0),
            Vec3::new(1.5, 1.5, 1.5),
            solid
        ));
        assert!(!volume.overlaps(
            block,
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(1.5, 2.0, 1.5),
            solid
        ));
        let (t, face) = volume
            .sweep_aabb(
                block,
                Vec3::new(1.0, 3.0, 1.0),
                Vec3::new(1.6, 4.8, 1.6),
                Vec3::new(0.0, -5.0, 0.0),
                solid,
            )
            .unwrap();
        assert!((t - 0.4).abs() < 1e-4, "{t}");
        assert_eq!(face, Face::PosY);
        assert!(
            volume
                .sweep_aabb(
                    block,
                    Vec3::new(10.0, 3.0, 1.0),
                    Vec3::new(10.6, 4.8, 1.6),
                    Vec3::new(0.0, -5.0, 0.0),
                    solid
                )
                .is_none()
        );
        let mut count = 0;
        let mut order = Vec::new();
        volume.for_each_in_box(
            block,
            IVec3::new(0, 0, 0),
            IVec3::new(1, 0, 1),
            |v, value| {
                count += usize::from(value != 0);
                order.push(v);
            },
        );
        assert_eq!(count, 4);
        assert_eq!(order[1], IVec3::new(1, 0, 0), "x fastest");
    }

    #[test]
    fn a_box_against_a_wall_does_not_go_through_it() {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, 0u16);
        let mut volume = Volume::<Cube16>::new(schema);
        for x in [1, 300] {
            volume.set(block, IVec3::new(x, 0, 0), 1);
        }
        let solid = |_: IVec3, v: u16| v != 0;
        for wall in [1.0f32, 300.0] {
            for size in [1.0f32, 0.6, 0.3] {
                let max = Vec3::new(wall, 0.9, 0.9);
                let min = Vec3::new(wall - size, 0.1, 0.1);
                let sweep = |delta| volume.sweep_aabb(block, min, max, delta, solid);
                assert_eq!(sweep(Vec3::X), Some((0.0, Face::NegX)));
                assert_eq!(sweep(-Vec3::X * 0.1), None);
                assert_eq!(sweep(Vec3::Y), None, "along it");
                assert!(
                    !volume.overlaps(block, min, max, solid),
                    "{wall} only touches"
                );
                let into = Vec3::X * 0.01;
                assert!(volume.overlaps(block, min + into, max + into, solid));
            }
        }
    }
}
