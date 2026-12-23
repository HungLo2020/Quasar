//! Back-to-front ordering for translucent quads.
use crate::quad::Quad;
use quasar_math::Vec3;

/// Produces a draw order (indices into the quads) for a camera position in
/// the same space as the quads. Returns whether the order changed.
pub trait TranslucentSorter {
    fn sort(&mut self, quads: &[Quad], camera: Vec3, order: &mut Vec<u32>) -> bool;
}

/// What sorting needs of one quad: a point on its plane, its normal and
/// its centre. A mesher on a worker thread can keep these (36 bytes a quad)
/// instead of whole [`Quad`]s once it has encoded the quads itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SortKey {
    /// Any point on the quad's plane (e.g. its first corner).
    pub point: Vec3,
    pub normal: Vec3,
    pub centre: Vec3,
}

impl SortKey {
    pub fn of(quad: &Quad) -> Self {
        Self {
            point: quad.positions[0],
            normal: quad.normal,
            centre: quad.centroid(),
        }
    }
}

impl CentroidSorter {
    /// [`TranslucentSorter::sort`] over [`SortKey`]s.
    pub fn sort_keys(&mut self, keys: &[SortKey], camera: Vec3, order: &mut Vec<u32>) -> bool {
        self.keyed.clear();
        self.keyed.extend(
            keys.iter()
                .enumerate()
                .map(|(i, k)| ((k.centre - camera).length_squared(), i as u32)),
        );
        self.finish(order)
    }

    fn finish(&mut self, order: &mut Vec<u32>) -> bool {
        self.keyed
            .sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let changed = order.len() != self.keyed.len()
            || order.iter().zip(&self.keyed).any(|(o, k)| *o != k.1);
        order.clear();
        order.extend(self.keyed.iter().map(|k| k.1));
        changed
    }
}

impl PlaneSorter {
    /// [`TranslucentSorter::sort`] over [`SortKey`]s: the same order for
    /// keys made with [`SortKey::of`].
    pub fn sort_keys(&mut self, keys: &[SortKey], camera: Vec3, order: &mut Vec<u32>) -> bool {
        if self.crossed(
            keys.iter().map(|k| (k.point, k.normal)),
            keys.len(),
            camera,
            order,
        ) {
            self.inner.sort_keys(keys, camera, order)
        } else {
            false
        }
    }

    fn crossed(
        &mut self,
        planes: impl Iterator<Item = (Vec3, Vec3)>,
        count: usize,
        camera: Vec3,
        order: &[u32],
    ) -> bool {
        let mut crossed = self.quad_count != count || order.len() != count;
        if self.sides.len() != count {
            self.sides.resize(count, false);
            crossed = true;
        }
        for (side, (point, normal)) in self.sides.iter_mut().zip(planes) {
            let front = (camera - point).dot(normal) >= 0.0;
            if *side != front {
                *side = front;
                crossed = true;
            }
        }
        self.quad_count = count;
        crossed
    }
}

/// Sorts by centroid distance, farthest first; ties keep emission order.
#[derive(Clone, Debug, Default)]
pub struct CentroidSorter {
    keyed: Vec<(f32, u32)>,
}

impl TranslucentSorter for CentroidSorter {
    fn sort(&mut self, quads: &[Quad], camera: Vec3, order: &mut Vec<u32>) -> bool {
        self.keyed.clear();
        self.keyed.extend(
            quads
                .iter()
                .enumerate()
                .map(|(i, q)| ((q.centroid() - camera).length_squared(), i as u32)),
        );
        self.finish(order)
    }
}

/// Re-sorts only when the camera crosses the plane of some quad (which is
/// when a correct order can change for planar quads); otherwise keeps the
/// previous order. Cheaper per frame than sorting. It only watches the camera:
/// when the quads change, start with a new sorter.
#[derive(Clone, Debug, Default)]
pub struct PlaneSorter {
    sides: Vec<bool>,
    inner: CentroidSorter,
    quad_count: usize,
}

impl TranslucentSorter for PlaneSorter {
    fn sort(&mut self, quads: &[Quad], camera: Vec3, order: &mut Vec<u32>) -> bool {
        let planes = quads.iter().map(|q| (q.positions[0], q.normal));
        if self.crossed(planes, quads.len(), camera, order) {
            self.inner.sort(quads, camera, order)
        } else {
            false
        }
    }
}
